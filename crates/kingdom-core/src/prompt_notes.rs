//! The user's own sentences for the agent's system prompt.
//!
//! Kept in his profile as `prompt.toml`, not in any repository, so they are
//! his rules rather than a project's:
//!
//! ```toml
//! [[note]]
//! projects = ["docs"]   # leave out, or empty, for every project
//! text = "Point product bugs filed here at https://github.com/org/app."
//! ```

use serde::Deserialize;

/// The file's name in the user's profile.
pub const FILE: &str = "prompt.toml";

/// The most of them given to one prompt, so a runaway file cannot crowd out
/// the rest of it.
pub const MOST_BYTES: usize = 4 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Note {
    /// Project names it applies to; empty means every project.
    #[serde(default)]
    pub projects: Vec<String>,
    pub text: String,
}

#[derive(Debug, Default, Deserialize)]
struct File {
    #[serde(default)]
    note: Vec<Note>,
}

/// Reads `prompt.toml`.
pub fn parse(text: &str) -> Result<Vec<Note>, String> {
    toml::from_str::<File>(text)
        .map(|f| f.note)
        .map_err(|e| e.to_string())
}

/// The notes for `project`, in file order, trimmed, within [`MOST_BYTES`].
pub fn for_project<'a>(notes: &'a [Note], project: &str) -> Vec<&'a str> {
    let mut used = 0;
    notes
        .iter()
        .filter(|n| {
            n.projects.is_empty() || n.projects.iter().any(|p| p.eq_ignore_ascii_case(project))
        })
        .map(|n| n.text.trim())
        .filter(|t| !t.is_empty())
        .take_while(|t| {
            used += t.len();
            used <= MOST_BYTES
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_picked_by_project() {
        let notes = parse(
            "[[note]]\ntext = \"everywhere\"\n\
             [[note]]\nprojects = [\"Docs\"]\ntext = \" docs only \"\n\
             [[note]]\nprojects = [\"app\"]\ntext = \"app only\"\n",
        )
        .unwrap();
        assert_eq!(for_project(&notes, "docs"), vec!["everywhere", "docs only"]);
        assert_eq!(for_project(&notes, "web"), vec!["everywhere"]);
    }

    #[test]
    fn notes_stop_at_the_cap_and_a_bad_file_is_an_error() {
        let big = "x".repeat(MOST_BYTES - 1);
        let notes = vec![
            Note {
                projects: vec![],
                text: big.clone(),
            },
            Note {
                projects: vec![],
                text: "over".into(),
            },
        ];
        assert_eq!(for_project(&notes, "p"), vec![big.as_str()]);
        assert!(parse("[[note]]\nprojects = 3").is_err());
        assert!(parse("").unwrap().is_empty());
    }
}
