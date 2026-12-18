//! The work orders a proving ground opens with.
//!
//! One believable engineering problem per item, together covering every
//! state an item can be in and every kind of stop, so each screen -- the
//! floor, the andon, QC, the shipped ledger, metrics -- has something real to
//! show on a freshly seeded proving ground rather than an empty page.
//!
//! Every item here is *settled or parked*: waiting for the user, stopped,
//! shipped, done or scrapped. Nothing is seeded Running or Queued, because
//! the engine would pick those up the moment the server starts and the
//! floor would no longer look like this file says. Work in motion comes from
//! the user's press: approve a proposal or apply a remedy to a stop, and the
//! engine opens a run and the mock model carries it down the line.
//!
//! Timestamps are relative to now, spread over the last fortnight, so the
//! metrics screen draws a shape. On wasm there is no clock and they are `None`.

use crate::model::{City, Plan, Timestamp};
use crate::stop::StopKind;
use crate::{
    CheckOutcome, CheckResult, External, Gate, ItemState, Landed, Pipeline, QcVerdict,
    ReportStatus, Risk, Size, StageKind, StageReport, TrailEntry, TrailKind, Verdict, WatchOutcome,
    WorkItem, WorkItemId,
};

const HOUR: i64 = 60 * 60 * 1000;

/// `hours` before now.
fn ago(hours: f64) -> Option<Timestamp> {
    Timestamp::now().map(|t| Timestamp(t.0 - (hours * HOUR as f64) as i64))
}

/// The index of the `nth` stage of `kind` on `line` (0 for the first).
fn nth(line: &Pipeline, kind: StageKind, nth: usize) -> usize {
    line.stages
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == kind)
        .nth(nth)
        .map(|(i, _)| i)
        .unwrap_or(0)
}

/// A small builder so each item below reads as its story, not its plumbing.
struct Story {
    item: WorkItem,
    clock: f64,
}

impl Story {
    fn new(
        n: u64,
        city: Option<&City>,
        line: Pipeline,
        request: &str,
        title: &str,
        hours_ago: f64,
    ) -> Self {
        let mut item = WorkItem::new(
            WorkItemId::numbered(n),
            // A story with no fitting project is built and then dropped by
            // `catalogue`, so its project id is left empty rather than guessed.
            city.map(|c| c.id.clone())
                .unwrap_or_else(|| crate::CityId::new("")),
            request,
            line,
            ago(hours_ago),
        );
        item.title = title.into();
        Self {
            item,
            clock: hours_ago,
        }
    }

    fn tick(&mut self, hours: f64) -> Option<Timestamp> {
        self.clock = (self.clock - hours).max(0.0);
        ago(self.clock)
    }

    fn risk(mut self, risk: Risk, size: Size, reasons: &[&str]) -> Self {
        self.item.risk = risk;
        self.item.size = size;
        self.item.risk_reasons = reasons.iter().map(|r| r.to_string()).collect();
        self
    }

    /// Walks the item to stage `to`, logging each stage entered and an agent
    /// report at each agent stage on the way, as the engine would.
    fn walk_to(mut self, to: usize) -> Self {
        while self.item.stage < to {
            let kind = self.item.line.stages[self.item.stage].kind;
            let at = self.tick(0.4);
            match kind {
                StageKind::Qc => {
                    self.item.verdicts.push(QcVerdict {
                        at,
                        verdict: Verdict::Accept,
                        stage: Some(self.item.stage),
                        design: Some(
                            self.item.stage > 0
                                && self.item.line.stages[self.item.stage - 1].kind
                                    == StageKind::Spec,
                        ),
                    });
                    self.item.log(at, TrailKind::Verdict, "Accepted.");
                }
                _ => {
                    self.item.log(
                        at,
                        TrailKind::Dispatched,
                        format!("{} started.", kind.label()),
                    );
                    let at = self.tick(0.3);
                    self.item.log(
                        at,
                        TrailKind::Reported,
                        format!("{} reported done.", kind.label()),
                    );
                    self.item.cost.add("claude-sonnet-4", 42_000, 3_100);
                }
            }
            self.item.stage += 1;
            let label = self
                .item
                .line
                .stages
                .get(self.item.stage)
                .map(|s| s.kind.label())
                .unwrap_or("the end of the line");
            let at = self.tick(0.05);
            self.item
                .log(at, TrailKind::Entered, format!("At {label}."));
        }
        self
    }

    fn spec(mut self, md: &str) -> Self {
        self.item.spec = Some(md.into());
        self
    }

    fn report(mut self, status: ReportStatus, summary: &str, evidence: &[&str]) -> Self {
        self.item.report = Some(StageReport {
            stage: self.item.stage,
            attempt: self.item.attempts.max(1),
            status,
            summary: summary.into(),
            fixes: Vec::new(),
            issue: None,
            feedback: Vec::new(),
            screenshots: Vec::new(),
            evidence: evidence.iter().map(|e| e.to_string()).collect(),
            repro: self.item.repro.clone(),
        });
        self
    }

    fn repro(mut self, cmd: &str) -> Self {
        self.item.repro = Some(cmd.into());
        self.item.repro_red = Some(CheckResult {
            name: "repro (before the fix)".into(),
            cmd: cmd.into(),
            outcome: CheckOutcome::Failed,
            log: None,
            millis: 4_300,
        });
        self
    }

    fn checks(mut self, checks: &[(&str, &str, CheckOutcome)]) -> Self {
        self.item.checks = checks
            .iter()
            .map(|(name, cmd, outcome)| CheckResult {
                name: name.to_string(),
                cmd: cmd.to_string(),
                outcome: *outcome,
                log: None,
                millis: 18_000,
            })
            .collect();
        self
    }

    fn doubts(mut self, doubts: &[&str]) -> Self {
        self.item.doubts = doubts.iter().map(|d| d.to_string()).collect();
        self
    }

    fn external(mut self, repo: &str, number: u64, pr: bool) -> Self {
        let (kind, path) = if pr {
            ("pr", "pull")
        } else {
            ("issue", "issues")
        };
        self.item.external = Some(External {
            key: format!("{kind}:factory/{repo}#{number}"),
            number,
            url: format!("https://github.com/factory/{repo}/{path}/{number}"),
        });
        self
    }

    fn wait(mut self, why: &str, reasons: &[&str]) -> Self {
        let at = self.tick(0.1);
        let mut gate = Gate::new(why);
        if !reasons.is_empty() {
            gate.reasons = reasons.iter().map(|r| r.to_string()).collect();
        }
        self.item.state = ItemState::Waiting(gate);
        self.item.log(at, TrailKind::Gated, why);
        self
    }

    fn stop(mut self, kind: StopKind, why: &str) -> Self {
        let at = self.tick(0.2);
        self.item.attempts = self.item.attempts.max(1);
        self.item.state = ItemState::Stopped {
            why: why.into(),
            kind,
        };
        self.item.trail.push(TrailEntry {
            at,
            stage: self.item.stage,
            kind: TrailKind::Stopped,
            note: why.into(),
            stop: Some(kind),
        });
        self.item.updated_at = at;
        self
    }

    fn ship(mut self, commit: &str, outcome: WatchOutcome) -> Self {
        let ship = nth(&self.item.line, StageKind::Ship, 0);
        self = self.walk_to(ship);
        let at = self.tick(0.3);
        self.item.landed = Some(Landed {
            commit: commit.into(),
            into: "main".into(),
        });
        self.item.log(
            at,
            TrailKind::Shipped,
            format!("Landed on main at {}.", &commit[..8.min(commit.len())]),
        );
        self.item.stage = self.item.line.stages.len();
        self.item.state = ItemState::Shipped {
            commit: commit.into(),
            into: "main".into(),
        };
        if let WatchOutcome::Escaped { signal, .. } = &outcome {
            let at = self.tick(self.clock / 2.0);
            self.item
                .log(at, TrailKind::Note, format!("Escaped: {signal}"));
        }
        self.item.outcome = Some(match outcome {
            WatchOutcome::Escaped { signal, .. } => WatchOutcome::Escaped {
                at: ago(self.clock),
                signal,
            },
            other => other,
        });
        self.item.finished_at = at;
        self
    }

    fn done(mut self) -> WorkItem {
        if self.item.state.is_settled() && self.item.finished_at.is_none() {
            self.item.finished_at = self.item.updated_at;
        }
        self.item
    }
}

/// What a story needs of the project it is told on, so that a Python
/// dependency bump never lands on a Rust project and the "not a git
/// repository" stop only on one that has no git.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Want {
    Rust,
    Node,
    Python,
    /// Documentation: a project with no recognised stack.
    Docs,
    /// Any stack, as long as it is a git repository.
    Git,
    /// A project that is not a git repository.
    NoGit,
}

impl Want {
    fn fits(self, city: &City) -> bool {
        use crate::model::CityKind;
        match self {
            Want::NoGit => !city.has_git,
            _ if !city.has_git => false,
            Want::Git => true,
            Want::Rust => city.kind == CityKind::Rust,
            Want::Node => city.kind == CityKind::Node,
            Want::Python => city.kind == CityKind::Python,
            Want::Docs => city.kind == CityKind::Unknown,
        }
    }

    fn pick(self, cities: &[City]) -> Option<&City> {
        cities.iter().find(|c| self.fits(c))
    }
}

/// The full catalogue, spread over whatever projects the fixture has.
///
/// Each story is told on the first project that fits it ([`Want`]); a story
/// no project in the fixture fits is left out rather than told somewhere it
/// would contradict itself.
pub fn catalogue(cities: &[City], _plans: &[Plan]) -> Vec<WorkItem> {
    if cities.is_empty() {
        return Vec::new();
    }
    let c = |want: Want| want.pick(cities);
    let mut items = Vec::new();

    // ---- Waiting for the user ---------------------------------------------

    let line = Pipeline::feature();
    let gate = nth(&line, StageKind::Qc, 0);
    items.push(
        Story::new(150, c(Want::Rust), line, "Move sessions out of process memory into Redis so a deploy stops logging everyone out", "Move sessions to Redis", 5.0)
            .risk(Risk::Medium, Size::L, &["Touches authentication", "Adds a shared service"])
            .walk_to(gate)
            .spec("## Proposal\n\nReplace the in-memory `SessionStore` with a Redis-backed one behind the same trait.\n\n1. Add `RedisSessionStore` in `src/session/redis.rs`.\n2. Read `REDIS_URL`; fall back to memory when unset so local dev still works.\n3. Sessions expire with Redis TTL rather than the sweeper thread.\n\n## Risks\n\nA Redis outage logs every user out. The fallback is per-process, not shared.\n\n## Tests\n\nAn integration test against a Redis service; the existing session tests run against both stores.")
            .report(ReportStatus::Done, "Proposed a Redis-backed session store behind the existing trait.", &["Read src/session/*.rs", "Checked 14 call sites of SessionStore"])
            .wait("The proposal is ready for your approval.", &[])
            .done(),
    );

    let line = Pipeline::bug_fix();
    let qc = nth(&line, StageKind::Qc, 1);
    items.push(
        Story::new(151, c(Want::Node), line, "Invoices dated on the last day of the month show the next month when the customer is west of UTC", "Fix timezone off-by-one on invoice dates", 30.0)
            .external("lantern", 318, false)
            .risk(Risk::High, Size::S, &["Changes money-facing output", "Touches date handling"])
            .walk_to(qc)
            .repro("npm test -- invoice-date.spec.ts")
            .checks(&[("tests", "npm test", CheckOutcome::Passed), ("lint", "npm run lint", CheckOutcome::Passed), ("types", "npx tsc --noEmit", CheckOutcome::Passed)])
            .doubts(&["Changes a file on the risky list: src/billing/invoice.ts"])
            .report(ReportStatus::Done, "Format the invoice date in the customer's zone rather than the server's. The repro now passes.", &["invoice-date.spec.ts: red before, green after", "npm test: 212 passed"])
            .wait("High risk: it changes money-facing output.", &["High risk: it changes money-facing output.", "Touches a file on the risky list."])
            .done(),
    );

    let line = Pipeline::change();
    let qc = nth(&line, StageKind::Qc, 1);
    items.push(
        Story::new(
            152,
            c(Want::Python),
            line,
            "Bump requests to 2.32 to pick up the CVE-2024-35195 fix",
            "Bump requests for CVE-2024-35195",
            3.0,
        )
        .risk(Risk::Low, Size::S, &[])
        .walk_to(qc)
        .checks(&[
            ("tests", "pytest -q", CheckOutcome::Passed),
            ("types", "mypy almanac", CheckOutcome::Skipped),
        ])
        .report(
            ReportStatus::Done,
            "Bumped requests to 2.32.3 and regenerated the lock file.",
            &[
                "pytest: 88 passed",
                "mypy is not installed here, so it was skipped",
            ],
        )
        .wait(
            "A check could not be run, so it proves nothing either way.",
            &["mypy was skipped: it is not installed."],
        )
        .done(),
    );

    // ---- Stopped: one of every kind ---------------------------------------

    let line = Pipeline::feature();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(160, c(Want::Node), line, "Add per-IP rate limiting to POST /login", "Rate-limit the login endpoint", 9.0)
            .risk(Risk::Medium, Size::M, &["Touches authentication"])
            .walk_to(build)
            .report(ReportStatus::Blocked, "Should a user behind a shared office NAT be limited per IP or per account? The two give very different lockout behaviour.", &[])
            .stop(StopKind::Question, "The agent needs a decision: limit per IP, or per account?")
            .done(),
    );

    let line = Pipeline::change();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(
            161,
            c(Want::Node),
            line,
            "Replace moment.js with date-fns to cut 60 KB from the bundle",
            "Replace moment.js with date-fns",
            20.0,
        )
        .walk_to(build)
        .stop(
            StopKind::NoReport,
            "Build ended three times without calling report_stage.",
        )
        .done(),
    );

    let line = Pipeline::feature();
    let build = nth(&line, StageKind::Build, 0);
    let mut s = Story::new(
        162,
        c(Want::Git),
        line,
        "Stream large CSV exports instead of building them in memory",
        "Stream CSV exports",
        40.0,
    )
    .risk(Risk::Medium, Size::L, &[])
    .walk_to(build);
    s.item.repairs = 2;
    s.item.rework = Some("Review: the stream is never flushed when the client disconnects, so the worker leaks a file handle.".into());
    items.push(
        s.stop(
            StopKind::RepairLoopExhausted,
            "Review sent it back twice and the file-handle leak is still there.",
        )
        .done(),
    );

    let line = Pipeline::change();
    let ship = nth(&line, StageKind::Ship, 0);
    items.push(
        Story::new(
            163,
            c(Want::Python),
            line,
            "Rename the `task_runner` module to `scheduler`",
            "Rename task_runner to scheduler",
            14.0,
        )
        .walk_to(ship)
        .checks(&[("tests", "pytest -q", CheckOutcome::Passed)])
        .stop(
            StopKind::ShipRefused,
            "main moved under it: 4 files conflict with the work that landed in WO-171.",
        )
        .done(),
    );

    let line = Pipeline::bug_fix();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(
            164,
            c(Want::Rust),
            line,
            "Refunds are a cent short when the order total has a third decimal place",
            "Fix refund rounding",
            11.0,
        )
        .external("orchard", 77, false)
        .risk(Risk::High, Size::S, &["Changes money-facing output"])
        .walk_to(build)
        .repro("cargo test refund_rounding")
        .stop(
            StopKind::TestWeakened,
            "The change marks `refund_rounding_half_cent` #[ignore] instead of fixing it.",
        )
        .done(),
    );

    let line = Pipeline::bug_fix();
    let rep = nth(&line, StageKind::Reproduce, 0);
    items.push(
        Story::new(
            165,
            c(Want::Node),
            line,
            "The checkout_total test fails on CI about one run in ten",
            "Flaky checkout_total test",
            26.0,
        )
        .walk_to(rep)
        .report(
            ReportStatus::Done,
            "Ran the test 200 times locally; it never failed.",
            &["for i in $(seq 200); do npm test -- checkout; done: 200 passed"],
        )
        .stop(
            StopKind::NoRepro,
            "Reproduce did not leave a command that fails before the fix.",
        )
        .done(),
    );

    let line = Pipeline::feature();
    let build = nth(&line, StageKind::Build, 0);
    let mut s = Story::new(
        166,
        c(Want::Git),
        line,
        "Add an end-to-end test of the signup flow against a real Postgres",
        "E2E test for signup",
        7.0,
    )
    .walk_to(build);
    s.item.waiting_on = Some("tcp:5432, held by WO-150".into());
    items.push(
        s.stop(
            StopKind::ResourceCollision,
            "Waited 10 minutes for port 5432, held by WO-150.",
        )
        .done(),
    );

    let line = Pipeline::feature();
    let build = nth(&line, StageKind::Build, 0);
    let mut s = Story::new(
        167,
        c(Want::Rust),
        line,
        "Port the scanner to async so a slow network drive cannot block the UI",
        "Make the scanner async",
        50.0,
    )
    .risk(Risk::Medium, Size::XL, &[])
    .walk_to(build);
    s.item.cost.add("claude-opus-4", 2_400_000, 180_000);
    items.push(
        s.stop(
            StopKind::BudgetExceeded,
            "Ran past the feature line's $4.00 budget.",
        )
        .done(),
    );

    let line = Pipeline::change();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(
            168,
            c(Want::Python),
            line,
            "Fix the mypy errors in almanac/task_3.py",
            "Fix mypy errors in task_3",
            2.0,
        )
        .walk_to(build)
        .stop(
            StopKind::LoopDetected,
            "The agent ran `mypy almanac/task_3.py` 12 times in a row without changing anything.",
        )
        .done(),
    );

    let line = Pipeline::change();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(
            169,
            c(Want::Node),
            line,
            "Restyle the settings page to match the new design",
            "Restyle the settings page",
            4.0,
        )
        .walk_to(build)
        .stop(
            StopKind::Pulled,
            "You pulled the cord: wait for the final mock-ups.",
        )
        .done(),
    );

    let line = Pipeline::change();
    let build = nth(&line, StageKind::Build, 0);
    items.push(
        Story::new(
            170,
            c(Want::NoGit),
            line,
            "Add a --dry-run flag to the release script",
            "Add --dry-run to the release script",
            1.0,
        )
        .walk_to(build)
        .stop(
            StopKind::Fault,
            "Could not open a workspace: the project is not a git repository.",
        )
        .done(),
    );

    // ---- Shipped ----------------------------------------------------------

    let watching = |h: f64| WatchOutcome::Watching { until: ago(-h) };
    let verified = |h: f64| WatchOutcome::Verified { at: ago(h) };
    let escaped = |signal: &str| WatchOutcome::Escaped {
        at: None,
        signal: signal.into(),
    };

    items.push(
        Story::new(
            171,
            c(Want::Python),
            Pipeline::change(),
            "Log the task id on every scheduler line",
            "Log the task id in the scheduler",
            20.0,
        )
        .ship("9f1c2ab4e77d", watching(40.0))
        .done(),
    );
    items.push(
        Story::new(
            172,
            c(Want::Rust),
            Pipeline::bug_fix(),
            "N+1 query on the order history page: 300 queries for 100 orders",
            "Fix N+1 query on order history",
            200.0,
        )
        .external("orchard", 64, false)
        .repro("cargo test order_history_query_count")
        .ship("3b7e09d1aa20", verified(30.0))
        .done(),
    );
    items.push(
        Story::new(
            173,
            c(Want::Node),
            Pipeline::bug_fix(),
            "CSV export garbles names with accents in Excel",
            "Fix CSV export encoding",
            120.0,
        )
        .external("lantern", 291, false)
        .ship(
            "c0ffee12d3a4",
            escaped("Issue lantern#291 was reopened: Excel on macOS still shows mojibake."),
        )
        .done(),
    );
    items.push(
        Story::new(
            174,
            c(Want::Git),
            Pipeline::feature(),
            "Add a health check endpoint for the load balancer",
            "Add /healthz",
            90.0,
        )
        .ship(
            "7a5d4c3b2e10",
            escaped("CI went red on main at 7a5d4c3b: health_check_reports_db_down failed."),
        )
        .done(),
    );
    items.push(
        Story::new(
            175,
            c(Want::Docs),
            Pipeline::change(),
            "Fix broken links in the getting-started guide",
            "Fix broken links in the docs",
            300.0,
        )
        .ship("1e2d3c4b5a69", verified(200.0))
        .done(),
    );

    // ---- Settled without shipping -----------------------------------------

    let line = Pipeline::pr_review();
    let qc = nth(&line, StageKind::Qc, 0);
    let mut s = Story::new(
        180,
        c(Want::Node),
        line,
        "Review PR #57: Add dark mode",
        "Review PR #57: dark mode",
        60.0,
    )
    .external("lantern", 57, true)
    .walk_to(qc);
    s.item.state = ItemState::Done {
        note: "Approved on GitHub.".into(),
    };
    s.item.stage = s.item.line.stages.len();
    items.push(s.done());

    let mut s = Story::new(
        181,
        c(Want::Node),
        Pipeline::change(),
        "Add rate limiting to login",
        "Rate-limit login (duplicate)",
        10.0,
    );
    let at = s.tick(0.5);
    s.item.state = ItemState::Scrapped {
        reason: "A duplicate of WO-160.".into(),
    };
    s.item.verdicts.push(QcVerdict {
        at,
        verdict: Verdict::Scrap {
            reason: "A duplicate of WO-160.".into(),
        },
        stage: None,
        design: None,
    });
    s.item
        .log(at, TrailKind::Scrapped, "Scrapped: a duplicate of WO-160.");
    items.push(s.done());

    // A rework at QC, then accepted: so first-pass yield is not 100%.
    let mut s = Story::new(
        182,
        c(Want::Git),
        Pipeline::change(),
        "Retry failed webhooks with exponential backoff",
        "Retry webhooks with backoff",
        150.0,
    );
    s.item.verdicts.push(QcVerdict {
        at: ago(149.0),
        verdict: Verdict::Rework {
            note: "Cap the backoff: it reaches 17 hours on the 16th try.".into(),
        },
        stage: Some(4),
        design: Some(false),
    });
    s.item.repairs = 1;
    items.push(s.ship("aa11bb22cc33", verified(100.0)).done());

    items.retain(|i| !i.project.as_str().is_empty());
    items
}

/// A smaller line for a fixture with many projects: a waiting item and a
/// stop or two on each of the first few, enough to crowd the floor.
pub fn crowded(cities: &[City], plans: &[Plan]) -> Vec<WorkItem> {
    let mut items = catalogue(cities, plans);
    for (i, city) in cities.iter().enumerate().skip(1).take(12) {
        use crate::model::CityKind;
        // The dependency and the test command are the project's own, so the
        // bump reads true whatever stack it lands on.
        let (dep, test) = match city.kind {
            CityKind::Node => ("express", "npm test"),
            CityKind::Python => ("pydantic", "pytest -q"),
            CityKind::Go => ("golang.org/x/net", "go test ./..."),
            _ => ("serde", "cargo test"),
        };
        let line = Pipeline::change();
        let qc = nth(&line, StageKind::Qc, 1);
        let title = format!("Upgrade {dep} in {}", city.name);
        items.push(
            Story::new(
                200 + i as u64,
                Some(city),
                line,
                &title,
                &title,
                2.0 + i as f64,
            )
            .walk_to(qc)
            .checks(&[("tests", test, CheckOutcome::Passed)])
            .report(
                ReportStatus::Done,
                &format!("Bumped {dep} and fixed the one call site its new version renamed."),
                &[&format!("{test}: passed")],
            )
            .wait("Ready for your verdict.", &[])
            .done(),
        );
    }
    items
}

/// Ids are unique, and the plan a pull-request review depends on is kept.
pub fn with_review(cities: &[City], plans: &[Plan]) -> Vec<WorkItem> {
    let mut items = super::starter_plans::review_items(cities, plans);
    items.extend(catalogue(cities, plans));
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mockdata::fixtures::fixtures;
    use std::collections::HashSet;

    fn seeded(name: &str) -> (Vec<City>, Vec<WorkItem>) {
        let spec = crate::mockdata::fixtures::fixture(name).unwrap();
        let cities: Vec<City> = spec
            .cities
            .iter()
            .map(|c| City {
                id: crate::CityId::new(&c.name),
                name: c.name.clone(),
                path: c.name.clone(),
                kind: c.stack,
                file_count: 10,
                has_git: !matches!(c.git, crate::mockdata::GitSpec::None),
                dirty_files: 0,
                structure: None,
            })
            .collect();
        let plans = (spec.starter_plans)(&cities);
        let items = (spec.starter_items)(&cities, &plans);
        (cities, items)
    }

    /// A story's commands and files must belong to the project it is told on.
    fn story_fits(item: &WorkItem, city: &City) {
        use crate::model::CityKind;
        let text = serde_json::to_string(item).unwrap();
        let has = |needles: &[&str]| needles.iter().any(|n| text.contains(n));
        let id = &item.id;
        let name = &city.name;
        if has(&["cargo ", ".rs\""]) {
            assert_eq!(city.kind, CityKind::Rust, "{id} runs cargo on {name}");
        }
        if has(&["npm ", "npx ", ".ts\"", ".spec.ts"]) {
            assert_eq!(city.kind, CityKind::Node, "{id} runs npm on {name}");
        }
        if has(&["pytest", "mypy", ".py"]) {
            assert_eq!(city.kind, CityKind::Python, "{id} runs pytest on {name}");
        }
        if text.contains("not a git repository") {
            assert!(!city.has_git, "{id} says {name} has no git, but it does");
        } else {
            assert!(city.has_git, "{id} needs git, but {name} has none");
        }
    }

    #[test]
    fn the_everyday_proving_ground_has_every_state_and_every_stop() {
        let (_, items) = seeded("kingdom-mirror");
        let states: HashSet<&str> = items.iter().map(|i| i.state.key()).collect();
        for want in ["waiting", "stopped", "shipped", "done", "scrapped"] {
            assert!(states.contains(want), "no {want} item: {states:?}");
        }
        for kind in StopKind::ALL {
            assert!(
                items.iter().any(|i| i.stop_kind() == Some(kind)),
                "no {kind:?} stop"
            );
        }
        let outcomes: HashSet<&str> = items
            .iter()
            .filter_map(|i| i.outcome.as_ref().map(|o| o.key()))
            .collect();
        assert_eq!(outcomes.len(), 3, "{outcomes:?}");
    }

    #[test]
    fn every_fixture_seeds_consistent_items() {
        for spec in fixtures() {
            let (cities, items) = seeded(spec.name);
            assert!(!items.is_empty(), "{} seeds no work orders", spec.name);
            let ids: HashSet<_> = items.iter().map(|i| &i.id).collect();
            assert_eq!(ids.len(), items.len(), "{} reuses an id", spec.name);
            for item in &items {
                let Some(city) = cities.iter().find(|c| c.id == item.project) else {
                    panic!("{} is on no project", item.id);
                };
                story_fits(item, city);
                // Nothing the engine would pick up the moment the server starts.
                assert!(!matches!(
                    item.state,
                    ItemState::Running | ItemState::Queued
                ));
                assert!(item.pending_effect.is_none());
                assert!(item.stage <= item.line.stages.len());
                if item.stop_kind().is_some() {
                    assert!(!crate::stop::remedies(item).is_empty(), "{}", item.id);
                }
                let json = serde_json::to_string(item).unwrap();
                let back: WorkItem = serde_json::from_str(&json).unwrap();
                assert_eq!(&back, item);
            }
        }
    }
}
