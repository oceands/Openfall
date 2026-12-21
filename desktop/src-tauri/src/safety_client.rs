use crate::protocol::{
    ActionCommandPayload, CommandAction, CommandKind, ExecutionMode, RiskCategory,
    SafetyConfirmRequestPayload,
};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub const DEFAULT_CONFIRM_TIMEOUT_SECS: u64 = 30;
pub const DOUBLE_ESC_WINDOW_MS: u128 = 400;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SafetyError {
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
    !matches!(kind, CommandKind::Wait)
}

/// Independent client-side heuristic risk detector so unapproved risky commands
/// cannot bypass confirmation even if `requires_confirm` was omitted.
pub fn detect_client_risk_category(
    cmd: &CommandAction,
    target_label: Option<&str>,
) -> Option<RiskCategory> {
    let mut haystack = String::new();
    if let Some(t) = &cmd.text {
        haystack.push_str(t);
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
    None
}

#[derive(Debug, Default)]
pub struct SafetyClient {
    drive_opt_in: bool,
    pending_confirms: HashMap<String, PendingConfirm>,
    approved_confirms: HashMap<String, PendingConfirm>,
    pub double_esc: DoubleEscDetector,
}

impl SafetyClient {
    pub fn new(drive_opt_in: bool) -> Self {
        Self {
            drive_opt_in,
            pending_confirms: HashMap::new(),
            approved_confirms: HashMap::new(),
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

    pub fn register_confirm_request_at(&mut self, req: SafetyConfirmRequestPayload, now: Instant) {
        self.prune_expired_at(now);
        let timeout = u64::from(req.timeout_sec).clamp(1, DEFAULT_CONFIRM_TIMEOUT_SECS);
        let pending = PendingConfirm {
            deadline: now + Duration::from_secs(timeout),
            created_at: now,
            request: req.clone(),
        };
        self.approved_confirms.remove(&req.confirm_id);
        self.pending_confirms.insert(req.confirm_id, pending);
    }

    pub fn resolve_confirm(
        &mut self,
        confirm_id: &str,
        approved: bool,
    ) -> Result<bool, SafetyError> {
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
            self.approved_confirms
                .insert(confirm_id.to_string(), pending);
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
        self.approved_confirms
            .retain(|_, approval| !approval.is_expired(now));
        expired
    }

    pub fn is_confirmation_approved(&self, id: &str) -> bool {
        self.approved_confirms
            .get(id)
            .is_some_and(|approval| !approval.is_expired(Instant::now()))
    }
    pub fn is_confirmation_pending(&self, id: &str) -> bool {
        self.pending_confirms.contains_key(id)
    }
    pub fn discard_confirmation(&mut self, id: &str) {
        self.pending_confirms.remove(id);
        self.approved_confirms.remove(id);
    }
    pub fn pending_count(&self) -> usize {
        self.pending_confirms.len()
    }

    pub fn clear_all_confirmations(&mut self) {
        self.pending_confirms.clear();
        self.approved_confirms.clear();
    }

    /// Evaluates a proposed action before driver execution.
    /// Approved `confirm_id` tokens are single-use (consumed on validation) so
    /// Approved actions run once without double-prompting.
    pub fn authorize_action(
        &mut self,
        payload: &ActionCommandPayload,
        active_mode: ExecutionMode,
        target_label: Option<&str>,
    ) -> Result<SafetyDecision, SafetyError> {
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
                if self.approved_confirms.remove(cid).is_some_and(|approval| {
                    !approval.is_expired(Instant::now())
                        && approval.request.task_id == payload.task_id
                        && approval.request.action_id == payload.action_id
                }) {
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
