//! The queue: work items not yet finished, in the order the engine takes them.
//!
//! An item's place is its `priority` (higher first), then its age (older
//! first). Moving an item rewrites priorities so the order the user sees is
//! the order he set, and nothing else.

use crate::work::{SlotKind, WorkItem, WorkItemId};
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

/// The open items split by the pool they wait in or hold, each in queue order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Lanes {
    /// Waiting for, or holding, an agent slot.
    pub agent: Vec<WorkItem>,
    /// Waiting for, or holding, a general slot.
    pub general: Vec<WorkItem>,
    /// Needing no slot now: stopped, held at a gate, waiting on review.
    pub other: Vec<WorkItem>,
}

/// Splits the unfinished `items` into the agent queue, the general queue and
/// the rest, keeping queue order within each.
///
/// `holding` is the slot each running item holds right now, which follows
/// what its run is waiting on -- the model or a tool call -- rather than its
/// stage. An item not in it goes by `WorkItem::waiting_for`.
pub fn lanes(items: &[WorkItem], holding: &[(WorkItemId, SlotKind)]) -> Lanes {
    let mut out = Lanes::default();
    for item in ordered(items) {
        let now = holding
            .iter()
            .find(|(id, _)| *id == item.id)
            .map(|(_, k)| *k)
            .filter(|_| matches!(item.state, crate::ItemState::Running));
        match now.or_else(|| item.waiting_for()) {
            Some(SlotKind::Agent) => out.agent.push(item),
            Some(SlotKind::General) => out.general.push(item),
            None => out.other.push(item),
        }
    }
    out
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

    #[test]
    fn lanes_split_by_slot_and_keep_order() {
        let mut it = items(4);
        // WO-1, WO-2: first stage of a bug fix, queued for whatever it needs.
        it[2].state = ItemState::Stopped {
            why: "x".into(),
            kind: crate::StopKind::Pulled,
        };
        let l = lanes(&it, &[]);
        let ids = |v: &[WorkItem]| v.iter().map(|i| i.id.to_string()).collect::<Vec<_>>();
        assert!(ids(&l.other).contains(&"WO-3".to_string()));
        let all = [ids(&l.agent), ids(&l.general), ids(&l.other)].concat();
        assert_eq!(all.len(), 4);
        // Within a lane, queue order holds.
        for lane in [&l.agent, &l.general, &l.other] {
            let mut sorted = lane.clone();
            sort(&mut sorted);
            assert_eq!(ids(lane), ids(&sorted));
        }
    }

    /// WO-113: the queue follows what the agent is waiting on right now. A
    /// run sitting in a `bash` call is waiting on a tool, so it belongs in
    /// the general queue even though its stage is an agent stage.
    #[test]
    fn a_running_agent_stage_waiting_on_a_tool_is_in_the_general_lane() {
        let mut it = items(5);
        for item in &mut it {
            item.state = ItemState::Running;
            item.pending_effect = Some(crate::Effect::StartRun {
                stage: 0,
                attempt: 1,
            });
        }
        // All five are inside a tool call (bash), none is asking the model.
        let holding: Vec<(WorkItemId, SlotKind)> = it
            .iter()
            .map(|i| (i.id.clone(), SlotKind::General))
            .collect();
        let l = lanes(&it, &holding);
        assert_eq!(l.agent.len(), 0, "no item is waiting on the model");
        assert_eq!(l.general.len(), 5, "all five wait on a tool");
    }
}
