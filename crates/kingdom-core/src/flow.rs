//! The work-item state machine.
//!
//! [`advance`] is the only way an item changes stage or state. It is pure: an
//! item, an event, a policy and a time in, the next item out, or a refusal
//! saying why the event does not apply. The engine performs whatever
//! [`WorkItem::pending_effect`] the result asks for, and feeds the outcome back
//! in as the next event. Because nothing here does I/O, every rule -- when an
//! item stops for review, how many repair loops it gets, where rework goes --
//! is tested as a table without a server.

use crate::pipeline::{Executor, GatePolicy, StageKind};
use crate::work::{
    CheckOutcome, CheckResult, Effect, Gate, ItemState, Landed, ReportStatus, Risk, StageReport,
    TrailKind, Verdict, WorkItem,
};
use crate::Timestamp;
use serde::{Deserialize, Serialize};

/// How many times an agent stage is started before an item stops for want of a
/// report.
pub const MOST_ATTEMPTS: u32 = 3;

/// Something that happened to an item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// The engine gave it a slot at its stage.
    Dispatched,
    /// An agent called `report_stage`.
    Reported(StageReport),
    /// An agent's turn ended without a report.
    NoReport {
        why: String,
    },
    ChecksPassed {
        results: Vec<CheckResult>,
    },
    ChecksFailed {
        results: Vec<CheckResult>,
    },
    /// The user judged it at QC.
    Verdict(Verdict),
    Shipped {
        commit: String,
        into: String,
    },
    /// Shipping found work an agent can do: a conflict on rebase, or a check
    /// that failed on top of the latest base.
    ShipNeedsRework {
        why: String,
        results: Vec<CheckResult>,
    },
    /// Shipping found something only the user can clear.
    ShipRefused {
        why: String,
    },
    /// Pulled the cord.
    Stop {
        why: String,
    },
    Resume,
}

impl Event {
    fn label(&self) -> &'static str {
        match self {
            Event::Dispatched => "dispatch it",
            Event::Reported(_) => "take a report",
            Event::NoReport { .. } => "note a missing report",
            Event::ChecksPassed { .. } | Event::ChecksFailed { .. } => "take check results",
            Event::Verdict(_) => "take a verdict",
            Event::Shipped { .. } | Event::ShipNeedsRework { .. } | Event::ShipRefused { .. } => {
                "take a shipping result"
            }
            Event::Stop { .. } => "stop it",
            Event::Resume => "resume it",
        }
    }
}

/// What the factory knows about an item beyond the item itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Policy {
    /// Picked by the line's audit sample.
    pub sampled: bool,
}

impl Policy {
    /// The deterministic policy for an item: every `sample_every`th item is
    /// sampled, so a test (or the user) can tell in advance which will be.
    pub fn for_item(item: &WorkItem) -> Self {
        let every = u64::from(item.line.sample_every.max(1));
        Self {
            sampled: item.number().is_multiple_of(every),
        }
    }
}

/// An event that does not apply to the item as it stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Whether QC needs a person for this item, and why -- or why not.
///
/// `Ok(why)` stops at the gate; `Err(why_not)` walks through it. Both reasons
/// go in the trail, so "why did this ship unseen?" always has an answer.
pub fn needs_review(item: &WorkItem, gate: GatePolicy, policy: &Policy) -> Result<String, String> {
    if item.risk == Risk::High {
        return Ok("HIGH risk always stops at QC.".into());
    }
    match gate {
        GatePolicy::Always => return Ok("This line stops every item at QC.".into()),
        GatePolicy::Never => return Err("This line's QC gate is set to never.".into()),
        GatePolicy::Policy => {}
    }
    if !item.doubts.is_empty() {
        return Ok(format!("Not certain: {}.", item.doubts.join("; ")));
    }
    let autonomy = item.line.autonomy;
    match autonomy.0 {
        0..=2 => Ok(format!(
            "The line runs at {autonomy}, so every item is reviewed."
        )),
        3 if item.risk == Risk::Medium => Ok("MED risk stops at QC on an L3 line.".into()),
        3 if policy.sampled => Ok(format!(
            "Picked by the line's 1-in-{} audit sample.",
            item.line.sample_every
        )),
        3 => Err("LOW risk, every check green, and not sampled.".into()),
        _ => Err(format!(
            "The line runs at {autonomy}: it ships unless a check or a risk rule stops it."
        )),
    }
}

/// Applies `event` to `item`.
pub fn advance(
    item: &WorkItem,
    event: Event,
    policy: &Policy,
    at: Option<Timestamp>,
) -> Result<WorkItem, Refused> {
    if item.state.is_settled() {
        return Err(Refused(format!(
            "{} is {} already.",
            item.id,
            item.state.label().to_lowercase()
        )));
    }
    let mut next = item.clone();
    let executor = item.stage_kind().map(|k| k.executor());
    let refuse = || {
        Refused(format!(
            "Cannot {} while {} is {} at {}.",
            event.label(),
            item.id,
            item.state.label().to_lowercase(),
            item.stage_label()
        ))
    };

    match (&item.state, &event) {
        (_, Event::Stop { why }) => {
            stop(&mut next, why.clone(), at);
        }

        (ItemState::Stopped { .. }, Event::Resume) => {
            next.pending_effect = None;
            next.log(at, TrailKind::Resumed, "Resumed.");
            enter(&mut next, item.stage, policy, at);
        }

        (_, Event::Verdict(Verdict::Scrap { reason })) => {
            next.pending_effect = None;
            next.state = ItemState::Scrapped {
                reason: reason.clone(),
            };
            next.log(at, TrailKind::Scrapped, format!("Scrapped: {reason}"));
        }

        (ItemState::Queued, Event::Dispatched) => {
            let stage = item.stage;
            let attempt = item.attempts + 1;
            let effect = match executor {
                Some(Executor::Agent) => Effect::StartRun { stage, attempt },
                Some(Executor::Checks) => Effect::RunChecks { stage, attempt },
                Some(Executor::Ship) => Effect::Ship { stage, attempt },
                _ => return Err(refuse()),
            };
            // A report answers one dispatch. Left in place, a Build sent back
            // for repair (attempt 1 again) would look already reported.
            if matches!(effect, Effect::StartRun { .. }) {
                next.report = None;
            }
            next.attempts = attempt;
            next.state = ItemState::Running;
            next.pending_effect = Some(effect);
            next.log(
                at,
                TrailKind::Dispatched,
                if attempt == 1 {
                    format!("{} started.", item.stage_label())
                } else {
                    format!("{} started, attempt {attempt}.", item.stage_label())
                },
            );
        }

        (ItemState::Running, Event::Reported(report)) => {
            let current = matches!(&item.pending_effect,
                Some(Effect::StartRun { stage, attempt })
                    if *stage == report.stage && *attempt == report.attempt);
            if !current {
                return Err(Refused(format!(
                    "That report is for {} attempt {}, and {} is on {} attempt {}.",
                    stage_name(item, report.stage),
                    report.attempt,
                    item.id,
                    item.stage_label(),
                    item.attempts
                )));
            }
            next.pending_effect = None;
            next.report = Some(report.clone());
            match report.status {
                ReportStatus::Done => {
                    next.log(at, TrailKind::Reported, report.summary.clone());
                    if item.stage_kind().is_some_and(|k| k.builds()) {
                        next.rework = None;
                    }
                    enter(&mut next, item.stage + 1, policy, at);
                }
                ReportStatus::Blocked => {
                    stop(
                        &mut next,
                        format!("The agent is blocked: {}", report.summary),
                        at,
                    );
                }
            }
        }

        (ItemState::Running, Event::NoReport { why })
            if matches!(item.pending_effect, Some(Effect::StartRun { .. })) =>
        {
            next.pending_effect = None;
            if item.attempts >= MOST_ATTEMPTS {
                stop(
                    &mut next,
                    format!(
                        "{} ended {} times without reporting. Last time: {why}",
                        item.stage_label(),
                        item.attempts
                    ),
                    at,
                );
            } else {
                next.state = ItemState::Queued;
                next.log(
                    at,
                    TrailKind::Note,
                    format!("Ended without reporting ({why}); it will be started again."),
                );
            }
        }

        (ItemState::Running, Event::ChecksPassed { results })
            if executor == Some(Executor::Checks) =>
        {
            next.pending_effect = None;
            next.checks = results.clone();
            for skipped in results
                .iter()
                .filter(|r| r.outcome == CheckOutcome::Skipped)
            {
                let doubt = format!("the {} check could not be run", skipped.name);
                if !next.doubts.contains(&doubt) {
                    next.doubts.push(doubt);
                }
            }
            next.log(at, TrailKind::ChecksPassed, summarise(results));
            enter(&mut next, item.stage + 1, policy, at);
        }

        (ItemState::Running, Event::ChecksFailed { results })
            if executor == Some(Executor::Checks) =>
        {
            next.checks = results.clone();
            send_back(&mut next, failures(results), at);
        }

        (ItemState::Waiting(_), Event::Verdict(verdict)) => match verdict {
            Verdict::Accept => {
                next.log(at, TrailKind::Verdict, "Accepted.");
                // A person has looked: the doubts that sent it here are settled.
                next.doubts.clear();
                enter(&mut next, item.stage + 1, policy, at);
            }
            Verdict::Rework { note } => {
                let Some(build) = item.line.build_stage_before(item.stage) else {
                    return Err(Refused(format!(
                        "The {} line has no build stage to send this back to.",
                        item.line.name
                    )));
                };
                next.log(at, TrailKind::Verdict, format!("Sent back: {note}"));
                next.rework = Some(note.clone());
                next.doubts.clear();
                enter(&mut next, build, policy, at);
            }
            Verdict::Split => {
                return Err(Refused("Splitting an order is not built yet.".into()));
            }
            Verdict::Scrap { .. } => unreachable!("handled above"),
        },

        (ItemState::Running, Event::Shipped { commit, into })
            if executor == Some(Executor::Ship) =>
        {
            next.pending_effect = None;
            next.landed = Some(Landed {
                commit: commit.clone(),
                into: into.clone(),
            });
            next.log(
                at,
                TrailKind::Shipped,
                format!("Landed on {into} at {}.", short(commit)),
            );
            enter(&mut next, item.stage + 1, policy, at);
        }

        (ItemState::Running, Event::ShipNeedsRework { why, results })
            if executor == Some(Executor::Ship) =>
        {
            if !results.is_empty() {
                next.checks = results.clone();
            }
            send_back(&mut next, why.clone(), at);
        }

        (ItemState::Running, Event::ShipRefused { why }) if executor == Some(Executor::Ship) => {
            stop(&mut next, why.clone(), at);
        }

        _ => return Err(refuse()),
    }

    if at.is_some() {
        next.updated_at = at;
    }
    Ok(next)
}

/// Moves the item to stage `s`, walking through anything that needs no work:
/// stations not built yet, and gates that policy says need no person.
pub fn enter(item: &mut WorkItem, s: usize, policy: &Policy, at: Option<Timestamp>) {
    item.stage = s;
    loop {
        item.attempts = 0;
        item.pending_effect = None;
        let Some(stage) = item.current_stage().cloned() else {
            item.state = match &item.landed {
                Some(l) => ItemState::Shipped {
                    commit: l.commit.clone(),
                    into: l.into.clone(),
                },
                None => ItemState::Done {
                    note: "Every stage is done.".into(),
                },
            };
            return;
        };
        match stage.kind.executor() {
            Executor::Pass => {
                item.log(
                    at,
                    TrailKind::Skipped,
                    format!("{} is not built yet; passed through.", stage.kind),
                );
                item.stage += 1;
            }
            Executor::Gate => match needs_review(item, stage.gate, policy) {
                Ok(why) => {
                    item.log(at, TrailKind::Gated, format!("Waiting for QC: {why}"));
                    item.state = ItemState::Waiting(Gate { why });
                    return;
                }
                Err(why_not) => {
                    item.log(
                        at,
                        TrailKind::Skipped,
                        format!("No review needed: {why_not}"),
                    );
                    item.stage += 1;
                }
            },
            Executor::Agent | Executor::Checks | Executor::Ship => {
                item.state = ItemState::Queued;
                item.log(at, TrailKind::Entered, format!("At {}.", stage.kind));
                return;
            }
        }
    }
}

fn stop(item: &mut WorkItem, why: String, at: Option<Timestamp>) {
    item.pending_effect = None;
    item.log(at, TrailKind::Stopped, why.clone());
    item.state = ItemState::Stopped { why };
}

/// Sends a failure back to Build, unless the repair loops are spent.
fn send_back(item: &mut WorkItem, why: String, at: Option<Timestamp>) {
    item.pending_effect = None;
    let loops = item.line.repair_loops;
    let build = item.line.build_stage_before(item.stage);
    match build {
        Some(b) if item.repairs < loops => {
            item.repairs += 1;
            item.log(
                at,
                TrailKind::ChecksFailed,
                format!(
                    "{why} Sent back to {} (repair {} of {loops}).",
                    item.line.stages[b].kind, item.repairs
                ),
            );
            item.rework = Some(why);
            item.stage = b;
            item.attempts = 0;
            item.state = ItemState::Queued;
        }
        Some(_) => stop(
            item,
            format!("{why} The line's {loops} repair loops are spent, so it stopped."),
            at,
        ),
        None => stop(item, why, at),
    }
}

fn summarise(results: &[CheckResult]) -> String {
    if results.is_empty() {
        return "No checks are configured.".into();
    }
    let passed = results
        .iter()
        .filter(|r| r.outcome == CheckOutcome::Passed)
        .count();
    let skipped = results.len() - passed;
    if skipped == 0 {
        format!("{passed} of {} checks passed.", results.len())
    } else {
        format!(
            "{passed} of {} checks passed; {skipped} could not be run.",
            results.len()
        )
    }
}

fn failures(results: &[CheckResult]) -> String {
    let failed: Vec<&str> = results
        .iter()
        .filter(|r| r.outcome == CheckOutcome::Failed)
        .map(|r| r.name.as_str())
        .collect();
    format!("Failed: {}.", failed.join(", "))
}

fn stage_name(item: &WorkItem, stage: usize) -> &str {
    item.line
        .stages
        .get(stage)
        .map(|s| s.kind.label())
        .unwrap_or("a stage")
}

fn short(commit: &str) -> &str {
    &commit[..commit.len().min(8)]
}

/// Whether an item is waiting for a slot at an executor the engine runs.
pub fn wants_slot(item: &WorkItem) -> bool {
    item.state == ItemState::Queued
        && item
            .stage_kind()
            .is_some_and(|k| !matches!(k.executor(), Executor::Pass | Executor::Gate))
}

/// The stage kinds the floor shows as columns, in order.
pub const FLOOR_STATIONS: [StageKind; 7] = [
    StageKind::Triage,
    StageKind::Reproduce,
    StageKind::Build,
    StageKind::Verify,
    StageKind::Review,
    StageKind::Qc,
    StageKind::Ship,
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{Autonomy, Pipeline};
    use crate::work::WorkItemId;
    use crate::CityId;

    const AT: Option<Timestamp> = Some(Timestamp(1));

    fn item(line: Pipeline, n: u64) -> WorkItem {
        let mut item = WorkItem::new(
            WorkItemId::numbered(n),
            CityId::new("web"),
            "The date picker shows the wrong month",
            line,
            AT,
        );
        let policy = Policy::for_item(&item);
        enter(&mut item, 0, &policy, AT);
        item
    }

    fn go(item: &WorkItem, event: Event) -> WorkItem {
        advance(item, event, &Policy::for_item(item), AT).unwrap_or_else(|e| panic!("{e}"))
    }

    fn report(item: &WorkItem, status: ReportStatus) -> Event {
        Event::Reported(StageReport {
            stage: item.stage,
            attempt: item.attempts,
            status,
            summary: "done".into(),
            evidence: vec![],
        })
    }

    fn check(outcome: CheckOutcome) -> Vec<CheckResult> {
        vec![CheckResult {
            name: "tests".into(),
            cmd: "cargo test".into(),
            outcome,
            log: None,
            millis: 0,
        }]
    }

    /// Bug fix from the start to the QC gate: triage passes, reproduce and
    /// build report, verify passes.
    fn to_qc(n: u64) -> WorkItem {
        let i = item(Pipeline::bug_fix(), n);
        assert_eq!(i.stage_kind(), Some(StageKind::Reproduce));
        assert_eq!(i.state, ItemState::Queued);
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Verify));
        let i = go(&i, Event::Dispatched);
        go(
            &i,
            Event::ChecksPassed {
                results: check(CheckOutcome::Passed),
            },
        )
    }

    #[test]
    fn happy_path_reaches_qc_then_ships() {
        let i = to_qc(1);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert!(matches!(i.state, ItemState::Waiting(_)));
        let i = go(&i, Event::Verdict(Verdict::Accept));
        assert_eq!(i.stage_kind(), Some(StageKind::Ship));
        let i = go(&i, Event::Dispatched);
        assert!(matches!(i.pending_effect, Some(Effect::Ship { .. })));
        let i = go(
            &i,
            Event::Shipped {
                commit: "abc123456".into(),
                into: "main".into(),
            },
        );
        assert_eq!(
            i.state,
            ItemState::Shipped {
                commit: "abc123456".into(),
                into: "main".into()
            }
        );
        assert!(i.pending_effect.is_none());
    }

    #[test]
    fn rework_returns_to_build_with_the_note() {
        let i = to_qc(1);
        let i = go(
            &i,
            Event::Verdict(Verdict::Rework {
                note: "Handle February".into(),
            }),
        );
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        assert_eq!(i.state, ItemState::Queued);
        assert_eq!(i.rework.as_deref(), Some("Handle February"));
        // Build reporting done clears the note.
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.rework, None);
    }

    #[test]
    fn the_repair_loop_is_bounded() {
        let mut i = item(Pipeline::bug_fix(), 1);
        i = go(&i, Event::Dispatched);
        i = go(&i, report(&i, ReportStatus::Done));
        for repair in 1..=2 {
            i = go(&i, Event::Dispatched);
            i = go(&i, report(&i, ReportStatus::Done));
            i = go(&i, Event::Dispatched);
            i = go(
                &i,
                Event::ChecksFailed {
                    results: check(CheckOutcome::Failed),
                },
            );
            assert_eq!(i.stage_kind(), Some(StageKind::Build));
            assert_eq!(i.repairs, repair);
            assert!(i.rework.as_deref().unwrap().contains("tests"));
            // Build starts again at attempt 1, so the last Build's report
            // must not be mistaken for this one's.
            let again = go(&i, Event::Dispatched);
            assert_eq!(again.attempts, 1);
            assert_eq!(again.report, None);
        }
        i = go(&i, Event::Dispatched);
        i = go(&i, report(&i, ReportStatus::Done));
        i = go(&i, Event::Dispatched);
        i = go(
            &i,
            Event::ChecksFailed {
                results: check(CheckOutcome::Failed),
            },
        );
        assert!(
            matches!(i.state, ItemState::Stopped { .. }),
            "{:?}",
            i.state
        );
        assert_eq!(i.stage_kind(), Some(StageKind::Verify));
    }

    #[test]
    fn scrap_settles_from_anywhere() {
        let i = item(Pipeline::bug_fix(), 1);
        let i = go(
            &i,
            Event::Verdict(Verdict::Scrap {
                reason: "duplicate".into(),
            }),
        );
        assert!(i.state.is_settled());
        assert!(advance(&i, Event::Dispatched, &Policy::default(), AT).is_err());
    }

    #[test]
    fn stale_and_repeated_reports_are_refused() {
        let i = item(Pipeline::bug_fix(), 1);
        let i = go(&i, Event::Dispatched);
        let stale = Event::Reported(StageReport {
            stage: i.stage,
            attempt: i.attempts + 1,
            status: ReportStatus::Done,
            summary: "x".into(),
            evidence: vec![],
        });
        assert!(advance(&i, stale, &Policy::default(), AT).is_err());
        let done = report(&i, ReportStatus::Done);
        let after = go(&i, done.clone());
        // The second report for the same attempt finds the item moved on.
        assert!(advance(&after, done, &Policy::default(), AT).is_err());
    }

    #[test]
    fn blocked_and_silent_agents_stop() {
        let i = go(&item(Pipeline::bug_fix(), 1), Event::Dispatched);
        let blocked = go(&i, report(&i, ReportStatus::Blocked));
        assert!(matches!(blocked.state, ItemState::Stopped { .. }));

        let mut i = item(Pipeline::bug_fix(), 1);
        for _ in 1..MOST_ATTEMPTS {
            i = go(&i, Event::Dispatched);
            i = go(&i, Event::NoReport { why: "x".into() });
            assert_eq!(i.state, ItemState::Queued);
        }
        i = go(&i, Event::Dispatched);
        i = go(&i, Event::NoReport { why: "x".into() });
        assert!(matches!(i.state, ItemState::Stopped { .. }));
        // And resuming starts the stage afresh.
        let i = go(&i, Event::Resume);
        assert_eq!(i.state, ItemState::Queued);
        assert_eq!(i.attempts, 0);
    }

    #[test]
    fn ship_failures_go_back_or_stop() {
        let i = go(&to_qc(1), Event::Verdict(Verdict::Accept));
        let i = go(&i, Event::Dispatched);
        let back = go(
            &i,
            Event::ShipNeedsRework {
                why: "Tests fail on top of main.".into(),
                results: check(CheckOutcome::Failed),
            },
        );
        assert_eq!(back.stage_kind(), Some(StageKind::Build));
        let refused = go(
            &i,
            Event::ShipRefused {
                why: "main is not checked out".into(),
            },
        );
        assert!(matches!(refused.state, ItemState::Stopped { .. }));
    }

    /// Whether QC stops, by autonomy × risk × sample.
    #[test]
    fn the_gate_follows_autonomy_and_risk() {
        let cases = [
            // (autonomy, risk, item number, stops?)
            (2, Risk::Low, 1, true),
            (3, Risk::Low, 1, false),
            (3, Risk::Low, 5, true), // sampled
            (3, Risk::Medium, 1, true),
            (3, Risk::High, 1, true),
            (4, Risk::Medium, 5, false),
            (4, Risk::High, 1, true),
        ];
        for (level, risk, n, stops) in cases {
            let mut line = Pipeline::bug_fix();
            line.autonomy = Autonomy(level);
            let mut i = item(line, n);
            i.risk = risk;
            let mut i = go(&i, Event::Dispatched);
            i = go(&i, report(&i, ReportStatus::Done));
            i = go(&i, Event::Dispatched);
            i = go(&i, report(&i, ReportStatus::Done));
            i = go(&i, Event::Dispatched);
            i = go(
                &i,
                Event::ChecksPassed {
                    results: check(CheckOutcome::Passed),
                },
            );
            let stopped = matches!(i.state, ItemState::Waiting(_));
            assert_eq!(stopped, stops, "L{level} {risk:?} WO-{n}: {:?}", i.trail);
            if !stops {
                assert_eq!(i.stage_kind(), Some(StageKind::Ship));
            }
        }
    }

    #[test]
    fn a_check_that_could_not_run_sends_it_to_qc() {
        let mut line = Pipeline::bug_fix();
        line.autonomy = Autonomy(4);
        let mut i = item(line, 1);
        i = go(&i, Event::Dispatched);
        i = go(&i, report(&i, ReportStatus::Done));
        i = go(&i, Event::Dispatched);
        i = go(&i, report(&i, ReportStatus::Done));
        i = go(&i, Event::Dispatched);
        i = go(
            &i,
            Event::ChecksPassed {
                results: check(CheckOutcome::Skipped),
            },
        );
        assert!(i.waiting_because().unwrap().contains("could not be run"));
    }

    #[test]
    fn a_review_line_finishes_done_rather_than_shipped() {
        let i = item(Pipeline::pr_review(), 1);
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        let i = go(&i, Event::Verdict(Verdict::Accept));
        assert!(matches!(i.state, ItemState::Done { .. }));
    }

    #[test]
    fn events_out_of_place_are_refused() {
        let i = item(Pipeline::bug_fix(), 1);
        assert!(advance(&i, Event::Verdict(Verdict::Accept), &Policy::default(), AT).is_err());
        assert!(advance(
            &i,
            Event::ChecksPassed { results: vec![] },
            &Policy::default(),
            AT
        )
        .is_err());
    }
}
