// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Spell-check commands (ADR 0009): the optional local-model check, and the
//! Known words import. The dictionary path lives in the UI; the model check
//! only asks a model the user hosts themselves, and never surfaces an error,
//! while the import parses a picked HOCON document in core and returns its
//! refusal as a message for the settings surface.

use tauri::State;
use tca_core::{
    contract::{ApiError, ErrorKind, SpellingSuggestion},
    known_words, spell,
};

/// The local spell-check model's settings, read once from the environment
/// at startup: `TCA_SPELL_ENDPOINT` and `TCA_SPELL_MODEL`. Either unset
/// means dictionary-only mode, and no public endpoint is ever a default.
#[derive(Clone, Default)]
pub struct SpellConfig {
    endpoint: Option<String>,
    model: Option<String>,
}

impl SpellConfig {
    pub fn from_env() -> Self {
        Self::from_parts(
            std::env::var("TCA_SPELL_ENDPOINT").ok(),
            std::env::var("TCA_SPELL_MODEL").ok(),
        )
    }

    /// Both settings, trimmed: a blank value counts as unset.
    pub(crate) fn from_parts(endpoint: Option<String>, model: Option<String>) -> Self {
        let clean = |value: Option<String>| {
            value
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        Self {
            endpoint: clean(endpoint),
            model: clean(model),
        }
    }

    fn checker(&self) -> Option<spell::Config> {
        Some(spell::Config::new(
            self.endpoint.clone()?,
            self.model.clone()?,
        ))
    }

    /// Whether a local model is fully configured. The endpoint and model
    /// themselves never leave the core.
    fn enabled(&self) -> bool {
        self.checker().is_some()
    }
}

/// Whether the AI spelling action is available: a local model is configured
/// with both its endpoint and its model. It answers only that boolean, never
/// the settings behind it.
#[tauri::command]
pub fn spell_model_enabled(config: State<'_, SpellConfig>) -> bool {
    config.enabled()
}

/// Checks free text with the optional local model. `null` means no model
/// answered (unconfigured, unreachable, slow or erroring), so the UI keeps
/// its dictionary suggestions; a list, even an empty one, is the model's.
#[tauri::command]
pub async fn check_spelling(
    text: String,
    config: State<'_, SpellConfig>,
) -> Result<Option<Vec<SpellingSuggestion>>, ApiError> {
    let Some(checker) = config.checker() else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || spell::check(&checker, &text))
        .await
        .map_err(|err| ApiError::new(ErrorKind::Internal, err.to_string()))
}

/// The words of the string array at a dotted HOCON key in an imported
/// document (ADR 0009 amendment). The document's contents are parsed here and
/// never logged; a refusal is a message for the settings surface, and it
/// changes nothing there.
#[tauri::command]
pub fn import_known_words(contents: String, key: String) -> Result<Vec<String>, ApiError> {
    known_words::import(&contents, &key).map_err(|err| ApiError::validation(err.to_string()))
}

#[cfg(test)]
mod tests {
    use super::{SpellConfig, import_known_words};
    use tca_core::api::ErrorKind;

    fn parts(endpoint: Option<&str>, model: Option<&str>) -> SpellConfig {
        SpellConfig::from_parts(endpoint.map(str::to_owned), model.map(str::to_owned))
    }

    #[test]
    fn from_env_reads_the_model_settings_from_the_environment() {
        let endpoint = std::env::var("TCA_SPELL_ENDPOINT")
            .ok()
            .is_some_and(|value| !value.trim().is_empty());
        let model = std::env::var("TCA_SPELL_MODEL")
            .ok()
            .is_some_and(|value| !value.trim().is_empty());
        assert_eq!(SpellConfig::from_env().enabled(), endpoint && model);
    }

    #[test]
    fn a_model_is_enabled_only_with_both_settings() {
        assert!(parts(Some("http://127.0.0.1:8080"), Some("m")).enabled());
        assert!(!parts(None, Some("m")).enabled());
        assert!(!parts(Some("http://127.0.0.1:8080"), None).enabled());
        assert!(!parts(None, None).enabled());
    }

    #[test]
    fn a_blank_setting_counts_as_unset() {
        assert!(!parts(Some("  "), Some("m")).enabled());
        assert!(!parts(Some("http://127.0.0.1:8080"), Some(" \t")).enabled());
        assert!(parts(Some(" http://127.0.0.1:8080 "), Some(" m ")).enabled());
    }

    #[test]
    fn a_refused_import_says_what_is_wrong_with_the_file_or_the_key() {
        let refused = |contents: &str, key: &str| {
            let err = import_known_words(contents.into(), key.into()).unwrap_err();
            assert_eq!(err.kind, ErrorKind::Validation);
            err.message
        };
        assert_eq!(
            refused("words = []", "words..mine"),
            "The key path is empty or has an empty segment."
        );
        assert_eq!(
            refused("words = [", "words"),
            "The file is not valid HOCON."
        );
        assert_eq!(
            refused("include \"other.conf\"\nwords = []", "words"),
            "Includes are not followed: import a file without include directives."
        );
        assert_eq!(refused("words = []", "names"), "No value at that key.");
        assert_eq!(refused("words = 1", "words"), "That key is not a list.");
        assert_eq!(
            refused(&"#".repeat((1 << 20) + 1), "words"),
            "The file is too large to import."
        );
        let long = format!("words = [{}]", vec!["1"; 100_001].join(","));
        assert_eq!(refused(&long, "words"), "The list is too large to import.");
    }
}
