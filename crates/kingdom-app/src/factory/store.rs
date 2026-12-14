//! Where work items are kept.
//!
//! One JSON file per item, written whole and atomically (temp file, then
//! rename), beside the plans in the factory's own drawer of the profile.
//! Every transition is also appended to `events.jsonl`, which is the history
//! metrics are computed from later; the item files are the truth the engine
//! restarts from.
//!
//! Items are numbered per factory rather than per project, so `WO-12` names
//! one thing whichever project filter is on.

use kingdom_core::flow::Event;
use kingdom_core::{ItemState, Timestamp, WorkItem, WorkItemId};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) fn drawer(root: &Path) -> PathBuf {
    crate::profile::kingdom_dir(root)
}

fn items_dir(root: &Path) -> PathBuf {
    drawer(root).join("items")
}

/// Where an item's evidence is copied, so it outlives the worktree.
pub fn evidence_dir(root: &Path, id: &WorkItemId) -> PathBuf {
    drawer(root).join("evidence").join(id.as_str())
}

pub fn save(root: &Path, item: &WorkItem) -> std::io::Result<()> {
    let dir = items_dir(root);
    std::fs::create_dir_all(&dir)?;
    let body = serde_json::to_vec_pretty(item)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = dir.join(format!(".{}.tmp", item.id));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, dir.join(format!("{}.json", item.id)))
}

/// Every item recorded for this factory, oldest first. A file that will not
/// parse is skipped and reported, rather than stopping the floor opening.
pub fn load(root: &Path) -> Vec<WorkItem> {
    let Ok(entries) = std::fs::read_dir(items_dir(root)) else {
        return Vec::new();
    };
    let mut items: Vec<WorkItem> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            match serde_json::from_str::<WorkItem>(&text) {
                Ok(item) => Some(item),
                Err(e) => {
                    leptos::logging::warn!("skipping unreadable work item {}: {e}", p.display());
                    None
                }
            }
        })
        .collect();
    items.sort_by_key(|i| i.number());
    items
}

/// The number the next item takes: one above the highest recorded.
pub fn next_number(items: &[WorkItem]) -> u64 {
    items.iter().map(WorkItem::number).max().unwrap_or(0) + 1
}

/// One line of `events.jsonl`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventRecord {
    pub at: Option<Timestamp>,
    pub item: WorkItemId,
    pub line: String,
    pub stage: usize,
    pub event: Event,
    /// Where the event left the item.
    pub state: ItemState,
    pub to_stage: usize,
}

pub fn append_event(root: &Path, record: &EventRecord) -> std::io::Result<()> {
    let dir = drawer(root);
    std::fs::create_dir_all(&dir)?;
    let mut line = serde_json::to_string(record)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    line.push('\n');
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("events.jsonl"))?
        .write_all(line.as_bytes())
}

/// Every recorded transition, oldest first.
pub fn events(root: &Path) -> Vec<EventRecord> {
    std::fs::read_to_string(drawer(root).join("events.jsonl"))
        .unwrap_or_default()
        .lines()
        .filter_map(|l| serde_json::from_str(l).ok())
        .collect()
}
