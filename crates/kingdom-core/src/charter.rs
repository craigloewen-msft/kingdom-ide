//! A project's charter: `<project>/.factory/charter.md`.
//!
//! Free prose for agents to read, with one section the factory reads too: a
//! `## Sensitive paths` list of globs. Work that touches one is HIGH risk
//! (SPEC §5.2), so it always stops at QC.

use crate::risk::SENSITIVE_DEFAULTS;

/// Where a project keeps its charter, relative to the project.
pub const CHARTER_FILE: &str = ".factory/charter.md";

/// The globs a charter's `Sensitive paths` section lists, one per bullet,
/// backticks dropped.
pub fn sensitive_paths(text: &str) -> Vec<String> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(heading) = trimmed.strip_prefix('#') {
            inside = heading
                .trim_start_matches('#')
                .trim()
                .to_ascii_lowercase()
                .starts_with("sensitive");
            continue;
        }
        if !inside {
            continue;
        }
        let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        else {
            continue;
        };
        let glob = item
            .split_whitespace()
            .next()
            .unwrap_or("")
            .trim_matches('`');
        if !glob.is_empty() && !out.iter().any(|g| g == glob) {
            out.push(glob.to_string());
        }
    }
    out
}

/// What risk treats as sensitive in a project: the defaults, and whatever
/// its charter adds.
pub fn sensitive(charter: Option<&str>) -> Vec<String> {
    let mut all: Vec<String> = SENSITIVE_DEFAULTS.iter().map(|g| g.to_string()).collect();
    for glob in charter.map(sensitive_paths).unwrap_or_default() {
        if !all.contains(&glob) {
            all.push(glob);
        }
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sensitive_section_is_read_and_nothing_else() {
        let text = "# Ledger API\n\nKeep it small.\n\n- not/this/**\n\n\
                    ## Sensitive paths\n\n- `src/ledger/**` money moves here\n\
                    * config/prod.toml\n- `src/ledger/**`\n\n## Non-goals\n\n- `docs/**`\n";
        assert_eq!(
            sensitive_paths(text),
            vec!["src/ledger/**".to_string(), "config/prod.toml".to_string()]
        );
        let all = sensitive(Some(text));
        assert!(all.contains(&"src/ledger/**".to_string()));
        assert!(all.contains(&"**/auth/**".to_string()));
        assert_eq!(sensitive(None).len(), SENSITIVE_DEFAULTS.len());
    }
}
