//! Improving the factory itself (SPEC §12).
//!
//! A [`KaizenProposal`] is one change to how the factory works -- a line
//! setting, a level, a line of guidance -- with the evidence for it. Nothing
//! changes a standard except an applied proposal or the user's own commit.
//!
//! [`retro`] reads a project's recent orders and files the proposals the
//! evidence supports. It is deterministic: the same orders always raise the
//! same proposals, each cites the orders behind it, and an order once cited by
//! a rule is never cited by that rule again -- so a dismissed proposal does not
//! come back until *new* evidence does. It quotes only the user's own words
//! (QC notes), never text from a request, which may be untrusted.

use crate::autonomy::{self, Bar, Promotion};
use crate::pipeline::{Autonomy, Pipeline};
use crate::stop::StopKind;
use crate::work::{Verdict, WorkItem, WorkItemId};
use crate::{CityId, Isolation, Timestamp};
use serde::{Deserialize, Serialize};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// How far back the retro reads, and how long a dismissal holds.
pub const LOOKBACK_DAYS: i64 = 14;

/// The guidance file proposals add to.
pub const GUIDANCE_FILE: &str = "AGENTS.md";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Change {
    /// Raise a line's autonomy: it has met the bar.
    Promote {
        line: String,
        from: Autonomy,
        to: Autonomy,
    },
    /// A line was lowered after an escape. Already done; filed so the user
    /// sees why.
    Demoted {
        line: String,
        from: Autonomy,
        to: Autonomy,
        signal: String,
    },
    /// Set one field of a line file.
    LineSetting {
        line: String,
        field: String,
        value: String,
    },
    /// Add text to a guidance file in the project.
    Guidance { file: String, append: String },
}

impl Change {
    /// One line, in the user's words.
    pub fn describe(&self) -> String {
        match self {
            Change::Promote { line, from, to } => {
                format!("Raise the {line} line from {from} to {to}.")
            }
            Change::Demoted { line, from, to, .. } => {
                format!("The {line} line was lowered from {from} to {to}.")
            }
            Change::LineSetting { line, field, value } => {
                format!("Set {field} = {value} on the {line} line.")
            }
            Change::Guidance { file, .. } => format!("Add guidance to {file}."),
        }
    }

    /// The line it changes, if it changes one.
    pub fn line(&self) -> Option<&str> {
        match self {
            Change::Promote { line, .. }
            | Change::Demoted { line, .. }
            | Change::LineSetting { line, .. } => Some(line),
            Change::Guidance { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum KaizenState {
    Open,
    Applied {
        at: Option<Timestamp>,
        /// What applying it did: "WO-31 opened", "bug-fix.toml written".
        note: String,
    },
    Dismissed {
        at: Option<Timestamp>,
        reason: String,
    },
}

impl KaizenState {
    pub fn key(&self) -> &'static str {
        match self {
            KaizenState::Open => "open",
            KaizenState::Applied { .. } => "applied",
            KaizenState::Dismissed { .. } => "dismissed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KaizenProposal {
    /// `K-7`. Empty until the store numbers it.
    pub id: String,
    pub project: CityId,
    pub title: String,
    pub why: String,
    /// The orders behind it.
    pub items: Vec<WorkItemId>,
    /// What each order shows, one line each.
    pub evidence: Vec<String>,
    pub change: Change,
    pub state: KaizenState,
    #[serde(default)]
    pub raised_at: Option<Timestamp>,
    /// "the retro", "an escape".
    pub raised_by: String,
    /// Which rule raised it, for dedupe: `isolation:bug-fix`, `qc-notes`.
    pub rule: String,
}

impl KaizenProposal {
    pub const PREFIX: &'static str = "K-";

    pub fn number(&self) -> u64 {
        self.id
            .strip_prefix(Self::PREFIX)
            .and_then(|n| n.parse().ok())
            .unwrap_or(0)
    }

    pub fn is_open(&self) -> bool {
        self.state == KaizenState::Open
    }

    /// Whether it still holds back the same proposal: open, or dismissed
    /// within the lookback.
    fn holds(&self, now: Timestamp) -> bool {
        match &self.state {
            KaizenState::Open => true,
            KaizenState::Dismissed { at, .. } => {
                at.is_none_or(|t| now.0 - t.0 < LOOKBACK_DAYS * DAY_MS)
            }
            KaizenState::Applied { .. } => false,
        }
    }
}

/// What the retro saw, for one project.
pub struct RetroInput<'a> {
    pub project: &'a CityId,
    /// Every item in the factory; the retro keeps the project's own.
    pub items: &'a [WorkItem],
    /// The project's lines as they stand now.
    pub lines: &'a [Pipeline],
    /// Every proposal filed so far, in any state.
    pub existing: &'a [KaizenProposal],
    pub now: Timestamp,
    pub bar: Bar,
}

/// The proposals the evidence supports and that are not already filed.
pub fn retro(input: &RetroInput) -> Vec<KaizenProposal> {
    let from = input.now.0 - LOOKBACK_DAYS * DAY_MS;
    let recent = |t: Option<Timestamp>| t.is_none_or(|t| t.0 >= from);
    let mine: Vec<&WorkItem> = input
        .items
        .iter()
        .filter(|i| &i.project == input.project)
        .collect();
    let cited = |rule: &str| -> Vec<&WorkItemId> {
        input
            .existing
            .iter()
            .filter(|p| &p.project == input.project && p.rule == rule)
            .flat_map(|p| &p.items)
            .collect()
    };
    let held = |rule: &str| {
        input
            .existing
            .iter()
            .any(|p| &p.project == input.project && p.rule == rule && p.holds(input.now))
    };
    let draft =
        |rule: String, title: String, why: String, hits: Vec<(&WorkItem, String)>, change| {
            KaizenProposal {
                id: String::new(),
                project: input.project.clone(),
                title,
                why,
                items: hits.iter().map(|(i, _)| i.id.clone()).collect(),
                evidence: hits
                    .iter()
                    .map(|(i, note)| format!("{}: {note}", i.id))
                    .collect(),
                change,
                state: KaizenState::Open,
                raised_at: Some(input.now),
                raised_by: "the retro".into(),
                rule,
            }
        };
    let mut out = Vec::new();

    // Ports fought over on a line that shares the machine's network.
    for line in input
        .lines
        .iter()
        .filter(|l| l.isolation == Isolation::Shared)
    {
        let rule = format!("isolation:{}", line.id);
        if held(&rule) {
            continue;
        }
        let already = cited(&rule);
        let hits: Vec<(&WorkItem, String)> =
            mine.iter()
                .filter(|i| i.line.id == line.id && !already.contains(&&i.id))
                .filter_map(|i| {
                    let t =
                        i.trail.iter().rev().find(|t| {
                            t.stop == Some(StopKind::ResourceCollision) && recent(t.at)
                        })?;
                    Some((*i, t.note.clone()))
                })
                .collect();
        if hits.len() >= 2 {
            out.push(draft(
                rule,
                format!("Give the {} line a network of its own", line.name),
                format!(
                    "{} items on it stopped waiting for a port another held in the last {LOOKBACK_DAYS} \
                     days. With a network of its own, each item's ports are its own.",
                    hits.len()
                ),
                hits,
                Change::LineSetting {
                    line: line.id.clone(),
                    field: "isolation".into(),
                    value: "isolated".into(),
                },
            ));
        }
    }

    // The same kind of note, again and again, at QC.
    let rule = "qc-notes".to_string();
    if !held(&rule) {
        let already = cited(&rule);
        let hits: Vec<(&WorkItem, String)> = mine
            .iter()
            .filter(|i| !already.contains(&&i.id))
            .filter_map(|i| {
                let note = i.verdicts.iter().rev().find_map(|v| match &v.verdict {
                    Verdict::Rework { note } if recent(v.at) => Some(note.clone()),
                    _ => None,
                })?;
                Some((*i, note))
            })
            .collect();
        if hits.len() >= 3 {
            let mut append = String::from(
                "\n## From QC\n\nNotes the reviewer has had to give more than once:\n\n",
            );
            for (_, note) in &hits {
                let one_line = note.split_whitespace().collect::<Vec<_>>().join(" ");
                append.push_str(&format!("- {one_line}\n"));
            }
            out.push(draft(
                rule,
                "Write down what QC keeps sending back".into(),
                format!(
                    "{} items were sent back from QC in the last {LOOKBACK_DAYS} days. Putting \
                     your notes where every agent reads them should stop the next one.",
                    hits.len()
                ),
                hits,
                Change::Guidance {
                    file: GUIDANCE_FILE.into(),
                    append,
                },
            ));
        }
    }

    // Tests weakened to get a check through.
    let rule = "tests".to_string();
    if !held(&rule) {
        let already = cited(&rule);
        let hits: Vec<(&WorkItem, String)> = mine
            .iter()
            .filter(|i| !already.contains(&&i.id))
            .filter_map(|i| {
                let t = i
                    .trail
                    .iter()
                    .rev()
                    .find(|t| t.stop == Some(StopKind::TestWeakened) && recent(t.at))?;
                Some((*i, t.note.clone()))
            })
            .collect();
        if hits.len() >= 2 {
            out.push(draft(
                rule,
                "Tell agents never to weaken a test".into(),
                format!(
                    "The guards stopped {} items in the last {LOOKBACK_DAYS} days for deleting, \
                     skipping or loosening tests.",
                    hits.len()
                ),
                hits,
                Change::Guidance {
                    file: GUIDANCE_FILE.into(),
                    append: "\n## Tests\n\n- Never delete, skip or loosen a test to make a check \
                             pass. Fix the code, or report that you are blocked and why.\n"
                        .into(),
                },
            ));
        }
    }

    // Lines that have earned the next level.
    for line in input.lines {
        let record = autonomy::track_record(
            input.items,
            input.project,
            &line.id,
            line.autonomy,
            input.now,
            &input.bar,
        );
        let Promotion::Due { to } = autonomy::promotion(&record, &input.bar) else {
            continue;
        };
        let rule = format!("promote:{}:{}", line.id, to.0);
        if held(&rule) {
            continue;
        }
        let rate = record.acceptance().unwrap_or(0.0) * 100.0;
        let mut p = draft(
            rule,
            format!("Raise the {} line to {to}", line.name),
            format!(
                "{} items finished at {}, {rate:.0}% of the {} reviewed accepted without rework, \
                 and no escapes in {} days. {}",
                record.finished,
                line.autonomy,
                record.reviewed,
                input.bar.clean_days,
                autonomy::meaning(to)
            ),
            Vec::new(),
            Change::Promote {
                line: line.id.clone(),
                from: line.autonomy,
                to,
            },
        );
        p.evidence = vec![
            format!("{} finished at {}", record.finished, line.autonomy),
            format!(
                "{} of {} accepted first time",
                record.first_pass, record.reviewed
            ),
            "no escapes".into(),
        ];
        out.push(p);
    }
    out
}

/// The record filed when an escape lowers a line.
pub fn demotion(
    item: &WorkItem,
    line: &Pipeline,
    from: Autonomy,
    signal: &str,
    now: Timestamp,
) -> KaizenProposal {
    let to = autonomy::demote(from);
    KaizenProposal {
        id: String::new(),
        project: item.project.clone(),
        title: format!(
            "{} escaped; the {} line is lowered to {to}",
            item.id, line.name
        ),
        why: format!(
            "{} shipped and then {signal}. One escape lowers its line a level until it earns \
             the level back.",
            item.id
        ),
        items: vec![item.id.clone()],
        evidence: vec![format!("{}: {signal}", item.id)],
        change: Change::Demoted {
            line: line.id.clone(),
            from,
            to,
            signal: signal.into(),
        },
        state: KaizenState::Open,
        raised_at: Some(now),
        raised_by: "an escape".into(),
        rule: format!("demoted:{}", item.id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::work::{ItemState, QcVerdict, TrailEntry, TrailKind};

    const NOW: Timestamp = Timestamp(100 * DAY_MS);

    fn item(n: u64, line: Pipeline) -> WorkItem {
        WorkItem::new(
            WorkItemId::numbered(n),
            CityId::new("web"),
            "Fix it",
            line,
            Some(Timestamp(NOW.0 - DAY_MS)),
        )
    }

    fn stopped(n: u64, kind: StopKind) -> WorkItem {
        let mut line = Pipeline::bug_fix();
        line.isolation = crate::Isolation::Shared;
        let mut i = item(n, line);
        i.trail.push(TrailEntry {
            at: Some(Timestamp(NOW.0 - DAY_MS)),
            stage: 2,
            kind: TrailKind::Stopped,
            note: format!("stopped {n}"),
            stop: Some(kind),
        });
        i
    }

    fn reworked(n: u64, note: &str) -> WorkItem {
        let mut i = item(n, Pipeline::change());
        i.verdicts.push(QcVerdict {
            at: Some(Timestamp(NOW.0 - DAY_MS)),
            verdict: Verdict::Rework { note: note.into() },
        });
        i
    }

    fn run(items: &[WorkItem], existing: &[KaizenProposal]) -> Vec<KaizenProposal> {
        retro(&RetroInput {
            project: &CityId::new("web"),
            items,
            lines: &shared_lines(),
            existing,
            now: NOW,
            bar: Bar::default(),
        })
    }

    /// The built-in lines, put back on the machine's own network.
    fn shared_lines() -> Vec<Pipeline> {
        let mut lines = Pipeline::built_ins();
        for l in &mut lines {
            l.isolation = crate::Isolation::Shared;
        }
        lines
    }

    #[test]
    fn collisions_on_a_shared_line_propose_isolation() {
        let one = run(&[stopped(1, StopKind::ResourceCollision)], &[]);
        assert!(one.is_empty());
        let items = [
            stopped(1, StopKind::ResourceCollision),
            stopped(2, StopKind::ResourceCollision),
        ];
        let got = run(&items, &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(
            got[0].change,
            Change::LineSetting {
                line: "bug-fix".into(),
                field: "isolation".into(),
                value: "isolated".into()
            }
        );
        assert_eq!(got[0].items.len(), 2);
    }

    #[test]
    fn a_filed_proposal_is_not_filed_again_until_new_evidence() {
        let mut items = vec![
            stopped(1, StopKind::ResourceCollision),
            stopped(2, StopKind::ResourceCollision),
        ];
        let mut filed = run(&items, &[]);
        assert!(run(&items, &filed).is_empty(), "open holds it back");
        filed[0].state = KaizenState::Dismissed {
            at: Some(NOW),
            reason: "ports are fine".into(),
        };
        assert!(run(&items, &filed).is_empty(), "a fresh dismissal holds");
        filed[0].state = KaizenState::Dismissed {
            at: Some(Timestamp(NOW.0 - 20 * DAY_MS)),
            reason: "old".into(),
        };
        assert!(run(&items, &filed).is_empty(), "cited orders are spent");
        items.push(stopped(3, StopKind::ResourceCollision));
        items.push(stopped(4, StopKind::ResourceCollision));
        let again = run(&items, &filed);
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].items.len(), 2);
    }

    #[test]
    fn repeated_qc_notes_become_guidance_in_the_users_words() {
        let items = [
            reworked(1, "Handle\nFebruary"),
            reworked(2, "Keep the API stable"),
            reworked(3, "Add a test"),
        ];
        let got = run(&items, &[]);
        let Change::Guidance { file, append } = &got[0].change else {
            panic!("{got:?}")
        };
        assert_eq!(file, GUIDANCE_FILE);
        assert!(append.contains("- Handle February\n"), "{append}");
        assert!(!append.contains("Fix it"), "request text is never quoted");
    }

    #[test]
    fn weakened_tests_twice_propose_a_rule() {
        let items = [
            stopped(1, StopKind::TestWeakened),
            stopped(2, StopKind::TestWeakened),
        ];
        let got = run(&items, &[]);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].rule, "tests");
    }

    #[test]
    fn a_line_that_meets_the_bar_is_proposed_for_promotion() {
        let items: Vec<WorkItem> = (1..=30)
            .map(|n| {
                let mut i = reworked(n, "x");
                i.verdicts[0].verdict = Verdict::Accept;
                i.state = ItemState::Shipped {
                    commit: "c".into(),
                    into: "main".into(),
                };
                i
            })
            .collect();
        let got = run(&items, &[]);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0].change,
            Change::Promote {
                line: "change".into(),
                from: Autonomy(2),
                to: Autonomy(3)
            }
        );
        assert!(run(&items, &got).is_empty());
    }

    #[test]
    fn a_demotion_names_the_signal() {
        let i = item(4, Pipeline::bug_fix());
        let p = demotion(&i, &i.line, Autonomy(3), "was reverted", NOW);
        assert_eq!(
            p.change,
            Change::Demoted {
                line: "bug-fix".into(),
                from: Autonomy(3),
                to: Autonomy(2),
                signal: "was reverted".into()
            }
        );
        assert!(p.why.contains("was reverted"));
    }
}
