// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { t } from '../i18n/i18n.svelte'

// Clockodo's palette and the customer colors picked here.

/** Clockodo CustomerColor codes, rendered as quiet tints matching its timetable palette. */
export const TIME_CUSTOMER_COLORS = [
  { code: 1, hex: '#ee9163' },
  { code: 2, hex: '#f0d758' },
  { code: 3, hex: '#9de34a' },
  { code: 4, hex: '#39e6ca' },
  { code: 5, hex: '#56c6f9' },
  { code: 6, hex: '#32689a' },
  { code: 7, hex: '#7b4be7' },
  { code: 8, hex: '#fc71d1' },
  { code: 9, hex: '#efa4d5' },
]

// Bit 24 distinguishes local RGB colors from Clockodo's palette codes.
export const timeCustomerColorHex = (code: number | null | undefined) => {
  if (code != null && Number.isInteger(code) && code >= 0x1000000 && code <= 0x1ffffff)
    return `#${(code - 0x1000000).toString(16).padStart(6, '0')}`
  return TIME_CUSTOMER_COLORS.find((color) => color.code === code)?.hex
}

export const timeCustomerColorName = (code: number | null | undefined) => {
  const names: Record<number, string> = t().tracking.colors
  return (code != null ? names[code] : undefined) ?? timeCustomerColorHex(code)
}

export const customTimeCustomerColorCode = (hex: string) => 0x1000000 + parseInt(hex.slice(1), 16)
