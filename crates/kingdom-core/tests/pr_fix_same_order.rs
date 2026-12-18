//! A pull request's findings, fixed: the SAME work order leaves the PR review
//! line for an ordinary one (here a bug fix), back at its design stage, and
//! walks that line to Ship -- no second order, no chat plan.

use kingdom_core::flow::{advance, enter, Event};
use kingdom_core::intake::External;
use kingdom_core::pipeline::{Pipeline, StageKind};
use kingdom_core::{
    CheckOutcome, CheckResult, CityId, Effect, ItemState, ReportStatus, StageReport, Verdict,
    WorkItem, WorkItemId,
};

fn go(item: &WorkItem, event: Event) -> WorkItem {
    advance(item, event, None).unwrap_or_else(|e| panic!("{e}"))
}

fn done(item: &WorkItem) -> Event {
    Event::Reported(StageReport {
        stage: item.stage,
        attempt: item.attempts,
        status: ReportStatus::Done,
        summary: "done".into(),
        evidence: vec![],
        repro: Some("cargo test x".into()),
        fixes: vec![],
        issue: None,
        feedback: Vec::new(),
        screenshots: Vec::new(),
    })
}

#[test]
fn fixing_a_pull_requests_findings_keeps_the_same_work_order() {
    let pr = External {
        key: "pr:acme/web#40".into(),
        number: 40,
        url: "https://github.com/acme/web/pull/40".into(),
    };
    let mut item = WorkItem::new(
        WorkItemId::numbered(7),
        CityId::new("web"),
        "Review PR #40",
        Pipeline::pr_review(),
        None,
    );
    item.external = Some(pr.clone());
    enter(&mut item, 0, None);

    // 1-3: triage, review, the findings wait at QC.
    let mut i = item;
    while i.stage_kind() != Some(StageKind::Qc) {
        i = go(&i, Event::Dispatched);
        i = go(&i, done(&i));
    }
    assert!(matches!(i.state, ItemState::Waiting(_)), "{:?}", i.state);

    // 4-5: "Fix these changes" moves the SAME order onto the bug-fix line.
    let i = go(
        &i,
        Event::Verdict(Verdict::Reroute {
            line: Pipeline::bug_fix(),
            note: "Null check missing in the handler.".into(),
        }),
    );
    assert_eq!(i.id, WorkItemId::numbered(7), "a new order was made");
    assert_eq!(i.line.id, Pipeline::bug_fix().id);
    assert_eq!(
        i.fixes.as_ref().map(|f| f.key.as_str()),
        Some(pr.key.as_str())
    );
    assert!(i.external.is_none(), "still a read-only review checkout");
    assert_ne!(i.stage_kind(), Some(StageKind::Triage));
    assert!(!matches!(i.state, ItemState::Done { .. }), "{:?}", i.state);

    // 6-11: it walks the ordinary line to Ship.
    let mut i = i;
    for _ in 0..40 {
        if i.stage_kind() == Some(StageKind::Ship) || i.stage >= i.line.stages.len() {
            break;
        }
        i = match &i.state {
            ItemState::Waiting(_) => go(&i, Event::Verdict(Verdict::Accept)),
            ItemState::Queued => go(&i, Event::Dispatched),
            // Reproduce's repro is run before any fix, and fails.
            _ if matches!(i.pending_effect, Some(Effect::ConfirmRed { .. })) => go(
                &i,
                Event::ReproChecked {
                    result: CheckResult {
                        name: "repro".into(),
                        cmd: "cargo test x".into(),
                        outcome: CheckOutcome::Failed,
                        log: None,
                        millis: 0,
                    },
                },
            ),
            _ => match advance(&i, done(&i), None) {
                Ok(n) => n,
                Err(_) => go(&i, Event::Dispatched),
            },
        };
    }
    assert_eq!(i.id, WorkItemId::numbered(7));
    assert!(
        i.stage_kind() == Some(StageKind::Ship) || matches!(i.state, ItemState::Done { .. }),
        "never reached Ship: {:?} at {:?}",
        i.state,
        i.stage_kind()
    );
}
