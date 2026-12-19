// Copyright 2026 hrzlgnm
// SPDX-License-Identifier: MIT

//! The Known words import (ADR 0009 amendment) at its one seam: a HOCON
//! document and a dotted key in, words or a refusal out. Fixture documents
//! stand in for the picked file, so no filesystem or picker is involved.

use tca_core::known_words::{ImportError, import};

/// An ordinary application config: comments, nested objects, quoted and
/// unquoted strings, and a list under a key of that application's choosing.
const CONFIG: &str = r#"
# The application's own settings.
server {
  port = 8080
  spell {
    knownWords = [
      "Müller"        # a colleague
      Projekt-Orion   # a product
      "  Ada Lovelace  "
      42
      true
      ""
      "   "
      "müller"
    ]
    ignored = [ "not this one" ]
  }
}
"#;

#[test]
fn a_dotted_path_resolves_through_nested_objects() {
    assert_eq!(
        import(CONFIG, "server.spell.knownWords").unwrap(),
        vec!["Müller", "Projekt-Orion", "Ada Lovelace"]
    );
}

#[test]
fn a_key_written_dotted_in_the_document_is_reachable() {
    let document = r#"spell.words = [ "Ada" ]"#;
    assert_eq!(import(document, "spell.words").unwrap(), vec!["Ada"]);
}

#[test]
fn only_strings_are_taken_and_duplicates_collapse_case_insensitively() {
    let document = r#"w = [ "Ada", 7, false, null, " ada ", "ADA", { a = 1 }, [ "x" ] ]"#;
    assert_eq!(import(document, "w").unwrap(), vec!["Ada"]);
}

#[test]
fn an_empty_array_imports_no_words() {
    assert_eq!(import("w = []", "w").unwrap(), Vec::<String>::new());
}

#[test]
fn the_path_is_trimmed_around_its_segments() {
    assert_eq!(import("a { b = [ \"x\" ] }", " a . b ").unwrap(), vec!["x"]);
}

#[test]
fn a_missing_key_is_refused() {
    assert_eq!(
        import(CONFIG, "server.spell.nope"),
        Err(ImportError::MissingKey)
    );
    // Walking into a leaf, not an object, finds nothing either.
    assert_eq!(
        import(CONFIG, "server.port.x"),
        Err(ImportError::MissingKey)
    );
}

#[test]
fn a_value_that_is_not_an_array_is_refused() {
    assert_eq!(import(CONFIG, "server.spell"), Err(ImportError::NotAnArray));
    assert_eq!(import(CONFIG, "server.port"), Err(ImportError::NotAnArray));
    assert_eq!(import(r#"w = "Ada""#, "w"), Err(ImportError::NotAnArray));
}

#[test]
fn an_empty_or_malformed_path_is_refused() {
    for key in ["", " ", ".", "a..b", ".a", "a."] {
        assert_eq!(
            import(CONFIG, key),
            Err(ImportError::EmptyPath),
            "key {key:?}"
        );
    }
}

#[test]
fn malformed_hocon_is_refused() {
    assert_eq!(import(r#"{ w = [ "Ada""#, "w"), Err(ImportError::Malformed));
}

#[test]
fn substitutions_are_not_resolved() {
    // Neither the environment value nor the document's own substituted value
    // may reach the set; the document's plain array entries still import.
    let document = r#"
        included = ${HOME}
        w = [ ${HOME}, "Ada", ${included} ]
    "#;
    assert_eq!(import(document, "w").unwrap(), vec!["Ada"]);
}

#[test]
fn an_include_is_refused_and_never_followed() {
    let directory = tempfile::tempdir().unwrap();
    let included = directory.path().join("included.conf");
    std::fs::write(&included, r#"w = [ "Included" ]"#).unwrap();
    let document = format!("include \"{}\"\nother = 1", included.display());
    assert_eq!(import(&document, "w"), Err(ImportError::IncludeNotFollowed));
}

#[test]
fn every_include_directive_form_is_refused() {
    for document in [
        r#"include "a.conf""#,
        r#"include file("a.conf")"#,
        r#"include required(file("a.conf"))"#,
        r#"include url("http://example.org/a.conf")"#,
    ] {
        assert_eq!(
            import(document, "w"),
            Err(ImportError::IncludeNotFollowed),
            "{document}"
        );
    }
}

#[test]
fn the_word_include_is_not_a_directive() {
    let document = "mode = include\nw = [ \"Ada\" ]";
    assert_eq!(import(document, "w").unwrap(), vec!["Ada"]);
    assert_eq!(import("w = [ include ]", "w").unwrap(), vec!["include"]);
}

#[test]
fn include_inside_an_array_is_an_ordinary_element() {
    assert_eq!(
        import("w = [ include, \"Ada\" ]", "w").unwrap(),
        vec!["include", "Ada"]
    );
}

#[test]
fn an_oversized_document_is_refused() {
    let document = format!("{}\nw = [ \"Ada\" ]", "#".repeat(1 << 20));
    assert_eq!(import(&document, "w"), Err(ImportError::OversizedDocument));
}

#[test]
fn an_oversized_list_is_refused() {
    // Short entries keep the document under the byte guard: only the list
    // guard may refuse this one.
    let document = format!("w = [ {} ]", vec!["\"a\""; 100_001].join(", "));
    assert_eq!(import(&document, "w"), Err(ImportError::OversizedList));
}
