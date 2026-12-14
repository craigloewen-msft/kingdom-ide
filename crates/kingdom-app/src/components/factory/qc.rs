//! Quality control: every item waiting on the user's judgement.
//!
//! An item is here because its line says it needs a person -- the gate's
//! reason is shown with it, and so is everything that made it uncertain. The
//! user accepts, sends back with a note, or scraps; the line does the rest.

use super::items::{check_tally, filtered};
use super::order::VerdictBar;
use super::project_href;
use crate::app::KingdomState;
use kingdom_core::{ItemState, WorkItem, WorkItemId};
use leptos::prelude::*;

#[component]
pub fn QcInbox() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let waiting = Memo::new(move |_| {
        filtered(state)
            .into_iter()
            .filter(|i| matches!(i.state, ItemState::Waiting(_)))
            .collect::<Vec<_>>()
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
                                <span class="faint tiny">{i.id.to_string()}" "</span>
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
                         Accept it and it ships; send it back with a note and the line reworks it."
                    </p>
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
    let why = match &item.state {
        ItemState::Waiting(g) => g.why.clone(),
        _ => String::new(),
    };
    let summary = item.delivered().map(str::to_string);
    let id_signal = Signal::derive(move || id.clone());

    view! {
        <div class="card">
            <div class="row">
                <h2>{item.title.clone()}</h2>
                <a class="btn sm right" href=href>"Open work order"</a>
            </div>
            <div class="callout blue small">{why}</div>
            <dl class="kv">
                <dt>"Request"</dt>
                <dd class="request">{item.request.clone()}</dd>
                {summary.map(|s| view! { <dt>"Delivered"</dt><dd>{s}</dd> })}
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
                <dt>"Changes"</dt>
                <dd>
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
            <VerdictBar id=id_signal/>
        </div>
    }
}
