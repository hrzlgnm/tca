# <img src="src-tauri/icons/icon.svg" alt="calendar-and-clock icon" width="64"> tca

A beautiful, local-first desktop calendar for CalDAV, built with Tauri 2 and Svelte 5.

> [!WARNING]
> **This project is under development and not finished.** Anything may change at any time without backward compatibility.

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

Development runs — `pnpm tauri dev` (including `--release`) and binaries built by hand with Cargo, debug or release profile — use the development identifier `com.github.hrzlgnm.tca.dev` instead of the release identifier, so they open a separate, empty Store under the development data directory (on Linux: `~/.local/share/com.github.hrzlgnm.tca.dev/`) and never touch the release Store. On Linux they can run side by side with the release app, and their window title reads “tca (dev)”. Deleting the development data directory resets development state; secrets are filed in the keyring under the effective app identifier, so development passwords and API keys never land where the release app reads them (credentials are entered separately in each). The webview's own cache still follows the configured identifier's directory; that is browser storage, not the Store or any secret. Only a `pnpm tauri build` bundle carries the release identifier. Building by hand with the `custom-protocol` feature enabled (`cargo build --features tauri/custom-protocol`) deliberately re-targets the release Store — do not do that against real data.

## Where things live

- `src/`: the Svelte 5 UI. `src-tauri/`: the Tauri app. `core/`: the Rust core (ADR 0001), with the Radicale rig and fixtures in `core/tests/radicale/`.
- [GLOSSARY.md](GLOSSARY.md): domain vocabulary (Account, Calendar, Event, Series, Occurrence, Time entry, …).
- [docs/adr/](docs/adr/): architecture decisions.
- [research/](research/): research behind the decisions (crates, server capabilities, Tauri on Linux).
- The throwaway week-view UI prototype stays on the `prototype/week-view` branch and is never merged. The variants it chose are recorded in [ADR 0008](docs/adr/0008-ui-direction-from-week-view-prototype.md).
- [AGENTS.md](AGENTS.md) and [docs/agents/](docs/agents/): conventions for coding agents.
