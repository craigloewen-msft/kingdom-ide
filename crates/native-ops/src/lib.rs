//! Portable disk operations. Callers are responsible for resolving allowed paths.
use globset::{Glob, GlobMatcher};
use ignore::WalkBuilder;
use regex::Regex;
use std::fmt::Write as _;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};

/// Folder inside a city where isolated worktrees are cut.
pub const WORKTREE_DIR: &str = ".kingdom";

pub fn fresh_worktree<'a>(branch: &'a str, dir: &'a str, from: &'a str) -> [&'a str; 6] {
    ["worktree", "add", "-b", branch, dir, from]
}

/// Files larger than this are skipped rather than scanned.
///
/// A ten-megabyte file that survived the ignore rules is a lockfile, a fixture
/// or a bundle. Scanning it costs seconds and its matches are never the ones
/// the model wanted.
const MAX_FILE_BYTES: u64 = 10 * 1024 * 1024;

/// A ceiling on directory entries visited, so a search cannot become a hang.
///
/// A worktree with a stray `~/Downloads` symlink or a vendored monorepo will
/// walk for minutes, and the user is sitting watching a plan that looks stuck.
/// Stopping and *saying so* turns that into one more turn.
const MAX_ENTRIES_VISITED: usize = 100_000;

/// Directories pruned from the walk entirely.
///
/// Belt and braces over `.gitignore`: these are ignored in most projects but
/// not all, and a repository that happens to commit its `vendor/` is not a
/// reason to bury every search under it. `.git` is here because hidden entries
/// are deliberately *not* filtered -- the model has honest business in
/// `.github/` and dotfiles.
const SKIP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    "__pycache__",
    "vendor",
    ".venv",
    "venv",
];

/// Extensions taken as binary without opening the file.
///
/// The sniff below is correct on its own; this list only spares it an open and
/// a read per artefact, which is the difference between a fast search and a
/// slow one in a tree full of compiled output.
const BINARY_EXTS: &[&str] = &[
    "wasm", "so", "dylib", "dll", "a", "o", "obj", "exe", "bin", "rlib", "lib", "zip", "gz", "tar",
    "tgz", "bz2", "xz", "7z", "zst", "png", "jpg", "jpeg", "gif", "webp", "ico", "bmp", "tiff",
    "pdf", "mp3", "mp4", "wav", "mov", "webm", "ttf", "otf", "woff", "woff2", "class", "jar",
    "pyc", "db", "sqlite", "sqlite3",
];

/// One search, with everything it needs owned outright.
///
/// Owned rather than borrowed because it crosses onto the blocking pool, where
/// nothing may borrow from the caller's frame.
pub struct Hunt {
    pub re: Regex,
    /// The workspace root, used only to make reported paths relative -- an
    /// absolute path in every line wastes tokens and tells the model nothing it
    /// can use in a later call.
    pub root: PathBuf,
    pub search_path: PathBuf,
    pub include: Option<GlobFilter>,
    pub exclude: Option<GlobFilter>,
    pub max_results: usize,
}

impl Hunt {
    pub fn run(self) -> String {
        let walker = WalkBuilder::new(&self.search_path)
            .hidden(false)
            .git_ignore(true)
            .git_global(true)
            .git_exclude(true)
            .filter_entry(|entry| {
                !(entry.file_type().is_some_and(|ft| ft.is_dir())
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| SKIP_DIRS.contains(&name)))
            })
            .build();

        let mut results: Vec<String> = Vec::new();
        let mut visited = 0usize;
        let mut walk_truncated = false;

        for entry in walker {
            visited += 1;
            if visited > MAX_ENTRIES_VISITED {
                walk_truncated = true;
                break;
            }

            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if entry.file_type().is_none_or(|ft| ft.is_dir()) {
                continue;
            }

            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let relative = path.strip_prefix(&self.search_path).unwrap_or(path);

            if self
                .include
                .as_ref()
                .is_some_and(|g| !g.matches(name, relative))
            {
                continue;
            }
            if self
                .exclude
                .as_ref()
                .is_some_and(|g| g.matches(name, relative))
            {
                continue;
            }

            if self.scan(path, &mut results) {
                break;
            }
        }

        self.report(&results, walk_truncated)
    }

    /// Scans one file, returning `true` when the cap is reached and the walk
    /// should stop.
    fn scan(&self, path: &Path, results: &mut Vec<String>) -> bool {
        if std::fs::metadata(path).is_ok_and(|m| m.len() > MAX_FILE_BYTES) {
            return false;
        }
        if is_binary(path) {
            return false;
        }
        let Ok(file) = std::fs::File::open(path) else {
            return false;
        };

        let shown = path.strip_prefix(&self.root).unwrap_or(path).display();
        #[cfg(windows)]
        let shown = shown.to_string().replace('\\', "/");
        // Streamed line by line, never read whole: a search is run against the
        // whole tree, and holding each file's full contents in memory to look
        // at one line at a time is how a search of a large repo becomes an
        // out-of-memory kill.
        let reader = std::io::BufReader::new(file.take(MAX_FILE_BYTES));

        for (index, line) in reader.lines().enumerate() {
            // A non-UTF-8 line ends this file rather than the search: the rest
            // of it is very likely binary the sniff did not catch.
            let Ok(line) = line else { break };
            if self.re.is_match(&line) {
                results.push(format!("{shown}:{}: {}", index + 1, line.trim_end()));
                if results.len() >= self.max_results {
                    return true;
                }
            }
        }
        false
    }

    /// Turns matches into the answer the model sees.
    ///
    /// A search that found nothing is still a search that *ran*, so it is
    /// `ToolOutcome::Done` with "no matches" -- reporting it as a refusal
    /// would tell the model to fix its call when the honest finding is that the
    /// thing it looked for is not there.
    fn report(&self, results: &[String], walk_truncated: bool) -> String {
        let mut out = if results.is_empty() {
            "No matches.".to_string()
        } else {
            results.join("\n")
        };

        if results.len() >= self.max_results {
            let _ = write!(
                out,
                "\n\n[Stopped at {} matches; there may be more. Narrow the \
                 pattern, or pass `path` or `include`.]",
                self.max_results
            );
        }
        if walk_truncated {
            let _ = write!(
                out,
                "\n\n[Stopped after {MAX_ENTRIES_VISITED} files; part of the \
                 workspace was never looked at. Narrow with `path` or \
                 `include`.]"
            );
        }
        out
    }
}

/// A glob with gitignore-style semantics.
///
/// A pattern without `/` matches the file *name* at any depth, because a model
/// asking for `*.rs` means every Rust file and not only the ones in the root --
/// plain glob semantics answer that with nothing, which reads as "there is no
/// Rust here" and sends the model looking in the wrong place.
pub struct GlobFilter {
    matcher: GlobMatcher,
    anchored: bool,
}

impl GlobFilter {
    pub fn new(pattern: &str) -> Result<Self, String> {
        let glob =
            Glob::new(pattern).map_err(|e| format!("`{pattern}` is not a valid glob: {e}"))?;
        Ok(Self {
            matcher: glob.compile_matcher(),
            anchored: pattern.contains('/'),
        })
    }

    fn matches(&self, file_name: &str, relative: &Path) -> bool {
        if self.anchored {
            self.matcher.is_match(relative)
        } else {
            self.matcher.is_match(file_name)
        }
    }
}

fn is_binary(path: &Path) -> bool {
    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| BINARY_EXTS.contains(&ext.to_ascii_lowercase().as_str()))
    {
        return true;
    }
    let Ok(file) = std::fs::File::open(path) else {
        return false;
    };
    let mut reader = std::io::BufReader::with_capacity(8192, file);
    reader.fill_buf().is_ok_and(|buf| buf.contains(&0))
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_reports_relative_matches_in_an_unusual_path() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = root.join("space é");
        std::fs::create_dir(&src).unwrap();
        std::fs::write(src.join("one.rs"), "line\r\nneedle\r\n").unwrap();
        std::fs::write(src.join("other.txt"), "needle").unwrap();
        std::fs::write(src.join("two.rs"), "needle").unwrap();
        let output = Hunt {
            root: root.into(),
            search_path: src,
            re: Regex::new("needle").unwrap(),
            include: Some(GlobFilter::new("*.rs").unwrap()),
            exclude: Some(GlobFilter::new("two.*").unwrap()),
            max_results: 10,
        }
        .run();
        assert_eq!(output, "space é/one.rs:2: needle");
        assert!(GlobFilter::new("[").is_err());
    }
}
