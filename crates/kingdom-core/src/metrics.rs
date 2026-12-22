//! What the factory has done, measured (SPEC §11).
//!
//! Order metrics come from the items themselves -- their trails,
//! verdicts, costs and outcomes -- so a number on the metrics screen can
//! always be traced to the orders behind it. [`compute`] is pure: items and a
//! time in, figures out.
//!
//! First-pass yield is drawn as a p-chart: each day's share of reviewed items
//! accepted the first time, against a centre line and 3σ limits from the 60
//! days before it. A day outside its limits is flagged, with the likely cause
//! when the data shows one (the build model changed).

use crate::intake::{IntakeAction, Request};
use crate::pipeline::StageKind;
use crate::work::{ItemState, TrailKind, Verdict, WatchOutcome, WorkItem};
use crate::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// How many days before a chart day its limits are drawn from.
pub const BASELINE_DAYS: i64 = 60;

/// Shown for an item that recorded no build model call and whose line names
/// no model: older items, from before spend was kept per stage.
pub const UNRECORDED_MODEL: &str = "unrecorded";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Metrics {
    /// The span measured, in days back from `now`.
    pub days: i64,
    pub flow: Flow,
    #[serde(default)]
    pub triage: TriageMetrics,
    pub quality: Quality,
    pub cost: Spend,
    /// Where an average finished item's time went.
    pub stream: Vec<StreamStep>,
    pub lines: Vec<LineRow>,
    pub models: Vec<ModelRow>,
    /// Every model that did work, on any line and in any subagent.
    #[serde(default)]
    pub model_usage: Vec<ModelUsage>,
    /// First-pass yield, one point per day.
    pub chart: Vec<ChartDay>,
}

/// Decisions in the selected period, including requests with no work order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TriageMetrics {
    pub actions: BTreeMap<IntakeAction, usize>,
    pub as_suggested: usize,
    pub adjusted: usize,
    pub risk_changed: usize,
    pub size_changed: usize,
    pub line_changed: usize,
    pub fallback_dispatches: usize,
}

pub fn triage_between(
    requests: &[Request],
    project: &crate::ProjectFilter,
    start: Timestamp,
    end: Timestamp,
) -> TriageMetrics {
    let mut counts = TriageMetrics::default();
    for decision in requests
        .iter()
        .filter(|r| project.includes(&r.project))
        .flat_map(|r| &r.decisions)
        .filter(|d| d.at.is_some_and(|at| (start..=end).contains(&at)))
    {
        *counts.actions.entry(decision.action).or_default() += 1;
        // Compare the user's final choices, never a policy-adjusted risk.
        if let (Some(before), Some(after)) = (&decision.suggested, &decision.submitted) {
            counts.fallback_dispatches +=
                usize::from(decision.model.as_deref() == Some("fallback"));
            if before == after {
                counts.as_suggested += 1;
            } else {
                counts.adjusted += 1;
                counts.risk_changed += usize::from(before.risk != after.risk);
                counts.size_changed += usize::from(before.size != after.size);
                counts.line_changed += usize::from(before.line != after.line);
            }
        }
    }
    counts
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Flow {
    pub shipped: usize,
    /// Finished without landing anything: reviews.
    pub done: usize,
    pub scrapped: usize,
    /// On the floor now, in any state short of settled.
    pub wip: usize,
    /// Created to finished, in milliseconds.
    pub lead_p50: Option<i64>,
    pub lead_p90: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Quality {
    /// Finished items a person judged at QC.
    pub reviewed: usize,
    /// Of those, accepted the first time.
    pub first_pass: usize,
    pub first_pass_yield: Option<f64>,
    /// Finished items sent back at least once, by QC or by a failed check.
    pub reworked: usize,
    pub rework_rate: Option<f64>,
    pub escapes: usize,
    pub verified: usize,
    pub watching: usize,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Spend {
    pub tokens: u64,
    pub usd: Option<f64>,
    /// Everything spent on finished items -- scrapped and escaped included --
    /// over the outcomes that held.
    pub tokens_per_verified: Option<u64>,
    pub usd_per_verified: Option<f64>,
    /// What finished items cost, one entry per day of the window.
    #[serde(default)]
    pub per_day: Vec<SpendDay>,
    /// Where it went: each project and each line, costliest first.
    #[serde(default)]
    pub by_area: Vec<SpendArea>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendDay {
    /// The day's start.
    pub day: Timestamp,
    pub tokens: u64,
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendArea {
    /// "project" or "line".
    pub kind: String,
    pub name: String,
    pub items: usize,
    pub tokens: u64,
    pub usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StreamStep {
    pub key: String,
    pub label: String,
    /// Average per finished item, in milliseconds.
    pub ms: i64,
    pub share: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LineRow {
    pub id: String,
    pub name: String,
    pub finished: usize,
    pub first_pass_yield: Option<f64>,
    pub escapes: usize,
    pub stops: usize,
    pub lead_p50: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ModelRow {
    /// The Build stage's model.
    pub model: String,
    pub finished: usize,
    pub first_pass_yield: Option<f64>,
    pub escapes: usize,
    /// This model's own spend per item it built: the calls it made, not
    /// the stages and subagents other models ran on the same orders.
    pub tokens_per_item: Option<u64>,
    pub usd_per_item: Option<f64>,
    /// What a whole order built on this model cost, every model included.
    pub order_usd_per_item: Option<f64>,
}

/// One model's share of the work: every stage and every subagent charged to
/// a finished item, under the model that made the calls.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ModelUsage {
    pub model: String,
    /// Finished items that called it at least once.
    pub items: usize,
    pub requests: u64,
    pub tokens_in: u64,
    pub tokens_out: u64,
    /// Dollars, zero where no price is known.
    pub usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChartDay {
    /// The day's start.
    pub day: Timestamp,
    /// Items first judged that day.
    pub n: usize,
    pub p: Option<f64>,
    pub center: Option<f64>,
    pub lower: Option<f64>,
    pub upper: Option<f64>,
    /// Outside its limits.
    pub out: bool,
    pub cause: Option<String>,
}

/// Measures the items that finished within `days` of `now`.
pub fn compute(items: &[WorkItem], now: Timestamp, days: i64) -> Metrics {
    compute_between(items, Timestamp(now.0 - days * DAY_MS), now, days)
}

/// Measures the items that finished between `start` and `now`, both
/// inclusive; `days` is how many calendar days the per-day charts show.
pub fn compute_between(items: &[WorkItem], start: Timestamp, now: Timestamp, days: i64) -> Metrics {
    let from = start.0;
    let finished: Vec<&WorkItem> = items
        .iter()
        .filter(|i| i.finished().is_some_and(|t| t.0 >= from && t.0 <= now.0))
        .collect();

    let mut flow = Flow {
        wip: items.iter().filter(|i| !i.state.is_settled()).count(),
        ..Flow::default()
    };
    for i in &finished {
        match i.state {
            ItemState::Shipped { .. } => flow.shipped += 1,
            ItemState::Done { .. } => flow.done += 1,
            _ => flow.scrapped += 1,
        }
    }
    let mut leads: Vec<i64> = finished
        .iter()
        .filter(|i| !matches!(i.state, ItemState::Scrapped { .. }))
        .filter_map(|i| lead(i))
        .collect();
    leads.sort_unstable();
    flow.lead_p50 = percentile(&leads, 50);
    flow.lead_p90 = percentile(&leads, 90);

    let quality = quality(&finished, items, from, now);

    let tokens: u64 = finished.iter().map(|i| i.cost.tokens()).sum();
    let usd = sum_usd(&finished);
    let verified = finished
        .iter()
        .filter(|i| matches!(i.outcome, Some(WatchOutcome::Verified { .. })))
        .count();
    let cost = Spend {
        tokens,
        usd,
        tokens_per_verified: (verified > 0).then(|| tokens / verified as u64),
        usd_per_verified: usd.filter(|_| verified > 0).map(|u| u / verified as f64),
        per_day: spend_per_day(&finished, now, days),
        by_area: spend_by_area(&finished),
    };

    Metrics {
        days,
        triage: TriageMetrics::default(),
        flow,
        quality,
        cost,
        stream: stream(&finished),
        lines: lines(&finished, items, from, now),
        models: models(&finished),
        model_usage: model_usage(&finished),
        chart: chart(items, now, days),
    }
}

fn lead(item: &WorkItem) -> Option<i64> {
    Some(item.finished()?.0 - item.created_at?.0).filter(|ms| *ms >= 0)
}

/// Nearest-rank percentile of sorted values.
fn percentile(sorted: &[i64], p: usize) -> Option<i64> {
    if sorted.is_empty() {
        return None;
    }
    let rank = (p * sorted.len()).div_ceil(100).max(1);
    Some(sorted[rank - 1])
}

fn ratio(n: usize, of: usize) -> Option<f64> {
    (of > 0).then(|| n as f64 / of as f64)
}

fn first_pass(item: &WorkItem) -> Option<bool> {
    item.verdicts.first().map(|v| v.verdict == Verdict::Accept)
}

fn reworked(item: &WorkItem) -> bool {
    item.verdicts
        .iter()
        .any(|v| matches!(v.verdict, Verdict::Rework { .. }))
        || item.trail.iter().any(|t| t.kind == TrailKind::ChecksFailed)
}

fn escaped_within(item: &WorkItem, from: i64, now: Timestamp) -> bool {
    matches!(&item.outcome,
        Some(WatchOutcome::Escaped { at, .. }) if at.is_none_or(|t| t.0 >= from && t.0 <= now.0))
}

fn quality(finished: &[&WorkItem], all: &[WorkItem], from: i64, now: Timestamp) -> Quality {
    let reviewed = finished.iter().filter(|i| !i.verdicts.is_empty()).count();
    let first = finished
        .iter()
        .filter(|i| first_pass(i) == Some(true))
        .count();
    let reworked = finished.iter().filter(|i| reworked(i)).count();
    let landed = finished
        .iter()
        .filter(|i| !matches!(i.state, ItemState::Scrapped { .. }))
        .count();
    Quality {
        reviewed,
        first_pass: first,
        first_pass_yield: ratio(first, reviewed),
        reworked,
        rework_rate: ratio(reworked, landed),
        escapes: all.iter().filter(|i| escaped_within(i, from, now)).count(),
        verified: finished
            .iter()
            .filter(|i| matches!(i.outcome, Some(WatchOutcome::Verified { .. })))
            .count(),
        watching: all
            .iter()
            .filter(|i| matches!(i.outcome, Some(WatchOutcome::Watching { .. })))
            .count(),
    }
}

fn sum_usd(items: &[&WorkItem]) -> Option<f64> {
    let priced: Vec<f64> = items.iter().filter_map(|i| i.cost.usd).collect();
    (!priced.is_empty()).then(|| priced.iter().sum())
}

/// Each day's spend, by the day the items finished.
fn spend_per_day(finished: &[&WorkItem], now: Timestamp, days: i64) -> Vec<SpendDay> {
    let today = now.0.div_euclid(DAY_MS);
    (today - days + 1..=today)
        .map(|day| {
            let on: Vec<&WorkItem> = finished
                .iter()
                .copied()
                .filter(|i| i.finished().is_some_and(|t| t.0.div_euclid(DAY_MS) == day))
                .collect();
            SpendDay {
                day: Timestamp(day * DAY_MS),
                tokens: on.iter().map(|i| i.cost.tokens()).sum(),
                usd: sum_usd(&on),
            }
        })
        .collect()
}

/// Spend grouped by project and by line, costliest first.
fn spend_by_area(finished: &[&WorkItem]) -> Vec<SpendArea> {
    let mut groups: BTreeMap<(&str, String), Vec<&WorkItem>> = BTreeMap::new();
    for i in finished {
        groups
            .entry(("project", i.project.as_str().to_string()))
            .or_default()
            .push(i);
        groups
            .entry(("line", i.line.name.clone()))
            .or_default()
            .push(i);
    }
    let mut rows: Vec<SpendArea> = groups
        .into_iter()
        .map(|((kind, name), mine)| SpendArea {
            kind: kind.to_string(),
            name,
            items: mine.len(),
            tokens: mine.iter().map(|i| i.cost.tokens()).sum(),
            usd: sum_usd(&mine),
        })
        .collect();
    rows.sort_by(|a, b| {
        b.usd
            .unwrap_or(0.0)
            .total_cmp(&a.usd.unwrap_or(0.0))
            .then(b.tokens.cmp(&a.tokens))
    });
    rows
}

/// Usage per model across every finished item's per-stage spend, costliest
/// first. Unlike [`ModelRow`], no line is left out and no item is reduced to
/// one model, so a subagent's model gets a row of its own.
fn model_usage(finished: &[&WorkItem]) -> Vec<ModelUsage> {
    let mut rows: BTreeMap<&str, ModelUsage> = BTreeMap::new();
    for i in finished {
        let mut seen = std::collections::BTreeSet::new();
        for e in &i.spend {
            let row = rows.entry(e.model.as_str()).or_insert_with(|| ModelUsage {
                model: e.model.clone(),
                ..ModelUsage::default()
            });
            if seen.insert(e.model.as_str()) {
                row.items += 1;
            }
            row.requests += e.cost.requests;
            row.tokens_in += e.cost.tokens_in;
            row.tokens_out += e.cost.tokens_out;
            row.usd += e.cost.usd.unwrap_or(0.0);
        }
    }
    let mut rows: Vec<ModelUsage> = rows.into_values().collect();
    rows.sort_by(|a, b| {
        b.usd
            .total_cmp(&a.usd)
            .then((b.tokens_in + b.tokens_out).cmp(&(a.tokens_in + a.tokens_out)))
    });
    rows
}

/// What an item was doing between one trail entry and the next.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Phase {
    Queued,
    Working(usize),
    WaitingOnYou,
    Stopped,
}

/// Where each finished item's time went, from its trail.
fn stream(finished: &[&WorkItem]) -> Vec<StreamStep> {
    let mut totals: BTreeMap<(u8, String, String), i64> = BTreeMap::new();
    let mut counted = 0;
    for item in finished {
        let mut phase = Phase::Queued;
        let mut since: Option<i64> = item.created_at.map(|t| t.0);
        let mut any = false;
        for entry in &item.trail {
            let Some(at) = entry.at.map(|t| t.0) else {
                continue;
            };
            if let Some(start) = since {
                let ms = (at - start).max(0);
                if ms > 0 {
                    any = true;
                    *totals.entry(step_of(&phase, item)).or_default() += ms;
                }
            }
            since = Some(at);
            phase = match entry.kind {
                TrailKind::Dispatched => Phase::Working(entry.stage),
                TrailKind::Gated => Phase::WaitingOnYou,
                TrailKind::Stopped => Phase::Stopped,
                TrailKind::Shipped | TrailKind::Scrapped => break,
                // A guard's note or a watch note changes nothing.
                TrailKind::Note | TrailKind::Guarded => phase,
                _ => Phase::Queued,
            };
        }
        if any {
            counted += 1;
        }
    }
    let total: i64 = totals.values().sum();
    if counted == 0 || total == 0 {
        return Vec::new();
    }
    totals
        .into_iter()
        .map(|((_, key, label), ms)| StreamStep {
            key,
            label,
            ms: ms / counted as i64,
            share: ms as f64 / total as f64,
        })
        .collect()
}

/// A phase's place in the stream, its key and its label.
fn step_of(phase: &Phase, item: &WorkItem) -> (u8, String, String) {
    match phase {
        Phase::Queued => (0, "queued".into(), "Queued".into()),
        Phase::Working(stage) => {
            let kind = item
                .line
                .stages
                .get(*stage)
                .map(|s| s.kind)
                .unwrap_or(StageKind::Build);
            let order = StageKind::ALL.iter().position(|k| *k == kind).unwrap_or(0) as u8;
            (1 + order, kind.key().into(), kind.label().into())
        }
        Phase::WaitingOnYou => (20, "you".into(), "Waiting on you".into()),
        Phase::Stopped => (21, "stopped".into(), "Stopped".into()),
    }
}

fn lines(finished: &[&WorkItem], all: &[WorkItem], from: i64, now: Timestamp) -> Vec<LineRow> {
    let mut ids: Vec<&str> = Vec::new();
    for i in all {
        if !ids.contains(&i.line.id.as_str()) {
            ids.push(&i.line.id);
        }
    }
    let mut rows: Vec<LineRow> = ids
        .into_iter()
        .map(|id| {
            let mine: Vec<&WorkItem> = finished
                .iter()
                .copied()
                .filter(|i| i.line.id == id)
                .collect();
            let latest = all
                .iter()
                .filter(|i| i.line.id == id)
                .max_by_key(|i| i.created_at.map(|t| t.0).unwrap_or(0))
                .expect("the id came from an item");
            let reviewed = mine.iter().filter(|i| !i.verdicts.is_empty()).count();
            let first = mine.iter().filter(|i| first_pass(i) == Some(true)).count();
            let mut leads: Vec<i64> = mine
                .iter()
                .filter(|i| !matches!(i.state, ItemState::Scrapped { .. }))
                .filter_map(|i| lead(i))
                .collect();
            leads.sort_unstable();
            LineRow {
                id: id.to_string(),
                name: latest.line.name.clone(),
                finished: mine.len(),
                first_pass_yield: ratio(first, reviewed),
                escapes: all
                    .iter()
                    .filter(|i| i.line.id == id)
                    .filter(|i| escaped_within(i, from, now))
                    .count(),
                stops: all
                    .iter()
                    .filter(|i| i.line.id == id)
                    .flat_map(|i| &i.trail)
                    .filter(|t| {
                        t.kind == TrailKind::Stopped
                            && t.at.is_none_or(|a| a.0 >= from && a.0 <= now.0)
                    })
                    .count(),
                lead_p50: percentile(&leads, 50),
            }
        })
        .collect();
    rows.sort_by(|a, b| b.finished.cmp(&a.finished).then(a.id.cmp(&b.id)));
    rows
}

/// The model that built an item: the one that made most of its building
/// stages' model calls, as recorded in its spend. An item with no such
/// record falls back to the model its line names, then to
/// [`UNRECORDED_MODEL`].
pub fn build_model(item: &WorkItem) -> String {
    let mut by: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    for e in item.spend.iter().filter(|e| e.kind.builds()) {
        let t = by.entry(e.model.as_str()).or_default();
        t.0 += e.cost.requests;
        t.1 += e.cost.tokens_in + e.cost.tokens_out;
    }
    // Most requests, then most tokens; the BTreeMap order breaks a full tie.
    if let Some((m, _)) = by.iter().rev().max_by_key(|(_, t)| **t) {
        return m.to_string();
    }
    item.line
        .stages
        .iter()
        .find(|s| s.kind.builds())
        .and_then(|s| s.model.clone())
        .unwrap_or_else(|| UNRECORDED_MODEL.to_string())
}

fn models(finished: &[&WorkItem]) -> Vec<ModelRow> {
    let mut by: BTreeMap<String, Vec<&WorkItem>> = BTreeMap::new();
    for i in finished.iter().filter(|i| i.line.builds()) {
        by.entry(build_model(i)).or_default().push(i);
    }
    let mut rows: Vec<ModelRow> = by
        .into_iter()
        .map(|(model, mine)| {
            let reviewed = mine.iter().filter(|i| !i.verdicts.is_empty()).count();
            let first = mine.iter().filter(|i| first_pass(i) == Some(true)).count();
            let (tokens, usd) = own_spend(&model, &mine);
            ModelRow {
                model,
                finished: mine.len(),
                first_pass_yield: ratio(first, reviewed),
                escapes: mine
                    .iter()
                    .filter(|i| matches!(i.outcome, Some(WatchOutcome::Escaped { .. })))
                    .count(),
                tokens_per_item: (!mine.is_empty()).then(|| tokens / mine.len() as u64),
                usd_per_item: usd.map(|u| u / mine.len() as f64),
                order_usd_per_item: sum_usd(&mine).map(|u| u / mine.len() as f64),
            }
        })
        .collect();
    rows.sort_by(|a, b| b.finished.cmp(&a.finished).then(a.model.cmp(&b.model)));
    rows
}

/// What `model` itself spent on `items`. An item from before spend was
/// split by model is counted whole, as the only record there is.
fn own_spend(model: &str, items: &[&WorkItem]) -> (u64, Option<f64>) {
    let (mut tokens, mut usd, mut priced) = (0, 0.0, false);
    for i in items {
        if i.spend.is_empty() {
            tokens += i.cost.tokens();
            if let Some(u) = i.cost.usd {
                usd += u;
                priced = true;
            }
            continue;
        }
        for e in i.spend.iter().filter(|e| e.model == model) {
            tokens += e.cost.tokens();
            if let Some(u) = e.cost.usd {
                usd += u;
                priced = true;
            }
        }
    }
    (tokens, priced.then_some(usd))
}

/// One judged item: the day of its first verdict, whether it passed, and
/// the model that built it.
struct Judged {
    day: i64,
    passed: bool,
    model: String,
}

fn chart(items: &[WorkItem], now: Timestamp, days: i64) -> Vec<ChartDay> {
    let judged: Vec<Judged> = items
        .iter()
        .filter_map(|i| {
            let first = i.verdicts.first()?;
            Some(Judged {
                day: first.at?.0.div_euclid(DAY_MS),
                passed: first.verdict == Verdict::Accept,
                model: build_model(i),
            })
        })
        .collect();
    let today = now.0.div_euclid(DAY_MS);
    (today - days + 1..=today)
        .map(|day| {
            let on: Vec<&Judged> = judged.iter().filter(|j| j.day == day).collect();
            let base: Vec<&Judged> = judged
                .iter()
                .filter(|j| j.day < day && j.day >= day - BASELINE_DAYS)
                .collect();
            let n = on.len();
            let p = ratio(on.iter().filter(|j| j.passed).count(), n);
            let center = ratio(base.iter().filter(|j| j.passed).count(), base.len());
            let (lower, upper) = match center {
                Some(c) if n > 0 => {
                    let sigma = (c * (1.0 - c) / n as f64).sqrt();
                    (
                        Some((c - 3.0 * sigma).max(0.0)),
                        Some((c + 3.0 * sigma).min(1.0)),
                    )
                }
                _ => (None, None),
            };
            let out = match (p, lower, upper) {
                (Some(p), Some(l), Some(u)) => p < l - 1e-9 || p > u + 1e-9,
                _ => false,
            };
            let cause = out
                .then(|| {
                    let now_model = dominant(on.iter().map(|j| j.model.as_str()))?;
                    let was = dominant(base.iter().map(|j| j.model.as_str()))?;
                    (now_model != was).then(|| format!("build model changed: {was} → {now_model}"))
                })
                .flatten();
            ChartDay {
                day: Timestamp(day * DAY_MS),
                n,
                p,
                center,
                lower,
                upper,
                out,
                cause,
            }
        })
        .collect()
}

fn dominant<'a>(models: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for m in models {
        *counts.entry(m).or_default() += 1;
    }
    counts.into_iter().max_by_key(|(_, n)| *n).map(|(m, _)| m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Pipeline;
    use crate::work::{QcVerdict, TrailEntry, WorkItemId};
    use crate::CityId;

    const H: i64 = 60 * 60 * 1000;

    #[test]
    fn triage_counts_final_choices_by_decision_time_and_project() {
        use crate::intake::Estimate;
        use crate::{ProjectFilter, Risk, Size};
        let mut r: Request = serde_json::from_value(serde_json::json!({
            "id":"RQ-1", "project":"p", "source":"typed", "kind":"manual",
            "title":"t", "body":"b", "trust":"trusted", "state":"Triaging"
        }))
        .unwrap();
        assert!(
            r.decisions.is_empty(),
            "old records have no inferred history"
        );
        let estimate = Estimate {
            risk: Risk::Low,
            size: Size::S,
            line: "bug-fix".into(),
        };
        let mut d = r.decision(IntakeAction::Dispatch);
        d.at = Some(Timestamp(5));
        d.suggested = Some(estimate.clone());
        d.submitted = Some(estimate.clone());
        d.applied = Some(Estimate {
            risk: Risk::High,
            ..estimate.clone()
        });
        r.decisions.push(d.clone());
        d.action = IntakeAction::DispatchAnyway;
        d.at = Some(Timestamp(10));
        d.model = Some("fallback".into());
        d.submitted = Some(Estimate {
            size: Size::XL,
            ..estimate
        });
        r.decisions.push(d);
        for (time, action) in [
            (4, IntakeAction::Decline),
            (7, IntakeAction::AutoDispatch),
            (11, IntakeAction::Seen),
        ] {
            let mut d = r.decision(action);
            d.at = Some(Timestamp(time));
            r.decisions.push(d);
        }
        let mut other = r.clone();
        other.project = CityId::new("other");
        let counts = triage_between(
            &[r, other],
            &ProjectFilter::from_query("p"),
            Timestamp(5),
            Timestamp(10),
        );
        assert_eq!(counts.actions.len(), 3);
        assert_eq!(counts.actions[&IntakeAction::AutoDispatch], 1);
        assert_eq!((counts.as_suggested, counts.adjusted), (1, 1));
        assert_eq!(
            (
                counts.risk_changed,
                counts.size_changed,
                counts.line_changed
            ),
            (0, 1, 0)
        );
        assert_eq!(counts.fallback_dispatches, 1);
    }

    #[test]
    fn build_model_is_the_model_that_actually_ran() {
        let mut i = shipped(1, 0, 1, None);
        i.stage = i.line.build_stage_before(i.line.stages.len()).unwrap();
        i.note_usage("copilot/claude-opus-5", 100, 50);
        assert_eq!(build_model(&i), "copilot/claude-opus-5");
    }

    #[test]
    fn the_model_that_ran_beats_the_one_the_line_names() {
        let mut i = shipped(1, 0, 1, None);
        let b = i.line.build_stage_before(i.line.stages.len()).unwrap();
        i.line.stages[b].model = Some("named".into());
        assert_eq!(build_model(&i), "named");
        i.stage = b;
        i.note_usage("ran-a", 10, 10);
        i.note_usage("ran-b", 10, 10);
        i.note_usage("ran-b", 10, 10);
        assert_eq!(build_model(&i), "ran-b");
    }

    fn entry(at: i64, stage: usize, kind: TrailKind) -> TrailEntry {
        TrailEntry {
            at: Some(Timestamp(at)),
            stage,
            kind,
            note: String::new(),
            stop: None,
        }
    }

    /// A bug fix opened at `start`, shipped `hours` later, judged `first`.
    fn shipped(n: u64, start: i64, hours: i64, first: Option<Verdict>) -> WorkItem {
        let mut i = WorkItem::new(
            WorkItemId::numbered(n),
            CityId::new("web"),
            "Fix it",
            Pipeline::bug_fix(),
            Some(Timestamp(start)),
        );
        i.state = ItemState::Shipped {
            commit: "abc".into(),
            into: "main".into(),
        };
        let end = start + hours * H;
        i.finished_at = Some(Timestamp(end));
        if let Some(v) = first {
            i.verdicts.push(QcVerdict {
                at: Some(Timestamp(end)),
                verdict: v,
                stage: None,
                design: None,
            });
        }
        i.cost.tokens_in = 1000;
        i
    }

    #[test]
    fn spend_is_split_by_day_and_by_area() {
        let now = Timestamp(10 * DAY_MS);
        let mut items = vec![
            shipped(1, 8 * DAY_MS, 1, None),
            shipped(2, 9 * DAY_MS, 1, None),
            shipped(3, 9 * DAY_MS, 2, None),
        ];
        items[0].cost.usd = Some(1.0);
        items[1].cost.usd = Some(2.0);
        items[2].project = CityId::new("api");
        items[2].cost.usd = Some(4.0);
        let m = compute(&items, now, 3);
        let days: Vec<Option<f64>> = m.cost.per_day.iter().map(|d| d.usd).collect();
        assert_eq!(days, vec![Some(1.0), Some(6.0), None]);
        assert_eq!(m.cost.per_day[1].tokens, 2000);
        let first = &m.cost.by_area[0];
        assert_eq!(
            (first.kind.as_str(), first.usd, first.items),
            ("line", Some(7.0), 3)
        );
        let api = m.cost.by_area.iter().find(|a| a.name == "api").unwrap();
        assert_eq!((api.kind.as_str(), api.usd), ("project", Some(4.0)));
        let web = m.cost.by_area.iter().find(|a| a.name == "web").unwrap();
        assert_eq!(web.usd, Some(3.0));
    }

    #[test]
    fn spend_by_area_leaves_models_to_the_model_usage_table() {
        let now = Timestamp(10 * DAY_MS);
        let mut item = shipped(1, 9 * DAY_MS, 1, None);
        item.note_usage("copilot/mai-code-2-flash", 5000, 0);
        let m = compute(&[item], now, 3);
        assert!(m.cost.by_area.iter().all(|a| a.kind != "model"));
        assert_eq!(m.model_usage.len(), 1);
    }

    #[test]
    fn a_models_per_item_spend_never_exceeds_what_it_spent_in_total() {
        // WO-294: flash builds, opus does the rest; flash showed $17/item
        // while the model usage table had it at about $2 in all.
        let now = Timestamp(10 * DAY_MS);
        let mut item = shipped(1, 9 * DAY_MS, 1, None);
        item.cost = Default::default();
        let flash = "copilot/mai-code-2-flash";
        let opus = "copilot/claude-opus-5.5";
        item.stage = item
            .line
            .build_stage_before(item.line.stages.len())
            .unwrap();
        item.note_usage(flash, 100_000, 10_000);
        item.stage = 0;
        item.note_usage(opus, 2_000_000, 200_000);
        let m = compute(&[item], now, 3);
        for row in &m.models {
            let usage = m.model_usage.iter().find(|u| u.model == row.model).unwrap();
            let per = row.usd_per_item.unwrap_or(0.0);
            assert!(
                per * row.finished as f64 <= usage.usd + 1e-9,
                "{}: ${per:.2}/item over {} items, but ${:.2} in total",
                row.model,
                row.finished,
                usage.usd
            );
            let tok = row.tokens_per_item.unwrap_or(0) * row.finished as u64;
            assert!(
                tok <= usage.tokens_in + usage.tokens_out,
                "{}: tokens",
                row.model
            );
        }
    }

    #[test]
    fn model_usage_lists_every_model_a_review_order_and_its_subagents_used() {
        let now = Timestamp(10 * DAY_MS);
        let mut item = shipped(1, 9 * DAY_MS, 1, None);
        item.cost = Default::default();
        // WO-271: a review-only line, the parent on opus, a subagent on flash.
        item.stage = 1;
        item.note_usage("copilot/claude-opus-5.5", 1000, 100);
        item.note_usage("copilot/mai-code-2-flash", 5000, 0);
        item.note_usage("copilot/mai-code-2-flash", 3000, 0);
        let m = compute(&[item.clone()], now, 3);
        let flash = m
            .model_usage
            .iter()
            .find(|u| u.model == "copilot/mai-code-2-flash")
            .expect("the subagent's model is in the model usage table");
        assert_eq!(
            (
                flash.items,
                flash.requests,
                flash.tokens_in,
                flash.tokens_out
            ),
            (1, 2, 8000, 0)
        );
        assert!(m
            .model_usage
            .iter()
            .any(|u| u.model == "copilot/claude-opus-5.5"));
        let usd: f64 = m.model_usage.iter().map(|u| u.usd).sum();
        assert!(
            (usd - item.cost.usd.unwrap_or(0.0)).abs() < 1e-9,
            "the rows add up to the order's cost"
        );
    }

    #[test]
    fn a_past_range_is_bounded_at_both_ends() {
        let (start, end) = (Timestamp(5 * DAY_MS), Timestamp(7 * DAY_MS - 1));
        // Finishes exactly at the first instant of the range.
        let mut edge = shipped(1, 5 * DAY_MS, 0, None);
        edge.finished_at = Some(start);
        let mut later = shipped(2, 8 * DAY_MS, 1, None);
        later.outcome = Some(WatchOutcome::Escaped {
            at: Some(Timestamp(9 * DAY_MS)),
            signal: "reverted".into(),
        });
        later.trail.push(crate::work::TrailEntry {
            at: Some(Timestamp(9 * DAY_MS)),
            stage: 0,
            kind: TrailKind::Stopped,
            note: "late".into(),
            stop: None,
        });
        let m = compute_between(&[edge, later], start, end, 2);
        assert_eq!(
            m.flow.shipped + m.flow.done,
            1,
            "the first millisecond counts"
        );
        assert_eq!(m.quality.escapes, 0);
        assert!(m.lines.iter().all(|l| l.escapes == 0 && l.stops == 0));
    }

    #[test]
    fn flow_quality_and_cost_are_read_from_the_items() {
        let now = Timestamp(10 * DAY_MS);
        let start = 9 * DAY_MS;
        let mut items = vec![
            shipped(1, start, 1, Some(Verdict::Accept)),
            shipped(2, start, 2, Some(Verdict::Rework { note: "x".into() })),
            shipped(3, start, 3, None),
            shipped(4, start, 10, Some(Verdict::Accept)),
            // Finished long ago: outside the window.
            shipped(5, 0, 1, Some(Verdict::Rework { note: "y".into() })),
        ];
        items[0].outcome = Some(WatchOutcome::Verified { at: Some(now) });
        items[2].outcome = Some(WatchOutcome::Verified { at: Some(now) });
        items[3].outcome = Some(WatchOutcome::Escaped {
            at: Some(now),
            signal: "reverted".into(),
        });
        let m = compute(&items, now, 7);
        assert_eq!(m.flow.shipped, 4);
        assert_eq!(m.flow.lead_p50, Some(2 * H));
        assert_eq!(m.flow.lead_p90, Some(10 * H));
        assert_eq!((m.quality.reviewed, m.quality.first_pass), (3, 2));
        assert_eq!(m.quality.rework_rate, Some(0.25));
        assert_eq!((m.quality.escapes, m.quality.verified), (1, 2));
        assert_eq!(m.cost.tokens_per_verified, Some(2000));
        assert_eq!(m.lines.len(), 1);
        assert_eq!(m.lines[0].finished, 4);
        assert_eq!(m.models[0].model, UNRECORDED_MODEL);
    }

    #[test]
    fn the_value_stream_follows_the_trail() {
        let mut i = shipped(1, 0, 10, Some(Verdict::Accept));
        i.trail = vec![
            entry(0, 0, TrailKind::Created),
            entry(H, 4, TrailKind::Dispatched),
            entry(3 * H, 4, TrailKind::Reported),
            entry(3 * H, 6, TrailKind::Gated),
            entry(7 * H, 6, TrailKind::Verdict),
            entry(8 * H, 7, TrailKind::Shipped),
            entry(9 * H, 7, TrailKind::Note),
        ];
        let m = compute(&[i], Timestamp(DAY_MS), 7);
        let got: Vec<(&str, i64)> = m.stream.iter().map(|s| (s.key.as_str(), s.ms)).collect();
        assert_eq!(
            got,
            vec![("queued", 2 * H), ("build", 2 * H), ("you", 4 * H)]
        );
    }

    #[test]
    fn a_day_outside_its_limits_is_flagged_with_a_model_change() {
        let mut items = Vec::new();
        // Sixty days at 90% first-pass on the default model ...
        for d in 0..60 {
            for k in 0..10 {
                let v = if k == 0 {
                    Verdict::Rework { note: "x".into() }
                } else {
                    Verdict::Accept
                };
                items.push(shipped((d * 10 + k) as u64, d * DAY_MS, 1, Some(v)));
            }
        }
        // ... then a day at 20% on a new model.
        for k in 0..10 {
            let mut line = Pipeline::bug_fix();
            line.stages[4].model = Some("cheap-1".into());
            let mut i = shipped(1000 + k, 60 * DAY_MS, 1, None);
            i.line = line;
            i.verdicts.push(QcVerdict {
                stage: None,
                design: None,
                at: Some(Timestamp(60 * DAY_MS + H)),
                verdict: if k < 2 {
                    Verdict::Accept
                } else {
                    Verdict::Rework { note: "x".into() }
                },
            });
            items.push(i);
        }
        let m = compute(&items, Timestamp(60 * DAY_MS + 2 * H), 3);
        assert_eq!(m.chart.len(), 3);
        let last = m.chart.last().unwrap();
        assert_eq!(last.n, 10);
        assert!(last.out, "{last:?}");
        assert!((last.center.unwrap() - 0.9).abs() < 1e-9);
        assert_eq!(
            last.cause.as_deref(),
            Some("build model changed: unrecorded → cheap-1")
        );
        assert!(!m.chart[1].out, "{:?}", m.chart[1]);
    }

    #[test]
    fn nothing_finished_is_no_figures_rather_than_zeroes() {
        let m = compute(&[], Timestamp(DAY_MS), 7);
        assert_eq!(m.flow.lead_p50, None);
        assert_eq!(m.quality.first_pass_yield, None);
        assert!(m.stream.is_empty());
        assert_eq!(m.chart.len(), 7);
    }
}
