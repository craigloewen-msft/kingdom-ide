//! The court's findings on a pull request, as the King reads them.
//!
//! The sibling of [`super::ProposalCard`] and deliberately not a variant of it:
//! a proposal asks for authority and ends in "Start with this", and nothing
//! here grants anything. The King can act on findings two ways: himself, on
//! GitHub, or by asking for a fix -- which opens a *new* plan that has to earn
//! its authority the ordinary way, with a proposal he approves. The review
//! itself never gains any.
//!
//! Like the proposal card, **nothing here talks to the server**. Asking a
//! follow-up is the chamber's composer, closing the review is its Done picker,
//! and asking for a fix is `on_fix` -- all owned by `ConversationBody`.
//!
//! "File comments" swaps the actions for an editor: one row per comment the
//! court suggested, each with a checkbox and its text open to edit. Its two
//! exits both close the review -- `on_post` files the checked ones on GitHub
//! first, `on_archive` files nothing.

use crate::components::Prose;
use kingdom_core::{
    comments_to_file, Discussion, PullRequestRef, PullRequestReview, ReviewComment, ReviewEvent,
    ReviewThread, ThreadComment,
};
use leptos::prelude::*;

#[component]
pub fn ReviewReport(
    review: PullRequestReview,
    /// The reviewing plan, whose browser tests are shown with the findings.
    plan: kingdom_core::PlanId,
    /// The pull request the findings are about, as it was checked out.
    pull: PullRequestRef,
    /// Moves this work order onto a line that fixes what was found, on the
    /// pull request's own branch. No button when absent: only a work order
    /// can be fixed.
    #[prop(optional)]
    on_fix: Option<Callback<()>>,
    /// True while that is being asked, so it cannot be pressed twice.
    #[prop(optional, into)]
    fixing: Signal<bool>,
    /// Files the checked, edited comments on GitHub with the chosen outcome,
    /// then closes the review.
    on_post: Callback<(Vec<ReviewComment>, ReviewEvent)>,
    /// Closes the review without filing anything. No "Archive" button when
    /// absent: on a work order, closing is one of the four actions.
    #[prop(optional)]
    on_archive: Option<Callback<()>>,
    /// Approves the pull request and has the line merge it on GitHub. Shown
    /// only on a work order waiting at quality control.
    #[prop(optional)]
    on_merge: Option<Callback<()>>,
    /// True while that is being asked.
    #[prop(optional, into)]
    merging: Signal<bool>,
    /// Closes the pull request without acting on it ("Seen, no action"); a
    /// new commit or comment brings it back. Shown only on a work order.
    #[prop(optional)]
    on_set_aside: Option<Callback<()>>,
    /// True while that is being asked.
    #[prop(optional, into)]
    setting_aside: Signal<bool>,
    /// True while comments are being filed or the review closed.
    #[prop(into)]
    posting: Signal<bool>,
    /// What had been said on the pull request when the review last read it.
    #[prop(into)]
    discussion: Signal<Option<Discussion>>,
    /// Ids of the comments the last read brought.
    #[prop(into)]
    new_ids: Signal<Vec<String>>,
    /// Reads the thread again and, if anything moved, has the court re-review.
    /// Absent on a work order, where intake brings a moved pull request back
    /// by itself.
    #[prop(optional)]
    on_refresh: Option<Callback<()>>,
    #[prop(optional, into)] refreshing: Signal<bool>,
) -> impl IntoView {
    // The comment editor. Seeded once per card: a revised review is a new
    // card, so edits never outlive the findings they were made against.
    let (filing, set_filing) = signal(false);
    let rows: Vec<(RwSignal<bool>, RwSignal<String>, String)> = comments_to_file(&review)
        .into_iter()
        .map(|c| {
            (
                RwSignal::new(true),
                RwSignal::new(c.body.clone()),
                c.location(),
            )
        })
        .collect();
    let originals = StoredValue::new(comments_to_file(&review));
    let rows = StoredValue::new(rows);
    let chosen = move || {
        rows.with_value(|rows| {
            originals.with_value(|orig| {
                rows.iter()
                    .zip(orig)
                    .filter(|((on, text, _), _)| on.get() && !text.get().trim().is_empty())
                    .map(|((_, text, _), c)| ReviewComment {
                        body: text.get().trim().to_string(),
                        ..c.clone()
                    })
                    .collect::<Vec<_>>()
            })
        })
    };
    let count = move || chosen().len();
    let (outcome, set_outcome) = signal(ReviewEvent::Comment);
    // Opens full, for the proposal's reason: reading this is the King's one
    // job at this moment. Collapsible, because the deeds behind it -- the
    // screenshots especially -- are often what he wants to check.
    let (full, set_full) = signal(true);
    let revised = review.revision > 1;
    let recommendation = review.recommendation;
    let url = pull.url.clone();
    let number = pull.number;

    view! {
        <div class="chat-proposal chat-report" class:full=move || full.get()>
            <div class="proposal-head">
                <span class="proposal-mark">"\u{1F50E}"</span>
                <span class="proposal-who">
                    {if revised { "The agent's findings, revised" } else { "The agent's findings" }}
                </span>
                <span class=format!("report-verdict verdict-{}", recommendation.css_suffix())>
                    {recommendation.label()}
                </span>
                <span class="proposal-at">
                    {crate::components::conversation::clock(review.at)}
                </span>
                <button
                    class="proposal-expand"
                    title="Show the conversation behind these findings"
                    on:click=move |_| set_full.update(|f| *f = !*f)
                >
                    {move || if full.get() { "Show conversation" } else { "Read in full" }}
                </button>
            </div>

            <p class="proposal-title">{review.title}</p>
            <p class="report-of">
                {format!("#{} \u{2014} {} \u{00b7} at ", pull.number, pull.title)}
                <code>{pull.short_sha().to_string()}</code>
                {format!(" \u{00b7} {} \u{2192} {}", pull.head, pull.base)}
            </p>

            <Prose text=without_headline(&review.body) class="proposal-body"/>

            <BrowserTests plan=plan/>

            <ThreadView discussion=discussion new_ids=new_ids/>

            <Show
                when=move || filing.get()
                fallback=move || view! {
                    <div class="proposal-actions">
                        {on_fix.map(|fix| view! {
                            <button
                                class="proposal-accept report-fix"
                                title="Move this work order onto a Bug fix, Change or Feature line: it \
                                       designs, builds and ships the fix to the pull request's branch."
                                disabled=move || fixing.get()
                                on:click=move |_| fix.run(())
                            >
                                {move || if fixing.get() { "Moving\u{2026}" } else { "Fix these changes" }}
                            </button>
                        })}
                        <button
                            class="report-file"
                            title="Choose and edit the comments to post on the pull request"
                            on:click=move |_| set_filing.set(true)
                        >
                            "File comments"
                        </button>
                        {on_refresh.map(|refresh| view! {
                            <button
                                class="report-refresh"
                                title="Read the pull request's comments, threads and commits again. If \
                                       anything is new, the agent re-evaluates and revises its review."
                                disabled=move || refreshing.get()
                                on:click=move |_| refresh.run(())
                            >
                                {move || if refreshing.get() { "Reading\u{2026}" } else { "Fetch latest comments" }}
                            </button>
                        })}
                        <a
                            class="report-open"
                            href=url.clone()
                            target="_blank"
                            rel="noopener noreferrer"
                            title="Open the pull request on GitHub, to act on these findings yourself"
                        >
                            {format!("Open #{number} on GitHub \u{2197}")}
                        </a>
                        {on_set_aside.map(|seen| view! {
                            <button
                                class="report-seen"
                                title="Close it without acting; a new commit or comment brings it back"
                                disabled=move || setting_aside.get()
                                on:click=move |_| seen.run(())
                            >
                                "Seen \u{2014} no action"
                            </button>
                        })}
                        {on_merge.map(|merge| view! {
                            <button
                                class="report-merge"
                                title="Approve the pull request on GitHub and ship it: GitHub merges it \
                                       (once its checks pass), and your local base is brought up to date."
                                disabled=move || merging.get()
                                on:click=move |_| merge.run(())
                            >
                                {move || if merging.get() { "Approving\u{2026}" } else { "Approve and merge" }}
                            </button>
                        })}
                        {on_merge.is_none().then(|| view! {
                            <span class="proposal-hint">
                                "Nothing has been posted to GitHub. Ask about any of it below, have \
                                 the agent fix it, file its comments, or close the review with Done."
                            </span>
                        })}
                    </div>
                }
            >
                <div class="report-comments">
                    <p class="report-comments-lead">
                        "Comments to file on the pull request. Untick any you do not want \
                         posted, and edit the rest as you like."
                    </p>
                    <div class="report-comment-list">
                    {rows.get_value().into_iter().map(|(on, text, location)| view! {
                        <div class="report-comment" class:off=move || !on.get()>
                            <label class="report-comment-head">
                                <input
                                    type="checkbox"
                                    prop:checked=move || on.get()
                                    on:change=move |ev| on.set(event_target_checked(&ev))
                                />
                                <code class="report-comment-at">{location}</code>
                            </label>
                            <textarea
                                class="report-comment-text"
                                rows="4"
                                prop:value=move || text.get()
                                disabled=move || !on.get()
                                on:input=move |ev| text.set(event_target_value(&ev))
                            ></textarea>
                        </div>
                    }).collect_view()}
                    </div>
                    <div class="report-outcome" role="radiogroup" aria-label="Outcome">
                        <span class="report-outcome-lead">"File as"</span>
                        {ReviewEvent::ALL.into_iter().map(|event| view! {
                            <label class="report-outcome-choice" class:chosen=move || outcome.get() == event>
                                <input
                                    type="radio"
                                    name="report-outcome"
                                    prop:checked=move || outcome.get() == event
                                    disabled=move || posting.get()
                                    on:change=move |_| set_outcome.set(event)
                                />
                                {event.label()}
                            </label>
                        }).collect_view()}
                    </div>
                    <div class="proposal-actions">
                        <button
                            class="proposal-accept report-post"
                            title="Post the ticked comments as one review on GitHub, then archive this review"
                            disabled=move || {
                                posting.get() || (count() == 0 && !outcome.get().may_be_empty())
                            }
                            on:click=move |_| on_post.run((chosen(), outcome.get()))
                        >
                            {move || if posting.get() {
                                "Posting\u{2026}".to_string()
                            } else {
                                post_label(outcome.get(), count())
                            }}
                        </button>
                        {on_archive.map(|archive| view! {
                            <button
                                class="report-archive"
                                title="Post nothing and archive this review"
                                disabled=move || posting.get()
                                on:click=move |_| archive.run(())
                            >
                                "Archive"
                            </button>
                        })}
                        <button
                            class="report-back"
                            disabled=move || posting.get()
                            on:click=move |_| set_filing.set(false)
                        >
                            "Back"
                        </button>
                        <span class="proposal-hint">
                            "Posted as one review in your name, with the outcome chosen above. \
                             Either way the review is archived."
                        </span>
                    </div>
                </div>
            </Show>
        </div>
    }
}

/// What has been said on the pull request: reviews, conversation, and inline
/// threads with their replies. Collapsed by default; newly fetched comments
/// are marked.
#[component]
fn ThreadView(
    discussion: Signal<Option<Discussion>>,
    new_ids: Signal<Vec<String>>,
) -> impl IntoView {
    let (open, set_open) = signal(false);
    let is_new = move |id: &str| new_ids.with(|n| n.iter().any(|i| i == id));
    let comment = move |c: ThreadComment, reply: bool| {
        let fresh = is_new(&c.id);
        view! {
            <div class="thread-comment" class:thread-reply=reply class:thread-new=fresh>
                <span class="thread-who">{format!("@{}", c.author)}</span>
                {fresh.then(|| view! { <span class="thread-new-mark">"new"</span> })}
                <Prose text=c.body class="thread-body"/>
            </div>
        }
    };
    let thread = move |t: ReviewThread| {
        let location = t.location();
        view! {
            <div class="thread-inline" class:thread-resolved=t.resolved class:thread-outdated=t.outdated>
                <p class="thread-where">
                    <code>{location}</code>
                    {t.resolved.then_some(" \u{00b7} resolved")}
                    {t.outdated.then_some(" \u{00b7} outdated")}
                </p>
                {t.comments.into_iter().enumerate().map(|(i, c)| comment(c, i > 0)).collect_view()}
            </div>
        }
    };
    view! {
        {move || discussion.get().map(|d| {
            let count = d.count();
            let fresh = new_ids.with(Vec::len);
            let read_at = crate::components::conversation::clock(d.fetched_at);
            let summary = match (count, fresh) {
                (0, _) => "Nobody has commented on the pull request yet".to_string(),
                (n, 0) => format!("The thread \u{00b7} {n} comment(s)"),
                (n, f) => format!("The thread \u{00b7} {n} comment(s), {f} new"),
            };
            let has_any = count != 0;
            let d2 = d.clone();
            view! {
                <div class="report-thread">
                    <button class="thread-toggle" on:click=move |_| set_open.update(|o| *o = !*o)>
                        {move || if open.get() { "\u{25be} " } else { "\u{25b8} " }}
                        {summary}
                    </button>
                    <span class="thread-read-at">{format!("last read {read_at}")}</span>
                    <Show when=move || open.get() && has_any>
                        {
                            let d = d2.clone();
                            view! {
                                <div class="thread-list">
                                    {d.reviews.into_iter().map(|r| {
                                        let fresh = is_new(&r.id);
                                        view! {
                                            <div class="thread-comment thread-review" class:thread-new=fresh>
                                                <span class="thread-who">{format!("@{}", r.author)}</span>
                                                <span class=format!("thread-verdict verdict-{}", r.state.to_lowercase())>
                                                    {r.verdict()}
                                                </span>
                                                {fresh.then(|| view! { <span class="thread-new-mark">"new"</span> })}
                                                {(!r.body.trim().is_empty()).then(|| view! {
                                                    <Prose text=r.body.clone() class="thread-body"/>
                                                })}
                                            </div>
                                        }
                                    }).collect_view()}
                                    {d.comments.into_iter().map(|c| comment(c, false)).collect_view()}
                                    {d.threads.into_iter().map(thread).collect_view()}
                                </div>
                            }
                        }
                    </Show>
                </div>
            }
        })}
    }
}

/// The browser tests the review ran: what each checked, its report, and its
/// screenshots, each a link to the tester's own conversation. Live, because a
/// tester's record arrives on the same signal as everything else.
#[component]
fn BrowserTests(plan: kingdom_core::PlanId) -> impl IntoView {
    let state = expect_context::<crate::app::KingdomState>();
    let parent = plan.clone();
    let runs = Memo::new(move |_| state.kingdom.with(|k| k.browser_tests_of(&parent)));
    view! {
        <div class="report-browser">
            <p class="report-browser-head">"Tested in the browser"</p>
            <Show
                when=move || !runs.get().is_empty()
                fallback=|| view! {
                    <p class="report-browser-none">
                        "The agent did not test this in the browser."
                    </p>
                }
            >
                {
                    let plan = plan.clone();
                    move || runs.get().into_iter().map(|run| {
                        let href = format!("/plan/{}", run.plan);
                        let shots = run.screenshots.iter()
                            .map(|path| {
                                let src = crate::artifact::url(&plan, path);
                                view! {
                                    <a class="deed-sight" href=src.clone() target="_blank" rel="noreferrer">
                                        <img src=src.clone() alt="A screenshot the browser test took"/>
                                    </a>
                                }
                            })
                            .collect_view();
                        view! {
                            <div class="report-browser-run">
                                <a class="errand-link" href=href>
                                    {format!("{} \u{00b7} {}", run.task, run.status.label())}
                                    " \u{2192} the test's chat"
                                </a>
                                {run.report.map(|r| view! { <Prose text=r class="thread-body"/> })}
                                <div class="report-browser-shots">{shots}</div>
                            </div>
                        }
                    }).collect_view()
                }
            </Show>
        </div>
    }
}

/// The post button's words for an outcome and a number of comments.
fn post_label(event: ReviewEvent, count: usize) -> String {
    let comments = match count {
        1 => "1 comment".to_string(),
        n => format!("{n} comments"),
    };
    match (event, count) {
        (ReviewEvent::Comment, _) => format!("Post {comments}"),
        (ReviewEvent::Approve, 0) => "Approve".to_string(),
        (ReviewEvent::Approve, _) => format!("Approve with {comments}"),
        (ReviewEvent::RequestChanges, _) => format!("Request changes ({comments})"),
    }
}

/// The report without its own `# H1`, which the card already shows as its
/// title. Printed twice, the headline read as two reports.
fn without_headline(body: &str) -> String {
    let mut lines = body.lines();
    let mut out = Vec::new();
    for line in lines.by_ref() {
        if line.trim().starts_with("# ") {
            break;
        }
        // Blank lines before the headline go with it; anything else means the
        // report has no leading headline, so it is kept whole.
        if !line.trim().is_empty() {
            return body.to_string();
        }
    }
    out.extend(lines);
    out.join("\n").trim_start().to_string()
}

#[cfg(test)]
mod tests {
    use super::{post_label, without_headline};
    use kingdom_core::ReviewEvent;

    #[test]
    fn the_post_button_names_the_outcome() {
        assert_eq!(post_label(ReviewEvent::Comment, 1), "Post 1 comment");
        assert_eq!(post_label(ReviewEvent::Approve, 0), "Approve");
        assert_eq!(
            post_label(ReviewEvent::Approve, 3),
            "Approve with 3 comments"
        );
        assert_eq!(
            post_label(ReviewEvent::RequestChanges, 2),
            "Request changes (2 comments)"
        );
    }

    #[test]
    fn the_headline_is_shown_once() {
        assert_eq!(
            without_headline("# Works\n\n## Summary\nok"),
            "## Summary\nok"
        );
        assert_eq!(without_headline("\n# Works\nbody"), "body");
        assert_eq!(without_headline("Preamble\n# Works"), "Preamble\n# Works");
    }
}
