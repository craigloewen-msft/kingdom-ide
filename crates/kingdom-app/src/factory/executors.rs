//! The deterministic stations: the checks an item must pass.
//!
//! A check is a command run in the item's workspace; its exit code is the
//! verdict and its output is kept as evidence. Nothing here asks a model.

use kingdom_core::{CheckOutcome, CheckResult, CityKind, Stage, WorkItem, Workspace};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long one check may run before it is counted as failed.
pub const CHECK_PATIENCE: Duration = Duration::from_secs(20 * 60);

/// Where an item's checks run, and what stack they are guessed for.
pub struct Bench {
    pub dir: PathBuf,
    pub kind: CityKind,
    pub workspace: Option<Workspace>,
    pub evidence: PathBuf,
}

impl Bench {
    /// The item's run's workspace if it has one, else the project itself.
    pub fn for_item(item: &WorkItem) -> Result<Self, String> {
        let kingdom = crate::api::lock().map_err(|e| e.to_string())?;
        let city = kingdom
            .city(&item.project)
            .ok_or_else(|| format!("{}'s project is gone.", item.id))?;
        let root = PathBuf::from(&kingdom.root);
        let workspace = item
            .run
            .as_ref()
            .and_then(|r| kingdom.plan(r))
            .map(|p| p.workspace.clone());
        let dir = match &workspace {
            Some(w) => PathBuf::from(&w.path),
            None => root.join(&city.path),
        };
        Ok(Self {
            dir,
            kind: city.kind,
            workspace,
            evidence: super::store::evidence_dir(&root, &item.id),
        })
    }
}

/// Runs every check `stage` names, in order, and reports each.
pub async fn run_checks(bench: &Bench, stage: &Stage, label: &str) -> Vec<CheckResult> {
    let mut out = Vec::new();
    for check in &stage.checks {
        let Some(cmd) = check.resolve(bench.kind) else {
            out.push(CheckResult {
                name: check.name.clone(),
                cmd: String::new(),
                outcome: CheckOutcome::Skipped,
                log: None,
                millis: 0,
            });
            continue;
        };
        let log_name = format!("{label}-{}.log", sanitise(&check.name));
        out.push(run_one(bench, &check.name, &cmd, &log_name).await);
    }
    out
}

async fn run_one(bench: &Bench, name: &str, cmd: &str, log_name: &str) -> CheckResult {
    let started = Instant::now();
    let mut command = tokio::process::Command::new("bash");
    command
        .arg("-lc")
        .arg(cmd)
        .current_dir(&bench.dir)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    if let Some(ws) = &bench.workspace {
        for (k, v) in crate::tools::child_environment(&crate::tools::Sandbox::new(ws.clone())) {
            command.env(k, v);
        }
    }

    let (outcome, log) = match tokio::time::timeout(CHECK_PATIENCE, command.output()).await {
        Ok(Ok(output)) => {
            let mut log = String::from_utf8_lossy(&output.stdout).to_string();
            log.push_str(&String::from_utf8_lossy(&output.stderr));
            let outcome = if output.status.success() {
                CheckOutcome::Passed
            } else {
                log.push_str(&format!("\n[exited with {}]\n", output.status));
                CheckOutcome::Failed
            };
            (outcome, log)
        }
        Ok(Err(e)) => (
            CheckOutcome::Failed,
            format!("could not run `{cmd}`: {e}\n"),
        ),
        Err(_) => (
            CheckOutcome::Failed,
            format!(
                "`{cmd}` did not finish within {} minutes.\n",
                CHECK_PATIENCE.as_secs() / 60
            ),
        ),
    };

    CheckResult {
        name: name.to_string(),
        cmd: cmd.to_string(),
        outcome,
        log: keep(&bench.evidence, log_name, &log),
        millis: started.elapsed().as_millis() as u64,
    }
}

fn keep(dir: &Path, name: &str, body: &str) -> Option<String> {
    std::fs::create_dir_all(dir).ok()?;
    std::fs::write(dir.join(name), body).ok()?;
    Some(name.to_string())
}

fn sanitise(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// Every check the item's line runs before it ships, for the re-check at the
/// ship station: the same checks, on the commit that will land.
pub fn checks_before_ship(item: &WorkItem) -> Option<Stage> {
    let checks: Vec<_> = item
        .line
        .stages
        .iter()
        .filter(|s| !s.checks.is_empty())
        .flat_map(|s| s.checks.clone())
        .collect();
    (!checks.is_empty()).then(|| {
        let mut stage = Stage::of(kingdom_core::StageKind::Verify);
        stage.checks = checks;
        stage
    })
}

/// Reads a kept log back, for the item page.
pub fn read_log(root: &Path, item: &kingdom_core::WorkItemId, name: &str) -> Option<String> {
    if name.contains('/') || name.contains("..") {
        return None;
    }
    std::fs::read_to_string(super::store::evidence_dir(root, item).join(name)).ok()
}
