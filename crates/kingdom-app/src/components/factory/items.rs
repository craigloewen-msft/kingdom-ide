//! Work items as the factory screens draw them: the shared pieces.
//!
//! The list itself is polled rather than pushed. The pulse socket speaks only
//! of plans, and an item moves a handful of times in its life -- a timer that
//! asks every two seconds is simpler than a second socket and fast enough to
//! watch an item cross the floor.

use crate::app::KingdomState;
use kingdom_core::flow::FLOOR_STATIONS;
use kingdom_core::{CheckOutcome, ItemState, StageKind, WorkItem};
use leptos::prelude::*;

/// How often the item list is refreshed.
#[cfg(feature = "hydrate")]
const POLL_MS: u64 = 2_000;

/// Keeps `state.items` and `state.requests` current for as long as the shell is mounted.
pub(crate) fn watch_items(state: KingdomState) {
    #[cfg(feature = "hydrate")]
    {
        let refresh = move || {
            leptos::task::spawn_local(async move {
                if let Ok(items) = crate::factory_api::list_items().await {
                    if state.items.with_untracked(|now| now != &items) {
                        state.items.set(items);
                    }
                }
                if let Ok((requests, on)) = crate::factory_api::list_requests().await {
                    if state.requests.with_untracked(|now| now != &requests) {
                        state.requests.set(requests);
                    }
                    if state.intake_on.get_untracked() != on {
                        state.intake_on.set(on);
                    }
                }
            });
        };
        refresh();
        if let Ok(handle) = leptos::leptos_dom::helpers::set_interval_with_handle(
            refresh,
            std::time::Duration::from_millis(POLL_MS),
        ) {
            on_cleanup(move || handle.clear());
        }
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = state;
}

/// The floor column an item stands in, or `None` once it is settled.
///
/// Stage kinds the floor has no column for are drawn in their nearest
/// neighbour's: a spec with triage, integration with build, watching with
/// ship.
pub(crate) fn station_of(item: &WorkItem) -> Option<StageKind> {
    if item.state.is_settled() {
        return None;
    }
    let kind = item.stage_kind()?;
    Some(match kind {
        StageKind::Spec => StageKind::Triage,
        StageKind::Integrate => StageKind::Build,
        StageKind::Watch => StageKind::Ship,
        k if FLOOR_STATIONS.contains(&k) => k,
        _ => StageKind::Build,
    })
}

/// The card edge for an item's state, as the floor's `.unit` classes name it.
pub(crate) fn edge_of(state: &ItemState) -> &'static str {
    match state {
        ItemState::Queued => "queued",
        ItemState::Running => "running",
        ItemState::Waiting(_) => "waiting",
        ItemState::Stopped { .. } => "stopped",
        _ => "",
    }
}

/// An item's state as a pill: the words and the colour.
pub(crate) fn pill_of(state: &ItemState) -> (&'static str, &'static str) {
    let tint = match state {
        ItemState::Queued => "",
        ItemState::Running => "green",
        ItemState::Waiting(_) => "blue",
        ItemState::Stopped { .. } => "red",
        ItemState::Shipped { .. } | ItemState::Done { .. } => "green",
        ItemState::Scrapped { .. } => "",
    };
    (state.label(), tint)
}

/// One line about where an item is, for a card or a list row.
pub(crate) fn whereabouts(item: &WorkItem) -> String {
    let stage = item
        .stage_kind()
        .map(|k| k.label().to_string())
        .unwrap_or_default();
    match &item.state {
        ItemState::Queued => format!("Queued for {stage}"),
        ItemState::Running if item.waiting_on.is_some() => format!(
            "{stage}: waiting on {}",
            item.waiting_on.as_deref().unwrap_or_default()
        ),
        ItemState::Running if item.attempts > 1 => {
            format!("{stage}, attempt {}", item.attempts)
        }
        ItemState::Running => format!("{stage} in progress"),
        ItemState::Waiting(gate) => gate.why.clone(),
        ItemState::Stopped { why, .. } => why.clone(),
        ItemState::Shipped { commit, into } => {
            format!("Shipped to {into} as {}", &commit[..commit.len().min(8)])
        }
        ItemState::Done { note } => note.clone(),
        ItemState::Scrapped { reason } => format!("Scrapped: {reason}"),
    }
}

/// Checks in a line, as "3 passed, 1 skipped".
pub(crate) fn check_tally(item: &WorkItem) -> Option<String> {
    if item.checks.is_empty() {
        return None;
    }
    let count = |o: CheckOutcome| item.checks.iter().filter(|c| c.outcome == o).count();
    let parts: Vec<String> = [
        (CheckOutcome::Passed, "passed"),
        (CheckOutcome::Failed, "failed"),
        (CheckOutcome::Skipped, "skipped"),
    ]
    .into_iter()
    .filter_map(|(o, word)| {
        let n = count(o);
        (n > 0).then(|| format!("{n} {word}"))
    })
    .collect();
    Some(parts.join(", "))
}

/// The items a screen shows under the current project filter.
pub(crate) fn filtered(state: KingdomState) -> Vec<WorkItem> {
    let project = state.project.get();
    state.items.with(|items| {
        items
            .iter()
            .filter(|i| project.as_ref().is_none_or(|p| &i.project == p))
            .cloned()
            .collect()
    })
}

/// One item on the floor.
#[component]
pub(crate) fn ItemCard(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let href = {
        let id = item.id.clone();
        move || super::project_href(&format!("/order/{id}"), state.project.get().as_ref())
    };
    let city = state
        .kingdom
        .with(|k| k.city(&item.project).map(|c| c.name.clone()))
        .unwrap_or_else(|| item.project.to_string());
    let (label, tint) = pill_of(&item.state);
    let tag = match item.line.id.as_str() {
        "bug-fix" => "bug",
        "change" => "feat",
        "pr-review" | "fix-pr" => "review",
        _ => "chore",
    };

    view! {
        <a class=format!("unit {}", edge_of(&item.state)) href=href title=whereabouts(&item)>
            <div class="title">
                <span class="faint tiny">{item.id.to_string()}" "</span>
                {item.title.clone()}
            </div>
            <div class="meta">
                <span class=format!("tag {tag}")>{item.line.name.clone()}</span>
                <span class="proj">{city}</span>
                <span class=format!("pill {tint}")>{label}</span>
            </div>
            <div class="meta">{whereabouts(&item)}</div>
        </a>
    }
}

/// An item's line as a row of steps, the one it is at lit.
#[component]
pub(crate) fn Stepper(item: Memo<Option<WorkItem>>) -> impl IntoView {
    let steps = move || {
        item.with(|i| {
            let Some(i) = i else { return Vec::new() };
            let settled = i.state.is_settled();
            i.line
                .stages
                .iter()
                .enumerate()
                .map(|(n, s)| {
                    let class = if settled || n < i.stage {
                        "st done"
                    } else if n == i.stage {
                        "st now"
                    } else {
                        "st"
                    };
                    let gate = s.kind == StageKind::Qc;
                    (
                        format!("{class}{}", if gate { " gate" } else { "" }),
                        s.kind.label(),
                    )
                })
                .collect::<Vec<_>>()
        })
    };
    view! {
        <div class="stepper">
            {move || {
                steps()
                    .into_iter()
                    .map(|(class, label)| view! { <div class=class>{label}</div> })
                    .collect_view()
            }}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline, WorkItemId};

    fn item() -> WorkItem {
        let line = Pipeline::built_ins()
            .into_iter()
            .find(|l| l.id == "change")
            .unwrap();
        WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "Fix it",
            line,
            None,
        )
    }

    #[test]
    fn a_settled_item_leaves_the_floor() {
        let mut i = item();
        assert_eq!(station_of(&i), Some(StageKind::Triage));
        i.state = ItemState::Scrapped {
            reason: "no".into(),
        };
        assert_eq!(station_of(&i), None);
    }
}
