//! Stops: why an item stopped, and what can be done about it (SPEC §7).
//!
//! Every stop carries a [`StopKind`], and every kind has its own short list of
//! [`Remedy`]s. The list is computed here, from the item alone, so the screen
//! that offers a remedy and the state machine that applies one agree on what
//! is allowed: [`crate::flow::advance`] refuses a remedy that [`remedies`] does
//! not offer.

use crate::pipeline::Executor;
use crate::work::{ItemState, TrailKind, WorkItem};
use crate::{Isolation, Timestamp};
use serde::{Deserialize, Serialize};

/// What pulled the cord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum StopKind {
    /// An agent reported `blocked`: it needs a decision only the user can make.
    Question,
    /// An agent stage ended again and again without reporting.
    NoReport,
    /// Verify (or Ship's re-check) sent the work back as often as the line
    /// allows, and it still fails.
    RepairLoopExhausted,
    /// Shipping found something an agent cannot clear.
    ShipRefused,
    /// A guard found tests deleted, skipped or weakened.
    TestWeakened,
    /// Reproduce did not leave a command that fails before the fix.
    NoRepro,
    /// Waited too long for a resource another holder kept: a port, mostly.
    ResourceCollision,
    /// Ran past the line's time or cost budget.
    BudgetExceeded,
    /// The agent repeated the same call over and over.
    LoopDetected,
    /// The user pulled the cord.
    #[default]
    Pulled,
    /// The factory could not carry out a step: a workspace that would not
    /// open, an internal error.
    Fault,
}

impl StopKind {
    pub const ALL: [StopKind; 11] = [
        StopKind::Question,
        StopKind::RepairLoopExhausted,
        StopKind::TestWeakened,
        StopKind::NoRepro,
        StopKind::ResourceCollision,
        StopKind::BudgetExceeded,
        StopKind::LoopDetected,
        StopKind::NoReport,
        StopKind::ShipRefused,
        StopKind::Pulled,
        StopKind::Fault,
    ];

    pub fn label(&self) -> &'static str {
        match self {
            StopKind::Question => "Question",
            StopKind::NoReport => "No report",
            StopKind::RepairLoopExhausted => "Repair loops spent",
            StopKind::ShipRefused => "Ship refused",
            StopKind::TestWeakened => "Tests weakened",
            StopKind::NoRepro => "No failing repro",
            StopKind::ResourceCollision => "Resource collision",
            StopKind::BudgetExceeded => "Over budget",
            StopKind::LoopDetected => "Going in circles",
            StopKind::Pulled => "Stopped by you",
            StopKind::Fault => "Factory fault",
        }
    }

    /// A lowercase key for CSS and filters.
    pub fn key(&self) -> &'static str {
        match self {
            StopKind::Question => "question",
            StopKind::NoReport => "no-report",
            StopKind::RepairLoopExhausted => "repair-loops",
            StopKind::ShipRefused => "ship-refused",
            StopKind::TestWeakened => "tests-weakened",
            StopKind::NoRepro => "no-repro",
            StopKind::ResourceCollision => "collision",
            StopKind::BudgetExceeded => "budget",
            StopKind::LoopDetected => "loop",
            StopKind::Pulled => "pulled",
            StopKind::Fault => "fault",
        }
    }

    /// Who or what raises it.
    pub fn raised_by(&self) -> &'static str {
        match self {
            StopKind::Question => "an agent",
            StopKind::NoReport | StopKind::LoopDetected => "the watchdog",
            StopKind::RepairLoopExhausted => "a check",
            StopKind::ShipRefused => "the ship station",
            StopKind::TestWeakened => "a guard",
            StopKind::NoRepro => "the repro check",
            StopKind::ResourceCollision => "the plant",
            StopKind::BudgetExceeded => "a budget",
            StopKind::Pulled => "you",
            StopKind::Fault => "the factory",
        }
    }

    /// When it is raised, in one sentence.
    pub fn when(&self) -> &'static str {
        match self {
            StopKind::Question => "An agent cannot finish without a decision.",
            StopKind::NoReport => "A stage ended three times without reporting.",
            StopKind::RepairLoopExhausted => {
                "Checks still fail after every repair loop the line allows."
            }
            StopKind::ShipRefused => "Landing failed for a reason an agent cannot fix.",
            StopKind::TestWeakened => "The change deletes, skips or weakens tests.",
            StopKind::NoRepro => "Reproduce left no command that fails before the fix.",
            StopKind::ResourceCollision => "A port or other resource stayed held too long.",
            StopKind::BudgetExceeded => "An order ran past its line's time or cost budget.",
            StopKind::LoopDetected => "An agent made the same call over and over.",
            StopKind::Pulled => "You stopped it.",
            StopKind::Fault => "The factory could not carry out a step.",
        }
    }

    /// The waiver an "allow once" remedy records, for the kinds that have one.
    pub fn waiver(&self) -> Option<&'static str> {
        match self {
            StopKind::TestWeakened => Some(WAIVE_TESTS),
            StopKind::NoRepro => Some(WAIVE_REPRO),
            StopKind::BudgetExceeded => Some(WAIVE_BUDGET),
            _ => None,
        }
    }
}

/// Waived: the guard that stops an item for weakened tests.
pub const WAIVE_TESTS: &str = "tests-weakened";
/// Waived: the rule that Reproduce must leave a failing command.
pub const WAIVE_REPRO: &str = "repro";
/// Waived: the line's budget, for this item.
pub const WAIVE_BUDGET: &str = "budget";

/// One way out of a stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum RemedyKind {
    /// Start the stage it stopped in again, as it was.
    Retry,
    /// Start the stage again with the user's words as its note.
    Answer,
    /// Send it back to its build stage with a note, with fresh repair loops.
    SendBack,
    /// Let it past the rule that stopped it, this once, with a reason.
    AllowOnce,
    /// Give it a network of its own, so it needs no shared port.
    OwnNetwork,
    Scrap,
}

/// A remedy as the user applies it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remedy {
    pub kind: RemedyKind,
    /// The answer, note or reason, for the kinds that ask for one.
    #[serde(default)]
    pub text: String,
}

impl Remedy {
    pub fn new(kind: RemedyKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
}

/// A remedy as the andon offers it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemedyOption {
    pub kind: RemedyKind,
    pub label: String,
    /// What it will do, in a sentence.
    pub detail: String,
    /// The prompt for the words it needs, if it needs any.
    pub asks: Option<String>,
    /// The one the andon draws as the obvious choice.
    pub primary: bool,
}

fn option(kind: RemedyKind, label: &str, detail: &str, asks: Option<&str>) -> RemedyOption {
    RemedyOption {
        kind,
        label: label.into(),
        detail: detail.into(),
        asks: asks.map(str::to_string),
        primary: false,
    }
}

/// The remedies for a stopped item, the likeliest first. Empty for an item
/// that is not stopped.
pub fn remedies(item: &WorkItem) -> Vec<RemedyOption> {
    let ItemState::Stopped { kind, .. } = &item.state else {
        return Vec::new();
    };
    let stage = item.stage_label();
    let retry = |label: &str| {
        option(
            RemedyKind::Retry,
            label,
            &format!("Starts {stage} again, as it was."),
            None,
        )
    };
    let answer = |label: &str, asks: &str| {
        option(
            RemedyKind::Answer,
            label,
            &format!("Starts {stage} again with your words as its note."),
            Some(asks),
        )
    };
    let send_back = |label: &str| {
        item.line.build_stage_before(item.stage).map(|b| {
            option(
                RemedyKind::SendBack,
                label,
                &format!(
                    "Back to {} with your note, and the line's repair loops counted afresh.",
                    item.line.stages[b].kind
                ),
                Some("What must change?"),
            )
        })
    };
    let allow = |label: &str, detail: &str| {
        option(
            RemedyKind::AllowOnce,
            label,
            detail,
            Some("Why is this all right? (kept in the record)"),
        )
    };

    let mut out: Vec<RemedyOption> = match kind {
        StopKind::Question => vec![
            Some(answer("Answer it", "Your answer")),
            Some(retry("Ask it to try again")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::NoReport | StopKind::LoopDetected => vec![
            Some(answer(
                "Nudge it with a note",
                "What should it do differently?",
            )),
            Some(retry("Start the stage again")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::RepairLoopExhausted => vec![
            send_back("Send back with a note"),
            Some(retry(&format!("Run {stage} again (flaky?)"))),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::ShipRefused => vec![
            Some(retry("Try shipping again")),
            send_back("Send back to Build"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::TestWeakened => vec![
            send_back("Reject the change"),
            Some(allow(
                "Allow it, with a justification",
                "Runs the checks again with this guard waived for this order. Its risk stays \
                 HIGH, so QC still sees it.",
            )),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::NoRepro => vec![
            answer("Try again with a hint", "How can the problem be shown?"),
            allow(
                "Continue without a repro",
                "Goes on to the build unproven. QC will see that no repro was kept.",
            ),
        ],
        StopKind::ResourceCollision => {
            let mut v = Vec::new();
            if item.effective_isolation() == Isolation::Shared {
                v.push(option(
                    RemedyKind::OwnNetwork,
                    "Give it a network of its own",
                    "Runs it in its own network namespace, where its ports are its own, and \
                     starts the stage again.",
                    None,
                ));
            }
            v.push(retry("Queue behind the holder again"));
            v
        }
        StopKind::BudgetExceeded => vec![allow(
            "Raise the budget for this order",
            "Lets this order run on past its line's budget.",
        )],
        StopKind::Pulled => vec![
            Some(retry("Resume")),
            Some(answer("Resume with a note", "What should it know?")),
        ]
        .into_iter()
        .flatten()
        .collect(),
        StopKind::Fault => vec![retry("Try again")],
    };
    // A ship stop is not an agent's to answer.
    if item.stage_kind().map(|k| k.executor()) == Some(Executor::Ship) {
        out.retain(|o| o.kind != RemedyKind::Answer);
    }
    out.push(option(
        RemedyKind::Scrap,
        "Scrap it",
        "Throws the order away; its work is kept as a patch.",
        Some("Why scrap it? (kept in the record)"),
    ));
    if let Some(first) = out.first_mut() {
        first.primary = true;
    }
    out
}

/// Whether an agent's recent calls are going in circles: the same call, with
/// the same arguments, [`SAME_CALLS`] times in a row at the end.
pub fn going_in_circles<'a>(
    calls: impl DoubleEndedIterator<Item = (&'a str, &'a serde_json::Value)>,
) -> bool {
    let mut tail = calls.rev();
    let Some(last) = tail.next() else {
        return false;
    };
    1 + tail.take_while(|c| *c == last).count() >= SAME_CALLS
}

/// How many identical calls in a row count as a loop.
pub const SAME_CALLS: usize = 5;

/// When the factory last started working on `item` unattended: the last time
/// the user acted on it, or when it was ordered.
pub fn busy_since(item: &WorkItem) -> Option<Timestamp> {
    item.trail
        .iter()
        .rev()
        .find(|t| {
            matches!(
                t.kind,
                TrailKind::Verdict | TrailKind::Remedied | TrailKind::Resumed
            )
        })
        .and_then(|t| t.at)
        .or(item.created_at)
}

/// Why `item` is over its line's time budget at `now`, if it is. Only work
/// the factory is doing counts: an item waiting on the user is not over
/// budget for it.
pub fn over_budget(item: &WorkItem, now: Timestamp) -> Option<String> {
    let minutes = item.line.budget.wall_minutes?;
    if !matches!(item.state, ItemState::Queued | ItemState::Running) || item.waives(WAIVE_BUDGET) {
        return None;
    }
    let since = busy_since(item)?;
    let spent = (now.0 - since.0) / 60_000;
    (spent >= i64::from(minutes)).then(|| {
        format!(
            "{} has been in the works for {spent} minutes without a person, and the {} line \
             allows {minutes}.",
            item.id, item.line.name
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::{Pipeline, StageKind};
    use crate::{CityId, WorkItemId};

    fn stopped(kind: StopKind, at: StageKind) -> WorkItem {
        let line = Pipeline::bug_fix();
        let mut item = WorkItem::new(
            WorkItemId::new("WO-1"),
            CityId::new("p"),
            "fix it",
            line.clone(),
            None,
        );
        item.stage = line.stages.iter().position(|s| s.kind == at).unwrap();
        item.state = ItemState::Stopped {
            why: "because".into(),
            kind,
        };
        item
    }

    fn kinds(item: &WorkItem) -> Vec<RemedyKind> {
        remedies(item).iter().map(|o| o.kind).collect()
    }

    #[test]
    fn every_stop_can_be_scrapped_and_has_one_primary() {
        for kind in StopKind::ALL {
            let item = stopped(kind, StageKind::Verify);
            let options = remedies(&item);
            assert_eq!(options.last().unwrap().kind, RemedyKind::Scrap, "{kind:?}");
            assert_eq!(options.iter().filter(|o| o.primary).count(), 1, "{kind:?}");
        }
    }

    #[test]
    fn remedies_fit_the_kind() {
        use RemedyKind::*;
        let q = stopped(StopKind::Question, StageKind::Reproduce);
        assert_eq!(kinds(&q), vec![Answer, Retry, Scrap]);
        let tw = stopped(StopKind::TestWeakened, StageKind::Verify);
        assert_eq!(kinds(&tw), vec![SendBack, AllowOnce, Scrap]);
        let mut rc = stopped(StopKind::ResourceCollision, StageKind::Verify);
        rc.line.isolation = crate::Isolation::Shared;
        assert_eq!(kinds(&rc), vec![OwnNetwork, Retry, Scrap]);
        let mut isolated = rc.clone();
        isolated.isolation = Some(Isolation::Isolated);
        assert_eq!(kinds(&isolated), vec![Retry, Scrap]);
        let ship = stopped(StopKind::Pulled, StageKind::Ship);
        assert_eq!(kinds(&ship), vec![Retry, Scrap], "a ship is not an agent's");
    }

    #[test]
    fn nothing_to_send_back_to_before_the_build() {
        let item = stopped(StopKind::RepairLoopExhausted, StageKind::Reproduce);
        assert!(!kinds(&item).contains(&RemedyKind::SendBack));
    }

    #[test]
    fn a_running_item_has_no_remedies() {
        let mut item = stopped(StopKind::Pulled, StageKind::Build);
        item.state = ItemState::Running;
        assert!(remedies(&item).is_empty());
    }

    #[test]
    fn five_identical_calls_in_a_row_are_a_loop() {
        let a = serde_json::json!({"cmd": "ls"});
        let b = serde_json::json!({"cmd": "pwd"});
        let calls = |n: usize| {
            let mut v = vec![("bash", &b)];
            v.extend(std::iter::repeat_n(("bash", &a), n));
            v
        };
        assert!(!going_in_circles(calls(4).into_iter()));
        assert!(going_in_circles(calls(5).into_iter()));
        assert!(!going_in_circles(std::iter::empty()));
        let mut broken = calls(5);
        broken.push(("bash", &b));
        assert!(!going_in_circles(broken.into_iter()));
    }

    #[test]
    fn the_budget_counts_unattended_time_only() {
        let mut line = Pipeline::bug_fix();
        line.budget.wall_minutes = Some(30);
        let mut item = WorkItem::new(
            WorkItemId::new("WO-9"),
            CityId::new("p"),
            "fix it",
            line,
            Some(Timestamp(0)),
        );
        item.state = ItemState::Running;
        let minute = 60_000;
        assert!(over_budget(&item, Timestamp(29 * minute)).is_none());
        assert!(over_budget(&item, Timestamp(30 * minute)).is_some());

        // The user acting on it starts the clock again.
        item.log(
            Some(Timestamp(20 * minute)),
            TrailKind::Verdict,
            "Accepted.",
        );
        assert!(over_budget(&item, Timestamp(40 * minute)).is_none());

        // Waiting on a person is not the factory's time.
        item.state = ItemState::Waiting(crate::work::Gate::new("QC"));
        assert!(over_budget(&item, Timestamp(90 * minute)).is_none());

        item.state = ItemState::Queued;
        item.waived.push(WAIVE_BUDGET.into());
        assert!(over_budget(&item, Timestamp(90 * minute)).is_none());
    }
}
