# App icons

`icon.svg` is the canonical app artwork. `tray-syncing.svg` is the canonical
artwork of the tray icon shown while a sync is running; while idle, the tray
shows the app's `32x32.png`. Both tray icons are embedded in the binary and must
be 32×32 8-bit RGBA PNG files.

`tray-syncing.svg` repeats the calendar drawn in `icon.svg` and differs only in
its badge, so change the calendar in both.

Regenerate every shipped icon format from the repository root with (needs
`rsvg-convert` from librsvg):

```sh
pnpm icons:generate
```

Tauri also generates mobile and Windows Store icons locally; those extra
platform assets are ignored by Git.
