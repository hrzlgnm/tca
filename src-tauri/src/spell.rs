// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Spell-check commands (ADR 0009): the optional local-model check. The
//! dictionary path lives in the UI; this only asks a model the user hosts
//! themselves, and never surfaces an error while typing.

use tauri::State;
use tca_core::{contract::SpellingSuggestion, spell};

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
        let read = |name: &str| {
            std::env::var(name)
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        Self {
            endpoint: read("TCA_SPELL_ENDPOINT"),
            model: read("TCA_SPELL_MODEL"),
        }
    }

    fn checker(&self) -> Option<spell::Config> {
        Some(spell::Config::new(
            self.endpoint.clone()?,
            self.model.clone()?,
        ))
    }
}

/// Checks free text with the optional local model. `null` means no model
/// answered (unconfigured, unreachable, slow or erroring), so the UI keeps
/// its dictionary suggestions; a list, even an empty one, is the model's.
#[tauri::command]
pub async fn check_spelling(
    text: String,
    config: State<'_, SpellConfig>,
) -> Result<Option<Vec<SpellingSuggestion>>, ()> {
    let Some(checker) = config.checker() else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || spell::check(&checker, &text))
        .await
        .map_err(|_| ())
}
