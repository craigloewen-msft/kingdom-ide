//! How much a line may do without a person, and what earns it more.
//!
//! Two questions, both pure:
//!
//! - **Does this item need a person?** [`review_need`] answers with *every*
//!   reason that applies, not the first one found, so the QC packet can say
//!   all of why it is there. Review is decided by need: the line's level, the
//!   item's risk, doubts about the checks, guard warnings, the audit sample.
//!   Nothing about the QC queue or the user's time enters into it.
//! - **Has the line earned the next level?** [`track_record`] reads a line's
//!   finished items and [`promotion`] holds the record against the [`Bar`]
//!   (SPEC §5.1). Promotion is only ever *proposed*; demotion ([`demote`]) is
//!   automatic on an escape.

use crate::pipeline::{Autonomy, GatePolicy};
use crate::work::{ItemState, Risk, TrailKind, Verdict, WatchOutcome, WorkItem};
use crate::{CityId, Timestamp};
use serde::{Deserialize, Serialize};

/// One reason an item needs a person at QC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewReason {
    /// HIGH risk stops at QC at every level.
    HighRisk,
    /// The line's QC gate is set to `always`.
    LineAlways,
    /// L0 to L2 review every item.
    Level(Autonomy),
    /// MED risk on an L3 line.
    MediumRisk,
    /// A check could not run, a repro was waived: the result is uncertain.
    Doubt(String),
    /// A guard noticed something about the change that did not stop it.
    GuardWarning(String),
    /// Picked by the line's 1-in-N audit sample.
    Sampled { every: u32 },
}

impl ReviewReason {
    /// In the user's words.
    pub fn describe(&self) -> String {
        match self {
            ReviewReason::HighRisk => "HIGH risk always stops at QC.".into(),
            ReviewReason::LineAlways => "This line stops every item at QC.".into(),
            ReviewReason::Level(level) => {
                format!("The line runs at {level}, so every item is reviewed.")
            }
            ReviewReason::MediumRisk => "MED risk stops at QC on an L3 line.".into(),
            ReviewReason::Doubt(d) => format!("Not certain: {d}."),
            ReviewReason::GuardWarning(w) => format!("A guard noticed: {w}."),
            ReviewReason::Sampled { every } => {
                format!("Picked by the line's 1-in-{every} audit sample.")
            }
        }
    }

    /// A short key for counting and CSS.
    pub fn key(&self) -> &'static str {
        match self {
            ReviewReason::HighRisk => "risk",
            ReviewReason::LineAlways => "always",
            ReviewReason::Level(_) => "level",
            ReviewReason::MediumRisk => "risk",
            ReviewReason::Doubt(_) => "doubt",
            ReviewReason::GuardWarning(_) => "guard",
            ReviewReason::Sampled { .. } => "sampled",
        }
    }
}

/// Whether QC needs a person for an item, with every reason that says so --
/// or, when none does, why it walks through.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCall {
    pub reasons: Vec<ReviewReason>,
    /// Why no person is needed, when `reasons` is empty.
    pub pass: String,
}

impl ReviewCall {
    pub fn needed(&self) -> bool {
        !self.reasons.is_empty()
    }

    /// Every reason, as one sentence-per-reason line.
    pub fn why(&self) -> String {
        self.reasons
            .iter()
            .map(ReviewReason::describe)
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// Decides whether an item at a QC gate needs a person.
///
/// `sampled` is the line's deterministic audit pick for this item
/// ([`crate::flow::Policy::for_item`]). It only counts at L3: L4 is audited
/// through the ledger instead.
pub fn review_need(item: &WorkItem, gate: GatePolicy, sampled: bool) -> ReviewCall {
    let mut reasons = Vec::new();
    if item.risk == Risk::High {
        reasons.push(ReviewReason::HighRisk);
    }
    if gate == GatePolicy::Never {
        return ReviewCall {
            reasons,
            pass: "This line's QC gate is set to never.".into(),
        };
    }
    if gate == GatePolicy::Always {
        reasons.push(ReviewReason::LineAlways);
    }
    let level = item.line.autonomy;
    // Once the user has approved the proposal, the line runs to the end and
    // stops again only for something that went wrong, not for its level.
    let approved = item.spec_approved.is_some_and(|s| s < item.stage);
    if level.0 <= 2 && !approved {
        reasons.push(ReviewReason::Level(level));
    }
    if level.0 == 3 && item.risk == Risk::Medium {
        reasons.push(ReviewReason::MediumRisk);
    }
    for doubt in &item.doubts {
        reasons.push(ReviewReason::Doubt(doubt.clone()));
    }
    for warning in guard_warnings(item) {
        reasons.push(ReviewReason::GuardWarning(warning));
    }
    if level.0 == 3 && sampled {
        reasons.push(ReviewReason::Sampled {
            every: item.line.sample_every,
        });
    }
    let pass = if level.0 == 3 {
        "LOW risk, every check green, and not sampled.".to_string()
    } else {
        format!("The line runs at {level}: it ships unless a check or a risk rule stops it.")
    };
    ReviewCall { reasons, pass }
}

/// What the guards noticed about the latest build of the work: the
/// `Guarded` entries since its last building stage reported. Earlier ones
/// were about work that has since been redone.
fn guard_warnings(item: &WorkItem) -> Vec<String> {
    let since = item
        .trail
        .iter()
        .rposition(|t| {
            t.kind == TrailKind::Reported
                && item
                    .line
                    .stages
                    .get(t.stage)
                    .is_some_and(|s| s.kind.builds())
        })
        .unwrap_or(0);
    item.trail[since..]
        .iter()
        .filter(|t| t.kind == TrailKind::Guarded)
        .map(|t| t.note.clone())
        .collect()
}

/// What a line must show before the factory proposes the next level.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bar {
    /// Finished items at the current level.
    pub items: usize,
    /// Share of the reviewed ones accepted at QC without rework.
    pub accepted: f64,
    /// Days without an escape.
    pub clean_days: i64,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            items: 30,
            accepted: 0.9,
            clean_days: 14,
        }
    }
}

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// A line's record at one level, in one project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TrackRecord {
    pub level: Autonomy,
    /// Items that finished at this level: shipped, done, or scrapped at QC.
    pub finished: usize,
    /// Of those, the ones a person judged at QC.
    pub reviewed: usize,
    /// Of the reviewed, the ones accepted the first time.
    pub first_pass: usize,
    /// Escapes on the line, at any level, within the bar's clean days.
    pub recent_escapes: usize,
    pub last_escape: Option<Timestamp>,
}

impl TrackRecord {
    pub fn acceptance(&self) -> Option<f64> {
        (self.reviewed > 0).then(|| self.first_pass as f64 / self.reviewed as f64)
    }
}

/// Reads the record of `line` in `project` at `level`, as of `now`.
pub fn track_record(
    items: &[WorkItem],
    project: &CityId,
    line: &str,
    level: Autonomy,
    now: Timestamp,
    bar: &Bar,
) -> TrackRecord {
    let mut record = TrackRecord {
        level,
        finished: 0,
        reviewed: 0,
        first_pass: 0,
        recent_escapes: 0,
        last_escape: None,
    };
    let clean_from = now.0 - bar.clean_days * DAY_MS;
    for item in items
        .iter()
        .filter(|i| &i.project == project && i.line.id == line)
    {
        if let Some(WatchOutcome::Escaped { at, .. }) = &item.outcome {
            if at.is_none_or(|t| t.0 >= clean_from) {
                record.recent_escapes += 1;
            }
            if at.is_some() && record.last_escape.is_none_or(|l| Some(l) < *at) {
                record.last_escape = *at;
            }
        }
        if item.line.autonomy != level {
            continue;
        }
        let finished = match item.state {
            ItemState::Shipped { .. } | ItemState::Done { .. } => true,
            ItemState::Scrapped { .. } => !item.verdicts.is_empty(),
            _ => false,
        };
        if !finished {
            continue;
        }
        record.finished += 1;
        if let Some(first) = item.verdicts.first() {
            record.reviewed += 1;
            if first.verdict == Verdict::Accept {
                record.first_pass += 1;
            }
        }
    }
    record
}

/// Whether a record earns the next level.
#[derive(Debug, Clone, PartialEq)]
pub enum Promotion {
    Due {
        to: Autonomy,
    },
    /// What is still missing, in the user's words.
    NotYet {
        missing: Vec<String>,
    },
    AtTop,
}

pub fn promotion(record: &TrackRecord, bar: &Bar) -> Promotion {
    if record.level.0 >= Autonomy::MAX {
        return Promotion::AtTop;
    }
    let mut missing = Vec::new();
    if record.finished < bar.items {
        missing.push(format!(
            "{} of {} items finished at this level",
            record.finished, bar.items
        ));
    }
    match record.acceptance() {
        None => missing.push("no item at this level has been reviewed yet".into()),
        Some(rate) if rate < bar.accepted => missing.push(format!(
            "{:.0}% accepted without rework, below {:.0}%",
            rate * 100.0,
            bar.accepted * 100.0
        )),
        Some(_) => {}
    }
    if record.recent_escapes > 0 {
        missing.push(format!(
            "{} escape{} in the last {} days",
            record.recent_escapes,
            if record.recent_escapes == 1 { "" } else { "s" },
            bar.clean_days
        ));
    }
    if missing.is_empty() {
        Promotion::Due {
            to: Autonomy(record.level.0 + 1),
        }
    } else {
        Promotion::NotYet { missing }
    }
}

/// One level down, after an escape. L0 stays L0.
pub fn demote(level: Autonomy) -> Autonomy {
    Autonomy(level.0.saturating_sub(1))
}

/// What each level means, in one sentence.
pub fn meaning(level: Autonomy) -> &'static str {
    match level.0 {
        0 => "Agents investigate; nothing is built until you say so, stage by stage.",
        1 => "Agents plan and build; every item stops at QC. (The spec gate arrives with M5.)",
        2 => "Agents build and verify unattended; every item stops at QC.",
        3 => "Ships unseen when risk is LOW and every check is green, except a 1-in-N sample; MED and HIGH stop.",
        _ => "Ships unless a check or a risk rule stops it; you audit through the ledger.",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Pipeline;
    use crate::work::{QcVerdict, TrailEntry, WorkItemId};

    fn at(level: u8, risk: Risk) -> WorkItem {
        let mut line = Pipeline::bug_fix();
        line.autonomy = Autonomy(level);
        let mut item = WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "Fix it",
            line,
            None,
        );
        item.risk = risk;
        item
    }

    /// Every level × risk, with and without the sample.
    #[test]
    fn every_level_and_risk() {
        use Risk::*;
        let cases = [
            // (level, risk, sampled, needed)
            (0, Low, false, true),
            (1, Low, false, true),
            (2, Low, false, true),
            (2, Medium, true, true),
            (3, Low, false, false),
            (3, Low, true, true),
            (3, Medium, false, true),
            (3, High, false, true),
            (4, Low, true, false),
            (4, Medium, false, false),
            (4, High, false, true),
        ];
        for (level, risk, sampled, needed) in cases {
            let call = review_need(&at(level, risk), GatePolicy::Policy, sampled);
            assert_eq!(
                call.needed(),
                needed,
                "L{level} {risk:?} sampled={sampled}: {call:?}"
            );
            if !needed {
                assert!(!call.pass.is_empty());
            }
        }
    }

    #[test]
    fn every_reason_that_applies_is_given() {
        let mut item = at(3, Risk::Medium);
        item.doubts.push("the tests check could not be run".into());
        let call = review_need(&item, GatePolicy::Always, true);
        let keys: Vec<&str> = call.reasons.iter().map(ReviewReason::key).collect();
        assert_eq!(keys, ["always", "risk", "doubt", "sampled"]);
        assert!(call.why().contains("could not be run"));
    }

    #[test]
    fn a_never_gate_still_stops_high_risk_and_nothing_else() {
        let mut item = at(2, Risk::High);
        item.doubts.push("unsure".into());
        let call = review_need(&item, GatePolicy::Never, true);
        assert_eq!(call.reasons, vec![ReviewReason::HighRisk]);
        let call = review_need(&at(2, Risk::Medium), GatePolicy::Never, true);
        assert!(!call.needed());
    }

    #[test]
    fn a_guard_warning_counts_only_for_the_latest_build() {
        let mut item = at(4, Risk::Low);
        let guarded = |stage, kind, note: &str| TrailEntry {
            at: None,
            stage,
            kind,
            note: note.into(),
            stop: None,
        };
        // Build is stage 4 on the bug-fix line, Verify stage 5.
        item.trail.push(guarded(4, TrailKind::Reported, "built"));
        item.trail
            .push(guarded(5, TrailKind::Guarded, "adds serde_yaml"));
        let call = review_need(&item, GatePolicy::Policy, false);
        assert_eq!(
            call.reasons,
            vec![ReviewReason::GuardWarning("adds serde_yaml".into())]
        );
        item.trail.push(guarded(4, TrailKind::Reported, "rebuilt"));
        assert!(!review_need(&item, GatePolicy::Policy, false).needed());
    }

    fn finished(n: u64, level: u8, first: Option<Verdict>, escaped: Option<i64>) -> WorkItem {
        let mut item = at(level, Risk::Low);
        item.id = WorkItemId::numbered(n);
        item.state = ItemState::Shipped {
            commit: "abc".into(),
            into: "main".into(),
        };
        if let Some(v) = first {
            item.verdicts.push(QcVerdict {
                at: None,
                verdict: v,
            });
        }
        if let Some(t) = escaped {
            item.outcome = Some(WatchOutcome::Escaped {
                at: Some(Timestamp(t)),
                signal: "reverted".into(),
            });
        }
        item
    }

    #[test]
    fn a_line_that_meets_the_bar_is_due_a_promotion() {
        let bar = Bar {
            items: 4,
            accepted: 0.75,
            clean_days: 14,
        };
        let now = Timestamp(100 * DAY_MS);
        let rework = Verdict::Rework { note: "no".into() };
        let mut items = vec![
            finished(1, 2, Some(Verdict::Accept), None),
            finished(2, 2, Some(Verdict::Accept), None),
            finished(3, 2, Some(Verdict::Accept), None),
            finished(4, 2, Some(rework.clone()), None),
            // At another level: not counted.
            finished(5, 1, Some(rework.clone()), None),
        ];
        let web = CityId::new("web");
        let rec = track_record(&items, &web, "bug-fix", Autonomy(2), now, &bar);
        assert_eq!((rec.finished, rec.reviewed, rec.first_pass), (4, 4, 3));
        assert_eq!(promotion(&rec, &bar), Promotion::Due { to: Autonomy(3) });

        // An escape within the clean days holds it back, an older one does not.
        items.push(finished(6, 1, None, Some(now.0 - 20 * DAY_MS)));
        let rec = track_record(&items, &web, "bug-fix", Autonomy(2), now, &bar);
        assert!(matches!(promotion(&rec, &bar), Promotion::Due { .. }));
        items.push(finished(7, 1, None, Some(now.0 - DAY_MS)));
        let rec = track_record(&items, &web, "bug-fix", Autonomy(2), now, &bar);
        let Promotion::NotYet { missing } = promotion(&rec, &bar) else {
            panic!("an escape yesterday must block it");
        };
        assert_eq!(missing, vec!["1 escape in the last 14 days".to_string()]);
    }

    #[test]
    fn too_few_or_too_often_reworked_is_not_yet() {
        let bar = Bar::default();
        let items = vec![finished(
            1,
            2,
            Some(Verdict::Rework { note: "x".into() }),
            None,
        )];
        let rec = track_record(
            &items,
            &CityId::new("web"),
            "bug-fix",
            Autonomy(2),
            Timestamp(0),
            &bar,
        );
        let Promotion::NotYet { missing } = promotion(&rec, &bar) else {
            panic!()
        };
        assert_eq!(missing.len(), 2, "{missing:?}");
        assert_eq!(demote(Autonomy(0)), Autonomy(0));
        assert_eq!(demote(Autonomy(3)), Autonomy(2));
    }
}
