use crate::keyring_store::{register_runtime_secret, scrub_secrets, SecretStore};
use serde_json::Value;
use std::collections::VecDeque;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use uuid::Uuid;

const MAX_LOG_LINES: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrainSupervisorError {
    NonLoopbackHost(String),
    SpawnFailed(String),
    CliFailed(String),
    InvalidJson(String),
}

impl std::fmt::Display for BrainSupervisorError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BrainSupervisorError::NonLoopbackHost(h) => {
                write!(f, "non-loopback WebSocket host rejected: {h}")
            }
            BrainSupervisorError::SpawnFailed(m) => write!(f, "failed to spawn brain: {m}"),
            BrainSupervisorError::CliFailed(m) => write!(f, "brain CLI failed: {m}"),
            BrainSupervisorError::InvalidJson(m) => write!(f, "invalid brain JSON output: {m}"),
        }
    }
}

impl std::error::Error for BrainSupervisorError {}

pub fn is_loopback_host(host: &str) -> bool {
    let trimmed = host.trim().trim_start_matches('[').trim_end_matches(']');
    matches!(trimmed, "127.0.0.1" | "::1" | "localhost")
}

pub fn generate_ephemeral_session_token() -> String {
    let token = format!("of_sess_{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    register_runtime_secret(&token);
    token
}

pub fn resolve_python_executable() -> String {
    if let Ok(py) = std::env::var("OPENFALL_PYTHON") {
        if !py.trim().is_empty() {
            return py;
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidates = [
                dir.join("python").join("python.exe"),
                dir.join("resources").join("python").join("python.exe"),
                dir.join("python").join("bin").join("python3"),
                dir.join("../Resources/python/bin/python3"),
            ];
            for c in candidates {
                if c.exists() {
                    return c.to_string_lossy().to_string();
                }
            }
        }
    }
    if cfg!(windows) {
        "python".to_string()
    } else {
        "python3".to_string()
    }
}

pub fn resolve_brain_src_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("OPENFALL_BRAIN_SRC") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return Some(p);
        }
    }
    let mut search_roots = Vec::new();
    if let Ok(cwd) = std::env::current_dir() {
        search_roots.push(cwd.clone());
        if let Some(p) = cwd.parent() {
            search_roots.push(p.to_path_buf());
            if let Some(gp) = p.parent() {
                search_roots.push(gp.to_path_buf());
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            search_roots.push(dir.to_path_buf());
            search_roots.push(dir.join("resources"));
            search_roots.push(dir.join("../Resources"));
        }
    }
    for root in search_roots {
        let candidate = root.join("brain").join("src");
        if candidate.join("openfall_brain").exists() {
            return Some(candidate);
        }
        let direct = root.join("brain_src");
        if direct.join("openfall_brain").exists() {
            return Some(direct);
        }
        let bundled_python = root.join("python").join("brain_src");
        if bundled_python.join("openfall_brain").exists() {
            return Some(bundled_python);
        }
    }
    None
}

fn configure_python_env(cmd: &mut Command, brain_src: Option<&Path>) {
    if let Some(src) = brain_src {
        let existing = std::env::var("PYTHONPATH").unwrap_or_default();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let new_val = if existing.is_empty() {
            src.to_string_lossy().to_string()
        } else {
            format!("{}{sep}{existing}", src.to_string_lossy())
        };
        cmd.env("PYTHONPATH", new_val);
    }
    cmd.env("PYTHONUNBUFFERED", "1");
}

#[derive(Debug, Clone)]
pub struct BrainLaunchConfig {
    pub ws_host: String,
    pub ws_port: u16,
    pub python_bin: Option<String>,
    pub brain_src: Option<PathBuf>,
}

impl Default for BrainLaunchConfig {
    fn default() -> Self {
        let ws_host = std::env::var("OPENFALL_WS_HOST").unwrap_or_else(|_| "127.0.0.1".to_string());
        let ws_port = std::env::var("OPENFALL_WS_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(8765);
        Self {
            ws_host,
            ws_port,
            python_bin: None,
            brain_src: None,
        }
    }
}

pub struct BrainSupervisor {
    config: BrainLaunchConfig,
    session_token: String,
    child: Mutex<Option<Child>>,
    logs: Arc<Mutex<VecDeque<String>>>,
    log_threads: Mutex<Vec<JoinHandle<()>>>,
}

impl BrainSupervisor {
    pub fn new(config: BrainLaunchConfig) -> Result<Self, BrainSupervisorError> {
        if !is_loopback_host(&config.ws_host) {
            return Err(BrainSupervisorError::NonLoopbackHost(config.ws_host));
        }
        Ok(Self {
            config,
            session_token: generate_ephemeral_session_token(),
            child: Mutex::new(None),
            logs: Arc::new(Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES))),
            log_threads: Mutex::new(Vec::new()),
        })
    }

    pub fn session_token(&self) -> &str {
        &self.session_token
    }

    pub fn ws_url(&self) -> String {
        if self.config.ws_host.contains(':') && !self.config.ws_host.starts_with('[') {
            format!("ws://[{}]:{}/v1/session", self.config.ws_host, self.config.ws_port)
        } else {
            format!("ws://{}:{}/v1/session", self.config.ws_host, self.config.ws_port)
        }
    }

    /// Builds a `Command` for spawning the Brain server without starting it (useful for testing env injection).
    pub fn build_serve_command(
        &self,
        secrets: &dyn SecretStore,
    ) -> Result<Command, BrainSupervisorError> {
        if !is_loopback_host(&self.config.ws_host) {
            return Err(BrainSupervisorError::NonLoopbackHost(
                self.config.ws_host.clone(),
            ));
        }
        let python = self
            .config
            .python_bin
            .clone()
            .unwrap_or_else(resolve_python_executable);
        let brain_src = self
            .config
            .brain_src
            .clone()
            .or_else(resolve_brain_src_path);

        let mut cmd = Command::new(python);
        cmd.args([
            "-m",
            "openfall_brain.cli",
            "serve",
            "--host",
            &self.config.ws_host,
            "--port",
            &self.config.ws_port.to_string(),
        ]);
        configure_python_env(&mut cmd, brain_src.as_deref());
        cmd.env("OPENFALL_WS_HOST", &self.config.ws_host);
        cmd.env("OPENFALL_WS_PORT", self.config.ws_port.to_string());
        cmd.env("OPENFALL_SESSION_TOKEN", &self.session_token);
        register_runtime_secret(&self.session_token);

        secrets
            .inject_env(&mut cmd)
            .map_err(|e| BrainSupervisorError::SpawnFailed(scrub_secrets(&e.to_string())))?;

        cmd.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x08000000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        Ok(cmd)
    }

    pub fn start(&self, secrets: &dyn SecretStore) -> Result<(), BrainSupervisorError> {
        let mut child_guard = self.child.lock().unwrap();
        if let Some(existing) = child_guard.as_mut() {
            if existing.try_wait().ok().flatten().is_none() {
                return Ok(());
            }
        }
        let mut cmd = self.build_serve_command(secrets)?;
        let mut child = cmd
            .spawn()
            .map_err(|e| BrainSupervisorError::SpawnFailed(scrub_secrets(&e.to_string())))?;

        let mut handles = self.log_threads.lock().unwrap();
        if let Some(stdout) = child.stdout.take() {
            let logs = Arc::clone(&self.logs);
            handles.push(spawn_log_reader("stdout", stdout, logs));
        }
        if let Some(stderr) = child.stderr.take() {
            let logs = Arc::clone(&self.logs);
            handles.push(spawn_log_reader("stderr", stderr, logs));
        }
        *child_guard = Some(child);
        Ok(())
    }

    pub fn is_running(&self) -> bool {
        let mut guard = self.child.lock().unwrap();
        if let Some(child) = guard.as_mut() {
            return child.try_wait().ok().flatten().is_none();
        }
        false
    }

    pub fn recent_logs(&self) -> Vec<String> {
        self.logs.lock().unwrap().iter().cloned().collect()
    }

    pub fn stop(&self) {
        let mut child_guard = self.child.lock().unwrap();
        if let Some(mut child) = child_guard.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        drop(child_guard);
        let mut handles = self.log_threads.lock().unwrap();
        for h in handles.drain(..) {
            let _ = h.join();
        }
    }

    /// Stops any running Brain subprocess cleanly and spawns a fresh instance
    /// using the latest secrets from `secrets`.
    pub fn restart(&self, secrets: &dyn SecretStore) -> Result<(), BrainSupervisorError> {
        self.stop();
        self.start(secrets)
    }
}

impl Drop for BrainSupervisor {
    fn drop(&mut self) {
        self.stop();
    }
}

fn spawn_log_reader<R: std::io::Read + Send + 'static>(
    stream_name: &'static str,
    reader: R,
    logs: Arc<Mutex<VecDeque<String>>>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let buf = BufReader::new(reader);
        for line in buf.lines().map_while(Result::ok) {
            let clean = scrub_secrets(&line);
            let formatted = format!("[brain:{stream_name}] {clean}");
            if let Ok(mut guard) = logs.lock() {
                if guard.len() >= MAX_LOG_LINES {
                    guard.pop_front();
                }
                guard.push_back(formatted);
            }
        }
    })
}

/// Delegates `onnx` and `routines` CLI calls to Python Brain with `--json`.
pub fn run_brain_cli_json(args: &[&str]) -> Result<Value, BrainSupervisorError> {
    run_brain_cli_json_with_store(args, None)
}

pub fn run_brain_cli_json_with_store(
    args: &[&str],
    secrets: Option<&dyn SecretStore>,
) -> Result<Value, BrainSupervisorError> {
    let python = resolve_python_executable();
    let brain_src = resolve_brain_src_path();

    let mut cmd = Command::new(&python);
    cmd.args(["-m", "openfall_brain.cli"]);
    cmd.args(args);
    if !args.contains(&"--json") {
        cmd.arg("--json");
    }
    configure_python_env(&mut cmd, brain_src.as_deref());
    if let Some(store) = secrets {
        store
            .inject_env(&mut cmd)
            .map_err(|e| BrainSupervisorError::CliFailed(scrub_secrets(&e.to_string())))?;
    }

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let output = cmd
        .output()
        .map_err(|e| BrainSupervisorError::CliFailed(scrub_secrets(&e.to_string())))?;
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = scrub_secrets(&String::from_utf8_lossy(&output.stderr));

    if !output.status.success() {
        return Err(BrainSupervisorError::CliFailed(format!(
            "exit {:?}: {stderr}",
            output.status.code()
        )));
    }
    if stdout.is_empty() {
        return Ok(Value::Null);
    }
    serde_json::from_str::<Value>(&stdout)
        .map_err(|e| BrainSupervisorError::InvalidJson(format!("{e}: {}", scrub_secrets(&stdout))))
}
