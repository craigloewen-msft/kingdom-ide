//! Why a QC gate stops an item.
//!
//! Which reviews an item goes through is fixed by its line: a QC stage whose
//! gate is `always` stops every item, one whose gate is `never` stops none.
//! Nothing else -- risk, an audit sample, an approved proposal -- changes
//! that. [`review_reasons`] says what the user should look at when a gate
//! stops; the doubts and guard warnings it adds inform, they never decide.

use crate::work::{TrailKind, WorkItem};
use serde::{Deserialize, Serialize};

/// Something worth the user's attention at QC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ReviewReason {
    /// The line's QC gate stops every item.
    LineAlways,
    /// A check could not run, a repro was waived: the result is uncertain.
    Doubt(String),
    /// A guard noticed something about the change that did not stop it.
    GuardWarning(String),
}

impl ReviewReason {
    /// In the user's words.
    pub fn describe(&self) -> String {
        match self {
            ReviewReason::LineAlways => "This line stops every item at QC.".into(),
            ReviewReason::Doubt(d) => format!("Not certain: {d}."),
            ReviewReason::GuardWarning(w) => format!("A guard noticed: {w}."),
        }
    }

    /// A short key for counting and CSS.
    pub fn key(&self) -> &'static str {
        match self {
            ReviewReason::LineAlways => "always",
            ReviewReason::Doubt(_) => "doubt",
            ReviewReason::GuardWarning(_) => "guard",
        }
    }
}

/// What the user should look at when an `always` gate stops the item: the
/// line's rule first, then every doubt and guard warning.
pub fn review_reasons(item: &WorkItem) -> Vec<ReviewReason> {
    let mut reasons = vec![ReviewReason::LineAlways];
    reasons.extend(item.doubts.iter().cloned().map(ReviewReason::Doubt));
    reasons.extend(
        guard_warnings(item)
            .into_iter()
            .map(ReviewReason::GuardWarning),
    );
    reasons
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pipeline::Pipeline;
    use crate::work::{TrailEntry, WorkItemId};
    use crate::CityId;

    fn item() -> WorkItem {
        WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "Fix it",
            Pipeline::bug_fix(),
            None,
        )
    }

    #[test]
    fn every_reason_that_applies_is_given() {
        let mut item = item();
        item.doubts.push("the tests check could not be run".into());
        let keys: Vec<&str> = review_reasons(&item)
            .iter()
            .map(ReviewReason::key)
            .collect();
        assert_eq!(keys, ["always", "doubt"]);
    }

    #[test]
    fn a_guard_warning_counts_only_for_the_latest_build() {
        let mut item = item();
        let guarded = |stage, kind, note: &str| TrailEntry {
            at: None,
            stage,
            kind,
            note: note.into(),
            stop: None,
        };
        // Build is stage 4 on the bug-fix line, QC stage 5.
        item.trail.push(guarded(4, TrailKind::Reported, "built"));
        item.trail
            .push(guarded(5, TrailKind::Guarded, "adds serde_yaml"));
        assert!(
            review_reasons(&item).contains(&ReviewReason::GuardWarning("adds serde_yaml".into()))
        );
        item.trail.push(guarded(4, TrailKind::Reported, "rebuilt"));
        assert_eq!(review_reasons(&item), vec![ReviewReason::LineAlways]);
    }
}
