// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Which installs may update themselves (#653): the `.deb` does, while the
//! AUR packages leave it to pacman, their only writer. Those offer a restart
//! once pacman has replaced the running tca (#824).

use tauri::{
    AppHandle,
    utils::{config::BundleType, platform::bundle_type},
};
use tca_core::contract::ApiError;

use crate::identity;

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

/// Whether this build may offer a restart into a replaced program: a release
/// that updates itself restarts on its own, and a development build is
/// replaced by every rebuild.
fn may_offer_restart(is_dev_build: bool, bundle: Option<BundleType>) -> bool {
    !is_dev_build && !updates_itself(bundle)
}

/// Whether `started` is now another program than `running`. A file that can't
/// be read or executed is no replacement: pacman may still be at it.
#[cfg(target_os = "linux")]
fn is_replaced(running: &std::path::Path, started: &std::path::Path) -> bool {
    use std::{fs, os::unix::fs::MetadataExt};

    let (Ok(running), Ok(started)) = (
        fs::metadata(running),
        // Opened, as metadata alone needs no permission to read the file.
        fs::File::open(started).and_then(|file| file.metadata()),
    ) else {
        return false;
    };
    // Executable by everyone, as packages install it, so by this user too.
    started.mode() & 0o111 == 0o111
        && (running.dev(), running.ino()) != (started.dev(), started.ino())
}

/// Whether the file tca was started from, which a restart would run, has been
/// replaced since.
#[cfg(target_os = "linux")]
fn program_replaced(app: &AppHandle) -> bool {
    use tauri::Manager;

    // The kernel's link leads to the running file even once it is deleted.
    tauri::process::current_binary(&app.env())
        .is_ok_and(|started| is_replaced(std::path::Path::new("/proc/self/exe"), &started))
}

#[cfg(not(target_os = "linux"))]
fn program_replaced(_app: &AppHandle) -> bool {
    false
}

/// Whether pacman replaced the running tca, so that a restart would bring up
/// the new version.
#[tauri::command]
pub fn restart_pending(app: AppHandle) -> bool {
    may_offer_restart(identity::is_dev_build(), bundle_type()) && program_replaced(&app)
}

/// Restarts into the new version. Checked again first, as a restart ends tca
/// even when the new program can't be started. That is the only `validation`
/// refusal, which the UI words itself.
#[tauri::command]
pub fn restart(app: AppHandle) -> Result<(), ApiError> {
    if !restart_pending(app.clone()) {
        return Err(ApiError::validation("the running program was not replaced"));
    }
    app.request_restart();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restart_drops_the_launch_arguments() {
        let mut env = tauri::Env::default();
        env.args_os = vec!["tca".into(), "--hidden".into(), "event.ics".into()];
        assert_eq!(restart_env(env).args_os, ["tca"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_new_file_at_the_start_path_is_a_replacement() {
        use std::{fs::Permissions, os::unix::fs::PermissionsExt};

        let dir = tempfile::tempdir().unwrap();
        let started = dir.path().join("tca");
        // Stands in for the running program, which keeps its file open.
        let running = dir.path().join("running");
        let write = |mode| {
            std::fs::write(&started, "same bytes").unwrap();
            std::fs::set_permissions(&started, Permissions::from_mode(mode)).unwrap();
        };
        write(0o755);
        std::fs::hard_link(&started, &running).unwrap();
        assert!(!is_replaced(&running, &started), "the same file");

        // 744 and 655 leave someone unable to run it.
        for unusable in [0o000, 0o644, 0o744, 0o655] {
            std::fs::remove_file(&started).unwrap();
            assert!(!is_replaced(&running, &started), "a missing file");
            write(unusable);
            assert!(!is_replaced(&running, &started), "mode {unusable:o}");
        }

        std::fs::remove_file(&started).unwrap();
        write(0o755);
        assert!(is_replaced(&running, &started), "a new file");
    }

    #[test]
    fn only_a_release_build_that_does_not_update_itself_may_offer_a_restart() {
        assert!(may_offer_restart(false, None));
        assert!(may_offer_restart(false, Some(BundleType::Pacman)));
        assert!(!may_offer_restart(false, Some(BundleType::Deb)));
        assert!(!may_offer_restart(true, None));
        assert!(!may_offer_restart(true, Some(BundleType::Pacman)));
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
