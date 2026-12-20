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

/** The symbol each class shows on its card; none for a public Event. */
export const CLASS_SYMBOL: Record<EventClass, string | null> = {
  public: null,
  private: '🔒',
  confidential: '🔐',
}

/** The word a card marks a non-public Event with; null for a public one. */
export const classMark = (eventClass: EventClass): string | null =>
  eventClass === 'public' ? null : CLASS_LABEL[eventClass]

/** Whether an Event of this class may be tracked: only public ones are,
 * so a Private or Confidential Event is never inferred tracked from a
 * covering Time entry, nor offered for booking. */
export const trackableClass = (eventClass: EventClass): boolean => eventClass === 'public'
