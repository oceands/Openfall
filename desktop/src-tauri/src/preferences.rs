use crate::keyring_store::scrub_secrets;
use serde::{Deserialize, Serialize};

pub const DEFAULT_SHORTCUT: &str = "control+Space";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AskBefore {
    #[default]
    Recommended,
    EveryAction,
    Minimum,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct DesktopPreferences {
    pub voice_enabled: bool,
    pub listen_on_open: bool,
    pub speech_language: String,
    pub ask_before: AskBefore,
    pub shortcut: String,
    pub instructions: String,
    pub auto_updates: bool,
}

impl Default for DesktopPreferences {
    fn default() -> Self {
        Self {
            voice_enabled: true,
            listen_on_open: false,
            speech_language: "auto".into(),
            ask_before: AskBefore::Recommended,
            shortcut: DEFAULT_SHORTCUT.into(),
            instructions: String::new(),
            auto_updates: true,
        }
    }
}

#[derive(Debug, Deserialize, Default)]
pub struct PreferencePatch {
    pub voice_enabled: Option<bool>,
    pub listen_on_open: Option<bool>,
    pub speech_language: Option<String>,
    pub ask_before: Option<AskBefore>,
    pub shortcut: Option<String>,
    pub instructions: Option<String>,
    pub auto_updates: Option<bool>,
}

pub fn supported_language(language: &str) -> bool {
    matches!(language, "auto" | "en" | "es" | "fr" | "de" | "it" | "pt" | "hi" | "ja" | "ko" | "zh" | "ar" | "nl" | "ru")
}

impl DesktopPreferences {
    pub fn with_patch(&self, patch: PreferencePatch) -> Result<Self, String> {
        let mut next = self.clone();
        if let Some(value) = patch.voice_enabled { next.voice_enabled = value; }
        if let Some(value) = patch.listen_on_open { next.listen_on_open = value; }
        if !next.voice_enabled { next.listen_on_open = false; }
        if let Some(language) = patch.speech_language {
            if !supported_language(&language) { return Err("Choose a supported speech language.".into()); }
            next.speech_language = language;
        }
        if let Some(value) = patch.ask_before { next.ask_before = value; }
        if let Some(value) = patch.auto_updates { next.auto_updates = value; }
        if let Some(shortcut) = patch.shortcut { next.shortcut = shortcut; }
        if let Some(instructions) = patch.instructions {
            if instructions.chars().count() > 2000 { return Err("Instructions are limited to 2,000 characters.".into()); }
            next.instructions = scrub_secrets(instructions.trim());
        }
        Ok(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_preserve_existing_values_and_disable_auto_listening_with_voice() {
        let mut prefs = DesktopPreferences::default();
        prefs.listen_on_open = true;
        let next = prefs.with_patch(PreferencePatch { voice_enabled: Some(false), instructions: Some("Use metric units.".into()), ..Default::default() }).unwrap();
        assert!(!next.voice_enabled && !next.listen_on_open);
        assert_eq!(next.instructions, "Use metric units.");
        assert_eq!(next.shortcut, DEFAULT_SHORTCUT);
        assert!(prefs.with_patch(PreferencePatch { speech_language: Some("invalid".into()), ..Default::default() }).is_err());
    }
}

