// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// Clockodo's palette and the customer colors picked here.

/** Clockodo CustomerColor codes, rendered as quiet tints matching its timetable palette. */
export const TIME_CUSTOMER_COLORS = [
  { code: 1, name: 'Blood orange', hex: '#ee9163' },
  { code: 2, name: 'Sunflower', hex: '#f0d758' },
  { code: 3, name: 'Light green', hex: '#9de34a' },
  { code: 4, name: 'Caribbean', hex: '#39e6ca' },
  { code: 5, name: 'Sky', hex: '#56c6f9' },
  { code: 6, name: 'Brand blue', hex: '#32689a' },
  { code: 7, name: 'Blue-purple', hex: '#7b4be7' },
  { code: 8, name: 'Magenta', hex: '#fc71d1' },
  { code: 9, name: 'Chewing gum', hex: '#efa4d5' },
]

// Bit 24 distinguishes local RGB colors from Clockodo's palette codes.
export const timeCustomerColorHex = (code: number | null | undefined) => {
  if (code != null && Number.isInteger(code) && code >= 0x1000000 && code <= 0x1ffffff)
    return `#${(code - 0x1000000).toString(16).padStart(6, '0')}`
  return TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.hex
}

export const timeCustomerColorName = (code: number | null | undefined) =>
  TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.name ?? timeCustomerColorHex(code)

export const customTimeCustomerColorCode = (hex: string) => 0x1000000 + parseInt(hex.slice(1), 16)
