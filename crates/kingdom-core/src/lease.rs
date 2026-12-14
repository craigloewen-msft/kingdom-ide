//! Leases on shared resources (SPEC §9).
//!
//! Two items that both bind port 3000, or both merge into `main` at once,
//! collide. A lease turns that into a queue: the first holds the resource,
//! the next waits behind it and is told who it is waiting for, and a release
//! hands it on in arrival order.
//!
//! This is the book alone — pure, so the order is tested here. The server
//! keeps one behind a lock and wakes the waiters when it changes.

use crate::Timestamp;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, VecDeque};

/// How many may hold a resource at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeaseMode {
    /// One holder: a port, the merge queue.
    Exclusive,
    /// Up to this many: seats for running checks.
    Counted(usize),
}

impl LeaseMode {
    pub fn seats(self) -> usize {
        match self {
            LeaseMode::Exclusive => 1,
            LeaseMode::Counted(n) => n.max(1),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Held {
    /// An item's id, or a name for something outside the factory.
    pub holder: String,
    pub since: Option<Timestamp>,
}

/// What a request got.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Grant {
    Granted,
    /// Waiting. `behind` holds it now; `position` is 1 for next in line.
    Queued {
        behind: String,
        position: usize,
    },
}

/// One resource as the plant page shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leased {
    pub resource: String,
    pub mode: LeaseMode,
    pub holders: Vec<Held>,
    pub waiting: Vec<Held>,
}

#[derive(Debug, Clone)]
struct Entry {
    mode: LeaseMode,
    holders: Vec<Held>,
    queue: VecDeque<Held>,
}

#[derive(Debug, Clone, Default)]
pub struct LeaseBook {
    entries: BTreeMap<String, Entry>,
}

impl LeaseBook {
    /// Asks for `resource`. Asking again while holding or waiting is
    /// answered the same way and does not queue twice.
    pub fn request(
        &mut self,
        resource: &str,
        mode: LeaseMode,
        holder: &str,
        at: Option<Timestamp>,
    ) -> Grant {
        let entry = self
            .entries
            .entry(resource.to_string())
            .or_insert_with(|| Entry {
                mode,
                holders: Vec::new(),
                queue: VecDeque::new(),
            });
        if entry.holders.iter().any(|h| h.holder == holder) {
            return Grant::Granted;
        }
        if let Some(i) = entry.queue.iter().position(|h| h.holder == holder) {
            return queued(entry, i);
        }
        let held = Held {
            holder: holder.to_string(),
            since: at,
        };
        if entry.queue.is_empty() && entry.holders.len() < entry.mode.seats() {
            entry.holders.push(held);
            return Grant::Granted;
        }
        entry.queue.push_back(held);
        queued(entry, entry.queue.len() - 1)
    }

    /// Lets `resource` go. Returns whoever was granted it as a result.
    pub fn release(&mut self, resource: &str, holder: &str, at: Option<Timestamp>) -> Vec<String> {
        let Some(entry) = self.entries.get_mut(resource) else {
            return Vec::new();
        };
        entry.holders.retain(|h| h.holder != holder);
        let mut granted = Vec::new();
        while entry.holders.len() < entry.mode.seats() {
            let Some(mut next) = entry.queue.pop_front() else {
                break;
            };
            next.since = at;
            granted.push(next.holder.clone());
            entry.holders.push(next);
        }
        if entry.holders.is_empty() && entry.queue.is_empty() {
            self.entries.remove(resource);
        }
        granted
    }

    /// Stops waiting for `resource`, as when patience runs out.
    pub fn withdraw(&mut self, resource: &str, holder: &str) {
        if let Some(entry) = self.entries.get_mut(resource) {
            entry.queue.retain(|h| h.holder != holder);
            if entry.holders.is_empty() && entry.queue.is_empty() {
                self.entries.remove(resource);
            }
        }
    }

    /// Lets go of everything `holder` holds or waits for. Returns who was
    /// granted something as a result.
    pub fn release_all(&mut self, holder: &str, at: Option<Timestamp>) -> Vec<String> {
        let resources: Vec<String> = self.entries.keys().cloned().collect();
        let mut granted = Vec::new();
        for r in resources {
            self.withdraw(&r, holder);
            granted.extend(self.release(&r, holder, at));
        }
        granted
    }

    pub fn holds(&self, resource: &str, holder: &str) -> bool {
        self.entries
            .get(resource)
            .is_some_and(|e| e.holders.iter().any(|h| h.holder == holder))
    }

    /// What `holder` is waiting for, and on whom.
    pub fn blocked(&self, holder: &str) -> Option<(String, String)> {
        self.entries.iter().find_map(|(r, e)| {
            e.queue
                .iter()
                .any(|h| h.holder == holder)
                .then(|| (r.clone(), behind(e)))
        })
    }

    pub fn rows(&self) -> Vec<Leased> {
        self.entries
            .iter()
            .map(|(r, e)| Leased {
                resource: r.clone(),
                mode: e.mode,
                holders: e.holders.clone(),
                waiting: e.queue.iter().cloned().collect(),
            })
            .collect()
    }
}

fn behind(entry: &Entry) -> String {
    entry
        .holders
        .first()
        .map(|h| h.holder.clone())
        .unwrap_or_default()
}

fn queued(entry: &Entry, index: usize) -> Grant {
    Grant::Queued {
        behind: behind(entry),
        position: index + 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORT: &str = "tcp:3000";

    #[test]
    fn the_first_holds_and_the_next_waits_behind_it() {
        let mut book = LeaseBook::default();
        assert_eq!(
            book.request(PORT, LeaseMode::Exclusive, "WO-1", None),
            Grant::Granted
        );
        assert_eq!(
            book.request(PORT, LeaseMode::Exclusive, "WO-2", None),
            Grant::Queued {
                behind: "WO-1".into(),
                position: 1
            }
        );
        assert_eq!(
            book.request(PORT, LeaseMode::Exclusive, "WO-3", None),
            Grant::Queued {
                behind: "WO-1".into(),
                position: 2
            }
        );
        assert_eq!(book.blocked("WO-3"), Some((PORT.into(), "WO-1".into())));
        assert_eq!(book.blocked("WO-1"), None);
    }

    #[test]
    fn asking_twice_does_not_queue_twice() {
        let mut book = LeaseBook::default();
        book.request(PORT, LeaseMode::Exclusive, "WO-1", None);
        book.request(PORT, LeaseMode::Exclusive, "WO-2", None);
        assert_eq!(
            book.request(PORT, LeaseMode::Exclusive, "WO-1", None),
            Grant::Granted
        );
        assert!(matches!(
            book.request(PORT, LeaseMode::Exclusive, "WO-2", None),
            Grant::Queued { position: 1, .. }
        ));
        assert_eq!(book.rows()[0].waiting.len(), 1);
    }

    #[test]
    fn release_hands_on_in_arrival_order() {
        let mut book = LeaseBook::default();
        for who in ["WO-1", "WO-2", "WO-3"] {
            book.request(PORT, LeaseMode::Exclusive, who, None);
        }
        assert_eq!(book.release(PORT, "WO-1", None), vec!["WO-2".to_string()]);
        assert!(book.holds(PORT, "WO-2"));
        assert_eq!(book.release(PORT, "WO-2", None), vec!["WO-3".to_string()]);
        assert!(book.release(PORT, "WO-3", None).is_empty());
        assert!(book.rows().is_empty());
    }

    #[test]
    fn counted_seats_admit_that_many() {
        let mut book = LeaseBook::default();
        let seats = LeaseMode::Counted(2);
        assert_eq!(
            book.request("seat:checks", seats, "a", None),
            Grant::Granted
        );
        assert_eq!(
            book.request("seat:checks", seats, "b", None),
            Grant::Granted
        );
        assert!(matches!(
            book.request("seat:checks", seats, "c", None),
            Grant::Queued { position: 1, .. }
        ));
        assert_eq!(
            book.release("seat:checks", "a", None),
            vec!["c".to_string()]
        );
    }

    #[test]
    fn a_withdrawn_waiter_is_skipped() {
        let mut book = LeaseBook::default();
        for who in ["WO-1", "WO-2", "WO-3"] {
            book.request(PORT, LeaseMode::Exclusive, who, None);
        }
        book.withdraw(PORT, "WO-2");
        assert_eq!(book.release(PORT, "WO-1", None), vec!["WO-3".to_string()]);
    }

    #[test]
    fn release_all_frees_every_resource() {
        let mut book = LeaseBook::default();
        book.request(PORT, LeaseMode::Exclusive, "WO-1", None);
        book.request("merge queue: app", LeaseMode::Exclusive, "WO-1", None);
        book.request(PORT, LeaseMode::Exclusive, "WO-2", None);
        assert_eq!(book.release_all("WO-1", None), vec!["WO-2".to_string()]);
        assert_eq!(book.rows().len(), 1);
    }
}
