# tca

A beautiful, local-first desktop calendar for CalDAV Events on Nextcloud and SOGo, built with Tauri 2 and Svelte 5, with a read-only lane of Clockodo Time entries beside each day and Time entries booked from Events.

## Status

The v1 spec is done: every question on the planning map ([#1](https://github.com/hrzlgnm/tca/issues/1), label `wayfinder:map`) is resolved and nothing is left unspecified. Implementation is next, cut into issues [#28](https://github.com/hrzlgnm/tca/issues/28)–[#46](https://github.com/hrzlgnm/tca/issues/46), starting with scaffolding the app and CI. No application code exists yet.

## Where things live

- [GLOSSARY.md](GLOSSARY.md): domain vocabulary (Account, Calendar, Event, Series, Occurrence, Time entry, …).
- [docs/adr/](docs/adr/): architecture decisions.
- [research/](research/): research behind the decisions (crates, server capabilities, Tauri on Linux, Clockodo API).
- [prototypes/clockodo-probe/](prototypes/clockodo-probe/): script that probes the Clockodo API.
- The throwaway week-view UI prototype stays on the `prototype/week-view` branch and is never merged. The variants it chose are recorded in [ADR 0008](docs/adr/0008-ui-direction-from-week-view-prototype.md).
- [AGENTS.md](AGENTS.md) and [docs/agents/](docs/agents/): conventions for coding agents.
