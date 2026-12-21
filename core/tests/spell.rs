// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The optional local-model spell check (ADR 0009), at its one public seam:
//! a fake llama.cpp endpoint, never a real model or GPU.

mod support;

use std::sync::mpsc;

use support::http::{Handle, Http, Reply, Route};
use tca_core::{contract::SpellingSuggestion, spell};

/// Serves exactly one completion request, answering with `content`.
/// Returns the endpoint, the request the client sent and the running fake.
fn serve(content: &str) -> (String, mpsc::Receiver<String>, Handle) {
    serve_with(
        200,
        &format!(
            "{{\"content\": {}}}",
            serde_json::to_string(content).unwrap()
        ),
    )
}

fn serve_with(status: u16, body: &str) -> (String, mpsc::Receiver<String>, Handle) {
    let (send, receive) = mpsc::channel();
    let body = body.to_owned();
    let server = Http::serve_with(move |exchange| {
        // A test that doesn't inspect the request drops its receiver.
        let _ = send.send(exchange.request().raw().to_owned());
        Some(Reply::new(status, body.clone()).header("Content-Type", "application/json"))
    });
    (
        server.url().trim_end_matches('/').to_owned(),
        receive,
        server,
    )
}

fn span(text: &str, suggestion: &SpellingSuggestion) -> String {
    text.chars()
        .skip(suggestion.start)
        .take(suggestion.end - suggestion.start)
        .collect()
}

#[test]
fn a_well_formed_answer_becomes_validated_suggestions() {
    let (endpoint, request, _server) = serve("{\"wrong\": \"gross\", \"replacement\": \"groß\"}");
    let text = "Das Haus is gross";
    let suggestions = spell::check(&spell::Config::new(endpoint, "test-model"), text).unwrap();
    assert_eq!(
        suggestions,
        vec![SpellingSuggestion {
            start: 12,
            end: 17,
            replacement: "groß".into(),
        }]
    );
    assert_eq!(span(text, &suggestions[0]), "gross");
    let request = request.recv().unwrap();
    assert!(request.starts_with("POST /completion "), "{request}");
    assert!(request.contains("\"model\":\"test-model\""), "{request}");
    assert!(request.contains("Das Haus is gross"), "{request}");
}

#[test]
fn only_structurally_valid_claims_survive() {
    let answer = [
        "{\"wrong\": \"Das\", \"replacement\": \"Der\"}",
        "{\"wrong\": \"nowhere in the text\", \"replacement\": \"past the end\"}",
        "{\"wrong\": \"Haus\", \"replacement\": \"Haus\"}",
        "{\"wrong\": \"gross\", \"replacement\": \"groß\"}",
        "{\"wrong\": \"Haus is\", \"replacement\": \"overlaps\"}",
        "{\"wrong\": \"is\", \"replacement\": \"sind\"}",
        "not json at all",
        "{\"wrong\": \"\", \"replacement\": \"empty\"}",
        "{\"wrong\": \"is\", \"replacement\": \"\"}",
        "{\"wrong\": \"Haus\", \"replacement\": \"\\u0000\"}",
        &format!(
            "{{\"wrong\": \"Haus\", \"replacement\": \"{}\"}}",
            "x".repeat(101)
        ),
    ]
    .join("\n");
    let (endpoint, _, _server) = serve(&answer);
    let suggestions =
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus is gross").unwrap();
    assert_eq!(
        suggestions,
        vec![
            SpellingSuggestion {
                start: 0,
                end: 3,
                replacement: "Der".into(),
            },
            SpellingSuggestion {
                start: 4,
                end: 11,
                replacement: "overlaps".into(),
            },
            SpellingSuggestion {
                start: 12,
                end: 17,
                replacement: "groß".into(),
            },
        ]
    );
}

#[test]
fn a_quote_inside_a_longer_word_is_not_flagged() {
    // "is" is a word of its own, but also letters of "This": only the whole
    // token is a mistake, so only it is flagged.
    let (endpoint, _, _server) = serve("{\"wrong\": \"is\", \"replacement\": \"was\"}");
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), "This is fine").unwrap();
    assert_eq!(
        suggestions,
        vec![SpellingSuggestion {
            start: 5,
            end: 7,
            replacement: "was".into(),
        }]
    );
}

#[test]
fn every_token_aligned_occurrence_is_flagged() {
    let (endpoint, _, _server) = serve("{\"wrong\": \"Haus\", \"replacement\": \"Hauss\"}");
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), "Haus, Haus").unwrap();
    assert_eq!(
        suggestions,
        vec![
            SpellingSuggestion {
                start: 0,
                end: 4,
                replacement: "Hauss".into(),
            },
            SpellingSuggestion {
                start: 6,
                end: 10,
                replacement: "Hauss".into(),
            },
        ]
    );
}

#[test]
fn a_quote_inside_a_decomposed_word_is_not_flagged() {
    // U+0301 combines with the `e` before it: the second word is one token,
    // so correcting the first must not leave the second's accent behind.
    let (endpoint, _, _server) = serve("{\"wrong\": \"cafe\", \"replacement\": \"café\"}");
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), "cafe cafe\u{301}").unwrap();
    assert_eq!(
        suggestions,
        vec![SpellingSuggestion {
            start: 0,
            end: 4,
            replacement: "café".into(),
        }]
    );
}

#[test]
fn one_claim_never_yields_more_than_the_list_can_show() {
    // Far more matches than the answer holds: exactly the cap comes back.
    let text = "Haus ".repeat(60);
    let (endpoint, _, _server) = serve("{\"wrong\": \"Haus\", \"replacement\": \"Hauss\"}");
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), &text).unwrap();
    assert_eq!(suggestions.len(), 50);
}

#[test]
fn a_quote_inside_an_identifier_is_not_flagged() {
    // `_` joins identifiers like a letter: `is` in `notes_is_missing` is not
    // a word of its own.
    let (endpoint, _, _server) = serve("{\"wrong\": \"is\", \"replacement\": \"was\"}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "notes_is_missing"),
        Some(Vec::new())
    );
}

#[test]
fn spans_count_characters_not_bytes() {
    // "Grüße Weld": ü and ß are multi-byte, so byte offsets would miss.
    let (endpoint, _, _server) = serve("{\"wrong\": \"Weld\", \"replacement\": \"Welt\"}");
    let text = "Grüße Weld";
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), text).unwrap();
    assert_eq!(span(text, &suggestions[0]), "Weld");
}

#[test]
fn a_json_array_answer_is_read_too() {
    let (endpoint, _, _server) = serve("[{\"wrong\": \"Das\", \"replacement\": \"Der\"}]");
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), "Das Haus").unwrap();
    assert_eq!(suggestions.len(), 1);
    assert_eq!(suggestions[0].replacement, "Der");
}

#[test]
fn an_unreachable_endpoint_is_no_answer_not_an_error() {
    // Port 1 refuses immediately: the model is simply not there.
    assert_eq!(
        spell::check(&spell::Config::new("http://127.0.0.1:1", "m"), "Das Haus"),
        None
    );
}

#[test]
fn a_failing_server_is_no_answer_not_an_error() {
    let (endpoint, _, _server) = serve_with(500, "{}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
}

#[test]
fn an_empty_text_asks_nothing() {
    // No server is started: an empty field must not need one.
    let config = spell::Config::new("http://127.0.0.1:1", "m");
    assert_eq!(spell::check(&config, "   "), Some(Vec::new()));
}

#[test]
fn a_malformed_answer_is_no_answer() {
    let (endpoint, _, _server) = serve("not json at all");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
    // A completion without its content field is malformed too, not empty.
    let (endpoint, _, _server) = serve_with(200, "{}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
}

#[test]
fn an_empty_or_explicitly_empty_answer_is_a_valid_empty_answer() {
    let (endpoint, _, _server) = serve("");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        Some(Vec::new())
    );
    let (endpoint, _, _server) = serve("[]");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        Some(Vec::new())
    );
}

#[test]
fn a_redirect_is_not_followed() {
    // Where a followed redirect would take the text.
    let elsewhere = Http::serve([]);
    let server = Http::serve([Route::new("POST", "/completion", 302, "").header(
        "Location",
        format!("{}/steal", elsewhere.url().trim_end_matches('/')),
    )]);
    assert_eq!(
        spell::check(
            &spell::Config::new(server.url().trim_end_matches('/').to_owned(), "m"),
            "Das Haus"
        ),
        None
    );
    assert!(
        elsewhere.unscripted().is_err(),
        "the text must not reach another host"
    );
}

#[test]
fn the_deadline_covers_the_whole_answer() {
    // Headers at once, the body only after the deadline.
    let server = Http::serve([
        Route::new("POST", "/completion", 200, "{\"content\": \"late\"}")
            .header("Content-Type", "application/json")
            .body_after(std::time::Duration::from_secs(3)),
    ]);
    let started = std::time::Instant::now();
    assert_eq!(
        spell::check(
            &spell::Config::new(server.url().trim_end_matches('/').to_owned(), "m"),
            "Das Haus"
        ),
        None
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn an_unsupported_json_shape_is_no_answer() {
    for content in ["null", "42", "\"hello\"", "true"] {
        let (endpoint, _, _server) = serve(content);
        assert_eq!(
            spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
            None,
            "{content}"
        );
    }
}
