//! The queue: work items not yet finished, in the order the engine takes them.
//!
//! An item's place is its `priority` (higher first), then its age (older
//! first). Moving an item rewrites priorities so the order the user sees is
//! the order he set, and nothing else.

use crate::work::{WorkItem, WorkItemId};
use serde::{Deserialize, Serialize};

/// What the user asked to do with one item's place in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Move {
    /// To the front.
    Top,
    /// One place forward.
    Up,
    /// One place back.
    Down,
    /// To the back.
    Bottom,
}

fn age(item: &WorkItem) -> (u64, u64) {
    (
        item.created_at.map(|t| t.0 as u64).unwrap_or(0),
        item.id.number().unwrap_or(u64::MAX),
    )
}

/// Sorts `items` into queue order, in place.
pub fn sort(items: &mut [WorkItem]) {
    items.sort_by(|a, b| b.priority.cmp(&a.priority).then(age(a).cmp(&age(b))));
}

/// The unfinished items, in queue order.
pub fn ordered(items: &[WorkItem]) -> Vec<WorkItem> {
    let mut open: Vec<WorkItem> = items
        .iter()
        .filter(|i| !i.state.is_settled())
        .cloned()
        .collect();
    sort(&mut open);
    open
}

/// The new priority of every open item whose priority changes when `id`
/// makes `motion`. Empty when the move changes nothing or `id` is not queued.
pub fn reorder(items: &[WorkItem], id: &WorkItemId, motion: Move) -> Vec<(WorkItemId, i64)> {
    let open = ordered(items);
    let Some(from) = open.iter().position(|i| &i.id == id) else {
        return Vec::new();
    };
    let last = open.len() - 1;
    let to = match motion {
        Move::Top => 0,
        Move::Up => from.saturating_sub(1),
        Move::Down => (from + 1).min(last),
        Move::Bottom => last,
    };
    if to == from {
        return Vec::new();
    }
    let mut ids: Vec<&WorkItemId> = open.iter().map(|i| &i.id).collect();
    let moved = ids.remove(from);
    ids.insert(to, moved);
    // Strictly descending priorities, so the order holds on its own.
    let n = ids.len() as i64;
    ids.iter()
        .enumerate()
        .filter_map(|(k, id)| {
            let p = n - k as i64;
            let now = open.iter().find(|i| &i.id == *id)?.priority;
            (now != p).then(|| ((*id).clone(), p))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Timestamp;
    use crate::pipeline::Pipeline;
    use crate::work::ItemState;
    use crate::CityId;

    fn items(n: u64) -> Vec<WorkItem> {
        (1..=n)
            .map(|k| {
                WorkItem::new(
                    WorkItemId::numbered(k),
                    CityId::new("web"),
                    "x",
                    Pipeline::bug_fix(),
                    Some(Timestamp(k as i64)),
                )
            })
            .collect()
    }

    fn apply(items: &mut [WorkItem], id: u64, m: Move) {
        for (id, p) in reorder(items, &WorkItemId::numbered(id), m) {
            items.iter_mut().find(|i| i.id == id).unwrap().priority = p;
        }
    }

    fn order(items: &[WorkItem]) -> Vec<String> {
        ordered(items).iter().map(|i| i.id.to_string()).collect()
    }

    #[test]
    fn oldest_first_until_moved() {
        assert_eq!(order(&items(3)), ["WO-1", "WO-2", "WO-3"]);
    }

    #[test]
    fn moves_reorder_the_queue() {
        let mut it = items(4);
        apply(&mut it, 3, Move::Top);
        assert_eq!(order(&it), ["WO-3", "WO-1", "WO-2", "WO-4"]);
        apply(&mut it, 1, Move::Down);
        assert_eq!(order(&it), ["WO-3", "WO-2", "WO-1", "WO-4"]);
        apply(&mut it, 4, Move::Up);
        assert_eq!(order(&it), ["WO-3", "WO-2", "WO-4", "WO-1"]);
        apply(&mut it, 3, Move::Bottom);
        assert_eq!(order(&it), ["WO-2", "WO-4", "WO-1", "WO-3"]);
    }

    #[test]
    fn finished_items_are_not_queued() {
        let mut it = items(2);
        it[0].state = ItemState::Done { note: "ok".into() };
        assert_eq!(order(&it), ["WO-2"]);
        assert!(reorder(&it, &WorkItemId::numbered(1), Move::Down).is_empty());
        assert!(reorder(&it, &WorkItemId::numbered(2), Move::Top).is_empty());
    }
}
