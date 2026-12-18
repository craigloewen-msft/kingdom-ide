//! The work-item state machine.
//!
//! [`advance`] is the only way an item changes stage or state. It is pure: an
//! item, an event and a time in, the next item out, or a refusal
//! saying why the event does not apply. The engine performs whatever
//! [`WorkItem::pending_effect`] the result asks for, and feeds the outcome back
//! in as the next event. Because nothing here does I/O, every rule -- when an
//! item stops for review, how many repair loops it gets, where rework goes --
//! is tested as a table without a server.

use crate::gate::{self, ReviewReason};
use crate::pipeline::{Executor, GatePolicy, Stage, StageKind};
use crate::stop::{self, Remedy, RemedyKind, StopKind};
use crate::work::{
    CheckOutcome, CheckResult, Effect, Gate, ItemState, Landed, QcVerdict, ReportStatus, Risk,
    StageReport, TrailKind, Verdict, WatchOutcome, WorkItem,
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
    /// Pulled the cord, by the user or by the factory.
    Stop {
        why: String,
        #[serde(default)]
        kind: StopKind,
    },
    Resume,
    /// The user's way out of a stop. Only a remedy [`stop::remedies`] offers
    /// for the item is taken.
    Remedy(Remedy),
    /// The repro Reproduce reported, run before any fix. It must fail.
    ReproChecked {
        result: CheckResult,
    },
    /// The guards read the change a builder reported, before it moves on.
    Guarded {
        /// Everything they noticed, in the user's words.
        trips: Vec<String>,
        /// The ones that weaken tests, which stop the item unless waived.
        weakened: Vec<String>,
        /// The risk the change carries now. Never lowers the item's.
        risk: Risk,
        reasons: Vec<String>,
    },
    /// GitHub settled what the item was for -- the user reviewed the pull
    /// request there, or it was closed or merged -- so it is done wherever
    /// it stands, with nothing to ship.
    Answered {
        note: String,
    },
}

impl Event {
    fn label(&self) -> &'static str {
        match self {
            Event::Dispatched => "dispatch it",
            Event::Reported(_) => "take a report",
            Event::NoReport { .. } => "note a missing report",
            Event::Verdict(_) => "take a verdict",
            Event::Shipped { .. } | Event::ShipNeedsRework { .. } | Event::ShipRefused { .. } => {
                "take a shipping result"
            }
            Event::Stop { .. } => "stop it",
            Event::Resume => "resume it",
            Event::Remedy(_) => "apply a remedy to it",
            Event::ReproChecked { .. } => "take a repro result",
            Event::Guarded { .. } => "take the guards' findings",
            Event::Answered { .. } => "close it from GitHub",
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

/// Brings an item's own copy of its line up to date where an old copy would
/// strand it. A pull request review made before its line gained a Ship stage
/// would otherwise end as Done on approval, with nothing sent to GitHub.
/// Ship goes after every existing stage, so no stage index moves.
pub fn upgrade_line(item: &mut WorkItem) {
    if item.line.id == "pr-review"
        && item.line.needs_pull_request()
        && !item.line.stages.iter().any(|s| s.kind == StageKind::Ship)
    {
        item.line.stages.push(Stage::of(StageKind::Ship));
    }
}

/// Applies `event` to `item`.
pub fn advance(item: &WorkItem, event: Event, at: Option<Timestamp>) -> Result<WorkItem, Refused> {
    if item.state.is_settled() {
        return Err(Refused(format!(
            "{} is {} already.",
            item.id,
            item.state.label().to_lowercase()
        )));
    }
    let mut next = item.clone();
    upgrade_line(&mut next);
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
        (_, Event::Stop { why, kind }) => {
            stop(&mut next, why.clone(), *kind, at);
        }

        (ItemState::Stopped { .. }, Event::Remedy(remedy)) => {
            apply_remedy(&mut next, item, remedy, at)?;
        }

        (ItemState::Stopped { .. }, Event::Resume) => {
            next.pending_effect = None;
            next.log(at, TrailKind::Resumed, "Resumed.");
            enter(&mut next, item.stage, at);
        }

        (_, Event::Verdict(Verdict::Scrap { reason })) => {
            if matches!(&item.state, ItemState::Waiting(g) if !g.before) {
                next.verdicts.push(QcVerdict {
                    stage: Some(item.stage),
                    design: Some(item.line.spec_before_gate(item.stage).is_some()),
                    at,
                    verdict: Verdict::Scrap {
                        reason: reason.clone(),
                    },
                });
            }
            next.pending_effect = None;
            next.finished_at = at;
            next.state = ItemState::Scrapped {
                reason: reason.clone(),
            };
            next.log(at, TrailKind::Scrapped, format!("Scrapped: {reason}"));
        }

        (_, Event::Answered { note }) => {
            next.pending_effect = None;
            next.doubts.clear();
            next.finished_at = at;
            next.state = ItemState::Done { note: note.clone() };
            next.log(at, TrailKind::Note, note.clone());
        }

        (ItemState::Waiting(gate), Event::Verdict(Verdict::Reroute { line, note }))
            if !gate.before =>
        {
            reroute(&mut next, item, line, note, at)?;
        }

        (ItemState::Waiting(gate), Event::Verdict(Verdict::Close { note })) if !gate.before => {
            next.verdicts.push(QcVerdict {
                stage: Some(item.stage),
                design: Some(item.line.spec_before_gate(item.stage).is_some()),
                at,
                verdict: Verdict::Close { note: note.clone() },
            });
            next.pending_effect = None;
            next.doubts.clear();
            next.finished_at = at;
            next.state = ItemState::Done { note: note.clone() };
            next.log(at, TrailKind::Verdict, note.clone());
        }

        (ItemState::Queued, Event::Dispatched) => {
            let stage = item.stage;
            let attempt = item.attempts + 1;
            let effect = match executor {
                Some(Executor::Agent) => Effect::StartRun { stage, attempt },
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
                    if item.stage_kind() == Some(StageKind::Spec) && item.issue_number().is_some() {
                        next.issue_verdict = report.issue.clone();
                    }
                    if item.stage_kind() == Some(StageKind::Spec) {
                        if let Some(feedback) = next.feedback.as_mut() {
                            feedback.check(&report.feedback).map_err(|why| {
                                Refused(format!("The feedback plan is not complete. {why}"))
                            })?;
                            feedback.plan = report.feedback.clone();
                        }
                    }
                    let reproducing = item.stage_kind() == Some(StageKind::Reproduce)
                        && !item.waives(stop::WAIVE_REPRO);
                    let repro = report
                        .repro
                        .as_deref()
                        .map(str::trim)
                        .filter(|c| !c.is_empty());
                    match (reproducing, repro) {
                        (true, Some(cmd)) => {
                            next.repro = Some(cmd.to_string());
                            next.pending_effect = Some(Effect::ConfirmRed {
                                stage: report.stage,
                                attempt: report.attempt,
                            });
                        }
                        (true, None) => again_or_stop(
                            &mut next,
                            "Reproduce reported without a repro. Report the command that \
                             runs your failing test as `repro`."
                                .into(),
                            StopKind::NoRepro,
                            at,
                        ),
                        (false, _) => {
                            if item.stage_kind().is_some_and(|k| k.builds()) {
                                next.rework = None;
                            }
                            let fixes: Vec<&str> = report
                                .fixes
                                .iter()
                                .map(|f| f.trim())
                                .filter(|f| !f.is_empty())
                                .collect();
                            let reviewing = item.stage_kind() == Some(StageKind::Review)
                                && item.line.build_stage_before(item.stage).is_some();
                            if reviewing && !fixes.is_empty() {
                                if item.repairs < item.line.repair_loops {
                                    let list: String =
                                        fixes.iter().map(|f| format!("\n- {f}")).collect();
                                    send_back(
                                        &mut next,
                                        format!(
                                            "Review asked for these to be fixed before it is \
                                             shown to the user:{list}"
                                        ),
                                        at,
                                    );
                                } else {
                                    for f in fixes {
                                        let doubt = format!("review finding left unfixed: {f}");
                                        if !next.doubts.contains(&doubt) {
                                            next.doubts.push(doubt);
                                        }
                                    }
                                    enter(&mut next, item.stage + 1, at);
                                }
                            } else {
                                enter(&mut next, item.stage + 1, at);
                            }
                        }
                    }
                }
                ReportStatus::Blocked => {
                    stop(
                        &mut next,
                        format!("The agent is blocked: {}", report.summary),
                        StopKind::Question,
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
                    StopKind::NoReport,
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

        (ItemState::Running, Event::ReproChecked { result })
            if matches!(item.pending_effect, Some(Effect::ConfirmRed { .. })) =>
        {
            next.pending_effect = None;
            let cmd = &result.cmd;
            match result.outcome {
                CheckOutcome::Failed => {
                    next.repro_red = Some(result.clone());
                    next.rework = None;
                    next.log(
                        at,
                        TrailKind::Note,
                        format!("The repro fails before the fix, as it should: `{cmd}`."),
                    );
                    enter(&mut next, item.stage + 1, at);
                }
                CheckOutcome::Passed => again_or_stop(
                    &mut next,
                    format!(
                        "The repro `{cmd}` passed before anything was fixed, so it does not \
                         show the problem. Write a test that fails because of it, and report \
                         that test's command as `repro`."
                    ),
                    StopKind::NoRepro,
                    at,
                ),
                CheckOutcome::Skipped => again_or_stop(
                    &mut next,
                    format!(
                        "The repro `{cmd}` could not be run at all. Report a command that runs \
                         in the workspace."
                    ),
                    StopKind::NoRepro,
                    at,
                ),
            }
        }

        (
            ItemState::Running,
            Event::Guarded {
                trips,
                weakened,
                risk,
                reasons,
            },
        ) if matches!(item.pending_effect, Some(Effect::StartRun { .. }))
            && item.stage_kind().is_some_and(|k| k.builds()) =>
        {
            if *risk > next.risk {
                next.risk = *risk;
            }
            for reason in reasons {
                if !next.risk_reasons.contains(reason) {
                    next.risk_reasons.push(reason.clone());
                }
            }
            if !trips.is_empty() {
                next.log(at, TrailKind::Guarded, trips.join("; "));
            }
            if !weakened.is_empty() && !item.waives(stop::WAIVE_TESTS) {
                stop(
                    &mut next,
                    format!("The change weakens the tests: {}.", weakened.join("; ")),
                    StopKind::TestWeakened,
                    at,
                );
            }
        }

        (ItemState::Waiting(gate), Event::Verdict(verdict)) if gate.before => match verdict {
            Verdict::Accept => {
                next.cleared = Some(item.stage);
                next.log(
                    at,
                    TrailKind::Verdict,
                    format!("Go-ahead given for {}.", item.stage_label()),
                );
                enter(&mut next, item.stage, at);
            }
            Verdict::Rework { note } => {
                next.cleared = Some(item.stage);
                next.rework = Some(note.clone());
                next.log(
                    at,
                    TrailKind::Verdict,
                    format!("Go-ahead given for {}, with: {note}", item.stage_label()),
                );
                enter(&mut next, item.stage, at);
            }
            Verdict::Split => {
                return Err(Refused("Splitting an order is not built yet.".into()));
            }
            Verdict::Scrap { .. } => unreachable!("handled above"),
            Verdict::Close { .. } | Verdict::Reroute { .. } => {
                return Err(Refused(
                    "Only finished work at quality control can be closed.".into(),
                ))
            }
        },

        (ItemState::Waiting(_), Event::Verdict(verdict)) => match verdict {
            Verdict::Accept => {
                next.verdicts.push(QcVerdict {
                    stage: Some(item.stage),
                    design: Some(item.line.spec_before_gate(item.stage).is_some()),
                    at,
                    verdict: verdict.clone(),
                });
                if let Some(spec) = item.line.spec_before_gate(item.stage) {
                    next.spec_approved = Some(spec);
                    next.log(at, TrailKind::Verdict, "Proposal approved.");
                } else {
                    next.log(at, TrailKind::Verdict, "Accepted.");
                }
                // A person has looked: the doubts that sent it here are settled.
                next.doubts.clear();
                enter(&mut next, item.stage + 1, at);
            }
            Verdict::Rework { note } if item.line.spec_before_gate(item.stage).is_some() => {
                // Changes asked of a proposal: the Spec revises it. That is the
                // user steering, not a failure, so no repair loop is spent.
                let spec = item.line.spec_before_gate(item.stage).unwrap_or_default();
                next.verdicts.push(QcVerdict {
                    stage: Some(item.stage),
                    design: Some(item.line.spec_before_gate(item.stage).is_some()),
                    at,
                    verdict: verdict.clone(),
                });
                next.log(at, TrailKind::Verdict, format!("Changes requested: {note}"));
                next.rework = Some(note.clone());
                next.doubts.clear();
                enter(&mut next, spec, at);
            }
            Verdict::Rework { note } => {
                let Some(build) = item.line.build_stage_before(item.stage) else {
                    return Err(Refused(format!(
                        "The {} line has no build stage to send this back to.",
                        item.line.name
                    )));
                };
                next.verdicts.push(QcVerdict {
                    stage: Some(item.stage),
                    design: Some(item.line.spec_before_gate(item.stage).is_some()),
                    at,
                    verdict: verdict.clone(),
                });
                next.log(at, TrailKind::Verdict, format!("Sent back: {note}"));
                next.rework = Some(note.clone());
                next.doubts.clear();
                enter(&mut next, build, at);
            }
            Verdict::Split => {
                return Err(Refused("Splitting an order is not built yet.".into()));
            }
            Verdict::Scrap { .. } => unreachable!("handled above"),
            Verdict::Close { .. } | Verdict::Reroute { .. } => {
                return Err(Refused(
                    "Only finished work at quality control can be closed.".into(),
                ))
            }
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
            enter(&mut next, item.stage + 1, at);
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
            stop(&mut next, why.clone(), StopKind::ShipRefused, at);
        }

        _ => return Err(refuse()),
    }

    if at.is_some() {
        next.updated_at = at;
    }
    Ok(next)
}

/// Moves a pull request's review onto the line that fixes its findings.
/// The same item carries on: its id, trail and cost stay; what belonged to
/// the review -- its run, report, checks -- does not.
fn reroute(
    next: &mut WorkItem,
    item: &WorkItem,
    line: &crate::pipeline::Pipeline,
    note: &str,
    at: Option<Timestamp>,
) -> Result<(), Refused> {
    let Some(pr) = item
        .external
        .clone()
        .filter(|_| item.line.id == "pr-review")
    else {
        return Err(Refused(
            "Only a pull request's review can be turned into its fix.".into(),
        ));
    };
    if line.id == "pr-review" {
        return Err(Refused("A fix needs a line that builds.".into()));
    }
    next.verdicts.push(QcVerdict {
        stage: Some(item.stage),
        design: Some(item.line.spec_before_gate(item.stage).is_some()),
        at,
        verdict: Verdict::Reroute {
            line: line.clone(),
            note: note.to_string(),
        },
    });
    next.log(
        at,
        TrailKind::Verdict,
        format!(
            "Fixes requested: moved from {} to {}. {note}",
            item.line.name, line.name
        ),
    );
    next.line = line.clone();
    next.external = None;
    // The base key: a fix of a re-review (`pr:o/r#4@sha`) is for the pull request.
    next.fixes = Some(crate::intake::External {
        key: pr.key.split('@').next().unwrap_or(&pr.key).to_string(),
        ..pr
    });
    next.since = None;
    next.reviewed = None;
    next.run = None;
    next.report = None;
    next.spec = None;
    next.spec_approved = None;
    next.cleared = None;
    next.checks.clear();
    next.doubts.clear();
    next.attempts = 0;
    next.repairs = 0;
    next.pending_effect = None;
    next.rework = Some(note.to_string());
    if !note.trim().is_empty() {
        next.request = format!("{}\n\nFindings to fix:\n{note}", item.request);
    }
    // Triage is done: the findings chose this line.
    let first = next
        .line
        .stages
        .iter()
        .position(|s| s.kind != StageKind::Triage)
        .unwrap_or(0);
    enter(next, first, at);
    Ok(())
}

/// Moves the item to stage `s`, walking through anything that needs no work:
/// stations not built yet, and gates the line sets to `never`.
pub fn enter(item: &mut WorkItem, s: usize, at: Option<Timestamp>) {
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
            item.finished_at = at;
            if item.landed.is_some() {
                watch(item, at);
            }
            return;
        };
        match stage.kind.executor() {
            // Watching is what happens once it has shipped, below.
            Executor::Pass if stage.kind == StageKind::Watch => item.stage += 1,
            Executor::Pass => {
                item.log(
                    at,
                    TrailKind::Skipped,
                    format!("{} is not built yet; passed through.", stage.kind),
                );
                item.stage += 1;
            }
            Executor::Gate => {
                // Answering an issue posts to GitHub, which only the user may
                // say yes to: that choice stops even on a `never` gate.
                let issue_choice = item.issue_verdict.is_some()
                    && item.issue_number().is_some()
                    && item.line.spec_before_gate(item.stage).is_some();
                if stage.gate == GatePolicy::Always || issue_choice {
                    let reasons: Vec<String> = gate::review_reasons(item)
                        .iter()
                        .map(ReviewReason::describe)
                        .collect();
                    let why = if reasons.is_empty() {
                        gate::WAITING.to_string()
                    } else {
                        reasons.join(" ")
                    };
                    let note = if reasons.is_empty() {
                        "Waiting for QC.".to_string()
                    } else {
                        format!("Waiting for QC: {why}")
                    };
                    item.log(at, TrailKind::Gated, note);
                    item.state = ItemState::Waiting(Gate {
                        why,
                        reasons,
                        before: false,
                    });
                    return;
                }
                let noted: Vec<String> = gate::review_reasons(item)
                    .iter()
                    .map(ReviewReason::describe)
                    .collect();
                let mut note = "No review: this line's QC gate is set to never.".to_string();
                if !noted.is_empty() {
                    note = format!("{note} {}", noted.join(" "));
                }
                item.log(at, TrailKind::Skipped, note);
                item.stage += 1;
            }
            Executor::Agent | Executor::Ship => {
                item.state = ItemState::Queued;
                item.log(at, TrailKind::Entered, format!("At {}.", stage.kind));
                return;
            }
        }
    }
}

/// Starts watching shipped work for escapes, for its line's window.
fn watch(item: &mut WorkItem, at: Option<Timestamp>) {
    let window = item.line.watch_window();
    item.outcome = Some(WatchOutcome::Watching {
        until: at.map(|t| Timestamp(t.0 + window)),
    });
    item.log(
        at,
        TrailKind::Note,
        format!(
            "Watching for {} for a revert, a reopened issue or a red build.",
            span(window)
        ),
    );
}

/// A span of milliseconds the way a person says it: `48h`, `90m`, `3d`.
pub fn span(ms: i64) -> String {
    const MIN: i64 = 60 * 1000;
    const HOUR: i64 = 60 * MIN;
    if ms % HOUR != 0 {
        format!("{}m", ms / MIN)
    } else if ms % (24 * HOUR) == 0 && ms > 48 * HOUR {
        format!("{}d", ms / (24 * HOUR))
    } else {
        format!("{}h", ms / HOUR)
    }
}

/// Records that shipped work escaped: it was reverted, its issue reopened,
/// CI went red on it, or the user said so. `None` if it did not ship or has
/// escaped already.
pub fn escape(item: &WorkItem, signal: &str, at: Option<Timestamp>) -> Option<WorkItem> {
    if !matches!(item.state, ItemState::Shipped { .. })
        || matches!(item.outcome, Some(WatchOutcome::Escaped { .. }))
    {
        return None;
    }
    let mut next = item.clone();
    next.outcome = Some(WatchOutcome::Escaped {
        at,
        signal: signal.to_string(),
    });
    next.log(at, TrailKind::Note, format!("Escaped: {signal}"));
    if at.is_some() {
        next.updated_at = at;
    }
    Some(next)
}

/// Closes the watch on shipped work whose window has passed with nothing
/// wrong. `None` if it is not being watched or its window is still open.
pub fn close_watch(item: &WorkItem, now: Timestamp) -> Option<WorkItem> {
    let Some(WatchOutcome::Watching { until }) = item.outcome else {
        return None;
    };
    if until.is_some_and(|u| u > now) {
        return None;
    }
    let mut next = item.clone();
    next.outcome = Some(WatchOutcome::Verified { at: Some(now) });
    next.log(
        Some(now),
        TrailKind::Note,
        "Verified: the watch window closed with nothing wrong.",
    );
    next.updated_at = Some(now);
    Some(next)
}

fn stop(item: &mut WorkItem, why: String, kind: StopKind, at: Option<Timestamp>) {
    item.pending_effect = None;
    item.waiting_on = None;
    item.doing = None;
    item.log(at, TrailKind::Stopped, why.clone());
    if let Some(entry) = item.trail.last_mut() {
        entry.stop = Some(kind);
    }
    item.state = ItemState::Stopped { why, kind };
}

/// Starts the agent stage again with `why` as its note, unless it has had all
/// its attempts, in which case the item stops as `kind`.
fn again_or_stop(item: &mut WorkItem, why: String, kind: StopKind, at: Option<Timestamp>) {
    item.pending_effect = None;
    if item.attempts >= MOST_ATTEMPTS {
        let tries = item.attempts;
        stop(item, format!("{why} (Tried {tries} times.)"), kind, at);
    } else {
        item.log(
            at,
            TrailKind::Note,
            format!("{why} It will be started again."),
        );
        item.rework = Some(why);
        item.state = ItemState::Queued;
    }
}

/// The user's remedy for a stop: checked against what [`stop::remedies`]
/// offers for this item, then carried out.
fn apply_remedy(
    next: &mut WorkItem,
    item: &WorkItem,
    remedy: &Remedy,
    at: Option<Timestamp>,
) -> Result<(), Refused> {
    let Some(kind) = item.stop_kind() else {
        return Err(Refused(format!("{} is not stopped.", item.id)));
    };
    let Some(offered) = stop::remedies(item)
        .into_iter()
        .find(|o| o.kind == remedy.kind)
    else {
        return Err(Refused(format!(
            "That remedy is not one for a \"{}\" stop at {}.",
            kind.label(),
            item.stage_label()
        )));
    };
    let text = remedy.text.trim().to_string();
    if offered.asks.is_some() && text.is_empty() {
        return Err(Refused(format!(
            "\"{}\" needs a few words: {}",
            offered.label,
            offered.asks.unwrap_or_default()
        )));
    }
    next.pending_effect = None;
    next.waiting_on = None;
    next.doing = None;
    match remedy.kind {
        RemedyKind::Retry => {
            next.log(at, TrailKind::Remedied, format!("{}.", offered.label));
            enter(next, item.stage, at);
        }
        RemedyKind::Answer => {
            next.log(
                at,
                TrailKind::Remedied,
                format!("{}: {text}", offered.label),
            );
            next.rework = Some(text);
            enter(next, item.stage, at);
        }
        RemedyKind::SendBack => {
            let Some(build) = item.line.build_stage_before(item.stage) else {
                return Err(Refused(
                    "There is no build stage to send it back to.".into(),
                ));
            };
            next.log(
                at,
                TrailKind::Remedied,
                format!("Sent back to {}: {text}", item.line.stages[build].kind),
            );
            next.repairs = 0;
            next.rework = Some(text);
            enter(next, build, at);
        }
        RemedyKind::AllowOnce => {
            let Some(rule) = kind.waiver() else {
                return Err(Refused("There is no rule to waive for this stop.".into()));
            };
            if !next.waives(rule) {
                next.waived.push(rule.to_string());
            }
            next.log(at, TrailKind::Remedied, format!("Allowed by you: {text}"));
            if kind == StopKind::NoRepro {
                let doubt = format!("no failing repro was kept (allowed: {text})");
                if !next.doubts.contains(&doubt) {
                    next.doubts.push(doubt);
                }
                next.rework = None;
                enter(next, item.stage + 1, at);
            } else {
                enter(next, item.stage, at);
            }
        }
        RemedyKind::OwnNetwork => {
            next.isolation = Some(
                next.isolation
                    .unwrap_or_default()
                    .at_least(crate::Isolation::Isolated),
            );
            next.log(
                at,
                TrailKind::Remedied,
                "Given a network of its own; its ports are its own now.",
            );
            enter(next, item.stage, at);
        }
        RemedyKind::Scrap => {
            next.finished_at = at;
            next.state = ItemState::Scrapped {
                reason: text.clone(),
            };
            next.log(at, TrailKind::Scrapped, format!("Scrapped: {text}"));
        }
    }
    Ok(())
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
            StopKind::RepairLoopExhausted,
            at,
        ),
        None => stop(item, why, StopKind::RepairLoopExhausted, at),
    }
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

/// The seven places the floor shows work standing, in the order every line
/// walks them. Every stage of every line falls into one of them; a line that
/// skips one (only a feature change has an agent review) walks past it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Station {
    /// Incoming work being classified and routed to a line.
    Triage,
    /// An agent designs the change and writes it up as a proposal.
    Design,
    /// The user reviews the design: approve, or send back with notes.
    DesignQc,
    /// An agent builds what the design said: reproducing, building, integrating.
    Build,
    /// Another agent reviews the change; real findings go back to Build.
    AgentReview,
    /// The user sees the finished work and approves or rejects shipping it.
    ShipQc,
    /// The last check and the merge queue.
    Ship,
}

impl Station {
    pub const ALL: [Station; 7] = [
        Station::Triage,
        Station::Design,
        Station::DesignQc,
        Station::Build,
        Station::AgentReview,
        Station::ShipQc,
        Station::Ship,
    ];

    pub fn key(&self) -> &'static str {
        match self {
            Station::Triage => "triage",
            Station::Design => "design",
            Station::DesignQc => "design-qc",
            Station::Build => "build",
            Station::AgentReview => "review",
            Station::ShipQc => "ship-qc",
            Station::Ship => "ship",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Station::Triage => "Triage",
            Station::Design => "Design",
            Station::DesignQc => "Design QC",
            Station::Build => "Build",
            Station::AgentReview => "Agent review",
            Station::ShipQc => "Ship QC",
            Station::Ship => "Ship",
        }
    }

    /// Whether the user, not an agent, works this station.
    pub fn is_gate(&self) -> bool {
        matches!(self, Station::DesignQc | Station::ShipQc)
    }

    /// Which station a stage kind stands at while its work is in progress.
    /// A QC stage is Ship QC here; [`Station::of_line_stage`] tells the
    /// design gate apart by where it stands on its line.
    pub fn of_stage(kind: StageKind) -> Station {
        match kind {
            StageKind::Triage => Station::Triage,
            StageKind::Spec => Station::Design,
            StageKind::Reproduce | StageKind::Build | StageKind::Integrate => Station::Build,
            StageKind::Review => Station::AgentReview,
            StageKind::Qc => Station::ShipQc,
            StageKind::Ship | StageKind::Watch => Station::Ship,
        }
    }

    /// The station stage `index` of `line` stands at: a QC gate before the
    /// line's first building stage is Design QC.
    pub fn of_line_stage(line: &crate::pipeline::Pipeline, index: usize) -> Option<Station> {
        let kind = line.stages.get(index)?.kind;
        let first_build = line
            .stages
            .iter()
            .position(|s| s.kind.builds() || s.kind == StageKind::Reproduce)
            .unwrap_or(usize::MAX);
        Some(match kind {
            StageKind::Qc if index < first_build && line.builds() => Station::DesignQc,
            k => Station::of_stage(k),
        })
    }
}

/// The floor station an item stands at, or `None` once it is settled.
///
/// Anything waiting on the user or stopped stands at the QC station on its
/// side of Build -- Design QC before it, Ship QC after -- except a ship gate,
/// which is the last check and stays in Ship.
pub fn station_of(item: &WorkItem) -> Option<Station> {
    if item.state.is_settled() {
        return None;
    }
    let at = Station::of_line_stage(&item.line, item.stage)?;
    Some(match &item.state {
        ItemState::Waiting(_) | ItemState::Stopped { .. } => match at {
            Station::Ship | Station::DesignQc | Station::ShipQc => at,
            s if s < Station::Build => Station::DesignQc,
            _ => Station::ShipQc,
        },
        _ => at,
    })
}

/// Where work on `line` comes from, as the floor's flow map says it: the
/// intake sources that can start it.
pub fn intake_of(line: &crate::pipeline::Pipeline) -> &'static str {
    if line.needs_pull_request() {
        "Pull requests"
    } else {
        "Issues and manual requests"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{GatePolicy, Pipeline};
    use crate::work::WorkItemId;
    use crate::work::{IssueRecommendation, IssueVerdict};
    use crate::{CityId, Isolation};

    const AT: Option<Timestamp> = Some(Timestamp(1));

    #[test]
    fn each_built_in_line_names_where_its_work_comes_from() {
        assert_eq!(intake_of(&Pipeline::pr_review()), "Pull requests");
        assert_eq!(
            intake_of(&Pipeline::bug_fix()),
            "Issues and manual requests"
        );
    }

    #[test]
    fn every_stage_falls_into_one_of_seven_stations() {
        assert_eq!(Station::of_stage(StageKind::Triage), Station::Triage);
        assert_eq!(Station::of_stage(StageKind::Spec), Station::Design);
        for k in [StageKind::Reproduce, StageKind::Build, StageKind::Integrate] {
            assert_eq!(Station::of_stage(k), Station::Build);
        }
        assert_eq!(Station::of_stage(StageKind::Review), Station::AgentReview);
        assert_eq!(Station::of_stage(StageKind::Qc), Station::ShipQc);
        assert_eq!(Station::of_stage(StageKind::Watch), Station::Ship);
    }

    #[test]
    fn every_built_in_line_walks_the_stations_in_order() {
        for line in Pipeline::built_ins() {
            let walked: Vec<Station> = (0..line.stages.len())
                .filter_map(|i| Station::of_line_stage(&line, i))
                .collect();
            assert!(
                walked.windows(2).all(|w| w[0] <= w[1]),
                "{} goes backwards: {walked:?}",
                line.id
            );
        }
        let feature = Pipeline::feature();
        let walked: Vec<Station> = (0..feature.stages.len())
            .filter_map(|i| Station::of_line_stage(&feature, i))
            .collect();
        assert_eq!(walked, Station::ALL.to_vec());
    }

    #[test]
    fn an_item_needing_the_user_stands_at_the_qc_on_its_side_of_build() {
        let mut i = item(Pipeline::bug_fix(), 1);
        assert_eq!(station_of(&i), Some(Station::Build));
        i.state = ItemState::Stopped {
            why: "red".into(),
            kind: Default::default(),
        };
        assert_eq!(station_of(&i), Some(Station::ShipQc));
        i.stage = 1;
        assert_eq!(station_of(&i), Some(Station::DesignQc));
        i.state = ItemState::Scrapped {
            reason: "no".into(),
        };
        assert_eq!(station_of(&i), None);
    }

    #[test]
    fn a_pull_request_review_is_agent_review_work() {
        let mut i = item(Pipeline::pr_review(), 2);
        i.stage = i
            .line
            .stages
            .iter()
            .position(|s| s.kind == StageKind::Review)
            .unwrap();
        i.state = ItemState::Running;
        assert_eq!(station_of(&i), Some(Station::AgentReview));
        i.stage += 1;
        i.state = ItemState::Waiting(Gate::default());
        assert_eq!(station_of(&i), Some(Station::ShipQc));
    }

    fn item(line: Pipeline, n: u64) -> WorkItem {
        let mut item = WorkItem::new(
            WorkItemId::numbered(n),
            CityId::new("web"),
            "The date picker shows the wrong month",
            line,
            AT,
        );
        enter(&mut item, 0, AT);
        // Past the proposal and its gate, unapproved: these tests are about
        // the stages after it. The spec tests below walk through it.
        if let Some(spec) = item.line.spec_before_gate(item.stage + 1) {
            enter(&mut item, spec + 2, AT);
        }
        item
    }

    fn go(item: &WorkItem, event: Event) -> WorkItem {
        advance(item, event, AT).unwrap_or_else(|e| panic!("{e}"))
    }

    fn report(item: &WorkItem, status: ReportStatus) -> Event {
        Event::Reported(StageReport {
            stage: item.stage,
            attempt: item.attempts,
            status,
            summary: "done".into(),
            evidence: vec![],
            repro: None,
            fixes: vec![],
            issue: None,
            feedback: Vec::new(),
            screenshots: Vec::new(),
        })
    }

    #[test]
    fn only_a_pull_requests_review_at_qc_can_be_rerouted() {
        let reroute = Event::Verdict(Verdict::Reroute {
            line: Pipeline::bug_fix(),
            note: "x".into(),
        });
        // An ordinary line at QC: not a review, nothing to reroute.
        let at_qc = to_qc(1);
        assert!(advance(&at_qc, reroute.clone(), AT).is_err());
        // A PR review not yet at QC.
        let i = item(Pipeline::pr_review(), 1);
        assert!(advance(&i, reroute, AT).is_err());
    }

    const REPRO: &str = "cargo test date_picker_month";

    fn repro_result(outcome: CheckOutcome) -> CheckResult {
        CheckResult {
            name: "repro".into(),
            cmd: REPRO.into(),
            outcome,
            log: None,
            millis: 0,
        }
    }

    /// Reproduce reports a repro, and it fails before the fix.
    fn reproduced(i: &WorkItem) -> WorkItem {
        assert_eq!(i.stage_kind(), Some(StageKind::Reproduce));
        let i = go(i, Event::Dispatched);
        let i = go(
            &i,
            Event::Reported(StageReport {
                repro: Some(REPRO.into()),
                ..report_of(&i)
            }),
        );
        assert!(matches!(i.pending_effect, Some(Effect::ConfirmRed { .. })));
        go(
            &i,
            Event::ReproChecked {
                result: repro_result(CheckOutcome::Failed),
            },
        )
    }

    fn report_of(item: &WorkItem) -> StageReport {
        match report(item, ReportStatus::Done) {
            Event::Reported(r) => r,
            _ => unreachable!(),
        }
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
    /// build report.
    fn to_qc(n: u64) -> WorkItem {
        let i = item(Pipeline::bug_fix(), n);
        assert_eq!(i.stage_kind(), Some(StageKind::Reproduce));
        assert_eq!(i.state, ItemState::Queued);
        let i = reproduced(&i);
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        assert_eq!(i.repro.as_deref(), Some(REPRO));
        let i = go(&i, Event::Dispatched);
        go(&i, report(&i, ReportStatus::Done))
    }

    /// A fresh order at its proposal gate: Spec has reported.
    fn at_spec_gate(line: Pipeline) -> WorkItem {
        let mut i = WorkItem::new(WorkItemId::numbered(70), CityId::new("web"), "t", line, AT);
        enter(&mut i, 0, AT);
        assert_eq!(i.stage_kind(), Some(StageKind::Spec));
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert!(matches!(i.state, ItemState::Waiting(_)));
        i
    }

    /// Feedback on the user's own pull request: Design must plan an answer
    /// to every open comment, and the plan waits at the gate after it.
    #[test]
    fn a_feedback_plan_must_be_whole_and_waits_for_the_user() {
        use crate::feedback::{CommentPlan, Feedback, FeedbackAction, OpenComment};
        let mut i = WorkItem::new(
            WorkItemId::numbered(71),
            CityId::new("web"),
            "t",
            Pipeline::pr_feedback(),
            AT,
        );
        i.feedback = Some(Feedback {
            open: vec![OpenComment {
                id: "T1".into(),
                thread: true,
                location: "a.rs:1".into(),
                author: "bob".into(),
                said: "rename".into(),
            }],
            plan: vec![],
            posted: vec![],
        });
        enter(&mut i, 0, AT);
        assert_eq!(i.stage_kind(), Some(StageKind::Spec));
        let i = go(&i, Event::Dispatched);
        assert!(advance(&i, report(&i, ReportStatus::Done), AT).is_err());
        let Event::Reported(mut r) = report(&i, ReportStatus::Done) else {
            unreachable!()
        };
        r.feedback = vec![CommentPlan {
            id: "T1".into(),
            action: FeedbackAction::Reply,
            reply: "Done.".into(),
            fix: String::new(),
            resolve: true,
            post: true,
        }];
        let i = go(&i, Event::Reported(r));
        assert!(i.awaits_feedback_decision());
        assert!(!i.feedback.as_ref().unwrap().needs_build());
        let i = go(
            &i,
            Event::Answered {
                note: "posted".into(),
            },
        );
        assert!(matches!(i.state, ItemState::Done { .. }));
    }

    #[test]
    fn every_line_stops_for_its_proposal_and_takes_changes_back_to_spec() {
        for line in Pipeline::built_ins()
            .into_iter()
            .filter(|l| !l.needs_pull_request())
        {
            let i = at_spec_gate(line);
            let i = go(
                &i,
                Event::Verdict(Verdict::Rework {
                    note: "cover the empty case".into(),
                }),
            );
            assert_eq!(i.stage_kind(), Some(StageKind::Spec));
            assert_eq!(i.rework.as_deref(), Some("cover the empty case"));
            assert_eq!(i.repairs, 0, "a revision spends no repair loop");
            assert!(i.spec_approved.is_none());
            let v = i.verdicts.last().expect("the verdict is kept");
            assert_eq!(
                v.design,
                Some(true),
                "a proposal's verdict is a design verdict"
            );
            assert!(v.stage.is_some());
        }
    }

    fn issue_item(line: Pipeline) -> WorkItem {
        let mut i = WorkItem::new(WorkItemId::numbered(71), CityId::new("docs"), "t", line, AT);
        i.external = Some(crate::intake::External {
            key: "issue:o/docs#9".into(),
            number: 9,
            url: "https://github.com/o/docs/issues/9".into(),
        });
        enter(&mut i, 0, AT);
        go(&i, Event::Dispatched)
    }

    fn answer(recommendation: IssueRecommendation) -> IssueVerdict {
        IssueVerdict {
            recommendation,
            reason: "Wrong repo.".into(),
            comment: "Please file this at o/tech.".into(),
            close: true,
        }
    }

    #[test]
    fn designs_issue_verdict_waits_for_the_user_even_at_a_never_gate() {
        let mut line = Pipeline::change();
        line.stages[2].gate = GatePolicy::Never;
        let i = issue_item(line);
        let verdict = answer(IssueRecommendation::Comment);
        let i = go(
            &i,
            Event::Reported(StageReport {
                issue: Some(verdict.clone()),
                ..report_of(&i)
            }),
        );
        assert!(matches!(i.state, ItemState::Waiting(_)), "{:?}", i.state);
        assert_eq!(i.issue_verdict, Some(verdict));
        assert!(i.awaits_issue_decision());

        // Comment: answered and finished, nothing built.
        let done = go(
            &i,
            Event::Answered {
                note: "Commented on issue #9.".into(),
            },
        );
        assert!(matches!(done.state, ItemState::Done { .. }));
        // Fix: the ordinary approval, on to Build.
        let fix = go(&i, Event::Verdict(Verdict::Accept));
        assert_eq!(fix.stage_kind(), Some(StageKind::Build));
    }

    #[test]
    fn an_issue_verdict_is_ignored_off_an_issue() {
        let mut line = Pipeline::change();
        line.stages[2].gate = GatePolicy::Never;
        let mut i = WorkItem::new(WorkItemId::numbered(72), CityId::new("web"), "t", line, AT);
        enter(&mut i, 0, AT);
        let i = go(&i, Event::Dispatched);
        let i = go(
            &i,
            Event::Reported(StageReport {
                issue: Some(answer(IssueRecommendation::Fix)),
                ..report_of(&i)
            }),
        );
        assert!(i.issue_verdict.is_none());
        assert_eq!(
            i.stage_kind(),
            Some(StageKind::Build),
            "the never gate is walked"
        );
    }

    #[test]
    fn an_approved_proposal_runs_to_ship_through_a_never_gate() {
        let mut line = Pipeline::change();
        line.stages[4].gate = GatePolicy::Never;
        let i = at_spec_gate(line);
        let i = go(&i, Event::Verdict(Verdict::Accept));
        assert_eq!(i.spec_approved, Some(1));
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Ship), "{:?}", i.state);
    }

    /// An `always` gate says nothing about the line's rule; only real
    /// reasons are listed.
    #[test]
    fn an_always_gate_lists_only_real_reasons() {
        let i = go(
            &at_spec_gate(Pipeline::change()),
            Event::Verdict(Verdict::Accept),
        );
        let i = go(&i, Event::Dispatched);
        let mut doubted = i.clone();
        let i = go(&i, report(&i, ReportStatus::Done));
        let ItemState::Waiting(g) = &i.state else {
            panic!("{:?}", i.state)
        };
        assert_eq!(g.why, gate::WAITING);
        assert!(g.reasons.is_empty());
        doubted.doubts.push("the tests are thin".into());
        let i = go(&doubted, report(&doubted, ReportStatus::Done));
        let ItemState::Waiting(g) = &i.state else {
            panic!("{:?}", i.state)
        };
        assert_eq!(g.reasons, ["Not certain: the tests are thin."]);
    }

    /// A `never` gate passes even with a doubt; the doubt goes on the trail.
    #[test]
    fn a_never_gate_passes_a_doubt_and_notes_it() {
        let mut line = Pipeline::change();
        line.stages[4].gate = GatePolicy::Never;
        let i = go(&at_spec_gate(line), Event::Verdict(Verdict::Accept));
        let mut i = go(&i, Event::Dispatched);
        i.doubts.push("the tests are thin".into());
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Ship));
        assert!(i
            .trail
            .iter()
            .any(|t| t.note.contains("the tests are thin")));
    }

    /// An item stored when gates could be `Policy` reads that as `Always`.
    #[test]
    fn a_stored_policy_gate_reads_as_always() {
        let g: GatePolicy = serde_json::from_str("\"Policy\"").unwrap();
        assert_eq!(g, GatePolicy::Always);
    }

    /// WO-126: which reviews an item gets is fixed by its line. After the
    /// proposal is approved, the work still stops at Ship QC.
    #[test]
    fn every_line_stops_at_ship_qc_after_its_proposal_is_approved() {
        for line in Pipeline::built_ins()
            .into_iter()
            .filter(|l| !l.needs_pull_request())
        {
            let name = line.name.clone();
            let i = at_spec_gate(line);
            let mut i = go(&i, Event::Verdict(Verdict::Accept));
            for _ in 0..10 {
                match i.stage_kind() {
                    Some(StageKind::Qc) | Some(StageKind::Ship) | None => break,
                    Some(StageKind::Reproduce) => i = reproduced(&i),
                    _ => {
                        let d = go(&i, Event::Dispatched);
                        i = go(&d, report(&d, ReportStatus::Done));
                    }
                }
            }
            assert_eq!(
                i.stage_kind(),
                Some(StageKind::Qc),
                "{name}: skipped Ship QC, trail: {:?}",
                i.trail.iter().map(|t| t.note.clone()).collect::<Vec<_>>()
            );
            assert!(matches!(i.state, ItemState::Waiting(_)), "{name}");
        }
    }

    #[test]
    fn an_approved_proposal_still_stops_at_qc_on_a_doubt() {
        let i = at_spec_gate(Pipeline::change());
        let i = go(&i, Event::Verdict(Verdict::Accept));
        let mut i = go(&i, Event::Dispatched);
        i.doubts.push("the tests are thin".into());
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert!(matches!(i.state, ItemState::Waiting(_)));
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

    fn shipped(i: &WorkItem) -> WorkItem {
        let i = go(i, Event::Dispatched);
        go(
            &i,
            Event::Shipped {
                commit: "abc123456".into(),
                into: "main".into(),
            },
        )
    }

    #[test]
    fn verdicts_are_kept_and_shipping_starts_the_watch() {
        let i = to_qc(1);
        let i = go(
            &i,
            Event::Verdict(Verdict::Rework {
                note: "Handle February".into(),
            }),
        );
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        let i = go(&i, Event::Verdict(Verdict::Accept));
        assert_eq!(i.verdicts.len(), 2);
        assert!(matches!(i.verdicts[0].verdict, Verdict::Rework { .. }));
        let i = shipped(&i);
        let until = Timestamp(1 + crate::pipeline::DEFAULT_WATCH);
        assert_eq!(
            i.outcome,
            Some(WatchOutcome::Watching { until: Some(until) })
        );
        assert!(i.trail.last().unwrap().note.contains("48h"));

        assert!(close_watch(&i, Timestamp(until.0 - 1)).is_none());
        let verified = close_watch(&i, until).unwrap();
        assert_eq!(
            verified.outcome,
            Some(WatchOutcome::Verified { at: Some(until) })
        );

        // An escape is taken while watching or after, but only once.
        let escaped = escape(&verified, "reverted in def456", AT).unwrap();
        assert!(matches!(
            escaped.outcome,
            Some(WatchOutcome::Escaped { .. })
        ));
        assert!(escape(&escaped, "again", AT).is_none());
        assert!(escape(&to_qc(2), "not shipped", AT).is_none());
    }

    #[test]
    fn a_watch_stage_sets_the_window() {
        let mut line = Pipeline::change();
        for s in &mut line.stages {
            s.gate = GatePolicy::Never;
        }
        let mut watch = crate::pipeline::Stage::of(StageKind::Watch);
        watch.window = Some("90m".into());
        line.stages.push(watch);
        let i = item(line, 1);
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        let i = shipped(&i);
        assert!(matches!(i.state, ItemState::Shipped { .. }));
        assert_eq!(
            i.outcome,
            Some(WatchOutcome::Watching {
                until: Some(Timestamp(1 + 90 * 60 * 1000))
            })
        );
        assert!(!i
            .trail
            .iter()
            .any(|t| t.note.contains("not built yet") && t.note.starts_with("Watch")));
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
        let mut i = to_qc(1);
        for repair in 1..=2 {
            i = go(&i, Event::Verdict(Verdict::Accept));
            assert_eq!(i.stage_kind(), Some(StageKind::Ship));
            i = go(&i, Event::Dispatched);
            i = go(
                &i,
                Event::ShipNeedsRework {
                    why: "It conflicts with main.".into(),
                    results: vec![],
                },
            );
            assert_eq!(i.stage_kind(), Some(StageKind::Build));
            assert_eq!(i.repairs, repair);
            assert!(i.rework.as_deref().unwrap().contains("conflicts"));
            // Build starts again at attempt 1, so the last Build's report
            // must not be mistaken for this one's.
            let again = go(&i, Event::Dispatched);
            assert_eq!(again.attempts, 1);
            assert_eq!(again.report, None);
            i = go(&again, report(&again, ReportStatus::Done));
        }
        i = go(&i, Event::Verdict(Verdict::Accept));
        i = go(&i, Event::Dispatched);
        i = go(
            &i,
            Event::ShipNeedsRework {
                why: "It conflicts with main.".into(),
                results: vec![],
            },
        );
        assert_eq!(stop_kind(&i), StopKind::RepairLoopExhausted);
        assert_eq!(i.stage_kind(), Some(StageKind::Ship));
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
        assert!(advance(&i, Event::Dispatched, AT).is_err());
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
            repro: None,
            fixes: vec![],
            issue: None,
            feedback: Vec::new(),
            screenshots: Vec::new(),
        });
        assert!(advance(&i, stale, AT).is_err());
        let done = report(&i, ReportStatus::Done);
        let after = go(&i, done.clone());
        // The second report for the same attempt finds the item moved on.
        assert!(advance(&after, done, AT).is_err());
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

    #[test]
    fn a_review_line_ships_on_accept_and_closes_without_shipping() {
        let i = item(Pipeline::pr_review(), 1);
        let i = go(&i, Event::Dispatched);
        let at_qc = go(&i, report(&i, ReportStatus::Done));
        assert!(matches!(at_qc.state, ItemState::Waiting(_)));

        // Accepting it is approving and merging it: on to Ship.
        let i = go(&at_qc, Event::Verdict(Verdict::Accept));
        assert_eq!(i.stage_kind(), Some(StageKind::Ship));

        // Filing comments, or turning it into a fix, closes it there.
        let i = go(
            &at_qc,
            Event::Verdict(Verdict::Close {
                note: "Reviewed on GitHub.".into(),
            }),
        );
        assert_eq!(
            i.state,
            ItemState::Done {
                note: "Reviewed on GitHub.".into()
            }
        );
        assert!(matches!(
            i.verdicts.last().map(|v| &v.verdict),
            Some(Verdict::Close { .. })
        ));
    }

    #[test]
    fn github_can_close_an_item_wherever_it_stands() {
        let i = go(&item(Pipeline::pr_review(), 1), Event::Dispatched);
        let note = "Closed on GitHub.".to_string();
        let done = go(&i, Event::Answered { note: note.clone() });
        assert_eq!(done.state, ItemState::Done { note });
        assert!(done.pending_effect.is_none());
        assert!(advance(
            &done,
            Event::Answered {
                note: "again".into()
            },
            AT
        )
        .is_err());
    }

    #[test]
    fn only_finished_work_at_qc_can_be_closed() {
        let close = Event::Verdict(Verdict::Close { note: "x".into() });
        let i = item(Pipeline::pr_review(), 1);
        assert!(advance(&i, close.clone(), AT).is_err());
    }

    #[test]
    fn events_out_of_place_are_refused() {
        let i = item(Pipeline::bug_fix(), 1);
        assert!(advance(&i, Event::Verdict(Verdict::Accept), AT).is_err());
        assert!(advance(
            &i,
            Event::Shipped {
                commit: "abc".into(),
                into: "main".into(),
            },
            AT
        )
        .is_err());
    }

    fn stop_kind(i: &WorkItem) -> StopKind {
        match &i.state {
            ItemState::Stopped { kind, .. } => *kind,
            other => panic!("not stopped: {other:?}"),
        }
    }

    fn remedy(i: &WorkItem, kind: RemedyKind, text: &str) -> WorkItem {
        go(i, Event::Remedy(Remedy::new(kind, text)))
    }

    /// Reproduce reports with no repro, every attempt.
    fn without_repro(mut i: WorkItem) -> WorkItem {
        for _ in 0..MOST_ATTEMPTS {
            i = go(&i, Event::Dispatched);
            i = go(&i, report(&i, ReportStatus::Done));
        }
        i
    }

    #[test]
    fn a_repro_that_passes_before_the_fix_is_tried_again_then_stops() {
        let mut i = item(Pipeline::bug_fix(), 1);
        for attempt in 1..=MOST_ATTEMPTS {
            i = go(&i, Event::Dispatched);
            i = go(
                &i,
                Event::Reported(StageReport {
                    repro: Some(REPRO.into()),
                    ..report_of(&i)
                }),
            );
            i = go(
                &i,
                Event::ReproChecked {
                    result: repro_result(CheckOutcome::Passed),
                },
            );
            if attempt < MOST_ATTEMPTS {
                assert_eq!(i.state, ItemState::Queued);
                assert!(i.rework.as_deref().unwrap().contains("passed before"));
            }
        }
        assert_eq!(stop_kind(&i), StopKind::NoRepro);
        assert_eq!(i.trail.last().unwrap().stop, Some(StopKind::NoRepro));
    }

    #[test]
    fn no_repro_can_be_waived_once() {
        let i = without_repro(item(Pipeline::bug_fix(), 1));
        assert_eq!(stop_kind(&i), StopKind::NoRepro);
        let i = remedy(
            &i,
            RemedyKind::AllowOnce,
            "The flaky test is being replaced.",
        );
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        assert!(i.waives(stop::WAIVE_REPRO));
        assert!(!i.doubts.is_empty(), "QC should hear there was no repro");
        assert!(i.trail.iter().any(|t| t.kind == TrailKind::Remedied));
    }

    #[test]
    fn an_answer_goes_back_to_the_agent() {
        let i = item(Pipeline::bug_fix(), 1);
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Blocked));
        assert_eq!(stop_kind(&i), StopKind::Question);
        assert!(
            advance(&i, Event::Remedy(Remedy::new(RemedyKind::Answer, " ")), AT).is_err(),
            "an answer needs words"
        );
        let i = remedy(&i, RemedyKind::Answer, "The month is zero-based.");
        assert_eq!(i.state, ItemState::Queued);
        assert_eq!(i.stage_kind(), Some(StageKind::Reproduce));
        assert!(i.rework.as_deref().unwrap().contains("zero-based"));
    }

    #[test]
    fn a_remedy_not_offered_is_refused() {
        let i = item(Pipeline::bug_fix(), 1);
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Blocked));
        // Nothing has been built yet, so there is nothing to send back.
        assert!(advance(
            &i,
            Event::Remedy(Remedy::new(RemedyKind::SendBack, "x")),
            AT
        )
        .is_err());
        // And a remedy is only for a stopped item.
        let running = go(&item(Pipeline::bug_fix(), 2), Event::Dispatched);
        assert!(advance(
            &running,
            Event::Remedy(Remedy::new(RemedyKind::Retry, "")),
            AT
        )
        .is_err());
    }

    /// An item running at the Review stage of `line`.
    fn at_review(line: Pipeline) -> WorkItem {
        let mut i = item(line, 1);
        let r = i
            .line
            .stages
            .iter()
            .position(|s| s.kind == StageKind::Review)
            .unwrap();
        enter(&mut i, r, AT);
        go(&i, Event::Dispatched)
    }

    fn reviewed(i: &WorkItem, fixes: &[&str]) -> WorkItem {
        go(
            i,
            Event::Reported(StageReport {
                fixes: fixes.iter().map(|f| f.to_string()).collect(),
                issue: None,
                ..report_of(i)
            }),
        )
    }

    #[test]
    fn review_findings_go_back_to_build_and_are_reviewed_again() {
        let i = at_review(Pipeline::feature());
        let i = reviewed(&i, &["src/a.rs:3 unwraps user input"]);
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        assert_eq!(i.state, ItemState::Queued);
        assert_eq!(i.repairs, 1);
        assert!(i.rework.as_deref().unwrap().contains("src/a.rs:3"));
        // Fixed, checked again, then reviewed clean: now it reaches QC.
        let i = go(&i, Event::Dispatched);
        let i = go(&i, report(&i, ReportStatus::Done));
        assert_eq!(i.stage_kind(), Some(StageKind::Review));
        let i = go(&i, Event::Dispatched);
        let i = reviewed(&i, &[]);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
    }

    #[test]
    fn a_clean_review_goes_straight_to_qc() {
        let i = reviewed(&at_review(Pipeline::feature()), &["  "]);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert_eq!(i.repairs, 0);
    }

    #[test]
    fn spent_repairs_take_review_findings_to_qc_as_doubts() {
        let mut i = at_review(Pipeline::feature());
        i.repairs = i.line.repair_loops;
        let i = reviewed(&i, &["src/a.rs:3 unwraps user input"]);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert!(!matches!(i.state, ItemState::Stopped { .. }));
        assert!(i.doubts.iter().any(|d| d.contains("src/a.rs:3")));
    }

    #[test]
    fn a_pull_request_review_hands_its_findings_to_the_user() {
        let i = reviewed(&at_review(Pipeline::pr_review()), &["src/a.rs:3 bug"]);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        assert_eq!(i.repairs, 0);
    }

    /// WO-125: an order made before the review line gained Ship carries a
    /// copy of the line without it. Approving it must not quietly end it as
    /// Done with nothing sent to GitHub.
    #[test]
    fn approving_an_old_pull_request_review_never_ends_it_without_merging() {
        let mut old = at_review(Pipeline::pr_review());
        old.line.stages.retain(|s| s.kind != StageKind::Ship);
        let i = reviewed(&old, &["src/a.rs:3 bug"]);
        assert_eq!(i.stage_kind(), Some(StageKind::Qc));
        if let Ok(after) = advance(&i, Event::Verdict(Verdict::Accept), AT) {
            assert!(
                !matches!(after.state, ItemState::Done { .. }),
                "Accept ended the review as Done without merging: {:?}",
                after.state
            );
        }
    }

    #[test]
    fn approving_an_old_pull_request_review_goes_on_to_ship() {
        let mut old = at_review(Pipeline::pr_review());
        old.line.stages.retain(|s| s.kind != StageKind::Ship);
        let i = reviewed(&old, &["src/a.rs:3 bug"]);
        let after = go(&i, Event::Verdict(Verdict::Accept));
        assert_eq!(after.stage_kind(), Some(StageKind::Ship));
    }

    #[test]
    fn upgrading_leaves_other_lines_alone() {
        let mut i = item(Pipeline::bug_fix(), 1);
        let before = i.line.stages.len();
        upgrade_line(&mut i);
        assert_eq!(i.line.stages.len(), before);
        let mut pr = item(Pipeline::pr_review(), 2);
        let before = pr.line.stages.len();
        upgrade_line(&mut pr);
        assert_eq!(pr.line.stages.len(), before);
    }

    /// Build's agent is at work; the guards read its change when it reports.
    fn building(n: u64) -> WorkItem {
        let i = reproduced(&item(Pipeline::bug_fix(), n));
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        go(&i, Event::Dispatched)
    }

    fn guarded(weakened: &[&str], risk: Risk) -> Event {
        Event::Guarded {
            trips: weakened.iter().map(|w| w.to_string()).collect(),
            weakened: weakened.iter().map(|w| w.to_string()).collect(),
            risk,
            reasons: vec!["touches the tests".into()],
        }
    }

    #[test]
    fn weakened_tests_stop_until_waived() {
        let i = building(1);
        let i = go(
            &i,
            guarded(&["deletes the test file tests/a.rs"], Risk::High),
        );
        assert_eq!(stop_kind(&i), StopKind::TestWeakened);
        assert_eq!(i.risk, Risk::High);

        let i = remedy(
            &i,
            RemedyKind::AllowOnce,
            "The flaky test is being replaced.",
        );
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        let i = go(&i, Event::Dispatched);
        let i = go(
            &i,
            guarded(&["deletes the test file tests/a.rs"], Risk::High),
        );
        assert_eq!(i.state, ItemState::Running, "waived: its report is taken");
        let i = go(&i, report(&i, ReportStatus::Done));
        assert!(
            matches!(i.state, ItemState::Waiting(_)),
            "High risk still goes to QC"
        );
    }

    #[test]
    fn guards_raise_risk_but_never_lower_it() {
        let mut i = building(1);
        i.risk = Risk::Medium;
        let i = go(&i, guarded(&[], Risk::Low));
        assert_eq!(i.risk, Risk::Medium);
        assert_eq!(i.state, ItemState::Running);
        assert!(i.risk_reasons.contains(&"touches the tests".to_string()));
    }

    #[test]
    fn send_back_returns_to_build_with_fresh_repairs() {
        let mut i = building(1);
        i.repairs = 2;
        let i = go(&i, guarded(&["skips a test"], Risk::High));
        let i = remedy(&i, RemedyKind::SendBack, "Put the test back.");
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
        assert_eq!(i.repairs, 0);
        assert_eq!(i.rework.as_deref(), Some("Put the test back."));
    }

    #[test]
    fn own_network_walls_the_item_off() {
        let mut i = building(1);
        i.line.isolation = Isolation::Shared;
        i = go(
            &i,
            Event::Stop {
                why: "port 3000 stayed busy".into(),
                kind: StopKind::ResourceCollision,
            },
        );
        assert_eq!(i.effective_isolation(), Isolation::Shared);
        let i = remedy(&i, RemedyKind::OwnNetwork, "");
        assert_eq!(i.effective_isolation(), Isolation::Isolated);
        assert_eq!(i.state, ItemState::Queued);
        assert_eq!(i.stage_kind(), Some(StageKind::Build));
    }
}
