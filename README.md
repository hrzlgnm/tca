# <img src="src-tauri/icons/icon.svg" alt="calendar-and-clock icon" width="64"> tca

A beautiful, local-first desktop calendar for CalDAV, built with Tauri 2 and Svelte 5.

> [!WARNING]
> **This project is under development and not finished.** Anything may change at any time without backward compatibility.

## Building

```sh
pnpm install
pnpm tauri dev                          # run the app
pnpm check && pnpm test                 # type-check and Vitest
pnpm format                             # Prettier (CI runs pnpm format:check)
docker compose up -d --wait radicale    # Radicale rig with seeded fixtures, on 127.0.0.1:5233
cargo test --workspace                  # needs the rig; rebuild it with --build after changing fixtures
```
