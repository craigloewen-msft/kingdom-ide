//! Work items as the factory screens draw them: the shared pieces.
//!
//! The list itself is polled rather than pushed. The pulse socket speaks only
//! of plans, and an item moves a handful of times in its life -- a timer that
//! asks every two seconds is simpler than a second socket and fast enough to
//! watch an item cross the floor.

use crate::app::KingdomState;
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
        ItemState::Queued => match item.waiting_for() {
            Some(slot) => format!("Queued for {stage}: waiting for {}", slot.label()),
            None => format!("Queued for {stage}"),
        },
        ItemState::Running if item.waiting_on.is_some() => format!(
            "{stage}: waiting on {}",
            item.waiting_on.as_deref().unwrap_or_default()
        ),
        ItemState::Running if item.doing.is_some() => {
            format!("{stage}: {}", item.doing.as_deref().unwrap_or_default())
        }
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

/// A moment as "3 May 14:05", in the user's own timezone. Empty on the
/// server, which does not know it.
pub(crate) fn day_clock(at: Option<kingdom_core::Timestamp>) -> String {
    #[cfg(feature = "hydrate")]
    {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let Some(kingdom_core::Timestamp(ms)) = at else {
            return String::new();
        };
        let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(ms as f64));
        format!(
            "{} {} {:02}:{:02}",
            date.get_date(),
            MONTHS[date.get_month() as usize % 12],
            date.get_hours(),
            date.get_minutes()
        )
    }

    #[cfg(not(feature = "hydrate"))]
    {
        let _ = at;
        String::new()
    }
}

/// The UTC date of a moment, as "3 May". The same on server and browser,
/// which is what a day boundary drawn in UTC wants.
pub(crate) fn date_of(at: Option<kingdom_core::Timestamp>) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Some(kingdom_core::Timestamp(ms)) = at else {
        return String::new();
    };
    // Howard Hinnant's civil-from-days.
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{day} {}", MONTHS[(month - 1) as usize])
}

/// What became of shipped work: the outcome, its tint, and a line of detail.
pub(crate) fn outcome_of(item: &WorkItem) -> Option<(&'static str, &'static str, String)> {
    use kingdom_core::WatchOutcome;
    let clock = day_clock;
    Some(match item.outcome.as_ref()? {
        o @ WatchOutcome::Watching { until } => (
            o.label(),
            "blue",
            format!(
                "for a revert, a reopened issue or a red build, until {}",
                clock(*until)
            ),
        ),
        o @ WatchOutcome::Verified { at } => (
            o.label(),
            "green",
            format!("nothing went wrong; closed {}", clock(*at)),
        ),
        o @ WatchOutcome::Escaped { at, signal } => {
            (o.label(), "red", format!("{signal} ({})", clock(*at)))
        }
    })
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
        "change" | "feature" => "feat",
        "pr-review" => "review",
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
                {item.cost.usd_label().map(|usd| view! { <span class="cost mono">{usd}</span> })}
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

/// A short duration: "45s", "2m 14s", "1h 3m".
pub(crate) fn short_duration(ms: i64) -> String {
    let s = ms.max(0) / 1000;
    match s {
        0..=59 => format!("{s}s"),
        60..=3599 => format!("{}m {}s", s / 60, s % 60),
        _ => format!("{}h {}m", s / 3600, (s % 3600) / 60),
    }
}

/// What an item's station is running and has run, as of `now`, for the
/// order page's activity panel: (now running, waiting on, earlier, newest first).
pub(crate) fn activity(item: &WorkItem, now: i64) -> (Option<String>, Option<String>, Vec<String>) {
    let running = item.running.as_ref().map(|r| {
        format!(
            "{} \u{b7} `{}` \u{b7} {}",
            r.label,
            r.cmd,
            short_duration(r.elapsed_ms(now))
        )
    });
    let waiting = item.waiting_on.as_ref().map(|w| match item.waiting_since {
        Some(t) => format!("{w} \u{b7} {}", short_duration(now - t)),
        None => w.clone(),
    });
    let earlier = item
        .commands
        .iter()
        .rev()
        .map(|r| {
            let how = match r.exit {
                Some(0) => "passed".to_string(),
                Some(c) => format!("exit {c}"),
                None => "did not finish".to_string(),
            };
            format!(
                "{} \u{b7} `{}` \u{b7} {how} \u{b7} {}",
                r.label,
                r.cmd,
                short_duration(r.elapsed_ms(now))
            )
        })
        .collect();
    (running, waiting, earlier)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline, WorkItemId};

    #[test]
    fn activity_shows_the_running_command_its_wait_and_history() {
        let mut i = item();
        i.command_started(kingdom_core::CommandRun::new("tests", "cargo test", 0));
        i.command_finished(5_000, Some(101));
        i.command_started(kingdom_core::CommandRun::new(
            "ship: landing",
            "git merge --squash",
            10_000,
        ));
        i.waiting_on = Some("merge queue, held by WO-2".into());
        i.waiting_since = Some(70_000);
        let (now, waiting, earlier) = activity(&i, 145_000);
        assert_eq!(
            now.unwrap(),
            "ship: landing \u{b7} `git merge --squash` \u{b7} 2m 15s"
        );
        assert_eq!(waiting.unwrap(), "merge queue, held by WO-2 \u{b7} 1m 15s");
        assert_eq!(
            earlier,
            vec!["tests \u{b7} `cargo test` \u{b7} exit 101 \u{b7} 5s"]
        );
        assert_eq!(short_duration(3_720_000), "1h 2m");
    }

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
    fn a_date_reads_as_its_utc_day() {
        use kingdom_core::Timestamp;
        assert_eq!(date_of(Some(Timestamp(0))), "1 Jan");
        // 2024-02-29T23:59:59Z, a leap day.
        assert_eq!(date_of(Some(Timestamp(1_709_251_199_000))), "29 Feb");
        assert_eq!(date_of(None), "");
    }
}
