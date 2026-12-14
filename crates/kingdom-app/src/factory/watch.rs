//! Watching shipped work for escapes (SPEC §5.6).
//!
//! Every shipped item is watched for its line's window, 48 hours unless the
//! line says otherwise. Every few minutes the engine looks for three signals
//! that the work was wrong after all:
//!
//! - it was **reverted**: a commit on the branch it landed on says
//!   "This reverts commit <sha>";
//! - its **issue was reopened** after it shipped;
//! - **CI went red** on the commit it landed.
//!
//! An escape is recorded on the item, lowers its line a level in its project
//! (and the snapshot of that line's unfinished items with it), files a
//! proposal saying so, and runs the retro. A window that closes clean marks
//! the work verified. `gh` failing -- not installed, not logged in, no CI --
//! is no signal at all, never an escape.

use super::{engine, kaizen, lines};
use crate::api::lock;
use kingdom_core::{flow, CityId, ItemState, Timestamp, WatchOutcome, WorkItem, WorkItemId};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How often the signals are read.
const EVERY: Duration = Duration::from_secs(5 * 60);

struct Desk {
    last: Option<Instant>,
    checking: bool,
}

fn desk() -> std::sync::MutexGuard<'static, Desk> {
    static DESK: Mutex<Desk> = Mutex::new(Desk {
        last: None,
        checking: false,
    });
    DESK.lock().unwrap_or_else(|e| e.into_inner())
}

/// One pass: close the watches whose window has passed, and read the signals
/// if it is time. The reading is spawned.
pub fn tick() {
    let Some(now) = Timestamp::now() else { return };
    let watching: Vec<WorkItemId> = match lock() {
        Ok(k) => k
            .items
            .iter()
            .filter(|i| matches!(i.outcome, Some(WatchOutcome::Watching { .. })))
            .map(|i| i.id.clone())
            .collect(),
        Err(_) => return,
    };
    for id in &watching {
        let _ = engine::amend(id, |i| flow::close_watch(i, now));
    }

    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    {
        let mut d = desk();
        if d.checking || d.last.is_some_and(|t| t.elapsed() < EVERY) {
            return;
        }
        d.checking = true;
        d.last = Some(Instant::now());
    }
    runtime.spawn(async {
        check().await;
        desk().checking = false;
    });
}

/// What the watch needs of one shipped item.
struct Watched {
    id: WorkItemId,
    project_root: PathBuf,
    commit: String,
    into: String,
    issue: Option<u64>,
    shipped_at: Option<Timestamp>,
}

/// Reads every watched item's signals once. Returns how many escaped.
pub async fn check() -> usize {
    let watched: Vec<Watched> = match lock() {
        Ok(k) => k
            .items
            .iter()
            .filter(|i| matches!(i.outcome, Some(WatchOutcome::Watching { .. })))
            .filter_map(|i| {
                let ItemState::Shipped { commit, into } = &i.state else {
                    return None;
                };
                let city = k.city(&i.project)?;
                Some(Watched {
                    id: i.id.clone(),
                    project_root: Path::new(&k.root).join(&city.path),
                    commit: commit.clone(),
                    into: into.clone(),
                    issue: i
                        .external
                        .as_ref()
                        .filter(|e| e.key.starts_with("issue:"))
                        .map(|e| e.number),
                    shipped_at: i.finished(),
                })
            })
            .collect(),
        Err(_) => return 0,
    };
    let mut escaped = 0;
    for w in watched {
        if let Some(signal) = signal(&w).await {
            match escape(&w.id, &signal) {
                Ok(_) => escaped += 1,
                Err(e) => leptos::logging::warn!("could not record {}'s escape: {e}", w.id),
            }
        }
    }
    escaped
}

async fn signal(w: &Watched) -> Option<String> {
    if let Some(sha) = reverted(&w.project_root, &w.commit, &w.into).await {
        return Some(format!("was reverted by {}", short(&sha)));
    }
    if let Some(number) = w.issue {
        if reopened(&w.project_root, number, w.shipped_at).await {
            return Some(format!("issue #{number} was reopened"));
        }
    }
    if ci_red(&w.project_root, &w.commit, &w.into).await {
        return Some(format!("CI failed on {} at {}", w.into, short(&w.commit)));
    }
    None
}

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(8)]
}

/// The commit after `commit` on `into` that reverts it, if any.
async fn reverted(root: &Path, commit: &str, into: &str) -> Option<String> {
    let out = tokio::process::Command::new("git")
        .args(["log", "--format=%H%x00%B%x1e", &format!("{commit}..{into}")])
        .current_dir(root)
        .output()
        .await
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let needle = format!("This reverts commit {commit}");
    String::from_utf8_lossy(&out.stdout)
        .split('\u{1e}')
        .find_map(|entry| {
            let (sha, body) = entry.trim().split_once('\0')?;
            body.contains(&needle).then(|| sha.to_string())
        })
}

/// Whether issue `number` was reopened after `since`.
async fn reopened(root: &Path, number: u64, since: Option<Timestamp>) -> bool {
    let Ok(repo) = crate::github::repository(root).await else {
        return false;
    };
    let path = format!("repos/{repo}/issues/{number}/events");
    let Ok(json) = crate::github::gh_text(root, &["api", &path]).await else {
        return false;
    };
    let Ok(serde_json::Value::Array(events)) = serde_json::from_str(&json) else {
        return false;
    };
    events.iter().any(|e| {
        e.get("event").and_then(|v| v.as_str()) == Some("reopened")
            && match (since, e.get("created_at").and_then(|v| v.as_str())) {
                (Some(since), Some(at)) => parse_time(at).is_some_and(|t| t > since.0),
                _ => true,
            }
    })
}

/// Whether a CI run on `commit` in `into` failed.
async fn ci_red(root: &Path, commit: &str, into: &str) -> bool {
    let Ok(json) = crate::github::gh_text(
        root,
        &[
            "run",
            "list",
            "--branch",
            into,
            "--commit",
            commit,
            "--json",
            "conclusion",
        ],
    )
    .await
    else {
        return false;
    };
    let Ok(serde_json::Value::Array(runs)) = serde_json::from_str(&json) else {
        return false;
    };
    runs.iter().any(|r| {
        matches!(
            r.get("conclusion").and_then(|v| v.as_str()),
            Some("failure" | "timed_out" | "startup_failure")
        )
    })
}

/// `2024-05-01T12:34:56Z` as milliseconds since the epoch.
fn parse_time(text: &str) -> Option<i64> {
    let (date, time) = text.trim_end_matches('Z').split_once('T')?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    let mut t = time
        .split(['.', '+'])
        .next()?
        .split(':')
        .map(|p| p.parse::<i64>().ok());
    let (h, min, s) = (t.next()??, t.next()??, t.next()??);
    // Days from the civil date, after Howard Hinnant.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 24 + h) * 60 + min) * 60_000 + s * 1000)
}

/// Records that `id` escaped, lowers its line, files the demotion and runs
/// the retro. Also what the ledger's "Report escape" calls.
pub fn escape(id: &WorkItemId, signal: &str) -> Result<WorkItem, String> {
    let signal = signal.trim();
    if signal.is_empty() {
        return Err("Say what went wrong.".into());
    }
    let now = Timestamp::now().ok_or("The clock is unreadable.")?;
    let item = engine::amend(id, |i| flow::escape(i, signal, Some(now)))?
        .ok_or_else(|| format!("{id} has not shipped, or its escape is already recorded."))?;
    if let Err(e) = demote(&item, signal, now) {
        leptos::logging::warn!("could not lower {}'s line: {e}", item.id);
    }
    if let Err(e) = kaizen::retro(&item.project) {
        leptos::logging::warn!("the retro after {}'s escape failed: {e}", item.id);
    }
    Ok(item)
}

/// Lowers the escaped item's line a level in its project: the line file, and
/// the snapshot every unfinished item on that line carries.
fn demote(item: &WorkItem, signal: &str, now: Timestamp) -> Result<(), String> {
    let project_root =
        engine::project_root(&item.project).ok_or("Its project is no longer in this factory.")?;
    let line = lines::find(&project_root, &item.line.id)?;
    let from = line.autonomy;
    if from.0 == 0 {
        return Ok(());
    }
    let to = kingdom_core::autonomy::demote(from);
    lines::set_autonomy(&project_root, &line.id, to)?;
    lower_in_flight(&item.project, &line.id, to);

    let root = PathBuf::from(&lock().map_err(|e| e.to_string())?.root);
    kaizen::file(
        &root,
        vec![kingdom_core::kaizen::demotion(
            item, &line, from, signal, now,
        )],
    );
    Ok(())
}

fn lower_in_flight(project: &CityId, line: &str, to: kingdom_core::Autonomy) {
    let ids: Vec<WorkItemId> = match lock() {
        Ok(k) => k
            .items
            .iter()
            .filter(|i| {
                &i.project == project
                    && i.line.id == line
                    && !i.state.is_settled()
                    && i.line.autonomy > to
            })
            .map(|i| i.id.clone())
            .collect(),
        Err(_) => return,
    };
    for id in ids {
        let _ = engine::amend(&id, |i| {
            let mut next = i.clone();
            next.line.autonomy = to;
            next.log(
                Timestamp::now(),
                kingdom_core::TrailKind::Note,
                format!("Its line was lowered to {to} after an escape."),
            );
            Some(next)
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_times_read_as_epoch_milliseconds() {
        assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse_time("2024-05-01T12:34:56Z"), Some(1_714_566_896_000));
        assert_eq!(parse_time("2000-03-01T00:00:01.5Z"), Some(951_868_801_000));
        assert_eq!(parse_time("yesterday"), None);
    }
}
