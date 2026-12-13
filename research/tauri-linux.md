# What Tauri 2 can do on Linux/Wayland: tray, notifications, keyring, autostart, rendering

Research for issue #4. Checked 2026-12-13 against tauri 2.13.1 (`dev` at `f5702ed`),
tray-icon 0.28.0, plugins-workspace `e469f01` (notification 2.8.1, autostart 2.7.0,
single-instance 2.5.5), keyring 4.2.0, and the primary host: Omarchy on Arch, Hyprland
0.57.2, the Omarchy shell (quickshell) as both tray host and notification server,
gnome-keyring 51.1 and webkit2gtk-4.1 2.54.3.

Status words: **works**, **works with caveats**, **missing**.

## Summary

| Capability | Linux (Hyprland) | macOS | Windows |
| --- | --- | --- | --- |
| Tray icon + menu | works with caveats; enable `linux-ksni` | works | works |
| Running with no window | works | works | works |
| Desktop notifications for Reminders | works with caveats; only while the process runs | works with caveats | works with caveats |
| Notification actions (e.g. snooze) | works if the notification server supports `actions` (it does on Omarchy) | works with caveats (shown in an "Options" menu) | works with caveats (only while the toast is on screen) |
| Keyring for Account credentials | works if a Secret Service provider runs (gnome-keyring does on Omarchy) | works (Keychain) | works (Credential Manager) |
| Autostart | works (XDG autostart; uwsm runs it on Omarchy) | works (LaunchAgent) | works (Run registry key) |
| Smooth UI | works with caveats (WebKitGTK is the weak spot) | works (WKWebView) | works (WebView2) |

## 1. Tray icon (StatusNotifierItem)

**Linux: works with caveats. Turn on the `linux-ksni` feature.**

- Tauri's tray comes from the `tray-icon` crate behind tauri's `tray-icon` cargo feature
  ([v2.tauri.app/learn/system-tray](https://v2.tauri.app/learn/system-tray/);
  `crates/tauri/Cargo.toml` pins `tray-icon = "0.27"`).
- **Default backend (libappindicator):** tray-icon "uses GTK and `libappindicator` or
  `libayatana-appindicator`" ([docs.rs/tray-icon](https://docs.rs/tray-icon/latest/tray_icon/)).
  With that backend, tray click, hover and move events are not emitted on Linux, "even though
  the icon is shown"; only the menu works (tauri `crates/tauri/src/tray/mod.rs`; the
  [system-tray guide](https://v2.tauri.app/learn/system-tray/) says the same). So a left
  click cannot open the window, and you get no tooltip.
- **`linux-ksni` backend (new in tauri 2.13.0, PR
  [#16385](https://github.com/tauri-apps/tauri/pull/16385)):** "makes tray icons on Linux use
  the StatusNotifierItem D-Bus protocol (via the `ksni` crate) instead of libappindicator.
  This enables `TrayIconEvent::Click` for left and middle clicks and tooltips on Linux"
  (`crates/tauri/CHANGELOG.md` 2.13.0; `crates/tauri/src/lib.rs` feature docs). tray-icon got
  the backend in 0.25.0 ("a GTK-free `ksni` StatusNotifierItem backend",
  [tray-icon#201](https://github.com/tauri-apps/tray-icon/pull/201)). It "runs its D-Bus
  service on a worker thread and does not require a GTK event loop" and needs no
  appindicator system library ([docs.rs/tray-icon](https://docs.rs/tray-icon/latest/tray_icon/)).
- **The spec matches the hosts:** SNI defines `Activate` (usually a left click),
  `SecondaryActivate` (middle click), `ContextMenu` (right click), a `Menu` exported over
  `com.canonical.dbusmenu`, `ItemIsMenu` and `ToolTip`
  ([freedesktop SNI item spec](https://wiki.freedesktop.org/Specifications/StatusNotifierItem/StatusNotifierItem/)).
  The page is an unversioned wiki draft, last edited in 2015
  ([index](https://wiki.freedesktop.org/Specifications/StatusNotifierItem/)), but it is the
  de facto standard.
- **Primary host (measured):** on Omarchy the Omarchy shell (quickshell) owns
  `org.kde.StatusNotifierWatcher` on the session bus (`busctl --user list`). Its bar tray
  calls `activate()` on a left click unless the item sets `onlyMenu`, and opens the menu on a
  right click (`/usr/share/omarchy/shell/plugins/bar/widgets/Tray.qml`). So with `linux-ksni`
  you get the usual behaviour there: left click toggles the window, right click opens the menu.
  Waybar-style SNI hosts behave the same way.
- **Raising the window from a tray click:** open issue
  [tray-icon#420](https://github.com/tauri-apps/tray-icon/issues/420): with `ksni`,
  `TrayIconEvent::Click` does not pass on the host's XDG activation token, so compositors
  that prevent focus stealing (KWin) refuse to raise the window. Hyprland on Omarchy is not
  affected: `misc:focus_on_activate` is `true` there (`hyprctl getoption`;
  `/usr/share/omarchy/default/hypr/looknfeel.lua`). On KDE and GNOME it is a known gap.
- **Other open Wayland reports:** [tauri#14234](https://github.com/tauri-apps/tauri/issues/14234)
  (GNOME Wayland: the icon is missing in dev and in the .deb but shows in the AppImage;
  default backend). GNOME has no SNI host unless an extension adds one. That is not a
  concern on Omarchy.

**macOS / Windows: works.** All tray events work there. Tauri 2.13 also added
`show_menu_on_right_click` and `TrayIcon::show_menu` (`crates/tauri/CHANGELOG.md` 2.13.0,
[#16178](https://github.com/tauri-apps/tauri/pull/16178)).

## 2. Keeping the app running with no window

**All platforms: works.**

- `RunEvent::ExitRequested { code: None, api }` fires when the user closes the last window.
  Calling `api.prevent_exit()` keeps the event loop, and so the tray, alive
  (`crates/tauri/src/app.rs`, the doc example on `App::run`). `AppHandle::exit` still quits,
  because it carries `code: Some(_)`. You can instead hide the window by calling
  `prevent_close()` on the window's `CloseRequested` event, so the webview is kept.
- **Single instance:** `tauri-plugin-single-instance` (Linux implementation over D-Bus via
  `zbus`, `plugins/single-instance/src/platform_impl/linux.rs`) sends a second launch
  (a desktop-launcher click while autostarted) to the running process.
- **Caveat (important for Reminders):** a hidden webview cannot be trusted to run timers.
  Tauri's `backgroundThrottling` window option is "**Linux / Windows / Android**:
  Unsupported", and the doc warns that browsers "throttle timers and even unload the whole
  tab (view) ... after roughly 5 minutes" when hidden (`crates/tauri-utils/src/config.rs`,
  `BackgroundThrottlingPolicy`; [tauri#5250](https://github.com/tauri-apps/tauri/issues/5250)
  is open). **Reminder scheduling and sync timers must run in the Rust core, not in
  Svelte.**

## 3. Desktop notifications (how Reminders are delivered)

**Linux: works with caveats.**

- `tauri-plugin-notification` uses `notify-rust` 4.18 plus `zbus` 5 on desktop
  (`plugins/notification/Cargo.toml`). On desktop "only the title, body, icon, sound and the
  actions of the action type of the notification are used; **the scheduling and grouping
  options are ignored**" (`plugins/notification/src/desktop.rs`, `show`). So **nothing is
  delivered while the process is not running.** The OS does not queue scheduled
  notifications for us. tca must stay resident (tray, section 2) and fire each Reminder
  itself at the right time.
- **Actions such as snooze have worked on desktop since notification 2.6.0**
  ([#3671](https://github.com/tauri-apps/plugins-workspace/pull/3671)): "a click on a
  notification (`tap`) or on one of the actions of its action type reaches `onAction` and the
  new Rust `Notification::on_action`" (`plugins/notification/CHANGELOG.md`). If no handler is
  registered, the actions are not shown (`desktop.rs` doc comment). **The
  [v2.tauri.app notification page](https://v2.tauri.app/plugin/notification/) is out of
  date** here: it still says "The Actions API is only available on mobile platforms."
- 2.7.0 added `NotificationBuilder::on_close` on Linux/BSD, a callback that runs when the
  server reports the notification closed. It also fixed notifications that GNOME closed right
  away: every notification now goes over a D-Bus connection the plugin keeps open
  ([#3588](https://github.com/tauri-apps/plugins-workspace/pull/3588)).
- **The notification server decides.** Per the
  [Desktop Notifications spec](https://specifications.freedesktop.org/notification/latest/protocol.html),
  clients may send actions, but "the server is free to ignore them", and "clients should not
  assume the server will generate" `ActionInvoked`. `expire_timeout` −1 means the server
  default and 0 means never. Critical urgency "should not automatically expire"
  ([urgency levels](https://specifications.freedesktop.org/notification/latest/urgency-levels.html)).
  `ActionInvoked` reaches only the D-Bus connection that sent the notification, so an action
  clicked after tca exits is lost. That is another reason to stay resident.
- **Primary host (measured):** `org.freedesktop.Notifications` is the Omarchy shell
  (`GetServerInformation` → `quickshell 1.2`), with capabilities
  `persistence body body-markup body-hyperlinks actions icon-static`. So action buttons (snooze,
  open Event) are shown. The shell keeps critical notifications until the user dismisses
  them and sets timeouts by urgency (`plugins/notifications/Service.qml`, `durationFor`).
- The plugin exposes no urgency or `resident` hint (no matches in `desktop.rs`). If Reminders
  must stay on screen until dismissed, we would call `notify-rust`/`zbus` directly or patch
  the plugin. That is a small risk.

**macOS: works with caveats.** Two or more actions appear in an "Options" menu, and actions
are told apart by their title (`desktop.rs` platform notes).
**Windows: works with caveats.** "Only works for installed apps"
(`plugins/notification/Cargo.toml` platform table). A click is reported only "while the toast
is on screen, not once it moved to the Action Center" (`desktop.rs`). A snooze clicked from
the Action Center is therefore lost.

## 4. Keyring (Account credentials)

**Linux: works if a Secret Service provider is running.**

- Crate: **`keyring` 4.2.0** ([open-source-cooperative/keyring-rs](https://github.com/open-source-cooperative/keyring-rs),
  [docs.rs/keyring](https://docs.rs/keyring/latest/keyring/)). In v4 the API lives in
  `keyring-core` 1.0 and the platform stores are separate crates. The crate's `v1` module
  gives "easy, platform-independent setting and reading of passwords/secrets on macOS,
  Windows, and *nix platforms".
- Default stores chosen by `keyring::v1` (`src/v1.rs`, `set_credential_store`): macOS →
  `apple-native-keyring-store` (Keychain); Windows → `windows-native-keyring-store`
  (Credential Manager); Linux/BSD → **`zbus-secret-service-keyring-store`** (Secret Service
  over pure-Rust zbus, no libdbus). Optional alternatives: `dbus-secret-service-keyring-store`,
  `linux-keyutils-keyring-store` (kernel keyring, which does not survive a reboot, so it
  does not suit stored passwords), and `db-keystore` (`Cargo.toml`).
- If the store cannot be set up (no Secret Service on the bus), `Entry::new` returns
  `Error::NoDefaultStore` (`src/v1.rs`). tca has to detect that and tell the user, rather
  than fall back to writing plaintext.
- **Primary host (measured):** `org.freedesktop.secrets` is owned by `gnome-keyring-daemon`
  (gnome-keyring 51.1). Omarchy's XDG autostart also includes `gnome-keyring-secrets`.
- Do not use the Tauri Stronghold plugin for this. It is a separate encrypted vault, not
  the OS keyring.

**macOS / Windows: works**, via the native stores above.

## 5. Autostart

**Linux: works.**

- `tauri-plugin-autostart` 2.7.0 wraps `auto-launch` 0.6
  (`plugins/autostart/Cargo.toml`). It resolves the current executable, or the AppImage path
  on Linux (`plugins/autostart/src/lib.rs`), and offers `enable` / `disable` / `isEnabled`
  ([v2.tauri.app/plugin/autostart](https://v2.tauri.app/plugin/autostart/)). Extra
  arguments can be passed (for example `--hidden` to start in the tray).
- On Linux, `auto-launch` writes `~/.config/autostart/<app_name>.desktop` with `Type`,
  `Version`, `Name`, `Comment`, `Exec` (path + args), `StartupNotify=false` and
  `Terminal=false` ([auto-launch `src/linux.rs`](https://docs.rs/crate/auto-launch/latest/source/src/linux.rs)).
  It hardcodes `~/.config` rather than reading `$XDG_CONFIG_HOME`. It also has a systemd
  user-unit mode (`LinuxLaunchMode::Systemd`), but the Tauri plugin does not expose it.
- That file follows the
  [XDG Autostart spec](https://specifications.freedesktop.org/autostart/latest/) 0.5
  (autostart dirs are `$XDG_CONFIG_DIRS/autostart`, with `~/.config/autostart` as the user
  default; `Hidden`, `OnlyShowIn`/`NotShowIn` and `TryExec` are honoured).
- Hyprland does not read XDG autostart itself, but **Omarchy starts it under uwsm**:
  `xdg-desktop-autostart.target` is active, and entries run as
  `app-<name>@autostart.service` units (for example Geary is running from
  `~/.config/autostart/geary-autostart.desktop`) (`systemctl --user list-units`, measured).
  On a bare Hyprland without uwsm, users would need an `exec-once`. That should be
  documented, not fixed.

**macOS: works.** `MacosLauncher::LaunchAgent` (a plist in `~/Library/LaunchAgents/`) or
AppleScript login items. **Windows: works.** A `Run` registry key, falling back from HKLM
to HKCU without admin rights ([docs.rs/auto-launch](https://docs.rs/auto-launch/latest/auto_launch/)).

## 6. WebKitGTK rendering and animation

**Linux: works with caveats. This is the platform to design and profile for.**

- Tauri on Linux renders with WebKitGTK (webkit2gtk-4.1) through wry. There is no Chromium
  option in Tauri 2. A swappable **CEF runtime (`tauri-runtime-cef`) exists only in Tauri
  v3**, which is in alpha (`tauri-v3.0.0-alpha.0` published 2026-09-13, alpha.7 on
  2026-12-13; [release notes](https://github.com/tauri-apps/tauri/releases/tag/tauri-v3.0.0-alpha.0)).
  It still has many open Linux bugs (e.g.
  [#16708](https://github.com/tauri-apps/tauri/issues/16708),
  [#16351](https://github.com/tauri-apps/tauri/issues/16351),
  [#16203](https://github.com/tauri-apps/tauri/issues/16203)).
- **Upstream has improved a lot:** WebKitGTK 2.46 replaced Cairo with Skia and made GPU
  rendering the default
  ([Igalia, Sept 2024](https://blogs.igalia.com/carlosgc/?p=1029)). Later Skia work moved
  painting to GPU worker threads plus a hybrid CPU/GPU tile path, with large MotionMark
  gains ([Igalia, Apr 2025](https://blogs.igalia.com/carlosgc/?p=1041)). The primary host
  runs 2.54.3, well past those changes.
- **Known problem areas** ([v2.tauri.app/develop/debug/linux-graphics](https://v2.tauri.app/develop/debug/linux-graphics/)):
  NVIDIA + the DMA-BUF renderer causes flicker and blank windows (workaround
  `WEBKIT_DISABLE_DMABUF_RENDERER=1`; [tauri#9394](https://github.com/tauri-apps/tauri/issues/9394),
  [WebKit 261874](https://bugs.webkit.org/show_bug.cgi?id=261874)). WebGL may quietly fall
  back to slow paths, and the renderer string is hidden, so it reports "Apple GPU".
  Scrolling or DOM-heavy views are reported as laggy compared with Firefox/Electron on the
  same Linux box ([tauri#3988](https://github.com/tauri-apps/tauri/issues/3988) and its
  2025 cross-references; [tauri#10566](https://github.com/tauri-apps/tauri/issues/10566)).
  Smaller rendering differences also exist, e.g. a font-weight off by 100
  ([tauri#14286](https://github.com/tauri-apps/tauri/issues/14286)).
- **Effect on a polished UI:** keep animations to `transform`/`opacity` (they are
  compositor-friendly). Avoid big `backdrop-filter` blur and animated `box-shadow`/`filter`
  on large areas. Virtualise long lists (agenda, month grid with many Events). Do not use
  WebGL/canvas for the calendar grid. Profile on Linux first, since macOS (WKWebView) and
  Windows (WebView2/Chromium) are faster than WebKitGTK. The advice above is an inference
  from the reports cited here, not a documented Tauri rule.

## Implications for tca

1. Enable `tauri = { features = ["tray-icon", "linux-ksni"] }` (tauri ≥ 2.13). The
   window-toggle on left click depends on it.
2. tca is a resident process. Closing the window hides it or drops it, and
   `ExitRequested` is prevented. Sync and Reminder timing live in the Rust core because the
   webview may be throttled.
3. Reminders go out as desktop notifications with a "Snooze" action and an "Open" action
   (notification ≥ 2.6.0). Plan for a missed-Reminder catch-up at startup, because nothing is
   delivered while tca is not running.
4. Account passwords are stored with `keyring` 4.x (`zbus` Secret Service on Linux). If
   `NoDefaultStore` is returned, show a clear error, not a plaintext fallback.
5. Use `tauri-plugin-autostart` with a `--hidden` argument, plus
   `tauri-plugin-single-instance`.

## Open questions raised

- Should Reminders use critical urgency or `resident`, so they persist until dismissed? The
  plugin exposes neither, so this would need a direct `notify-rust` call or an upstream PR.
- Is a v1 on Tauri 2 + WebKitGTK acceptable, or should the design wait for the Tauri 3 CEF
  runtime? (It is alpha now. The bundle size and memory cost of shipping Chromium would
  matter for a calendar app.)
