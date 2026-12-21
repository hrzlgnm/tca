// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

import { CALENDAR_COLORS } from '../contract'

/** Whether a colour is one of the swatches; any other is a custom one. */
export const isPreset = (color: string | undefined) =>
  CALENDAR_COLORS.some((swatch) => swatch.hex === color)
