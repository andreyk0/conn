//! No string reaches a page unescaped. `maud` escapes every interpolation; what it offers for
//! writing HTML as is (`Html` built from a string said to be escaped already, a string pushed
//! onto an `Output` as is) is named `*already_escaped*`, and no file under `src/` names it.
//!
//! The ban is a scan of the source, not a `clippy.toml` entry, because `html!` expands to two of
//! those calls itself: clippy's `disallowed-methods` flags every template. The scan reads the
//! text a person wrote, which the expansion is not. Anything that cannot be read fails the test,
//! since "could not read it" is not "it is clean".

use std::path::{Path, PathBuf};

/// What every one of `maud`'s unescaped writers is named with.
const UNESCAPED: &str = "already_escaped";

/// The lines of `text` that name an unescaped writer, counted from 1.
fn unescaped_writes(text: &str) -> Vec<usize> {
    text.lines()
        .zip(1..)
        .filter(|(line, _)| line.contains(UNESCAPED))
        .map(|(_, number)| number)
        .collect()
}

/// Every `.rs` file under `dir`, at any depth.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("could not list {}: {error}", dir.display()));
    let mut files = Vec::new();
    for entry in entries {
        let path = entry
            .unwrap_or_else(|error| panic!("could not list {}: {error}", dir.display()))
            .path();
        if path.is_dir() {
            files.extend(rust_files(&path));
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.push(path);
        }
    }
    files
}

/// Mutation: add `output.push_already_escaped(self.as_str());` to the `ToHtml` impl in
/// `src/web/view/fmt.rs`: this fails naming that line.
#[test]
fn no_source_file_writes_html_unescaped() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let files = rust_files(&src);
    assert!(
        files.len() > 10,
        "found only {} files under {}",
        files.len(),
        src.display()
    );
    let hits: Vec<String> = files
        .iter()
        .flat_map(|path| {
            let text = std::fs::read_to_string(path)
                .unwrap_or_else(|error| panic!("could not read {}: {error}", path.display()));
            unescaped_writes(&text)
                .into_iter()
                .map(move |line| format!("{}:{line}", path.display()))
        })
        .collect();
    assert!(hits.is_empty(), "HTML written unescaped at {hits:?}");
}

#[test]
fn each_unescaped_writer_is_found_and_escaped_text_is_not() {
    let text = "html! { (name) }\n\
                output.push_already_escaped(raw);\n\
                Html::from_already_escaped(raw)\n\
                Html::from_already_escaped_const(\"<b>\")\n\
                output.push(text);\n";
    assert_eq!(unescaped_writes(text), vec![2, 3, 4]);
}
