// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The optional local-model spelling upgrade (ADR 0009): one field-agnostic
//! check against a llama.cpp server the user hosts themselves. Dictionary
//! checking stays in the UI; this only adds context-aware suggestions when a
//! model answers, and every failure (unconfigured, unreachable, slow,
//! erroring, unparsable) is simply no answer.

use std::time::Duration;

use serde::Deserialize;
use serde_json::json;

use crate::contract::SpellingSuggestion;

/// A llama.cpp server under the user's own control, and the model to name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    pub endpoint: String,
    pub model: String,
}

impl Config {
    pub fn new(endpoint: impl Into<String>, model: impl Into<String>) -> Self {
        Self {
            endpoint: endpoint.into(),
            model: model.into(),
        }
    }
}

/// A check must never hold editing up: answers later than this are dropped.
const TIMEOUT: Duration = Duration::from_secs(2);

/// Enough for a field's worth of corrections, small enough to stay quick.
const MAX_TOKENS: u16 = 256;

/// At most this many suggestions come back, however chatty the model.
const MAX_SUGGESTIONS: usize = 50;

/// Asks the configured model to check `text`.
///
/// `None` means the model gave no usable answer (not configured, unreachable,
/// slow, erroring, or unparsable); `Some` carries its validated suggestions,
/// which may be empty. Suggestions are structural only: spans inside the
/// text, non-overlapping, and never identical to what they replace.
pub fn check(config: &Config, text: &str) -> Option<Vec<SpellingSuggestion>> {
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        .build()
        .ok()?;
    let url = format!("{}/completion", config.endpoint.trim_end_matches('/'));
    let response = client
        .post(url)
        .json(&json!({
            "model": config.model,
            "prompt": prompt(text),
            "n_predict": MAX_TOKENS,
            "temperature": 0.0,
            "stop": ["\n\n"],
        }))
        .send()
        .ok()?;
    if !response.status().is_success() {
        return None;
    }
    let completion: Completion = response.json().ok()?;
    Some(parse(&completion.content, text))
}

/// llama.cpp's completion answer; other fields are not ours to rely on.
#[derive(Deserialize)]
struct Completion {
    #[serde(default)]
    content: String,
}

/// The model is a completion model, so the prompt is a text to continue:
/// a task, the exact answer shape, and the text, with nothing chatty.
fn prompt(text: &str) -> String {
    format!(
        "Correct only the spelling mistakes in the text between <<< and >>>.\n\
Keep its language and script. Leave names, URLs, email addresses, times, \
dates and identifiers alone. Never translate or reword.\n\
Answer with one JSON object per line and nothing else, \
start and end being character indices into the text:\n\
{{\"start\": 0, \"end\": 3, \"replacement\": \"fixed\"}}\n\
<<<\n{text}\n>>>\n"
    )
}

/// One line of what the model claims.
#[derive(Deserialize)]
struct Raw {
    start: usize,
    end: usize,
    replacement: String,
}

/// What the model wrote: a JSON array, one object, or object lines.
fn claims(answer: &str) -> Vec<Raw> {
    let trimmed = answer.trim();
    let whole = serde_json::from_str::<serde_json::Value>(trimmed).ok();
    match whole {
        Some(serde_json::Value::Array(values)) => values
            .into_iter()
            .filter_map(|value| serde_json::from_value(value).ok())
            .collect(),
        Some(value @ serde_json::Value::Object(_)) => {
            serde_json::from_value(value).ok().into_iter().collect()
        }
        _ => answer
            .lines()
            .map(|line| {
                line.trim()
                    .trim_start_matches("```json")
                    .trim_end_matches("```")
            })
            .filter(|line| line.starts_with('{'))
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect(),
    }
}

/// Keeps only claims that are structurally valid suggestions for `text`.
fn parse(answer: &str, text: &str) -> Vec<SpellingSuggestion> {
    let characters: Vec<char> = text.chars().collect();
    let span = |start: usize, end: usize| characters[start..end].iter().collect::<String>();
    let mut found: Vec<SpellingSuggestion> = claims(answer)
        .into_iter()
        .filter(|raw| raw.start < raw.end && raw.end <= characters.len())
        .filter(|raw| !raw.replacement.trim().is_empty())
        .filter(|raw| raw.replacement.chars().count() <= 100)
        .filter(|raw| !raw.replacement.chars().any(char::is_control))
        .map(|raw| SpellingSuggestion {
            start: raw.start,
            end: raw.end,
            replacement: raw.replacement,
        })
        .filter(|suggestion| suggestion.replacement != span(suggestion.start, suggestion.end))
        .collect();
    found.sort_by_key(|suggestion| (suggestion.start, suggestion.end));
    // Overlaps are ambiguous: the first claim wins, the rest are dropped.
    let mut kept: Vec<SpellingSuggestion> = Vec::new();
    for suggestion in found {
        if kept.last().is_none_or(|last| suggestion.start >= last.end) {
            kept.push(suggestion);
        }
    }
    kept.truncate(MAX_SUGGESTIONS);
    kept
}
