# Form controls wear the app's field style, not the platform's

Every control the user types or picks into is styled as one of tca's fields, from the tokens in `src/tokens.css`, rather than left as the platform's bare widget. A choice that opens a menu is the app's own listbox, never a native menu (`<select>`, `<datalist>`, an autocomplete popup): `src/shared/ListPicker.svelte` for a picker, and an inline chip listbox for a field that also takes free text, so the rows, active treatment and colours are the app's. Native elements remain for what the platform does well and cannot be restyled away: `<input>` and `<textarea>` text entry, and date and time fields. Those are dressed to match: a border at the app's radius, the app's font and size. A border that identifies a field or control uses `--muted`, which meets ADR 0014's 3:1 non-text contrast on `--surface`; the palette's boundary against the scrim uses `--fg`; `--line2` stays for decorative dividers and fills. The accent-tinted hover border, focus ring and active-row treatment belong to the app-drawn controls (the listbox trigger and buttons), which is where a new choice gets them; a focus ring must be a solid accent meeting ADR 0014's 3:1.

The Event form's Class and Category choices made the case: a bare `<select>` looked like a control from another application next to Location and Description, a restyled select still opened a native menu, and the Category datalist's popup was the browser's. Both now use the app's own listbox.

## The rule

- A new form control reuses the field language already in the app before inventing one; `ListPicker` is the reference for a choice, the Reminder and Reply buttons for a small inline choice.
- A choice that opens a menu is the app's own listbox, never a native menu (`<select>`, `<datalist>`): `ListPicker` for a picker, an inline chip listbox for a field that also takes free text. That is what keeps the rows, the active treatment and the Calendar colours in the app's hands.
- The style lives beside the component that uses it. A style both need moves into a shared component or module, never copied.
- Native semantics stay: `ListPicker` is a select-only combobox to a screen reader, and text, date and time fields stay native inputs.

## Consequences

- The look is consistent across the week view, the popover and the Accounts and Time settings; a review checks new controls against it.
- Styling is not a substitute for accessibility: labels, focus, roles and contrast still come first (ADR 0014).
- There is no screenshot or visual regression test; the check is a person looking at the control, plus the usual frontend tests for its behaviour.

## Non-goals

- Restyling the platform's own popup menus beyond what CSS allows.
- Removing native controls wholesale in favour of hand-built widgets.
- Redesigning the design tokens themselves.
