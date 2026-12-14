//! Where kaizen proposals are kept, and what applying one does.
//!
//! One JSON file per proposal in `<drawer>/kaizen/K-n.json`, written whole and
//! atomically, like the items beside them. The retro (`kingdom_core::kaizen`)
//! decides what to propose; this numbers and files what it raises, runs it
//! once a day per project and after every escape, and carries out a proposal
//! the user approves. Nothing here changes a line or a guidance file without
//! that approval -- except a demotion, which happens on the escape itself.

use super::{engine, lines, store};
use crate::api::lock;
use kingdom_core::kaizen::{self as core, Change, KaizenProposal, KaizenState, RetroInput};
use kingdom_core::{Bar, CityId, Timestamp};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// How often the retro runs on its own, per factory.
const RETRO_EVERY_MS: i64 = 24 * 60 * 60 * 1000;

fn dir(root: &Path) -> PathBuf {
    store::drawer(root).join("kaizen")
}

fn save(root: &Path, proposal: &KaizenProposal) -> Result<(), String> {
    let dir = dir(root);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let body = serde_json::to_vec_pretty(proposal).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!(".{}.tmp", proposal.id));
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, dir.join(format!("{}.json", proposal.id))).map_err(|e| e.to_string())
}

/// Every proposal filed in the factory at `root`, oldest first.
pub fn list(root: &Path) -> Vec<KaizenProposal> {
    let Ok(entries) = std::fs::read_dir(dir(root)) else {
        return Vec::new();
    };
    let mut all: Vec<KaizenProposal> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok())
        .collect();
    all.sort_by_key(KaizenProposal::number);
    all
}

/// Every proposal in the open factory.
pub fn all() -> Vec<KaizenProposal> {
    match lock() {
        Ok(k) if !k.root.is_empty() => list(Path::new(&k.root)),
        _ => Vec::new(),
    }
}

/// Numbers and records new proposals. Returns them as filed.
pub fn file(root: &Path, proposals: Vec<KaizenProposal>) -> Vec<KaizenProposal> {
    let first = list(root)
        .iter()
        .map(KaizenProposal::number)
        .max()
        .unwrap_or(0)
        + 1;
    let mut filed = Vec::new();
    for (next, mut p) in (first..).zip(proposals) {
        p.id = format!("{}{next}", KaizenProposal::PREFIX);
        match save(root, &p) {
            Ok(()) => filed.push(p),
            Err(e) => leptos::logging::warn!("could not file a kaizen proposal: {e}"),
        }
    }
    filed
}

/// Runs the retro over one project now and files what it raises.
pub fn retro(project: &CityId) -> Result<Vec<KaizenProposal>, String> {
    let (root, items) = {
        let k = lock().map_err(|e| e.to_string())?;
        (PathBuf::from(&k.root), k.items.clone())
    };
    let project_root = engine::project_root(project).ok_or("No such project in this factory.")?;
    let (lines, _) = lines::for_project(&project_root);
    let existing = list(&root);
    let now = Timestamp::now().ok_or("The clock is unreadable.")?;
    let raised = core::retro(&RetroInput {
        project,
        items: &items,
        lines: &lines,
        existing: &existing,
        now,
        bar: Bar::default(),
    });
    Ok(file(&root, raised))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct RetroState {
    last: Option<Timestamp>,
}

fn state_file(root: &Path) -> PathBuf {
    dir(root).join("retro.json")
}

/// Runs the retro over every project once a day. The last run is kept on
/// disk, so a server restarted every few seconds under `watch` does not run
/// it on every start.
pub fn tick() {
    static RUNNING: Mutex<()> = Mutex::new(());
    let Ok(_running) = RUNNING.try_lock() else {
        return;
    };
    let (root, projects) = match lock() {
        Ok(k) if !k.root.is_empty() => (
            PathBuf::from(&k.root),
            k.cities.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
        ),
        _ => return,
    };
    let Some(now) = Timestamp::now() else { return };
    let state: RetroState = std::fs::read_to_string(state_file(&root))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    if state.last.is_some_and(|t| now.0 - t.0 < RETRO_EVERY_MS) {
        return;
    }
    for project in &projects {
        if let Err(e) = retro(project) {
            leptos::logging::warn!("the retro could not run on {project}: {e}");
        }
    }
    let _ = std::fs::create_dir_all(dir(&root));
    let _ = std::fs::write(
        state_file(&root),
        serde_json::to_string(&RetroState { last: Some(now) }).unwrap_or_default(),
    );
}

fn change_state(
    id: &str,
    open_only: bool,
    act: impl FnOnce(&KaizenProposal) -> Result<KaizenState, String>,
) -> Result<KaizenProposal, String> {
    let root = PathBuf::from(&lock().map_err(|e| e.to_string())?.root);
    let mut proposal = list(&root)
        .into_iter()
        .find(|p| p.id == id)
        .ok_or_else(|| format!("There is no {id}."))?;
    if open_only && !proposal.is_open() {
        return Err(format!("{id} has already been {}.", proposal.state.key()));
    }
    proposal.state = act(&proposal)?;
    save(&root, &proposal)?;
    Ok(proposal)
}

/// Carries out an open proposal: writes the line file, or opens a work order
/// to change the guidance file. A demotion was carried out when it was filed;
/// applying it only acknowledges it.
pub fn apply(id: &str) -> Result<KaizenProposal, String> {
    change_state(id, true, |p| {
        let project_root =
            engine::project_root(&p.project).ok_or("Its project is no longer in this factory.")?;
        let note = match &p.change {
            Change::Promote { line, to, .. } => {
                lines::set_autonomy(&project_root, line, *to)?;
                format!("{line}.toml now runs at {to}.")
            }
            Change::LineSetting { line, field, value } => {
                lines::set_fields(&project_root, line, &[(field.as_str(), value.as_str())])?;
                format!("{line}.toml now has {field} = {value}.")
            }
            Change::Guidance { file, append } => {
                let line = lines::find(&project_root, "change")?;
                let request = format!(
                    "Add this to {file} in the project root, under a heading of its own if it \
                     has none, and change nothing else:\n\n{append}"
                );
                let item = engine::create_with(&p.project, &request, line, |item| {
                    item.title = format!("{}: {}", p.id, p.title);
                })?;
                format!("{} opened to add it to {file}.", item.id)
            }
            Change::Demoted { .. } => "Acknowledged.".to_string(),
        };
        Ok(KaizenState::Applied {
            at: Timestamp::now(),
            note,
        })
    })
}

/// Turns an open proposal down, with the reason. The retro will not raise
/// the same one again for its lookback.
pub fn dismiss(id: &str, reason: &str) -> Result<KaizenProposal, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Say why, so the retro learns from it.".into());
    }
    change_state(id, true, |_| {
        Ok(KaizenState::Dismissed {
            at: Timestamp::now(),
            reason: reason.to_string(),
        })
    })
}
