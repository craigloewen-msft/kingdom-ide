//! What people have already said on a pull request: its conversation
//! comments, the reviews submitted on it, and its inline review threads with
//! every reply.
//!
//! A review is briefed with it ([`crate::pull_request::review_prompt`]) so the
//! model does not re-raise points already settled, and the King can ask for it
//! again later: [`Discussion::new_since`] says what moved, and only that is
//! handed back to the model.
//!
//! Pure data. Fetching it is `kingdom_app::github::discussion`.

use crate::model::Timestamp;
use serde::{Deserialize, Serialize};

/// One comment, wherever it sits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadComment {
    /// GitHub's own id for it, which is how a later read tells new from old.
    pub id: String,
    pub author: String,
    pub body: String,
    /// As GitHub wrote it (RFC 3339).
    #[serde(default)]
    pub created_at: String,
}

/// A review somebody submitted on GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmittedReview {
    pub id: String,
    pub author: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`, ...
    pub state: String,
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub created_at: String,
}

impl SubmittedReview {
    /// The verdict in words.
    pub fn verdict(&self) -> &'static str {
        match self.state.as_str() {
            "APPROVED" => "approved",
            "CHANGES_REQUESTED" => "requested changes",
            "DISMISSED" => "review dismissed",
            "PENDING" => "pending review",
            _ => "commented",
        }
    }
}

/// An inline conversation on one line of the diff: the first comment and every
/// reply to it, in order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewThread {
    pub id: String,
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub resolved: bool,
    /// The code it was written against has since changed.
    #[serde(default)]
    pub outdated: bool,
    pub comments: Vec<ThreadComment>,
}

impl ReviewThread {
    /// `src/a.rs:12`, `src/a.rs` or `(no file)`.
    pub fn location(&self) -> String {
        match (&self.path, self.line) {
            (Some(p), Some(l)) => format!("{p}:{l}"),
            (Some(p), None) => p.clone(),
            _ => "(no file)".to_string(),
        }
    }
}

/// Everything said on a pull request, as read at one moment.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Discussion {
    /// When Kingdom read it.
    #[serde(default)]
    pub fetched_at: Option<Timestamp>,
    /// The pull request's tip at that moment.
    #[serde(default)]
    pub head_sha: String,
    #[serde(default)]
    pub comments: Vec<ThreadComment>,
    #[serde(default)]
    pub reviews: Vec<SubmittedReview>,
    #[serde(default)]
    pub threads: Vec<ReviewThread>,
}

/// The most comments of one thread put in a brief. Past it the middle is
/// elided: the opening point and the latest replies are what matter.
const THREAD_CAP: usize = 8;
/// The most characters of one comment put in a brief.
const COMMENT_CAP: usize = 2_000;

impl Discussion {
    pub fn is_empty(&self) -> bool {
        self.comments.is_empty() && self.reviews.is_empty() && self.threads.is_empty()
    }

    /// How many comments it holds, counting every reply and every review body.
    pub fn count(&self) -> usize {
        self.comments.len()
            + self
                .reviews
                .iter()
                .filter(|r| !r.body.trim().is_empty())
                .count()
            + self.threads.iter().map(|t| t.comments.len()).sum::<usize>()
    }

    /// What is in `self` that was not in `older`.
    pub fn new_since(&self, older: &Discussion) -> DiscussionDelta {
        let seen: std::collections::HashSet<&str> = older
            .comments
            .iter()
            .map(|c| c.id.as_str())
            .chain(older.reviews.iter().map(|r| r.id.as_str()))
            .chain(
                older
                    .threads
                    .iter()
                    .flat_map(|t| t.comments.iter().map(|c| c.id.as_str())),
            )
            .collect();
        let fresh = |id: &str| !seen.contains(id);
        // Bodies as last read, so a comment edited on GitHub since is seen.
        let mut bodies: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
        for c in older
            .comments
            .iter()
            .chain(older.threads.iter().flat_map(|t| t.comments.iter()))
        {
            bodies.insert(&c.id, &c.body);
        }
        for r in &older.reviews {
            bodies.insert(&r.id, &r.body);
        }
        let changed =
            |id: &str, body: &str| bodies.get(id).is_some_and(|old| old.trim() != body.trim());
        let mut edited: Vec<ThreadComment> = self
            .comments
            .iter()
            .chain(self.threads.iter().flat_map(|t| t.comments.iter()))
            .filter(|c| changed(&c.id, &c.body))
            .cloned()
            .collect();
        edited.extend(
            self.reviews
                .iter()
                .filter(|r| changed(&r.id, &r.body))
                .map(|r| ThreadComment {
                    id: r.id.clone(),
                    author: r.author.clone(),
                    body: r.body.clone(),
                    created_at: r.created_at.clone(),
                }),
        );

        let comments = self
            .comments
            .iter()
            .filter(|c| fresh(&c.id))
            .cloned()
            .collect();
        let reviews = self
            .reviews
            .iter()
            .filter(|r| fresh(&r.id))
            .cloned()
            .collect();
        let mut threads = Vec::new();
        let mut resolved = Vec::new();
        let mut reopened = Vec::new();
        for thread in &self.threads {
            let new: Vec<ThreadComment> = thread
                .comments
                .iter()
                .filter(|c| fresh(&c.id))
                .cloned()
                .collect();
            let before = older.threads.iter().find(|t| t.id == thread.id);
            if !new.is_empty() {
                threads.push(ThreadUpdate {
                    thread: thread.clone(),
                    new_from: thread.comments.len() - new.len(),
                });
            }
            if thread.resolved && before.is_some_and(|b| !b.resolved) {
                resolved.push(thread.location());
            }
            if !thread.resolved && before.is_some_and(|b| b.resolved) {
                reopened.push(thread.location());
            }
        }
        let head_moved = !older.head_sha.is_empty()
            && !self.head_sha.is_empty()
            && older.head_sha != self.head_sha;
        DiscussionDelta {
            comments,
            reviews,
            threads,
            resolved,
            reopened,
            edited,
            head_moved: head_moved.then(|| (older.head_sha.clone(), self.head_sha.clone())),
        }
    }

    /// Every id it holds, for marking what a refresh brought.
    pub fn ids(&self) -> Vec<String> {
        self.comments
            .iter()
            .map(|c| c.id.clone())
            .chain(self.reviews.iter().map(|r| r.id.clone()))
            .chain(
                self.threads
                    .iter()
                    .flat_map(|t| t.comments.iter().map(|c| c.id.clone())),
            )
            .collect()
    }
}

/// One thread that gained replies.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadUpdate {
    /// The whole thread, so the new replies are read in context.
    pub thread: ReviewThread,
    /// Index of the first new comment in it.
    pub new_from: usize,
}

/// What changed on a pull request between two reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscussionDelta {
    pub comments: Vec<ThreadComment>,
    pub reviews: Vec<SubmittedReview>,
    pub threads: Vec<ThreadUpdate>,
    /// Locations of threads resolved since.
    pub resolved: Vec<String>,
    /// Locations of threads unresolved again since.
    pub reopened: Vec<String>,
    /// Comments (and review bodies) already seen whose text was edited since,
    /// as they read now.
    pub edited: Vec<ThreadComment>,
    /// `(old, new)` tip, when somebody pushed.
    pub head_moved: Option<(String, String)>,
}

impl DiscussionDelta {
    pub fn is_empty(&self) -> bool {
        self.comments.is_empty()
            && self.reviews.is_empty()
            && self.threads.is_empty()
            && self.resolved.is_empty()
            && self.reopened.is_empty()
            && self.edited.is_empty()
            && self.head_moved.is_none()
    }

    /// The user's message asking for a fresh look, naming only what moved.
    pub fn brief(&self) -> String {
        let mut out = String::from(
            "The pull request has moved since your last review. Here is what is new.\n",
        );
        if let Some((old, new)) = &self.head_moved {
            out.push_str(&format!(
                "\n**New commits were pushed**: the tip moved from `{}` to `{}`, and your \
                 checkout now stands at the new one. Look at what changed (`git diff {}..HEAD`).\n",
                short(old),
                short(new),
                short(old),
            ));
        }
        if !self.reviews.is_empty() {
            out.push_str("\n## New reviews\n");
            for r in &self.reviews {
                push_review(&mut out, r);
            }
        }
        if !self.comments.is_empty() {
            out.push_str("\n## New comments on the conversation\n");
            for c in &self.comments {
                push_comment(&mut out, c, "");
            }
        }
        if !self.threads.is_empty() {
            out.push_str("\n## New replies on inline threads\n");
            for u in &self.threads {
                push_thread(&mut out, &u.thread, Some(u.new_from));
            }
        }
        if !self.resolved.is_empty() {
            out.push_str("\n## Threads resolved since\n");
            for at in &self.resolved {
                out.push_str(&format!("- `{at}`\n"));
            }
        }
        if !self.reopened.is_empty() {
            out.push_str("\n## Threads reopened since\n");
            for at in &self.reopened {
                out.push_str(&format!("- `{at}`\n"));
            }
        }
        if !self.edited.is_empty() {
            out.push_str("\n## Comments edited since you read them\n");
            for c in &self.edited {
                push_comment(&mut out, c, " (edited)");
            }
        }
        out.push_str(
            "\n---\n\nRe-evaluate the pull request in light of this. Say whether the author's \
             replies and any new commits actually address the points raised, drop findings that \
             are now settled, and hand back a revised review with `submit_review`.",
        );
        out
    }
}

/// The whole discussion, for a review's opening brief. Empty when nobody has
/// said anything.
pub fn discussion_brief(d: &Discussion) -> String {
    if d.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n---\n\nWhat has already been said on the pull request. Weigh it: do not repeat a \
         point somebody already raised unless you disagree or it is still unaddressed, and say \
         whether the author's replies actually settle what they answer.\n",
    );
    if !d.reviews.is_empty() {
        out.push_str("\n## Reviews submitted\n");
        for r in &d.reviews {
            push_review(&mut out, r);
        }
    }
    if !d.comments.is_empty() {
        out.push_str("\n## Conversation\n");
        for c in &d.comments {
            push_comment(&mut out, c, "");
        }
    }
    if !d.threads.is_empty() {
        out.push_str("\n## Inline threads\n");
        for t in &d.threads {
            push_thread(&mut out, t, None);
        }
    }
    out
}

fn short(sha: &str) -> String {
    sha.chars().take(12).collect()
}

fn push_review(out: &mut String, r: &SubmittedReview) {
    out.push_str(&format!("\n**@{}** {}\n", r.author, r.verdict()));
    if !r.body.trim().is_empty() {
        quote(out, &r.body);
    }
}

fn push_comment(out: &mut String, c: &ThreadComment, mark: &str) {
    out.push_str(&format!("\n**@{}**{mark}:\n", c.author));
    quote(out, &c.body);
}

/// A thread, with replies from `new_from` on marked new. Resolved threads are
/// one line unless something new is in them.
fn push_thread(out: &mut String, t: &ReviewThread, new_from: Option<usize>) {
    let mut state = Vec::new();
    if t.resolved {
        state.push("resolved");
    }
    if t.outdated {
        state.push("outdated");
    }
    let state = if state.is_empty() {
        String::new()
    } else {
        format!(" ({})", state.join(", "))
    };
    out.push_str(&format!("\n### `{}`{state}\n", t.location()));
    if t.resolved && new_from.is_none() {
        if let Some(first) = t.comments.first() {
            out.push_str(&format!(
                "@{} raised it; {} comment(s), since resolved.\n",
                first.author,
                t.comments.len()
            ));
        }
        return;
    }
    let n = t.comments.len();
    for (i, c) in t.comments.iter().enumerate() {
        // The opening comment and the latest replies; the middle elided.
        if n > THREAD_CAP && i >= 1 && i < n - (THREAD_CAP - 1) {
            if i == 1 {
                out.push_str(&format!(
                    "\n(… {} earlier replies not shown)\n",
                    n - THREAD_CAP
                ));
            }
            continue;
        }
        let mark = match new_from {
            Some(from) if i >= from => " (new)",
            _ if i > 0 => " replied",
            _ => "",
        };
        push_comment(out, c, mark);
    }
}

/// Quoted, so a heading in somebody else's words cannot pass for structure in
/// the user's own message.
fn quote(out: &mut String, body: &str) {
    let body = body.trim();
    let cut: String = body.chars().take(COMMENT_CAP).collect();
    for line in cut.lines() {
        out.push_str("> ");
        out.push_str(line);
        out.push('\n');
    }
    if cut.len() < body.len() {
        out.push_str("> (… cut short)\n");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, who: &str, body: &str) -> ThreadComment {
        ThreadComment {
            id: id.into(),
            author: who.into(),
            body: body.into(),
            created_at: String::new(),
        }
    }

    fn thread(id: &str, resolved: bool, comments: Vec<ThreadComment>) -> ReviewThread {
        ReviewThread {
            id: id.into(),
            path: Some("src/a.rs".into()),
            line: Some(12),
            resolved,
            outdated: false,
            comments,
        }
    }

    fn base() -> Discussion {
        Discussion {
            fetched_at: None,
            head_sha: "aaa".into(),
            comments: vec![c("c1", "bob", "Looks close.")],
            reviews: vec![SubmittedReview {
                id: "r1".into(),
                author: "eve".into(),
                state: "CHANGES_REQUESTED".into(),
                body: "# Not yet".into(),
                created_at: String::new(),
            }],
            threads: vec![thread("t1", false, vec![c("x1", "eve", "Off by one?")])],
        }
    }

    #[test]
    fn the_brief_quotes_everything_and_names_replies() {
        let mut d = base();
        d.threads[0].comments.push(c("x2", "ada", "Fixed in 3f2"));
        let text = discussion_brief(&d);
        assert!(text.contains("**@eve** requested changes\n> # Not yet"));
        assert!(text.contains("### `src/a.rs:12`"));
        assert!(text.contains("**@ada** replied:\n> Fixed in 3f2"));
        assert!(text.contains("> Looks close."));
    }

    #[test]
    fn nothing_said_is_no_brief() {
        assert_eq!(discussion_brief(&Discussion::default()), "");
    }

    #[test]
    fn a_resolved_thread_is_one_line() {
        let mut d = base();
        d.threads[0].resolved = true;
        let text = discussion_brief(&d);
        assert!(text.contains("(resolved)"));
        assert!(text.contains("since resolved"));
        assert!(!text.contains("Off by one?"));
    }

    #[test]
    fn a_long_thread_keeps_its_start_and_its_end() {
        let mut d = base();
        for i in 0..20 {
            d.threads[0]
                .comments
                .push(c(&format!("y{i}"), "ada", &format!("reply {i}")));
        }
        let text = discussion_brief(&d);
        assert!(text.contains("Off by one?"));
        assert!(text.contains("reply 19"));
        assert!(!text.contains("reply 3\n"));
        assert!(text.contains("earlier replies not shown"));
    }

    #[test]
    fn nothing_new_is_an_empty_delta() {
        assert!(base().new_since(&base()).is_empty());
    }

    #[test]
    fn a_reply_in_an_old_thread_is_new() {
        let mut now = base();
        now.threads[0].comments.push(c("x2", "ada", "Fixed"));
        let delta = now.new_since(&base());
        assert_eq!(delta.threads.len(), 1);
        assert_eq!(delta.threads[0].new_from, 1);
        let text = delta.brief();
        assert!(text.contains("**@ada** (new):\n> Fixed"));
        assert!(text.contains("Off by one?"), "read in context");
    }

    #[test]
    fn comments_reviews_resolutions_and_pushes_are_seen() {
        let mut now = base();
        now.comments.push(c("c2", "bob", "Ping"));
        now.reviews.push(SubmittedReview {
            id: "r2".into(),
            author: "eve".into(),
            state: "APPROVED".into(),
            body: String::new(),
            created_at: String::new(),
        });
        now.threads[0].resolved = true;
        now.head_sha = "bbb".into();
        let delta = now.new_since(&base());
        assert_eq!(delta.comments.len(), 1);
        assert_eq!(delta.reviews.len(), 1);
        assert_eq!(delta.resolved, vec!["src/a.rs:12".to_string()]);
        assert_eq!(delta.head_moved, Some(("aaa".into(), "bbb".into())));
        let text = delta.brief();
        assert!(text.contains("New commits were pushed"));
        assert!(text.contains("**@eve** approved"));
        assert!(text.contains("submit_review"));
    }

    #[test]
    fn edited_comments_and_reopened_threads_are_seen() {
        let mut older = base();
        older.threads[0].resolved = true;
        let mut now = older.clone();
        now.threads[0].resolved = false;
        now.threads[0].comments[0].body = "Off by two, actually".into();
        let delta = now.new_since(&older);
        assert!(!delta.is_empty());
        assert_eq!(delta.reopened, vec!["src/a.rs:12".to_string()]);
        assert_eq!(delta.edited.len(), 1);
        assert!(delta.threads.is_empty(), "an edit is not a new reply");
        let text = delta.brief();
        assert!(text.contains("Comments edited since"));
        assert!(text.contains("(edited):\n> Off by two, actually"));
        assert!(text.contains("Threads reopened since"));
    }
}
