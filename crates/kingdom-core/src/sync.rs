//! GitHub as the source of truth for the pull requests and issues intake
//! takes in.
//!
//! Each poll reads what GitHub says about a pull request or issue -- a
//! [`Remote`] -- and what the factory has for it -- a [`Local`], from the
//! newest work item -- and [`reconcile`] decides the one thing to do about
//! the difference. Pure, so every rule is tested without `gh`.

use crate::intake::ReviewedMark;
use crate::work::{TrailKind, WorkItem};
use crate::CityId;

/// How a pull request or issue closed on GitHub is noted on its item. The
/// note is also how a later poll knows the item ended because of GitHub, so
/// a reopen brings it back.
pub const CLOSED_NOTE: &str = "Closed on GitHub.";
pub const MERGED_NOTE: &str = "Merged on GitHub.";
/// How an item is closed because its pull request needs no review: it is a
/// draft, or it waits on its author. Like the notes above, a later poll reads
/// them to bring the item back once that is no longer so.
pub const DRAFT_NOTE: &str = "Draft on GitHub; no review needed until it is ready.";
pub const AWAITING_NOTE: &str = "Changes requested on GitHub and nothing has changed since.";

/// Whether a pull request waits on its author: GitHub's aggregate
/// `reviewDecision` is `CHANGES_REQUESTED`, the newest request for changes
/// is of `head` (no commit since), and `author` has neither commented nor
/// reviewed since it. Other reviewers' activity changes nothing: GitHub's
/// decision already says whether a request still stands.
pub fn awaiting_author(
    decision: &str,
    author: &str,
    head: &str,
    reviews: &[ReviewRow],
    comments: &[CommentRow],
) -> bool {
    if decision != "CHANGES_REQUESTED" || head.is_empty() {
        return false;
    }
    let Some(newest) = reviews
        .iter()
        .filter(|r| r.state == "CHANGES_REQUESTED")
        .max_by(|a, b| a.at.cmp(&b.at))
    else {
        return false;
    };
    if newest.commit != head {
        return false;
    }
    !reviews
        .iter()
        .map(|r| (&r.author, &r.at))
        .chain(comments.iter().map(|c| (&c.author, &c.at)))
        .any(|(who, at)| who.eq_ignore_ascii_case(author) && *at > newest.at)
}

/// Whether it is open on GitHub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemoteState {
    Open,
    Closed,
    Merged,
}

impl RemoteState {
    /// From `gh`'s `state` field. Anything unread counts as open: a missing
    /// field must never close the user's work.
    pub fn from_github(s: &str) -> Self {
        match s {
            "CLOSED" => RemoteState::Closed,
            "MERGED" => RemoteState::Merged,
            _ => RemoteState::Open,
        }
    }
}

/// One review on a pull request, as GitHub lists it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReviewRow {
    pub author: String,
    /// `APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`, `PENDING`.
    pub state: String,
    /// The commit it was of.
    pub commit: String,
    /// When it was filed, RFC 3339 as GitHub writes it.
    pub at: String,
}

/// One comment on a pull request: who, and when.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommentRow {
    pub author: String,
    pub at: String,
}

/// What `viewer` last decided about a pull request now at `head`, if he
/// decided it of `head` and nobody has said anything since: "approved" or
/// "requested changes". `None` means it still needs his review.
///
/// A review that only comments decides nothing. GitHub writes every time in
/// one format, so the strings compare as the times do.
pub fn reviewed_at_head(
    viewer: &str,
    head: &str,
    reviews: &[ReviewRow],
    comments: &[CommentRow],
) -> Option<&'static str> {
    if viewer.is_empty() || head.is_empty() {
        return None;
    }
    let latest = reviews
        .iter()
        .filter(|r| r.author.eq_ignore_ascii_case(viewer))
        .filter(|r| {
            matches!(
                r.state.as_str(),
                "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
            )
        })
        .max_by(|a, b| a.at.cmp(&b.at))?;
    let verdict = match latest.state.as_str() {
        "APPROVED" => "approved",
        "CHANGES_REQUESTED" => "requested changes",
        _ => return None,
    };
    if latest.commit != head {
        return None;
    }
    let others_since = reviews
        .iter()
        .map(|r| (&r.author, &r.at))
        .chain(comments.iter().map(|c| (&c.author, &c.at)))
        .any(|(who, at)| !who.eq_ignore_ascii_case(viewer) && *at > latest.at);
    (!others_since).then_some(verdict)
}

/// When `viewer`'s latest deciding review was filed, in milliseconds --
/// the same review [`reviewed_at_head`] reads.
pub fn latest_review_at(viewer: &str, reviews: &[ReviewRow]) -> Option<i64> {
    reviews
        .iter()
        .filter(|r| r.author.eq_ignore_ascii_case(viewer))
        .filter(|r| {
            matches!(
                r.state.as_str(),
                "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED"
            )
        })
        .max_by(|a, b| a.at.cmp(&b.at))
        .and_then(|r| crate::range::parse_rfc3339_ms(&r.at))
}

/// What GitHub says about one pull request or issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub state: RemoteState,
    pub draft: bool,
    /// A pull request's head commit. Empty for an issue.
    pub head: String,
    /// How many comments and reviews it has.
    pub activity: u64,
    /// The user's standing review of the head, if he has one:
    /// [`reviewed_at_head`].
    pub reviewed: Option<&'static str>,
    /// Changes were requested of its head and nothing has happened since:
    /// [`awaiting_author`].
    pub awaiting_author: bool,
    /// The user has said something about it on GitHub -- a review or a
    /// comment, of any commit. A settled item he never did is not done:
    /// GitHub is the source of truth, and it still needs him.
    pub heard_from_viewer: bool,
    /// When the user filed the review behind `reviewed`, in milliseconds:
    /// [`latest_review_at`]. `None` if unknown, which counts as new.
    pub reviewed_since: Option<i64>,
}

/// What the factory has for it, read from the newest item about it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Local {
    /// That item's number, for a fresh key when it is reopened.
    pub number: u64,
    /// Still on its line.
    pub open: bool,
    /// What the pull request looked like when the user last reviewed it.
    pub mark: Option<ReviewedMark>,
    /// It ended because GitHub closed or merged it, or because it needed no
    /// review there (a draft, or waiting on its author).
    pub closed_on_github: bool,
    /// When that item opened, in milliseconds; 0 if unknown. A review filed
    /// before it -- the one a retake was pressed past -- does not close it.
    pub opened: i64,
}

/// Whether the intake key `key` is about `base` (`pr:o/r#4`): the item
/// itself, a re-review of it (`base@...`) or a reopening (`base~...`).
pub fn about(base: &str, key: &str) -> bool {
    key.strip_prefix(base)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('@') || rest.starts_with('~'))
}

impl Local {
    /// The newest item in `project` about `base` (`pr:o/r#4`) taken in from
    /// GitHub -- feedback on the user's own pull request is not a review and
    /// is not reconciled here -- counting its re-reviews (`base@...`) and reopenings (`base~...`).
    pub fn of<'a>(
        items: &'a [WorkItem],
        project: &CityId,
        base: &str,
    ) -> Option<(&'a WorkItem, Local)> {
        let item = items
            .iter()
            .filter(|i| &i.project == project)
            .filter(|i| i.external.as_ref().is_some_and(|e| about(base, &e.key)))
            .max_by_key(|i| i.id.number().unwrap_or(0))?;
        let closed_on_github = item.trail.iter().any(|t| {
            matches!(t.kind, TrailKind::Verdict | TrailKind::Note)
                && [CLOSED_NOTE, MERGED_NOTE, DRAFT_NOTE, AWAITING_NOTE]
                    .iter()
                    .any(|n| t.note.starts_with(n))
        });
        Some((
            item,
            Local {
                number: item.id.number().unwrap_or(0),
                open: !item.state.is_settled(),
                mark: item.reviewed.clone(),
                closed_on_github,
                opened: item.trail.first().and_then(|t| t.at).map_or(0, |t| t.0),
            },
        ))
    }
}

/// The one thing a poll does about a pull request or issue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Sync {
    /// Take it in as new work.
    Create,
    /// It is already reviewed and nothing has changed: record it reviewed,
    /// with no work for an agent, so it is watched from here.
    CreateReviewed,
    /// The user reviewed it on GitHub while its item was open: mark it and
    /// close the item.
    MarkAndClose { verdict: &'static str },
    /// The user reviewed what changed since his last review on GitHub
    /// himself: move the mark on, with no new work.
    Remark,
    /// It moved on since he reviewed it: review what changed.
    Rereview { since: String },
    /// GitHub closed or merged it, or it needs no review (a draft, or
    /// waiting on its author): close the open item.
    Close { note: &'static str },
    /// GitHub closed or merged it after its item ended: note it, so it is
    /// no longer watched.
    NoteClosed { note: &'static str },
    /// Reopened on GitHub after it closed there: new work.
    Reopen,
}

/// What to do about `remote`, given the newest item for it.
///
/// The rules, in the order the user reads them:
/// - open, with no item: new work -- unless it is a draft, or the user has
///   already reviewed its head, when it is recorded reviewed;
/// - open, with an open item the user has since reviewed on GitHub: marked
///   and closed;
/// - open, with an open item, but a draft or waiting on its author after a
///   request for changes: closed, since nothing needs doing;
/// - reviewed before and moved on since: a re-review -- unless the user
///   reviewed the new head on GitHub too, when the mark moves on;
/// - closed or merged: the open item closes; an ended, watched one is noted;
/// - reopened after closing, or ready again after needing no review: new work.
pub fn reconcile(remote: &Remote, local: Option<&Local>) -> Option<Sync> {
    let note = match remote.state {
        RemoteState::Open => None,
        RemoteState::Closed => Some(CLOSED_NOTE),
        RemoteState::Merged => Some(MERGED_NOTE),
    };
    if let Some(note) = note {
        return match local {
            Some(l) if l.open => Some(Sync::Close { note }),
            Some(l) if l.mark.is_some() && !l.closed_on_github => Some(Sync::NoteClosed { note }),
            _ => None,
        };
    }
    match local {
        None if remote.draft => None,
        None if remote.reviewed.is_some() => Some(Sync::CreateReviewed),
        None if remote.awaiting_author => None,
        None => Some(Sync::Create),
        // A review he filed before this item opened is one he chose to look
        // past by taking it in again: it neither closes nor parks the item.
        Some(l) if l.open && remote.reviewed_since.is_some_and(|at| at <= l.opened) => {
            remote.draft.then_some(Sync::Close { note: DRAFT_NOTE })
        }
        Some(l) if l.open => match remote.reviewed {
            Some(verdict) => Some(Sync::MarkAndClose { verdict }),
            None if remote.draft => Some(Sync::Close { note: DRAFT_NOTE }),
            None if remote.awaiting_author => Some(Sync::Close {
                note: AWAITING_NOTE,
            }),
            None => None,
        },
        Some(l) if l.closed_on_github => {
            (!remote.draft && !remote.awaiting_author).then_some(Sync::Reopen)
        }
        Some(l) => match &l.mark {
            Some(m) if m.moved(&remote.head, remote.activity) => Some(match remote.reviewed {
                Some(_) => Sync::Remark,
                None => Sync::Rereview {
                    since: m.head.clone(),
                },
            }),
            // Accepted here, but GitHub never heard from him: it still
            // needs his review there.
            // Set aside as seen is his decision, not a missing review.
            Some(m)
                if !m.seen_only
                    && remote.reviewed.is_none()
                    && !remote.heard_from_viewer
                    && !remote.draft
                    && !remote.awaiting_author =>
            {
                Some(Sync::Reopen)
            }
            // Reviewed and unchanged; or ended some other way -- scrapped,
            // shipped -- which is the user's call to stand by.
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "craigloewen-msft";

    fn review(author: &str, state: &str, commit: &str, at: &str) -> ReviewRow {
        ReviewRow {
            author: author.into(),
            state: state.into(),
            commit: commit.into(),
            at: at.into(),
        }
    }

    fn comment(author: &str, at: &str) -> CommentRow {
        CommentRow {
            author: author.into(),
            at: at.into(),
        }
    }

    fn open(reviewed: Option<&'static str>) -> Remote {
        Remote {
            state: RemoteState::Open,
            draft: false,
            head: "h2".into(),
            activity: 3,
            reviewed,
            awaiting_author: false,
            heard_from_viewer: false,
            reviewed_since: None,
        }
    }

    fn local(open: bool, mark: Option<(&str, u64)>) -> Local {
        Local {
            number: 5,
            open,
            mark: mark.map(|(head, comments)| ReviewedMark {
                head: head.into(),
                comments,
                at: None,
                seen_only: false,
            }),
            closed_on_github: false,
            opened: 0,
        }
    }

    const T1: &str = "2026-01-01T00:00:00Z";
    const T2: &str = "2026-01-02T00:00:00Z";
    const T3: &str = "2026-01-03T00:00:00Z";

    #[test]
    fn a_review_counts_when_it_is_his_of_the_head_and_nothing_came_after() {
        let changes = [review(ME, "CHANGES_REQUESTED", "h2", T2)];
        assert_eq!(
            reviewed_at_head(ME, "h2", &changes, &[]),
            Some("requested changes")
        );
        let approved = [review(ME, "APPROVED", "h2", T2)];
        assert_eq!(reviewed_at_head(ME, "h2", &approved, &[]), Some("approved"));
        // His own later comment is not someone else's news.
        assert!(reviewed_at_head(ME, "h2", &approved, &[comment(ME, T3)]).is_some());
        // Someone else's earlier comment was there when he reviewed.
        assert!(reviewed_at_head(ME, "h2", &approved, &[comment("bob", T1)]).is_some());
    }

    #[test]
    fn a_review_does_not_count_otherwise() {
        let of_old = [review(ME, "APPROVED", "h1", T2)];
        assert_eq!(reviewed_at_head(ME, "h2", &of_old, &[]), None, "older head");
        let someone = [review("bob", "APPROVED", "h2", T2)];
        assert_eq!(reviewed_at_head(ME, "h2", &someone, &[]), None, "not his");
        let talk = [review(ME, "COMMENTED", "h2", T2)];
        assert_eq!(
            reviewed_at_head(ME, "h2", &talk, &[]),
            None,
            "only a comment"
        );
        let approved = [review(ME, "APPROVED", "h2", T2)];
        assert_eq!(
            reviewed_at_head(ME, "h2", &approved, &[comment("bob", T3)]),
            None,
            "someone answered since"
        );
        let answered = [
            review(ME, "APPROVED", "h2", T2),
            review("bob", "COMMENTED", "h2", T3),
        ];
        assert_eq!(reviewed_at_head(ME, "h2", &answered, &[]), None);
        let dismissed = [
            review(ME, "APPROVED", "h2", T1),
            review(ME, "DISMISSED", "h2", T2),
        ];
        assert_eq!(reviewed_at_head(ME, "h2", &dismissed, &[]), None);
        assert_eq!(
            reviewed_at_head("", "h2", &approved, &[]),
            None,
            "no viewer"
        );
        // A later comment-only review does not undo his decision.
        let then_talk = [
            review(ME, "CHANGES_REQUESTED", "h2", T1),
            review(ME, "COMMENTED", "h2", T2),
        ];
        assert!(reviewed_at_head(ME, "h2", &then_talk, &[]).is_some());
    }

    /// WO-158 (PR 62): a review accepted at QC but never posted left a mark
    /// at the head, and GitHub has no review from the user. GitHub is the
    /// source of truth: it still needs him, so it must come back.
    #[test]
    fn an_accepted_review_never_posted_to_github_comes_back() {
        let mut remote = open(None);
        remote.activity = 0;
        let settled = local(false, Some(("h2", 0)));
        assert_eq!(reconcile(&remote, Some(&settled)), Some(Sync::Reopen));
    }

    /// WO-171: set aside as "seen, no action", it stays closed until the
    /// pull request or issue changes, then comes back.
    #[test]
    fn a_set_aside_item_comes_back_only_when_it_changes() {
        let mut remote = open(None);
        remote.head = "h2".into();
        remote.activity = 2;
        let mut seen = local(false, Some(("h2", 2)));
        if let Some(m) = seen.mark.as_mut() {
            m.seen_only = true;
        }
        assert_eq!(reconcile(&remote, Some(&seen)), None, "unchanged");
        remote.activity = 3;
        assert!(
            matches!(reconcile(&remote, Some(&seen)), Some(Sync::Rereview { .. })),
            "a new comment"
        );
        remote.activity = 2;
        remote.head = "h3".into();
        assert!(
            matches!(reconcile(&remote, Some(&seen)), Some(Sync::Rereview { .. })),
            "a new commit"
        );
        // An issue has no head: only its comments count.
        remote.head = String::new();
        assert_eq!(reconcile(&remote, Some(&seen)), None, "issue unchanged");
        remote.state = RemoteState::Closed;
        assert!(matches!(
            reconcile(&remote, Some(&seen)),
            Some(Sync::NoteClosed { .. })
        ));
    }

    #[test]
    fn an_open_item_whose_pull_request_now_awaits_its_author_closes() {
        // WO-151 (PR 58): changes requested on GitHub; it leaves QC.
        let mut remote = open(None);
        remote.awaiting_author = true;
        let l = local(true, Some(("h1", 1)));
        assert!(matches!(
            reconcile(&remote, Some(&l)),
            Some(Sync::Close { .. })
        ));
    }

    #[test]
    fn an_open_pull_request_with_no_item_is_taken_in() {
        assert_eq!(reconcile(&open(None), None), Some(Sync::Create));
        let mut draft = open(None);
        draft.draft = true;
        assert_eq!(reconcile(&draft, None), None, "a draft waits");
        assert_eq!(
            reconcile(&open(Some("approved")), None),
            Some(Sync::CreateReviewed),
            "already reviewed: recorded, not worked"
        );
    }

    #[test]
    fn an_open_item_he_reviewed_on_github_is_marked_and_closed() {
        let l = local(true, None);
        assert_eq!(
            reconcile(&open(Some("requested changes")), Some(&l)),
            Some(Sync::MarkAndClose {
                verdict: "requested changes"
            })
        );
        assert_eq!(
            reconcile(&open(None), Some(&l)),
            None,
            "still being reviewed"
        );
    }

    /// WO-279: a pull request retaken for review after the user had already
    /// requested changes on its head must not be closed by that older review.
    #[test]
    fn a_review_from_before_a_retake_does_not_close_it() {
        let mut l = local(true, None);
        l.opened = 2_000;
        let mut before = open(Some("requested changes"));
        before.reviewed_since = Some(1_000);
        before.awaiting_author = true;
        assert_eq!(reconcile(&before, Some(&l)), None, "the retake stands");
        let mut after = open(Some("requested changes"));
        after.reviewed_since = Some(3_000);
        assert_eq!(
            reconcile(&after, Some(&l)),
            Some(Sync::MarkAndClose {
                verdict: "requested changes"
            })
        );
    }

    #[test]
    fn changes_requested_waits_on_the_author_until_something_happens() {
        let cr = "CHANGES_REQUESTED";
        let asked = vec![review("ann", cr, "h2", T1)];
        assert!(awaiting_author(cr, "bob", "h2", &asked, &[]));
        // GitHub no longer says changes are requested.
        assert!(!awaiting_author("APPROVED", "bob", "h2", &asked, &[]));
        // A new commit since.
        assert!(!awaiting_author(cr, "bob", "h3", &asked, &[]));
        // The author answered.
        assert!(!awaiting_author(
            cr,
            "bob",
            "h2",
            &asked,
            &[comment("Bob", T2)]
        ));
        // Anyone else saying more is still waiting on the author.
        assert!(awaiting_author(
            cr,
            "bob",
            "h2",
            &asked,
            &[comment("ann", T2)]
        ));
        // Another reviewer approving while ann's request stands.
        let other = vec![asked[0].clone(), review("cat", "APPROVED", "h2", T2)];
        assert!(awaiting_author(cr, "bob", "h2", &other, &[]));
        // The author reviewing or commenting before the request is no answer.
        assert!(awaiting_author(
            cr,
            "bob",
            "h2",
            &asked,
            &[comment("bob", "2025-12-31T00:00:00Z")]
        ));
        assert!(!awaiting_author(cr, "bob", "", &asked, &[]));
        assert!(!awaiting_author(cr, "bob", "h2", &[], &[]));
    }

    #[test]
    fn a_pull_request_needing_no_review_closes_its_item_and_comes_back_when_ready() {
        let mut draft = open(None);
        draft.draft = true;
        assert_eq!(
            reconcile(&draft, Some(&local(true, None))),
            Some(Sync::Close { note: DRAFT_NOTE })
        );
        let mut waiting = open(None);
        waiting.awaiting_author = true;
        assert_eq!(
            reconcile(&waiting, Some(&local(true, None))),
            Some(Sync::Close {
                note: AWAITING_NOTE
            })
        );
        assert_eq!(reconcile(&waiting, None), None);
        // His own review still wins: the item is marked.
        let mut his = open(Some("requested changes"));
        his.awaiting_author = true;
        assert_eq!(
            reconcile(&his, Some(&local(true, None))),
            Some(Sync::MarkAndClose {
                verdict: "requested changes"
            })
        );
        let mut stood = local(false, None);
        stood.closed_on_github = true;
        assert_eq!(reconcile(&waiting, Some(&stood)), None);
        assert_eq!(reconcile(&draft, Some(&stood)), None);
        assert_eq!(reconcile(&open(None), Some(&stood)), Some(Sync::Reopen));
    }

    #[test]
    fn a_reviewed_pull_request_comes_back_when_it_moves() {
        // He posted his review, so GitHub has heard from him.
        let posted = Remote {
            heard_from_viewer: true,
            ..open(None)
        };
        let unchanged = local(false, Some(("h2", 3)));
        assert_eq!(reconcile(&posted, Some(&unchanged)), None);
        let pushed = local(false, Some(("h1", 3)));
        assert_eq!(
            reconcile(&open(None), Some(&pushed)),
            Some(Sync::Rereview { since: "h1".into() })
        );
        let talked = local(false, Some(("h2", 2)));
        assert_eq!(
            reconcile(&open(None), Some(&talked)),
            Some(Sync::Rereview { since: "h2".into() })
        );
        // He already reviewed the new head on GitHub himself.
        assert_eq!(
            reconcile(&open(Some("approved")), Some(&pushed)),
            Some(Sync::Remark)
        );
        // Ended without a mark -- scrapped by the user: left alone.
        assert_eq!(reconcile(&open(None), Some(&local(false, None))), None);
    }

    #[test]
    fn closing_on_github_closes_the_item_and_reopening_brings_it_back() {
        let mut merged = open(None);
        merged.state = RemoteState::Merged;
        assert_eq!(
            reconcile(&merged, Some(&local(true, None))),
            Some(Sync::Close { note: MERGED_NOTE })
        );
        let mut closed = open(None);
        closed.state = RemoteState::Closed;
        assert_eq!(
            reconcile(&closed, Some(&local(false, Some(("h2", 3))))),
            Some(Sync::NoteClosed { note: CLOSED_NOTE })
        );
        assert_eq!(reconcile(&closed, None), None, "never ours");
        assert_eq!(
            reconcile(&closed, Some(&local(false, None))),
            None,
            "ended some other way"
        );
        let mut gone = local(false, Some(("h2", 3)));
        gone.closed_on_github = true;
        assert_eq!(reconcile(&closed, Some(&gone)), None, "noted once");
        assert_eq!(reconcile(&open(None), Some(&gone)), Some(Sync::Reopen));
    }

    #[test]
    fn a_key_is_about_its_own_number_only() {
        assert!(about("pr:o/r#4", "pr:o/r#4"));
        assert!(about("pr:o/r#4", "pr:o/r#4@h2.3"));
        assert!(about("pr:o/r#4", "pr:o/r#4~9"));
        assert!(!about("pr:o/r#4", "pr:o/r#42"));
    }

    #[test]
    fn an_unread_state_never_closes() {
        assert_eq!(RemoteState::from_github(""), RemoteState::Open);
        assert_eq!(RemoteState::from_github("MERGED"), RemoteState::Merged);
        assert_eq!(RemoteState::from_github("CLOSED"), RemoteState::Closed);
    }
}
