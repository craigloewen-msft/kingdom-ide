//! The floor: every piece of work in the factory, grouped by where it stands.
//!
//! Work orders stand in station columns, one per kind of stage. Below them,
//! the conversations the user holds with one agent directly -- the pre-factory
//! way of working, kept for the jobs that are a conversation rather than an
//! order.

use super::items::{filtered, station_of, ItemCard};
use super::order::absorb;
use super::{badge_for, project_href, rail_clock, since};
use crate::app::KingdomState;
use crate::components::conversation::clock;
use crate::components::PromptBar;
use kingdom_core::flow::FLOOR_STATIONS;
use kingdom_core::{Attention, CityId, Plan, PlanStatus, StageKind, WorkItem};
use leptos::prelude::*;

/// Which column of the direct-conversations board a plan stands in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Column {
    /// An agent is on it, or it is queued to be.
    Working,
    /// Waiting on the user's judgement: a proposal, findings, a finished draft.
    Awaiting,
    /// Stuck until the user does something: a question, or a failure.
    Stopped,
    /// Merged or set aside.
    Settled,
}

/// Where `plan` stands, given what it wants of the user.
///
/// Pure, so the rule is tested rather than eyeballed: a question outranks
/// everything, because a plan parked on one is blocked whatever its status
/// says.
pub(crate) fn column_of(plan: &Plan, attention: Option<Attention>) -> Column {
    match (attention, plan.status) {
        (Some(Attention::Question), _) | (_, PlanStatus::Failed) => Column::Stopped,
        (_, PlanStatus::Merged | PlanStatus::Archived) => Column::Settled,
        (Some(_), _) | (_, PlanStatus::AwaitingReview) => Column::Awaiting,
        (None, PlanStatus::Drafting) => Column::Working,
    }
}

const COLUMNS: [(Column, &str, &str); 4] = [
    (Column::Working, "Working", "An agent is on these now."),
    (
        Column::Awaiting,
        "Awaiting you",
        "Each is waiting for a decision only you can make.",
    ),
    (
        Column::Stopped,
        "Stopped",
        "A question, or a failure. Nothing moves until you act.",
    ),
    (
        Column::Settled,
        "Shipped & set aside",
        "Recent history. Older entries are in the ledger.",
    ),
];

/// How many settled plans the last column shows before it stops.
const SETTLED_SHOWN: usize = 12;

#[component]
pub fn Floor() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let now = rail_clock();

    // The new-work target follows the filter, so "+ Work order" under a
    // filtered floor files the order in that project without asking again.
    Effect::new(move |_| {
        if let Some(project) = state.project.get() {
            state.selected.set(Some(project));
        }
    });

    let items = Memo::new(move |_| filtered(state));

    let stations = FLOOR_STATIONS
        .iter()
        .map(|&kind| {
            let here = Memo::new(move |_| {
                items.with(|items| {
                    items
                        .iter()
                        .filter(|i| station_of(i) == Some(kind))
                        .cloned()
                        .collect::<Vec<_>>()
                })
            });
            let gate = kind == StageKind::Qc;
            view! {
                <section class="station" class:gate=gate>
                    <header>
                        <div class="name">
                            {kind.label()}
                            <span class="n">{move || here.with(|h| h.len())}</span>
                        </div>
                        <div class="meta">{station_blurb(kind)}</div>
                    </header>
                    <div class="items">
                        <For
                            each=move || here.get()
                            key=|i: &WorkItem| (i.id.clone(), i.state.key(), i.stage, i.trail.len())
                            let:item
                        >
                            <ItemCard item=item/>
                        </For>
                    </div>
                </section>
            }
        })
        .collect_view();

    let finished = Memo::new(move |_| {
        let mut done: Vec<WorkItem> = items.with(|items| {
            items
                .iter()
                .filter(|i| i.state.is_settled())
                .cloned()
                .collect()
        });
        done.sort_by_key(|i| std::cmp::Reverse(i.updated_at));
        done.truncate(SETTLED_SHOWN);
        done
    });

    let plans_in = move |column: Column| {
        let project = state.project.get();
        state.kingdom.with(|k| {
            let mut plans: Vec<Plan> = k
                .plans
                .iter()
                .filter(|p| !p.is_subagent() && p.managed_by.is_none())
                .filter(|p| project.as_ref().is_none_or(|c| &p.city == c))
                .filter(|p| column_of(p, state.attention_of(p)) == column)
                .cloned()
                .collect();
            plans
                .sort_by_key(|p| std::cmp::Reverse(state.activity_of(&p.id).or(p.last_activity())));
            if column == Column::Settled {
                plans.truncate(SETTLED_SHOWN);
            }
            plans
        })
    };

    let columns = COLUMNS
        .iter()
        .map(|&(column, name, blurb)| {
            let plans = Memo::new(move |_| plans_in(column));
            view! {
                <section class="station" class:gate=column == Column::Awaiting>
                    <header>
                        <div class="name">
                            {name}
                            <span class="n">{move || plans.get().len()}</span>
                        </div>
                        <div class="meta">{blurb}</div>
                    </header>
                    <div class="items">
                        <For
                            each=move || plans.get()
                            key=move |p: &Plan| {
                                (
                                    p.id.clone(),
                                    p.status,
                                    p.title.clone(),
                                    state.attention_of(p),
                                    p.permissions,
                                )
                            }
                            let:plan
                        >
                            <PlanCard plan=plan column=column now=now/>
                        </For>
                    </div>
                </section>
            }
        })
        .collect_view();

    let project_name = move || {
        state.project.get().map(|id| {
            state
                .kingdom
                .with(|k| k.city(&id).map(|c| c.name.clone()))
                .unwrap_or_else(|| id.to_string())
        })
    };

    view! {
        <div class="factory-page floor">
            <div class="page-head">
                <div>
                    <h1>"Floor"</h1>
                    <p>
                        "Every work order in "
                        {move || project_name().unwrap_or_else(|| "every project".into())}
                        ", at the station it is at. You don't drive the agents \u{2014} \
                         you file the work, clear stops, and judge what reaches you."
                    </p>
                </div>
            </div>
            <div id="new-order" class="card new-order">
                <h2>"New work order"</h2>
                <OrderComposer/>
            </div>
            <FlowMap/>
            <div class="line stations">{stations}</div>
            <Show when=move || !finished.with(|f| f.is_empty())>
                <div class="card finished">
                    <h2>"Recently finished"</h2>
                    <div class="finished-list">
                        <For
                            each=move || finished.get()
                            key=|i: &WorkItem| (i.id.clone(), i.state.key())
                            let:item
                        >
                            <ItemCard item=item/>
                        </For>
                    </div>
                </div>
            </Show>
            <details class="card direct">
                <summary>
                    <b>"Direct conversations"</b>
                    <span class="muted small">
                        " \u{2014} talk to one agent yourself, outside any line"
                    </span>
                </summary>
                <PromptBar/>
                <div class="line floor-columns">{columns}</div>
            </details>
        </div>
    }
}

/// The whole flow on one card: where work comes in, the stations each line
/// takes it through, and where the user judges it before it ships.
#[component]
fn FlowMap() -> impl IntoView {
    let rows = kingdom_core::pipeline::Pipeline::built_ins()
        .into_iter()
        .map(|line| {
            let stages = line
                .stages
                .iter()
                .map(|stage| {
                    let kind = stage.kind;
                    view! {
                        <span class="flow-arrow">"\u{2192}"</span>
                        <span
                            class="flow-step"
                            class:gate=kind == StageKind::Qc
                            title=station_blurb(kind)
                        >
                            {kind.label()}
                        </span>
                    }
                })
                .collect_view();
            view! {
                <div class="flow-row">
                    <span class="flow-source">{kingdom_core::flow::intake_of(&line)}</span>
                    <span class="flow-arrow">"\u{2192}"</span>
                    <span class="flow-line">{line.name.clone()}</span>
                    {stages}
                </div>
            }
        })
        .collect_view();
    view! {
        <details class="card flow-map" open>
            <summary>
                <b>"How work flows"</b>
                <span class="muted small">
                    " \u{2014} intake \u{2192} line \u{2192} stations \u{2192} your QC \u{2192} ship"
                </span>
            </summary>
            <p class="muted small">
                "Requests arrive from issues, pull requests, or you. Triage routes each to a line; \
                 agents build and review, checks verify, and nothing ships until it passes QC \
                 \u{2014} the gold station, where you judge it. Hover a station for what it does."
            </p>
            <div class="flow-rows">{rows}</div>
        </details>
    }
}

/// What a station does, under its name.
fn station_blurb(kind: StageKind) -> &'static str {
    match kind {
        StageKind::Triage => "Sorted and routed",
        StageKind::Reproduce => "Proved broken first",
        StageKind::Build => "An agent makes the change",
        StageKind::Verify => "Checks run, no agent",
        StageKind::Review => "A second agent reads it",
        StageKind::Qc => "Waiting for you",
        StageKind::Ship => "Rebased, re-checked, landed",
        StageKind::Spec => "The change is specified first",
        _ => "",
    }
}

/// Files a request on a line.
///
/// "Automatic" leaves the line to intake's triage: the order is filed as a
/// request, and the user lands on it in the intake screen. Lines that work on
/// a pull request are not offered: they start from a review request.
#[component]
fn OrderComposer() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let navigate = leptos_router::hooks::use_navigate();
    let (request, set_request) = signal(String::new());
    let (line, set_line) = signal(String::new());
    let (project, set_project) = signal(None::<CityId>);

    // The project follows the filter until the user picks one here.
    let target = Memo::new(move |_| {
        project.get().or_else(|| state.project.get()).or_else(|| {
            state
                .kingdom
                .with(|k| k.cities.first().map(|c| c.id.clone()))
        })
    });
    let lines = LocalResource::new(move || {
        let target = target.get();
        async move {
            match target {
                Some(p) => crate::factory_api::list_lines(p.to_string())
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|l| !l.needs_pull_request())
                    .map(|l| (l.id, l.name))
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            }
        }
    });

    let file = Action::new(move |(project, request, line): &(CityId, String, String)| {
        let (project, request, line) = (project.to_string(), request.clone(), line.clone());
        let navigate = navigate.clone();
        async move {
            if line.is_empty() {
                match crate::factory_api::submit_request(project, request).await {
                    Ok(r) => {
                        set_request.set(String::new());
                        state.error.set(None);
                        let href = project_href(
                            &format!("/intake?request={}", r.id.as_str()),
                            state.project.get_untracked().as_ref(),
                        );
                        navigate(&href, Default::default());
                    }
                    Err(e) => state.error.set(Some(e.to_string())),
                }
                return;
            }
            match crate::factory_api::create_work_item(project, request, Some(line)).await {
                Ok(item) => {
                    set_request.set(String::new());
                    state.error.set(None);
                    let href = project_href(
                        &format!("/order/{}", item.id),
                        state.project.get_untracked().as_ref(),
                    );
                    absorb(state, item);
                    navigate(&href, Default::default());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let submit = move || {
        let text = request.get_untracked();
        let Some(project) = target.get_untracked() else {
            state
                .error
                .set(Some("Open a folder with a project in it first.".into()));
            return;
        };
        if text.trim().is_empty() || file.pending().get_untracked() {
            return;
        }
        file.dispatch((project, text, line.get_untracked()));
    };

    view! {
        <div class="order-composer">
            <textarea
                rows="3"
                placeholder="Describe the problem or the change. The line reproduces, builds, checks and brings it to you."
                prop:value=move || request.get()
                on:input=move |ev| set_request.set(event_target_value(&ev))
                on:keydown=move |ev| {
                    if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) {
                        ev.prevent_default();
                        submit();
                    }
                }
            ></textarea>
            <div class="row">
                <label class="small muted">"Project"</label>
                <select
                    prop:value=move || target.get().map(|p| p.to_string()).unwrap_or_default()
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        set_project.set((!v.is_empty()).then(|| CityId::new(v)));
                    }
                >
                    {move || {
                        state
                            .kingdom
                            .with(|k| {
                                k.cities
                                    .iter()
                                    .map(|c| {
                                        let id = c.id.clone();
                                        let selected = move || target.get().as_ref() == Some(&id);
                                        view! {
                                            <option value=c.id.to_string() selected=selected>
                                                {c.name.clone()}
                                            </option>
                                        }
                                    })
                                    .collect_view()
                            })
                    }}
                </select>
                <label class="small muted">"Line"</label>
                <select
                    prop:value=move || line.get()
                    on:change=move |ev| set_line.set(event_target_value(&ev))
                >
                    <option value="">"Automatic (triage chooses)"</option>
                    <Suspense>
                        {move || {
                            lines
                                .get()
                                .map(|ls| {
                                    ls.into_iter()
                                        .map(|(id, name)| view! { <option value=id>{name}</option> })
                                        .collect_view()
                                })
                        }}
                    </Suspense>
                </select>
                <span class="right"></span>
                <button
                    class="btn primary"
                    disabled=move || file.pending().get() || request.with(|r| r.trim().is_empty())
                    on:click=move |_| submit()
                >
                    {move || if file.pending().get() { "Filing\u{2026}" } else { "File work order" }}
                </button>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
        </div>
    }
}

/// One plan on the floor, as a unit card.
#[component]
fn PlanCard(
    plan: Plan,
    column: Column,
    now: Memo<Option<kingdom_core::Timestamp>>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (badge, tint) = badge_for(plan.status, state.attention_of(&plan), plan.permissions);
    let recorded = plan.last_activity();
    let id = plan.id.clone();
    let moved_at = Memo::new(move |_| state.activity_of(&id).or(recorded));
    let age = move || since(now.get(), moved_at.get());
    let age_hover = move || match moved_at.get() {
        Some(at) => format!("Last activity at {}", clock(Some(at))),
        None => String::new(),
    };
    let href = {
        let id = plan.id.clone();
        move || project_href(&format!("/order/{id}"), state.project.get().as_ref())
    };
    let edge = match column {
        Column::Working => "running",
        Column::Awaiting => "waiting",
        Column::Stopped => "stopped",
        Column::Settled => "",
    };
    let city = state
        .kingdom
        .with(|k| k.city(&plan.city).map(|c| c.name.clone()))
        .unwrap_or_else(|| plan.city.to_string());

    view! {
        <a class=format!("unit {edge}") href=href title=plan.summary.clone()>
            <div class="title">{plan.title.clone()}</div>
            <div class="meta">
                <span class="proj">{city}</span>
                <span class=format!("plan-badge plan-{tint}")>{badge}</span>
                <span class="age" title=age_hover>{age}</span>
            </div>
        </a>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Isolation, ModelChoice, PlanId, Workspace};

    fn plan(status: PlanStatus) -> Plan {
        let mut plan = Plan::opened(
            PlanId::new("plan-1"),
            CityId::new("forge"),
            "Fix the date picker",
            &ModelChoice::new("mock", None),
            Workspace::in_place("/dev/forge"),
            Isolation::Shared,
        );
        plan.status = status;
        plan
    }

    #[test]
    fn a_question_stops_a_plan_whatever_its_status_says() {
        assert_eq!(
            column_of(&plan(PlanStatus::Drafting), Some(Attention::Question)),
            Column::Stopped
        );
        assert_eq!(column_of(&plan(PlanStatus::Failed), None), Column::Stopped);
    }

    #[test]
    fn a_plan_waiting_on_a_decision_is_awaiting_you() {
        assert_eq!(
            column_of(&plan(PlanStatus::Drafting), Some(Attention::Proposal)),
            Column::Awaiting
        );
        assert_eq!(
            column_of(&plan(PlanStatus::AwaitingReview), None),
            Column::Awaiting
        );
    }

    #[test]
    fn working_and_settled_plans_land_in_their_own_columns() {
        assert_eq!(
            column_of(&plan(PlanStatus::Drafting), None),
            Column::Working
        );
        assert_eq!(column_of(&plan(PlanStatus::Merged), None), Column::Settled);
        assert_eq!(
            column_of(&plan(PlanStatus::Archived), None),
            Column::Settled
        );
    }
}
