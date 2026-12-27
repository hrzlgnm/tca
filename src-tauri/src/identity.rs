// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

use std::path::{Path, PathBuf};

/// The identifier shipped installs use; frozen — existing data lives under it.
pub const RELEASE_IDENTIFIER: &str = "com.github.hrzlgnm.tca";
/// The identifier every non-release build uses, so it never opens the
/// release Store.
pub const DEV_IDENTIFIER: &str = "com.github.hrzlgnm.tca.dev";

/// The running app's version: the one logged at startup and bumped by
/// release-please.
#[tauri::command]
pub fn get_app_version() -> String {
    env!("CARGO_PKG_VERSION").to_owned()
}

/// Maps build provenance to the effective identifier. `is_dev_build` is the
/// `dev` cfg alias `tauri-build` sets unless the Tauri CLI's release pipeline
/// enabled the `custom-protocol` feature: `tauri dev` (any profile) and plain
/// Cargo builds of either profile are dev builds, only `tauri build` is not.
/// Absent provenance therefore resolves to the development identifier.
pub fn resolve(is_dev_build: bool) -> &'static str {
    if is_dev_build {
        DEV_IDENTIFIER
    } else {
        RELEASE_IDENTIFIER
    }
}

/// Maps build provenance to the app's display name, shared by the window
/// title and the tray tooltip.
pub fn display_name(is_dev_build: bool) -> &'static str {
    if is_dev_build { "tca (dev)" } else { "tca" }
}

pub fn is_dev_build() -> bool {
    cfg!(dev)
}

pub fn effective_identifier() -> &'static str {
    resolve(is_dev_build())
}

/// The app data directory for `identifier` under the platform data dir —
/// the same join Tauri's `app_data_dir()` performs for the configured
/// identifier, with the effective one substituted.
pub fn data_dir_for(data_dir: &Path, identifier: &str) -> PathBuf {
    data_dir.join(identifier)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dev_build_uses_dev_identifier() {
        assert_eq!(resolve(true), DEV_IDENTIFIER);
    }

    #[test]
    fn release_pipeline_build_uses_release_identifier() {
        assert_eq!(resolve(false), RELEASE_IDENTIFIER);
    }

    #[test]
    fn display_name_marks_only_dev_builds() {
        assert_eq!(display_name(true), "tca (dev)");
        assert_eq!(display_name(false), "tca");
    }

    #[test]
    fn display_name_agrees_with_the_identifier() {
        for is_dev in [true, false] {
            assert_eq!(
                display_name(is_dev) == "tca (dev)",
                resolve(is_dev) == DEV_IDENTIFIER,
                "display name and identifier disagree for is_dev_build={is_dev}"
            );
        }
    }

    #[test]
    fn effective_identifier_follows_the_dev_cfg() {
        let expected = if cfg!(dev) {
            DEV_IDENTIFIER
        } else {
            RELEASE_IDENTIFIER
        };
        assert_eq!(effective_identifier(), expected);
    }

    #[test]
    fn identifiers_never_collide() {
        assert_ne!(RELEASE_IDENTIFIER, DEV_IDENTIFIER);
        assert_eq!(DEV_IDENTIFIER, format!("{RELEASE_IDENTIFIER}.dev"));
    }

    #[test]
    fn data_dir_joins_the_effective_identifier() {
        let base = Path::new("/data");
        assert_eq!(
            data_dir_for(base, DEV_IDENTIFIER),
            Path::new("/data/com.github.hrzlgnm.tca.dev")
        );
        assert_eq!(
            data_dir_for(base, RELEASE_IDENTIFIER),
            Path::new("/data/com.github.hrzlgnm.tca")
        );
    }

    #[test]
    fn configured_title_stays_the_release_display_name() {
        let config =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"))
                .expect("tauri.conf.json loads");
        assert!(
            config.contains(&format!("\"title\": \"{}\"", display_name(false))),
            "tauri.conf.json must keep declaring the release display name"
        );
    }

    #[test]
    fn app_version_agrees_with_the_configured_version() {
        let version = get_app_version();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
        assert!(!version.is_empty());
        let config =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"))
                .expect("tauri.conf.json loads");
        assert!(
            config.contains(&format!("\"version\": \"{version}\"")),
            "tauri.conf.json must declare the package's version"
        );
    }

    #[test]
    fn configured_identifier_stays_the_release_identifier() {
        let config =
            std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tauri.conf.json"))
                .expect("tauri.conf.json loads");
        assert!(
            config.contains(&format!("\"identifier\": \"{RELEASE_IDENTIFIER}\"")),
            "tauri.conf.json must keep declaring the release identifier"
        );
    }
}
