# Form controls wear the app's field style, not the platform's

Every control the user types or picks into is styled as one of tca's fields, from the tokens in `src/tokens.css`, rather than left as the platform's bare widget. A choice that opens a menu is the app's own listbox (`src/week/ListPicker.svelte`), never a native `<select>`, so its rows, active treatment and colours are the app's. Native elements remain for what the platform does well and cannot be restyled away: `<input>` and `<textarea>` text entry, and date and time fields. Those are dressed to match: a `--line2` border at the app's radius, the app's font and size, an accent-tinted hover border and focus ring.

The Event form's Class choice made the case twice: a bare `<select>` looked like a control from another application next to Location, Description and the Calendar picker, and a restyled select still opened a native menu. The Class field now uses the same in-app listbox as the Calendar.

## The rule

- A new form control reuses the field language already in the app before inventing one; `ListPicker` is the reference for a choice, the Reminder and Reply buttons for a small inline choice.
- A choice that opens a menu is `ListPicker`, never a native `<select>`: that is what keeps the rows, the active treatment and the Calendar colours in the app's hands.
- The style lives beside the component that uses it. A style both need moves into a shared component or module, never copied.
- Native semantics stay: `ListPicker` is a select-only combobox to a screen reader, and text, date and time fields stay native inputs.

## Consequences

- The look is consistent across the week view, the popover and the Accounts and Time settings; a review checks new controls against it.
- Styling is not a substitute for accessibility: labels, focus, roles and contrast still come first.
- There is no screenshot or visual regression test; the check is a person looking at the control, plus the usual frontend tests for its behaviour.

## Non-goals

- Restyling the platform's own popup menus beyond what CSS allows.
- Removing native controls wholesale in favour of hand-built widgets.
- Redesigning the design tokens themselves.
