//! the tests that read the sources of an app as text: its core names neither the window nor the
//! command line (`core_tests!`), its stylesheet has no color of its own (`stylesheet_tests!`). An
//! app calls the macros in its tests; the functions here need no tauri and are no test code of this
//! crate only

use std::path::{Path, PathBuf};

/// the test of the boundary of the core of an app, in the test module it is called in:
/// - `core`: the directory of the core; its `mod.rs` names the words in its doc and is left out
/// - `files`: how many files the core has at least, so a test that reads none fails
#[macro_export]
macro_rules! core_tests {
    (core: $core:expr, files: $files:expr $(,)?) => {
        /// the boundary: the shared code names neither the window nor the command line
        #[test]
        fn core_knows_neither_tauri_nor_clap() {
            let found = $crate::source_tests::core_mentions(std::path::Path::new($core), $files);
            assert!(found.is_empty(), "{}", found.join("\n"));
        }
    };
}

/// the test of the stylesheet of an app at `path`, in the test module it is called in: every color
/// of the page is a token of sak-theme
#[macro_export]
macro_rules! stylesheet_tests {
    ($path:expr $(,)?) => {
        /// every color of the page is a token of sak-theme; the stylesheet has no color of its own
        #[test]
        fn the_stylesheet_has_no_color_of_its_own() {
            let css = std::fs::read_to_string($path).unwrap();
            let literals = $crate::source_tests::color_literals(&css);
            assert!(
                literals.is_empty(),
                "a color literal in {}, use a var(--sak-…) of sak-theme: {literals:?}",
                $path
            );
            assert!(css.contains("var(--sak-accent)"));
        }
    };
}

/// the words the core of an app must not name: the window and the command line are on top of it
const NOT_IN_CORE: [&str; 2] = ["tauri", "clap"];

/// each file below `core` that names the window or the command line, with the word; every file, so
/// a new one is checked too. Fewer than `files` files fail
pub fn core_mentions(core: &Path, files: usize) -> Vec<String> {
    fn sources(dir: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, found);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                found.push(path);
            }
        }
    }
    let mut found = Vec::new();
    sources(core, &mut found);
    assert!(found.len() >= files, "{found:?}");
    let mut mentions = Vec::new();
    for path in found
        .into_iter()
        .filter(|path| *path != core.join("mod.rs"))
    {
        let source = std::fs::read_to_string(&path).unwrap();
        for word in NOT_IN_CORE.into_iter().filter(|word| source.contains(word)) {
            let name = path.strip_prefix(core).unwrap_or(&path).display();
            mentions.push(format!("{name} mentions {word}"));
        }
    }
    mentions
}

/// what starts a color literal in the value of a declaration; a `#` of a selector is an id
const LITERALS: [&str; 9] = [
    "#", "rgb(", "rgba(", "hsl(", "hsla(", "hwb(", "lab(", "lch(", "color(",
];

/// the declarations of `css` with a color literal: the text between `{`, `;` and `}` that no `{`
/// ends, without the comments
pub fn color_literals(css: &str) -> Vec<String> {
    let mut text = String::new();
    let mut rest = css;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start..]
            .split_once("*/")
            .map_or("", |(_, after)| after);
    }
    text.push_str(rest);
    let mut found = Vec::new();
    let mut declaration = String::new();
    for c in text.chars() {
        match c {
            // a selector or an at-rule
            '{' => declaration.clear(),
            ';' | '}' => {
                let trimmed = declaration.trim();
                if LITERALS.iter().any(|literal| trimmed.contains(literal)) {
                    found.push(trimmed.to_string());
                }
                declaration.clear();
            }
            c => declaration.push(c),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_color_literal_is_found_in_a_declaration_not_an_id_in_a_selector() {
        let css = "#nav [data-running]::after { color: var(--sak-accent); }\n\
                   /* #fff in a comment */\n\
                   .a, #add { background: #add; }\n\
                   @media (prefers-color-scheme: dark) { .b { border: 1px solid rgb(0 0 0); } }\n\
                   .c { background: color-mix(in srgb, var(--sak-ink) 40%, transparent) }";
        assert_eq!(
            color_literals(css),
            ["background: #add", "border: 1px solid rgb(0 0 0)"]
        );
    }

    #[test]
    fn the_stylesheets_of_this_crate_have_no_color_of_their_own() {
        let ui = Path::new(env!("CARGO_MANIFEST_DIR")).join("ui");
        let mut read = 0;
        for entry in std::fs::read_dir(&ui).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|extension| extension == "css") {
                let css = std::fs::read_to_string(&path).unwrap();
                let literals = color_literals(&css);
                assert!(literals.is_empty(), "{}: {literals:?}", path.display());
                read += 1;
            }
        }
        assert!(read >= 4, "{read}");
    }

    #[test]
    fn a_core_that_names_the_window_is_found() {
        let core = std::env::temp_dir().join(format!("sak-core-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&core);
        std::fs::create_dir_all(core.join("run")).unwrap();
        std::fs::write(core.join("mod.rs"), "//! knows neither tauri nor clap").unwrap();
        std::fs::write(core.join("plans.rs"), "fn plans() {}").unwrap();
        std::fs::write(core.join("run").join("window.rs"), "use tauri::State;").unwrap();
        let found = core_mentions(&core, 3);
        std::fs::remove_dir_all(&core).unwrap();
        assert_eq!(
            found,
            [format!(
                "{} mentions tauri",
                Path::new("run").join("window.rs").display()
            )]
        );
    }
}
