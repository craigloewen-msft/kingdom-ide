//! End-to-end tests of the factory: the mock model driving items down real lines in a temp git repo.
//!
//! Each test holds `GLOBAL_KINGDOM`, because the engine reaches the
//! process-global kingdom through `lock()`, and a test profile, because runs
//! are recorded there. The engine's loop is not started under test; each test
//! turns the crank itself with `engine::tick()`.

use super::engine;
use crate::api::lock;
use crate::api::tests::GLOBAL_KINGDOM;
use crate::profile::testing::Profile;
use kingdom_core::flow::Event;
use kingdom_core::pipeline::{Check, GatePolicy, Stage, StageKind};
use kingdom_core::{
    City, CityId, CityKind, ItemState, Kingdom, Pipeline, ReportStatus, StageReport, WorkItem,
    WorkItemId,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn git(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {}: {}",
        args.join(" "),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A factory of one project, a git repository with one commit, installed as
/// the process's kingdom.
struct Floor {
    _dir: tempfile::TempDir,
    _profile: Profile,
    project: PathBuf,
}

fn floor() -> Floor {
    let dir = tempfile::tempdir().unwrap();
    let profile = Profile::at(&dir.path().join("profile"));
    let root = dir.path().join("dev");
    let project = root.join("testburg");
    std::fs::create_dir_all(&project).unwrap();
    git(&project, &["init", "-q", "-b", "main"]);
    git(&project, &["config", "user.email", "factory@test"]);
    git(&project, &["config", "user.name", "Factory"]);
    std::fs::write(project.join("README.md"), "hello\n").unwrap();
    git(&project, &["add", "."]);
    git(&project, &["commit", "-qm", "first"]);

    let mut kingdom = Kingdom::unopened();
    kingdom.name = "factory".into();
    kingdom.root = root.to_string_lossy().to_string();
    kingdom.cities = vec![City {
        id: CityId::new("c1"),
        name: "testburg".into(),
        path: "testburg".into(),
        kind: CityKind::Unknown,
        file_count: 1,
        has_git: true,
        dirty_files: 0,
        structure: None,
    }];
    *lock().unwrap() = kingdom;

    Floor {
        _dir: dir,
        _profile: profile,
        project,
    }
}

/// Build, a check that the build left its file, QC for every item, ship.
fn line() -> Pipeline {
    let mut line = Pipeline::bug_fix();
    let mut build = Stage::of(StageKind::Build);
    build.model = Some(crate::llm::mock::MODEL_ID.into());
    let mut verify = Stage::of(StageKind::Verify);
    verify.checks = vec![Check::command("built", "ls .factory-demo/*.md")];
    let mut qc = Stage::of(StageKind::Qc);
    qc.gate = GatePolicy::Always;
    line.stages = vec![build, verify, qc, Stage::of(StageKind::Ship)];
    line
}

/// Turns the crank until `done` says the item has got where it is going.
async fn until(id: &WorkItemId, what: &str, done: impl Fn(&WorkItem) -> bool) -> WorkItem {
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        engine::tick();
        let item = engine::item(id).expect("the item is still recorded");
        if done(&item) {
            return item;
        }
        assert!(
            Instant::now() < deadline,
            "{id} never got to {what}; it is {:?} at stage {}:\n{:#?}",
            item.state,
            item.stage,
            item.trail
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The whole of M1 in one: an order goes in, the agent builds it, the check
/// passes, it waits for the user, and accepting it lands one commit on main.
#[tokio::test]
async fn an_order_is_built_checked_reviewed_and_shipped() {
    let _gate = GLOBAL_KINGDOM.lock().await;
    let floor = floor();

    let item = engine::create(&CityId::new("c1"), "Add a greeting", line()).unwrap();
    let id = item.id.clone();
    assert_eq!(item.state, ItemState::Queued);

    let waiting = until(&id, "QC", |i| matches!(i.state, ItemState::Waiting(_))).await;
    assert_eq!(waiting.stage_kind(), Some(StageKind::Qc));
    assert!(
        waiting
            .report
            .as_ref()
            .is_some_and(|r| r.status == ReportStatus::Done),
        "{:?}",
        waiting.report
    );
    assert!(
        !waiting.checks.is_empty()
            && waiting
                .checks
                .iter()
                .all(|c| c.outcome == kingdom_core::CheckOutcome::Passed),
        "{:?}",
        waiting.checks
    );
    let run = waiting.run.clone().expect("a run did the work");
    assert!(
        crate::api::snapshot(&run).is_some_and(|p| p.managed_by.as_ref() == Some(&id)),
        "the run is marked as the item's"
    );
    assert!(
        waiting.cost.requests > 0,
        "the run's model calls are counted"
    );

    // The user cannot land a managed run by hand; the item owns it.
    let refused = crate::api::finish_plan(run.to_string(), kingdom_core::Disposition::Merge).await;
    assert!(refused.is_err(), "finish_plan must refuse a managed run");

    engine::apply(&id, Event::Verdict(kingdom_core::Verdict::Accept)).unwrap();
    let shipped = until(&id, "shipped", |i| i.state.is_settled()).await;
    assert!(
        matches!(shipped.state, ItemState::Shipped { .. }),
        "{:?}\n{:#?}",
        shipped.state,
        shipped.trail
    );

    let tree = git(&floor.project, &["ls-tree", "-r", "--name-only", "main"]);
    assert!(
        tree.contains(&format!(".factory-demo/{id}.md")),
        "the work landed on main: {tree}"
    );
    let log = git(&floor.project, &["log", "-1", "--format=%B", "main"]);
    assert!(log.contains(&format!("Factory-Order: {id}")), "{log}");

    // Recorded, so a restart finds it as it was left.
    let root = PathBuf::from(&lock().unwrap().root);
    let saved = super::store::load(&root);
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].state, shipped.state);
}

/// A report for another attempt is refused, so a run cannot move an item on
/// with an answer to a question it was not asked; the right one is taken.
#[tokio::test]
async fn a_report_for_another_attempt_is_refused() {
    let _gate = GLOBAL_KINGDOM.lock().await;
    let _floor = floor();

    let item = engine::create(
        &CityId::new("c1"),
        "Add a greeting [[scenario:report-stale]]",
        line(),
    )
    .unwrap();
    let waiting = until(&item.id, "QC", |i| matches!(i.state, ItemState::Waiting(_))).await;
    assert_eq!(waiting.report.as_ref().map(|r| r.attempt), Some(1));

    let run = waiting.run.unwrap();
    let plan = crate::api::snapshot(&run).unwrap();
    let said = format!("{:?}", plan.transcript);
    assert!(
        said.contains("That report is for attempt 8"),
        "the stale report is refused, to the run's face: {said}"
    );

    engine::apply(
        &item.id,
        Event::Verdict(kingdom_core::Verdict::Scrap {
            reason: "test over".into(),
        }),
    )
    .unwrap();
    until(&item.id, "retired", |_| true).await;
}

/// After a restart an item can be Running with nobody performing its effect.
/// The engine picks it up, and a report already filed is read rather than
/// the stage being run again.
#[tokio::test]
async fn an_orphaned_effect_is_picked_up_after_a_restart() {
    let _gate = GLOBAL_KINGDOM.lock().await;
    let _floor = floor();

    let item = engine::create(&CityId::new("c1"), "Add a greeting", line()).unwrap();
    // Dispatched, as the engine would before a crash -- but nothing performs it.
    let running = engine::apply(&item.id, Event::Dispatched).unwrap();
    assert_eq!(running.state, ItemState::Running);
    {
        let mut k = lock().unwrap();
        let it = k.items.iter_mut().find(|i| i.id == item.id).unwrap();
        it.report = Some(StageReport {
            stage: 0,
            attempt: 1,
            status: ReportStatus::Done,
            summary: "Built before the restart.".into(),
            evidence: vec![],
        });
    }

    let moved = until(&item.id, "past Build", |i| i.stage > 0).await;
    assert!(
        moved.run.is_none(),
        "the filed report is read; no run is opened to do Build again"
    );
    assert!(
        moved
            .trail
            .iter()
            .any(|t| t.note.contains("Built before the restart.")),
        "{:#?}",
        moved.trail
    );

    engine::apply(
        &item.id,
        Event::Stop {
            why: "test over".into(),
        },
    )
    .unwrap();
}
