//! Work items as the factory screens draw them: the shared pieces.
//!
//! The list itself is polled rather than pushed. The pulse socket speaks only
//! of plans, and an item moves a handful of times in its life -- a timer that
//! asks every two seconds is simpler than a second socket and fast enough to
//! watch an item cross the floor.

use crate::app::KingdomState;
use kingdom_core::{CheckOutcome, Entry, ItemState, Plan, StageKind, ToolOutcome, WorkItem};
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
        ItemState::Waiting(gate) => kingdom_core::gate::without_line_rule(&gate.why),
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
            .filter(|i| project.includes(&i.project))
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
        move || super::project_href(&format!("/order/{id}"), &state.project.get())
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
                <span class=format!("tag {tag}")>{tag_label(&item)}</span>
                <span class="proj">{city}</span>
                <span class=format!("pill {tint}")>{label}</span>
                {item.cost.usd_label().map(|usd| view! { <span class="cost mono">{usd}</span> })}
            </div>
            <div class="meta">{whereabouts(&item)}</div>
            <NowDoing item=item.clone()/>
        </a>
    }
}

/// The card's live line: what the item is doing right now.
#[component]
fn NowDoing(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let now = ticking_clock();
    move || {
        let (text, live) = state.kingdom.with(|k| {
            let plan = item.run.as_ref().and_then(|id| k.plan(id));
            now_doing(&item, plan, now.get())
        })?;
        let tip = match (&item.state, brought_up_at(&item)) {
            (ItemState::Waiting(_), Some(at)) => format!(
                "Brought to you at {}",
                crate::components::conversation::clock(Some(kingdom_core::Timestamp(at)))
            ),
            _ => text.clone(),
        };
        Some(view! {
            <div class=if live { "activity-badge live" } else { "activity-badge" } title=tip>
                <span class="dot"></span>
                <span class="mono">{text}</span>
            </div>
        })
    }
}

/// A clock that ticks once a second while the view is mounted.
pub(crate) fn ticking_clock() -> RwSignal<i64> {
    let now = RwSignal::new(clock());
    #[cfg(feature = "hydrate")]
    if let Ok(handle) = leptos::leptos_dom::helpers::set_interval_with_handle(
        move || now.set(clock()),
        std::time::Duration::from_secs(1),
    ) {
        on_cleanup(move || handle.clear());
    }
    now
}

pub(crate) fn clock() -> i64 {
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

/// When an item was last brought to the user for QC: the time of its newest
/// `Gated` history entry, in milliseconds since the epoch. Notes logged while
/// it waits do not move it.
pub(crate) fn brought_up_at(item: &WorkItem) -> Option<i64> {
    item.trail
        .iter()
        .rev()
        .find(|e| e.kind == kingdom_core::TrailKind::Gated)
        .and_then(|e| e.at)
        .map(|t| t.0)
}

/// What an item is doing this moment, in one line for its card, and whether
/// something is actually moving (so the card can pulse). `plan` is the item's
/// current run, if it has one; only its `working_on` and open tool call are
/// read, which every tab keeps current from the pulse socket.
pub(crate) fn now_doing(item: &WorkItem, plan: Option<&Plan>, now: i64) -> Option<(String, bool)> {
    if let Some(r) = &item.running {
        return Some((
            format!(
                "{}: {} \u{b7} {}",
                r.label,
                r.cmd,
                short_duration(r.elapsed_ms(now))
            ),
            true,
        ));
    }
    if let Some(w) = &item.waiting_on {
        let since = item
            .waiting_since
            .map(|t| format!(" \u{b7} {}", short_duration(now - t)))
            .unwrap_or_default();
        return Some((format!("Waiting on {w}{since}"), false));
    }
    match &item.state {
        ItemState::Waiting(_) => {
            let since = brought_up_at(item)
                .map(|t| format!(" \u{b7} {}", short_duration(now - t)))
                .unwrap_or_default();
            return Some((format!("Waiting on you{since}"), false));
        }
        ItemState::Queued => return Some(("Queued for a free slot".into(), false)),
        s if s.is_settled() => return None,
        _ => {}
    }
    let plan = plan?;
    let doing = plan.working_on.as_deref()?;
    let open = plan.transcript.iter().rev().find_map(|e| match e {
        Entry::Tool(t) if t.outcome.is_none() => t.at,
        _ => None,
    });
    match open {
        // A tool call is in flight: say how long it has been going.
        Some(t) if doing != "thinking" => Some((
            format!("{doing} \u{b7} {}", short_duration(now - t.0)),
            true,
        )),
        // Busy with no call open: the model is composing its next move.
        _ if doing == "thinking" => Some(("Waiting on the model".into(), true)),
        _ => Some((doing.to_string(), true)),
    }
}

/// One row of an item's history. Newest first.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ActivityRow {
    pub at: i64,
    pub what: String,
    pub result: String,
    pub live: bool,
    pub failed: bool,
    /// Who ran it, when not the item's own agent: a helper agent or the factory.
    pub by: Option<String>,
    /// The plan and tool call behind the row, so its output can be fetched.
    /// `None` for the factory's own commands.
    pub source: Option<(String, String)>,
}

/// Every action an item's runs took -- the agent's tool calls, its helpers'
/// and the factory's own commands -- merged into one list, newest first.
pub(crate) fn history(
    item: &WorkItem,
    runs: &[(&Plan, Option<String>)],
    now: i64,
) -> Vec<ActivityRow> {
    let mut rows: Vec<ActivityRow> = Vec::new();
    for (plan, by) in runs {
        for e in &plan.transcript {
            let Entry::Tool(t) = e else { continue };
            let at = t.at.map(|t| t.0).unwrap_or_default();
            let took = |end: i64| {
                if t.at.is_some() {
                    format!(" \u{b7} {}", short_duration(end - at))
                } else {
                    String::new()
                }
            };
            let (result, live, failed) = match &t.outcome {
                None => (format!("running{}", took(now)), true, false),
                Some(ToolOutcome::Refused { .. }) => ("refused".to_string(), false, true),
                Some(ToolOutcome::Done { .. }) => (
                    format!(
                        "done{}",
                        t.settled_at.map(|s| took(s.0)).unwrap_or_default()
                    ),
                    false,
                    false,
                ),
            };
            rows.push(ActivityRow {
                at,
                what: kingdom_core::describe_action(&t.tool, &t.input),
                result,
                live,
                failed,
                by: by.clone(),
                source: Some((plan.id.to_string(), t.id.clone())),
            });
        }
    }
    let commands = item
        .commands
        .iter()
        .map(|r| (r, false))
        .chain(item.running.iter().map(|r| (r, true)));
    for (r, live) in commands {
        let result = match (live, r.exit) {
            (true, _) => "running".to_string(),
            (_, Some(0)) => "passed".to_string(),
            (_, Some(c)) => format!("exit {c}"),
            (_, None) => "did not finish".to_string(),
        };
        rows.push(ActivityRow {
            at: r.started,
            what: format!("{}: {}", r.label, r.cmd),
            result: format!("{result} \u{b7} {}", short_duration(r.elapsed_ms(now))),
            failed: !live && r.exit != Some(0),
            live,
            by: Some("factory".into()),
            source: None,
        });
    }
    rows.sort_by_key(|r| std::cmp::Reverse(r.at));
    rows
}

/// What a card's line tag reads: the line's name, and the pull request's
/// number when the item is about one -- "PR review · #18".
fn tag_label(item: &WorkItem) -> String {
    let pr = [&item.external, &item.fixes]
        .into_iter()
        .flatten()
        .find(|e| e.key.starts_with("pr:"));
    match pr {
        Some(pr) => format!("{} · #{}", item.line.name, pr.number),
        None => item.line.name.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Pipeline, WorkItemId};

    #[test]
    fn the_card_says_what_runs_what_it_waits_on_or_what_the_agent_does() {
        let mut i = item();
        i.state = ItemState::Running;
        i.command_started(kingdom_core::CommandRun::new("tests", "cargo test", 0));
        assert_eq!(
            now_doing(&i, None, 42_000),
            Some(("tests: cargo test \u{b7} 42s".into(), true))
        );
        i.command_finished(5_000, Some(101));
        i.waiting_on = Some("merge queue, held by WO-2".into());
        i.waiting_since = Some(70_000);
        assert_eq!(
            now_doing(&i, None, 145_000).unwrap().0,
            "Waiting on merge queue, held by WO-2 \u{b7} 1m 15s"
        );
        i.waiting_on = None;

        let mut plan = plan();
        plan.working_on = Some("thinking".into());
        assert_eq!(
            now_doing(&i, Some(&plan), 0),
            Some(("Waiting on the model".into(), true))
        );
        let mut call =
            kingdom_core::ToolCall::started("c1", "bash", serde_json::json!({"cmd": "ls"}));
        call.at = Some(kingdom_core::Timestamp(10_000));
        plan.transcript.push(Entry::Tool(call));
        plan.working_on = Some("bash: ls".into());
        assert_eq!(
            now_doing(&i, Some(&plan), 13_000).unwrap().0,
            "bash: ls \u{b7} 3s"
        );

        i.state = ItemState::Queued;
        assert!(!now_doing(&i, Some(&plan), 0).unwrap().1);
    }

    #[test]
    fn history_merges_tool_calls_helpers_and_commands_newest_first() {
        let mut i = item();
        i.command_started(kingdom_core::CommandRun::new("tests", "cargo test", 1_000));
        i.command_finished(5_000, Some(101));
        let mut run = plan();
        let mut done =
            kingdom_core::ToolCall::started("a", "read_file", serde_json::json!({"path": "x.rs"}));
        done.at = Some(kingdom_core::Timestamp(0));
        done.outcome = Some(ToolOutcome::done("ok"));
        done.settled_at = Some(kingdom_core::Timestamp(2_000));
        run.transcript.push(Entry::Tool(done));
        let mut helper = plan();
        let mut open =
            kingdom_core::ToolCall::started("b", "bash", serde_json::json!({"cmd": "cargo build"}));
        open.at = Some(kingdom_core::Timestamp(9_000));
        helper.transcript.push(Entry::Tool(open));
        let rows = history(
            &i,
            &[(&run, None), (&helper, Some("helper".into()))],
            12_000,
        );
        let seen: Vec<_> = rows
            .iter()
            .map(|r| (r.what.as_str(), r.result.as_str(), r.live, r.failed))
            .collect();
        assert_eq!(
            seen,
            vec![
                ("bash: cargo build", "running \u{b7} 3s", true, false),
                ("tests: cargo test", "exit 101 \u{b7} 4s", false, true),
                ("read_file: x.rs", "done \u{b7} 2s", false, false),
            ]
        );
        assert_eq!(rows[0].by.as_deref(), Some("helper"));
        // Tool rows name their call so its output can be opened; the
        // factory's own commands do not.
        assert_eq!(rows[0].source, Some((helper.id.to_string(), "b".into())));
        assert_eq!(rows[1].source, None);
        assert_eq!(short_duration(3_720_000), "1h 2m");
    }

    fn plan() -> Plan {
        Plan::opened(
            kingdom_core::PlanId::new("p"),
            CityId::new("web"),
            "do it",
            &kingdom_core::ModelChoice::new("mock", None),
            kingdom_core::Workspace::in_place("/tmp/web"),
            kingdom_core::Isolation::Shared,
        )
    }

    #[test]
    fn an_item_waiting_on_you_says_since_when() {
        let mut i = item();
        i.trail.clear();
        i.state = ItemState::Waiting(Default::default());
        assert_eq!(now_doing(&i, None, 90_000).unwrap().0, "Waiting on you");
        i.log(
            Some(kingdom_core::Timestamp(20_000)),
            kingdom_core::TrailKind::Gated,
            "ready",
        );
        assert_eq!(
            now_doing(&i, None, 90_000).unwrap().0,
            "Waiting on you \u{b7} 1m 10s"
        );
        i.log(
            Some(kingdom_core::Timestamp(80_000)),
            kingdom_core::TrailKind::Note,
            "a note while it waits",
        );
        assert_eq!(
            now_doing(&i, None, 90_000).unwrap().0,
            "Waiting on you \u{b7} 1m 10s"
        );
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

    #[test]
    fn a_tag_names_the_pull_request_it_is_about() {
        use kingdom_core::intake::External;
        let ext = |key: &str, number| External {
            key: key.into(),
            number,
            url: String::new(),
        };
        let mut i = item();
        let name = i.line.name.clone();
        assert_eq!(tag_label(&i), name);
        i.external = Some(ext("issue:o/r#7", 7));
        assert_eq!(tag_label(&i), name);
        i.external = Some(ext("pr:o/r#18", 18));
        assert_eq!(tag_label(&i), format!("{name} · #18"));
        i.external = None;
        i.fixes = Some(ext("pr:o/r#40", 40));
        assert_eq!(tag_label(&i), format!("{name} · #40"));
    }
}
