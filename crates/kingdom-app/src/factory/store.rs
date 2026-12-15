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
            let parsed = serde_json::from_str::<serde_json::Value>(&text)
                .map(without_verify)
                .and_then(serde_json::from_value::<WorkItem>);
            match parsed {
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

/// An item saved while lines still had a Verify station, brought up to date:
/// the station is dropped from its line, its stage index shifts down past it,
/// and an item that was at Verify is queued at what came next.
fn without_verify(mut item: serde_json::Value) -> serde_json::Value {
    let Some(stages) = item
        .pointer_mut("/line/stages")
        .and_then(|s| s.as_array_mut())
    else {
        return item;
    };
    let verify: Vec<usize> = stages
        .iter()
        .enumerate()
        .filter(|(_, s)| s.get("kind").and_then(|k| k.as_str()) == Some("Verify"))
        .map(|(i, _)| i)
        .collect();
    if verify.is_empty() {
        return item;
    }
    for &i in verify.iter().rev() {
        stages.remove(i);
    }
    let at = item.get("stage").and_then(|s| s.as_u64()).unwrap_or(0) as usize;
    let before = verify.iter().filter(|&&i| i < at).count();
    item["stage"] = serde_json::json!(at - before);
    if verify.contains(&at) {
        item["state"] = serde_json::json!("Queued");
        item["attempts"] = serde_json::json!(0);
        item["pending_effect"] = serde_json::Value::Null;
    }
    item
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

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, ItemState, Pipeline, StageKind, WorkItemId};

    /// A saved item as it was written while lines had a Verify station.
    fn saved_with_verify(stage: usize, state: serde_json::Value) -> serde_json::Value {
        let item = WorkItem::new(
            WorkItemId::numbered(1),
            CityId::new("web"),
            "t",
            Pipeline::bug_fix(),
            None,
        );
        let mut json = serde_json::to_value(&item).unwrap();
        let stages = json["line"]["stages"].as_array_mut().unwrap();
        let build = stages.iter().position(|s| s["kind"] == "Build").unwrap();
        let mut verify = stages[build].clone();
        verify["kind"] = "Verify".into();
        stages.insert(build + 1, verify);
        json["stage"] = stage.into();
        json["state"] = state;
        json
    }

    #[test]
    fn an_item_saved_with_a_verify_station_loads_without_it() {
        // At Build (4): untouched index, station gone from its line.
        let item: WorkItem =
            serde_json::from_value(without_verify(saved_with_verify(4, "Queued".into()))).unwrap();
        assert_eq!(item.line.stages.len(), Pipeline::bug_fix().stages.len());
        assert_eq!(item.stage_kind(), Some(StageKind::Build));

        // At QC (6, past Verify): shifts down and stays at QC.
        let item: WorkItem =
            serde_json::from_value(without_verify(saved_with_verify(6, "Queued".into()))).unwrap();
        assert_eq!(item.stage_kind(), Some(StageKind::Qc));

        // At Verify itself, running: queued at what came next.
        let mut json = saved_with_verify(5, "Running".into());
        json["pending_effect"] = serde_json::json!({"RunChecks": {"stage": 5, "attempt": 1}});
        let item: WorkItem = serde_json::from_value(without_verify(json)).unwrap();
        assert_eq!(item.stage_kind(), Some(StageKind::Qc));
        assert_eq!(item.state, ItemState::Queued);
        assert!(item.pending_effect.is_none());
    }
}
