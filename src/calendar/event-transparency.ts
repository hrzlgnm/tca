// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The busy/free vocabulary the week view and its popover share.

import { mdiClockOutline } from '@mdi/js'
import type { EventTransparency } from '../contract'

/** Both choices, in the order the form offers them. */
export const EVENT_TRANSPARENCIES: EventTransparency[] = ['busy', 'free']

/** The word each choice shows. */
export const TRANSPARENCY_LABEL: Record<EventTransparency, string> = {
  busy: 'Busy',
  free: 'Free',
}

/** The icon a free Event shows on its card; none for a busy one. */
export const TRANSPARENCY_ICON: Record<EventTransparency, string | null> = {
  busy: null,
  free: mdiClockOutline,
}

/** The word a card marks a free Event with; null for a busy one. */
export const transparencyMark = (transparency: EventTransparency): string | null =>
  transparency === 'free' ? TRANSPARENCY_LABEL.free : null
