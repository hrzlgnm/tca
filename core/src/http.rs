// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The HTTP client both domains' servers are reached with.

use std::time::Duration;

use reqwest::blocking::Client;

/// An HTTP client for one server: strict TLS, no automatic redirects.
pub(crate) fn client() -> Client {
    Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .build()
        .expect("the TLS backend initialises")
}
