# Pending changes are intents, replayed onto the server's copy

A local edit is applied to the store at once, and what is queued for the server is the user's intent ("move this Occurrence +1h, scope this one", "Reply accepted to all", "Split at X"), not the finished body. When pushed, the intent is re-applied to the freshest server copy, so a 412 normally means re-fetch, replay and PUT again rather than a Conflict. We chose this over queuing bodies with a base ETag, which turns every concurrent edit (and every server-side body rewrite) into a Conflict for the user to resolve.

## Consequences

- A Conflict arises only when an intent no longer applies (its Occurrence or Event is gone, or the Event became read-only); when both sides changed the same field, tca's replay wins silently.
- A Conflict holds back the later changes to its Event until the user settles it. Deleting the whole Event settles it too: the deleted Event is no longer shown, so nobody could (#790). The delete passes the Conflict and drops it once it has landed, not before, because the user may still take the delete back. What was queued in between goes with it. A Conflict still holds the delete back when it comes from a Split or a Move, which may be half done on the server, or belongs to an Undo.
- A Reply names the Event it answers by UID (and the Occurrence by RECURRENCE-ID), not by href: href is a transport address, and the server may reuse it for another Invitation. Replay checks the fresh copy still carries that UID before applying; a copy that is no longer the answered Event drops the Reply without a PUT, as a gone Invitation's does. Payloads queued before the UID was carried decode with an empty one, and replay against the href alone as before.
- After every successful PUT the core GETs the resource and stores the server's bytes and ETag, because servers rewrite bodies (and Nextcloud may omit the ETag). Byte-faithfulness (ADR 0003) applies to what tca sends.
- A Split is one Pending change with two writes: truncate first (`If-Match`), then create under a new UID and href (`If-None-Match: *`), retried until confirmed; a 412 on the truncate sends neither. This order never duplicates Occurrences.
- Intents never expire, and edit logic is shared between the local apply and the replay, behind the iCalendar seam.
