//! Quality control: every item waiting on the user's judgement.
//!
//! An item is here because its line says it needs a person -- the gate's
//! reason is shown with it, and so is everything that made it uncertain. The
//! user accepts, sends back with a note, or scraps; the line does the rest.

use super::intake::risk_class;
use super::items::{check_tally, filtered};
use super::order::absorb;
use super::order::VerdictBar;
use super::project_href;
use crate::app::KingdomState;
use crate::components::{Prose, ReviewReport};
use kingdom_core::{
    work::qc_order, ItemState, PlanId, ReviewComment, ReviewEvent, Verdict, WorkItem, WorkItemId,
};
use leptos::prelude::*;

#[component]
pub fn QcInbox() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let waiting = Memo::new(move |_| {
        let mut waiting = filtered(state)
            .into_iter()
            .filter(|i| matches!(i.state, ItemState::Waiting(_)))
            .collect::<Vec<_>>();
        waiting.sort_by(qc_order);
        waiting
    });
    let batch = Memo::new(move |_| {
        waiting.with(|w| {
            w.iter()
                .filter(|i| i.batch_acceptable())
                .map(|i| i.id.to_string())
                .collect::<Vec<_>>()
        })
    });
    let accept_batch = Action::new(move |ids: &Vec<String>| {
        let ids = ids.clone();
        async move {
            match crate::factory_api::accept_batch(ids).await {
                Ok(_) => {
                    state.error.set(None);
                    if let Ok(items) = crate::factory_api::list_items().await {
                        state.items.set(items);
                    }
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let (chosen, set_chosen) = signal(None::<WorkItemId>);
    // The chosen item, or the first waiting one: judging one moves it on, and
    // the next is already open.
    let current = Memo::new(move |_| {
        let list = waiting.get();
        let chosen = chosen.get();
        chosen
            .and_then(|c| list.iter().find(|i| i.id == c).cloned())
            .or_else(|| list.first().cloned())
    });

    let list = move || {
        waiting
            .get()
            .into_iter()
            .map(|i| {
                let id = i.id.clone();
                let sel = {
                    let id = id.clone();
                    move || current.with(|c| c.as_ref().is_some_and(|c| c.id == id))
                };
                let why = match &i.state {
                    ItemState::Waiting(g) => g.why.clone(),
                    _ => String::new(),
                };
                view! {
                    <div
                        class="item"
                        class:sel=sel
                        on:click=move |_| set_chosen.set(Some(id.clone()))
                    >
                        <span class="dot blue"></span>
                        <div>
                            <div>
                                <span class=risk_class(i.risk)>{i.risk.label()}</span>
                                <span class="faint tiny">{" "}{i.id.to_string()}" "</span>
                                {i.title.clone()}
                            </div>
                            <div class="small muted">{why}</div>
                        </div>
                    </div>
                }
            })
            .collect_view()
    };

    view! {
        <div class="factory-page qc">
            <div class="page-head">
                <div>
                    <h1>"Quality control"</h1>
                    <p>
                        "Finished work its line says needs a person, with the reason it needs one. \
                         Accept it and it ships; send it back with a note and the line reworks it. \
                         Riskiest first."
                    </p>
                </div>
                <div class="actions">
                    <Show when=move || !batch.with(|b| b.is_empty())>
                        <button
                            class="btn good"
                            title="Every item here that is LOW risk, passed every check and raised no doubt"
                            disabled=move || accept_batch.pending().get()
                            on:click=move |_| {
                                accept_batch.dispatch(batch.get_untracked());
                            }
                        >
                            {move || format!("Accept all LOW + green ({})", batch.with(Vec::len))}
                        </button>
                    </Show>
                </div>
            </div>
            <Show
                when=move || !waiting.with(|w| w.is_empty())
                fallback=|| {
                    view! {
                        <div class="card">
                            <p class="muted">
                                "Nothing is waiting for you. Items arrive here when a line's gate \
                                 or a doubt about the work asks for a person."
                            </p>
                        </div>
                    }
                }
            >
                <div class="inbox">
                    <div class="list">{list}</div>
                    <div class="detail">
                        {move || current.get().map(|i| view! { <QcDetail item=i/> })}
                    </div>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn QcDetail(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let id = item.id.to_string();
    let href = {
        let id = id.clone();
        move || project_href(&format!("/order/{id}"), state.project.get().as_ref())
    };
    let changes = LocalResource::new({
        let run = item.run.clone();
        move || {
            let run = run.clone();
            async move {
                match run {
                    Some(r) => crate::api::plan_changes(r.to_string()).await.ok(),
                    None => None,
                }
            }
        }
    });
    let (reasons_needed, before) = match &item.state {
        ItemState::Waiting(g) if g.reasons.is_empty() => (vec![g.why.clone()], g.before),
        ItemState::Waiting(g) => (g.reasons.clone(), g.before),
        _ => (Vec::new(), false),
    };
    let spec = is_spec(&item);
    let spec_gate = item.line.spec_before_gate(item.stage).is_some();
    // At the proposal's own stop the proposal is shown whole, above.
    let summary = item.delivered().map(str::to_string).filter(|_| !spec_gate);
    let proposal = spec_gate.then(|| {
        item.spec
            .clone()
            .unwrap_or_else(|| item.delivered().unwrap_or_default().to_string())
    });
    let reasons = item.risk_reasons.clone();
    let external = item.external.clone();
    let id_signal = Signal::derive(move || id.clone());
    let reviewed = item.run.clone().filter(|run| {
        state
            .kingdom
            .with(|k| k.plan(run).is_some_and(|p| p.pr_review.is_some()))
    });

    view! {
        <div class="card">
            <div class="row">
                <h2>{item.title.clone()}</h2>
                <a class="btn sm right" href=href>"Open work order"</a>
            </div>
            <div class="callout blue small why-needed">
                <b>{packet_heading(&item, before)}</b>
                <ul>
                    {reasons_needed.into_iter().map(|r| view! { <li>{r}</li> }).collect_view()}
                </ul>
            </div>
            {proposal
                .map(|text| {
                    view! {
                        <section class="proposal">
                            <h3>"The agent's proposal"</h3>
                            <p class="muted small">
                                "Nothing has been built yet. Approve it and the line runs to shipping, \
                                 stopping again only if something goes wrong; or ask for changes and \
                                 the agent revises it."
                            </p>
                            <crate::components::Prose text=text class="proposal-body"/>
                        </section>
                    }
                })}
            {reviewed.map(|run| view! { <ReviewPacket item=id_signal run=run/> })}
            <dl class="kv">
                <dt>"Risk"</dt>
                <dd>
                    <span class=risk_class(item.risk)>{item.risk.label()}</span>
                    {(!reasons.is_empty())
                        .then(|| {
                            view! {
                                <ul class="small">
                                    {reasons.iter().map(|r| view! { <li>{r.clone()}</li> }).collect_view()}
                                </ul>
                            }
                        })}
                </dd>
                {external
                    .map(|e| {
                        view! {
                            <dt>"From"</dt>
                            <dd>
                                <a href=e.url target="_blank" rel="noopener">{e.key}</a>
                            </dd>
                        }
                    })}
                <dt>"Request"</dt>
                <dd class="request">{item.request.clone()}</dd>
                {summary
                    .map(|s| {
                        let label = if spec { "Proposed plan" } else { "Delivered" };
                        view! { <dt>{label}</dt><dd class="request">{s}</dd> }
                    })}
                {item
                    .spec
                    .clone()
                    .filter(|_| !spec)
                    .map(|s| {
                        view! {
                            <dt>"Spec"</dt>
                            <dd class="spec">
                                <details open>
                                    <summary class="small muted">"What the spec promised"</summary>
                                    <Prose text=s class="small"/>
                                </details>
                            </dd>
                        }
                    })}
                {(!item.doubts.is_empty())
                    .then(|| {
                        view! {
                            <dt>"Doubts"</dt>
                            <dd>
                                <ul class="small">
                                    {item
                                        .doubts
                                        .iter()
                                        .map(|d| view! { <li>{d.clone()}</li> })
                                        .collect_view()}
                                </ul>
                            </dd>
                        }
                    })}
                {check_tally(&item).map(|t| view! { <dt>"Checks"</dt><dd>{t}</dd> })}
                <dt style:display=spec_gate.then_some("none")>"Changes"</dt>
                <dd style:display=spec_gate.then_some("none")>
                    <Suspense fallback=|| view! { <span class="muted small">"Reading\u{2026}"</span> }>
                        {move || {
                            changes
                                .get()
                                .map(|c| match c {
                                    Some(c) if !c.files.is_empty() => {
                                        view! {
                                            <ul class="small mono">
                                                {c
                                                    .files
                                                    .iter()
                                                    .map(|f| {
                                                        view! {
                                                            <li>
                                                                {f.path.clone()}
                                                                <span class="ok">{format!(" +{}", f.added)}</span>
                                                                <span class="no">{format!(" -{}", f.removed)}</span>
                                                            </li>
                                                        }
                                                    })
                                                    .collect_view()}
                                            </ul>
                                        }
                                            .into_any()
                                    }
                                    Some(c) => {
                                        view! {
                                            <span class="muted small">
                                                {c.note.unwrap_or_else(|| "No changes.".into())}
                                            </span>
                                        }
                                            .into_any()
                                    }
                                    None => {
                                        view! { <span class="muted small">"No run yet."</span> }
                                            .into_any()
                                    }
                                })
                        }}
                    </Suspense>
                </dd>
            </dl>
            <VerdictBar id=id_signal before=before spec=spec_gate/>
        </div>
    }
}

/// A pull-request review waiting at QC: the findings, ready to file on GitHub
/// or to turn into a fix. Filing, fixing or closing it is the user's verdict,
/// so each also accepts the item.
#[component]
fn ReviewPacket(item: Signal<String>, run: PlanId) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let navigate = leptos_router::hooks::use_navigate();
    let run = StoredValue::new(run);
    let found = move || {
        state.kingdom.with(|k| {
            k.plan(&run.get_value()).and_then(|p| {
                Some((
                    p.pr_review.clone()?,
                    p.workspace.mode.pull_request()?.clone(),
                ))
            })
        })
    };

    let accept = move || async move {
        match crate::factory_api::qc_verdict(item.get_untracked(), Verdict::Accept).await {
            Ok(i) => absorb(state, i),
            Err(e) => state.error.set(Some(e.to_string())),
        }
    };
    let post = Action::new(
        move |(comments, event): &(Vec<ReviewComment>, ReviewEvent)| {
            let (comments, event) = (comments.clone(), *event);
            async move {
                match crate::api::post_review_comments(run.get_value().to_string(), comments, event)
                    .await
                {
                    Ok(_) => accept().await,
                    Err(e) => state.error.set(Some(e.to_string())),
                }
            }
        },
    );
    let close = Action::new(move |(): &()| accept());
    let (stale, set_stale) = signal(false);
    let refresh = Action::new(move |(): &()| async move {
        match crate::api::refresh_discussion(run.get_value().to_string()).await {
            Ok((plan, wants_draft)) => {
                state.kingdom.update(|k| k.insert(plan));
                set_stale.set(wants_draft);
            }
            Err(e) => state.error.set(Some(e.to_string())),
        }
    });
    let discussion = Memo::new(move |_| {
        state.kingdom.with(|k| {
            k.plan(&run.get_value())
                .map(|p| (p.pr_discussion.clone(), p.pr_discussion_new.clone()))
        })
    });
    let fix = Action::new(move |(): &()| {
        let navigate = navigate.clone();
        async move {
            match crate::api::begin_fix(run.get_value().to_string()).await {
                Ok(plan) => {
                    accept().await;
                    navigate(&format!("/plan/{}", plan.id), Default::default());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    move || {
        found().map(|(review, pull)| {
            view! {
                <div class="review-packet">
                    <ReviewReport
                        review=review
                        plan=run.get_value()
                        pull=pull
                        on_fix=Callback::new(move |()| {
                            fix.dispatch(());
                        })
                        fixing=fix.pending()
                        on_post=Callback::new(move |(c, e)| {
                            post.dispatch((c, e));
                        })
                        on_archive=Callback::new(move |()| {
                            close.dispatch(());
                        })
                        posting=Signal::derive(move || post.pending().get() || close.pending().get())
                        discussion=Signal::derive(move || discussion.get().and_then(|d| d.0))
                        new_ids=Signal::derive(move || discussion.get().map(|d| d.1).unwrap_or_default())
                        on_refresh=Callback::new(move |()| {
                            refresh.dispatch(());
                        })
                        refreshing=refresh.pending()
                    />
                    <Show when=move || stale.get()>
                        <div class="callout amber small">
                            "The pull request moved since this review. Open its conversation to \
                             have the findings revised before you file them."
                        </div>
                    </Show>
                    <a
                        class="small"
                        href=move || format!("/plan/{}", run.get_value())
                    >
                        "Open the review's conversation"
                    </a>
                </div>
            }
        })
    }
}

/// Whether the item waits at its line's Spec stage: what it brings is a plan,
/// not finished work.
fn is_spec(item: &WorkItem) -> bool {
    item.stage_kind() == Some(kingdom_core::StageKind::Spec)
        || item.line.spec_before_gate(item.stage).is_some()
}

/// The heading over the reasons a packet needs the user. A spec says it is a
/// plan to approve, so it never reads like finished work.
fn packet_heading(item: &WorkItem, before: bool) -> &'static str {
    if is_spec(item) {
        "A plan to approve before anything is built:"
    } else if before {
        "Asks before it builds:"
    } else {
        "Why this needs you:"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline, StageKind};

    /// WO-55: a spec waiting at Quality control must say it is the plan to
    /// approve, not read like finished work.
    #[test]
    fn a_spec_waiting_for_review_is_called_a_plan_to_approve() {
        let line = Pipeline::built_ins()
            .into_iter()
            .find(|l| l.stages.iter().any(|s| s.kind == StageKind::Spec))
            .unwrap();
        let spec_at = line
            .stages
            .iter()
            .position(|s| s.kind == StageKind::Spec)
            .unwrap();
        let mut i = WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "Add x",
            line,
            None,
        );
        i.stage = spec_at;
        i.state = ItemState::Waiting(Default::default());
        assert_eq!(i.stage_kind(), Some(StageKind::Spec));
        let h = packet_heading(&i, false).to_lowercase();
        assert!(
            h.contains("plan") || h.contains("spec"),
            "heading was {h:?}"
        );
    }
}
