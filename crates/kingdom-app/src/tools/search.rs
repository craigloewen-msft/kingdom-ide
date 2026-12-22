//! Searching the workspace for a pattern.
//!
//! The model's way of finding something it cannot yet name a path for. It walks
//! the plan's workspace honouring `.gitignore`, which is the whole reason this
//! is a tool and not a `grep` command: an unfiltered walk of a real project
//! returns `target/` and `node_modules/` first and fills the model's context
//! with build output, so the useful matches never arrive.
//!
//! The walk is rooted at [`Sandbox::resolve`]'s answer, never at a raw path
//! from the model. A search is a read of every file it touches, so an
//! unresolved `path` here leaks a neighbouring city one line at a time -- the
//! quietest possible version of crossing the boundary.

use super::{Refusal, Sandbox, Tool};
use kingdom_core::ToolOutcome;
use native_ops::{GlobFilter, Hunt};
use regex::Regex;
use serde_json::{json, Value};

/// How many matching lines one call returns.
///
/// A cap on the *request to the model*, not on the search. Fifty matches is
/// enough to see a pattern's shape; past that the answer is not "more lines"
/// but a narrower query, which is what the truncation note asks for.
const DEFAULT_MAX_RESULTS: usize = 50;

pub struct Search;

#[async_trait::async_trait]
impl Tool for Search {
    fn name(&self) -> &'static str {
        "search"
    }

    fn description(&self) -> String {
        "Search for a text pattern across files in the project. Returns matching lines with \
         file paths and line numbers. Default scope is the conversation's working directory; \
         only pass `path` to narrow further or to search outside the project (rare)."
            .to_string()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["pattern"],
            "properties": {
                "pattern": {
                    "type": "string",
                    "description": "Regular expression to look for."
                },
                "path": {
                    "type": "string",
                    "description": "File or subdirectory to search, relative to the workspace root. Defaults to the whole workspace."
                },
                "include": {
                    "type": "string",
                    "description": "Only search files matching this glob. A pattern without `/` matches the file name at any depth (e.g. \"*.rs\"); one with `/` matches the path relative to the search root (e.g. \"src/**/*.rs\")."
                },
                "exclude": {
                    "type": "string",
                    "description": "Skip files matching this glob, same rules as `include` (e.g. \"*_test.rs\")."
                },
                "max_results": {
                    "type": "integer",
                    "description": "Maximum matching lines to return. Default: 50."
                }
            }
        })
    }

    async fn run(&self, input: Value, shop: &Sandbox) -> ToolOutcome {
        let Some(pattern) = input.get("pattern").and_then(Value::as_str) else {
            return Refusal::BadArguments {
                tool: "search".to_string(),
                detail: "no `pattern` was given".to_string(),
            }
            .into();
        };

        let re = match Regex::new(pattern) {
            Ok(re) => re,
            Err(e) => {
                return Refusal::BadArguments {
                    tool: "search".to_string(),
                    detail: format!("`{pattern}` is not a valid regular expression: {e}"),
                }
                .into()
            }
        };

        // Even the default root goes through `resolve`, so there is exactly one
        // way a path becomes a walk and no branch that could grow past it.
        let root = match shop.resolve(".") {
            Ok(root) => root,
            Err(refusal) => return refusal.into(),
        };
        let search_path = match input.get("path").and_then(Value::as_str) {
            Some(p) => match shop.resolve(p) {
                Ok(p) => p,
                Err(refusal) => return refusal.into(),
            },
            None => root.clone(),
        };

        let glob = |pattern: Option<&str>| {
            pattern
                .map(GlobFilter::new)
                .transpose()
                .map_err(|detail| Refusal::BadArguments {
                    tool: "search".to_string(),
                    detail,
                })
        };
        let include = match glob(input.get("include").and_then(Value::as_str)) {
            Ok(g) => g,
            Err(refusal) => return refusal.into(),
        };
        let exclude = match glob(input.get("exclude").and_then(Value::as_str)) {
            Ok(g) => g,
            Err(refusal) => return refusal.into(),
        };

        let max_results = input
            .get("max_results")
            .and_then(Value::as_u64)
            .map_or(DEFAULT_MAX_RESULTS, |n| (n as usize).max(1));

        let hunt = Hunt {
            re,
            root,
            search_path,
            include,
            exclude,
            max_results,
        };

        // The walk is synchronous and disk-bound. Left on the async runtime it
        // would block a worker thread for as long as the tree takes, stalling
        // every other plan's model call on the same executor.
        match tokio::task::spawn_blocking(move || hunt.run()).await {
            Ok(output) => ToolOutcome::done(output),
            Err(e) => Refusal::Refused(format!("the search did not finish: {e}")).into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::Workspace;
    use std::path::Path;

    async fn search(root: &Path, input: Value) -> String {
        let shop = Sandbox::new(Workspace::in_place(root.to_str().unwrap()));
        match Search.run(input, &shop).await {
            ToolOutcome::Done { output, .. } => output,
            ToolOutcome::Refused { reason } => panic!("refused: {reason}"),
        }
    }

    /// The reason this is a tool and not `grep`. A build directory holds
    /// thousands of files that match anything, and an unfiltered search buries
    /// the one useful hit under them and spends the model's context doing it.
    #[tokio::test]
    async fn gitignored_files_are_not_searched() {
        let dir = tempfile::tempdir().unwrap();
        // A bare `.git` marker: `ignore` only applies `.gitignore` inside a
        // repository, and every real workspace is a worktree of one.
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".gitignore"), "generated/\n").unwrap();
        std::fs::write(dir.path().join("real.rs"), "let needle = 1;\n").unwrap();
        std::fs::create_dir(dir.path().join("generated")).unwrap();
        std::fs::write(dir.path().join("generated/out.rs"), "let needle = 2;\n").unwrap();

        let out = search(dir.path(), json!({"pattern": "needle"})).await;

        assert!(out.contains("real.rs"), "{out}");
        assert!(
            !out.contains("out.rs"),
            "gitignored output must not appear: {out}"
        );
    }

    /// Truncation has to be *said*. A model handed exactly the cap in silence
    /// concludes it has seen every match and reasons from an incomplete
    /// picture; told it was cut off, it narrows and asks again.
    #[tokio::test]
    async fn hitting_the_cap_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let body = "needle\n".repeat(20);
        std::fs::write(dir.path().join("many.txt"), body).unwrap();

        let out = search(dir.path(), json!({"pattern": "needle", "max_results": 5})).await;

        assert_eq!(out.lines().filter(|l| l.contains("many.txt")).count(), 5);
        assert!(out.contains("Stopped at 5 matches"), "{out}");
    }

    /// Finding nothing is an answer, not a failure -- `Done` means the tool
    /// ran. Refusing here would have the model correct a call that was right.
    #[tokio::test]
    async fn no_matches_is_still_done() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "nothing of interest\n").unwrap();

        assert_eq!(
            search(dir.path(), json!({"pattern": "needle"})).await,
            "No matches."
        );
    }

    /// The boundary, exercised through `path` -- a search reads every file it
    /// walks, so an unresolved root leaks a neighbouring checkout line by line.
    #[tokio::test]
    async fn a_search_path_outside_the_workspace_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "needle\n").unwrap();

        let shop = Sandbox::new(Workspace::in_place(dir.path().to_str().unwrap()));
        let outcome = Search
            .run(
                json!({"pattern": "needle", "path": outside.path().to_str().unwrap()}),
                &shop,
            )
            .await;

        assert!(
            matches!(outcome, ToolOutcome::Refused { .. }),
            "searching outside the workspace must be refused: {outcome:?}"
        );
    }
}
