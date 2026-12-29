[![Scc Count Badge](https://sloc.xyz/github/hrzlgnm/tca)](https://github.com/hrzlgnm/tca)
![GitHub Downloads (all assets, all releases)](https://img.shields.io/github/downloads/hrzlgnm/tca/total)
[![GitHub Downloads (all assets, latest release)](https://img.shields.io/github/downloads/hrzlgnm/tca/latest/total)](https://github.com/hrzlgnm/tca/releases/latest)
[![GitHub Release](https://img.shields.io/github/v/release/hrzlgnm/tca)](https://github.com/hrzlgnm/tca/releases/latest)
[![GitHub Release Date](https://img.shields.io/github/release-date/hrzlgnm/tca)](https://github.com/hrzlgnm/tca/releases/latest)
[![AUR Version of tca-calendar](https://img.shields.io/aur/version/tca-calendar?label=tca-calendar)](https://aur.archlinux.org/packages/tca-calendar)
[![AUR Version of tca-calendar-bin](https://img.shields.io/aur/version/tca-calendar-bin?label=tca-calendar-bin)](https://aur.archlinux.org/packages/tca-calendar-bin)
[![License: MIT](https://img.shields.io/github/license/hrzlgnm/tca)](https://github.com/hrzlgnm/tca/blob/main/LICENSE)
[![Build Status](https://img.shields.io/github/actions/workflow/status/hrzlgnm/tca/ci.yml?branch=main)](https://github.com/hrzlgnm/tca/actions/workflows/ci.yml?query=branch%3Amain)
[![Test Coverage](https://codecov.io/gh/hrzlgnm/tca/branch/main/graph/badge.svg)](https://codecov.io/gh/hrzlgnm/tca)

# <img src="src-tauri/icons/icon.svg" alt="calendar-and-clock icon" width="64"> tca

A beautiful, local-first desktop calendar for CalDAV, built with Tauri 2 and Svelte 5.

> [!WARNING]
> **This project is under development and not finished.** Anything may change at any time without backward compatibility.

## clocko:do

> **If you use the clocko:do Clock, tca is not for you.**
>
> Booking a Time entry in tca can stop your running clock in clocko:do. tca can't start it again, and deleting the entry doesn't bring it back: you have to restart it in clocko:do yourself.

tca can connect to a [clocko:do](https://www.clockodo.com/) account with your login email and personal API key, which you find in clocko:do under Personal data. The key is kept in your system's keyring. With it you can:

- see your Time entries, Absences and Nonbusiness days beside your Events, and your Target hours for the week
- book Time entries, from an Event or without one, and edit, move or delete them
- book Absences
- set a color, a default Project and a default Service per Customer

tca is not an official clocko:do app and is not affiliated with clocko:do.

## Installing

tca runs on 64-bit x86 Linux.

- **Ubuntu 26.04 or newer:** download the `.deb` from the [latest release](https://github.com/hrzlgnm/tca/releases/latest) and install it with `sudo apt install ./tca_<version>_amd64.deb`.
- **Arch Linux:** install `tca-calendar` or the prebuilt `tca-calendar-bin` from the AUR.

How tca is updated depends on how it was installed:

- **`.deb`:** on startup, tca checks GitHub Releases for a newer version and offers to install it. Nothing is installed until you click **Install update**; the download's signature is verified first, and your system asks for your password. To check again later, run **Check for updates…** from the command palette. The check is a plain request to GitHub and sends no user data. Version 0.2.1 and older do not check: install the next `.deb` by hand once.
- **AUR:** update tca like any other AUR package, with your AUR helper or by rebuilding it; `pacman -Syu` alone does not. tca never checks for updates or updates itself. If tca is running during the upgrade, it offers to restart into the new version the next time its window gains focus; after **Later**, run **Restart tca** from the command palette. Version 0.13.0 and older do not offer it: after upgrading from one of them, quit and start tca by hand once.

Going back to an older version is not supported.

On GNOME the tray icon needs the AppIndicator extension, which Ubuntu ships. Without it, tca keeps running in the background with no icon.

## Building

```sh
pnpm install
pnpm tauri dev                          # run the app
pnpm check && pnpm test                 # type-check and Vitest
pnpm format                             # Prettier (CI runs pnpm format:check)
docker compose up -d --wait radicale    # Radicale rig with seeded fixtures, on 127.0.0.1:5233
cargo nextest run --workspace           # needs the rig; rebuild it with --build after changing fixtures
```

## Logs

tca keeps one log file, safe to attach to a bug report:

- Linux: `~/.local/share/com.github.hrzlgnm.tca/logs/tca.log`
- macOS: `~/Library/Logs/com.github.hrzlgnm.tca/tca.log`
- Windows: `%LOCALAPPDATA%\com.github.hrzlgnm.tca\logs\tca.log`

A development build uses the `com.github.hrzlgnm.tca.dev` identifier instead,
so it never writes into the release app's log. The file rotates by size
(`tca.log.1` … `tca.log.3` are the older ones) and stays under a few
megabytes in total.

The level is `info` in release builds and `debug` in debug builds. Set
`TCA_LOG` to raise or quiet it, with optional per-category directives:

```sh
TCA_LOG=trace tca                       # everything, at maximum verbosity
TCA_LOG=sync=trace,store=warn,info tca   # sync verbosely, the store quietly
```

Categories are `startup`, `store`, `account`, `discovery`, `sync`,
`mutation`, `pending`, `reminder`, `tracking`, `frontend`, `command` and
`panic`.

The log is safe to share **because of how it is written**, not because you
are expected to edit it: records only carry structure (times, levels,
categories, operation names, error kinds, HTTP status codes, counts, sizes,
durations, flags, local numeric ids and fixed words such as the app version,
OS, architecture and thread kind). Event titles and notes, attendee names and
addresses, Calendar and Account names, URLs, user names, hrefs, UIDs, ETags,
sync tokens, Time tracker names and notes, passwords and API keys never
reach it, at any verbosity. There is no setting that reveals them.

A failure you cannot act on shows a short reference such as `ref 4f2a1c` in
the window; the matching record is in the log with that id.
