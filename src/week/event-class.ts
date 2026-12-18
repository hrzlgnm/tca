// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

// The Event class vocabulary the week view and its popover share.

import type { EventClass } from '../api'

/** Every class, in the order the form offers them. */
export const EVENT_CLASSES: EventClass[] = ['public', 'private', 'confidential']

/** The word each class shows. */
export const CLASS_LABEL: Record<EventClass, string> = {
  public: 'Public',
  private: 'Private',
  confidential: 'Confidential',
}

/** The word a card marks a non-public Event with; null for a public one. */
export const classMark = (eventClass: EventClass): string | null =>
  eventClass === 'public' ? null : CLASS_LABEL[eventClass]
