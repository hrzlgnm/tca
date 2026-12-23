// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The one-sink rule stays enforceable: no ad-hoc stderr printing in Rust
//! production code, no payload-bearing console logging in the frontend.
//! Integration and frontend tests may print; unit tests inside a source file
//! are scanned with it, so they may not.

use std::{
    fs,
    path::{Path, PathBuf},
};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the workspace root")
        .to_path_buf()
}

fn collect(dir: &Path, keep: &dyn Fn(&Path) -> bool, found: &mut Vec<PathBuf>) {
    // An unreadable tree fails the gate instead of passing it unscanned.
    let entries = fs::read_dir(dir).unwrap_or_else(|err| panic!("{}: {err}", dir.display()));
    for entry in entries {
        let path = entry.expect("a readable directory entry").path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if path.is_dir() {
            if !matches!(name, "target" | "node_modules" | "tests" | "testing") {
                collect(&path, keep, found);
            }
        } else if keep(&path) {
            found.push(path);
        }
    }
}

fn offending(paths: Vec<PathBuf>, needles: &[&str]) -> Vec<String> {
    let mut found = Vec::new();
    for path in paths {
        let text =
            fs::read_to_string(&path).unwrap_or_else(|err| panic!("{}: {err}", path.display()));
        for (number, line) in text.lines().enumerate() {
            if needles.iter().any(|needle| line.contains(needle)) {
                found.push(format!(
                    "{}:{}: {}",
                    path.display(),
                    number + 1,
                    line.trim()
                ));
            }
        }
    }
    found
}

#[test]
#[should_panic(expected = "no-such-dir")]
fn a_missing_directory_fails_the_gate() {
    collect(&root().join("no-such-dir"), &|_| true, &mut Vec::new());
}

#[test]
fn no_rust_production_code_prints_to_a_console() {
    let root = root();
    let mut paths = Vec::new();
    for dir in ["core/src", "src-tauri/src"] {
        collect(
            &root.join(dir),
            &|path| path.extension().is_some_and(|ext| ext == "rs"),
            &mut paths,
        );
    }
    let found = offending(
        paths,
        &[
            "eprintln!",
            "println!",
            "eprint!",
            "print!",
            "dbg!",
            "stderr()",
            "stdout()",
        ],
    );
    assert!(
        found.is_empty(),
        "ad-hoc printing belongs in the log sink:\n{}",
        found.join("\n")
    );
}

#[test]
fn no_frontend_code_logs_to_the_console() {
    let root = root().join("src");
    let mut paths = Vec::new();
    collect(
        &root,
        &|path| {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("");
            (name.ends_with(".ts") || name.ends_with(".svelte"))
                && !name.ends_with(".test.ts")
                && !name.ends_with(".test.svelte")
                && name != "test-setup.ts"
        },
        &mut paths,
    );
    // The bare word, so no way of writing the call gets past.
    let found = offending(paths, &["console"]);
    assert!(
        found.is_empty(),
        "the frontend logs through its API wrapper, never the console:\n{}",
        found.join("\n")
    );
}
