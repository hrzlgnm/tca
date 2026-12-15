# tca

A beautiful, local-first desktop calendar for CalDAV Events on Nextcloud and SOGo, built with Tauri 2 and Svelte 5, with a read-only lane of Clockodo Time entries beside each day and Time entries booked from Events.

> [!WARNING]
> **If you use the Clockodo Clock, tca is not for you.**
>
> tca never starts or stops your running Clockodo clock, and it will not restart one for you. Booking a Time entry in tca can stop a running clock on Clockodo's side, and neither deleting that entry nor anything else in tca brings the clock back — you would have to restart it in Clockodo yourself. If you track your time with the Clockodo Clock, do not use tca for Time entries.

## Clockodo identification

tca sends `X-Clockodo-External-Application: com.github.hrzlgnm.tca;<your login email>` with every Clockodo request. Clockodo documents this header as `<project>;<project contact email>`; tca deliberately sends the login email of the user who connected the Time tracker instead of a project contact address ([#130](https://github.com/hrzlgnm/tca/issues/130)). Only the `<name>;<email>` shape follows Clockodo's format. This is intended, not a bug to fix.

## Status

The v1 spec is done: every question on the planning map ([#1](https://github.com/hrzlgnm/tca/issues/1), label `wayfinder:map`) is resolved and nothing is left unspecified. Implementation is cut into issues [#28](https://github.com/hrzlgnm/tca/issues/28)–[#46](https://github.com/hrzlgnm/tca/issues/46). The app and CI are scaffolded; features come next.

## Develop

Needs Rust, pnpm, Docker and the WebKitGTK 4.1 dev libraries.

```sh
pnpm install
pnpm tauri dev                          # run the app
pnpm check && pnpm test                 # type-check and Vitest
pnpm format                             # Prettier (CI runs pnpm format:check)
docker compose up -d --wait radicale    # Radicale rig with seeded fixtures, on 127.0.0.1:5233
cargo test --workspace                  # needs the rig; rebuild it with --build after changing fixtures
```

## Where things live

- `src/`: the Svelte 5 UI. `src-tauri/`: the Tauri app. `core/`: the Rust core (ADR 0001), with the Radicale rig and fixtures in `core/tests/radicale/`.
- [GLOSSARY.md](GLOSSARY.md): domain vocabulary (Account, Calendar, Event, Series, Occurrence, Time entry, …).
- [docs/adr/](docs/adr/): architecture decisions.
- [research/](research/): research behind the decisions (crates, server capabilities, Tauri on Linux, Clockodo API).
- [prototypes/clockodo-probe/](prototypes/clockodo-probe/): script that probes the Clockodo API.
- The throwaway week-view UI prototype stays on the `prototype/week-view` branch and is never merged. The variants it chose are recorded in [ADR 0008](docs/adr/0008-ui-direction-from-week-view-prototype.md).
- [AGENTS.md](AGENTS.md) and [docs/agents/](docs/agents/): conventions for coding agents.
