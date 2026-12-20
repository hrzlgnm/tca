// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The spelling client talks to the configured model server directly, never
//! through a proxy the environment names (which would see the field's text).

mod support;

use support::http::{Http, Route};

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
    let server = Http::serve([
        Route::new("POST", "/completion", 200, "{\"content\": \"\"}")
            .header("Content-Type", "application/json"),
    ]);
    let config = tca_core::spell::Config::new(server.url().trim_end_matches('/').to_owned(), "m");
    assert_eq!(
        tca_core::spell::check(&config, "Das Haus"),
        Some(Vec::new())
    );
}
