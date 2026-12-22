// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Event class vocabulary the week view and its popover share.

import { mdiLock, mdiShieldLock } from '@mdi/js'
import type { EventClass } from '../contract'

/** Every class, in the order the form offers them. */
export const EVENT_CLASSES: EventClass[] = ['public', 'private', 'confidential']

/** The word each class shows. */
export const CLASS_LABEL: Record<EventClass, string> = {
  public: 'Public',
  private: 'Private',
  confidential: 'Confidential',
}

/** The icon each class shows on its card; none for a public Event. */
export const CLASS_ICON: Record<EventClass, string | null> = {
  public: null,
  private: mdiLock,
  confidential: mdiShieldLock,
}

/** The word a card marks a non-public Event with; null for a public one. */
export const classMark = (eventClass: EventClass): string | null =>
  eventClass === 'public' ? null : CLASS_LABEL[eventClass]
