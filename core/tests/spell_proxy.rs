// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The spelling client talks to the configured model server directly, never
//! through a proxy the environment names (which would see the field's text).

use std::{
    io::{Read, Write},
    net::TcpListener,
    thread,
};

#[test]
fn an_environment_proxy_is_not_used() {
    // This integration test binary is its own process, so these variables
    // cannot disturb other tests.
    //
    // SAFETY: no other thread reads or writes the environment in this binary
    // besides the server thread spawned below, which starts after this.
    unsafe {
        std::env::set_var("HTTP_PROXY", "http://127.0.0.1:1");
        std::env::set_var("http_proxy", "http://127.0.0.1:1");
        std::env::set_var("ALL_PROXY", "http://127.0.0.1:1");
        std::env::set_var("all_proxy", "http://127.0.0.1:1");
        std::env::set_var("NO_PROXY", "");
        std::env::set_var("no_proxy", "");
    }
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = server.local_addr().unwrap();
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let mut buffer = [0_u8; 4096];
        let _ = stream.read(&mut buffer);
        let body = "{\"content\": \"\"}";
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
             Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        stream.write_all(response.as_bytes()).unwrap();
    });
    let config = tca_core::spell::Config::new(format!("http://{address}"), "m");
    assert_eq!(
        tca_core::spell::check(&config, "Das Haus"),
        Some(Vec::new())
    );
}
