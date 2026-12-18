//! Feedback on the user's own pull request: the open comments taken in with
//! it, and what Design proposes doing about each -- reply, resolve, or fix.
//!
//! Only replies and resolutions go to GitHub, and only on the user's press:
//! at the gate after Design when nothing needs building, or at Ship after
//! the fixes are pushed.

use serde::{Deserialize, Serialize};

use crate::discussion::Discussion;

/// One open comment on the pull request that wants an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenComment {
    /// GitHub's id: a review thread's (`PRRT_...`), a review's or a
    /// conversation comment's.
    pub id: String,
    /// Whether it is an inline review thread, which can be replied to in
    /// place and resolved; anything else is answered on the conversation.
    #[serde(default)]
    pub thread: bool,
    /// `src/a.rs:12`, or "conversation".
    #[serde(default)]
    pub location: String,
    pub author: String,
    /// What was said, latest comment last.
    pub said: String,
}

/// What to do about one open comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FeedbackAction {
    /// Answer it, with no change to the code.
    Reply,
    /// Close it with nothing to say: already done, or not applicable.
    Resolve,
    /// Change the code, then answer it.
    Fix,
}

impl FeedbackAction {
    pub fn key(&self) -> &'static str {
        match self {
            FeedbackAction::Reply => "reply",
            FeedbackAction::Resolve => "resolve",
            FeedbackAction::Fix => "fix",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        match key.trim() {
            "reply" => Some(FeedbackAction::Reply),
            "resolve" => Some(FeedbackAction::Resolve),
            "fix" => Some(FeedbackAction::Fix),
            _ => None,
        }
    }

    /// How the user reads it.
    pub fn label(&self) -> &'static str {
        match self {
            FeedbackAction::Reply => "Reply",
            FeedbackAction::Resolve => "Resolve",
            FeedbackAction::Fix => "Fix in code",
        }
    }
}

/// Design's answer to one open comment, as the user may edit it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentPlan {
    /// The [`OpenComment::id`] it answers.
    pub id: String,
    pub action: FeedbackAction,
    /// What to post. Empty for a plain resolve.
    #[serde(default)]
    pub reply: String,
    /// For a fix: the change to make.
    #[serde(default)]
    pub fix: String,
    /// Resolve the thread once answered.
    #[serde(default)]
    pub resolve: bool,
    /// The user's tick: whether this goes out. On by default.
    #[serde(default = "yes")]
    pub post: bool,
}

fn yes() -> bool {
    true
}

/// Everything about the feedback on an item's pull request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feedback {
    /// The open comments, as taken in.
    pub open: Vec<OpenComment>,
    /// Design's plan, one per open comment, once it has reported.
    #[serde(default)]
    pub plan: Vec<CommentPlan>,
    /// What has already gone out to GitHub, by post key (`reply:ID`,
    /// `resolve:ID`, `comment:ID`), so a retry after a partial failure sends
    /// only the rest.
    #[serde(default)]
    pub posted: Vec<String>,
}

impl Feedback {
    /// The comments still wanting an answer: unresolved inline threads not
    /// written by the author, and review bodies and conversation comments by
    /// anyone else.
    pub fn from_discussion(d: &Discussion, author: &str) -> Self {
        let mut open = Vec::new();
        for r in &d.reviews {
            if r.author != author && !r.body.trim().is_empty() {
                open.push(OpenComment {
                    id: r.id.clone(),
                    thread: false,
                    location: format!("review ({})", r.verdict()),
                    author: r.author.clone(),
                    said: r.body.trim().to_string(),
                });
            }
        }
        for c in &d.comments {
            if c.author != author && !c.body.trim().is_empty() {
                open.push(OpenComment {
                    id: c.id.clone(),
                    thread: false,
                    location: "conversation".into(),
                    author: c.author.clone(),
                    said: c.body.trim().to_string(),
                });
            }
        }
        for t in d.threads.iter().filter(|t| !t.resolved) {
            let Some(first) = t.comments.first() else {
                continue;
            };
            // The author answered last: nothing is waiting on him.
            if t.comments.last().is_some_and(|c| c.author == author) {
                continue;
            }
            let said = t
                .comments
                .iter()
                .map(|c| format!("{}: {}", c.author, c.body.trim()))
                .collect::<Vec<_>>()
                .join("\n");
            open.push(OpenComment {
                id: t.id.clone(),
                thread: true,
                location: t.location(),
                author: first.author.clone(),
                said,
            });
        }
        Self {
            open,
            ..Self::default()
        }
    }

    /// The open comments, written out for Design.
    pub fn brief(&self) -> String {
        let mut out = String::from("Open comments on the pull request:\n");
        for c in &self.open {
            out.push_str(&format!(
                "\n### `{}` -- {} by {}\n{}\n",
                c.id, c.location, c.author, c.said
            ));
        }
        out
    }

    /// Whether any answer needs the code changed, so the order must be built.
    pub fn needs_build(&self) -> bool {
        self.plan.iter().any(|p| p.action == FeedbackAction::Fix)
    }

    /// The open comment `id` names.
    pub fn comment(&self, id: &str) -> Option<&OpenComment> {
        self.open.iter().find(|c| c.id == id)
    }

    /// Checks a plan answers every open comment once, and nothing else.
    pub fn check(&self, plan: &[CommentPlan]) -> Result<(), String> {
        for (n, p) in plan.iter().enumerate() {
            if plan[..n].iter().any(|q| q.id == p.id) {
                return Err(format!("`{}` is answered more than once.", p.id));
            }
            if self.comment(&p.id).is_none() {
                return Err(format!("`{}` is not one of the open comments.", p.id));
            }
            if p.action != FeedbackAction::Resolve && p.reply.trim().is_empty() {
                return Err(format!("`{}` needs a reply drafted.", p.id));
            }
            if p.action == FeedbackAction::Fix && p.fix.trim().is_empty() {
                return Err(format!("`{}` is a fix; say what to change.", p.id));
            }
        }
        let missing: Vec<&str> = self
            .open
            .iter()
            .filter(|c| !plan.iter().any(|p| p.id == c.id))
            .map(|c| c.id.as_str())
            .collect();
        if !missing.is_empty() {
            return Err(format!(
                "Every open comment needs an action; missing: {}.",
                missing.join(", ")
            ));
        }
        Ok(())
    }

    /// What Build is asked to change.
    pub fn fix_list(&self) -> String {
        self.plan
            .iter()
            .filter(|p| p.action == FeedbackAction::Fix)
            .map(|p| {
                let at = self
                    .comment(&p.id)
                    .map(|c| c.location.as_str())
                    .unwrap_or("");
                format!("- {at}: {}", p.fix.trim())
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::discussion::{ReviewThread, SubmittedReview, ThreadComment};

    fn said(author: &str, body: &str) -> ThreadComment {
        ThreadComment {
            id: format!("c-{body}"),
            author: author.into(),
            body: body.into(),
            created_at: String::new(),
        }
    }

    fn discussion() -> Discussion {
        let thread = |id: &str, resolved, comments| ReviewThread {
            id: id.into(),
            path: Some("src/a.rs".into()),
            line: Some(3),
            resolved,
            outdated: false,
            comments,
        };
        Discussion {
            reviews: vec![SubmittedReview {
                id: "R1".into(),
                author: "bob".into(),
                state: "CHANGES_REQUESTED".into(),
                body: "Please add tests.".into(),
                created_at: String::new(),
            }],
            comments: vec![said("me", "thanks")],
            threads: vec![
                thread("T1", false, vec![said("bob", "rename this")]),
                thread("T2", true, vec![said("bob", "done")]),
                thread(
                    "T3",
                    false,
                    vec![said("bob", "why?"), said("me", "because")],
                ),
            ],
            ..Default::default()
        }
    }

    fn plan(id: &str, action: FeedbackAction) -> CommentPlan {
        CommentPlan {
            id: id.into(),
            action,
            reply: "ok".into(),
            fix: "change it".into(),
            resolve: false,
            post: true,
        }
    }

    #[test]
    fn only_what_waits_on_the_author_is_open() {
        let f = Feedback::from_discussion(&discussion(), "me");
        let ids: Vec<_> = f.open.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["R1", "T1"]);
        assert!(f.open[1].thread);
        assert!(f.brief().contains("`T1`"));
    }

    #[test]
    fn a_plan_must_answer_every_open_comment() {
        let f = Feedback::from_discussion(&discussion(), "me");
        assert!(f.check(&[plan("R1", FeedbackAction::Reply)]).is_err());
        assert!(f
            .check(&[
                plan("R1", FeedbackAction::Reply),
                plan("X", FeedbackAction::Reply)
            ])
            .is_err());
        let mut blank = plan("T1", FeedbackAction::Reply);
        blank.reply.clear();
        assert!(f
            .check(&[plan("R1", FeedbackAction::Reply), blank])
            .is_err());
        assert!(f
            .check(&[
                plan("R1", FeedbackAction::Reply),
                plan("T1", FeedbackAction::Resolve)
            ])
            .is_ok());
        let twice = f.check(&[
            plan("R1", FeedbackAction::Reply),
            plan("T1", FeedbackAction::Resolve),
            plan("T1", FeedbackAction::Reply),
        ]);
        assert!(twice.unwrap_err().contains("more than once"));
    }

    #[test]
    fn only_a_fix_needs_building() {
        let mut f = Feedback::from_discussion(&discussion(), "me");
        f.plan = vec![
            plan("R1", FeedbackAction::Reply),
            plan("T1", FeedbackAction::Resolve),
        ];
        assert!(!f.needs_build());
        f.plan[1].action = FeedbackAction::Fix;
        assert!(f.needs_build());
        assert_eq!(f.fix_list(), "- src/a.rs:3: change it");
    }
}
