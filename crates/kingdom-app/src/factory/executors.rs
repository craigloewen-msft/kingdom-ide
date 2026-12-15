//! Commands the engine runs itself: the repro, run to see it fail.
//!
//! A check is a command run in the item's workspace; its exit code is the
//! verdict and its output is kept as evidence. Nothing here asks a model.

use kingdom_core::{
    CheckOutcome, CheckResult, CityKind, Isolation, PlanId, WorkItem, WorkItemId, Workspace,
};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long one check may run before it is counted as failed.
pub const CHECK_PATIENCE: Duration = Duration::from_secs(20 * 60);

/// Where an item's checks run, and what stack they are guessed for.
pub struct Bench {
    pub item: WorkItemId,
    pub dir: PathBuf,
    pub kind: CityKind,
    pub workspace: Option<Workspace>,
    pub evidence: PathBuf,
    /// The run whose namespaces the checks enter, when it is walled off.
    pub run: Option<PlanId>,
    pub isolation: Isolation,
    pub city_root: PathBuf,
}

impl Bench {
    /// The item's run's workspace if it has one, else the project itself.
    pub fn for_item(item: &WorkItem) -> Result<Self, String> {
        let kingdom = crate::api::lock().map_err(|e| e.to_string())?;
        let city = kingdom
            .city(&item.project)
            .ok_or_else(|| format!("{}'s project is gone.", item.id))?;
        let root = PathBuf::from(&kingdom.root);
        let plan = item.run.as_ref().and_then(|r| kingdom.plan(r));
        let workspace = plan.map(|p| p.workspace.clone());
        let isolation = plan.map(|p| p.isolation).unwrap_or_default();
        let city_root = root.join(&city.path);
        let dir = match &workspace {
            Some(w) => PathBuf::from(&w.path),
            None => city_root.clone(),
        };
        Ok(Self {
            item: item.id.clone(),
            dir,
            kind: city.kind,
            workspace,
            evidence: super::store::evidence_dir(&root, &item.id),
            run: item.run.clone(),
            isolation,
            city_root,
        })
    }
}

/// Runs the repro Reproduce reported, to see it fail before anything is
/// fixed. A command that could not be found is `Skipped`, not a failure:
/// "command not found" is not the bug.
pub async fn confirm_red(bench: &Bench, cmd: &str, label: &str) -> CheckResult {
    let _seat = super::leases::check_seat(&bench.item).await;
    run_one(bench, "repro", cmd, &format!("{label}-repro.log"), true).await
}

async fn run_one(
    bench: &Bench,
    name: &str,
    cmd: &str,
    log_name: &str,
    missing_is_skipped: bool,
) -> CheckResult {
    let started = Instant::now();
    let enter = match enter(bench).await {
        Ok(prefix) => prefix,
        Err(why) => {
            return CheckResult {
                name: name.to_string(),
                cmd: cmd.to_string(),
                outcome: CheckOutcome::Failed,
                log: keep(&bench.evidence, log_name, &why),
                millis: 0,
            }
        }
    };
    let mut command = match enter.split_first() {
        Some((program, rest)) => {
            let mut c = tokio::process::Command::new(program);
            c.args(rest).arg("bash");
            c
        }
        None => tokio::process::Command::new("bash"),
    };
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

    super::engine::note_command_started(&bench.item, name, cmd);
    let ran = tokio::time::timeout(CHECK_PATIENCE, command.output()).await;
    let exit = match &ran {
        Ok(Ok(output)) => output.status.code(),
        _ => None,
    };
    super::engine::note_command_finished(&bench.item, exit);
    let (outcome, log) = match ran {
        Ok(Ok(output)) => {
            let mut log = String::from_utf8_lossy(&output.stdout).to_string();
            log.push_str(&String::from_utf8_lossy(&output.stderr));
            let missing = matches!(output.status.code(), Some(126 | 127));
            let outcome = if output.status.success() {
                CheckOutcome::Passed
            } else if missing && missing_is_skipped {
                log.push_str(&format!(
                    "\n[exited with {}: not runnable]\n",
                    output.status
                ));
                CheckOutcome::Skipped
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

/// The namespace prefix checks run under: the item's run's own, when it is
/// walled off, raised now if no turn has raised it yet. Empty on this
/// machine's network. An isolated run whose namespace cannot be entered is an
/// error, never a quiet fallback to the shared network.
async fn enter(bench: &Bench) -> Result<Vec<String>, String> {
    let Some(run) = bench.run.as_ref().filter(|_| bench.isolation.is_isolated()) else {
        return Ok(Vec::new());
    };
    let request = crate::namespaces::Request {
        isolation: bench.isolation,
        workspace: bench.dir.clone(),
        city_root: Some(bench.city_root.clone()),
        allowed: crate::services::mounts_for_plan(
            Some(&bench.city_root),
            crate::api::snapshot(run).and_then(|p| p.mounts).as_deref(),
        ),
    };
    crate::namespaces::ensure(run, &request)
        .await
        .map_err(|e| format!("The checks could not enter this work's own network: {e}\n"))?;
    let prefix = crate::namespaces::enter_prefix(run);
    if prefix.is_empty() {
        return Err("This work's own network could not be entered, so no check was run.\n".into());
    }
    Ok(prefix)
}

fn keep(dir: &Path, name: &str, body: &str) -> Option<String> {
    std::fs::create_dir_all(dir).ok()?;
    std::fs::write(dir.join(name), body).ok()?;
    Some(name.to_string())
}

/// Reads a kept log back, for the item page.
pub fn read_log(root: &Path, item: &kingdom_core::WorkItemId, name: &str) -> Option<String> {
    if name.contains('/') || name.contains("..") {
        return None;
    }
    std::fs::read_to_string(super::store::evidence_dir(root, item).join(name)).ok()
}
