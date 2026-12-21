use crate::model_provider::{install_connector, installed_binary};
use serde::Serialize;
use serde_json::{json, Value};
use std::{path::PathBuf, process::Stdio, time::Duration};

const BASE: &str = "http://127.0.0.1:11434";
static DOWNLOAD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Serialize)]
pub struct LocalSetupInfo {
    pub memory_bytes: u64,
    pub free_bytes: u64,
    pub runtime_ready: bool,
}

fn model_directory() -> Result<PathBuf, String> {
    let mut path = std::env::var_os("OLLAMA_MODELS").map(PathBuf::from).or_else(|| {
        std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")).map(|home| PathBuf::from(home).join(".ollama").join("models"))
    }).ok_or("Could not locate the model storage directory.")?;
    while !path.exists() {
        if !path.pop() { return Err("Could not locate model storage.".into()); }
    }
    Ok(path)
}

#[cfg(windows)]
fn resources() -> Result<(u64, u64), String> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{core::PCWSTR, Win32::{Storage::FileSystem::GetDiskFreeSpaceExW, System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX}}};
    let mut memory = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    let path: Vec<u16> = model_directory()?.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut free = 0u64;
    unsafe {
        GlobalMemoryStatusEx(&mut memory).map_err(|_| "Could not read system memory.")?;
        GetDiskFreeSpaceExW(PCWSTR(path.as_ptr()), Some(&mut free), None, None).map_err(|_| "Could not read available storage.")?;
    }
    Ok((memory.ullTotalPhys, free))
}

#[cfg(target_os = "macos")]
fn resources() -> Result<(u64, u64), String> {
    use std::os::unix::ffi::OsStrExt;
    let mut memory = 0u64;
    let mut len = std::mem::size_of::<u64>();
    let path = std::ffi::CString::new(model_directory()?.as_os_str().as_bytes()).map_err(|_| "Invalid model directory.")?;
    let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
    unsafe {
        if libc::sysctlbyname(b"hw.memsize\0".as_ptr().cast(), (&mut memory as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) != 0 || libc::statvfs(path.as_ptr(), &mut stat) != 0 {
            return Err("Could not read memory and storage.".into());
        }
    }
    Ok((memory, (stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64)))
}

#[cfg(not(any(windows, target_os = "macos")))]
fn resources() -> Result<(u64, u64), String> { Err("Hardware checks are supported on Windows and macOS.".into()) }

fn client() -> reqwest::Client { reqwest::Client::builder().connect_timeout(Duration::from_secs(3)).redirect(reqwest::redirect::Policy::none()).build().expect("valid local HTTP client") }

async fn ready(client: &reqwest::Client) -> bool {
    client.get(format!("{BASE}/api/version")).timeout(Duration::from_secs(3)).send().await.is_ok_and(|response| response.status().is_success())
}

pub async fn info() -> Result<LocalSetupInfo, String> {
    let (memory_bytes, free_bytes) = resources()?;
    Ok(LocalSetupInfo { memory_bytes, free_bytes, runtime_ready: ready(&client()).await })
}

pub async fn download<F: Fn(Value)>(model: &str, report: F) -> Result<(), String> {
    let (required_memory, required_space) = match model {
        "qwen3-vl:2b" => (7_500_000_000, 3_000_000_000),
        "qwen3-vl:4b" => (11_500_000_000, 5_000_000_000),
        _ => return Err("Choose a supported local vision model.".into()),
    };
    let _guard = DOWNLOAD_LOCK.lock().await;
    let (memory, free) = resources()?;
    if memory < required_memory || free < required_space { return Err("This device does not have enough memory or free storage for this model.".into()); }
    let client = client();
    if !ready(&client).await {
        report(json!({"status":"Installing Ollama", "completed":0,"total":0}));
        install_connector("ollama").await?;
        if !ready(&client).await {
            #[cfg(windows)] let name = "ollama.exe";
            #[cfg(not(windows))] let name = "ollama";
            let path = installed_binary(name).ok_or("Ollama was installed but could not be found.")?;
            let mut command = tokio::process::Command::new(path);
            command.arg("serve").env("OLLAMA_HOST", "127.0.0.1:11434").env("OLLAMA_NO_CLOUD", "1").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
            #[cfg(windows)] command.creation_flags(0x08000000);
            command.spawn().map_err(|_| "Could not start Ollama.")?;
            for _ in 0..20 {
                if ready(&client).await { break; }
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    if !ready(&client).await { return Err("Ollama is not running. Open it and try again.".into()); }
    let mut response = client.post(format!("{BASE}/api/pull")).json(&json!({"model":model,"stream":true})).timeout(Duration::from_secs(3600)).send().await.map_err(|_| "Could not start the model download.")?;
    if !response.status().is_success() { return Err("Ollama could not download the model.".into()); }
    let mut pending = Vec::new();
    let mut layers = std::collections::HashMap::<String, (u64, u64)>::new();
    let mut complete = false;
    while let Some(chunk) = response.chunk().await.map_err(|_| "Model download was interrupted.")? {
        pending.extend_from_slice(&chunk);
        while let Some(newline) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = pending.drain(..=newline).collect();
            let Ok(item) = serde_json::from_slice::<Value>(&line) else { continue; };
            if item.get("error").is_some() { return Err("Ollama reported a model download error.".into()); }
            if let Some(digest) = item["digest"].as_str() {
                if let Some(total) = item["total"].as_u64() { layers.insert(digest.into(), (item["completed"].as_u64().unwrap_or(0), total)); }
            }
            let (completed, total) = layers.values().fold((0u64,0u64), |(c,t), &(a,b)| (c+a,t+b));
            let status = item["status"].as_str().unwrap_or("Downloading model");
            complete |= status == "success";
            report(json!({"status":status,"completed":completed,"total":total}));
        }
    }
    if !complete { return Err("Download did not complete. Try again to resume it.".into()); }
    Ok(())
}
