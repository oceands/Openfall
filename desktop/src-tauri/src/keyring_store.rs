use std::collections::{BTreeSet, HashMap};
use std::process::Command;
use std::sync::{Mutex, OnceLock, RwLock};

pub const KEYRING_SERVICE: &str = "openfall";

pub const KNOWN_SECRET_KEYS: &[&str] = &[
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "OPENROUTER_API_KEY",
    "DEEPGRAM_API_KEY",
    "ELEVENLABS_API_KEY",
    "OPENFALL_MCP_TOKEN",
    "OPENFALL_CUSTOM_API_KEY",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyringError {
    InvalidKey(String),
    Backend(String),
}

impl std::fmt::Display for KeyringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            KeyringError::InvalidKey(k) => write!(f, "invalid secret key name: {k}"),
            KeyringError::Backend(m) => write!(f, "keyring backend error: {m}"),
        }
    }
}

impl std::error::Error for KeyringError {}

pub trait SecretStore: Send + Sync {
    fn get_secret(&self, key: &str) -> Result<Option<String>, KeyringError>;
    fn set_secret(&self, key: &str, value: &str) -> Result<(), KeyringError>;
    fn delete_secret(&self, key: &str) -> Result<(), KeyringError>;
    fn list_configured_keys(&self) -> Result<Vec<String>, KeyringError>;

    /// Injects all configured secrets into a child process environment.
    /// Secrets are passed solely via process env vars and never written to disk.
    fn inject_env(&self, cmd: &mut Command) -> Result<usize, KeyringError> {
        let keys = self.list_configured_keys()?;
        let mut count = 0usize;
        for key in keys {
            if let Some(val) = self.get_secret(&key)? {
                if !val.is_empty() {
                    register_runtime_secret(&val);
                    cmd.env(&key, &val);
                    count += 1;
                }
            }
        }
        Ok(count)
    }
}

pub fn validate_secret_key(key: &str) -> Result<(), KeyringError> {
    if key.is_empty()
        || key.len() > 128
        || !key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Err(KeyringError::InvalidKey(key.to_string()));
    }
    Ok(())
}

/// OS native credential store backed by Windows Credential Manager or macOS Keychain.
#[derive(Debug, Default)]
pub struct OsKeyringStore {
    custom_keys: RwLock<BTreeSet<String>>,
}

impl OsKeyringStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn entry(key: &str) -> Result<keyring::Entry, KeyringError> {
        validate_secret_key(key)?;
        keyring::Entry::new(KEYRING_SERVICE, key).map_err(|e| KeyringError::Backend(e.to_string()))
    }
}

impl SecretStore for OsKeyringStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, KeyringError> {
        let entry = Self::entry(key)?;
        match entry.get_password() {
            Ok(val) => {
                register_runtime_secret(&val);
                Ok(Some(val))
            }
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(KeyringError::Backend(e.to_string())),
        }
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), KeyringError> {
        let entry = Self::entry(key)?;
        entry
            .set_password(value)
            .map_err(|e| KeyringError::Backend(e.to_string()))?;
        register_runtime_secret(value);
        if !KNOWN_SECRET_KEYS.contains(&key) {
            if let Ok(mut guard) = self.custom_keys.write() {
                guard.insert(key.to_string());
            }
        }
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), KeyringError> {
        let entry = Self::entry(key)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => {
                if let Ok(mut guard) = self.custom_keys.write() {
                    guard.remove(key);
                }
                Ok(())
            }
            Err(e) => Err(KeyringError::Backend(e.to_string())),
        }
    }

    fn list_configured_keys(&self) -> Result<Vec<String>, KeyringError> {
        let mut candidates: BTreeSet<String> =
            KNOWN_SECRET_KEYS.iter().map(|s| (*s).to_string()).collect();
        if let Ok(guard) = self.custom_keys.read() {
            candidates.extend(guard.iter().cloned());
        }
        let mut configured = Vec::new();
        for key in candidates {
            if let Some(val) = self.get_secret(&key)? {
                if !val.is_empty() {
                    configured.push(key);
                }
            }
        }
        Ok(configured)
    }
}

/// In-memory `SecretStore` for unit and integration tests (never touches disk or OS vault).
#[derive(Debug, Default)]
pub struct MemorySecretStore {
    inner: Mutex<HashMap<String, String>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretStore for MemorySecretStore {
    fn get_secret(&self, key: &str) -> Result<Option<String>, KeyringError> {
        validate_secret_key(key)?;
        let guard = self
            .inner
            .lock()
            .map_err(|_| KeyringError::Backend("memory store mutex poisoned".to_string()))?;
        Ok(guard.get(key).cloned())
    }

    fn set_secret(&self, key: &str, value: &str) -> Result<(), KeyringError> {
        validate_secret_key(key)?;
        register_runtime_secret(value);
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| KeyringError::Backend("memory store mutex poisoned".to_string()))?;
        guard.insert(key.to_string(), value.to_string());
        Ok(())
    }

    fn delete_secret(&self, key: &str) -> Result<(), KeyringError> {
        validate_secret_key(key)?;
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| KeyringError::Backend("memory store mutex poisoned".to_string()))?;
        guard.remove(key);
        Ok(())
    }

    fn list_configured_keys(&self) -> Result<Vec<String>, KeyringError> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| KeyringError::Backend("memory store mutex poisoned".to_string()))?;
        let mut keys: Vec<String> = guard
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, _)| k.clone())
            .collect();
        keys.sort();
        Ok(keys)
    }
}

static RUNTIME_SECRETS: OnceLock<RwLock<Vec<String>>> = OnceLock::new();

fn runtime_secrets() -> &'static RwLock<Vec<String>> {
    RUNTIME_SECRETS.get_or_init(|| RwLock::new(Vec::new()))
}

pub fn register_runtime_secret(value: &str) {
    if value.len() < 4 {
        return;
    }
    if let Ok(mut guard) = runtime_secrets().write() {
        if !guard.iter().any(|s| s == value) {
            guard.push(value.to_string());
            // Sort longest-first so longer tokens are redacted before substrings.
            guard.sort_by(|a, b| b.len().cmp(&a.len()));
        }
    }
}

/// Scrubs known secret patterns (Bearer tokens, API keys, env assignments) and
/// any runtime-registered secret values from logs and error messages.
pub fn scrub_secrets(msg: &str) -> String {
    let extras: Vec<String> = runtime_secrets()
        .read()
        .map(|g| g.clone())
        .unwrap_or_default();
    let refs: Vec<&str> = extras.iter().map(|s| s.as_str()).collect();
    scrub_secrets_with_values(msg, &refs)
}

pub fn scrub_secrets_with_values(msg: &str, extra_values: &[&str]) -> String {
    let mut out = msg.to_string();

    // 1. Exact runtime values (longest first)
    let mut sorted: Vec<&str> = extra_values.iter().copied().filter(|s| s.len() >= 4).collect();
    sorted.sort_by(|a, b| b.len().cmp(&a.len()));
    for secret in sorted {
        if out.contains(secret) {
            out = out.replace(secret, "[REDACTED]");
        }
    }

    // 2. Named KEY=VALUE assignments
    for env_key in [
        "OPENFALL_SESSION_TOKEN",
        "OPENFALL_MCP_TOKEN",
    "OPENFALL_CUSTOM_API_KEY",
        "OPENAI_API_KEY",
        "ANTHROPIC_API_KEY",
        "GEMINI_API_KEY",
        "OPENROUTER_API_KEY",
        "DEEPGRAM_API_KEY",
        "ELEVENLABS_API_KEY",
    ] {
        out = redact_env_assignment(&out, env_key);
    }

    // 3. Bearer <token>
    out = redact_bearer(&out);

    // 4. Prefixed API keys: sk-ant-, sk-or-, sk-, AIza
    for prefix in ["sk-ant-", "sk-or-", "sk-", "AIza"] {
        out = redact_prefixed_token(&out, prefix, 6);
    }

    out
}

fn is_token_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+' | b'/' | b'=' | b'~')
}

fn redact_env_assignment(input: &str, key: &str) -> String {
    let needle = format!("{key}=");
    let mut result = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes.get(i..i + needle.len()) == Some(needle.as_bytes()) {
            result.push_str(&needle);
            result.push_str("[REDACTED]");
            i += needle.len();
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                while i < bytes.len()
                    && !bytes[i].is_ascii_whitespace()
                    && bytes[i] != b'"'
                    && bytes[i] != b'\''
                {
                    i += 1;
                }
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            result.push(ch);
            i += ch.len_utf8();
        }
    }
    result
}

fn redact_bearer(input: &str) -> String {
    let mut result = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if let Some(slice) = bytes.get(i..i + 7) {
            if slice.eq_ignore_ascii_case(b"bearer ") {
                let mut j = i + 7;
                while j < bytes.len() && is_token_char(bytes[j]) {
                    j += 1;
                }
                if j > i + 7 {
                    result.push_str(std::str::from_utf8(slice).unwrap_or("Bearer "));
                    result.push_str("[REDACTED]");
                    i = j;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        result.push(ch);
        i += ch.len_utf8();
    }
    result
}

fn redact_prefixed_token(input: &str, prefix: &str, min_tail: usize) -> String {
    let mut result = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    let prefix_bytes = prefix.as_bytes();
    while i < bytes.len() {
        if bytes.get(i..i + prefix_bytes.len()) == Some(prefix_bytes) {
            let boundary_ok = i == 0 || !is_token_char(bytes[i - 1]);
            if boundary_ok {
                let mut j = i + prefix_bytes.len();
                while j < bytes.len() && is_token_char(bytes[j]) {
                    j += 1;
                }
                if j - (i + prefix_bytes.len()) >= min_tail {
                    result.push_str("[REDACTED]");
                    i = j;
                    continue;
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        result.push(ch);
        i += ch.len_utf8();
    }
    result
}
