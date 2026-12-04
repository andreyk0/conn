//! Local files a session mentions (markdown and HTML documents), and the directories the site
//! may show or open them from.

use std::fmt;
use std::path::{Path, PathBuf};

/// The longest path accepted; Linux's `PATH_MAX`.
const PATH_BYTES_MAX: usize = 4096;

/// What a local file is, by its extension, which decides what the site does with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FileKind {
    /// `.md`: the site renders it, through the same markdown drawing as session text.
    Markdown,
    /// `.html` or `.htm`: the site never serves it, and asks the desktop to open it in the
    /// browser instead, since a page on the site cannot link to a `file://` URL.
    Html,
}

impl FileKind {
    /// The kind a path's extension names, if any.
    pub fn of(path: &Path) -> Option<Self> {
        match path.extension()?.to_str()? {
            "md" => Some(Self::Markdown),
            "html" | "htm" => Some(Self::Html),
            _ => None,
        }
    }
}

/// An absolute path to a markdown or HTML file, written plainly.
///
/// Witnesses the shape of the text alone: absolute, every component a name (no `.` or `..`),
/// ending in an extension [`FileKind`] knows, with no control character, at most
/// [`PATH_BYTES_MAX`] bytes. Whether the file exists, where its symbolic links lead and
/// whether it lies under a [`FileRoots`] are questions for whoever reads or opens it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct LocalFile {
    path: PathBuf,
    kind: FileKind,
}

/// The text is not a plain absolute path to a markdown or HTML file.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an absolute path to a .md or .html file without . or .. components: {0:?}")]
pub struct LocalFileError(String);

impl LocalFile {
    pub fn parse(text: &str) -> Result<Self, LocalFileError> {
        let path = Path::new(text);
        let plain = is_plain_absolute(text)
            && text.len() <= PATH_BYTES_MAX
            && !text.chars().any(char::is_control);
        match FileKind::of(path) {
            Some(kind) if plain => Ok(Self {
                path: path.to_path_buf(),
                kind,
            }),
            Some(_) | None => Err(LocalFileError(text.to_owned())),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub const fn kind(&self) -> FileKind {
        self.kind
    }

    /// The last component, which is how a person names the file.
    pub fn file_name(&self) -> String {
        self.path
            .file_name()
            .map_or_default(|name| name.to_string_lossy().into_owned())
    }
}

impl fmt::Display for LocalFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.path.display())
    }
}

/// The directories local files are shown from; empty shows none.
///
/// Witnesses that every root is absolute with no `.` or `..` component, so a path's lying
/// under one is a question of its leading components.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileRoots(Vec<PathBuf>);

/// A configured root is not a plain absolute path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("not an absolute path without . or .. components: {}", .0.display())]
pub struct FileRootError(pub PathBuf);

impl FileRoots {
    pub fn new(roots: Vec<PathBuf>) -> Result<Self, FileRootError> {
        let plain = |root: &PathBuf| root.to_str().is_some_and(is_plain_absolute);
        match roots.iter().find(|root| !plain(root)) {
            Some(bad) => Err(FileRootError(bad.clone())),
            None => Ok(Self(roots)),
        }
    }

    pub fn as_slice(&self) -> &[PathBuf] {
        &self.0
    }

    /// Whether `path` lies under a root, by its components as written.
    pub fn contain(&self, path: &Path) -> bool {
        self.0.iter().any(|root| path.starts_with(root))
    }
}

/// `/` and then names: no empty, `.` or `..` segment, and no trailing `/`. Read from the text,
/// because `Path::components` drops a `.` and a trailing `/` without a trace.
fn is_plain_absolute(text: &str) -> bool {
    text.strip_prefix('/').is_some_and(|rest| {
        rest.split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Mutation: map `.htm` or `.html` to no kind, or to `Markdown` (red).
    #[test]
    fn a_plain_absolute_markdown_or_html_path_is_a_local_file() {
        for (ok, kind) in [
            ("/a.md", FileKind::Markdown),
            (
                "/run/user/1000/x/scratchpad/plan-brief.md",
                FileKind::Markdown,
            ),
            ("/h/a b/c.md", FileKind::Markdown),
            ("/h/doc.html", FileKind::Html),
            ("/h/doc.htm", FileKind::Html),
        ] {
            let file = LocalFile::parse(ok).unwrap();
            assert_eq!((file.path(), file.kind()), (Path::new(ok), kind));
        }
    }

    /// Mutation: drop the segment check (the `..`, `.`, `//` and trailing `/` rows), the
    /// extension check (the `.txt` and `.mdx` rows) or the absolute check (the relative row).
    #[test]
    fn anything_else_is_not() {
        for bad in [
            "a.md",
            "./a.md",
            "/a/../etc/passwd.md",
            "/a/./b.md",
            "/a//b.md",
            "/a.txt",
            "/a.mdx",
            "/a.xhtml",
            "/a/../b.html",
            "/a.md/",
            "/",
            "/a\u{7}.md",
            "",
        ] {
            assert!(LocalFile::parse(bad).is_err(), "accepted {bad:?}");
        }
        assert!(LocalFile::parse(&format!("/{}.md", "a".repeat(PATH_BYTES_MAX))).is_err());
    }

    /// Mutation: compare as strings (`/home/devil` would lie under `/home/dev`).
    #[test]
    fn roots_contain_by_component() {
        let roots = FileRoots::new(vec![PathBuf::from("/home/dev")]).unwrap();
        assert!(roots.contain(Path::new("/home/dev/a.md")));
        assert!(!roots.contain(Path::new("/home/devil/a.md")));
        assert!(!FileRoots::default().contain(Path::new("/a.md")));
    }

    #[test]
    fn a_root_must_be_plain_and_absolute() {
        for bad in ["home", "/home/../etc", "/home/./dev", "/home/dev/"] {
            assert!(FileRoots::new(vec![PathBuf::from(bad)]).is_err(), "{bad}");
        }
    }
}
