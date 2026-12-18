//! Handing a stage's result back to the factory.
//!
//! The sibling of `propose_plan` and `submit_review` for a run the factory
//! manages: it ends the turn, and what it carries is read by the engine rather
//! than by the user. Only offered to a managed run -- see `turn::converse`.
//!
//! The report is checked against what the engine is waiting for (stage and
//! attempt) before it is kept, so a report from an earlier attempt, or a
//! second report in one turn, cannot move the work on twice.

use super::{Refusal, Sandbox, Tool};
use kingdom_core::{ReportStatus, Screenshot, ToolOutcome};
use serde_json::{json, Value};

pub const REPORTED: &str = "Report received. Your turn ends here; the factory moves the work on.";

pub struct ReportStage;

#[async_trait::async_trait]
impl Tool for ReportStage {
    fn name(&self) -> &'static str {
        "report_stage"
    }

    fn description(&self) -> String {
        "Report the result of the stage you were given, and end your turn. Pass the \
         `attempt` number from your instructions, `status` `done` when the stage's job is \
         finished or `blocked` when you cannot finish it without help, a short `summary` \
         of what you did or what is in the way, and `evidence`: the commands you ran and \
         what they showed, or files you wrote. At a Reproduce stage, also pass `repro`: \
         the one command that runs the test you wrote, which must fail now and pass once \
         the problem is fixed. At a Review stage, also pass `fixes`: each blocking or \
         should-fix finding, one per entry with its `path:line` (leave out nits); they are \
         sent back to be fixed and reviewed again before the user sees the work. At a \
         Design stage for a GitHub issue, also pass `issue`: whether to `fix` it or \
         `comment` on it, why, the comment to its author, and whether to close it. \
         At a Design stage for feedback on the user's own pull request, also pass \
         `feedback`: one entry per open comment, with its `id`, an `action` (`reply`, \
         `resolve` or `fix`), the `reply` to post, the `fix` to make, and whether to \
         `resolve` the thread. \
         If you tested in a browser, also pass `screenshots`: the two to five that best show \
         what changed, each a `.kingdom/artifacts/` path from a screenshot or `browser_test` \
         result with a one-line caption; they are shown at the end of your report. This must \
         be the only tool call in the response."
            .to_string()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "attempt": { "type": "integer", "description": "The attempt number you were given." },
                "status": { "type": "string", "enum": ["done", "blocked"] },
                "summary": { "type": "string", "description": "What you did, or what is in the way." },
                "evidence": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Commands run and their results, or files written."
                },
                "fixes": {
                    "type": "array",
                    "items": { "type": "string" },
                    "description": "Review only: each blocking or should-fix finding, with its path:line. Leave out nits."
                },
                "screenshots": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "path": { "type": "string", "description": "Workspace-relative path of the image." },
                            "caption": { "type": "string", "description": "What it shows, in one line." }
                        },
                        "required": ["path"]
                    },
                    "description": "If you tested in a browser: the key screenshots of the change."
                },
                "repro": {
                    "type": "string",
                    "description": "Reproduce only: the command that runs your failing test, from the workspace root."
                },
                "feedback": {
                    "type": "array",
                    "description": "Design, for feedback on the user's own pull request: one entry per open comment.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "string", "description": "The open comment's id, as given." },
                            "action": { "type": "string", "enum": ["reply", "resolve", "fix"] },
                            "reply": { "type": "string", "description": "What to post back, as the user. Empty only for a plain resolve." },
                            "fix": { "type": "string", "description": "For a fix: the code change to make." },
                            "resolve": { "type": "boolean", "description": "Resolve the thread once answered." }
                        },
                        "required": ["id", "action"]
                    }
                },
                "issue": {
                    "type": "object",
                    "description": "Design, for a GitHub issue only: fix it or answer it. Draft the comment either way.",
                    "properties": {
                        "recommendation": { "type": "string", "enum": ["fix", "comment"] },
                        "reason": { "type": "string", "description": "Why, in a sentence or two, for the user." },
                        "comment": { "type": "string", "description": "The reply to the person who filed the issue, in markdown." },
                        "close": { "type": "boolean", "description": "Whether to close the issue with the comment." }
                    },
                    "required": ["recommendation", "comment"]
                }
            },
            "required": ["attempt", "status", "summary"]
        })
    }

    async fn run(&self, input: Value, shop: &Sandbox) -> ToolOutcome {
        let report = match read(&input) {
            Ok(r) => r,
            Err(refusal) => return refusal.into(),
        };
        match crate::factory::engine::accept_report(shop.plan(), report) {
            Ok(()) => ToolOutcome::done(REPORTED),
            Err(why) => Refusal::Refused(why).into(),
        }
    }
}

/// A report as the agent gave it, before the stage it is for is known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub attempt: u32,
    pub status: ReportStatus,
    pub summary: String,
    pub evidence: Vec<String>,
    pub repro: Option<String>,
    pub fixes: Vec<String>,
    pub issue: Option<kingdom_core::IssueVerdict>,
    pub feedback: Vec<kingdom_core::CommentPlan>,
    pub screenshots: Vec<Screenshot>,
}

/// The `feedback` plan, one entry per open comment.
fn feedback(value: Option<&Value>) -> Result<Vec<kingdom_core::CommentPlan>, String> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("`feedback` must be a list of objects".into()),
    };
    let text = |v: &Value, key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string()
    };
    items
        .iter()
        .map(|v| {
            let id = text(v, "id");
            if id.is_empty() {
                return Err(
                    "each `feedback` entry needs the `id` of the comment it answers".into(),
                );
            }
            let action = v
                .get("action")
                .and_then(Value::as_str)
                .and_then(kingdom_core::FeedbackAction::from_key)
                .ok_or("each `feedback.action` must be `reply`, `resolve` or `fix`")?;
            Ok(kingdom_core::CommentPlan {
                id,
                action,
                reply: text(v, "reply"),
                fix: text(v, "fix"),
                resolve: v.get("resolve").and_then(Value::as_bool).unwrap_or(false)
                    || action == kingdom_core::FeedbackAction::Resolve,
                post: true,
            })
        })
        .collect()
}

fn read(input: &Value) -> Result<Report, Refusal> {
    let bad = |detail: &str| Refusal::BadArguments {
        tool: "report_stage".to_string(),
        detail: detail.to_string(),
    };
    let attempt = input
        .get("attempt")
        .and_then(Value::as_u64)
        .filter(|n| *n >= 1 && *n <= u32::MAX as u64)
        .ok_or_else(|| bad("`attempt` must be the attempt number you were given"))?
        as u32;
    let status = match input.get("status").and_then(Value::as_str) {
        Some("done") => ReportStatus::Done,
        Some("blocked") => ReportStatus::Blocked,
        _ => return Err(bad("`status` must be `done` or `blocked`")),
    };
    let summary = input
        .get("summary")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if summary.is_empty() {
        return Err(bad("`summary` must say what you did or what is in the way"));
    }
    let strings = |field: &str| match input.get(field) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => Ok(items
            .iter()
            .filter_map(Value::as_str)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()),
        Some(_) => Err(bad(&format!("`{field}` must be a list of strings"))),
    };
    let evidence = strings("evidence")?;
    let fixes = strings("fixes")?;
    let repro = match input.get("repro") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(s.trim().to_string()).filter(|s| !s.is_empty()),
        Some(_) => return Err(bad("`repro` must be a command, as a string")),
    };
    let issue = match input.get("issue") {
        None | Some(Value::Null) => None,
        Some(v) => {
            let recommendation = v
                .get("recommendation")
                .and_then(Value::as_str)
                .and_then(kingdom_core::IssueRecommendation::from_key)
                .ok_or_else(|| bad("`issue.recommendation` must be `fix` or `comment`"))?;
            let comment = v
                .get("comment")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            if comment.is_empty() {
                return Err(bad(
                    "`issue.comment` must be the reply to the issue's author, drafted even when you recommend a fix",
                ));
            }
            Some(kingdom_core::IssueVerdict {
                recommendation,
                reason: v
                    .get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string(),
                comment: comment.to_string(),
                close: v.get("close").and_then(Value::as_bool).unwrap_or(false),
            })
        }
    };
    let feedback = feedback(input.get("feedback")).map_err(|d| bad(&d))?;
    let screenshots = screenshots(input.get("screenshots")).map_err(|d| bad(&d))?;
    Ok(Report {
        feedback,
        attempt,
        status,
        summary,
        evidence,
        repro,
        fixes,
        issue,
        screenshots,
    })
}

/// The screenshots a report points at. A path must stay inside the workspace
/// and name an image, because the page serves it from there as a picture.
fn screenshots(value: Option<&Value>) -> Result<Vec<Screenshot>, String> {
    let items = match value {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Array(items)) => items,
        Some(_) => return Err("`screenshots` must be a list of {path, caption}".into()),
    };
    let mut out = Vec::new();
    for item in items {
        let (path, caption) = match item {
            Value::String(p) => (p.as_str(), ""),
            Value::Object(o) => (
                o.get("path").and_then(Value::as_str).unwrap_or(""),
                o.get("caption").and_then(Value::as_str).unwrap_or(""),
            ),
            _ => return Err("each screenshot must be {path, caption}".into()),
        };
        let path = path.trim().trim_start_matches("./");
        if path.is_empty() {
            continue;
        }
        let image = [".png", ".jpg", ".jpeg", ".webp", ".gif"]
            .iter()
            .any(|ext| path.to_ascii_lowercase().ends_with(ext));
        let inside = !path.starts_with('/')
            && !std::path::Path::new(path)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir));
        if !image || !inside {
            return Err(format!(
                "`{path}` is not an image inside the workspace; pass the workspace-relative path"
            ));
        }
        out.push(Screenshot {
            path: path.to_string(),
            caption: caption.trim().to_string(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_fixes_are_read_as_a_list() {
        let r = read(&json!({"attempt": 1, "status": "done", "summary": "x",
            "fixes": ["a.rs:1 bug", " "]}))
        .unwrap();
        assert_eq!(r.fixes, vec!["a.rs:1 bug".to_string()]);
        assert!(
            read(&json!({"attempt": 1, "status": "done", "summary": "x", "fixes": "no"})).is_err()
        );
    }

    #[test]
    fn a_feedback_plan_reads_each_answer() {
        let ok = read(&json!({
            "attempt": 1, "status": "done", "summary": "s",
            "feedback": [
                {"id": "T1", "action": "fix", "reply": "Fixed.", "fix": "rename"},
                {"id": "R1", "action": "resolve"}
            ]
        }))
        .unwrap();
        assert_eq!(ok.feedback.len(), 2);
        assert_eq!(ok.feedback[0].action, kingdom_core::FeedbackAction::Fix);
        assert!(ok.feedback[1].resolve, "a resolve resolves");
        let bad = read(&json!({
            "attempt": 1, "status": "done", "summary": "s",
            "feedback": [{"id": "T1", "action": "ignore"}]
        }));
        assert!(bad.is_err());
    }

    #[test]
    fn an_issue_verdict_needs_a_choice_and_a_comment() {
        let r = read(&json!({"attempt": 1, "status": "done", "summary": "x",
            "issue": {"recommendation": "comment", "comment": " Wrong repo. ", "close": true}}))
        .unwrap();
        let v = r.issue.unwrap();
        assert_eq!(v.recommendation, kingdom_core::IssueRecommendation::Comment);
        assert_eq!(v.comment, "Wrong repo.");
        assert!(v.close);
        assert!(read(&json!({"attempt": 1, "status": "done", "summary": "x",
            "issue": {"recommendation": "close", "comment": "x"}}))
        .is_err());
        assert!(read(&json!({"attempt": 1, "status": "done", "summary": "x",
            "issue": {"recommendation": "fix", "comment": " "}}))
        .is_err());
    }

    #[test]
    fn screenshots_are_read_and_checked() {
        let r = read(&json!({"attempt": 1, "status": "done", "summary": "x",
            "screenshots": [{"path": "./.kingdom/artifacts/a.png", "caption": " after "},
                            ".kingdom/artifacts/b.jpg"]}))
        .unwrap();
        assert_eq!(r.screenshots.len(), 2);
        assert_eq!(r.screenshots[0].path, ".kingdom/artifacts/a.png");
        assert_eq!(r.screenshots[0].caption, "after");
        let none = read(&json!({"attempt": 1, "status": "done", "summary": "x"})).unwrap();
        assert!(none.screenshots.is_empty());
        for bad in ["/etc/a.png", "../a.png", ".kingdom/notes.txt"] {
            assert!(read(&json!({"attempt": 1, "status": "done", "summary": "x",
                "screenshots": [{"path": bad}]}))
            .is_err());
        }
    }

    #[test]
    fn a_report_needs_an_attempt_a_status_and_a_summary() {
        assert!(read(&json!({"status": "done", "summary": "x"})).is_err());
        assert!(read(&json!({"attempt": 1, "status": "finished", "summary": "x"})).is_err());
        assert!(read(&json!({"attempt": 1, "status": "done", "summary": "  "})).is_err());
        let ok = read(&json!({
            "attempt": 2, "status": "blocked", "summary": " no db ",
            "evidence": ["psql: refused", ""]
        }))
        .unwrap();
        assert_eq!(ok.attempt, 2);
        assert_eq!(ok.status, ReportStatus::Blocked);
        assert_eq!(ok.summary, "no db");
        assert_eq!(ok.evidence, vec!["psql: refused".to_string()]);
    }
}
