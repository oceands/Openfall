use crate::keyring_store::scrub_secrets;
use crate::{AppNote, RoutineSummary};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Mutex,
};
use uuid::Uuid;

static STORAGE_LOCK: Mutex<()> = Mutex::new(());

fn root() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("OPENFALL_HOME") {
        return Ok(PathBuf::from(path));
    }
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(|p| PathBuf::from(p).join(".openfall"))
        .ok_or("Cannot find Openfall's data folder.".into())
}

fn slug(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty()
        || name.len() > 150
        || name.contains(['/', '\\', '\0'])
        || name.contains("..")
    {
        return Err("Use a nonempty name without path separators.".into());
    }
    let mut output = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            output.push(c);
        } else if !output.ends_with('_') {
            output.push('_');
        }
    }
    let output = output.trim_matches(['.', '_']);
    let output = if output.is_empty() { "item" } else { output };
    if output == name {
        Ok(output.into())
    } else {
        Ok(format!(
            "{output}_{}",
            &hex::encode(Sha256::digest(name.as_bytes()))[..8]
        ))
    }
}

fn path(category: &str, name: &str) -> Result<PathBuf, String> {
    Ok(root()?.join(category).join(format!("{}.json", slug(name)?)))
}

fn read(path: &Path) -> Result<Value, String> {
    let data = fs::read_to_string(path).map_err(|e| scrub_secrets(&e.to_string()))?;
    serde_json::from_str(&data).map_err(|_| "Invalid saved data.".into())
}

fn write(path: &Path, value: &Value) -> Result<(), String> {
    let parent = path.parent().ok_or("Invalid data path")?;
    fs::create_dir_all(parent).map_err(|e| scrub_secrets(&e.to_string()))?;
    let temp = parent.join(format!(".{}.tmp", Uuid::new_v4()));
    let data = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    let result = fs::write(&temp, data).and_then(|_| fs::rename(&temp, path));
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result.map_err(|e| scrub_secrets(&e.to_string()))
}

fn scrub(value: Value) -> Value {
    match value {
        Value::String(s) => Value::String(scrub_secrets(&s)),
        Value::Array(a) => Value::Array(a.into_iter().map(scrub).collect()),
        Value::Object(map) => Value::Object(map.into_iter().map(|(k, v)| (k, scrub(v))).collect()),
        other => other,
    }
}

fn routine_summary(value: Value) -> Result<RoutineSummary, String> {
    let mut summary: RoutineSummary =
        serde_json::from_value(value).map_err(|_| "Invalid saved routine")?;
    summary.step_count = summary.steps.len();
    Ok(summary)
}

pub fn list(category: &str) -> Result<Vec<RoutineSummary>, String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    let folder = root()?.join(category);
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    let mut records: Vec<_> = fs::read_dir(folder)
        .map_err(|e| scrub_secrets(&e.to_string()))?
        .filter_map(Result::ok)
        .filter(|e| e.path().extension().and_then(|s| s.to_str()) == Some("json"))
        .filter_map(|e| read(&e.path()).ok().and_then(|v| routine_summary(v).ok()))
        .collect();
    records.sort_by_key(|r| r.name.to_lowercase());
    Ok(records)
}

pub fn get_routine(name: &str) -> Result<RoutineSummary, String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    routine_summary(read(&path("routines", name)?)?)
}

pub fn save_routine(value: Value) -> Result<RoutineSummary, String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    let name = value["name"].as_str().unwrap_or_default().trim();
    let target = path("routines", name)?;
    let steps = value["steps"]
        .as_array()
        .ok_or("Routine steps must be an array.")?;
    if steps.is_empty() || !steps.iter().all(Value::is_object) {
        return Err("A routine needs valid action objects.".into());
    }
    let record = json!({"name":scrub_secrets(name),"description":scrub_secrets(value["description"].as_str().unwrap_or_default()),"app_key":scrub(value["app_key"].clone()),"steps":scrub(value["steps"].clone()),"step_count":steps.len()});
    write(&target, &record)?;
    routine_summary(record)
}

pub fn delete(category: &str, name: &str) -> Result<(), String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    match fs::remove_file(path(category, name)?) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(scrub_secrets(&e.to_string())),
    }
}

pub fn get_notes(name: &str) -> Result<AppNote, String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    let file = path("notes", name)?;
    if !file.exists() {
        return Ok(AppNote {
            app_key: name.into(),
            notes: String::new(),
        });
    }
    serde_json::from_value(read(&file)?).map_err(|_| "Invalid saved notes.".into())
}

pub fn set_notes(name: &str, notes: &str) -> Result<(), String> {
    let _guard = STORAGE_LOCK.lock().unwrap();
    write(
        &path("notes", name)?,
        &json!({"app_key":scrub_secrets(name),"notes":scrub_secrets(notes)}),
    )
}
