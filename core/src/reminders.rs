// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Reminder planning and delivery policy (#387).

use jiff::Timestamp;

/// The delivery window for a tick that woke at `now` for `next_trigger`.
/// The start never runs past `now`, so the range never inverts (a backward
/// clock jump leaves it empty until the clock catches up). The end reaches
/// the whole trigger second, since a hidden half-open window ending at `T`
/// would skip the very Reminder at `T`; a trigger ahead of `now` (a
/// backward jump) extends nothing, so no future Reminder is delivered early.
pub fn window(
    previous: Timestamp,
    now: Timestamp,
    next_trigger: Option<Timestamp>,
) -> (Timestamp, Timestamp) {
    let from = previous.min(now);
    let to = match next_trigger {
        Some(trigger) if trigger <= now => (trigger + jiff::SignedDuration::from_secs(1)).max(now),
        _ => now,
    };
    (from, to)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_woken_window_covers_the_trigger_second_and_never_the_future() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let t = at("2026-12-16T18:00:00Z");
        // Woken for T: the window must include second T.
        assert_eq!(
            window(at("2026-12-16T17:59:40Z"), t, Some(t)),
            (at("2026-12-16T17:59:40Z"), at("2026-12-16T18:00:01Z"))
        );
        // Woken late: nothing beyond now.
        assert_eq!(
            window(
                at("2026-12-16T17:59:40Z"),
                at("2026-12-16T18:00:05Z"),
                Some(t)
            ),
            (at("2026-12-16T17:59:40Z"), at("2026-12-16T18:00:05Z"))
        );
        // A backward clock jump: the trigger is ahead again, so the window
        // stays empty instead of delivering it early.
        assert_eq!(
            window(
                at("2026-12-16T18:01:40Z"),
                t,
                Some(at("2026-12-16T18:01:40Z"))
            ),
            (t, t)
        );
        // No trigger: plan up to now.
        assert_eq!(
            window(at("2026-12-16T17:59:40Z"), t, None),
            (at("2026-12-16T17:59:40Z"), t)
        );
    }
}
