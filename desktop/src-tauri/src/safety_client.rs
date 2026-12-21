use crate::protocol::{
    ActionCommandPayload, CommandAction, CommandKind, ExecutionMode, RiskCategory,
    SafetyConfirmRequestPayload,
};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

pub const DEFAULT_CONFIRM_TIMEOUT_SECS: u64 = 30;
pub const DOUBLE_ESC_WINDOW_MS: u128 = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyError {
    DestructiveCommandBlocked(String),
    GuideModeMutationRefused(String),
    DriveNotOptedIn,
    DriveModeNotActive,
    UnapprovedRiskyAction {
        category: RiskCategory,
        reason: String,
    },
    ConfirmationExpired(String),
    ConfirmationNotFound(String),
}

impl std::fmt::Display for SafetyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SafetyError::DestructiveCommandBlocked(cmd) => {
                write!(f, "destructive shell command hard-blocked: {cmd}")
            }
            SafetyError::GuideModeMutationRefused(kind) => {
                write!(f, "guide mode refuses mutating action: {kind}")
            }
            SafetyError::DriveNotOptedIn => {
                write!(f, "drive mode requires explicit user opt-in in Settings")
            }
            SafetyError::DriveModeNotActive => {
                write!(f, "drive action rejected while active mode is not Drive")
            }
            SafetyError::UnapprovedRiskyAction { category, reason } => {
                write!(f, "unapproved risky action ({category:?}): {reason}")
            }
            SafetyError::ConfirmationExpired(id) => {
                write!(f, "confirmation {id} expired (fail-closed)")
            }
            SafetyError::ConfirmationNotFound(id) => {
                write!(f, "confirmation {id} not found")
            }
        }
    }
}

impl std::error::Error for SafetyError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyDecision {
    Execute,
    DryRunNoOp,
}

#[derive(Debug, Clone)]
pub struct PendingConfirm {
    pub request: SafetyConfirmRequestPayload,
    pub created_at: Instant,
    pub deadline: Instant,
}

impl PendingConfirm {
    pub fn is_expired(&self, now: Instant) -> bool {
        now >= self.deadline
    }
}

#[derive(Debug, Default)]
pub struct DoubleEscDetector {
    last_esc: Option<Instant>,
}

impl DoubleEscDetector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns `true` when two `Esc` presses arrive within 400 ms.
    pub fn record_esc_at(&mut self, now: Instant) -> bool {
        if let Some(prev) = self.last_esc {
            if now.duration_since(prev).as_millis() <= DOUBLE_ESC_WINDOW_MS {
                self.last_esc = None;
                return true;
            }
        }
        self.last_esc = Some(now);
        false
    }

    pub fn record_esc(&mut self) -> bool {
        self.record_esc_at(Instant::now())
    }

    pub fn reset(&mut self) {
        self.last_esc = None;
    }
}

pub fn is_mutating_command(kind: CommandKind) -> bool {
    !matches!(
        kind,
        CommandKind::Wait | CommandKind::Say | CommandKind::Done | CommandKind::Abort
    )
}

fn normalize_shell(cmd: &str) -> String {
    cmd.replace('^', "")
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn split_shell_segments(norm: &str) -> Vec<&str> {
    let mut segments = Vec::new();
    let bytes = norm.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b';' || b == b'\n' {
            segments.push(&norm[start..i]);
            i += 1;
            start = i;
        } else if bytes.get(i..i + 2) == Some(b"&&") || bytes.get(i..i + 2) == Some(b"||") {
            segments.push(&norm[start..i]);
            i += 2;
            start = i;
        } else {
            i += 1;
        }
    }
    if start <= norm.len() {
        segments.push(&norm[start..]);
    }
    segments
}

fn has_short_flag(tok: &str, flag_char: char) -> bool {
    tok.starts_with('-') && !tok.starts_with("--") && tok[1..].contains(flag_char)
}

fn is_downloader_stage(tokens: &[&str]) -> bool {
    let Some(cmd) = tokens.first().copied() else {
        return false;
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    matches!(
        base,
        "curl" | "wget" | "irm" | "iwr" | "invoke-webrequest" | "invoke-restmethod"
    )
}

fn is_shell_exec_stage(tokens: &[&str]) -> bool {
    let Some(cmd) = tokens.first().copied() else {
        return false;
    };
    let base = cmd.rsplit('/').next().unwrap_or(cmd);
    matches!(
        base,
        "sh" | "bash" | "zsh" | "dash" | "ksh" | "iex" | "invoke-expression" | "powershell" | "pwsh"
    )
}

/// Hard-blocked destructive shell guard mirroring the Python Brain blocklist.
pub fn is_destructive_shell_command(command: &str) -> Option<&'static str> {
    let norm = normalize_shell(command);
    if norm.is_empty() {
        return None;
    }

    if norm.contains(":(){ :|:& };:") || norm.contains(":(){:|:&};:") {
        return Some("fork bomb");
    }

    for segment in split_shell_segments(&norm) {
        let stages: Vec<Vec<&str>> = segment
            .split('|')
            .map(|st| st.split_whitespace().collect::<Vec<_>>())
            .filter(|t| !t.is_empty())
            .collect();

        // Multi-stage pipeline check: e.g., `curl ... | cat | sh` or `irm ... | iex`
        let mut saw_downloader = false;
        for stage_tokens in &stages {
            if saw_downloader && is_shell_exec_stage(stage_tokens) {
                return Some("remote pipe to shell/iex");
            }
            if is_downloader_stage(stage_tokens) {
                saw_downloader = true;
            }
        }

        for tokens in &stages {
            let cmd = tokens[0].trim_matches(|c| c == '"' || c == '\'');
            let base = cmd.rsplit(['/', '\\']).next().unwrap_or(cmd);

            if base == "rm" {
                let has_r = tokens
                    .iter()
                    .any(|t| *t == "--recursive" || has_short_flag(t, 'r'));
                let has_f = tokens
                    .iter()
                    .any(|t| *t == "--force" || has_short_flag(t, 'f'));
                let dangerous_target = tokens.iter().skip(1).any(|t| {
                    let clean = t.trim_matches(|c| c == '"' || c == '\'');
                    matches!(clean, "/" | "/*" | "~" | "~/*" | "*") || clean.starts_with("~/")
                });
                if has_r && has_f && dangerous_target {
                    return Some("rm recursive force root/home/wildcard");
                }
            }

            if base == "del" {
                let has_s = tokens.iter().any(|t| *t == "/s" || t.contains("/s/"));
                let has_q = tokens.iter().any(|t| *t == "/q" || t.contains("/q/"));
                if has_s && has_q {
                    return Some("del /s /q");
                }
            }

            if base == "rd" || base == "rmdir" {
                let has_s = tokens.iter().any(|t| *t == "/s" || t.contains("/s/"));
                let has_q = tokens.iter().any(|t| *t == "/q" || t.contains("/q/"));
                if has_s && has_q {
                    return Some("rd/rmdir /s /q");
                }
            }

            if base == "remove-item" || base == "ri" {
                let has_rec = tokens.iter().any(|t| *t == "-recurse");
                let has_frc = tokens.iter().any(|t| *t == "-force");
                if has_rec && has_frc {
                    return Some("Remove-Item -Recurse -Force");
                }
            }

            if matches!(
                base,
                "shutdown"
                    | "poweroff"
                    | "halt"
                    | "reboot"
                    | "stop-computer"
                    | "restart-computer"
                    | "diskpart"
                    | "bcdedit"
            ) {
                return Some("system power/disk/boot command");
            }

            if base == "mkfs" || base.starts_with("mkfs.") {
                return Some("mkfs");
            }

            if base == "dd" && tokens.iter().any(|t| t.starts_with("if=")) {
                return Some("dd if=");
            }

            if base == "format"
                && tokens.iter().skip(1).any(|t| {
                    let b = t.as_bytes();
                    b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':'
                })
            {
                return Some("format drive");
            }

            if base == "cipher" && tokens.iter().any(|t| t.starts_with("/w")) {
                return Some("cipher /w");
            }

            if base == "reg"
                && tokens.iter().any(|t| *t == "delete")
                && tokens
                    .iter()
                    .any(|t| t.starts_with("hklm") || t.starts_with("hkey_local_machine"))
            {
                return Some("reg delete HKLM");
            }
        }
    }

    None
}

/// Independent client-side heuristic risk detector so unapproved risky commands
/// cannot bypass confirmation even if `requires_confirm` was omitted.
pub fn detect_client_risk_category(cmd: &CommandAction, target_label: Option<&str>) -> Option<RiskCategory> {
    let mut haystack = String::new();
    if let Some(t) = &cmd.text {
        haystack.push_str(t);
        haystack.push(' ');
    }
    if let Some(c) = &cmd.command {
        haystack.push_str(c);
        haystack.push(' ');
    }
    if let Some(app) = &cmd.app_name {
        haystack.push_str(app);
        haystack.push(' ');
    }
    if let Some(lbl) = target_label {
        haystack.push_str(lbl);
    }
    let lower = haystack.to_lowercase();

    if lower.contains("password")
        || lower.contains("passcode")
        || lower.contains("secret_key")
        || lower.contains("api_key")
        || lower.contains("credit card")
        || lower.contains("cvv")
    {
        return Some(RiskCategory::Credentials);
    }
    if lower.contains("checkout")
        || lower.contains("place order")
        || lower.contains("pay now")
        || lower.contains("purchase")
        || lower.contains("wire transfer")
    {
        return Some(RiskCategory::Payment);
    }
    if lower.contains("send email") || (lower.contains("send") && lower.contains("gmail")) {
        return Some(RiskCategory::Email);
    }
    if lower.contains("send message") || lower.contains("post tweet") {
        return Some(RiskCategory::Messaging);
    }
    if matches!(cmd.kind, CommandKind::Shell) {
        if let Some(c) = &cmd.command {
            let norm = normalize_shell(c);
            if norm.starts_with("rm ") || norm.starts_with("del ") || norm.contains("remove-item") {
                return Some(RiskCategory::Delete);
            }
        }
    }
    None
}

#[derive(Debug, Default)]
pub struct SafetyClient {
    drive_opt_in: bool,
    pending_confirms: HashMap<String, PendingConfirm>,
    approved_confirm_ids: HashSet<String>,
    pub double_esc: DoubleEscDetector,
}

impl SafetyClient {
    pub fn new(drive_opt_in: bool) -> Self {
        Self {
            drive_opt_in,
            pending_confirms: HashMap::new(),
            approved_confirm_ids: HashSet::new(),
            double_esc: DoubleEscDetector::new(),
        }
    }

    pub fn set_drive_opt_in(&mut self, opt_in: bool) {
        self.drive_opt_in = opt_in;
    }

    pub fn drive_opt_in(&self) -> bool {
        self.drive_opt_in
    }

    pub fn validate_mode_transition(
        &self,
        target_mode: ExecutionMode,
        override_opt_in: Option<bool>,
    ) -> Result<(), SafetyError> {
        if target_mode == ExecutionMode::Drive {
            let allowed = override_opt_in.unwrap_or(self.drive_opt_in);
            if !allowed {
                return Err(SafetyError::DriveNotOptedIn);
            }
        }
        Ok(())
    }

    pub fn register_confirm_request(&mut self, req: SafetyConfirmRequestPayload) {
        self.register_confirm_request_at(req, Instant::now());
    }

    pub fn register_confirm_request_at(
        &mut self,
        req: SafetyConfirmRequestPayload,
        now: Instant,
    ) {
        self.prune_expired_at(now);
        let timeout = u64::from(req.timeout_sec).clamp(1, DEFAULT_CONFIRM_TIMEOUT_SECS);
        let pending = PendingConfirm {
            deadline: now + Duration::from_secs(timeout),
            created_at: now,
            request: req.clone(),
        };
        self.pending_confirms.insert(req.confirm_id, pending);
    }

    pub fn resolve_confirm(&mut self, confirm_id: &str, approved: bool) -> Result<bool, SafetyError> {
        self.resolve_confirm_at(confirm_id, approved, Instant::now())
    }

    pub fn resolve_confirm_at(
        &mut self,
        confirm_id: &str,
        approved: bool,
        now: Instant,
    ) -> Result<bool, SafetyError> {
        let Some(pending) = self.pending_confirms.remove(confirm_id) else {
            return Err(SafetyError::ConfirmationNotFound(confirm_id.to_string()));
        };
        if pending.is_expired(now) {
            return Err(SafetyError::ConfirmationExpired(confirm_id.to_string()));
        }
        if approved {
            self.approved_confirm_ids.insert(confirm_id.to_string());
        }
        Ok(approved)
    }

    pub fn prune_expired(&mut self) -> Vec<String> {
        self.prune_expired_at(Instant::now())
    }

    pub fn prune_expired_at(&mut self, now: Instant) -> Vec<String> {
        let expired: Vec<String> = self
            .pending_confirms
            .iter()
            .filter(|(_, p)| p.is_expired(now))
            .map(|(k, _)| k.clone())
            .collect();
        for k in &expired {
            self.pending_confirms.remove(k);
        }
        expired
    }

    pub fn is_confirmation_approved(&self, id: &str) -> bool {
        self.approved_confirm_ids.contains(id)
    }
    pub fn is_confirmation_pending(&self, id: &str) -> bool {
        self.pending_confirms.contains_key(id)
    }
    pub fn discard_confirmation(&mut self, id: &str) {
        self.pending_confirms.remove(id);
        self.approved_confirm_ids.remove(id);
    }
    pub fn pending_count(&self) -> usize {
        self.pending_confirms.len()
    }

    pub fn clear_all_confirmations(&mut self) {
        self.pending_confirms.clear();
        self.approved_confirm_ids.clear();
    }

    /// Evaluates an incoming `action.command` before driver execution.
    /// Approved `confirm_id` tokens are single-use (consumed on validation) so
    /// Brain-approved actions run once without double-prompting.
    pub fn authorize_action(
        &mut self,
        payload: &ActionCommandPayload,
        active_mode: ExecutionMode,
        target_label: Option<&str>,
    ) -> Result<SafetyDecision, SafetyError> {
        // 1. Always enforce destructive shell blocklist regardless of mode.
        if payload.command.kind == CommandKind::Shell {
            if let Some(shell_cmd) = payload.command.command.as_deref() {
                if let Some(reason) = is_destructive_shell_command(shell_cmd) {
                    return Err(SafetyError::DestructiveCommandBlocked(reason.to_string()));
                }
            }
        }

        let effective_mode = payload.mode;
        if active_mode == ExecutionMode::Guide || effective_mode == ExecutionMode::Guide {
            if is_mutating_command(payload.command.kind) {
                return Err(SafetyError::GuideModeMutationRefused(format!(
                    "{:?}",
                    payload.command.kind
                )));
            }
        }

        if effective_mode == ExecutionMode::Drive {
            if !self.drive_opt_in {
                return Err(SafetyError::DriveNotOptedIn);
            }
            if active_mode != ExecutionMode::Drive {
                return Err(SafetyError::DriveModeNotActive);
            }
        }

        if active_mode == ExecutionMode::DryRun || effective_mode == ExecutionMode::DryRun {
            return Ok(SafetyDecision::DryRunNoOp);
        }

        // 2. Confirmation gate: validate single-use approved token if required or risky.
        let client_risk = detect_client_risk_category(&payload.command, target_label);
        if payload.requires_confirm || client_risk.is_some() {
            if let Some(cid) = &payload.confirm_id {
                if self.approved_confirm_ids.remove(cid) {
                    return Ok(SafetyDecision::Execute);
                }
            }
            let category = client_risk.unwrap_or(RiskCategory::Destructive);
            return Err(SafetyError::UnapprovedRiskyAction {
                category,
                reason: "missing or unapproved confirm_id".to_string(),
            });
        }

        Ok(SafetyDecision::Execute)
    }
}
