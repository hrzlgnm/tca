// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// One choice in an in-app listbox.

export interface Choice<T> {
  value: T
  label: string
  /** A swatch before the label, when the choice has a colour. */
  color?: string
}
