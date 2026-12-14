//! The floor: every piece of work in the factory, grouped by where it stands.
//!
//! This is the M0 floor. It lists today's plans in four columns rather than
//! work orders moving across stations, because work orders do not exist yet.
//! M1.13 replaces the columns with stations; the composer at the top stays.

use super::{badge_for, project_href, rail_clock, since};
use crate::app::KingdomState;
use crate::components::conversation::clock;
use crate::components::PromptBar;
use kingdom_core::{Attention, Plan, PlanStatus};
use leptos::prelude::*;

/// Which column of the M0 floor a plan stands in.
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

    let plans_in = move |column: Column| {
        let project = state.project.get();
        state.kingdom.with(|k| {
            let mut plans: Vec<Plan> = k
                .plans
                .iter()
                .filter(|p| !p.is_subagent())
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
                        "Every piece of work in "
                        {move || project_name().unwrap_or_else(|| "every project".into())}
                        ", grouped by where it stands. You don't drive the agents \u{2014} \
                         you watch the work, clear stops, and judge what reaches you."
                    </p>
                </div>
            </div>
            <div id="new-order" class="card new-order">
                <h2>"New work order"</h2>
                <p class="sub small">
                    "Describe the problem or the change. Pick the project on the left of the box; \
                     the filter above picks it for you."
                </p>
                <PromptBar/>
            </div>
            <div class="line floor-columns">{columns}</div>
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
