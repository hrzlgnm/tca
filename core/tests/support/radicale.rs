// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The hermetic Radicale rig: `docker compose up -d --wait radicale` serves
//! the seeded fixtures on `127.0.0.1:5233`. Point `TCA_TEST_RADICALE_URL`
//! elsewhere to use another instance, which must serve the same seeds and
//! users.

use std::time::Duration;

/// A handle on the rig's origin.
pub struct Rig {
    base_url: String,
}

/// The rig, from `TCA_TEST_RADICALE_URL` or the compose default.
pub fn rig() -> Rig {
    Rig {
        base_url: std::env::var("TCA_TEST_RADICALE_URL")
            .unwrap_or_else(|_| "http://127.0.0.1:5233".into())
            .trim_end_matches('/')
            .to_owned(),
    }
}

impl Rig {
    /// The origin without a trailing slash, e.g. `http://127.0.0.1:5233`.
    pub fn url(&self) -> &str {
        &self.base_url
    }

    /// [`url`](Self::url) joined with `path`.
    pub fn url_for(&self, path: &str) -> String {
        format!("{}/{}", self.base_url, path.trim_start_matches('/'))
    }

    /// A blocking client with a bounded timeout, so a missing rig fails a
    /// test instead of hanging it.
    pub fn client() -> reqwest::blocking::Client {
        reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .build()
            .unwrap()
    }
}
