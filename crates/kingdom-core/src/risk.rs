//! Risk: computed from what an item is and what it touches, never chosen by
//! the agent that built it (SPEC §5.2).
//!
//! The same rules run twice. At triage, only the size and where the request
//! came from are known. Once the work exists, the touched paths, the test
//! guards and the dependency check are known too. An item's risk is the
//! higher of the two, so a later look can raise it but never lower it below
//! what triage saw.

use crate::work::{Risk, Size};

/// Paths treated as sensitive when a project names none of its own.
pub const SENSITIVE_DEFAULTS: &[&str] = &[
    "**/auth/**",
    "**/auth.*",
    "**/login*",
    "**/password*",
    "**/payment*/**",
    "**/billing/**",
    "**/migrations/**",
    "**/*.sql",
    "**/secrets/**",
    "**/.env*",
    "**/.github/workflows/**",
    "**/terraform/**",
    "**/infra/**",
    "**/Dockerfile",
];

/// Everything risk is computed from. Fields unknown at the time are left at
/// their defaults, which never raise the risk.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RiskSignals {
    pub size: Size,
    /// The request came from an untrusted source and the line changes code
    /// because of it.
    pub untrusted_work: bool,
    /// Paths the change touches, relative to the project.
    pub paths: Vec<String>,
    /// Globs the project marks sensitive. Empty means [`SENSITIVE_DEFAULTS`].
    pub sensitive: Vec<String>,
    /// Tests were deleted, skipped or weakened.
    pub tests_weakened: bool,
    pub new_dependency: bool,
    pub public_api: bool,
    /// A judge's score, 0..=1, when one was asked.
    pub judge: Option<f32>,
}

/// A risk and the reasons for it, in the user's words.
#[derive(Debug, Clone, PartialEq)]
pub struct Assessment {
    pub risk: Risk,
    pub reasons: Vec<String>,
}

pub fn assess(s: &RiskSignals) -> Assessment {
    let mut high = Vec::new();
    let mut medium = Vec::new();

    let defaults: Vec<String>;
    let sensitive: &[String] = if s.sensitive.is_empty() {
        defaults = SENSITIVE_DEFAULTS.iter().map(|g| g.to_string()).collect();
        &defaults
    } else {
        &s.sensitive
    };
    for path in &s.paths {
        if let Some(glob) = sensitive.iter().find(|g| glob_match(g, path)) {
            high.push(format!("touches {path} (sensitive: {glob})"));
        }
    }
    if s.tests_weakened {
        high.push("deletes, skips or weakens tests".into());
    }
    if s.size == Size::XL {
        high.push("sized XL".into());
    }
    if s.untrusted_work {
        high.push("changes code because of text from an untrusted source".into());
    }

    if s.size == Size::L {
        medium.push("sized L".into());
    }
    if s.public_api {
        medium.push("touches a public API or schema".into());
    }
    if s.new_dependency {
        medium.push("adds a dependency".into());
    }
    if let Some(score) = s.judge.filter(|j| *j < 0.9) {
        medium.push(format!("the judge scored it {score:.2}"));
    }

    if !high.is_empty() {
        Assessment {
            risk: Risk::High,
            reasons: high,
        }
    } else if !medium.is_empty() {
        Assessment {
            risk: Risk::Medium,
            reasons: medium,
        }
    } else {
        Assessment {
            risk: Risk::Low,
            reasons: Vec::new(),
        }
    }
}

/// Whether `path` matches `pattern`. `**` matches any number of directories
/// (including none), `*` anything within one name, `?` one character.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    let path = path.trim_start_matches("./");
    let pat: Vec<&str> = pattern.split('/').filter(|s| !s.is_empty()).collect();
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segments(&pat, &segs)
}

fn segments(pat: &[&str], segs: &[&str]) -> bool {
    match pat.split_first() {
        None => segs.is_empty(),
        Some((&"**", rest)) => (0..=segs.len()).any(|i| segments(rest, &segs[i..])),
        Some((p, rest)) => match segs.split_first() {
            Some((s, more)) => name_match(p.as_bytes(), s.as_bytes()) && segments(rest, more),
            None => false,
        },
    }
}

fn name_match(p: &[u8], s: &[u8]) -> bool {
    match p.split_first() {
        None => s.is_empty(),
        Some((b'*', rest)) => (0..=s.len()).any(|i| name_match(rest, &s[i..])),
        Some((b'?', rest)) => !s.is_empty() && name_match(rest, &s[1..]),
        Some((c, rest)) => s.first() == Some(c) && name_match(rest, &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs_match_the_way_gitignore_readers_expect() {
        let cases = [
            ("**/auth/**", "src/auth/session.rs", true),
            ("**/auth/**", "auth/x.rs", true),
            ("**/auth/**", "src/author.rs", false),
            ("**/*.sql", "db/001_init.sql", true),
            ("**/*.sql", "init.sql", true),
            ("**/login*", "web/login_form.tsx", true),
            ("src/*.rs", "src/lib.rs", true),
            ("src/*.rs", "src/a/lib.rs", false),
            ("**/.env*", "./.env.local", true),
            ("a?c", "abc", true),
            ("a?c", "ac", false),
        ];
        for (pattern, path, want) in cases {
            assert_eq!(glob_match(pattern, path), want, "{pattern} vs {path}");
        }
    }

    #[test]
    fn risk_follows_the_spec_table() {
        let low = assess(&RiskSignals::default());
        assert_eq!(low.risk, Risk::Low);
        assert!(low.reasons.is_empty());

        let cases: Vec<(RiskSignals, Risk)> = vec![
            (
                RiskSignals {
                    paths: vec!["src/auth/token.rs".into()],
                    ..Default::default()
                },
                Risk::High,
            ),
            (
                RiskSignals {
                    tests_weakened: true,
                    ..Default::default()
                },
                Risk::High,
            ),
            (
                RiskSignals {
                    size: Size::XL,
                    ..Default::default()
                },
                Risk::High,
            ),
            (
                RiskSignals {
                    untrusted_work: true,
                    ..Default::default()
                },
                Risk::High,
            ),
            (
                RiskSignals {
                    size: Size::L,
                    ..Default::default()
                },
                Risk::Medium,
            ),
            (
                RiskSignals {
                    new_dependency: true,
                    ..Default::default()
                },
                Risk::Medium,
            ),
            (
                RiskSignals {
                    judge: Some(0.8),
                    ..Default::default()
                },
                Risk::Medium,
            ),
            (
                RiskSignals {
                    judge: Some(0.95),
                    paths: vec!["src/lib.rs".into()],
                    ..Default::default()
                },
                Risk::Low,
            ),
        ];
        for (signals, want) in cases {
            assert_eq!(assess(&signals).risk, want, "{signals:?}");
        }
    }

    #[test]
    fn a_project_list_replaces_the_defaults() {
        let s = RiskSignals {
            paths: vec!["src/auth/x.rs".into(), "ledger/post.rs".into()],
            sensitive: vec!["ledger/**".into()],
            ..Default::default()
        };
        let a = assess(&s);
        assert_eq!(a.risk, Risk::High);
        assert_eq!(a.reasons.len(), 1);
        assert!(a.reasons[0].contains("ledger/post.rs"));
    }
}
