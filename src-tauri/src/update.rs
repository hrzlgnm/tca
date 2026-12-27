// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Which installs may update themselves (#653): the `.deb` does, while the
//! AUR packages leave it to pacman, their only writer.

use tauri::utils::{config::BundleType, platform::bundle_type};

/// Whether an install of this bundle type updates itself. The AUR packages
/// and development builds are unbundled, so they have no type at all.
fn updates_itself(bundle: Option<BundleType>) -> bool {
    !matches!(bundle, None | Some(BundleType::Pacman))
}

/// The environment a restart uses: without this launch's arguments, so tca
/// comes back from an update in its window even when autostart began it in
/// the tray (`--hidden`), and opens no `.ics` file a second time.
pub fn restart_env(mut env: tauri::Env) -> tauri::Env {
    env.args_os.truncate(1);
    env
}

/// Whether the UI may look for a newer tca and offer to install it.
#[tauri::command]
pub fn can_auto_update() -> bool {
    updates_itself(bundle_type())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_reports_whether_this_install_updates_itself() {
        assert_eq!(can_auto_update(), updates_itself(bundle_type()));
    }

    #[test]
    fn a_restart_drops_the_launch_arguments() {
        let mut env = tauri::Env::default();
        env.args_os = vec!["tca".into(), "--hidden".into(), "event.ics".into()];
        assert_eq!(restart_env(env).args_os, ["tca"]);
    }

    #[test]
    fn unbundled_builds_never_update_themselves() {
        // Both AUR packages and every development build.
        assert!(!updates_itself(None));
    }

    #[test]
    fn pacman_stays_the_only_writer_of_its_packages() {
        assert!(!updates_itself(Some(BundleType::Pacman)));
    }

    #[test]
    fn a_deb_install_updates_itself() {
        assert!(updates_itself(Some(BundleType::Deb)));
    }

    #[test]
    fn other_desktop_bundles_update_themselves() {
        for bundle in [
            BundleType::Rpm,
            BundleType::AppImage,
            BundleType::App,
            BundleType::Msi,
            BundleType::Nsis,
        ] {
            assert!(updates_itself(Some(bundle.clone())), "{bundle:?}");
        }
    }
}
