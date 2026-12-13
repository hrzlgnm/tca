# Clockodo probe for wayfinder ticket #27

Throwaway probes answering the write-side unknowns in
[Probe Clockodo write unknowns on a trial account](https://github.com/hrzlgnm/tca/issues/27).
Stdlib-only Python; no dependencies. Run it, paste the redacted output back on
the ticket; resolution is recorded there.

## Setup (human)

1. Provision a **trial** Clockodo account. Note the company settings.
2. Ideally add a **non-admin user** (the interesting answers are for plain
   users). Admins bypass edit locks per Clockodo's help center.
3. API key per user: Clockodo → settings → personal API key. Keep it in env
   vars only, never in this repo:

   ```sh
   export CLOCKODO_EMAIL=you@example.com
   export CLOCKODO_API_KEY=...            # never committed/printed by the script
   # optional: export CLOCKODO_EXTERNAL_APP="tca probe <you@example.com>"
   ```

## Run

```sh
cd prototypes/clockodo-probe
python3 probe.py discover                # read-only: /v4/users/me (edit_lock*), picker lists, access/*
python3 probe.py discover                # again with the non-admin user's env vars — compare counts/ids
python3 probe.py overlap --write --cleanup
python3 probe.py editlock --write --cleanup
```

What each answers:

- **discover** — picker access: which customers/projects/services/subprojects
  the user sees by default, plus `/v2/users/{id}/access/customers-projects`
  and `/access/services` (the add-rights maps). Run as admin *and* non-admin;
  withheld items are the diff.
- **overlap** — with company settings set to *disallow overlaps*: entry A
  (09:00–10:00, two days ago) then overlapping B (09:30–10:30). Records HTTP
  status + `code`/`message` if B is rejected. Deletes both afterwards
  (`--cleanup`); probe text is `tca probe - delete me`.
- **editlock** — first set an edit lock for the probe user in Clockodo
  (absolute date, or `edit_lock_period: current_month`). The script reads
  `edit_lock*` from `/v4/users/me`, tries to create an entry the day before
  the lock date, and if that works tries to delete it. Both outcomes and
  their errors are the answer. If no lock is set it exits before writing.

## Safety

- Writes are gated behind `--write` and only ever `POST`/`DELETE /v2/entries`
  for entries the script itself created, on the trial account you pointed it at.
- Output redacts name/email/company/contact values by default. Paste-back is
  still worth an eyeball: error `message`s can quote names.
- Nothing here touches a real account's existing entries.
