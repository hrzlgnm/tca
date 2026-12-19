// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Known words import (ADR 0009 amendment): the string array at a dotted key
//! path of a HOCON document, read as data and nothing else.
//!
//! The document comes from a file the user picked, so parsing is deliberately
//! closed: substitutions are left unresolved (no environment value can reach
//! the words) and a document with an `include` directive is refused rather
//! than followed, so importing reads nothing but the text it was handed.

use std::collections::{HashMap, HashSet};
use std::fmt;

use hocon::{HoconValue, ParseOptions, ScalarType, TokenKind, parse_string_with_options, tokenize};

/// A picked document beyond this many bytes is refused, never truncated.
const MAX_DOCUMENT_BYTES: usize = 1 << 20;

/// An imported list beyond this many entries is refused, never truncated.
/// It guards parsing only: the stored Known words set itself has no cap.
const MAX_LIST_LEN: usize = 100_000;

/// Why a document yielded no words. Every variant leaves the Known words set
/// untouched; the settings surface shows the message.
#[derive(Debug, PartialEq, Eq)]
pub enum ImportError {
    /// The key path is empty or has an empty segment (`a..b`, `.a`, `a.`).
    EmptyPath,
    /// The document is not HOCON this parser can read.
    Malformed,
    /// The document has an `include` directive. Includes are never followed:
    /// importing must read nothing but the picked file, so such a document is
    /// refused rather than partially read.
    IncludeNotFollowed,
    /// The document parses, but nothing lives at that key path.
    MissingKey,
    /// Something lives at the key path, but it is not a list.
    NotAnArray,
    /// The document is larger than the parse-safety guard allows.
    OversizedDocument,
    /// The list is larger than the parse-safety guard allows.
    OversizedList,
}

impl fmt::Display for ImportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let message = match self {
            Self::EmptyPath => "The key path is empty or has an empty segment.",
            Self::Malformed => "The file is not valid HOCON.",
            Self::IncludeNotFollowed => {
                "Includes are not followed: import a file without include directives."
            }
            Self::MissingKey => "No value at that key.",
            Self::NotAnArray => "That key is not a list.",
            Self::OversizedDocument => "The file is too large to import.",
            Self::OversizedList => "The list is too large to import.",
        };
        formatter.write_str(message)
    }
}

impl std::error::Error for ImportError {}

/// The words of the string array at `key` (a dotted HOCON path such as
/// `spell.knownWords`) in `document`.
///
/// The path resolves through nested objects. Only string entries are taken;
/// entries are trimmed, blank ones skipped, and case-insensitive duplicates
/// collapsed keeping their first spelling.
pub fn import(document: &str, key: &str) -> Result<Vec<String>, ImportError> {
    if document.len() > MAX_DOCUMENT_BYTES {
        return Err(ImportError::OversizedDocument);
    }
    let segments: Vec<&str> = key.split('.').map(str::trim).collect();
    if segments.iter().any(|segment| segment.is_empty()) {
        return Err(ImportError::EmptyPath);
    }
    let path = segments.join(".");
    // Includes are never followed (importing may read only the picked file),
    // so a document carrying an include directive is refused.
    if includes_another_file(document)? {
        return Err(ImportError::IncludeNotFollowed);
    }
    // Phase 1 only: substitutions stay placeholders, and an empty environment
    // means nothing from this process could resolve them anyway.
    let options = ParseOptions::defaults()
        .with_resolve_substitutions(false)
        .with_env(HashMap::new());
    let parsed =
        parse_string_with_options(document, options).map_err(|_| ImportError::Malformed)?;
    let Some(value) = parsed.get(&path) else {
        return Err(ImportError::MissingKey);
    };
    let HoconValue::Array(entries) = value else {
        return Err(ImportError::NotAnArray);
    };
    if entries.len() > MAX_LIST_LEN {
        return Err(ImportError::OversizedList);
    }
    let mut seen = HashSet::new();
    let mut words = Vec::new();
    for entry in entries {
        let HoconValue::Scalar(scalar) = entry else {
            continue;
        };
        if scalar.value_type != ScalarType::String {
            continue;
        }
        let word = scalar.raw.trim();
        if word.is_empty() || !seen.insert(word.to_lowercase()) {
            continue;
        }
        words.push(word.to_owned());
    }
    Ok(words)
}

/// Whether the document carries an `include` directive (any form: a quoted
/// path, `file(...)`, `url(...)`, `classpath(...)`, or wrapped in
/// `required(...)`). A directive starts a member and is followed by its path,
/// so the word `include` as a key or value (`include = 1`, `mode = include`,
/// `[ include ]`) is not one.
fn includes_another_file(document: &str) -> Result<bool, ImportError> {
    let tokens = tokenize(document).map_err(|_| ImportError::Malformed)?;
    // Only an object member can be an include directive: inside an array,
    // `include` is an ordinary element (possibly concatenated with a string).
    let mut containers: Vec<TokenKind> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::LBrace => containers.push(TokenKind::LBrace),
            TokenKind::LBracket => containers.push(TokenKind::LBracket),
            TokenKind::RBrace | TokenKind::RBracket => {
                containers.pop();
            }
            TokenKind::Unquoted if token.value == "include" => {
                if containers.last() == Some(&TokenKind::LBracket) {
                    continue;
                }
                let member_start = match index.checked_sub(1).map(|previous| &tokens[previous]) {
                    None => true,
                    Some(previous) => matches!(
                        previous.kind,
                        TokenKind::Newline | TokenKind::LBrace | TokenKind::Comma
                    ),
                };
                let path_follows = tokens[index + 1..]
                    .iter()
                    .find(|next| next.kind != TokenKind::Newline)
                    .is_some_and(|next| {
                        matches!(
                            next.kind,
                            TokenKind::QuotedString
                                | TokenKind::TripleQuotedString
                                | TokenKind::Unquoted
                        )
                    });
                if member_start && path_follows {
                    return Ok(true);
                }
            }
            _ => {}
        }
    }
    Ok(false)
}
