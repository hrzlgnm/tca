// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The optional local-model spell check (ADR 0009), at its one public seam:
//! a fake llama.cpp endpoint, never a real model or GPU.

use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::mpsc,
    thread,
};

use tca_core::{contract::SpellingSuggestion, spell};

/// Serves exactly one completion request, answering with `content`.
/// Returns the endpoint and the request the client sent.
fn serve(content: &str) -> (String, mpsc::Receiver<String>) {
    serve_with(
        200,
        &format!(
            "{{\"content\": {}}}",
            serde_json::to_string(content).unwrap()
        ),
    )
}

fn serve_with(status: u16, body: &str) -> (String, mpsc::Receiver<String>) {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    let body = body.to_owned();
    let (send, receive) = mpsc::channel();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        // A test that doesn't inspect the request drops its receiver.
        let _ = send.send(read_request(&mut stream));
        let response = format!(
            "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    (format!("http://{address}"), receive)
}

/// Reads one HTTP request: headers, then the body Content-Length promises.
fn read_request(stream: &mut std::net::TcpStream) -> String {
    let mut request = Vec::new();
    let mut buffer = [0_u8; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        request.extend_from_slice(&buffer[..read]);
        let text = String::from_utf8_lossy(&request);
        if let Some(head) = text.find("\r\n\r\n") {
            let length = text[..head]
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().ok())?
                })
                .unwrap_or(0);
            if request.len() >= head + 4 + length || read == 0 {
                return text.into_owned();
            }
        }
    }
}

fn span(text: &str, suggestion: &SpellingSuggestion) -> String {
    text.chars()
        .skip(suggestion.start)
        .take(suggestion.end - suggestion.start)
        .collect()
}

#[test]
fn a_well_formed_answer_becomes_validated_suggestions() {
    let (endpoint, request) = serve("{\"start\": 12, \"end\": 17, \"replacement\": \"groß\"}");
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
        "{\"start\": 0, \"end\": 3, \"replacement\": \"Der\"}",
        "{\"start\": 40, \"end\": 45, \"replacement\": \"past the end\"}",
        "{\"start\": 4, \"end\": 8, \"replacement\": \"Haus\"}",
        "{\"start\": 12, \"end\": 17, \"replacement\": \"groß\"}",
        "{\"start\": 15, \"end\": 20, \"replacement\": \"overlaps\"}",
        "not json at all",
        "{\"start\": 6, \"end\": 2, \"replacement\": \"backwards\"}",
        "{\"start\": 9, \"end\": 11, \"replacement\": \"\"}",
    ]
    .join("\n");
    let (endpoint, _) = serve(&answer);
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
                start: 12,
                end: 17,
                replacement: "groß".into(),
            },
        ]
    );
}

#[test]
fn spans_count_characters_not_bytes() {
    // "Grüße Weld": ü and ß are multi-byte, so byte offsets would miss.
    let (endpoint, _) = serve("{\"start\": 6, \"end\": 10, \"replacement\": \"Welt\"}");
    let text = "Grüße Weld";
    let suggestions = spell::check(&spell::Config::new(endpoint, "m"), text).unwrap();
    assert_eq!(span(text, &suggestions[0]), "Weld");
}

#[test]
fn a_json_array_answer_is_read_too() {
    let (endpoint, _) = serve("[{\"start\": 0, \"end\": 3, \"replacement\": \"Der\"}]");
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
    let (endpoint, _) = serve_with(500, "{}");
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
    let (endpoint, _) = serve("not json at all");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
    // A completion without its content field is malformed too, not empty.
    let (endpoint, _) = serve_with(200, "{}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
}

#[test]
fn an_empty_or_explicitly_empty_answer_is_a_valid_empty_answer() {
    let (endpoint, _) = serve("");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        Some(Vec::new())
    );
    let (endpoint, _) = serve("[]");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        Some(Vec::new())
    );
}

#[test]
fn a_redirect_is_not_followed() {
    // Where a followed redirect would take the text.
    let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
    elsewhere.set_nonblocking(true).unwrap();
    let elsewhere_url = format!("http://{}", elsewhere.local_addr().unwrap());
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let _ = read_request(&mut stream);
        let response = format!(
            "HTTP/1.1 302 Found\r\nLocation: {elsewhere_url}/steal\r\n\
             Content-Length: 0\r\nConnection: close\r\n\r\n"
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    let endpoint = format!("http://{address}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
    assert!(
        elsewhere.accept().is_err(),
        "the text must not reach another host"
    );
}

#[test]
fn the_deadline_covers_the_whole_answer() {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let _ = read_request(&mut stream);
        // Headers at once, the body only after the deadline.
        stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
                  Content-Length: 20\r\nConnection: close\r\n\r\n",
            )
            .unwrap();
        thread::sleep(std::time::Duration::from_secs(3));
        let _ = stream.write_all(b"{\"content\": \"late\"}");
    });
    let started = std::time::Instant::now();
    let endpoint = format!("http://{address}");
    assert_eq!(
        spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
        None
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(3));
}

#[test]
fn an_unsupported_json_shape_is_no_answer() {
    for content in ["null", "42", "\"hello\"", "true"] {
        let (endpoint, _) = serve(content);
        assert_eq!(
            spell::check(&spell::Config::new(endpoint, "m"), "Das Haus"),
            None,
            "{content}"
        );
    }
}
