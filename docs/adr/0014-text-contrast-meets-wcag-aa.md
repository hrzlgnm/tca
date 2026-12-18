# Text contrast meets WCAG AA

tca's text and the parts of the UI that carry meaning must meet WCAG 2.2 AA contrast: **4.5:1 for normal text**, **3:1 for large text** (at least 24px, or 18.66px bold) and **3:1 for non-text UI** that must be perceived (focus outlines, field borders, icons that carry a state). The requirement applies to the colour a token actually resolves to on its real surface, in both the light and the dark theme, not to the token in isolation.

`--muted` is for secondary text only where that pairing passes. A message the user must read at a small size uses `--fg`: the Absence form's span-read status moved there, in its own change, after the muted hint measured below 4.5:1 on the dark surface. The form's remaining muted hint spans are not exempt: like every muted small text, each is checked against its surface, and one that fails moves to a passing colour when its screen is touched.

## Consequences

- Adding a text or UI colour means checking the pairing against its surface in both themes, with a contrast checker; a token that passes on one surface may fail on another.
- Reviews treat low-contrast text as a defect, like a missing label: a hint that cannot be read is not a hint. An existing muted pairing that fails is a bug to fix, not a precedent for new text.
- Focus indicators are part of the requirement: the outline on focused controls, including any container focused programmatically, is checked as non-text UI against 3:1, not treated as decoration.
- There is no automated contrast test; the check is a review with a tool, alongside the existing frontend tests for behaviour.

## Non-goals

- Redesigning the colour tokens or the theme system.
- Automated visual-regression or contrast testing.
- Meeting AAA, or applying AA to decorative text the user never needs to read.
