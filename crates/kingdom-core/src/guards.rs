//! Guards: deterministic checks on a change, before its tests are believed
//! (SPEC §8.6).
//!
//! A green test run proves little if the change deleted the test that was
//! failing. These read the unified diff of the work against its base and say
//! what they find: tests deleted, skipped or stripped of assertions, and new
//! dependencies. No model is asked; every rule is a pattern, tested on sample
//! diffs below.
//!
//! What they find feeds [`crate::risk`]. Weakened tests also stop the item
//! (`StopKind::TestWeakened`) unless the user has waived that for it.

use crate::risk::RiskSignals;
use serde::{Deserialize, Serialize};

/// One file's part of a diff.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileChange {
    /// The path after the change (before it, for a deleted file).
    pub path: String,
    /// The path before, when it was renamed.
    pub old_path: Option<String>,
    pub deleted: bool,
    pub created: bool,
    /// Every hunk line, in order: `+`, `-` or ` ` and the text after it.
    pub lines: Vec<(char, String)>,
}

impl FileChange {
    pub fn added(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter(|(s, _)| *s == '+')
            .map(|(_, t)| t.as_str())
    }

    pub fn removed(&self) -> impl Iterator<Item = &str> {
        self.lines
            .iter()
            .filter(|(s, _)| *s == '-')
            .map(|(_, t)| t.as_str())
    }

    fn file_name(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// Splits a `git diff` into its files.
pub fn parse(diff: &str) -> Vec<FileChange> {
    let mut files: Vec<FileChange> = Vec::new();
    let mut in_hunk = false;
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            in_hunk = false;
            let (a, b) = split_paths(rest);
            files.push(FileChange {
                path: b.clone(),
                old_path: (a != b).then_some(a),
                ..Default::default()
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("@@") {
            in_hunk = true;
            continue;
        }
        if !in_hunk {
            if line.starts_with("deleted file mode") {
                file.deleted = true;
            } else if line.starts_with("new file mode") {
                file.created = true;
            } else if let Some(p) = line.strip_prefix("rename to ") {
                file.path = p.to_string();
            } else if let Some(p) = line.strip_prefix("rename from ") {
                file.old_path = Some(p.to_string());
            }
            continue;
        }
        let mut chars = line.chars();
        // Anything else is "\ No newline at end of file" or an empty context line.
        if let Some(sign @ ('+' | '-' | ' ')) = chars.next() {
            file.lines.push((sign, chars.as_str().to_string()));
        }
    }
    files
}

/// `a/x b/y` → (`x`, `y`). Paths with spaces are split at the ` b/`.
fn split_paths(rest: &str) -> (String, String) {
    match rest.find(" b/") {
        Some(i) => (
            rest[..i].trim_start_matches("a/").to_string(),
            rest[i + 3..].to_string(),
        ),
        None => (rest.to_string(), rest.to_string()),
    }
}

/// Something a guard noticed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Trip {
    TestFileDeleted {
        path: String,
    },
    /// More test functions removed than added.
    TestsRemoved {
        path: String,
        removed: usize,
        added: usize,
    },
    /// A skip, ignore or `only` marker added.
    TestSkipped {
        path: String,
        line: String,
    },
    /// Fewer assertions in a test file than before.
    AssertionsDropped {
        path: String,
        removed: usize,
        added: usize,
    },
    NewDependency {
        manifest: String,
        name: String,
    },
}

impl Trip {
    /// Whether it makes the tests prove less.
    pub fn weakens_tests(&self) -> bool {
        !matches!(self, Trip::NewDependency { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            Trip::TestFileDeleted { path } => format!("deletes the test file {path}"),
            Trip::TestsRemoved {
                path,
                removed,
                added,
            } => format!("removes {} test(s) from {path}", removed - added),
            Trip::TestSkipped { path, line } => format!("skips a test in {path}: `{line}`"),
            Trip::AssertionsDropped {
                path,
                removed,
                added,
            } => format!(
                "drops {} assertion(s) from {path} ({removed} removed, {added} added)",
                removed - added
            ),
            Trip::NewDependency { manifest, name } => {
                format!("adds the dependency {name} ({manifest})")
            }
        }
    }
}

/// What the guards found in one change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Findings {
    pub trips: Vec<Trip>,
    /// Every path the change touches, before and after renames.
    pub paths: Vec<String>,
}

impl Findings {
    pub fn weakened(&self) -> Vec<String> {
        self.trips
            .iter()
            .filter(|t| t.weakens_tests())
            .map(Trip::describe)
            .collect()
    }

    pub fn new_dependencies(&self) -> Vec<String> {
        self.trips
            .iter()
            .filter_map(|t| match t {
                Trip::NewDependency { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    /// `base` with what the guards found added to it, for [`crate::risk::assess`].
    pub fn signals(&self, mut base: RiskSignals) -> RiskSignals {
        base.paths = self.paths.clone();
        base.tests_weakened |= self.trips.iter().any(Trip::weakens_tests);
        base.new_dependency |= !self.new_dependencies().is_empty();
        base
    }
}

/// Runs every guard over a unified diff.
pub fn inspect(diff: &str) -> Findings {
    let files = parse(diff);
    let mut out = Findings::default();
    for f in &files {
        for p in std::iter::once(&f.path).chain(f.old_path.as_ref()) {
            if !out.paths.contains(p) {
                out.paths.push(p.clone());
            }
        }
        let test_file = is_test_path(&f.path);

        if f.deleted && test_file {
            out.trips.push(Trip::TestFileDeleted {
                path: f.path.clone(),
            });
            continue;
        }

        let removed = f.removed().filter(|l| declares_test(l)).count();
        let added = f.added().filter(|l| declares_test(l)).count();
        if removed > added {
            out.trips.push(Trip::TestsRemoved {
                path: f.path.clone(),
                removed,
                added,
            });
        }

        let was: Vec<&str> = f.removed().map(str::trim).collect();
        for line in f.added() {
            let t = line.trim();
            if skips_test(t) && !was.contains(&t) {
                out.trips.push(Trip::TestSkipped {
                    path: f.path.clone(),
                    line: t.to_string(),
                });
            }
        }

        if test_file {
            let removed = f.removed().filter(|l| asserts(l)).count();
            let added = f.added().filter(|l| asserts(l)).count();
            if removed > added {
                out.trips.push(Trip::AssertionsDropped {
                    path: f.path.clone(),
                    removed,
                    added,
                });
            }
        }

        for name in new_dependencies(f) {
            out.trips.push(Trip::NewDependency {
                manifest: f.path.clone(),
                name,
            });
        }
    }
    out
}

/// Whether a path is a test file by the usual conventions.
pub fn is_test_path(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let mut parts = lower.split('/');
    let name = parts.next_back().unwrap_or("");
    if lower
        .split('/')
        .rev()
        .skip(1)
        .any(|d| matches!(d, "tests" | "test" | "__tests__" | "spec" | "specs"))
    {
        return true;
    }
    name.starts_with("test_")
        || name == "tests.rs"
        || name == "conftest.py"
        || [
            "_test.go",
            "_test.py",
            "_test.rs",
            "_spec.rb",
            "test.java",
            "tests.cs",
            "test.cs",
        ]
        .iter()
        .any(|s| name.ends_with(s))
        || name.contains(".test.")
        || name.contains(".spec.")
}

fn declares_test(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with("#[test]")
        || t.starts_with("#[tokio::test")
        || t.starts_with("def test")
        || t.starts_with("async def test")
        || t.starts_with("func Test")
        || t.starts_with("@Test")
        || t.starts_with("[Fact")
        || t.starts_with("[Test")
        || t.starts_with("[TestMethod")
        || ["it(", "test(", "it.each", "test.each"]
            .iter()
            .any(|p| t.starts_with(p))
}

fn skips_test(t: &str) -> bool {
    [
        "#[ignore",
        "@pytest.mark.skip",
        "@pytest.mark.xfail",
        "@unittest.skip",
        "pytest.skip(",
        "t.Skip(",
        "t.SkipNow(",
        "@Disabled",
        "@Ignore",
        "[Ignore",
        "[Fact(Skip",
        "xit(",
        "xtest(",
        "xdescribe(",
    ]
    .iter()
    .any(|m| t.starts_with(m))
        || [
            "it.skip(",
            "test.skip(",
            "describe.skip(",
            "it.only(",
            "test.only(",
            "describe.only(",
        ]
        .iter()
        .any(|m| t.contains(m))
}

fn asserts(line: &str) -> bool {
    let t = line.trim_start();
    if t.starts_with("//") || t.starts_with('#') && !t.starts_with("#[") {
        return false;
    }
    t.contains("assert")
        || t.contains("expect(")
        || t.contains(".should")
        || t.contains("require.")
        || t.contains("t.Error")
        || t.contains("t.Fatal")
}

/// Dependencies a manifest gains. A name that is also removed is a version
/// change, not a new dependency.
fn new_dependencies(f: &FileChange) -> Vec<String> {
    let name = f.file_name();
    let found: Vec<(char, String)> = match name {
        "Cargo.toml" | "pyproject.toml" => toml_dependencies(f),
        "package.json" => f
            .lines
            .iter()
            .filter_map(|(s, l)| json_dependency(l).map(|n| (*s, n)))
            .collect(),
        "go.mod" => f
            .lines
            .iter()
            .filter_map(|(s, l)| go_dependency(l).map(|n| (*s, n)))
            .collect(),
        "Gemfile" => f
            .lines
            .iter()
            .filter_map(|(s, l)| gem(l).map(|n| (*s, n)))
            .collect(),
        n if n.starts_with("requirements") && n.ends_with(".txt") => f
            .lines
            .iter()
            .filter_map(|(s, l)| requirement(l).map(|n| (*s, n)))
            .collect(),
        _ => return Vec::new(),
    };
    let gone: Vec<&String> = found
        .iter()
        .filter(|(s, _)| *s == '-')
        .map(|(_, n)| n)
        .collect();
    let mut out: Vec<String> = Vec::new();
    for (s, n) in &found {
        if *s == '+' && !gone.contains(&n) && !out.contains(n) {
            out.push(n.clone());
        }
    }
    out
}

/// `name = ...` lines in a dependency table, and `[dependencies.name]`
/// headers. Where a hunk shows no table header, a value that looks like a
/// version or a dependency table is taken as one.
fn toml_dependencies(f: &FileChange) -> Vec<(char, String)> {
    const PACKAGE_KEYS: &[&str] = &[
        "name",
        "version",
        "edition",
        "authors",
        "description",
        "license",
        "readme",
        "repository",
        "homepage",
        "documentation",
        "keywords",
        "categories",
        "publish",
        "workspace",
        "rust-version",
        "resolver",
        "members",
        "requires-python",
    ];
    let mut table: Option<String> = None;
    let mut out = Vec::new();
    for (sign, line) in &f.lines {
        let t = line.trim();
        if let Some(h) = t.strip_prefix('[').and_then(|r| r.strip_suffix(']')) {
            let h = h.trim_matches(['[', ']']).trim().to_string();
            if let Some((tab, dep)) = h.rsplit_once('.') {
                if tab.ends_with("dependencies") && *sign != ' ' {
                    out.push((*sign, dep.to_string()));
                }
            }
            table = Some(h);
            continue;
        }
        if *sign == ' ' {
            continue;
        }
        let in_deps = table.as_deref().map(|t| t.ends_with("dependencies"));
        // A quoted requirement in a PEP 621 `dependencies = [...]` list.
        if f.file_name() == "pyproject.toml" {
            if let Some(n) = t
                .strip_prefix('"')
                .map(|r| r.split(|c: char| !(c.is_alphanumeric() || "-_.".contains(c))))
                .and_then(|mut i| i.next())
                .filter(|n| !n.is_empty())
            {
                out.push((*sign, n.to_ascii_lowercase()));
                continue;
            }
        }
        let Some((key, value)) = t.split_once('=') else {
            continue;
        };
        let key = key.trim().trim_matches('"');
        let value = value.trim();
        if key.is_empty() || key.contains(' ') || key.starts_with('#') {
            continue;
        }
        let looks = (value.starts_with('"')
            && value[1..].starts_with(|c: char| c.is_ascii_digit() || "^~=<>*".contains(c)))
            || (value.starts_with('{')
                && ["version", "path", "git", "workspace"]
                    .iter()
                    .any(|k| value.contains(k)));
        let dep = match in_deps {
            Some(yes) => yes,
            None => looks && !PACKAGE_KEYS.contains(&key),
        };
        if dep {
            out.push((*sign, key.to_string()));
        }
    }
    out
}

fn json_dependency(line: &str) -> Option<String> {
    let t = line.trim().trim_end_matches(',');
    let rest = t.strip_prefix('"')?;
    let (name, value) = rest.split_once("\":")?;
    let value = value.trim().strip_prefix('"')?;
    let versionish = value.starts_with(|c: char| c.is_ascii_digit() || "^~*><=".contains(c))
        || [
            "workspace:",
            "npm:",
            "file:",
            "git",
            "http",
            "latest",
            "link:",
        ]
        .iter()
        .any(|p| value.starts_with(p));
    (versionish && !matches!(name, "version" | "node" | "npm" | "engines")).then(|| name.into())
}

fn go_dependency(line: &str) -> Option<String> {
    if line.contains("// indirect") {
        return None;
    }
    let t = line.trim();
    let t = t.strip_prefix("require ").unwrap_or(t).trim();
    let mut parts = t.split_whitespace();
    let module = parts.next()?;
    let version = parts.next()?;
    (module.contains('.') && module.contains('/') && version.starts_with('v'))
        .then(|| module.to_string())
}

fn gem(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("gem ")?.trim();
    let quote = rest.chars().next().filter(|c| *c == '"' || *c == '\'')?;
    let name = rest[1..].split(quote).next()?;
    (!name.is_empty()).then(|| name.to_string())
}

fn requirement(line: &str) -> Option<String> {
    let t = line.trim();
    if t.is_empty() || t.starts_with('#') || t.starts_with('-') {
        return None;
    }
    let name: String = t
        .chars()
        .take_while(|c| c.is_alphanumeric() || "-_.".contains(*c))
        .collect();
    (!name.is_empty()).then(|| name.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn diff(path: &str, header: &str, body: &str) -> String {
        format!(
            "diff --git a/{path} b/{path}\n{header}index 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,3 +1,3 @@\n{body}"
        )
    }

    #[test]
    fn a_deleted_test_file_trips() {
        let d = diff(
            "tests/login.rs",
            "deleted file mode 100644\n",
            "-#[test]\n-fn logs_in() { assert!(true); }\n",
        );
        assert_eq!(
            inspect(&d).trips,
            vec![Trip::TestFileDeleted {
                path: "tests/login.rs".into()
            }]
        );
    }

    #[test]
    fn a_deleted_source_file_does_not() {
        let d = diff("src/old.rs", "deleted file mode 100644\n", "-fn old() {}\n");
        assert!(inspect(&d).trips.is_empty());
    }

    #[test]
    fn removing_an_inline_rust_test_trips() {
        let d = diff(
            "src/lib.rs",
            "",
            " mod tests {\n-    #[test]\n-    fn adds() { assert_eq!(1 + 1, 2); }\n }\n",
        );
        let f = inspect(&d);
        assert!(matches!(
            &f.trips[..],
            [Trip::TestsRemoved {
                removed: 1,
                added: 0,
                ..
            }]
        ));
        assert!(!f.weakened().is_empty());
    }

    #[test]
    fn renaming_a_test_does_not() {
        let d = diff(
            "src/lib.rs",
            "",
            "-    #[test]\n-    fn adds() {}\n+    #[test]\n+    fn adds_two() {}\n",
        );
        assert!(inspect(&d).trips.is_empty());
    }

    #[test]
    fn skip_markers_trip_in_every_language() {
        for (path, line) in [
            ("src/lib.rs", "    #[ignore]"),
            ("web/app.test.ts", "  it.skip('works', () => {"),
            ("web/app.test.ts", "  test.only('works', () => {"),
            ("web/app.spec.js", "  xit('works', () => {"),
            ("tests/test_app.py", "@pytest.mark.skip(reason='flaky')"),
            ("pkg/app_test.go", "\tt.Skip(\"later\")"),
        ] {
            let d = diff(path, "", &format!("+{line}\n"));
            let f = inspect(&d);
            assert!(
                matches!(&f.trips[..], [Trip::TestSkipped { .. }]),
                "{path}: {line} -> {:?}",
                f.trips
            );
        }
    }

    #[test]
    fn a_skip_that_was_already_there_does_not_trip() {
        let d = diff("src/lib.rs", "", "-    #[ignore] \n+    #[ignore]\n");
        assert!(inspect(&d).trips.is_empty());
    }

    #[test]
    fn fewer_assertions_in_a_test_file_trip() {
        let d = diff(
            "tests/api.rs",
            "",
            "     let r = call();\n-    assert_eq!(r.status, 200);\n-    assert!(r.body.contains(\"ok\"));\n+    assert_eq!(r.status, 200);\n",
        );
        assert!(matches!(
            &inspect(&d).trips[..],
            [Trip::AssertionsDropped {
                removed: 2,
                added: 1,
                ..
            }]
        ));
    }

    #[test]
    fn fewer_assertions_outside_tests_do_not() {
        let d = diff("src/lib.rs", "", "-    assert!(x > 0);\n");
        assert!(inspect(&d).trips.is_empty());
    }

    #[test]
    fn new_dependencies_are_found_in_each_manifest() {
        let cases = [
            (
                "Cargo.toml",
                " [dependencies]\n serde = \"1\"\n+regex = \"1.10\"\n",
                "regex",
            ),
            ("Cargo.toml", "+rand = { version = \"0.8\" }\n", "rand"),
            (
                "Cargo.toml",
                "+[dependencies.tokio]\n+version = \"1\"\n",
                "tokio",
            ),
            (
                "package.json",
                "   \"dependencies\": {\n+    \"left-pad\": \"^1.3.0\",\n",
                "left-pad",
            ),
            ("requirements.txt", "+requests>=2.31\n", "requests"),
            (
                "go.mod",
                "+\tgithub.com/pkg/errors v0.9.1\n",
                "github.com/pkg/errors",
            ),
            ("Gemfile", "+gem 'rails', '~> 7.1'\n", "rails"),
            (
                "pyproject.toml",
                " dependencies = [\n+  \"httpx>=0.27\",\n",
                "httpx",
            ),
        ];
        for (path, body, name) in cases {
            let f = inspect(&diff(path, "", body));
            assert_eq!(f.new_dependencies(), vec![name.to_string()], "{path}");
            assert!(f.weakened().is_empty());
        }
    }

    #[test]
    fn a_version_bump_is_not_a_new_dependency() {
        let cases = [
            ("Cargo.toml", "-serde = \"1.0.1\"\n+serde = \"1.0.2\"\n"),
            (
                "package.json",
                "-    \"react\": \"^18.2.0\",\n+    \"react\": \"^18.3.0\",\n",
            ),
            ("Cargo.toml", "-version = \"0.1.0\"\n+version = \"0.2.0\"\n"),
            (
                "package.json",
                "-  \"version\": \"1.0.0\",\n+  \"version\": \"1.1.0\",\n",
            ),
        ];
        for (path, body) in cases {
            assert!(
                inspect(&diff(path, "", body)).trips.is_empty(),
                "{path}: {body}"
            );
        }
    }

    #[test]
    fn paths_include_both_sides_of_a_rename() {
        let d = "diff --git a/src/a.rs b/src/b.rs\nsimilarity index 90%\nrename from src/a.rs\nrename to src/b.rs\n";
        assert_eq!(inspect(d).paths, vec!["src/b.rs", "src/a.rs"]);
    }

    #[test]
    fn findings_raise_risk() {
        let d = diff("tests/login.rs", "deleted file mode 100644\n", "-x\n");
        let signals = inspect(&d).signals(RiskSignals::default());
        assert!(signals.tests_weakened);
        assert_eq!(crate::risk::assess(&signals).risk, crate::Risk::High);
    }
}
