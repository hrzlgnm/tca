// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Shared test scaffolding: one HTTP fake and a DAV adapter over it.
//!
//! Included with `mod support;` by the integration tests. Not every test
//! target uses every helper, hence the file-wide `dead_code` allowance.

#![allow(dead_code)]

pub mod dav;
pub mod http;
pub mod radicale;

#[allow(unused_imports)]
pub use http::{Handle, Http, RawRequests, Reply, Request, Route};
