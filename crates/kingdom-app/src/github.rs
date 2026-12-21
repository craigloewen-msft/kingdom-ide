//! Reading a project's pull requests from GitHub, through `gh`.
//!
//! Server-only. Shells out to the GitHub CLI for the reason `worktree.rs`
//! shells out to git: the King has already logged it in, its refusals are worth
//! showing verbatim, and it means Kingdom holds no GitHub token of its own.
//!
//! **Read-only, and that is the whole of its surface.** Two calls exist --
//! [`list`] and [`view`] -- and both only ask. Nothing in Kingdom posts a
//! review, a comment or a status to GitHub: the King asked for findings he can
//! read and act on himself, and a tool that could post would be one bug away
//! from speaking for him in public. A review plan's own commands are cut off
//! from GitHub as well; see `tools::child_environment`.
//!
//! The one write Kingdom makes is not here: finishing a plan that fixes a
//! pull request pushes its commit to that pull request's branch, with plain
//! `git push` and the King's own credentials, never forced. That is
//! `worktree::push_fix`; [`fork_url`] only works out where to.
//!
//! Every ordinary absence -- no `gh`, not logged in, no GitHub remote -- is an
//! [`PullRequestList::Unavailable`] with what to do about it, never an `Err`.

use kingdom_core::{PullRequest, PullRequestList, ReviewComment, ReviewDecision, ReviewEvent};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

/// The setting (`FACTORY_GH`, or the older `KINGDOM_GH`) that overrides which
/// `gh` is run.
///
/// The sibling of `FACTORY_CHROME_EXECUTABLE`: for a machine where `gh` is not
/// on `PATH`, and for rehearsing this feature offline against a script that
/// prints the JSON `gh` would.
pub const GH_VAR: &str = "GH";

/// How long one `gh` call may take before the King is told it did not answer.
///
/// Generous, because the first call after a while can be slow on a cold token
/// refresh, and short enough that a hung network does not leave the screen
/// spinning forever.
const PATIENCE: Duration = Duration::from_secs(30);

/// How many open pull requests one listing asks for. A screen of a hundred is
/// already more than anyone reviews in a sitting.
const MOST_LISTED: usize = 100;

/// The fields the list asks for. Named once so the parser and the request
/// cannot disagree about what came back.
const LIST_FIELDS: &str = "number,title,author,headRefName,baseRefName,headRefOid,url,isDraft,\
                           additions,deletions,changedFiles,updatedAt,reviewDecision,\
                           isCrossRepository";

/// What reading one pull request asks for beyond the listing: the
/// description, and where its branch lives and who may push to it -- which a
/// fix needs to know before any work is done on it.
const VIEW_EXTRA: &str = "body,headRepository,headRepositoryOwner,maintainerCanModify";

/// Every open pull request on the repository this project's remotes point at.
pub async fn list(city_root: &Path) -> PullRequestList {
    let repository = match repository(city_root).await {
        Ok(r) => r,
        Err(why) => return PullRequestList::Unavailable(why),
    };

    let limit = MOST_LISTED.to_string();
    let out = gh(
        city_root,
        &[
            "pr",
            "list",
            "--repo",
            &repository,
            "--state",
            "open",
            "--limit",
            &limit,
            "--json",
            LIST_FIELDS,
        ],
    )
    .await;

    match out.and_then(|json| parse_list(&json)) {
        Ok(pulls) => PullRequestList::Listed { repository, pulls },
        Err(why) => PullRequestList::Unavailable(why),
    }
}

/// One pull request, read fresh -- description included -- together with the
/// git remote it can be fetched from.
///
/// Read again at the moment a review starts rather than taken from the list
/// the King was looking at, because the list may be minutes old: a push in the
/// meantime would otherwise brief the court on one commit and check out
/// another.
pub async fn view(city_root: &Path, number: u64) -> Result<(PullRequest, String), String> {
    let repository = repository(city_root).await?;
    let fields = format!("{LIST_FIELDS},{VIEW_EXTRA}");
    let json = gh(
        city_root,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &repository,
            "--json",
            &fields,
        ],
    )
    .await?;
    let value: Value = serde_json::from_str(&json)
        .map_err(|e| format!("gh answered with something unreadable: {e}"))?;
    let pull = parse_pull(&value).ok_or_else(|| {
        "gh answered, but not with a pull request Kingdom could read.".to_string()
    })?;

    let remotes = git_remotes(city_root).await;
    let remote = remote_for(&remotes, &repository).unwrap_or_else(|| "origin".to_string());
    Ok((pull, remote))
}

/// The GraphQL query for everything said on one pull request. `gh pr view
/// --json comments` returns only the conversation, not inline threads or
/// their replies, so this asks GitHub directly.
const DISCUSSION_QUERY: &str = "query($owner:String!,$name:String!,$number:Int!){\
repository(owner:$owner,name:$name){pullRequest(number:$number){headRefOid \
comments(first:100){nodes{id author{login} body createdAt}} \
reviews(first:100){nodes{id author{login} state body createdAt}} \
reviewThreads(first:100){nodes{id isResolved isOutdated path line originalLine \
comments(first:100){nodes{id author{login} body createdAt}}}}}}}";

/// Everything said on one pull request: conversation comments, submitted
/// reviews, and every inline thread with all its replies.
///
/// Read-only, through the King's own `gh`, server-side.
pub async fn discussion(city_root: &Path, number: u64) -> Result<kingdom_core::Discussion, String> {
    let repository = repository(city_root).await?;
    let (owner, name) = repository
        .split_once('/')
        .ok_or_else(|| format!("`{repository}` is not an owner/name."))?;
    let json = gh(
        city_root,
        &[
            "api",
            "graphql",
            "-f",
            &format!("query={DISCUSSION_QUERY}"),
            "-F",
            &format!("owner={owner}"),
            "-F",
            &format!("name={name}"),
            "-F",
            &format!("number={number}"),
        ],
    )
    .await?;
    let mut d = parse_discussion(&json)?;
    d.fetched_at = kingdom_core::Timestamp::now();
    Ok(d)
}

/// Reads `gh api graphql`'s answer for [`DISCUSSION_QUERY`].
pub(crate) fn parse_discussion(json: &str) -> Result<kingdom_core::Discussion, String> {
    use kingdom_core::{Discussion, ReviewThread, SubmittedReview, ThreadComment};

    let v: Value = serde_json::from_str(json)
        .map_err(|e| format!("gh answered with something unreadable: {e}"))?;
    let pr = v
        .pointer("/data/repository/pullRequest")
        .filter(|p| !p.is_null())
        .ok_or_else(|| "GitHub did not return that pull request's discussion.".to_string())?;
    let text = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let author = |v: &Value| {
        v.pointer("/author/login")
            .and_then(Value::as_str)
            .unwrap_or("ghost")
            .to_string()
    };
    let nodes = |v: &Value, key: &str| -> Vec<Value> {
        v.get(key)
            .and_then(|c| c.get("nodes"))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let comment = |c: &Value| ThreadComment {
        id: text(c, "id"),
        author: author(c),
        body: text(c, "body"),
        created_at: text(c, "createdAt"),
    };
    Ok(Discussion {
        fetched_at: None,
        head_sha: text(pr, "headRefOid"),
        comments: nodes(pr, "comments").iter().map(comment).collect(),
        reviews: nodes(pr, "reviews")
            .iter()
            .map(|r| SubmittedReview {
                id: text(r, "id"),
                author: author(r),
                state: text(r, "state"),
                body: text(r, "body"),
                created_at: text(r, "createdAt"),
            })
            .collect(),
        threads: nodes(pr, "reviewThreads")
            .iter()
            .map(|t| ReviewThread {
                id: text(t, "id"),
                path: t.get("path").and_then(Value::as_str).map(str::to_string),
                line: t
                    .get("line")
                    .and_then(Value::as_u64)
                    .or_else(|| t.get("originalLine").and_then(Value::as_u64))
                    .map(|l| l as u32),
                resolved: t
                    .get("isResolved")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                outdated: t
                    .get("isOutdated")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                comments: nodes(t, "comments").iter().map(comment).collect(),
            })
            .collect(),
    })
}

/// Files comments on a pull request as one GitHub review whose outcome is
/// `event`: a plain comment, an approval or a request for changes.
///
/// The King's own `gh`, run by the server -- never the review plan's, which is
/// logged out on purpose. Line comments GitHub refuses (a line outside the
/// diff answers 422) are not lost: the review is sent once more with them
/// folded into its body -- unless GitHub's refusal is about the outcome itself
/// (one cannot approve or block one's own pull request), which is reported as
/// it is. Returns the review's address on GitHub.
pub async fn post_review(
    city_root: &Path,
    number: u64,
    head_sha: &str,
    comments: &[ReviewComment],
    event: ReviewEvent,
) -> Result<String, String> {
    let repository = repository(city_root).await?;
    let endpoint = format!("repos/{repository}/pulls/{number}/reviews");
    let args = ["api", endpoint.as_str(), "--method", "POST", "--input", "-"];

    let anchored = review_request(head_sha, comments, true, event);
    let answer = match gh_with(city_root, &args, Some(anchored.to_string().as_bytes())).await {
        Ok(answer) => answer,
        Err(e) if is_own_pull_request(&e) => {
            return Err(format!(
                "GitHub will not let you {} your own pull request. File it as a comment instead.",
                event.label().to_lowercase()
            ))
        }
        Err(e) if comments.iter().any(|c| c.anchor().is_some()) && is_unprocessable(&e) => {
            let flat = review_request(head_sha, comments, false, event);
            gh_with(city_root, &args, Some(flat.to_string().as_bytes())).await?
        }
        Err(e) => return Err(e),
    };
    let url = serde_json::from_str::<Value>(&answer)
        .ok()
        .and_then(|v| v.get("html_url")?.as_str().map(str::to_string))
        .unwrap_or_else(|| format!("https://github.com/{repository}/pull/{number}"));
    Ok(url)
}

/// Posts `body` as a comment on issue `number` with the user's own `gh`.
/// Returns the comment's address.
pub async fn comment_issue(city_root: &Path, number: u64, body: &str) -> Result<String, String> {
    let n = number.to_string();
    let out = gh_with(
        city_root,
        &["issue", "comment", n.as_str(), "--body-file", "-"],
        Some(body.as_bytes()),
    )
    .await?;
    let url = out
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http"));
    Ok(url
        .map(str::to_string)
        .unwrap_or_else(|| format!("issue #{number}")))
}

/// One thing to send GitHub for feedback on the user's own pull request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FeedbackPost {
    /// A reply in place, on an inline review thread.
    ThreadReply { thread: String, body: String },
    /// Mark an inline review thread resolved.
    Resolve { thread: String },
    /// A comment on the pull request's conversation, quoting what it answers.
    Comment { comment: String, body: String },
}

impl FeedbackPost {
    /// Names this post in [`kingdom_core::Feedback::posted`], so a retry
    /// skips it once it has gone out. A reply's key carries a digest of its
    /// words: one the user edits after a partial failure is new, and goes.
    pub fn key(&self) -> String {
        match self {
            FeedbackPost::ThreadReply { thread, body } => {
                format!("reply:{thread}:{:016x}", digest(body))
            }
            FeedbackPost::Resolve { thread } => format!("resolve:{thread}"),
            FeedbackPost::Comment { comment, body } => {
                format!("comment:{comment}:{:016x}", digest(body))
            }
        }
    }
}

/// FNV-1a: stable across builds and runs, unlike `DefaultHasher`, so a key
/// saved before a restart still matches after it.
fn digest(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// What answering `feedback` sends, in order: the replies and resolutions
/// the user left ticked, less any that already went out.
pub fn feedback_posts(feedback: &kingdom_core::Feedback) -> Vec<FeedbackPost> {
    let mut out = Vec::new();
    let all = feedback_posts_all(feedback);
    for p in all {
        if !feedback.posted.contains(&p.key()) {
            out.push(p);
        }
    }
    out
}

fn feedback_posts_all(feedback: &kingdom_core::Feedback) -> Vec<FeedbackPost> {
    let mut out = Vec::new();
    for p in feedback.plan.iter().filter(|p| p.post) {
        let Some(c) = feedback.comment(&p.id) else {
            continue;
        };
        let reply = p.reply.trim();
        if c.thread {
            if !reply.is_empty() {
                out.push(FeedbackPost::ThreadReply {
                    thread: c.id.clone(),
                    body: reply.to_string(),
                });
            }
            if p.resolve {
                out.push(FeedbackPost::Resolve {
                    thread: c.id.clone(),
                });
            }
        } else if !reply.is_empty() {
            let quoted: String = c.said.lines().take(3).map(|l| format!("> {l}\n")).collect();
            out.push(FeedbackPost::Comment {
                comment: c.id.clone(),
                body: format!("@{} wrote:\n{quoted}\n{reply}", c.author),
            });
        }
    }
    out
}

/// Sends `posts` for pull request `number` with the user's own `gh`.
/// Calls `sent` with each post's key as soon as GitHub takes it, so the
/// caller can record it before the next is tried. Returns how many went out.
pub async fn post_feedback(
    city_root: &Path,
    number: u64,
    posts: &[FeedbackPost],
    mut sent_one: impl FnMut(String),
) -> Result<usize, String> {
    for (done, post) in posts.iter().enumerate() {
        let sent = match post {
            FeedbackPost::ThreadReply { thread, body } => gh(
                city_root,
                &[
                    "api",
                    "graphql",
                    "-f",
                    "query=mutation($t:ID!,$b:String!){addPullRequestReviewThreadReply(input:{pullRequestReviewThreadId:$t,body:$b}){comment{id}}}",
                    "-f",
                    &format!("t={thread}"),
                    "-f",
                    &format!("b={body}"),
                ],
            )
            .await
            .map(|_| ()),
            FeedbackPost::Resolve { thread } => gh(
                city_root,
                &[
                    "api",
                    "graphql",
                    "-f",
                    "query=mutation($t:ID!){resolveReviewThread(input:{threadId:$t}){thread{id}}}",
                    "-f",
                    &format!("t={thread}"),
                ],
            )
            .await
            .map(|_| ()),
            FeedbackPost::Comment { body, .. } => comment_issue(city_root, number, body).await.map(|_| ()),
        };
        sent.map_err(|e| {
            format!(
                "{done} of {} answers went out to #{number}; then GitHub refused one: {e}",
                posts.len()
            )
        })?;
        sent_one(post.key());
    }
    Ok(posts.len())
}

/// Reads a pull request's address: `https://github.com/o/r/pull/12`
/// (with anything after it) or `o/r#12`. Returns `("o/r", 12)`, lowercased.
pub fn parse_pull_request_url(text: &str) -> Option<(String, u64)> {
    let text = text.trim();
    if let Some((repo, n)) = text.split_once('#') {
        if !repo.contains("://") && repo.matches('/').count() == 1 {
            return Some((repo.to_lowercase(), n.trim().parse().ok()?));
        }
    }
    let path = text.split_once("github.com/")?.1;
    let mut parts = path.split(['/', '?', '#']);
    let owner = parts.next().filter(|s| !s.is_empty())?;
    let name = parts.next().filter(|s| !s.is_empty())?;
    if parts.next()? != "pull" {
        return None;
    }
    let n = parts.next()?.parse().ok()?;
    Some((format!("{owner}/{name}").to_lowercase(), n))
}

/// Closes issue `number` with the user's own `gh`.
pub async fn close_issue(city_root: &Path, number: u64) -> Result<(), String> {
    let n = number.to_string();
    gh(city_root, &["issue", "close", n.as_str()])
        .await
        .map(|_| ())
}

/// Whether `gh api` failed because GitHub would not process the request --
/// for a review, almost always a comment on a line outside the diff.
fn is_unprocessable(error: &str) -> bool {
    let e = error.to_lowercase();
    e.contains("422") || e.contains("unprocessable") || e.contains("pull_request_review_thread")
}

/// Whether GitHub refused the outcome because the pull request is the
/// reviewer's own.
/// Where a pull request stands on GitHub, as Ship reads it while it waits
/// for a merge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PullState {
    /// Merged, as this commit on that branch.
    Merged { commit: String, into: String },
    /// Closed without being merged.
    Closed,
    /// Still open: merging is waiting on something, such as its checks, or
    /// on something Ship must do first.
    Open { blocked: Option<Blocked> },
}

/// Why GitHub cannot merge an open pull request yet, when it is something
/// Ship can act on rather than wait out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Blocked {
    /// Its branch conflicts with its base.
    Conflicting,
    /// Its branch is behind a base that requires it be up to date.
    Behind,
    /// One or more of its checks finished and failed.
    ChecksFailed(Vec<FailedCheck>),
}

/// A check on a pull request that finished without passing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedCheck {
    pub name: String,
    pub url: String,
    /// The GitHub Actions run behind it, when it is one: what can be re-run.
    pub run_id: Option<u64>,
}

/// The failed checks in a `statusCheckRollup`.
fn failed_checks(v: &Value) -> Vec<FailedCheck> {
    const FAILED: [&str; 5] = [
        "FAILURE",
        "TIMED_OUT",
        "CANCELLED",
        "STARTUP_FAILURE",
        "ERROR",
    ];
    let Some(rows) = v.get("statusCheckRollup").and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter(|c| {
            // A CheckRun reports `conclusion`; a commit status reports `state`.
            let verdict = c
                .get("conclusion")
                .and_then(Value::as_str)
                .or_else(|| c.get("state").and_then(Value::as_str))
                .unwrap_or_default();
            FAILED.contains(&verdict)
        })
        .map(|c| {
            let text = |k: &str| c.get(k).and_then(Value::as_str).unwrap_or_default();
            let name = [text("name"), text("context")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or("a check")
                .to_string();
            let url = [text("detailsUrl"), text("targetUrl")]
                .into_iter()
                .find(|s| !s.is_empty())
                .unwrap_or_default()
                .to_string();
            let run_id = run_id_of(&url);
            FailedCheck { name, url, run_id }
        })
        .collect()
}

/// The run id in an Actions link: `.../actions/runs/<id>/...`.
fn run_id_of(url: &str) -> Option<u64> {
    let (_, rest) = url.split_once("/actions/runs/")?;
    rest.split('/').next()?.parse().ok()
}

/// Whether a failed check's log reads like the infrastructure under it
/// failing -- a rate limit, the network, a lost runner -- rather than the
/// code: a failure that re-running, not changing the code, should cure.
pub fn is_transient_failure(log: &str) -> bool {
    const SIGNS: [&str; 14] = [
        "429 too many requests",
        "toomanyrequests",
        "rate limit",
        "failed to fetch oauth token",
        "docker pull failed",
        "econnreset",
        "etimedout",
        "could not resolve host",
        "temporary failure in name resolution",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway time",
        "lost communication with the server",
        "the runner has received a shutdown signal",
    ];
    let log = log.to_lowercase();
    SIGNS.iter().any(|s| log.contains(s))
}

impl PullState {
    /// Open, with nothing in the way that Ship could fix.
    pub const OPEN: PullState = PullState::Open { blocked: None };
}

pub(crate) fn parse_pull_state(json: &str) -> Result<PullState, String> {
    let v: Value = serde_json::from_str(json)
        .map_err(|e| format!("gh answered with something unreadable: {e}"))?;
    let base = v
        .get("baseRefName")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    Ok(
        match v.get("state").and_then(Value::as_str).unwrap_or_default() {
            "MERGED" => PullState::Merged {
                commit: v
                    .get("mergeCommit")
                    .and_then(|c| c.get("oid"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                into: base,
            },
            "CLOSED" => PullState::Closed,
            "OPEN" => PullState::Open {
                // `UNKNOWN` means GitHub is still working it out: no answer yet.
                blocked: if v.get("mergeable").and_then(Value::as_str) == Some("CONFLICTING")
                    || v.get("mergeStateStatus").and_then(Value::as_str) == Some("DIRTY")
                {
                    Some(Blocked::Conflicting)
                } else if v.get("mergeStateStatus").and_then(Value::as_str) == Some("BEHIND") {
                    Some(Blocked::Behind)
                } else {
                    let failed = failed_checks(&v);
                    (!failed.is_empty()).then_some(Blocked::ChecksFailed(failed))
                },
            },
            other => return Err(format!("gh gave no pull request state I know: {other:?}")),
        },
    )
}

/// Pull request `number`'s head commit and how many comments and reviews it
/// has: what a filed review is marked with, so a later change brings it back.
pub async fn activity(city_root: &Path, number: u64) -> Result<(String, u64), String> {
    let repository = repository(city_root).await?;
    let json = gh(
        city_root,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &repository,
            "--json",
            "number,title,url,headRefOid,comments,reviews",
        ],
    )
    .await?;
    let row = parse_listed(&format!("[{json}]"))?
        .pop()
        .ok_or("gh answered, but not with a pull request.")?;
    Ok((row.head, row.comments))
}

/// Reads whether pull request `number` is merged yet.
pub async fn pull_state(city_root: &Path, number: u64) -> Result<PullState, String> {
    let repository = repository(city_root).await?;
    let json = gh(
        city_root,
        &[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &repository,
            "--json",
            "state,mergeCommit,baseRefName,mergeable,mergeStateStatus,statusCheckRollup",
        ],
    )
    .await?;
    parse_pull_state(&json)
}

/// The tail of the failed steps' log of Actions run `run_id`.
pub async fn failed_log(city_root: &Path, run_id: u64) -> Result<String, String> {
    let repository = repository(city_root).await?;
    let log = gh(
        city_root,
        &[
            "run",
            "view",
            &run_id.to_string(),
            "--repo",
            &repository,
            "--log-failed",
        ],
    )
    .await?;
    let lines: Vec<&str> = log.lines().collect();
    Ok(lines[lines.len().saturating_sub(80)..].join("\n"))
}

/// Asks GitHub to re-run the failed jobs of Actions run `run_id`.
pub async fn rerun_failed(city_root: &Path, run_id: u64) -> Result<(), String> {
    let repository = repository(city_root).await?;
    gh(
        city_root,
        &[
            "run",
            "rerun",
            &run_id.to_string(),
            "--repo",
            &repository,
            "--failed",
        ],
    )
    .await
    .map(|_| ())
}

/// Asks GitHub to bring pull request `number`'s branch up to date with its
/// base, by merging the base in. GitHub refuses when that would conflict.
pub async fn update_branch(city_root: &Path, number: u64) -> Result<(), String> {
    let repository = repository(city_root).await?;
    gh(
        city_root,
        &[
            "pr",
            "update-branch",
            &number.to_string(),
            "--repo",
            &repository,
        ],
    )
    .await
    .map(|_| ())
}

/// The `gh` commands that approve pull request `number` and ask GitHub to
/// merge it: squashed, its branch deleted, and with `--auto` so a pull
/// request still waiting on required checks merges the moment they pass
/// rather than being refused.
pub(crate) fn approve_and_merge_args(repository: &str, number: u64) -> [Vec<String>; 2] {
    let n = number.to_string();
    let base = |verb: &str| -> Vec<String> {
        ["pr", verb, &n, "--repo", repository]
            .iter()
            .map(|s| s.to_string())
            .collect()
    };
    let mut approve = base("review");
    approve.push("--approve".into());
    let mut merge = base("merge");
    merge.extend(["--squash", "--delete-branch", "--auto"].map(String::from));
    [approve, merge]
}

/// Whether a pull request in `state` may be approved now. Not one already
/// merged or closed, and not one whose head must still change -- conflicting
/// with its base or behind it -- because the approval would outlive that head.
/// Failed or pending checks do not stop it: `--auto` waits on them.
pub(crate) fn should_approve(state: &PullState) -> bool {
    !matches!(
        state,
        PullState::Merged { .. }
            | PullState::Closed
            | PullState::Open {
                blocked: Some(Blocked::Conflicting | Blocked::Behind)
            }
    )
}

/// Approves pull request `number` and asks GitHub to merge it, with the
/// user's own `gh`. Approval GitHub refuses because the pull request is his
/// own is skipped rather than fatal: he may still merge it. Returns where it
/// stands after.
pub async fn approve_and_merge(city_root: &Path, number: u64) -> Result<PullState, String> {
    let repository = repository(city_root).await?;
    // Already done, by a Ship that was interrupted, or by hand on GitHub --
    // or not mergeable as it stands. An approval cannot be taken back, so a
    // pull request that conflicts with or lags its base is not approved
    // until Ship has dealt with that and the head it approves is final.
    match pull_state(city_root, number).await {
        Ok(state) if !should_approve(&state) => return Ok(state),
        _ => {}
    }
    let [approve, merge] = approve_and_merge_args(&repository, number);
    let approve: Vec<&str> = approve.iter().map(String::as_str).collect();
    match gh(city_root, &approve).await {
        Ok(_) => {}
        Err(e) if is_own_pull_request(&e) => {}
        Err(e) => return Err(format!("GitHub would not approve #{number}: {e}")),
    }
    let merge: Vec<&str> = merge.iter().map(String::as_str).collect();
    if let Err(e) = gh(city_root, &merge).await {
        // `--auto` is refused where the repository has auto-merge off; a plain
        // merge is then the only way, and its own refusal is the answer.
        let plain: Vec<&str> = merge.iter().copied().filter(|a| *a != "--auto").collect();
        if let Err(e2) = gh(city_root, &plain).await {
            return Err(format!("GitHub would not merge #{number}: {e2}\n({e})"));
        }
    }
    pull_state(city_root, number).await
}

fn is_own_pull_request(error: &str) -> bool {
    error.to_lowercase().contains("your own pull request")
}

/// The body of `POST /repos/{o}/{r}/pulls/{n}/reviews`.
///
/// General comments go in the review's body. Anchored ones go on their lines
/// when `inline`, else into the body as `` `path:line` `` with their text -- the
/// fallback when GitHub refuses a line.
pub(crate) fn review_request(
    head_sha: &str,
    comments: &[ReviewComment],
    inline: bool,
    event: ReviewEvent,
) -> Value {
    let mut body: Vec<String> = Vec::new();
    let mut lines: Vec<Value> = Vec::new();
    for c in comments {
        let text = c.body.trim();
        if text.is_empty() {
            continue;
        }
        match c.anchor() {
            Some((path, line)) if inline => lines.push(serde_json::json!({
                "path": path, "line": line, "side": "RIGHT", "body": text,
            })),
            Some(_) => body.push(format!("**`{}`**\n\n{text}", c.location())),
            None => body.push(text.to_string()),
        }
    }
    let mut request = serde_json::json!({
        "event": event.api_name(),
        "body": body.join("\n\n---\n\n"),
        "comments": lines,
    });
    if !head_sha.is_empty() {
        request["commit_id"] = Value::String(head_sha.to_string());
    }
    request
}

/// `owner/name` of the repository `gh` resolves this project to.
pub(crate) async fn repository(city_root: &Path) -> Result<String, String> {
    if !city_root.join(".git").exists() {
        return Err("This project is not a git repository, so it has no pull requests.".into());
    }
    let json = gh(city_root, &["repo", "view", "--json", "nameWithOwner"]).await?;
    serde_json::from_str::<Value>(&json)
        .ok()
        .and_then(|v| v.get("nameWithOwner")?.as_str().map(str::to_string))
        .filter(|name| !name.is_empty())
        .ok_or_else(|| "gh could not say which GitHub repository this project is.".to_string())
}

/// Lets a test point `gh` at a fake without touching the environment.
#[cfg(test)]
pub(crate) mod testing {
    pub(crate) static GH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
}

/// An issue or pull request as intake reads it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub labels: Vec<String>,
    pub url: String,
    /// A pull request's head commit. Empty for an issue.
    pub head: String,
    /// How many comments and reviews a pull request has. Zero for an issue.
    pub comments: u64,
    /// `OPEN`, `CLOSED` or `MERGED`; empty when unread, which counts as open.
    pub state: String,
    pub draft: bool,
    /// GitHub's aggregate `reviewDecision`; empty when unread or none.
    pub decision: String,
    /// A pull request's reviews and comments, for who said what when.
    pub reviews: Vec<kingdom_core::sync::ReviewRow>,
    pub said: Vec<kingdom_core::sync::CommentRow>,
}

/// What intake asks `gh` for about a pull request.
const PR_FIELDS: &str =
    "number,title,body,author,labels,url,headRefOid,comments,reviews,state,isDraft,reviewDecision";
/// What intake asks `gh` for about an issue.
const ISSUE_FIELDS: &str = "number,title,body,author,labels,url,state,comments";

/// The login `gh` is signed in as: whose reviews count as the user's.
pub async fn viewer(city_root: &Path) -> Result<String, String> {
    let login = gh(city_root, &["api", "user", "--jq", ".login"]).await?;
    Ok(login.trim().to_string())
}

/// Every review of pull request `number`, from GitHub's REST API: the only
/// shape `gh` offers that names the commit each review was of. `gh pr
/// --json reviews` leaves the commit out.
pub async fn reviews(
    city_root: &Path,
    number: u64,
) -> Result<Vec<kingdom_core::sync::ReviewRow>, String> {
    let repository = repository(city_root).await?;
    let path = format!("repos/{repository}/pulls/{number}/reviews?per_page=100");
    let json = gh(city_root, &["api", &path, "--paginate"]).await?;
    parse_reviews(&json)
}

/// Reads the REST reviews `gh api --paginate` prints: one array per page,
/// back to back.
pub(crate) fn parse_reviews(json: &str) -> Result<Vec<kingdom_core::sync::ReviewRow>, String> {
    let mut rows = Vec::new();
    for page in serde_json::Deserializer::from_str(json).into_iter::<Vec<Value>>() {
        let page = page.map_err(|e| format!("gh answered with something unreadable: {e}"))?;
        rows.extend(page.iter().map(|r| kingdom_core::sync::ReviewRow {
            author: text(r, &["user", "login"]),
            state: text(r, &["state"]),
            commit: text(r, &["commit_id"]),
            at: text(r, &["submitted_at"]),
        }));
    }
    Ok(rows)
}

/// One pull request (`pull`) or issue, read whatever its state, for intake:
/// the ones a listing of open work no longer shows.
pub async fn one(city_root: &Path, pull: bool, number: u64) -> Result<Listed, String> {
    let repository = repository(city_root).await?;
    let n = number.to_string();
    let json = gh(
        city_root,
        &[
            if pull { "pr" } else { "issue" },
            "view",
            &n,
            "--repo",
            &repository,
            "--json",
            if pull { PR_FIELDS } else { ISSUE_FIELDS },
        ],
    )
    .await?;
    parse_listed(&format!("[{json}]"))?
        .pop()
        .ok_or_else(|| "gh answered, but not with what was asked.".to_string())
}

/// How many issues or pull requests one poll asks for.
const MOST_POLLED: &str = "50";

/// Open issues on the project's repository carrying every one of `labels`.
/// Returns the repository's name with them.
pub async fn issues(city_root: &Path, labels: &[String]) -> Result<(String, Vec<Listed>), String> {
    let repository = repository(city_root).await?;
    let mut args = vec![
        "issue",
        "list",
        "--repo",
        &repository,
        "--state",
        "open",
        "--limit",
        MOST_POLLED,
        "--json",
        ISSUE_FIELDS,
    ];
    for label in labels {
        args.push("--label");
        args.push(label);
    }
    let json = gh(city_root, &args).await?;
    Ok((repository.clone(), parse_listed(&json)?))
}

/// Open pull requests on the project's repository -- only those whose review
/// was requested from the signed-in user when `asked_of_me`.
pub async fn review_requests(
    city_root: &Path,
    asked_of_me: bool,
) -> Result<(String, Vec<Listed>), String> {
    let repository = repository(city_root).await?;
    let mut args = vec![
        "pr",
        "list",
        "--repo",
        &repository,
        "--state",
        "open",
        "--limit",
        MOST_POLLED,
        "--json",
        PR_FIELDS,
    ];
    if asked_of_me {
        args.extend(["--search", "review-requested:@me"]);
    }
    let json = gh(city_root, &args).await?;
    Ok((repository.clone(), parse_listed(&json)?))
}

pub(crate) fn parse_listed(json: &str) -> Result<Vec<Listed>, String> {
    let rows: Vec<Value> = serde_json::from_str(json)
        .map_err(|e| format!("gh answered with something that is not a list: {e}"))?;
    Ok(rows
        .iter()
        .filter_map(|v| {
            Some(Listed {
                number: v.get("number")?.as_u64()?,
                title: v.get("title")?.as_str()?.to_string(),
                body: v
                    .get("body")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                author: v
                    .get("author")
                    .and_then(|a| a.get("login"))
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                labels: v
                    .get("labels")
                    .and_then(Value::as_array)
                    .map(|ls| {
                        ls.iter()
                            .filter_map(|l| l.get("name")?.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default(),
                url: v
                    .get("url")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                head: v
                    .get("headRefOid")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                comments: ["comments", "reviews"]
                    .iter()
                    .filter_map(|k| v.get(*k).and_then(Value::as_array))
                    .map(|a| a.len() as u64)
                    .sum(),
                state: text(v, &["state"]),
                draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
                decision: text(v, &["reviewDecision"]),
                reviews: each(v, "reviews")
                    .map(|r| kingdom_core::sync::ReviewRow {
                        author: text(r, &["author", "login"]),
                        state: text(r, &["state"]),
                        // Not in `gh`'s shape; [`reviews`] reads it.
                        commit: text(r, &["commit", "oid"]),
                        at: text(r, &["submittedAt"]),
                    })
                    .collect(),
                said: each(v, "comments")
                    .map(|c| kingdom_core::sync::CommentRow {
                        author: text(c, &["author", "login"]),
                        at: text(c, &["createdAt"]),
                    })
                    .collect(),
            })
        })
        .collect())
}

/// The string at `path` in `v`, or empty.
fn text(v: &Value, path: &[&str]) -> String {
    path.iter()
        .try_fold(v, |v, k| v.get(*k))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The rows of the array `key` in `v`, or none.
fn each<'a>(v: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    v.get(key).and_then(Value::as_array).into_iter().flatten()
}

/// Runs `gh` in the project, returning its stdout or a sentence for the King.
async fn gh(cwd: &Path, args: &[&str]) -> Result<String, String> {
    gh_with(cwd, args, None).await
}

/// [`gh`], for the factory's watch on shipped work.
pub(crate) async fn gh_text(cwd: &Path, args: &[&str]) -> Result<String, String> {
    gh(cwd, args).await
}

/// [`gh`], with `input` fed to its stdin (for `--input -`).
async fn gh_with(cwd: &Path, args: &[&str], input: Option<&[u8]>) -> Result<String, String> {
    use tokio::io::AsyncWriteExt as _;

    let program = crate::profile::env(GH_VAR)
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| "gh".to_string());
    #[cfg(test)]
    let program = testing::GH
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or(program);

    let mut command = tokio::process::Command::new(&program);
    command
        .args(args)
        .current_dir(cwd)
        // Never a prompt: there is no terminal for it to wait on, and a `gh`
        // waiting on one would hold this request until the timeout.
        .env("GH_PROMPT_DISABLED", "1")
        .env("GH_NO_UPDATE_NOTIFIER", "1")
        .stdin(if input.is_some() {
            std::process::Stdio::piped()
        } else {
            std::process::Stdio::null()
        })
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);

    let run = async {
        let mut child = command.spawn()?;
        if let (Some(bytes), Some(mut stdin)) = (input, child.stdin.take()) {
            stdin.write_all(bytes).await?;
            // Dropped, so `gh` sees the end of its input.
        }
        child.wait_with_output().await
    };
    let output = match tokio::time::timeout(PATIENCE, run).await {
        Err(_) => {
            return Err(format!(
                "GitHub did not answer within {} seconds. Check the network and try again.",
                PATIENCE.as_secs()
            ))
        }
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "The GitHub CLI (`gh`) is not installed, and Kingdom reads pull \
                        requests through it. Install it from https://cli.github.com and run \
                        `gh auth login`."
                    .to_string(),
            )
        }
        Ok(Err(e)) => return Err(format!("`{program}` could not be run: {e}")),
        Ok(Ok(output)) => output,
    };

    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).to_string());
    }
    Err(trouble(&String::from_utf8_lossy(&output.stderr)))
}

/// `gh`'s refusal, in words that say what to do about it.
///
/// Matched on the text because `gh` has no distinct exit codes for these. A
/// miss costs little: the King is shown `gh`'s own words instead.
fn trouble(stderr: &str) -> String {
    let said = stderr.trim();
    let lower = said.to_lowercase();
    if lower.contains("gh auth login") || lower.contains("not logged in") {
        return "The GitHub CLI is not logged in. Run `gh auth login` in a terminal, then \
                refresh."
            .to_string();
    }
    if lower.contains("no git remotes")
        || lower.contains("none of the git remotes")
        || lower.contains("not a git repository")
    {
        return "This project has no GitHub remote, so it has no pull requests to review."
            .to_string();
    }
    if said.is_empty() {
        "gh failed without saying why.".to_string()
    } else {
        format!("gh refused: {said}")
    }
}

/// A listing, read.
pub(crate) fn parse_list(json: &str) -> Result<Vec<PullRequest>, String> {
    let value: Value = serde_json::from_str(json)
        .map_err(|e| format!("gh answered with something unreadable: {e}"))?;
    let rows = value
        .as_array()
        .ok_or_else(|| "gh answered with something other than a list.".to_string())?;
    Ok(rows.iter().filter_map(parse_pull).collect())
}

/// One pull request out of `gh`'s JSON. `None` only when it has no number,
/// which is the one field nothing can stand in for.
fn parse_pull(v: &Value) -> Option<PullRequest> {
    let text = |key: &str| {
        v.get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let count = |key: &str| v.get(key).and_then(Value::as_u64).unwrap_or(0);
    let flag = |key: &str| v.get(key).and_then(Value::as_bool).unwrap_or(false);

    Some(PullRequest {
        number: v.get("number")?.as_u64()?,
        title: text("title"),
        author: v
            .get("author")
            .and_then(|a| a.get("login"))
            .and_then(Value::as_str)
            .unwrap_or("someone")
            .to_string(),
        head: text("headRefName"),
        base: text("baseRefName"),
        head_sha: text("headRefOid"),
        url: text("url"),
        draft: flag("isDraft"),
        additions: count("additions"),
        deletions: count("deletions"),
        changed_files: count("changedFiles"),
        updated_at: text("updatedAt"),
        decision: ReviewDecision::from_github(&text("reviewDecision")),
        from_fork: flag("isCrossRepository"),
        body: text("body"),
        head_repository: head_repository(v),
        maintainer_can_modify: flag("maintainerCanModify"),
    })
}

/// `owner/name` of the head branch's repository, from the two objects `gh`
/// splits it into. `None` when either is missing -- a listing, or a fork that
/// has since been deleted.
fn head_repository(v: &Value) -> Option<String> {
    let name = v.get("headRepository")?.get("name")?.as_str()?;
    let owner = v.get("headRepositoryOwner")?.get("login")?.as_str()?;
    (!name.is_empty() && !owner.is_empty()).then(|| format!("{owner}/{name}"))
}

/// The URL a fork can be pushed to, spelled the way the King's own remote is.
///
/// Built from the remote rather than from a fixed `https://github.com/` so the
/// push uses whatever the King already authenticates with: an ssh remote gets
/// an ssh URL for the fork, and an https remote an https one. Swaps only the
/// `owner/name` path, keeping host, user and port. `None` when the remote's
/// URL is not one this can read.
pub(crate) fn fork_url(remote_url: &str, repository: &str) -> Option<String> {
    let url = remote_url.trim().trim_end_matches('/');
    let suffix = if url.ends_with(".git") { ".git" } else { "" };
    let url = url.strip_suffix(".git").unwrap_or(url);
    let prefix = match url.split_once("://") {
        Some((scheme, rest)) => {
            let (host, _) = rest.split_once('/')?;
            format!("{scheme}://{host}/")
        }
        None => {
            let (host, _) = url.rsplit_once(':')?;
            format!("{host}:")
        }
    };
    slug_of(remote_url)?;
    Some(format!("{prefix}{}{suffix}", repository.trim()))
}

/// `git remote -v`, or nothing.
async fn git_remotes(cwd: &Path) -> String {
    tokio::process::Command::new("git")
        .args(["remote", "-v"])
        .current_dir(cwd)
        .output()
        .await
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
        .unwrap_or_default()
}

/// Which git remote points at `repository` (`owner/name`), read from
/// `git remote -v`.
///
/// Needed because a fork-and-upstream checkout has two remotes and the pull
/// request lives on only one of them. Compared case-insensitively, because
/// GitHub is.
pub(crate) fn remote_for(remotes: &str, repository: &str) -> Option<String> {
    let wanted = repository.trim().to_lowercase();
    remotes.lines().find_map(|line| {
        let mut parts = line.split_whitespace();
        let name = parts.next()?;
        let url = parts.next()?;
        (slug_of(url)? == wanted).then(|| name.to_string())
    })
}

/// `owner/name` out of any of the shapes a GitHub remote URL comes in:
/// `https://github.com/o/r.git`, `git@github.com:o/r.git`,
/// `ssh://git@github.com/o/r`.
fn slug_of(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    // The path is whatever follows the host, which is after the last `:` of an
    // scp-style address or the third `/` of a URL.
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/')?.1,
        None => url.rsplit_once(':')?.1,
    };
    let mut segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segments.len() < 2 {
        return None;
    }
    let name = segments.pop()?;
    let owner = segments.pop()?;
    Some(format!("{owner}/{name}").to_lowercase())
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_pull_request_whose_head_is_final_is_approved() {
        use super::{should_approve, Blocked, PullState};
        let open = |blocked| PullState::Open { blocked };
        assert!(should_approve(&open(None)));
        assert!(should_approve(&open(Some(Blocked::ChecksFailed(
            Vec::new()
        )))));
        assert!(!should_approve(&open(Some(Blocked::Conflicting))));
        assert!(!should_approve(&open(Some(Blocked::Behind))));
        assert!(!should_approve(&PullState::Closed));
    }

    use super::*;

    #[test]
    fn a_pull_requests_address_is_read_either_way() {
        let want = Some(("microsoft/mxc".to_string(), 1954));
        assert_eq!(
            parse_pull_request_url("https://github.com/microsoft/mxc/pull/1954"),
            want
        );
        assert_eq!(
            parse_pull_request_url("https://github.com/Microsoft/mxc/pull/1954/files#r1"),
            want
        );
        assert_eq!(parse_pull_request_url("microsoft/mxc#1954"), want);
        assert_eq!(
            parse_pull_request_url("https://github.com/microsoft/mxc/issues/1954"),
            None
        );
        assert_eq!(parse_pull_request_url("nonsense"), None);
    }

    #[test]
    fn only_ticked_answers_go_out_and_threads_are_answered_in_place() {
        use kingdom_core::{CommentPlan, Feedback, FeedbackAction, OpenComment};
        let open = |id: &str, thread| OpenComment {
            id: id.into(),
            thread,
            location: String::new(),
            author: "bob".into(),
            said: "please".into(),
        };
        let plan = |id: &str, action, resolve, post| CommentPlan {
            id: id.into(),
            action,
            reply: if action == FeedbackAction::Resolve {
                String::new()
            } else {
                "ok".into()
            },
            fix: String::new(),
            resolve,
            post,
        };
        let f = Feedback {
            open: vec![
                open("T1", true),
                open("T2", true),
                open("R1", false),
                open("C1", false),
            ],
            plan: vec![
                plan("T1", FeedbackAction::Fix, true, true),
                plan("T2", FeedbackAction::Resolve, true, true),
                plan("R1", FeedbackAction::Reply, false, true),
                plan("C1", FeedbackAction::Reply, false, false),
            ],
            posted: vec![],
        };
        let posts = feedback_posts(&f);
        assert_eq!(
            posts,
            [
                FeedbackPost::ThreadReply {
                    thread: "T1".into(),
                    body: "ok".into()
                },
                FeedbackPost::Resolve {
                    thread: "T1".into()
                },
                FeedbackPost::Resolve {
                    thread: "T2".into()
                },
                FeedbackPost::Comment {
                    comment: "R1".into(),
                    body: "@bob wrote:\n> please\n\nok".into()
                },
            ]
        );
        // A retry after GitHub took the first two sends only the rest.
        let mut retry = f.clone();
        retry.posted = posts[..2].iter().map(FeedbackPost::key).collect();
        assert_eq!(feedback_posts(&retry), posts[2..]);
        // ...but a reply the user rewrote after it went out goes again.
        let mut edited = retry.clone();
        let first = edited
            .plan
            .iter_mut()
            .find(|p| matches!(&posts[0], FeedbackPost::ThreadReply { thread, .. } if *thread == p.id) || matches!(&posts[0], FeedbackPost::Comment { comment, .. } if *comment == p.id))
            .unwrap();
        first.reply.push_str(" (edited)");
        assert_eq!(feedback_posts(&edited).len(), posts.len() - 1);
    }

    const LISTING: &str = r#"[
      {"number": 12, "title": "Add the login page", "author": {"login": "ada"},
       "headRefName": "login", "baseRefName": "main", "headRefOid": "abc123",
       "url": "https://github.com/o/r/pull/12", "isDraft": true, "additions": 40,
       "deletions": 3, "changedFiles": 4, "updatedAt": "2025-05-01T10:00:00Z",
       "reviewDecision": "REVIEW_REQUIRED", "isCrossRepository": true},
      {"title": "no number, so not a pull request"},
      {"number": 9, "title": "Older", "author": null, "reviewDecision": ""}
    ]"#;

    #[test]
    fn approving_and_merging_asks_for_a_squash_that_waits_for_checks() {
        let [approve, merge] = approve_and_merge_args("o/r", 7);
        assert_eq!(approve, ["pr", "review", "7", "--repo", "o/r", "--approve"]);
        assert_eq!(
            merge,
            [
                "pr",
                "merge",
                "7",
                "--repo",
                "o/r",
                "--squash",
                "--delete-branch",
                "--auto"
            ]
        );
    }

    #[test]
    fn a_pull_requests_state_is_read_with_its_merge_commit() {
        let merged = parse_pull_state(
            r#"{"state":"MERGED","mergeCommit":{"oid":"abc"},"baseRefName":"main"}"#,
        )
        .unwrap();
        assert_eq!(
            merged,
            PullState::Merged {
                commit: "abc".into(),
                into: "main".into()
            }
        );
        assert_eq!(
            parse_pull_state(r#"{"state":"OPEN","mergeCommit":null}"#).unwrap(),
            PullState::OPEN
        );
        assert_eq!(
            parse_pull_state(r#"{"state":"CLOSED"}"#).unwrap(),
            PullState::Closed
        );
    }

    #[test]
    fn an_open_pull_request_says_what_stands_in_its_way() {
        let open = |m: &str, s: &str| {
            parse_pull_state(&format!(
                r#"{{"state":"OPEN","mergeable":"{m}","mergeStateStatus":"{s}"}}"#
            ))
            .unwrap()
        };
        assert_eq!(open("MERGEABLE", "CLEAN"), PullState::OPEN);
        assert_eq!(
            open("UNKNOWN", "UNKNOWN"),
            PullState::OPEN,
            "still computing"
        );
        assert_eq!(
            open("MERGEABLE", "BEHIND"),
            PullState::Open {
                blocked: Some(Blocked::Behind)
            }
        );
        for (m, s) in [("CONFLICTING", "DIRTY"), ("CONFLICTING", "UNKNOWN")] {
            assert_eq!(
                open(m, s),
                PullState::Open {
                    blocked: Some(Blocked::Conflicting)
                }
            );
        }
    }

    /// WO-160: approved, but BLOCKED by a failed `smoke-test` (a Docker Hub
    /// rate limit). Ship must see the failed check, not wait it out as open.
    #[test]
    fn a_failed_check_is_something_in_the_way() {
        let state = parse_pull_state(
            r#"{"state":"OPEN","mergeable":"MERGEABLE","mergeStateStatus":"BLOCKED",
                "reviewDecision":"APPROVED","baseRefName":"main",
                "statusCheckRollup":[{"__typename":"CheckRun","conclusion":"FAILURE",
                  "detailsUrl":"https://github.com/o/r/actions/runs/49905402953/job/153803700013",
                  "name":"smoke-test","status":"COMPLETED","workflowName":"Smoke Test"}]}"#,
        )
        .unwrap();
        let PullState::Open { blocked } = &state else {
            panic!("still open: {state:?}")
        };
        assert!(
            blocked.is_some(),
            "a failed check blocks the merge, yet Ship reads {state:?} and just waits"
        );
        let shown = format!("{blocked:?}");
        assert!(shown.contains("smoke-test"), "names the check: {shown}");
        assert!(shown.contains("49905402953"), "carries the run: {shown}");
    }

    #[test]
    fn a_rate_limited_pull_is_transient_and_a_failing_test_is_not() {
        assert!(is_transient_failure(
            "smoke-test\tInitialize containers\tError response from daemon: failed to \
             authorize: failed to fetch oauth token: unexpected status: 429 Too Many Requests"
        ));
        assert!(!is_transient_failure(
            "test emails::three_images ... FAILED\nassertion `left == right` failed"
        ));
    }

    #[test]
    fn passing_or_pending_checks_are_nothing_in_the_way() {
        let state = parse_pull_state(
            r#"{"state":"OPEN","mergeStateStatus":"BLOCKED","statusCheckRollup":[
                {"conclusion":"SUCCESS","name":"a"},{"conclusion":"","status":"IN_PROGRESS","name":"b"}]}"#,
        )
        .unwrap();
        assert_eq!(state, PullState::OPEN);
    }

    #[test]
    fn a_listed_pull_request_carries_its_head_and_how_much_was_said() {
        let rows = parse_listed(
            r#"[{"number":3,"title":"t","url":"u","headRefOid":"h1",
                 "comments":[{},{}],"reviews":[{}]}]"#,
        )
        .unwrap();
        assert_eq!(rows[0].head, "h1");
        assert_eq!(rows[0].comments, 3);
    }

    /// Abridged from `gh api repos/o/r/pulls/7/reviews --paginate`: two pages.
    #[test]
    fn rest_reviews_name_the_commit_each_was_of() {
        let json = r#"[{"id":1,"node_id":"PRR_1","user":{"login":"craigloewen-msft","id":9,"type":"User"},
            "body":"Please rename.","state":"CHANGES_REQUESTED","html_url":"https://github.com/o/r/pull/7#pullrequestreview-1",
            "pull_request_url":"https://api.github.com/repos/o/r/pulls/7","author_association":"MEMBER",
            "submitted_at":"2026-01-02T10:00:00Z","commit_id":"0a1b2c"}]
            [{"id":2,"user":{"login":"bob"},"body":"","state":"COMMENTED",
            "submitted_at":"2026-01-03T10:00:00Z","commit_id":"0a1b2c"}]"#;
        let rows = parse_reviews(json).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].author, "craigloewen-msft");
        assert_eq!(rows[0].state, "CHANGES_REQUESTED");
        assert_eq!(rows[0].commit, "0a1b2c");
        assert_eq!(rows[0].at, "2026-01-02T10:00:00Z");
        assert_eq!(rows[1].author, "bob");
        assert!(parse_reviews("").unwrap().is_empty());
    }

    #[test]
    fn a_listed_pull_request_carries_its_state_and_who_reviewed_it() {
        let rows = parse_listed(
            r#"[{"number":3,"title":"t","url":"u","headRefOid":"h1","state":"MERGED",
                 "isDraft":true,
                 "comments":[{"author":{"login":"bob"},"createdAt":"T1"}],
                 "reviews":[{"author":{"login":"ada"},"state":"APPROVED",
                             "commit":{"oid":"h1"},"submittedAt":"T2"}]}]"#,
        )
        .unwrap();
        let r = &rows[0];
        assert_eq!((r.state.as_str(), r.draft), ("MERGED", true));
        assert_eq!(r.said[0].author, "bob");
        assert_eq!(r.reviews[0].author, "ada");
        assert_eq!(r.reviews[0].commit, "h1");
        assert_eq!(r.reviews[0].at, "T2");
        let bare = parse_listed(r#"[{"number":4,"title":"t"}]"#).unwrap();
        assert!(bare[0].state.is_empty() && bare[0].reviews.is_empty() && !bare[0].draft);
    }

    #[test]
    fn a_discussion_is_read_with_every_reply() {
        let json = r#"{"data":{"repository":{"pullRequest":{"headRefOid":"abc",
          "comments":{"nodes":[{"id":"C1","author":{"login":"bob"},"body":"Hi","createdAt":"t"}]},
          "reviews":{"nodes":[{"id":"R1","author":null,"state":"APPROVED","body":"","createdAt":"t"}]},
          "reviewThreads":{"nodes":[{"id":"T1","isResolved":false,"isOutdated":true,
            "path":"a.rs","line":null,"originalLine":7,
            "comments":{"nodes":[
              {"id":"X1","author":{"login":"eve"},"body":"Why?","createdAt":"t"},
              {"id":"X2","author":{"login":"ada"},"body":"Because.","createdAt":"t"}]}}]}}}}}"#;
        let d = parse_discussion(json).unwrap();
        assert_eq!(d.head_sha, "abc");
        assert_eq!(d.comments[0].author, "bob");
        assert_eq!(d.reviews[0].author, "ghost");
        let t = &d.threads[0];
        assert_eq!((t.line, t.outdated), (Some(7), true));
        assert_eq!(t.comments[1].body, "Because.");
        assert!(parse_discussion(r#"{"data":{"repository":{"pullRequest":null}}}"#).is_err());
    }

    #[test]
    fn a_review_request_puts_each_comment_in_its_place() {
        let comments = [
            ReviewComment::general("Overall fine."),
            ReviewComment {
                path: Some("src/a.rs".into()),
                line: Some(7),
                body: "Off by one.".into(),
            },
            ReviewComment::general("   "),
        ];
        let r = review_request("abc", &comments, true, ReviewEvent::Comment);
        assert_eq!(r["event"], "COMMENT");
        assert_eq!(r["commit_id"], "abc");
        assert_eq!(r["body"], "Overall fine.");
        assert_eq!(r["comments"][0]["path"], "src/a.rs");
        assert_eq!(r["comments"][0]["line"], 7);
        assert_eq!(r["comments"][0]["side"], "RIGHT");

        let flat = review_request("abc", &comments, false, ReviewEvent::Comment);
        assert_eq!(flat["comments"].as_array().unwrap().len(), 0);
        let body = flat["body"].as_str().unwrap();
        assert!(body.contains("Overall fine.") && body.contains("`src/a.rs:7`"));
        assert!(body.contains("Off by one."));

        assert!(is_unprocessable(
            "gh refused: HTTP 422: Unprocessable Entity"
        ));
        assert!(!is_unprocessable("gh refused: HTTP 404"));
    }

    #[test]
    fn a_review_request_carries_the_chosen_outcome() {
        let one = [ReviewComment::general("Looks good.")];
        for (event, name) in [
            (ReviewEvent::Comment, "COMMENT"),
            (ReviewEvent::Approve, "APPROVE"),
            (ReviewEvent::RequestChanges, "REQUEST_CHANGES"),
        ] {
            assert_eq!(review_request("abc", &one, true, event)["event"], name);
        }

        let bare = review_request("abc", &[], true, ReviewEvent::Approve);
        assert_eq!(bare["event"], "APPROVE");
        assert_eq!(bare["body"], "");
        assert_eq!(bare["comments"].as_array().unwrap().len(), 0);

        assert!(is_own_pull_request(
            "gh refused: Unprocessable Entity: Can not approve your own pull request"
        ));
        assert!(!is_own_pull_request("gh refused: HTTP 422"));
    }

    #[test]
    fn a_listing_is_read_field_by_field() {
        let pulls = parse_list(LISTING).unwrap();
        assert_eq!(pulls.len(), 2, "the row with no number is dropped");
        let first = &pulls[0];
        assert_eq!(first.number, 12);
        assert_eq!(first.author, "ada");
        assert_eq!(
            (first.head.as_str(), first.base.as_str()),
            ("login", "main")
        );
        assert_eq!(first.head_sha, "abc123");
        assert!(first.draft && first.from_fork);
        assert_eq!(
            (first.additions, first.deletions, first.changed_files),
            (40, 3, 4)
        );
        assert_eq!(first.decision, Some(ReviewDecision::ReviewRequired));

        let second = &pulls[1];
        assert_eq!(second.author, "someone", "a deleted account still reads");
        assert_eq!(second.decision, None);
    }

    #[test]
    fn something_that_is_not_a_list_is_said_rather_than_swallowed() {
        assert!(parse_list("{}").is_err());
        assert!(parse_list("not json").is_err());
    }

    /// The fork-and-upstream checkout: the pull request lives on `upstream`,
    /// and fetching from `origin` would find nothing.
    #[test]
    fn the_remote_is_the_one_pointing_at_the_repository() {
        let remotes = "origin\tgit@github.com:me/Kingdom.git (fetch)\n\
                       origin\tgit@github.com:me/Kingdom.git (push)\n\
                       upstream\thttps://github.com/Crown/kingdom (fetch)\n\
                       upstream\thttps://github.com/Crown/kingdom (push)\n";
        assert_eq!(
            remote_for(remotes, "crown/Kingdom").as_deref(),
            Some("upstream")
        );
        assert_eq!(remote_for(remotes, "me/kingdom").as_deref(), Some("origin"));
        assert_eq!(remote_for(remotes, "someone/else"), None);
    }

    #[test]
    fn every_shape_of_github_url_names_its_repository() {
        for url in [
            "https://github.com/o/r.git",
            "https://github.com/o/r/",
            "git@github.com:o/r.git",
            "ssh://git@github.com/o/r",
            "ssh://git@github.com:22/o/r.git",
        ] {
            assert_eq!(slug_of(url).as_deref(), Some("o/r"), "{url}");
        }
    }

    /// Reading one pull request also learns where its branch lives and
    /// whether a maintainer may push to it.
    #[test]
    fn a_viewed_pull_request_says_where_its_branch_lives() {
        let v: Value = serde_json::from_str(
            r#"{"number": 3, "isCrossRepository": true, "maintainerCanModify": true,
                "headRepository": {"id": "x", "name": "kingdom"},
                "headRepositoryOwner": {"id": "y", "login": "ada"}}"#,
        )
        .unwrap();
        let pull = parse_pull(&v).unwrap();
        assert_eq!(pull.head_repository.as_deref(), Some("ada/kingdom"));
        assert!(pull.from_fork && pull.maintainer_can_modify);

        let listed = parse_pull(&serde_json::json!({"number": 4})).unwrap();
        assert_eq!(listed.head_repository, None);
        assert!(!listed.maintainer_can_modify);
    }

    /// A fork is pushed to in the same scheme the King's remote uses, so his
    /// existing credentials answer for it.
    #[test]
    fn a_forks_url_keeps_the_remotes_own_shape() {
        for (remote, fork) in [
            (
                "https://github.com/Crown/kingdom.git",
                "https://github.com/ada/kingdom.git",
            ),
            (
                "https://github.com/Crown/kingdom",
                "https://github.com/ada/kingdom",
            ),
            (
                "git@github.com:Crown/kingdom.git",
                "git@github.com:ada/kingdom.git",
            ),
            (
                "ssh://git@github.com:22/Crown/kingdom",
                "ssh://git@github.com:22/ada/kingdom",
            ),
        ] {
            assert_eq!(
                fork_url(remote, "ada/kingdom").as_deref(),
                Some(fork),
                "{remote}"
            );
        }
        assert_eq!(fork_url("/some/local/path", "ada/kingdom"), None);
    }

    #[test]
    fn gh_refusals_say_what_to_do() {
        assert!(
            trouble("To get started with GitHub CLI, please run:  gh auth login")
                .contains("not logged in")
        );
        assert!(trouble(
            "none of the git remotes configured for this repository point to a known GitHub host"
        )
        .contains("no GitHub remote"));
        assert_eq!(trouble(""), "gh failed without saying why.");
        assert!(trouble("HTTP 502").contains("HTTP 502"));
    }
}

#[cfg(test)]
mod pull_state_strict {
    #[test]
    fn a_missing_or_unknown_state_is_not_taken_as_open() {
        assert!(super::parse_pull_state("{}").is_err());
        assert!(super::parse_pull_state(r#"{"state":"DRAFTY"}"#).is_err());
        assert!(super::parse_pull_state(r#"{"state":"OPEN"}"#).is_ok());
    }
}
