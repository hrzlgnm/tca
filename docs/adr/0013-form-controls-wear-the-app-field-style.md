# Form controls wear the app's field style, not the platform's

Every control the user types or picks into is styled as one of tca's fields, from the tokens in `src/tokens.css`, rather than left as the platform's bare widget. A native element is still preferred where it carries the semantics, keyboard handling and menu the platform does well (`<select>`, `<input type="date">`, `<textarea>`), but it is dressed to match: the frame of the Calendar picker, a `--line2` border at the app's radius, the app's font and size, a `▾` chevron where it opens a menu, an accent-tinted hover border and focus ring, and option rows on `--surface`/`--fg` so a dark theme reads.

The Event form's Class choice made the case: a bare `<select>` beside its label looked like a control from another application next to Location, Description and the Calendar picker. The fix kept the native select and gave it the app's frame and chevron.

## The rule

- A new form control reuses the field language already in the app before inventing one; the Calendar picker's frame is the reference for a picker, the Reminder and Reply buttons for a small choice.
- Reach for the in-app listbox (as `CalendarPicker` does) when a native menu cannot carry what the choice needs, such as the Calendar colours.
- The style lives beside the component that uses it. A style both need moves into a shared component or module, never copied.
- Native semantics stay: a styled select is still a select to a screen reader and to the keyboard.

## Consequences

- The look is consistent across the week view, the popover and the Accounts and Time settings; a review checks new controls against it.
- Styling is not a substitute for accessibility: labels, focus, roles and contrast still come first.
- There is no screenshot or visual regression test; the check is a person looking at the control, plus the usual frontend tests for its behaviour.

## Non-goals

- Restyling the platform's own popup menus beyond what CSS allows.
- Removing native controls wholesale in favour of hand-built widgets.
- Redesigning the design tokens themselves.
