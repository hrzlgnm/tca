// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The one way tca locks a mutex: poisoning is ignored, since a panic
//! elsewhere must not take the Store down with it.

use std::sync::{Mutex, MutexGuard};

/// Locks `mutex`, ignoring poisoning.
pub fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}
