//! A work order's page -- the one screen for an item, QC's packet included -- and the controls the user judges and stops it with.
//!
//! `/order/:id` names either a work item (`WO-7`) or, as before the factory, a
//! plan. A plan still opens its conversation; an item opens this page, which
//! embeds its run's conversation as the logbook.

use super::andon::RemedyBar;
use super::intake::{risk_class, RestartFromIntake};
use super::items::{
    check_tally, history, now_doing, outcome_of, pill_of, ticking_clock, whereabouts, Stepper,
};
use crate::app::KingdomState;
use crate::components::conversation::ConversationOf;
use crate::components::terminal_view::TerminalView;
use crate::components::{Conversation, Prose, ReviewReport};
use kingdom_core::{
    CheckOutcome, ItemState, PlanId, ReviewComment, ReviewEvent, Verdict, WorkItem, WorkItemId,
};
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
                            {i.fixes.clone().map(|e| view! {
                                <span class="faint">"\u{b7}"</span>
                                <a href=e.url.clone() target="_blank" rel="noopener">
                                    {format!("Fixes {}", e.label())}
                                </a>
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
                <div class="item-top">
                    {head}
                    <Stepper item=item/>
                    <ItemActions item=item/>
                </div>
                <div class="item-layout">
                    <div class="item-main">
                        {move || item.get().map(|i| view! { <Packet item=i/> })}
                    </div>
                    <ItemRail item=item/>
                </div>
                <details class="card logbook">
                    <summary>
                        <h2>"Logbook"</h2>
                        <span class="small muted">
                            {move || {
                                if item.with(|i| i.as_ref().is_some_and(is_pull_request_review)) {
                                    "The review's conversation"
                                } else {
                                    "The agent's full log"
                                }
                            }}
                        </span>
                    </summary>
                    <div class="logbook-body">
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
                </details>
            </Show>
        </div>
    }
}

/// Which history the side rail shows.
#[derive(Clone, Copy, PartialEq, Eq)]
enum RailTab {
    Activity,
    Traveler,
    Trail,
    Copilot,
}

/// The item's history in one bounded, tabbed rail beside the packet: long
/// logs scroll inside it instead of stretching the page.
#[component]
fn ItemRail(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let running = item.get_untracked().is_some_and(|i| i.run.is_some());
    let tab = RwSignal::new(if running {
        RailTab::Activity
    } else {
        RailTab::Traveler
    });
    let button = move |t: RailTab, label: &'static str| {
        view! {
            <button
                class=move || if tab.get() == t { "rail-tab on" } else { "rail-tab" }
                on:click=move |_| tab.set(t)
            >
                {label}
            </button>
        }
    };
    view! {
            <aside class="item-rail">
                <div class="rail-tabs">
                    {button(RailTab::Activity, "Activity")}
                    {button(RailTab::Traveler, "Traveler")}
                    {button(RailTab::Trail, "Trail")}
    <Show when=move || item.with(|i| i.as_ref().is_some_and(crate::factory_api::can_discuss))>
                        {button(RailTab::Copilot, "Ask Copilot")}
                    </Show>
                </div>
                <div class="rail-body">
                    {move || match tab.get() {
                        RailTab::Activity => view! { <Activity item=item/> }.into_any(),
                        RailTab::Traveler => view! { <Traveler item=item/> }.into_any(),
                        RailTab::Trail => view! { <Trail item=item/> }.into_any(),
                        RailTab::Copilot => view! { <AskCopilot item=item/> }.into_any(),
                    }}
                </div>
            </aside>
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
            // Seen, no action: closes a pull request or issue at a gate after
            // the work, the only place a close is allowed. A review with a
            // findings packet carries it in the packet's action row instead.
            let seeable_at_gate =
                i.external.is_some() && matches!(&i.state, ItemState::Waiting(g) if !g.before);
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
            // A pull request's review is judged from its findings packet.
            // Without findings there is no packet, so the bar stands in for it.
            let has_findings = i.run.as_ref().is_some_and(|r| {
                state
                    .kingdom
                    .with(|k| k.plan(r).is_some_and(|p| p.pr_review.is_some()))
            });
            let in_packet = is_pull_request_review(&i) && has_findings;
            let seeable = seeable_at_gate && !in_packet;
            // An issue's decision is made from its card at the packet's foot.
            let waiting = matches!(i.state, ItemState::Waiting(_))
                && !in_packet
                && !i.awaits_issue_decision()
                && !feedback_at_gate(&i);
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
                        {i.from_request.clone().filter(|_| !i.state.is_settled() || i.pull_request_number().is_some()).map(|r| {
                            let pr = i.pull_request_number().filter(|_| i.state.is_settled());
                            view! {
                                <RestartFromIntake request=r.to_string() item=i.id.to_string() pr=pr/>
                            }
                        })}
                    </div>
                    <Show when=move || stopped>
                        <RemedyBar item=for_remedy.get_value()/>
                    </Show>
                    <Show when=move || seeable>
                        <SetAside id=Signal::derive(id)/>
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
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
        </div>
    }
}

/// What the item is doing now, what it is waiting on, and everything its
/// agents and stations have run: a column beside the traveler and trail whose
/// timeline scrolls inside a bounded card.
#[component]
fn Activity(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let now = ticking_clock();
    let open: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    // The open row's output, refetched on every tick while one is open so a
    // running command can be watched as it goes.
    let output: RwSignal<Option<String>> = RwSignal::new(None);
    Effect::new(move |_| {
        let _ = now.get();
        let Some((plan, call)) = open.get() else {
            return;
        };
        let Some(item_id) = item.get_untracked().map(|i| i.id.to_string()) else {
            return;
        };
        leptos::task::spawn_local(async move {
            let text =
                match crate::factory_api::tool_output(item_id.clone(), plan.clone(), call.clone())
                    .await
                {
                    Ok(Some(t)) if !t.is_empty() => t,
                    Ok(Some(_)) => "No output yet.".to_string(),
                    Ok(None) => "No output until it finishes.".to_string(),
                    Err(e) => format!("Could not read its output: {e}"),
                };
            // Only if the same row is still open when the answer lands.
            if open.get_untracked() == Some((plan, call)) {
                output.set(Some(text));
            }
        });
    });
    move || {
        let i = item.get()?;
        let t = now.get();
        let (current, rows) = state.kingdom.with(|k| {
            let plan = i.run.as_ref().and_then(|id| k.plan(id));
            // Every run the item has had, and the helpers each one sent.
            let mine: Vec<&kingdom_core::Plan> = k
                .plans
                .iter()
                .filter(|p| p.managed_by.as_ref() == Some(&i.id))
                .collect();
            let mut runs: Vec<(&kingdom_core::Plan, Option<String>)> =
                mine.iter().map(|p| (*p, None)).collect();
            for p in &k.plans {
                if let Some(s) = &p.spawned_by {
                    if mine.iter().any(|m| m.id == s.parent) {
                        runs.push((p, Some(format!("helper: {}", p.title))));
                    }
                }
            }
            (now_doing(&i, plan, t), history(&i, &runs, t))
        });
        let live = rows.iter().filter(|r| r.live).count();
        let empty = current.is_none() && rows.is_empty();
        let summary = current.map(|(c, _)| format!("Now: {c}"));
        Some(view! {
            <div class="card activity small">
                <h2>"Activity"</h2>
                {summary.map(|s| view! { <div class="mono now">{s}</div> })}
                <div class="faint">
                    {if empty {
                        "No activity yet.".to_string()
                    } else {
                        format!("{} actions, {live} running now", rows.len())
                    }}
                </div>
                <div class="activity-scroll">
                <table class="activity-timeline mono">
                    {rows
                        .into_iter()
                        .map(|r| {
                            let class = if r.live {
                                "live"
                            } else if r.failed {
                                "failed"
                            } else {
                                ""
                            };
                            let source = r.source.clone();
                            let has_output = source.is_some();
                            let panel_id = source
                                .as_ref()
                                .map(|(p, c)| format!("output-{p}-{c}"))
                                .unwrap_or_default();
                            let is_open = {
                                let source = source.clone();
                                move || source.is_some() && open.get() == source
                            };
                            let toggle = {
                                let source = source.clone();
                                move |_| {
                                    if source.is_some() {
                                        output.set(None);
                                        open.update(|o| {
                                            *o = if *o == source { None } else { source.clone() }
                                        });
                                    }
                                }
                            };
                            let class = if source.is_some() {
                                format!("{class} clickable")
                            } else {
                                class.to_string()
                            };
                            let panel = {
                                let is_open = is_open.clone();
                                let panel_id = panel_id.clone();
                                move || {
                                    is_open().then(|| view! {
                                        <tr class="output" id=panel_id.clone()>
                                            <td colspan="3">
                                                <pre class="live-output">
                                                    {move || output.get().unwrap_or_else(|| "Loading\u{2026}".into())}
                                                </pre>
                                            </td>
                                        </tr>
                                    })
                                }
                            };
                            view! {
                                <tr class=class>
                                    <td class="faint">
                                        {has_output.then(|| {
                                            let is_open = is_open.clone();
                                            view! {
                                                <button
                                                    type="button"
                                                    class="output-toggle"
                                                    title="Show its output"
                                                    aria-label="Show its output"
                                                    aria-expanded=move || is_open().to_string()
                                                    aria-controls=panel_id.clone()
                                                    on:click=toggle
                                                >
                                                    {let is_open = is_open.clone(); move || if is_open() { "\u{25be}" } else { "\u{25b8}" }}
                                                </button>
                                            }
                                        })}
                                        {crate::components::conversation::clock(
                                            Some(kingdom_core::Timestamp(r.at)),
                                        )}
                                    </td>
                                    <td>
                                        {r.by.map(|b| view! { <span class="faint">{b}" \u{b7} "</span> })}
                                        {r.what}
                                    </td>
                                    <td class="result">{r.result}</td>
                                </tr>
                                {panel}
                            }
                        })
                        .collect_view()}
                </table>
                </div>
            </div>
        })
    }
}

/// "Seen, no action": closes a pull request or issue without acting on it.
/// A new commit or comment brings it back through intake.
#[component]
fn SetAside(id: Signal<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let set_aside = Action::new(move |_: &()| {
        let id = id.get_untracked();
        async move {
            match crate::factory_api::set_aside_item(id).await {
                Ok(item) => {
                    state.error.set(None);
                    absorb(state, item);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    view! {
        <div class="row">
            <button
                class="btn ghost"
                title="Close it without acting; a new commit or comment brings it back"
                disabled=move || set_aside.pending().get()
                on:click=move |_| {
                    set_aside.dispatch(());
                }
            >
                "Seen \u{2014} no action"
            </button>
        </div>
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

/// Ask Copilot: `agency copilot`, run in the work order's own folder and
/// network, shown in a large overlay rather than squeezed into the rail.
///
/// Nothing here moves the item or reaches its log. Hiding the overlay only
/// detaches; "End" stops copilot.
#[component]
fn AskCopilot(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let shown = RwSignal::new(false);
    let plan = Memo::new(move |_| item.with(|i| i.as_ref().and_then(|i| i.run.clone())));
    let isolated = move || {
        plan.with(|p| {
            p.as_ref().is_some_and(|p| {
                state
                    .kingdom
                    .with(|k| k.plan(p).is_some_and(|p| p.isolation.is_isolated()))
            })
        })
    };
    let end = Action::new(move |plan: &kingdom_core::PlanId| {
        let plan = plan.to_string();
        async move {
            if let Err(e) = crate::api::end_copilot(plan).await {
                state.error.set(Some(e.to_string()));
            }
        }
    });
    hide_on_escape(shown);
    view! {
        <div class="ask-copilot">
            <p class="small muted">
                "Opens " <code>"agency copilot"</code>
                " in this work order's folder, so you can ask it about the change. \
                 Nothing said there changes the work order or its log."
            </p>
            <button
                class="btn primary"
                disabled=move || plan.with(|p| p.is_none())
                on:click=move |_| shown.set(true)
            >
                "Ask Copilot"
            </button>
        </div>
        {move || {
            let p = plan.get()?;
            shown.get().then(|| {
                let isolated = isolated();
                view! {
                    // A portal so the sticky rail's stacking context cannot
                    // put the page header on top of the overlay.
                    <leptos::portal::Portal>
                    <div class="copilot-sheet-backdrop" on:click=move |_| shown.set(false)></div>
                    <div class="copilot-sheet">
                        <TerminalView
                            plan=p.clone()
                            isolated=isolated
                            width=RwSignal::new(0.0)
                            focused=Signal::derive(|| true)
                            on_focus=Callback::new(move |_| shown.set(false))
                            on_close=Callback::new(move |_| {
                                if let Some(p) = plan.get_untracked() {
                                    end.dispatch(p);
                                }
                                shown.set(false);
                            })
                            copilot=true
                        />
                    </div>
                    </leptos::portal::Portal>
                }
            })
        }}
    }
}

/// Hides the overlay on Escape. Listens in the capture phase, because the
/// focused terminal stops keys before they would bubble to the window.
#[cfg(feature = "hydrate")]
fn hide_on_escape(shown: RwSignal<bool>) {
    use wasm_bindgen::{closure::Closure, JsCast as _};
    let Some(window) = web_sys::window() else {
        return;
    };
    let listener = Closure::<dyn FnMut(web_sys::Event)>::new(move |ev: web_sys::Event| {
        let escape = js_sys::Reflect::get(&ev, &"key".into())
            .ok()
            .and_then(|k| k.as_string())
            .is_some_and(|k| k == "Escape");
        if escape && shown.try_get_untracked() == Some(true) {
            shown.set(false);
        }
    });
    let function: js_sys::Function = listener
        .as_ref()
        .unchecked_ref::<js_sys::Function>()
        .clone();
    let _ = window.add_event_listener_with_callback_and_bool("keydown", &function, true);
    let held = StoredValue::new_local((listener, function));
    on_cleanup(move || {
        held.with_value(|(_, function)| {
            if let Some(window) = web_sys::window() {
                let _ =
                    window.remove_event_listener_with_callback_and_bool("keydown", function, true);
            }
        });
    });
}

#[cfg(not(feature = "hydrate"))]
fn hide_on_escape(_shown: RwSignal<bool>) {}

/// The screenshots at the end of a report: the ones the agent picked, or, if
/// it picked none, the last few its browser tests took -- so a change tested
/// in a browser always reaches QC with pictures of what it did.
#[component]
pub(crate) fn ReportShots(
    run: kingdom_core::PlanId,
    picked: Vec<kingdom_core::Screenshot>,
    /// Whether this sits under a stage report (scope the fallback to the tests
    /// behind that report) or at the end of a plain conversation (the tests
    /// since the user last spoke).
    #[prop(default = true)]
    reported: bool,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let from_tests = picked.is_empty();
    let parent = run.clone();
    let shots = Memo::new(move |_| {
        if !from_tests {
            return picked.clone();
        }
        let taken = state
            .kingdom
            .with(|k| k.latest_browser_shots(&parent, reported));
        let skip = taken.len().saturating_sub(MAX_FALLBACK_SHOTS);
        taken
            .into_iter()
            .skip(skip)
            .map(|path| kingdom_core::Screenshot {
                path,
                caption: String::new(),
            })
            .collect()
    });
    move || {
        let shots = shots.get();
        (!shots.is_empty()).then(|| {
            let head = if from_tests {
                "Screenshots from the browser tests"
            } else {
                "Screenshots"
            };
            let items = shots
                .into_iter()
                .map(|s| {
                    let link = crate::artifact::url(&run, &s.path);
                    let image = link.clone();
                    let alt = if s.caption.is_empty() {
                        "A screenshot of the change".to_string()
                    } else {
                        s.caption.clone()
                    };
                    view! {
                        <figure class="report-shot">
                            <a class="deed-sight" href=link target="_blank" rel="noreferrer">
                                <img src=image alt=alt/>
                            </a>
                            <figcaption class="small muted">{s.caption}</figcaption>
                        </figure>
                    }
                })
                .collect_view();
            view! {
                <div class="report-shots">
                    <div class="small muted">{head}</div>
                    <div class="report-browser-shots">{items}</div>
                </div>
            }
        })
    }
}

/// How many of the browser tests' own screenshots to show when the agent
/// picked none.
const MAX_FALLBACK_SHOTS: usize = 4;

/// What travels with the item: its request, the last report, its checks.
#[component]
fn Traveler(item: Memo<Option<WorkItem>>) -> impl IntoView {
    view! {
        <div class="card traveler">
            <h2>"Traveler"</h2>
            {move || {
                item.get()
                    .map(|i| {
                        let run = i.run.clone();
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
                                    {run.map(|run| view! { <ReportShots run=run picked=r.screenshots.clone()/> })}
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

#[cfg(test)]
mod tests {
    /// On a screen with room to spare, the header stays pinned and the
    /// activity rail is bounded and scrolls inside; smaller screens scroll
    /// as one page (see `tests/item_page_small_screens.rs`).
    #[test]
    fn history_rail_is_bounded_and_scrolls() {
        let css = include_str!("../../../../../style/factory/_floor.scss");
        let big = &css[css
            .find("@media (min-width: 1101px) and (min-height: 900px)")
            .expect("large-screen rule")..];
        let big = &big[..big.find("\n}").unwrap()];
        let rail = &big[big.find(".item-rail {").expect("rail rule")..];
        assert!(rail.contains("max-height"), "rail has no height cap");
        assert!(rail.contains("overflow-y: auto"), "rail does not scroll");
        let top = &big[big.find(".item-top {").expect("top rule")..];
        assert!(top[..top.find("\n  }").unwrap()].contains("position: sticky"));
    }

    /// The packet's action rows wrap inside the narrower main column.
    #[test]
    fn main_column_action_rows_wrap() {
        let css = include_str!("../../../../../style/factory/_floor.scss");
        let main = &css[css.find(".item-main {").expect("main rule")..];
        let main = &main[..main.find("\n}").unwrap()];
        assert!(main.contains(".proposal-actions") && main.contains("flex-wrap: wrap"));
        // The same rows inside the logbook's review card wrap too.
        let proposal = include_str!("../../../../../style/components/_proposal.scss");
        let row = &proposal[proposal.find(".proposal-actions {").unwrap()..];
        assert!(row[..row.find('}').unwrap()].contains("flex-wrap: wrap"));
    }

    /// The review's conversation sits folded at the foot of the page, not
    /// behind a link that opens it in full elsewhere.
    #[test]
    fn review_conversation_starts_folded_at_the_foot() {
        let src = include_str!("order.rs");
        let page = &src[src.find("fn ItemPage(").unwrap()..src.find("enum RailTab").unwrap()];
        assert!(page.contains("<details class=\"card logbook\">"));
        assert!(page.contains("\"The review's conversation\""));
        let packet = &src[src.find("fn ReviewPacket(").unwrap()..];
        let packet = &packet[..packet.find("\n}\n").unwrap()];
        assert!(
            !packet.contains("\"/plan/{}\""),
            "the review packet must not link away"
        );
    }

    /// Actions come before the packet, and history lives only in the rail.
    #[test]
    fn actions_lead_and_history_sits_in_the_rail() {
        let src = include_str!("order.rs");
        let page = &src[src.find("fn ItemPage(").unwrap()..src.find("enum RailTab").unwrap()];
        let actions = page.find("<ItemActions").unwrap();
        assert!(actions < page.find("<Packet").unwrap());
        assert!(!page.contains("<Traveler") && !page.contains("<Activity"));
        assert!(page.contains("<ItemRail"));
        assert!(page.contains("<details class=\"card logbook\">"));
    }
}

#[component]
fn Packet(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let id = item.id.to_string();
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
        ItemState::Waiting(g) => (
            g.reasons
                .iter()
                .map(|r| kingdom_core::gate::without_line_rule(r))
                .filter(|r| r != kingdom_core::gate::WAITING)
                .collect(),
            g.before,
        ),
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
    let decision = item
        .awaits_issue_decision()
        .then(|| {
            item.issue_verdict
                .clone()
                .zip(external.as_ref().map(|e| e.url.clone()))
        })
        .flatten();
    let id_signal = Signal::derive(move || id.clone());
    let feedback = feedback_at_gate(&item)
        .then(|| item.feedback.clone())
        .flatten()
        .map(|f| (f, item.line.spec_before_gate(item.stage).is_some()));
    // Tracked, not read once: the item can arrive before its plan does (a
    // fresh load), and the card must appear when the findings land -- the
    // verdict bar above already hides on them (WO-152). A bool, so the card is
    // not rebuilt on unrelated changes to the folder.
    let run = item.run.clone();
    let has_review = Memo::new(move |_| {
        run.as_ref().is_some_and(|run| {
            state
                .kingdom
                .with(|k| k.plan(run).is_some_and(|p| p.pr_review.is_some()))
        })
    });
    // Once the verdict is given the item leaves QC: retire the buttons and
    // say where it went, rather than offer actions it can no longer take.
    let at_qc = is_pull_request_review(&item);
    let settled = move || has_review.get() && !at_qc;
    let run = item.run.clone();
    let reviewed = move || run.clone().filter(|_| has_review.get() && at_qc);
    let settled_note = match &item.state {
        ItemState::Shipped { .. } => "Approved and merged.",
        ItemState::Done { .. } => "This review is finished.",
        ItemState::Stopped { .. } => "Approved, but the merge stopped \u{2014} see above.",
        ItemState::Scrapped { .. } => "This review was closed.",
        _ => "Approved \u{2014} on the line to merge. Nothing more is needed from you here.",
    };

    view! {
        <div class="card packet">
            <h2>"Packet"</h2>
            {(!reasons_needed.is_empty())
                .then(|| {
                    view! {
                        <div class="callout blue small why-needed">
                            <b>{packet_heading(&item, before)}</b>
                            <ul>
                                {reasons_needed
                                    .into_iter()
                                    .map(|r| view! { <li>{r}</li> })
                                    .collect_view()}
                            </ul>
                        </div>
                    }
                })}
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
            {move || reviewed().map(|run| view! { <ReviewPacket item=id_signal run=run/> })}
            {move || {
                settled().then(|| view! { <p class="muted small review-settled">{settled_note}</p> })
            }}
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
                            <dt class="kv-wide">"Spec"</dt>
                            <dd class="spec kv-wide">
                                <details open>
                                    <summary class="small muted">"What the spec promised"</summary>
                                    <Prose text=s/>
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
            {decision.map(|(verdict, url)| view! { <IssueDecision item=id_signal verdict=verdict url=url/> })}
            {feedback.map(|(feedback, design)| view! { <FeedbackDecision item=id_signal feedback=feedback design=design/> })}
        </div>
    }
}

/// An issue waiting at the gate after Design: the two ways to settle it,
/// with the one the agent recommends marked and open first. The sibling of
/// [`ReviewPacket`] for an issue, and like it the item's whole verdict.
///
/// - Fix: approve the proposal; the line builds and ships it.
/// - Comment: post the reply -- as edited here -- on the issue, closing it
///   or not; the order finishes without a build.
/// - Request changes: the proposal goes back to Design with a note.
#[component]
fn IssueDecision(
    item: Signal<String>,
    verdict: kingdom_core::IssueVerdict,
    url: String,
) -> impl IntoView {
    use kingdom_core::IssueRecommendation as Rec;
    let state = expect_context::<KingdomState>();
    let recommended = verdict.recommendation;
    let comment = RwSignal::new(verdict.comment.clone());
    let close = RwSignal::new(verdict.close);
    let note = RwSignal::new(String::new());
    let post = Action::new(move |_: &()| {
        let (id, body, close) = (
            item.get_untracked(),
            comment.get_untracked(),
            close.get_untracked(),
        );
        async move {
            match crate::factory_api::answer_issue(id, body, close).await {
                Ok(i) => {
                    state.error.set(None);
                    absorb(state, i);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let judge = Action::new(move |v: &Verdict| {
        let (id, v) = (item.get_untracked(), v.clone());
        async move {
            match crate::factory_api::qc_verdict(id, v).await {
                Ok(i) => {
                    state.error.set(None);
                    absorb(state, i);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let busy = move || post.pending().get() || judge.pending().get();
    let pill = move |r: Rec| {
        (r == recommended)
            .then(|| view! { <span class="report-verdict verdict-merge">"Recommended"</span> })
    };
    view! {
        <section class="issue-decision">
            <h3>"Decide this issue"</h3>
            {(!verdict.reason.is_empty()).then(|| view! { <p class="small">{verdict.reason.clone()}</p> })}
            <details class="issue-choice" open=recommended == Rec::Fix>
                <summary><b>"1. Fix"</b>" " {pill(Rec::Fix)}</summary>
                <p class="muted small">"Approve the proposal above; the line builds the fix and ships it."</p>
                <button
                    class="btn primary"
                    disabled=busy
                    on:click=move |_| { judge.dispatch(Verdict::Accept); }
                >
                    "Approve fix"
                </button>
            </details>
            <details class="issue-choice" open=recommended == Rec::Comment>
                <summary><b>"2. Comment"</b>" " {pill(Rec::Comment)}</summary>
                <p class="muted small">"Posted on the issue as you, with your GitHub login. Nothing is built."</p>
                <textarea
                    class="issue-comment"
                    rows="6"
                    prop:value=move || comment.get()
                    on:input=move |ev| comment.set(event_target_value(&ev))
                ></textarea>
                <div class="row">
                    <label class="small">
                        <input
                            type="checkbox"
                            prop:checked=move || close.get()
                            on:change=move |ev| close.set(event_target_checked(&ev))
                        />
                        " Close the issue"
                    </label>
                    <span class="right"></span>
                    <a class="btn" href=url target="_blank" rel="noopener">"Open on GitHub"</a>
                    <button
                        class="btn primary"
                        disabled=move || busy() || comment.with(|c| c.trim().is_empty())
                        on:click=move |_| { post.dispatch(()); }
                    >
                        {move || if close.get() { "Post comment and close" } else { "Post comment" }}
                    </button>
                </div>
            </details>
            <div class="row issue-rework">
                <input
                    class="grow"
                    placeholder="What should the proposal change?"
                    prop:value=move || note.get()
                    on:input=move |ev| note.set(event_target_value(&ev))
                />
                <button
                    class="btn"
                    disabled=move || busy() || note.with(|n| n.trim().is_empty())
                    on:click=move |_| { judge.dispatch(Verdict::Rework { note: note.get_untracked() }); }
                >
                    "Request changes"
                </button>
            </div>
        </section>
    }
}

/// Whether `item` waits at a QC gate with a plan for the feedback on the
/// user's own pull request, which its feedback card decides.
pub(crate) fn feedback_at_gate(item: &WorkItem) -> bool {
    item.feedback.as_ref().is_some_and(|f| !f.plan.is_empty())
        && matches!(&item.state, ItemState::Waiting(g) if !g.before)
        && item.stage_kind() == Some(kingdom_core::StageKind::Qc)
}

/// The feedback on the user's own pull request, at a gate: one card per open
/// comment with what is proposed for it, its reply editable and ticked to go
/// out. The item's whole verdict, like [`IssueDecision`].
///
/// - After Design with nothing to build: post the replies; the order is done.
/// - After Design with fixes: approve; the fixes are built and reviewed.
/// - Before Ship: ship; the fixes are pushed and the replies posted.
#[component]
fn FeedbackDecision(
    item: Signal<String>,
    feedback: kingdom_core::Feedback,
    design: bool,
) -> impl IntoView {
    use kingdom_core::FeedbackAction;
    let state = expect_context::<KingdomState>();
    let plan = RwSignal::new(feedback.plan.clone());
    let needs_build =
        Memo::new(move |_| plan.with(|p| p.iter().any(|c| c.action == FeedbackAction::Fix)));
    let note = RwSignal::new(String::new());
    let finish = Action::new(move |_: &()| {
        let (id, plan) = (item.get_untracked(), plan.get_untracked());
        async move {
            match crate::factory_api::answer_feedback(id, plan).await {
                Ok(i) => {
                    state.error.set(None);
                    absorb(state, i);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let judge = Action::new(move |v: &Verdict| {
        let (id, v, plan) = (item.get_untracked(), v.clone(), plan.get_untracked());
        async move {
            let saved = crate::factory_api::edit_feedback(id.clone(), plan).await;
            match saved.map(|_| ()) {
                Ok(()) => {}
                Err(e) => return state.error.set(Some(e.to_string())),
            }
            match crate::factory_api::qc_verdict(id, v).await {
                Ok(i) => {
                    state.error.set(None);
                    absorb(state, i);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let busy = move || finish.pending().get() || judge.pending().get();
    let cards = feedback
        .plan
        .iter()
        .enumerate()
        .map(|(n, p)| {
            let open = feedback.comment(&p.id).cloned();
            let (location, author, said) = open
                .map(|c| (c.location, c.author, c.said))
                .unwrap_or_default();
            let action = p.action;
            let fix = p.fix.clone();
            view! {
                <li class="feedback-comment">
                    <div class="row">
                        <label class="small">
                            <input
                                type="checkbox"
                                prop:checked=move || plan.with(|p| p[n].post)
                                on:change=move |ev| plan.update(|p| p[n].post = event_target_checked(&ev))
                            />
                            " Send"
                        </label>
                        <b>{location}</b>
                        <span class="muted small">"by " {author}</span>
                        <span class="right"></span>
                        <span class=format!("report-verdict feedback-{}", action.key())>{action.label()}</span>
                    </div>
                    <blockquote class="feedback-said small">{said}</blockquote>
                    {(!fix.is_empty()).then(|| view! { <p class="small"><b>"Change: "</b>{fix}</p> })}
                    {(action != FeedbackAction::Resolve).then(|| view! {
                        <textarea
                            class="feedback-reply"
                            rows="3"
                            prop:value=move || plan.with(|p| p[n].reply.clone())
                            on:input=move |ev| plan.update(|p| p[n].reply = event_target_value(&ev))
                        ></textarea>
                    })}
                    <label class="small">
                        <input
                            type="checkbox"
                            prop:checked=move || plan.with(|p| p[n].resolve)
                            on:change=move |ev| plan.update(|p| p[n].resolve = event_target_checked(&ev))
                        />
                        " Resolve the thread"
                    </label>
                </li>
            }
        })
        .collect_view();
    view! {
        <section class="feedback-decision">
            <h3>{if design { "Answer the feedback" } else { "Check the answers before they go out" }}</h3>
            <p class="muted small">
                "Ticked answers are posted on the pull request as you, with your GitHub login. It is never approved or merged."
            </p>
            <ul class="feedback-list">{cards}</ul>
            <div class="row">
                <span class="right"></span>
                {move || if !design {
                    view! {
                        <button class="btn primary" disabled=busy on:click=move |_| { judge.dispatch(Verdict::Accept); }>
                            "Ship: push the fixes and post the answers"
                        </button>
                    }.into_any()
                } else if needs_build.get() {
                    view! {
                        <button class="btn primary" disabled=busy on:click=move |_| { judge.dispatch(Verdict::Accept); }>
                            "Approve: build the fixes"
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button class="btn primary" disabled=busy on:click=move |_| { finish.dispatch(()); }>
                            "Post the answers and finish"
                        </button>
                    }.into_any()
                }}
            </div>
            <div class="row issue-rework">
                <input
                    class="grow"
                    placeholder="What should change?"
                    prop:value=move || note.get()
                    on:input=move |ev| note.set(event_target_value(&ev))
                />
                <button
                    class="btn"
                    disabled=move || busy() || note.with(|n| n.trim().is_empty())
                    on:click=move |_| { judge.dispatch(Verdict::Rework { note: note.get_untracked() }); }
                >
                    "Request changes"
                </button>
            </div>
        </section>
    }
}

/// A pull-request review waiting at QC: the findings, and the four things
/// the user can do with them. This is the item's whole verdict -- no
/// Accept/Send back bar stands beside it (see [`is_pull_request_review`]).
///
/// - Fix these findings: a new request, through triage onto a line, tied to
///   the pull request; this review closes.
/// - File comments: posted on GitHub; this review closes, marked, and comes
///   back by itself when the pull request moves on.
/// - Open on GitHub.
/// - Approve and merge: accepts the item, so Ship approves and merges it.
#[component]
fn ReviewPacket(item: Signal<String>, run: PlanId) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let run = StoredValue::new(run);
    let found = Memo::new(move |_| {
        state.kingdom.with(|k| {
            k.plan(&run.get_value()).and_then(|p| {
                Some((
                    p.pr_review.clone()?,
                    p.workspace.mode.pull_request()?.clone(),
                ))
            })
        })
    });
    let done = move |r: Result<WorkItem, ServerFnError>| match r {
        Ok(i) => {
            state.error.set(None);
            absorb(state, i);
        }
        Err(e) => state.error.set(Some(e.to_string())),
    };

    let post = Action::new(
        move |(comments, event): &(Vec<ReviewComment>, ReviewEvent)| {
            let (comments, event) = (comments.clone(), *event);
            async move {
                done(crate::factory_api::file_review(item.get_untracked(), comments, event).await)
            }
        },
    );
    let fix = Action::new(move |(): &()| async move {
        done(crate::factory_api::fix_findings(item.get_untracked()).await)
    });
    let merge = Action::new(move |(): &()| async move {
        done(crate::factory_api::qc_verdict(item.get_untracked(), Verdict::Accept).await)
    });
    let set_aside = Action::new(move |(): &()| async move {
        done(crate::factory_api::set_aside_item(item.get_untracked()).await)
    });
    let discussion = Memo::new(move |_| {
        state.kingdom.with(|k| {
            k.plan(&run.get_value())
                .map(|p| (p.pr_discussion.clone(), p.pr_discussion_new.clone()))
        })
    });

    move || {
        found.get().map(|(review, pull)| {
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
                        posting=post.pending()
                        on_merge=Callback::new(move |()| {
                            merge.dispatch(());
                        })
                        merging=merge.pending()
                        on_set_aside=Callback::new(move |()| {
                            set_aside.dispatch(());
                        })
                        setting_aside=set_aside.pending()
                        discussion=Signal::derive(move || discussion.get().and_then(|d| d.0))
                        new_ids=Signal::derive(move || discussion.get().map(|d| d.1).unwrap_or_default())
                    />
                </div>
            }
        })
    }
}

/// Whether `item` is a pull request's review waiting for the user at QC,
/// whose findings packet carries its verdict -- so the generic verdict bar
/// must not stand beside it.
pub(crate) fn is_pull_request_review(item: &WorkItem) -> bool {
    item.line.reviews_pull_request()
        && matches!(&item.state, ItemState::Waiting(g) if !g.before)
        && item.stage_kind() == Some(kingdom_core::StageKind::Qc)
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
mod packet_tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline, StageKind};

    /// WO-142: once "Approve and merge" moves a pull-request review off QC,
    /// its findings card must stop offering the verdict buttons. The item
    /// after Accept is no longer a review awaiting the user, and `Packet`
    /// must gate the actions on that rather than on the plan having a review.
    #[test]
    fn approving_a_review_retires_its_verdict_buttons() {
        let line = Pipeline::pr_review();
        let qc = line
            .stages
            .iter()
            .position(|s| s.kind == StageKind::Qc)
            .unwrap();
        let mut i = WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "Review #7",
            line,
            None,
        );
        i.stage = qc;
        i.state = ItemState::Waiting(Default::default());
        assert!(is_pull_request_review(&i), "setup: waiting at QC");
        let after = kingdom_core::flow::advance(
            &i,
            kingdom_core::flow::Event::Verdict(kingdom_core::Verdict::Accept),
            None,
        )
        .unwrap();
        assert!(!is_pull_request_review(&after), "accepted item still at QC");

        // The packet's review card must be gated on the item's state, so the
        // accepted item above shows no buttons.
        let src = include_str!("order.rs");
        let start = src.find("let has_review = Memo::new").unwrap();
        let packet = &src[start..start + src[start..].find("view! {").unwrap()];
        assert!(
            packet.contains("is_pull_request_review"),
            "Packet shows the review's verdict buttons whatever the item's state"
        );
    }

    /// WO-147: the review card holds the "File comments" editor in local
    /// signals, so it must only be rebuilt when *this* plan's review or pull
    /// request changes -- not on every change to the folder. `ReviewPacket`'s
    /// lookup must therefore be a `Memo`, not a plain closure over
    /// `state.kingdom` that re-runs (and rebuilds the card) on any change.
    #[test]
    fn review_card_survives_unrelated_changes() {
        let src = include_str!("order.rs");
        let start = src.find("fn ReviewPacket(").unwrap();
        let body = &src[start..start + src[start..].find("let done =").unwrap()];
        assert!(
            body.contains("let found = Memo::new"),
            "ReviewPacket rebuilds the review card (closing File comments) on any change to the folder"
        );
    }

    /// WO-172: "Seen, no action" sits in the findings card's action row
    /// beside File comments and Approve, not in the top bar above it.
    #[test]
    fn seen_no_action_lives_in_the_findings_row() {
        let src = include_str!("order.rs");
        let start = src.find("fn ReviewPacket(").unwrap();
        let body = &src[start..start + src[start..].find("fn is_pull_request_review").unwrap()];
        assert!(
            body.contains("on_set_aside="),
            "ReviewPacket must offer Seen, no action"
        );
        assert!(
            src.contains("let seeable = seeable_at_gate && !in_packet;"),
            "the top bar must not repeat Seen, no action beside a findings packet"
        );
        let report = include_str!("../review_report.rs");
        let row = &report[report.find("class=\"proposal-actions\"").unwrap()..];
        let seen = row.find("report-seen").unwrap();
        assert!(
            seen > row.find("report-open").unwrap() && seen < row.find("report-merge").unwrap()
        );
    }

    /// WO-152: `Packet` must notice the plan's findings arriving after the item
    /// did. A one-shot `state.kingdom.with(..)` in the body leaves an item that
    /// sits idle at QC with neither the review card nor the verdict bar.
    #[test]
    fn packet_review_reacts_to_plan_loading() {
        let src = include_str!("order.rs");
        let start = src.find("fn Packet(").unwrap();
        let body = &src[start..start + src[start..].find("let settled_note").unwrap()];
        assert!(
            body.contains("let has_review = Memo::new"),
            "Packet decides once whether there is a review, so the card never appears when the plan loads late"
        );
    }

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
