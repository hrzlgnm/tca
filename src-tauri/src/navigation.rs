// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The main window, and where its webview may be: on tca itself and nowhere
//! else (ADR 0012).

use tauri::{Url, WebviewWindowBuilder, webview::NewWindowResponse};

/// Whether the webview may navigate to `target`, given the URL tca is
/// served from. Only that origin passes; what can't be parsed doesn't,
/// though Tauri's runtime lets such a URL through without asking (ADR 0012).
pub fn may_navigate(app: &Url, target: &str) -> bool {
    // Compared by parts: `Url::origin` is opaque, so never equal, for the
    // `tauri` scheme.
    Url::parse(target).is_ok_and(|target| {
        target.scheme() == app.scheme()
            && target.host_str().is_some()
            && target.host_str() == app.host_str()
            && target.port_or_known_default() == app.port_or_known_default()
            && target.username().is_empty()
            && target.password().is_none()
    })
}

/// The URL tca is served from, as Tauri picks it: the dev server in
/// development builds that have one, the bundled assets otherwise. Assumes
/// what `tauri.conf.json` leaves unset: `useHttpsScheme`, and a URL as
/// `frontendDist`. Setting either needs a change here, or tca can't load.
fn app_url(dev_url: Option<&Url>) -> Url {
    match dev_url {
        Some(url) if cfg!(dev) => url.clone(),
        _ if cfg!(windows) => Url::parse("http://tauri.localhost/").expect("a valid URL"),
        _ => Url::parse("tauri://localhost/").expect("a valid URL"),
    }
}

/// Opens the main window as `tauri.conf.json` describes it (`create: false`
/// there), with the handlers only code can attach: no navigation leaves
/// tca, and no second window opens. `hidden` starts it in the tray: the
/// page still loads, only the window stays unseen until the tray shows it.
pub fn open_main_window<R: tauri::Runtime>(
    app: &tauri::App<R>,
    title: &str,
    hidden: bool,
) -> tauri::Result<()> {
    let config = app.config();
    let window = config
        .app
        .windows
        .iter()
        .find(|window| window.label == "main")
        .ok_or(tauri::Error::WindowNotFound)?;
    let app_url = app_url(config.build.dev_url.as_ref());
    WebviewWindowBuilder::from_config(app, window)?
        .on_navigation(move |target| may_navigate(&app_url, target.as_str()))
        .on_new_window(|_, _| NewWindowResponse::Deny)
        .visible(!hidden)
        .title(title)
        .build()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allowed(app: &str, target: &str) -> bool {
        may_navigate(&app.parse().unwrap(), target)
    }

    const BUNDLED: &str = "tauri://localhost/";
    const BUNDLED_WINDOWS: &str = "http://tauri.localhost/";
    const DEV: &str = "http://localhost:1420/";

    #[test]
    fn opens_the_configured_main_window_on_any_runtime() {
        use tauri::Manager;
        use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};

        let bare = mock_builder().build(mock_context(noop_assets())).unwrap();
        let missing = open_main_window(&bare, "tca", true).unwrap_err();
        assert!(matches!(missing, tauri::Error::WindowNotFound));

        let mut context = mock_context(noop_assets());
        let window: tauri::utils::config::WindowConfig =
            serde_json::from_value(serde_json::json!({"label": "main", "create": false})).unwrap();
        context.config_mut().app.windows = vec![window];
        let app: tauri::App<MockRuntime> = mock_builder().build(context).unwrap();
        open_main_window(&app, "tca (test)", true).unwrap();
        assert!(
            app.get_webview_window("main").is_some(),
            "the main window was created"
        );
    }

    #[test]
    fn tca_itself_may_load() {
        for (app, target) in [
            (BUNDLED, "tauri://localhost"),
            (BUNDLED, "tauri://localhost/index.html?a=b#c"),
            (BUNDLED_WINDOWS, "http://tauri.localhost/"),
            (DEV, "http://localhost:1420/"),
            (DEV, "http://localhost:1420/src/main.ts"),
        ] {
            assert!(allowed(app, target), "{target} from {app}");
        }
    }

    #[test]
    fn everything_else_is_denied() {
        for target in [
            "https://example.org/",
            "http://example.org/",
            "file:///etc/passwd",
            "data:text/html,<h1>tca</h1>",
            "javascript:alert(1)",
            "about:blank",
            "blob:tauri://localhost/6f1c",
            "ftp://localhost/",
            "ipc://localhost/",
            "https://localhost/",
            // Lookalike hosts, subdomains, ports and userinfo.
            "http://tauri.localhost.evil.example/",
            "tauri://localhost.evil.example/",
            "tauri://evil.localhost/",
            "tauri://localhost:81/",
            "tauri://evil@localhost/",
            "tauri://localhost@evil.example/",
            "tauri://:secret@localhost/",
            "http://evil.tauri.localhost/",
            "http://localhost:1421/",
            "http://localhost/",
            "https://localhost:1420/",
            "http://127.0.0.1:1420/",
            "http://me@localhost:1420/",
            // Malformed.
            "",
            "localhost",
            "/index.html",
            "http://",
            "http://[::1",
        ] {
            for app in [BUNDLED, BUNDLED_WINDOWS, DEV] {
                assert!(!allowed(app, target), "{target} from {app}");
            }
        }
    }

    #[test]
    fn a_bundled_build_never_trusts_the_dev_server_nor_the_reverse() {
        assert!(!allowed(BUNDLED, DEV));
        assert!(!allowed(BUNDLED_WINDOWS, DEV));
        assert!(!allowed(DEV, BUNDLED));
    }
}
