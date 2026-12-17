//! Where the factory's decisions, tokens, time and tool calls went, broken
//! down by stage, project, model and line, with the orders behind each row.
//!
//! Pure like [`crate::metrics`]: items and tool calls in, figures out. The
//! server gathers [`ToolUse`]s from each item's conversation, because a
//! work item does not keep its tool calls itself.

use crate::metrics::{build_model, DAY_MS};
use crate::pipeline::StageKind;
use crate::work::{ItemState, QcVerdict, TrailKind, Verdict, WatchOutcome, WorkItem};
use crate::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How many orders a row names as what contributed to it.
pub const CONTRIBUTORS: usize = 5;

/// Bytes of a tool's result per token it costs the next request, roughly.
pub const BYTES_PER_TOKEN: u64 = 4;

/// One tool call an item's run made.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolUse {
    pub item: String,
    pub tool: String,
    /// The model of the run that made it.
    pub model: String,
    pub at: Option<Timestamp>,
    /// How long it took, where both ends were written down.
    pub ms: Option<i64>,
    pub refused: bool,
    /// Cut off by a server restart or a halt rather than refused by the tool.
    /// Such a call is not `refused`.
    #[serde(default)]
    pub interrupted: bool,
    /// Size of what came back: what the model must read next.
    pub result_bytes: u64,
}

/// Which slice to measure. `None` means all.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Filter {
    /// One project, or several joined by commas.
    pub project: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Insights {
    pub days: i64,
    /// Every project and model seen, for the filters.
    pub projects: Vec<String>,
    pub models: Vec<String>,
    /// Orders whose decisions, time and stops are measured: under a model
    /// filter, those that model mostly worked on.
    pub items: usize,
    /// Orders whose tokens and actions are measured: under a model filter,
    /// every order that model spent anything on. Equal to `items` otherwise.
    pub touched: usize,
    pub tokens: u64,
    pub usd: Option<f64>,
    /// Verdicts on proposals (a QC gate straight after a Spec stage).
    pub design: Decisions,
    /// Verdicts on finished work at QC.
    pub ship: Decisions,
    pub spend: Breakdown,
    pub time: Breakdown,
    pub tools: Vec<ToolRow>,
    /// Why the line stopped, most frequent first.
    pub stops: Vec<Row>,
}

/// One measured row: a stage, a project, an outcome.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Row {
    pub key: String,
    pub label: String,
    /// Tokens, milliseconds or a count, as the table measures.
    pub value: f64,
    /// Of the table's total.
    pub share: f64,
    /// Orders behind it.
    pub count: usize,
    pub usd: Option<f64>,
    pub contributors: Vec<Contributor>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Contributor {
    pub id: String,
    pub title: String,
    pub project: String,
    pub value: f64,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Decisions {
    /// Verdicts given.
    pub verdicts: usize,
    /// Orders judged.
    pub items: usize,
    /// Of those, accepted on their first verdict.
    pub first_time: usize,
    /// Verdicts per order, on average.
    pub rounds: Option<f64>,
    /// Each kind of verdict, as a share of all given.
    pub outcomes: Vec<Row>,
    /// How the judged orders ended up.
    pub ended: Vec<Row>,
    /// The outcomes again, one table per project and per model.
    pub by_project: Vec<Split>,
    pub by_model: Vec<Split>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Split {
    pub name: String,
    pub total: usize,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Breakdown {
    pub by_stage: Vec<Row>,
    pub by_project: Vec<Row>,
    pub by_model: Vec<Row>,
    pub by_line: Vec<Row>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ToolRow {
    pub tool: String,
    pub calls: usize,
    pub refused: usize,
    /// Calls cut off by a restart or a halt: not the tool's failure.
    #[serde(default)]
    pub interrupted: usize,
    /// Total time over the calls that were timed.
    pub ms: i64,
    pub avg_ms: Option<i64>,
    /// Estimated from result size: what reading the results costs.
    pub est_tokens: u64,
    pub items: usize,
    pub by_project: Vec<(String, usize)>,
    pub by_model: Vec<(String, usize)>,
    pub contributors: Vec<Contributor>,
}

/// The model an item mostly spent on: its costliest, else its build model.
pub fn item_model(item: &WorkItem) -> String {
    let mut by: BTreeMap<&str, u64> = BTreeMap::new();
    for e in &item.spend {
        *by.entry(e.model.as_str()).or_default() += e.cost.tokens();
    }
    by.into_iter()
        .max_by_key(|(_, t)| *t)
        .map(|(m, _)| m.to_string())
        .unwrap_or_else(|| build_model(item))
}

/// Whether a verdict was given on a proposal rather than finished work.
pub fn is_design(item: &WorkItem, v: &QcVerdict) -> bool {
    if let Some(d) = v.design {
        return d;
    }
    if let Some(stage) = v.stage {
        return item.line.spec_before_gate(stage).is_some();
    }
    // Recorded before the gate was: the trail entry written with it says.
    item.trail.iter().any(|t| {
        t.kind == TrailKind::Verdict
            && t.at == v.at
            && (t.note.starts_with("Proposal approved") || t.note.starts_with("Changes requested"))
    })
}

fn active_at(item: &WorkItem) -> Option<i64> {
    item.finished()
        .or(item.updated_at)
        .or(item.created_at)
        .map(|t| t.0)
}

/// Measures the items active within `days` of `now`, narrowed by `filter`.
pub fn compute(
    items: &[WorkItem],
    tools: &[ToolUse],
    now: Timestamp,
    days: i64,
    filter: &Filter,
) -> Insights {
    compute_between(
        items,
        tools,
        Timestamp(now.0 - days * DAY_MS),
        now,
        days,
        filter,
    )
}

/// Measures the items active between `start` and `now`, both inclusive.
pub fn compute_between(
    items: &[WorkItem],
    tools: &[ToolUse],
    start: Timestamp,
    now: Timestamp,
    days: i64,
    filter: &Filter,
) -> Insights {
    let from = start.0;
    let mut projects: Vec<String> = items.iter().map(|i| i.project.to_string()).collect();
    projects.sort();
    projects.dedup();
    let mut models: Vec<String> = items.iter().map(item_model).collect();
    models.extend(
        items
            .iter()
            .flat_map(|i| i.spend.iter().map(|e| e.model.clone())),
    );
    models.sort();
    models.dedup();

    let chosen = crate::ProjectFilter::from_query(filter.project.as_deref().unwrap_or(""));
    // Orders in the window and project. Spend and actions are counted
    // per model call, so under a model filter they take that model's share
    // of every order that used it; decisions, time and stops belong to a
    // whole order, so they count only orders that model mostly worked on.
    let in_scope: Vec<&WorkItem> = items
        .iter()
        .filter(|i| active_at(i).is_some_and(|t| t >= from && t <= now.0))
        .filter(|i| chosen.includes(&i.project))
        .collect();
    let touched: Vec<&WorkItem> = in_scope
        .iter()
        .copied()
        .filter(|i| {
            filter
                .model
                .as_deref()
                .is_none_or(|m| item_model(i) == m || i.spend.iter().any(|e| e.model == m))
        })
        .collect();
    let mine: Vec<&WorkItem> = in_scope
        .iter()
        .copied()
        .filter(|i| filter.model.as_deref().is_none_or(|m| item_model(i) == m))
        .collect();
    let ids: Vec<&str> = touched.iter().map(|i| i.id.as_str()).collect();
    let tools: Vec<&ToolUse> = tools
        .iter()
        .filter(|t| ids.contains(&t.item.as_str()))
        .filter(|t| filter.model.as_deref().is_none_or(|m| t.model == m))
        .filter(|t| t.at.is_none_or(|a| a.0 >= from && a.0 <= now.0))
        .collect();

    let spend = spend(&touched, filter.model.as_deref());
    let tokens = spend.by_project.iter().map(|r| r.value as u64).sum();
    let usd = sum(spend.by_project.iter().map(|r| r.usd));
    Insights {
        days,
        projects,
        models,
        items: mine.len(),
        touched: touched.len(),
        tokens,
        usd,
        design: decisions(&mine, from, now, true),
        ship: decisions(&mine, from, now, false),
        spend,
        time: time(&mine),
        tools: tool_rows(&touched, &tools),
        stops: stops(&mine, from, now),
    }
}

fn sum(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    values.fold(None, |acc, v| match (acc, v) {
        (a, None) => a,
        (a, Some(v)) => Some(a.unwrap_or(0.0) + v),
    })
}

/// One row being tallied: its label, value, dollars, and who contributed.
type Tallied = (
    String,
    f64,
    Option<f64>,
    BTreeMap<String, (f64, String, String)>,
);

/// Accumulates values per key, remembering who contributed.
#[derive(Default)]
struct Tally {
    rows: BTreeMap<String, Tallied>,
}

impl Tally {
    fn add(&mut self, key: &str, label: &str, item: &WorkItem, value: f64, usd: Option<f64>) {
        let row = self
            .rows
            .entry(key.to_string())
            .or_insert_with(|| (label.to_string(), 0.0, None, BTreeMap::new()));
        row.1 += value;
        if let Some(u) = usd {
            row.2 = Some(row.2.unwrap_or(0.0) + u);
        }
        let c = row
            .3
            .entry(item.id.to_string())
            .or_insert_with(|| (0.0, item.title.clone(), item.project.to_string()));
        c.0 += value;
    }

    /// Rows largest first. `order` keeps a fixed order instead, by key.
    fn rows(self, order: Option<&[&str]>) -> Vec<Row> {
        let total: f64 = self.rows.values().map(|r| r.1).sum();
        let mut rows: Vec<Row> = self
            .rows
            .into_iter()
            .map(|(key, (label, value, usd, who))| {
                let count = who.len();
                let mut contributors: Vec<Contributor> = who
                    .into_iter()
                    .map(|(id, (value, title, project))| Contributor {
                        id,
                        title,
                        project,
                        value,
                    })
                    .collect();
                contributors.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.id.cmp(&b.id)));
                contributors.truncate(CONTRIBUTORS);
                Row {
                    key,
                    label,
                    value,
                    share: if total > 0.0 { value / total } else { 0.0 },
                    count,
                    usd,
                    contributors,
                }
            })
            .collect();
        match order {
            Some(order) => rows.sort_by_key(|r| {
                order
                    .iter()
                    .position(|k| *k == r.key)
                    .unwrap_or(order.len())
            }),
            None => rows.sort_by(|a, b| b.value.total_cmp(&a.value).then(a.key.cmp(&b.key))),
        }
        rows
    }
}

const DESIGN_ORDER: [&str; 4] = ["accepted", "changes", "scrapped", "other"];
const SHIP_ORDER: [&str; 6] = ["accepted", "rework", "fix", "closed", "scrapped", "other"];
const ENDED_ORDER: [&str; 6] = [
    "verified", "watching", "escaped", "done", "scrapped", "floor",
];

fn outcome_of(v: &Verdict, design: bool) -> (&'static str, &'static str) {
    match (v, design) {
        (Verdict::Accept, true) => ("accepted", "Approved"),
        (Verdict::Rework { .. }, true) => ("changes", "Changes requested, with comments"),
        (Verdict::Accept, false) => ("accepted", "Accepted"),
        (Verdict::Rework { .. }, false) => ("rework", "Sent back, with comments"),
        (Verdict::Reroute { .. }, _) => ("fix", "Turned into a fix"),
        (Verdict::Close { .. }, _) => ("closed", "Closed without shipping"),
        (Verdict::Scrap { .. }, _) => ("scrapped", "Scrapped"),
        (Verdict::Split, _) => ("other", "Other"),
    }
}

fn ended(item: &WorkItem) -> (&'static str, &'static str) {
    match (&item.state, &item.outcome) {
        (ItemState::Shipped { .. }, Some(WatchOutcome::Verified { .. })) => {
            ("verified", "Shipped and verified")
        }
        (ItemState::Shipped { .. }, Some(WatchOutcome::Escaped { .. })) => {
            ("escaped", "Shipped, then escaped")
        }
        (ItemState::Shipped { .. }, _) => ("watching", "Shipped, still watched"),
        (ItemState::Done { .. }, _) => ("done", "Done without shipping"),
        (ItemState::Scrapped { .. }, _) => ("scrapped", "Scrapped"),
        _ => ("floor", "Still on the floor"),
    }
}

fn decisions(items: &[&WorkItem], from: i64, now: Timestamp, design: bool) -> Decisions {
    let order: &[&str] = if design { &DESIGN_ORDER } else { &SHIP_ORDER };
    let mut out = Decisions::default();
    let mut all = Tally::default();
    let mut ends = Tally::default();
    let mut per_project: BTreeMap<String, Tally> = BTreeMap::new();
    let mut per_model: BTreeMap<String, Tally> = BTreeMap::new();
    for item in items {
        let judged: Vec<&QcVerdict> = item
            .verdicts
            .iter()
            .filter(|v| is_design(item, v) == design)
            .filter(|v| v.at.is_none_or(|t| t.0 >= from && t.0 <= now.0))
            .collect();
        if judged.is_empty() {
            continue;
        }
        out.items += 1;
        out.verdicts += judged.len();
        if judged[0].verdict == Verdict::Accept {
            out.first_time += 1;
        }
        let model = item_model(item);
        for v in &judged {
            let (key, label) = outcome_of(&v.verdict, design);
            all.add(key, label, item, 1.0, None);
            per_project
                .entry(item.project.to_string())
                .or_default()
                .add(key, label, item, 1.0, None);
            per_model
                .entry(model.clone())
                .or_default()
                .add(key, label, item, 1.0, None);
        }
        let (key, label) = ended(item);
        ends.add(key, label, item, 1.0, None);
    }
    out.rounds = (out.items > 0).then(|| out.verdicts as f64 / out.items as f64);
    out.outcomes = all.rows(Some(order));
    out.ended = ends.rows(Some(&ENDED_ORDER));
    let split = |m: BTreeMap<String, Tally>| -> Vec<Split> {
        let mut v: Vec<Split> = m
            .into_iter()
            .map(|(name, t)| {
                let rows = t.rows(Some(order));
                Split {
                    name,
                    total: rows.iter().map(|r| r.value as usize).sum(),
                    rows,
                }
            })
            .collect();
        v.sort_by(|a, b| b.total.cmp(&a.total).then(a.name.cmp(&b.name)));
        v
    };
    out.by_project = split(per_project);
    out.by_model = split(per_model);
    out
}

fn stage_order() -> Vec<&'static str> {
    let mut keys: Vec<&str> = vec!["queued"];
    keys.extend(StageKind::ALL.iter().map(|k| k.key()));
    keys.extend(["you", "stopped", "unattributed"]);
    keys
}

/// One slice of an item's spend: stage key and label, model, tokens, dollars.
type Part = (String, String, String, u64, Option<f64>);

/// Tokens and dollars by stage, project, model and line. Spend recorded
/// before it was split by stage shows as unattributed.
fn spend(items: &[&WorkItem], model: Option<&str>) -> Breakdown {
    let (mut stage, mut project, mut by_model, mut line) = (
        Tally::default(),
        Tally::default(),
        Tally::default(),
        Tally::default(),
    );
    for item in items {
        let mut parts: Vec<Part> = item
            .spend
            .iter()
            .filter(|e| model.is_none_or(|m| e.model == m))
            .map(|e| {
                (
                    e.kind.key().to_string(),
                    e.kind.label().to_string(),
                    e.model.clone(),
                    e.cost.tokens(),
                    e.cost.usd,
                )
            })
            .collect();
        let split: u64 = item.spend.iter().map(|e| e.cost.tokens()).sum();
        let rest = item.cost.tokens().saturating_sub(split);
        if rest > 0 && model.is_none_or(|m| item_model(item) == m) {
            let usd_rest = item
                .cost
                .usd
                .map(|u| u - item.spend.iter().filter_map(|e| e.cost.usd).sum::<f64>());
            parts.push((
                "unattributed".into(),
                "Not split by stage".into(),
                item_model(item),
                rest,
                usd_rest.filter(|u| *u > 0.0),
            ));
        }
        for (key, label, m, tokens, usd) in parts {
            let t = tokens as f64;
            stage.add(&key, &label, item, t, usd);
            project.add(item.project.as_str(), item.project.as_str(), item, t, usd);
            by_model.add(&m, &m, item, t, usd);
            line.add(&item.line.id, &item.line.name, item, t, usd);
        }
    }
    let order = stage_order();
    Breakdown {
        by_stage: stage.rows(Some(&order)),
        by_project: project.rows(None),
        by_model: by_model.rows(None),
        by_line: line.rows(None),
    }
}

/// Each phase of an item's life and how long it lasted, from its trail.
pub fn phases(item: &WorkItem) -> Vec<(&'static str, &'static str, i64)> {
    let mut out = Vec::new();
    let mut phase: (&str, &str) = ("queued", "Queued");
    let mut since = item.created_at.map(|t| t.0);
    for entry in &item.trail {
        let Some(at) = entry.at.map(|t| t.0) else {
            continue;
        };
        if let Some(start) = since {
            let ms = (at - start).max(0);
            if ms > 0 {
                out.push((phase.0, phase.1, ms));
            }
        }
        since = Some(at);
        phase = match entry.kind {
            TrailKind::Dispatched => {
                let kind = item
                    .line
                    .stages
                    .get(entry.stage)
                    .map(|s| s.kind)
                    .unwrap_or(StageKind::Build);
                (kind.key(), kind.label())
            }
            TrailKind::Gated => ("you", "Waiting on you"),
            TrailKind::Stopped => ("stopped", "Stopped"),
            TrailKind::Shipped | TrailKind::Scrapped => break,
            TrailKind::Note | TrailKind::Guarded => phase,
            _ => ("queued", "Queued"),
        };
    }
    out
}

fn time(items: &[&WorkItem]) -> Breakdown {
    let (mut stage, mut project, mut model, mut line) = (
        Tally::default(),
        Tally::default(),
        Tally::default(),
        Tally::default(),
    );
    for item in items {
        let m = item_model(item);
        for (key, label, ms) in phases(item) {
            let v = ms as f64;
            stage.add(key, label, item, v, None);
            project.add(item.project.as_str(), item.project.as_str(), item, v, None);
            model.add(&m, &m, item, v, None);
            line.add(&item.line.id, &item.line.name, item, v, None);
        }
    }
    let order = stage_order();
    Breakdown {
        by_stage: stage.rows(Some(&order)),
        by_project: project.rows(None),
        by_model: model.rows(None),
        by_line: line.rows(None),
    }
}

fn tool_rows(items: &[&WorkItem], tools: &[&ToolUse]) -> Vec<ToolRow> {
    let by_id: BTreeMap<&str, &WorkItem> = items.iter().map(|i| (i.id.as_str(), *i)).collect();
    let mut groups: BTreeMap<&str, Vec<&ToolUse>> = BTreeMap::new();
    for t in tools {
        groups.entry(t.tool.as_str()).or_default().push(t);
    }
    let count = |pairs: BTreeMap<String, usize>| {
        let mut v: Vec<(String, usize)> = pairs.into_iter().collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        v
    };
    let mut rows: Vec<ToolRow> = groups
        .into_iter()
        .map(|(tool, calls)| {
            let timed: Vec<i64> = calls.iter().filter_map(|c| c.ms).collect();
            let ms: i64 = timed.iter().sum();
            let mut projects: BTreeMap<String, usize> = BTreeMap::new();
            let mut models: BTreeMap<String, usize> = BTreeMap::new();
            let mut who = Tally::default();
            for c in &calls {
                *models.entry(c.model.clone()).or_default() += 1;
                if let Some(item) = by_id.get(c.item.as_str()) {
                    *projects.entry(item.project.to_string()).or_default() += 1;
                    who.add("calls", "calls", item, 1.0, None);
                }
            }
            let row = who.rows(None).into_iter().next();
            ToolRow {
                tool: tool.to_string(),
                calls: calls.len(),
                refused: calls.iter().filter(|c| c.refused).count(),
                interrupted: calls.iter().filter(|c| c.interrupted).count(),
                ms,
                avg_ms: (!timed.is_empty()).then(|| ms / timed.len() as i64),
                est_tokens: calls.iter().map(|c| c.result_bytes).sum::<u64>() / BYTES_PER_TOKEN,
                items: row.as_ref().map(|r| r.count).unwrap_or(0),
                by_project: count(projects),
                by_model: count(models),
                contributors: row.map(|r| r.contributors).unwrap_or_default(),
            }
        })
        .collect();
    rows.sort_by(|a, b| b.calls.cmp(&a.calls).then(a.tool.cmp(&b.tool)));
    rows
}

fn stops(items: &[&WorkItem], from: i64, now: Timestamp) -> Vec<Row> {
    let mut t = Tally::default();
    for item in items {
        for e in &item.trail {
            if e.kind != TrailKind::Stopped || e.at.is_some_and(|a| a.0 < from || a.0 > now.0) {
                continue;
            }
            match e.stop {
                Some(k) => t.add(k.key(), k.label(), item, 1.0, None),
                None => t.add("unknown", "Unrecorded", item, 1.0, None),
            }
        }
    }
    t.rows(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Pipeline;
    use crate::work::{TrailEntry, WorkItemId};
    use crate::CityId;

    const NOW: Timestamp = Timestamp(10 * DAY_MS);

    fn item(n: u64, project: &str, line: Pipeline) -> WorkItem {
        let mut i = WorkItem::new(
            WorkItemId::numbered(n),
            CityId::new(project),
            "Do it",
            line,
            Some(Timestamp(NOW.0 - DAY_MS)),
        );
        i.updated_at = Some(Timestamp(NOW.0 - 1000));
        i
    }

    fn verdict(v: Verdict, stage: Option<usize>, design: Option<bool>) -> QcVerdict {
        QcVerdict {
            at: Some(Timestamp(NOW.0 - 2000)),
            verdict: v,
            stage,
            design,
        }
    }

    fn rework() -> Verdict {
        Verdict::Rework {
            note: "tidy".into(),
        }
    }

    #[test]
    fn design_and_ship_verdicts_are_counted_apart() {
        let mut a = item(1, "web", Pipeline::feature());
        a.verdicts = vec![
            verdict(rework(), None, Some(true)),
            verdict(Verdict::Accept, None, Some(true)),
            verdict(Verdict::Accept, None, Some(false)),
        ];
        let mut b = item(2, "api", Pipeline::feature());
        b.verdicts = vec![
            verdict(Verdict::Accept, None, Some(true)),
            verdict(
                Verdict::Scrap {
                    reason: "no".into(),
                },
                None,
                Some(false),
            ),
        ];
        b.state = ItemState::Scrapped {
            reason: "no".into(),
        };
        let m = compute(&[a, b], &[], NOW, 30, &Filter::default());
        assert_eq!(m.design.verdicts, 3);
        assert_eq!(m.design.items, 2);
        assert_eq!(m.design.first_time, 1);
        let changes = m
            .design
            .outcomes
            .iter()
            .find(|r| r.key == "changes")
            .unwrap();
        assert!((changes.share - 1.0 / 3.0).abs() < 1e-9);
        assert_eq!(changes.contributors[0].id, "WO-1");
        assert_eq!(m.ship.verdicts, 2);
        let keys: Vec<&str> = m.ship.ended.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["scrapped", "floor"]);
        assert_eq!(m.ship.by_project.len(), 2);
    }

    #[test]
    fn a_legacy_verdict_is_classified_from_its_gate_or_its_trail() {
        let line = Pipeline::feature();
        let gate = (1..line.stages.len())
            .find(|g| line.spec_before_gate(*g).is_some())
            .expect("the feature line gates its proposal");
        let mut i = item(1, "web", line);
        assert!(is_design(&i, &verdict(Verdict::Accept, Some(gate), None)));
        let old = verdict(Verdict::Accept, None, None);
        assert!(!is_design(&i, &old));
        i.trail.push(TrailEntry {
            at: old.at,
            stage: gate,
            kind: TrailKind::Verdict,
            note: "Proposal approved.".into(),
            stop: None,
        });
        assert!(is_design(&i, &old));
    }

    #[test]
    fn spend_splits_by_stage_and_model_and_filters() {
        let mut a = item(1, "web", Pipeline::bug_fix());
        a.note_usage("gpt-x", 100, 10);
        a.stage = 1;
        a.note_usage("gpt-x", 50, 0);
        a.note_usage("claude-y", 5, 5);
        // Spent before the split was recorded.
        a.cost.tokens_in += 40;
        let mut b = item(2, "api", Pipeline::bug_fix());
        b.note_usage("claude-y", 1000, 0);
        let items = [a, b];
        let all = compute(&items, &[], NOW, 30, &Filter::default());
        assert_eq!(all.tokens, 1210);
        assert_eq!(all.spend.by_project[0].label, "api");
        assert_eq!(all.spend.by_model[0].key, "claude-y");
        assert!(all
            .spend
            .by_stage
            .iter()
            .any(|r| r.key == "unattributed" && r.value == 40.0));
        let gpt = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                model: Some("gpt-x".into()),
                ..Filter::default()
            },
        );
        assert_eq!(gpt.items, 1);
        assert_eq!(gpt.tokens, 200);
        // An order mostly on claude spent a little on gpt-x: its gpt-x
        // tokens count, but its verdicts and time are claude's.
        let mut c = item(3, "web", Pipeline::bug_fix());
        c.note_usage("claude-y", 900, 0);
        c.note_usage("gpt-x", 7, 0);
        c.verdicts.push(verdict(Verdict::Accept, None, Some(false)));
        let items = [items[0].clone(), items[1].clone(), c];
        let gpt = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                model: Some("gpt-x".into()),
                ..Filter::default()
            },
        );
        assert_eq!(gpt.tokens, 207);
        assert_eq!(gpt.items, 1, "the claude order is not counted as gpt-x's");
        assert_eq!(gpt.touched, 2, "but its gpt-x spend is");
        assert_eq!(gpt.ship.verdicts, 0);
        let claude = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                model: Some("claude-y".into()),
                ..Filter::default()
            },
        );
        assert_eq!(claude.ship.verdicts, 1);
        let web = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                project: Some("web".into()),
                ..Filter::default()
            },
        );
        assert_eq!(web.spend.by_project.len(), 1);
        let both = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                project: Some("web,api".into()),
                ..Filter::default()
            },
        );
        let every = compute(&items, &[], NOW, 30, &Filter::default());
        assert_eq!(both.tokens, every.tokens, "web and api are every project");
        assert_eq!(both.spend.by_project.len(), 2);
        let none = compute(
            &items,
            &[],
            NOW,
            30,
            &Filter {
                project: Some("docs,ops".into()),
                ..Filter::default()
            },
        );
        assert_eq!(none.tokens, 0);
    }

    #[test]
    fn time_goes_to_the_stage_that_was_working() {
        let mut i = item(1, "web", Pipeline::bug_fix());
        let start = i.created_at.unwrap().0;
        let at = |h: i64, stage, kind| TrailEntry {
            at: Some(Timestamp(start + h * 3_600_000)),
            stage,
            kind,
            note: String::new(),
            stop: None,
        };
        i.trail = vec![
            at(1, 0, TrailKind::Dispatched),
            at(4, 0, TrailKind::Gated),
            at(6, 0, TrailKind::Shipped),
        ];
        let m = compute(&[i], &[], NOW, 30, &Filter::default());
        let get = |k: &str| m.time.by_stage.iter().find(|r| r.key == k).map(|r| r.value);
        assert_eq!(get("queued"), Some(3_600_000.0));
        assert_eq!(get("you"), Some(7_200_000.0));
        assert_eq!(
            m.time.by_stage.iter().map(|r| r.value).sum::<f64>(),
            6.0 * 3_600_000.0
        );
    }

    #[test]
    fn tools_are_ranked_by_use_with_their_cost() {
        let i = item(1, "web", Pipeline::bug_fix());
        let call = |tool: &str, ms, bytes, refused| ToolUse {
            item: "WO-1".into(),
            tool: tool.into(),
            model: "gpt-x".into(),
            at: None,
            ms,
            refused,
            interrupted: false,
            result_bytes: bytes,
        };
        let tools = [
            call("bash", Some(1000), 400, false),
            call("bash", Some(3000), 400, true),
            call("read_file", None, 4000, false),
            ToolUse {
                interrupted: true,
                ..call("bash", None, 0, false)
            },
            ToolUse {
                item: "WO-9".into(),
                ..call("bash", None, 0, false)
            },
        ];
        let m = compute(&[i], &tools, NOW, 30, &Filter::default());
        assert_eq!(m.tools[0].tool, "bash");
        assert_eq!(
            m.tools[0].calls, 3,
            "a call from an unmeasured order is left out"
        );
        assert_eq!(m.tools[0].refused, 1);
        assert_eq!(m.tools[0].interrupted, 1, "a cut-off call is not a refusal");
        assert_eq!(m.tools[0].avg_ms, Some(2000));
        assert_eq!(m.tools[0].est_tokens, 200);
        assert_eq!(m.tools[1].est_tokens, 1000);
        assert_eq!(m.tools[0].by_project, vec![("web".to_string(), 3)]);

        let late = ToolUse {
            at: Some(Timestamp(NOW.0 + 1)),
            ..call("grep", None, 0, false)
        };
        let i = item(1, "web", Pipeline::bug_fix());
        let m = compute_between(&[i], &[late], Timestamp(0), NOW, 30, &Filter::default());
        assert!(m.tools.is_empty(), "a call after the range is left out");
    }
}
