// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! Calendar and Time tracking never import each other (ADR 0024). Time
//! tracking is `core/src/tracking.rs` and `core/src/tracking/`; every other
//! module is Calendar's or shared, and names nothing of it.

use std::{fs, path::Path};

/// What Time tracking may use besides itself: infrastructure that belongs
/// to neither domain.
const SHARED: [&str; 6] = ["api", "history", "http", "logging", "mutex", "store"];

/// The crate modules `source` names: `crate::a::…` and each `a` of a
/// `crate::{a, …}` list, comments left out.
fn crate_modules(source: &str) -> Vec<String> {
    let code: String = source
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .flat_map(|line| line.chars().chain([' ']))
        .collect();
    let name = |text: &str| -> String {
        text.trim_start()
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .collect()
    };
    let mut modules = Vec::new();
    for (at, path) in code.match_indices("crate::") {
        let rest = &code[at + path.len()..];
        let Some(list) = rest.strip_prefix('{') else {
            modules.push(name(rest));
            continue;
        };
        // The list's own entries only, not what they import in turn.
        let mut depth = 0;
        let mut entry = 0;
        for (i, c) in list.char_indices() {
            match c {
                '{' => depth += 1,
                '}' if depth > 0 => depth -= 1,
                ',' | '}' if depth == 0 => {
                    modules.push(name(&list[entry..i]));
                    entry = i + 1;
                    if c == '}' {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    modules.retain(|module| !module.is_empty());
    modules
}

/// `source` with each `super::` chain that climbs to the crate root written
/// `crate::`: as many as `file` is deep, one more inside its `mod tests`.
fn rooted(file: &str, source: &str) -> String {
    let depth = Path::new(file).components().count();
    let climb = |code: &str, levels: usize| code.replace(&"super::".repeat(levels), "crate::");
    match source.split_once("\nmod tests {") {
        Some((code, tests)) => format!(
            "{}\nmod tests {{{}",
            climb(code, depth),
            climb(tests, depth + 1)
        ),
        None => climb(source, depth),
    }
}

fn sources(dir: &Path, found: &mut Vec<(String, String)>) {
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            sources(&path, found);
        } else if path.extension().is_some_and(|kind| kind == "rs") {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
            let name = path.strip_prefix(root).unwrap().display().to_string();
            let source = rooted(&name, &fs::read_to_string(&path).unwrap());
            found.push((name, source));
        }
    }
}

#[test]
fn neither_domain_imports_the_other() {
    let mut found = Vec::new();
    sources(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut found,
    );
    let (tracking, others): (Vec<_>, Vec<_>) = found
        .into_iter()
        .filter(|(file, _)| file != "lib.rs")
        .partition(|(file, _)| file == "tracking.rs" || file.starts_with("tracking"));
    assert!(tracking.len() > 1 && others.len() > 1);

    let mut crossings = Vec::new();
    for (file, source) in &tracking {
        for module in crate_modules(source) {
            if module != "tracking" && !SHARED.contains(&module.as_str()) {
                crossings.push(format!("{file} (Time tracking) imports crate::{module}"));
            }
        }
    }
    for (file, source) in &others {
        if crate_modules(source).iter().any(|name| name == "tracking") {
            crossings.push(format!("{file} imports crate::tracking"));
        }
    }
    assert_eq!(crossings, Vec::<String>::new());
}

#[test]
fn the_check_reads_every_form_of_import() {
    assert_eq!(
        crate_modules(
            "use crate::ical::When;\nuse crate::{\n    api::{A, B},\n    // crate::spell\n    tracking::views,\n};\nlet x = crate::store::f();"
        ),
        ["ical", "api", "tracking", "store"]
    );
    let through_super = |file, source| crate_modules(&rooted(file, source));
    assert_eq!(
        through_super("editing.rs", "use super::tracking;"),
        ["tracking"]
    );
    assert_eq!(
        through_super(
            "tracking/clockodo.rs",
            "use super::store::A;\nuse super::super::dav::B;\nmod tests {\n    use super::super::views::C;\n}"
        ),
        ["dav"]
    );
}
