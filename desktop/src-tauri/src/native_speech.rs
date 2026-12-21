use crate::SpeechModelInfo;
use sha2::{Digest, Sha256};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

const KEY: &str = "whisper:tiny";
const HASH: &str = "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21";
const FILE: &str = "ggml-tiny.bin";
const REVISION: &str = "80da2d8";
const MODEL_SIZE: u64 = 77_691_713;
static DOWNLOAD_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static CONTEXT: OnceLock<Mutex<Option<WhisperContext>>> = OnceLock::new();

fn model_path() -> Result<PathBuf, String> {
    let home = std::env::var_os("OPENFALL_HOME")
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .or_else(|| std::env::var_os("HOME"))
                .map(|p| PathBuf::from(p).join(".openfall"))
        })
        .ok_or("Cannot locate Openfall data folder.")?;
    Ok(home.join("models").join(FILE))
}
pub fn info() -> SpeechModelInfo {
    SpeechModelInfo {
        key: KEY.into(),
        repo_id: "ggerganov/whisper.cpp".into(),
        revision: REVISION.into(),
        installed: model_path().is_ok_and(|p| p.is_file()),
        size_bytes: Some(MODEL_SIZE),
        sha256: Some(HASH.into()),
    }
}
pub async fn download(key: &str) -> Result<SpeechModelInfo, String> {
    if key != KEY {
        return Err("Unknown native speech model.".into());
    }
    let _guard = DOWNLOAD_LOCK.lock().await;
    let path = model_path()?;
    let parent = path.parent().ok_or("Invalid model location")?;
    tokio::fs::create_dir_all(parent)
        .await
        .map_err(|e| e.to_string())?;
    let temporary = parent.join(format!("{}.{}.tmp", FILE, uuid::Uuid::new_v4()));
    let result: Result<(), String> = async {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|_| "Cannot create download client")?;
        let mut response = client
            .get(format!(
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{FILE}"
            ))
            .send()
            .await
            .map_err(|_| "Could not download the speech model.")?
            .error_for_status()
            .map_err(|_| "Speech model download failed.")?;
        let mut file = tokio::fs::File::create(&temporary)
            .await
            .map_err(|e| e.to_string())?;
        let mut digest = Sha256::new();
        let mut count = 0u64;
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| "Speech model download interrupted.")?
        {
            count += chunk.len() as u64;
            if count > 100_000_000 {
                return Err("Unexpected speech model file size.".into());
            }
            digest.update(&chunk);
            file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        }
        file.flush().await.map_err(|e| e.to_string())?;
        drop(file);
        if hex::encode(digest.finalize()) != HASH {
            return Err("Speech model checksum did not match.".into());
        }
        tokio::fs::rename(&temporary, &path)
            .await
            .map_err(|e| e.to_string())?;
        Ok(())
    }
    .await;
    if result.is_err() {
        let _ = tokio::fs::remove_file(&temporary).await;
    }
    result?;
    Ok(info())
}
pub async fn remove(key: &str) -> Result<SpeechModelInfo, String> {
    if key != KEY {
        return Err("Unknown native speech model.".into());
    }
    let _guard = DOWNLOAD_LOCK.lock().await;
    if let Some(context) = CONTEXT.get() {
        *context.lock().unwrap() = None;
    }
    let path = model_path()?;
    if path.is_file() {
        tokio::fs::remove_file(path)
            .await
            .map_err(|e| e.to_string())?;
    }
    Ok(info())
}
pub async fn transcribe(pcm: Vec<u8>, language: &str) -> Result<String, String> {
    if pcm.len() < 3200 {
        return Err("No voice was captured. Try speaking or use text.".into());
    }
    let language = language.to_owned();
    tokio::task::spawn_blocking(move || {
        let path = model_path()?;
        if !path.is_file() {
            return Err("Download the local speech model in Voice settings first.".into());
        }
        let samples: Vec<f32> = pcm
            .chunks_exact(2)
            .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / 32768.0)
            .collect();
        let mut cache = CONTEXT.get_or_init(|| Mutex::new(None)).lock().unwrap();
        if cache.is_none() {
            let mut parameters = WhisperContextParameters::default();
            parameters.use_gpu = false;
            *cache = Some(
                WhisperContext::new_with_params(path, parameters)
                    .map_err(|_| "Could not load the local speech model.")?,
            );
        }
        let mut state = cache
            .as_ref()
            .unwrap()
            .create_state()
            .map_err(|_| "Could not initialize speech recognition.")?;
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(
            std::thread::available_parallelism()
                .map(|n| n.get().min(4) as i32)
                .unwrap_or(2),
        );
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_language(Some(&language));
        params.set_no_context(true);
        state
            .full(params, &samples)
            .map_err(|_| "Local speech recognition failed.")?;
        let text = state
            .as_iter()
            .map(|segment| segment.to_string())
            .collect::<Vec<_>>()
            .join("");
        let text = text.trim();
        if text.is_empty() {
            Err("No speech was recognized.".into())
        } else {
            Ok(text.into())
        }
    })
    .await
    .map_err(|_| "Speech recognition worker stopped.")?
}
