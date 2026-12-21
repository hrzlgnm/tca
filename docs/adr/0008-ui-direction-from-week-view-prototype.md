# UI direction from the week-view prototype: C, X+Z, L3, T3

The week view, Event editing, the Time entry lane and the tracking dialog were decided by trying variants of each in a throwaway Tauri 2 prototype, judged in a real WebKitGTK 2.54 window. The four results are recorded here so they do not depend on the prototype branch.

- **Week view: variant C (full-bleed focus, command palette).** The grid fills the window with no sidebar. A command palette and a mini-month popover handle navigation. Today's column is weighted 1.5× and weekend columns 0.72×. Events are floating cards: two overlapping Events are stacked, and three or more sit side by side, because a third stacked card was too cramped. Geist with a violet accent, with light and dark treated as equals. Nothing from variants A or B was kept.
- **Editing: X + Z.** X's popover on the card is the only place to view and edit an Event. Z's keyboard model handles selection (`Tab`), moves (`Alt+arrows`) and single-key actions, and `Enter` opens the popover. Variant Y (a side sheet plus an agenda panel) was rejected, so v1 has no agenda panel.
- **Time entry lane: L3 (planned vs tracked).** A lane takes about 36% of the width, only on days that have entries. Time entries are drawn at their exact times and never snapped to the quarter-hour grid. Back-to-back entries merge into runs tinted by project, and each run shows its start–end and duration. Amber "not tracked" hatching sits under Events that have no entry. The day header shows tracked against planned time.
- **Tracking dialog: T3 (confirm or change).** When a Tracking mapping exists, a one-line confirm appears at the card with its text editable: outside a field, `Enter` books and `c` changes the Customer (inside the editable text, `Enter` is a newline and `c` a letter). With no mapping, or after `c`, T1's stepper picker opens (customer → project → subproject, if any → service). A ✓ on the card marks an Event as tracked.

## Consequences

- WebKitGTK performance was judged acceptable for this design, so Tauri 2 stays. It remains the main UI risk to watch as real data arrives.
- Every action needs a keyboard path that goes through the palette or Z's single-key model. No form other than the popover edits Events.
- The prototype code stays on the `prototype/week-view` branch and is never merged. Its `VERDICT*.md` files are superseded by this ADR.
- Decisions: [week view (#6)](https://github.com/hrzlgnm/tca/issues/6), [editing (#12)](https://github.com/hrzlgnm/tca/issues/12), [Time entry lane (#16)](https://github.com/hrzlgnm/tca/issues/16), [tracking dialog (#18)](https://github.com/hrzlgnm/tca/issues/18).
