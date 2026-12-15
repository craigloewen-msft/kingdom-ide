//! Opening models a fixture can choose between.
//!
//! A model is the plans a kingdom starts with, before the user has issued a
//! prompt. [`crate::sample::starter_plans`] already builds one over whatever
//! cities were scanned; the only limitation was that there was exactly one of
//! it. So these are simply more functions of the same signature, and a fixture
//! names the one it wants.
//!
//! There used to be a `three_way_contention` model here, staging a fight over
//! port 3000 to make the map draw red threads. It went with lease arbitration:
//! nothing in the running product could ever produce that state, so the fixture
//! was rehearsing a scenario the user would never actually see. It belongs back
//! here when plans can genuinely collide.

use crate::ids::PlanId;
use crate::model::{
    City, Isolation, ModelChoice, Plan, PlanStatus, Speaker, Workspace, WorkspaceMode,
};
use crate::{External, Gate, ItemState, Pipeline, PullRequestRef, WorkItem, WorkItemId};

/// The standard opening model: whatever [`crate::sample::starter_plans`] makes.
///
/// Most fixtures want this. It is the same model the real-folder path gets, so
/// a proving ground rehearses what the user actually sees.
pub fn default_plans(cities: &[City]) -> Vec<Plan> {
    crate::sample::starter_plans(cities)
}

/// A single settled plan, and nothing else.
///
/// For looking at a fixture whose map is almost empty -- useful when the thing
/// being examined is the terrain or the skyline rather than the model.
pub fn quiet_plans(cities: &[City]) -> Vec<Plan> {
    let Some(city) = cities.first() else {
        return Vec::new();
    };

    let mut plan = Plan::opened(
        PlanId::new("plan-quiet"),
        city.id.clone(),
        "Tidy the documentation",
        &ModelChoice::new("mock", None),
        Workspace::in_place(&city.path),
        Isolation::Shared,
    );
    plan.title = format!("The Quiet Works of {}", city.name);
    plan.summary = "Nothing in flight. All is well.".into();
    plan.status = PlanStatus::AwaitingReview;
    plan.say(Speaker::Assistant, plan.summary.clone());

    vec![plan]
}

/// A useful empty line for fixtures which want to concentrate on terrain.
pub fn no_items(_cities: &[City], _plans: &[Plan]) -> Vec<WorkItem> {
    Vec::new()
}

/// The default fixture's ordinary plans plus one modern pull-request review
/// waiting at QC. The plan and work order are both durable records, as they
/// are in production, so the test page exercises the real packet component.
pub fn default_plans_with_review(cities: &[City]) -> Vec<Plan> {
    let mut plans = default_plans(cities);
    let Some(city) = cities.first() else {
        return plans;
    };
    let mock = ModelChoice::new("mock", None);
    let pr = PullRequestRef {
        number: 42,
        title: "Add an idempotent scan cache".into(),
        url: "https://github.com/factory/kingdom-mirror/pull/42".into(),
        base: "main".into(),
        head: "feature/scan-cache".into(),
        head_sha: "a42c0ffee".into(),
        remote: "origin".into(),
        from_fork: false,
        head_repository: None,
        maintainer_can_modify: false,
    };
    let mut plan = Plan::opened(
        PlanId::new("plan-pr-review"),
        city.id.clone(),
        "Review PR #42: Add an idempotent scan cache",
        &mock,
        Workspace {
            mode: WorkspaceMode::PullRequest(pr),
            path: city.path.clone(),
            branch: Some("feature/scan-cache".into()),
            id: Some("mock-review-42".into()),
            base: Some("main".into()),
        },
        Isolation::Shared,
    );
    plan.title = "Review: idempotent scan cache".into();
    plan.summary =
        "Read the cache change, ran its focused tests, and found two fixable issues.".into();
    plan.status = PlanStatus::AwaitingReview;
    plan.say(Speaker::Assistant, plan.summary.clone());
    plan.submit_review(
        "A good approach, with two correctness gaps",
        "## Overall plan and approach\n\nThe change caches the scan manifest by input mtime and invalidates it incrementally. The direction is sound and keeps the hot path small.\n\n## Findings\n\n1. **High:** a directory rename is not reflected in the cache.\n2. **Medium:** the fallback on a corrupt cache should remove the bad file before the full scan.\n\n## Tested\n\nThe focused cache tests pass. On a rename fixture, the old entry is retained and the scan misses the moved directory.\n",
        crate::Recommendation::Changes,
        vec![],
    );
    plans.push(plan);
    plans
}

/// One pull request at each consequential decision point, so the screens
/// that cannot be reached by a plan alone are exercised on every fresh
/// proving ground.
pub fn review_items(cities: &[City], plans: &[Plan]) -> Vec<WorkItem> {
    let Some(city) = cities.first() else {
        return Vec::new();
    };
    let Some(plan) = plans.iter().find(|p| p.id == PlanId::new("plan-pr-review")) else {
        return Vec::new();
    };
    let mut item = WorkItem::new(
        WorkItemId::numbered(120),
        city.id.clone(),
        "Review PR #42: Add an idempotent scan cache",
        Pipeline::pr_review(),
        crate::Timestamp::now(),
    );
    item.title = "Review PR #42: idempotent scan cache".into();
    item.stage = item
        .line
        .stages
        .iter()
        .position(|s| s.kind == crate::StageKind::Qc)
        .unwrap_or(0);
    item.state = ItemState::Waiting(Gate::new(
        "The pull request review is ready for your decision.",
    ));
    item.run = Some(plan.id.clone());
    item.external = Some(External {
        key: "pr:factory/kingdom-mirror#42".into(),
        number: 42,
        url: "https://github.com/factory/kingdom-mirror/pull/42".into(),
    });
    item.report = Some(crate::StageReport {
        stage: item.stage,
        attempt: 1,
        status: crate::ReportStatus::Done,
        summary: "Review complete. Two correctness findings are ready.".into(),
        fixes: Vec::new(),
        evidence: vec!["Focused cache tests passed; rename fixture exposed stale entries".into()],
        repro: None,
    });
    vec![item]
}

pub fn default_items(cities: &[City], plans: &[Plan]) -> Vec<WorkItem> {
    review_items(cities, plans)
}
