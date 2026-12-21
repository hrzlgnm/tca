// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The optional local-model spelling upgrade (ADR 0009): one field-agnostic
//! check against a llama.cpp server the user hosts themselves. Dictionary
//! checking stays in the UI; this only adds context-aware suggestions when a
//! model answers, and every failure (unconfigured, unreachable, slow,
//! erroring, redirecting, unparsable) is simply no answer.
//!
//! The model quotes the text it wants replaced instead of naming character
//! indices: a model cannot count reliably, and an end one off (inclusive
//! instead of exclusive) silently underlined one character too few. The
//! quoted text is resolved against the submitted text here, so the spans the
//! UI receives are exact whatever the model counted.

use std::{collections::HashSet, sync::mpsc, thread, time::Duration};

use serde::Deserialize;
use serde_json::{Value, json};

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
/// slow, erroring, redirecting, or unparsable); `Some` carries its validated
/// suggestions, which may be empty. Suggestions are structural only: spans
/// inside the text, non-overlapping, and never identical to what they replace.
pub fn check(config: &Config, text: &str) -> Option<Vec<SpellingSuggestion>> {
    if text.trim().is_empty() {
        return Some(Vec::new());
    }
    // One deadline covers the whole exchange, headers and body alike; a late
    // answer is simply dropped with the worker that produced it.
    let (send, receive) = mpsc::channel();
    let config = config.clone();
    let text = text.to_owned();
    thread::spawn(move || {
        let _ = send.send(ask(&config, &text));
    });
    receive.recv_timeout(TIMEOUT).ok().flatten()
}

/// The HTTP exchange itself, run off the caller's thread.
fn ask(config: &Config, text: &str) -> Option<Vec<SpellingSuggestion>> {
    let client = reqwest::blocking::Client::builder()
        .timeout(TIMEOUT)
        // A proxy from the environment must not carry the field's text: this
        // client talks to the user's own server, directly.
        .no_proxy()
        // The configured server must not forward the field's text elsewhere.
        .redirect(reqwest::redirect::Policy::none())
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
    answer(&completion.content?, text)
}

/// llama.cpp's completion answer; other fields are not ours to rely on.
#[derive(Deserialize)]
struct Completion {
    /// Missing means a malformed answer, not an empty one.
    content: Option<String>,
}

/// The model is a completion model, so the prompt is a text to continue:
/// a task, the exact answer shape, and the text, with nothing chatty.
fn prompt(text: &str) -> String {
    format!(
        "Correct only the spelling mistakes in the text between <<< and >>>.\n\
Keep its language and script. Leave names, URLs, email addresses, times, \
dates and identifiers alone. Never translate or reword.\n\
Answer with one JSON object per line and nothing else, wrong being the exact \
text to replace, copied from the text, and replacement the corrected text:\n\
{{\"wrong\": \"recieve\", \"replacement\": \"receive\"}}\n\
<<<\n{text}\n>>>\n"
    )
}

/// One line of what the model claims: the text it wants replaced, quoted
/// from the field, and the correction.
#[derive(Deserialize)]
struct Raw {
    wrong: String,
    replacement: String,
}

/// Reads the model's content: a JSON value, or one JSON object per line.
/// `None` means nothing usable was written, so the dictionary's stay.
fn answer(content: &str, text: &str) -> Option<Vec<SpellingSuggestion>> {
    let trimmed = content.trim();
    if trimmed.is_empty() {
        return Some(Vec::new());
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        // Only a list of claims or one claim is an answer; a bare scalar
        // (`null`, a number, a string) is malformed, not an empty answer.
        return match value {
            Value::Array(_) | Value::Object(_) => Some(validate(flatten(value), text)),
            _ => None,
        };
    }
    let values: Vec<Value> = trimmed
        .lines()
        .map(|line| {
            line.trim()
                .trim_start_matches("```json")
                .trim_end_matches("```")
        })
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    if values.is_empty() {
        return None;
    }
    Some(validate(values, text))
}

/// A JSON answer is a list of claims, or a single one.
fn flatten(value: Value) -> Vec<Value> {
    match value {
        Value::Array(values) => values,
        other => vec![other],
    }
}

/// Keeps only claims that are structurally valid suggestions for `text`.
fn validate(values: Vec<Value>, text: &str) -> Vec<SpellingSuggestion> {
    let characters: Vec<char> = text.chars().collect();
    // A model repeats itself: expanding each distinct claim once is enough,
    // and its duplicates would only be dropped as overlaps later.
    let mut claims: HashSet<(String, String)> = HashSet::new();
    let mut found: Vec<SpellingSuggestion> = values
        .into_iter()
        .filter_map(|value| serde_json::from_value::<Raw>(value).ok())
        .filter(|raw| !raw.wrong.trim().is_empty())
        .filter(|raw| raw.wrong != raw.replacement)
        .filter(|raw| !raw.replacement.trim().is_empty())
        .filter(|raw| raw.replacement.chars().count() <= 100)
        .filter(|raw| !raw.replacement.chars().any(char::is_control))
        .filter(|raw| claims.insert((raw.wrong.clone(), raw.replacement.clone())))
        .flat_map(|raw| {
            let replacement = raw.replacement;
            occurrences(&characters, &raw.wrong)
                .into_iter()
                .map(move |(start, end)| SpellingSuggestion {
                    start,
                    end,
                    replacement: replacement.clone(),
                })
        })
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

/// Every token-aligned occurrence of `wrong` in `characters`, as character
/// spans. Only whole tokens count: a quote that also sits inside a longer
/// word (`is` in `this`) would corrupt that word when accepted. At most
/// `MAX_SUGGESTIONS` are collected: one claim can never show more than that,
/// so a repetitive field and a chatty answer cannot allocate work the
/// deadline does not bound.
fn occurrences(characters: &[char], wrong: &str) -> Vec<(usize, usize)> {
    let needle: Vec<char> = wrong.chars().collect();
    let mut found = Vec::new();
    if needle.is_empty() || needle.len() > characters.len() {
        return found;
    }
    for start in 0..=characters.len() - needle.len() {
        if found.len() == MAX_SUGGESTIONS {
            break;
        }
        if characters[start..start + needle.len()] != needle[..] {
            continue;
        }
        let end = start + needle.len();
        let left = !is_word(characters[start]) || start == 0 || !is_word(characters[start - 1]);
        let right =
            !is_word(characters[end - 1]) || end == characters.len() || !is_word(characters[end]);
        if left && right {
            found.push((start, end));
        }
    }
    found
}

/// Whether a character belongs to a word for the boundary check above: a
/// letter or digit, a combining mark, which `is_alphanumeric` does not cover,
/// so a decomposed accent stays part of the word it modifies, or `_`, which
/// joins identifiers as a letter does.
fn is_word(character: char) -> bool {
    character.is_alphanumeric() || character == '_' || is_combining_mark(character)
}

/// The Combining Diacritical Marks blocks, where decomposed accents live.
fn is_combining_mark(character: char) -> bool {
    matches!(
        character,
        '\u{0300}'..='\u{036F}'
            | '\u{1AB0}'..='\u{1AFF}'
            | '\u{1DC0}'..='\u{1DFF}'
            | '\u{20D0}'..='\u{20FF}'
            | '\u{FE20}'..='\u{FE2F}'
    )
}
