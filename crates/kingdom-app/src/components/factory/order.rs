//! A work order's page, and the controls the user judges and stops it with.
//!
//! `/order/:id` names either a work item (`WO-7`) or, as before the factory, a
//! plan. A plan still opens its conversation; an item opens this page, which
//! embeds its run's conversation as the logbook.

use super::andon::RemedyBar;
use super::intake::RestartFromIntake;
use super::items::{activity, check_tally, outcome_of, pill_of, whereabouts, Stepper};
use crate::app::KingdomState;
use crate::components::conversation::ConversationOf;
use crate::components::Conversation;
use kingdom_core::{CheckOutcome, ItemState, Verdict, WorkItem, WorkItemId};
use leptos::prelude::*;
use leptos_router::hooks::use_params_map;

/// Whether an `/order/` id names a work item rather than a plan.
pub(crate) fn is_item_id(id: &str) -> bool {
    WorkItemId::looks_like(id)
}

#[component]
pub fn OrderPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.with(|p| p.get("id").unwrap_or_default()));
    let item = Memo::new(move |_| is_item_id(&id.get()));
    view! {
        <Show when=move || item.get() fallback=|| view! { <Conversation/> }>
            <ItemPage id=id/>
        </Show>
    }
}

/// Puts the item the server just returned into the shared list, so a screen
/// reacts at once rather than at the next poll.
pub(crate) fn absorb(state: KingdomState, item: WorkItem) {
    state
        .items
        .update(|items| match items.iter_mut().find(|i| i.id == item.id) {
            Some(slot) => *slot = item,
            None => items.push(item),
        });
}

#[component]
fn ItemPage(id: Memo<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let item = Memo::new(move |_| {
        let id = WorkItemId::new(id.get());
        state
            .items
            .with(|items| items.iter().find(|i| i.id == id).cloned())
    });
    let run = Memo::new(move |_| item.with(|i| i.as_ref().and_then(|i| i.run.clone())));
    let run_id = Memo::new(move |_| run.get());

    let head = move || {
        item.get().map(|i| {
            let (label, tint) = pill_of(&i.state);
            let city = state
                .kingdom
                .with(|k| k.city(&i.project).map(|c| c.name.clone()))
                .unwrap_or_else(|| i.project.to_string());
            view! {
                <div class="page-head">
                    <div>
                        <h1>
                            <span class="faint">{i.id.to_string()}" "</span>
                            {i.title.clone()}
                        </h1>
                        <p class="row wrap">
                            <span class=format!("pill {tint}")>{label}</span>
                            <span>{i.line.name.clone()}" line"</span>
                            <span class="faint">"\u{b7}"</span>
                            <span>{city}</span>
                            {i.external.clone().map(|e| view! {
                                <span class="faint">"\u{b7}"</span>
                                <a href=e.url.clone() target="_blank" rel="noopener">{e.label()}</a>
                            })}
                            <span class="faint">"\u{b7}"</span>
                            <span class="small muted">
                                {match i.cost.usd_label() {
                                    Some(usd) => format!("{usd} \u{b7} {} model calls", i.cost.requests),
                                    None => format!("{} model calls", i.cost.requests),
                                }}
                            </span>
                        </p>
                    </div>
                </div>
            }
        })
    };

    view! {
        <div class="factory-page order">
            <Show
                when=move || item.with(|i| i.is_some())
                fallback=move || {
                    view! {
                        <div class="card">
                            <p class="muted">
                                {move || format!("Looking for {}\u{2026}", id.get())}
                            </p>
                        </div>
                    }
                }
            >
                {head}
                <Stepper item=item/>
                <ItemActions item=item/>
                <div class="grid g2">
                    <Traveler item=item/>
                    <Trail item=item/>
                </div>
                <div class="card logbook">
                    <h2>"Logbook"</h2>
                    <Show
                        when=move || run.with(|r| r.is_some())
                        fallback=|| {
                            view! {
                                <p class="sub small">
                                    "No agent has worked on this yet. The logbook opens with its first run."
                                </p>
                            }
                        }
                    >
                        <ConversationOf plan_id=run_id/>
                    </Show>
                </div>
            </Show>
        </div>
    }
}

/// What the user can do to an item from where it stands.
#[component]
fn ItemActions(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let id = move || item.with(|i| i.as_ref().map(|i| i.id.to_string()).unwrap_or_default());

    let stop = Action::new(move |id: &String| {
        let id = id.clone();
        async move {
            match crate::factory_api::stop_item(id, None).await {
                Ok(item) => absorb(state, item),
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let callout = move || {
        item.get().map(|i| {
            let before = matches!(&i.state, ItemState::Waiting(g) if g.before);
            let spec = i.line.spec_before_gate(i.stage).is_some();
            let (class, head) = match &i.state {
                ItemState::Waiting(g) if g.before => ("callout blue", "Waiting for your go-ahead"),
                ItemState::Waiting(_) => ("callout blue", "Waiting for your judgement"),
                ItemState::Stopped { .. } => ("callout red", "Stopped"),
                ItemState::Running | ItemState::Queued => ("callout green", "On the line"),
                ItemState::Shipped { .. } | ItemState::Done { .. } => ("callout green", "Finished"),
                ItemState::Scrapped { .. } => ("callout", "Scrapped"),
            };
            let stoppable = matches!(i.state, ItemState::Running | ItemState::Queued);
            let stopped = matches!(i.state, ItemState::Stopped { .. });
            let waiting = matches!(i.state, ItemState::Waiting(_));
            let id_now = i.id.to_string();
            let for_remedy = StoredValue::new(i.clone());
            view! {
                <div class=class>
                    <div class="row">
                        <b>{head}</b>
                        <span class="muted">{whereabouts(&i)}</span>
                        <span class="right"></span>
                        <Show when=move || stoppable>
                            {
                                let id = id_now.clone();
                                view! {
                                    <button
                                        class="btn sm danger"
                                        title="Stop this item where it stands"
                                        disabled=move || stop.pending().get()
                                        on:click=move |_| {
                                            stop.dispatch(id.clone());
                                        }
                                    >
                                        "Stop"
                                    </button>
                                }
                            }
                        </Show>
                        {i.from_request.clone().filter(|_| !i.state.is_settled()).map(|r| {
                            view! {
                                <RestartFromIntake request=r.to_string() item=i.id.to_string()/>
                            }
                        })}
                    </div>
                    <Show when=move || stopped>
                        <RemedyBar item=for_remedy.get_value()/>
                    </Show>
                    <Show when=move || waiting>
                        <VerdictBar id=Signal::derive(id) before=before spec=spec/>
                    </Show>
                </div>
            }
        })
    };

    view! {
        <div class="item-actions">
            {callout}
            <Activity item=item/>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
        </div>
    }
}

/// What the item's stations are running, waiting on and ran before: a
/// quiet, collapsed panel under the item's status.
#[component]
fn Activity(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let now = RwSignal::new(clock());
    #[cfg(feature = "hydrate")]
    if let Ok(handle) = leptos::leptos_dom::helpers::set_interval_with_handle(
        move || now.set(clock()),
        std::time::Duration::from_secs(1),
    ) {
        on_cleanup(move || handle.clear());
    }
    move || {
        let i = item.get()?;
        let (running, waiting, earlier) = activity(&i, now.get());
        if running.is_none() && waiting.is_none() && earlier.is_empty() {
            return None;
        }
        let summary = running
            .clone()
            .map(|r| format!("Running: {r}"))
            .or_else(|| waiting.clone().map(|w| format!("Waiting on {w}")))
            .unwrap_or_else(|| format!("{} commands run", earlier.len()));
        Some(view! {
            <details class="activity small">
                <summary class="faint mono">{summary}</summary>
                {running.map(|r| view! { <div class="mono">"Now: "{r}</div> })}
                {waiting.map(|w| view! { <div class="mono">"Waiting on: "{w}</div> })}
                <Show when={let n = earlier.len(); move || n > 0}>
                    <div class="faint">"Earlier"</div>
                </Show>
                <ul class="mono faint">
                    {earlier.into_iter().map(|e| view! { <li>{e}</li> }).collect_view()}
                </ul>
            </details>
        })
    }
}

fn clock() -> i64 {
    #[cfg(feature = "hydrate")]
    {
        js_sys::Date::now() as i64
    }
    #[cfg(not(feature = "hydrate"))]
    {
        kingdom_core::Timestamp::now()
            .map(|t| t.0)
            .unwrap_or_default()
    }
}

/// Accept, send back, or scrap: the three things QC can say. `before` is the
/// go-ahead an L0 line asks for before it builds, where accepting starts the
/// build and a note goes to the builder.
#[component]
pub(crate) fn VerdictBar(
    id: Signal<String>,
    #[prop(optional, into)] before: Signal<bool>,
    /// The gate reviews a proposal, not finished work.
    #[prop(optional, into)]
    spec: Signal<bool>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (note, set_note) = signal(String::new());
    let judge = Action::new(move |verdict: &Verdict| {
        let verdict = verdict.clone();
        let id = id.get_untracked();
        async move {
            match crate::factory_api::qc_verdict(id, verdict).await {
                Ok(item) => {
                    state.error.set(None);
                    set_note.set(String::new());
                    absorb(state, item);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    view! {
        <div class="verdict">
            <textarea
                class="verdict-note"
                rows="2"
                placeholder=move || {
                    if spec.get() {
                        "What should the proposal change? (needed to request changes or scrap it)"
                    } else if before.get() {
                        "Anything the builder should know? (needed to start with a note or scrap it)"
                    } else {
                        "What should change? (needed to send it back or scrap it)"
                    }
                }
                prop:value=move || note.get()
                on:input=move |ev| set_note.set(event_target_value(&ev))
            ></textarea>
            <div class="row">
                <button
                    class="btn primary"
                    disabled=move || judge.pending().get()
                    on:click=move |_| {
                        judge.dispatch(Verdict::Accept);
                    }
                >
                    {move || {
                        if spec.get() {
                            "Approve proposal"
                        } else if before.get() {
                            "Start the build"
                        } else {
                            "Accept"
                        }
                    }}
                </button>
                <button
                    class="btn"
                    disabled=move || judge.pending().get()
                    on:click=move |_| {
                        judge.dispatch(Verdict::Rework { note: note.get_untracked() });
                    }
                >
                    {move || {
                        if spec.get() {
                            "Request changes"
                        } else if before.get() {
                            "Start with a note"
                        } else {
                            "Send back"
                        }
                    }}
                </button>
                <button
                    class="btn danger"
                    disabled=move || judge.pending().get()
                    on:click=move |_| {
                        judge.dispatch(Verdict::Scrap { reason: note.get_untracked() });
                    }
                >
                    "Scrap"
                </button>
            </div>
        </div>
    }
}

/// What travels with the item: its request, the last report, its checks.
#[component]
fn Traveler(item: Memo<Option<WorkItem>>) -> impl IntoView {
    view! {
        <div class="card traveler">
            <h2>"Traveler"</h2>
            {move || {
                item.get()
                    .map(|i| {
                        let report = i.report.clone().map(|r| {
                            let stage = i
                                .line
                                .stages
                                .get(r.stage)
                                .map(|s| s.kind.label())
                                .unwrap_or("");
                            view! {
                                <dt>"Last report"</dt>
                                <dd>
                                    <div class="small muted">
                                        {format!("{stage}, attempt {} \u{2014} {:?}", r.attempt, r.status)}
                                    </div>
                                    <div>{r.summary.clone()}</div>
                                    <ul class="small evidence">
                                        {r
                                            .evidence
                                            .iter()
                                            .map(|e| view! { <li class="mono">{e.clone()}</li> })
                                            .collect_view()}
                                    </ul>
                                </dd>
                            }
                        });
                        let checks = (!i.checks.is_empty())
                            .then(|| {
                                let id = i.id.to_string();
                                view! {
                                    <dt>"Checks"</dt>
                                    <dd>
                                        <div class="small muted">
                                            {check_tally(&i).unwrap_or_default()}
                                        </div>
                                        {i
                                            .checks
                                            .iter()
                                            .map(|c| {
                                                let (mark, class) = match c.outcome {
                                                    CheckOutcome::Passed => ("\u{2713}", "ok"),
                                                    CheckOutcome::Failed => ("\u{2717}", "no"),
                                                    CheckOutcome::Skipped => ("\u{2013}", "wait"),
                                                };
                                                let log = c.log.clone().map(|name| {
                                                    view! { <CheckLog id=id.clone() name=name/> }
                                                });
                                                view! {
                                                    <div class="check">
                                                        <span class=class>{mark}</span>
                                                        <span>{c.name.clone()}</span>
                                                        <code class="small faint">{c.cmd.clone()}</code>
                                                        {log}
                                                    </div>
                                                }
                                            })
                                            .collect_view()}
                                    </dd>
                                }
                            });
                        let rework = i.rework.clone().map(|note| {
                            view! {
                                <dt>"Sent back"</dt>
                                <dd>{note}</dd>
                            }
                        });
                        let doubts = (!i.doubts.is_empty())
                            .then(|| {
                                view! {
                                    <dt>"Why it needs you"</dt>
                                    <dd>
                                        <ul class="small">
                                            {i
                                                .doubts
                                                .iter()
                                                .map(|d| view! { <li>{d.clone()}</li> })
                                                .collect_view()}
                                        </ul>
                                    </dd>
                                }
                            });
                        let landed = i.landed.clone().map(|l| {
                            view! {
                                <dt>"Landed"</dt>
                                <dd class="mono">{format!("{} on {}", l.commit, l.into)}</dd>
                            }
                        });
                        let outcome = outcome_of(&i).map(|(label, tint, detail)| {
                            view! {
                                <dt>"Since shipping"</dt>
                                <dd>
                                    <span class=format!("pill {tint}")>{label}</span>
                                    " "
                                    <span class="small muted">{detail}</span>
                                </dd>
                            }
                        });
                        let verdicts = (!i.verdicts.is_empty()).then(|| {
                            view! {
                                <dt>"QC verdicts"</dt>
                                <dd class="small">
                                    {i
                                        .verdicts
                                        .iter()
                                        .map(|v| v.verdict.label())
                                        .collect::<Vec<_>>()
                                        .join(" \u{2192} ")}
                                </dd>
                            }
                        });
                        view! {
                            <dl class="kv">
                                <dt>"Request"</dt>
                                <dd class="request">{i.request.clone()}</dd>
                                {outcome}
                                {verdicts}
                                {doubts}
                                {rework}
                                {report}
                                {checks}
                                {landed}
                            </dl>
                        }
                    })
            }}
        </div>
    }
}

/// A check's saved log, fetched when asked for.
#[component]
fn CheckLog(id: String, name: String) -> impl IntoView {
    let (text, set_text) = signal(None::<String>);
    let load = Action::new(move |(id, name): &(String, String)| {
        let (id, name) = (id.clone(), name.clone());
        async move {
            let body = crate::factory_api::item_log(id, name)
                .await
                .unwrap_or_else(|e| e.to_string());
            set_text.set(Some(body));
        }
    });
    let key = (id, name);
    view! {
        <button
            class="btn sm ghost right"
            on:click=move |_| {
                if text.get_untracked().is_some() {
                    set_text.set(None);
                } else {
                    load.dispatch(key.clone());
                }
            }
        >
            {move || if text.get().is_some() { "hide log" } else { "log" }}
        </button>
        {move || text.get().map(|t| view! { <pre class="check-log">{t}</pre> })}
    }
}

/// Everything that has happened to the item, newest last.
#[component]
fn Trail(item: Memo<Option<WorkItem>>) -> impl IntoView {
    view! {
        <div class="card">
            <h2>"Trail"</h2>
            <div class="log">
                {move || {
                    item.get()
                        .map(|i| {
                            i.trail
                                .iter()
                                .map(|t| {
                                    let stage = i
                                        .line
                                        .stages
                                        .get(t.stage)
                                        .map(|s| s.kind.label())
                                        .unwrap_or("");
                                    view! {
                                        <div class="ev">
                                            <span class="t">
                                                {crate::components::conversation::clock(t.at)}
                                            </span>
                                            <span class="who">{stage}</span>
                                            <span class="what">{t.note.clone()}</span>
                                        </div>
                                    }
                                })
                                .collect_view()
                        })
                }}
            </div>
        </div>
    }
}
