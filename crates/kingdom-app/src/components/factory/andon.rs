//! The andon: every stopped item, why it stopped, and the ways out of it.
//!
//! A stop never retries on its own. The page shows what pulled the cord and
//! offers the remedies the stop allows (`stop::remedies`) as buttons; the ones
//! that need words -- an answer, a note, a reason -- take them from the box
//! above the buttons. The same bar is on an item's own page.

use super::order::absorb;
use super::{project_href, rail_clock, since};
use crate::app::KingdomState;
use kingdom_core::{
    ItemState, RemedyKind, StopKind, Timestamp, TrailEntry, TrailKind, WorkItem, WorkItemId,
};
use leptos::prelude::*;

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

/// When the item stopped: its last stop in the trail.
fn stopped_at(item: &WorkItem) -> Option<Timestamp> {
    item.trail
        .iter()
        .rev()
        .find(|t| t.kind == TrailKind::Stopped)
        .and_then(|t| t.at)
}

/// How often each kind of stop happened in the last `days`, most first. A
/// kind that never happened is still listed, at nought, so the page says
/// what *can* pull the cord as well as what did.
pub(crate) fn stop_counts(items: &[WorkItem], now: Timestamp, days: i64) -> Vec<(StopKind, usize)> {
    let from = now.0 - days * DAY_MS;
    let mut counts: Vec<(StopKind, usize)> = StopKind::ALL.iter().map(|k| (*k, 0)).collect();
    for t in items.iter().flat_map(|i| &i.trail) {
        let (Some(kind), Some(at)) = (t.stop, t.at) else {
            continue;
        };
        if at.0 >= from {
            if let Some(c) = counts.iter_mut().find(|(k, _)| *k == kind) {
                c.1 += 1;
            }
        }
    }
    counts.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    counts
}

/// Stops answered in the last day, newest first.
pub(crate) fn resolved_since(items: &[WorkItem], now: Timestamp) -> Vec<(WorkItemId, TrailEntry)> {
    let mut out: Vec<(WorkItemId, TrailEntry)> = items
        .iter()
        .flat_map(|i| i.trail.iter().map(move |t| (i.id.clone(), t)))
        .filter(|(_, t)| matches!(t.kind, TrailKind::Remedied | TrailKind::Resumed))
        .filter(|(_, t)| t.at.is_some_and(|at| at.0 >= now.0 - DAY_MS))
        .map(|(id, t)| (id, t.clone()))
        .collect();
    out.sort_by_key(|(_, t)| std::cmp::Reverse(t.at.map(|a| a.0)));
    out
}

/// The ids of every stopped item in `items`: what "Resume all" restarts.
pub(crate) fn resumable(items: &[WorkItem]) -> Vec<String> {
    items
        .iter()
        .filter(|i| matches!(i.state, ItemState::Stopped { .. }))
        .map(|i| i.id.to_string())
        .collect()
}

#[component]
pub fn AndonPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let now = rail_clock();
    let scoped = Memo::new(move |_| super::items::filtered(state));
    let stopped = Memo::new(move |_| {
        let mut list: Vec<WorkItem> = scoped.with(|items| {
            items
                .iter()
                .filter(|i| matches!(i.state, ItemState::Stopped { .. }))
                .cloned()
                .collect()
        });
        list.sort_by_key(|i| stopped_at(i).map(|t| t.0));
        list
    });

    let resume = Action::new(move |ids: &Vec<String>| {
        let ids = ids.clone();
        async move {
            match crate::factory_api::resume_all(ids).await {
                Ok(items) => {
                    state.error.set(None);
                    for item in items {
                        absorb(state, item);
                    }
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let resume_all = move |_| {
        resume.dispatch(stopped.with(|s| resumable(s)));
    };

    let cords = move || {
        let Some(now) = now.get() else {
            return view! { <p class="small faint">"Counting…"</p> }.into_any();
        };
        let counts = scoped.with(|items| stop_counts(items, now, 7));
        view! {
            <table class="t small">
                {counts
                    .into_iter()
                    .map(|(kind, n)| {
                        view! {
                            <tr class:faint=n == 0>
                                <td>{kind.label()}</td>
                                <td class="faint">{kind.when()}</td>
                                <td class="num">{n}</td>
                            </tr>
                        }
                    })
                    .collect_view()}
            </table>
        }
        .into_any()
    };

    let resolved = move || {
        let Some(at) = now.get() else {
            return ().into_any();
        };
        let done = scoped.with(|items| resolved_since(items, at));
        if done.is_empty() {
            return view! { <p class="small faint">"Nothing has been unstuck today."</p> }
                .into_any();
        }
        done.into_iter()
            .map(|(id, t)| {
                view! {
                    <div class="check small">
                        <span class="ok">"✓"</span>
                        <b>{id.to_string()}</b>
                        " "
                        {t.note.clone()}
                        <span class="right faint">{since(Some(at), t.at)}</span>
                    </div>
                }
            })
            .collect_view()
            .into_any()
    };

    view! {
        <div class="factory-page andon">
            <div class="page-head">
                <div>
                    <h1>"Stopped work"</h1>
                    <p>
                        "Everything that stopped -- pulled by an agent, a check, a guard, the \
                         plant or a budget. Each says what happened and offers the ways out. \
                         A stop never retries on its own."
                    </p>
                </div>
                <Show when=move || stopped.with(|s| !s.is_empty())>
                    <button
                        class="btn primary"
                        title="Start every stopped work order again at the stage it stopped in."
                        disabled=move || resume.pending().get()
                        on:click=resume_all
                    >
                        {move || format!("Resume all stopped ({})", stopped.with(Vec::len))}
                    </button>
                </Show>
            </div>
            <div class="grid g-main-side">
                <div class="andon-list">
                    <Show when=move || stopped.with(Vec::is_empty)>
                        <div class="card">
                            <p class="sub">"Nothing is stopped. The line is running."</p>
                        </div>
                    </Show>
                    <For
                        each=move || stopped.get()
                        // A card is redrawn only when its item moves on, so
                        // words typed into it survive the floor's polling.
                        key=|i| (i.id.clone(), i.trail.len())
                        children=move |i| view! { <StopCard item=i now=now/> }
                    />
                </div>
                <div>
                    <div class="card">
                        <h2>"What pulls the cord"</h2>
                        <p class="tiny faint">"Stops in the last seven days."</p>
                        {cords}
                    </div>
                    <div class="card">
                        <h2>"Resolved today"</h2>
                        {resolved}
                    </div>
                </div>
            </div>
        </div>
    }
}

#[component]
fn StopCard(item: WorkItem, now: Memo<Option<Timestamp>>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let ItemState::Stopped { why, kind } = item.state.clone() else {
        return ().into_any();
    };
    let at = stopped_at(&item);
    let href = project_href(
        &format!("/order/{}", item.id),
        state.project.get_untracked().as_ref(),
    );
    let stage = item
        .stage_kind()
        .map(|k| k.label().to_string())
        .unwrap_or_default();
    let tail: Vec<TrailEntry> = item.trail.iter().rev().take(4).rev().cloned().collect();
    view! {
        <div class="card stop-card">
            <div class="row">
                <span class="pill red">{kind.label()}</span>
                <a class="faint tiny" href=href>{item.id.to_string()}</a>
                <b>{item.title.clone()}</b>
                <span class="right faint small">{move || since(now.get(), at)}</span>
            </div>
            <p class="stop-why">{why}</p>
            <div class="small muted">
                "Raised by "{kind.raised_by()}" at "<b>{stage}</b>
                {item.waiting_on.clone().map(|w| format!(" · waiting on {w}"))}
            </div>
            <ul class="trail-tail tiny">
                {tail
                    .into_iter()
                    .map(|t| view! { <li><span class="faint">{format!("{:?}", t.kind)}</span>" "{t.note}</li> })
                    .collect_view()}
            </ul>
            <RemedyBar item=item/>
        </div>
    }
    .into_any()
}

/// The ways out of a stop, as buttons, with a box for the words the ones that
/// ask for them need.
#[component]
pub(crate) fn RemedyBar(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let options = kingdom_core::stop::remedies(&item);
    let prompts: Vec<String> = options.iter().filter_map(|o| o.asks.clone()).collect();
    let id = item.id.to_string();
    let (text, set_text) = signal(String::new());
    let act = Action::new(move |kind: &RemedyKind| {
        let kind = *kind;
        let id = id.clone();
        let words = text.get_untracked();
        async move {
            match crate::factory_api::apply_remedy(id, kind, words).await {
                Ok(item) => {
                    state.error.set(None);
                    set_text.set(String::new());
                    absorb(state, item);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let buttons = options
        .into_iter()
        .map(|o| {
            let needs_words = o.asks.is_some();
            let class = if o.primary {
                "btn sm primary"
            } else if o.kind == RemedyKind::Scrap {
                "btn sm danger"
            } else {
                "btn sm"
            };
            let kind = o.kind;
            let title = match &o.asks {
                Some(asks) => format!("{} ({asks})", o.detail),
                None => o.detail.clone(),
            };
            view! {
                <button
                    class=class
                    title=title
                    disabled=move || {
                        act.pending().get() || (needs_words && text.with(|t| t.trim().is_empty()))
                    }
                    on:click=move |_| {
                        act.dispatch(kind);
                    }
                >
                    {o.label}
                </button>
            }
        })
        .collect_view();

    let words = (!prompts.is_empty()).then(|| {
        view! {
            <textarea
                class="verdict-note"
                rows="2"
                placeholder=prompts.join(" · ")
                prop:value=move || text.get()
                on:input=move |ev| set_text.set(event_target_value(&ev))
            ></textarea>
        }
    });

    view! {
        <div class="remedy-bar">
            {words}
            <div class="row wrap">{buttons}</div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline};

    fn stop(at: i64, kind: StopKind) -> TrailEntry {
        TrailEntry {
            at: Some(Timestamp(at)),
            stage: 0,
            kind: TrailKind::Stopped,
            note: String::new(),
            stop: Some(kind),
        }
    }

    #[test]
    fn resume_all_takes_only_the_stopped() {
        let make = |id: &str| {
            WorkItem::new(
                WorkItemId::new(id),
                CityId::new("c"),
                "x",
                Pipeline::bug_fix(),
                None,
            )
        };
        let mut stopped = make("WO-1");
        stopped.state = ItemState::Stopped {
            why: "boom".into(),
            kind: StopKind::Question,
        };
        let running = make("WO-2");
        assert_eq!(resumable(&[stopped, running]), vec!["WO-1".to_string()]);
    }

    #[test]
    fn only_this_weeks_stops_are_counted_and_every_kind_is_listed() {
        let now = Timestamp(30 * DAY_MS);
        let mut item = WorkItem::new(
            WorkItemId::new("WO-1"),
            CityId::new("c"),
            "x",
            Pipeline::bug_fix(),
            None,
        );
        item.trail = vec![
            stop(now.0 - DAY_MS, StopKind::ResourceCollision),
            stop(now.0 - 2 * DAY_MS, StopKind::ResourceCollision),
            stop(now.0 - 3 * DAY_MS, StopKind::Question),
            stop(now.0 - 8 * DAY_MS, StopKind::Question),
        ];
        let counts = stop_counts(&[item], now, 7);
        assert_eq!(counts.len(), StopKind::ALL.len());
        assert_eq!(counts[0], (StopKind::ResourceCollision, 2));
        assert_eq!(counts[1], (StopKind::Question, 1));
        assert!(counts[2..].iter().all(|(_, n)| *n == 0));
    }
}
