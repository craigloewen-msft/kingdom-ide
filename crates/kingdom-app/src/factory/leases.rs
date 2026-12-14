//! Leases on what items share: ports, check seats, the merge queue.
//!
//! The book itself is `kingdom_core::lease`, pure and tested there. This keeps
//! the one the server uses, wakes waiters when it changes, and adds what only
//! a server can know: whether a port is already taken by something outside
//! the factory.
//!
//! What is leased, and why:
//! - `tcp:<port>` for each port a line declares (`Pipeline::ports`), when the
//!   item works on this machine's own network. Held from the first stage that
//!   needs it until the item stops or settles, because a server an agent
//!   started keeps the port between stages.
//! - `seat:checks`, a few at a time, so six items' test suites do not all
//!   compile at once on one machine.
//! - `merge queue: <project>`, one ship at a time per project, so the tip a
//!   re-check ran on is still the tip when the base moves.

use kingdom_core::{Grant, LeaseBook, LeaseMode, Leased, Timestamp, WorkItem, WorkItemId};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// How long an item waits for a port before it stops and asks the user.
const DEFAULT_PATIENCE: Duration = Duration::from_secs(10 * 60);

static PATIENCE_MS: AtomicU64 = AtomicU64::new(DEFAULT_PATIENCE.as_millis() as u64);

/// Who holds a port no item holds.
pub const OUTSIDE: &str = "a process outside the factory";

struct Leases {
    book: Mutex<LeaseBook>,
    changed: Notify,
}

fn leases() -> &'static Leases {
    static LEASES: OnceLock<Leases> = OnceLock::new();
    LEASES.get_or_init(|| Leases {
        book: Mutex::new(LeaseBook::default()),
        changed: Notify::new(),
    })
}

fn book() -> MutexGuard<'static, LeaseBook> {
    leases().book.lock().unwrap_or_else(|e| e.into_inner())
}

pub fn patience() -> Duration {
    Duration::from_millis(PATIENCE_MS.load(Ordering::Relaxed))
}

/// For tests: how long a port is waited for.
pub fn set_patience(patience: Duration) {
    PATIENCE_MS.store(patience.as_millis() as u64, Ordering::Relaxed);
}

pub fn port(port: u16) -> String {
    format!("tcp:{port}")
}

pub const CHECK_SEATS: &str = "seat:checks";

pub fn merge_queue(project: &str) -> String {
    format!("merge queue: {project}")
}

/// Seats for running checks: a quarter of the cores, and never fewer than two.
pub fn check_seats() -> LeaseMode {
    let cpus = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4);
    LeaseMode::Counted((cpus / 4).max(2))
}

/// Holds a lease until dropped.
#[must_use = "a lease is let go as soon as this is dropped"]
pub struct LeaseGuard {
    resource: String,
    holder: String,
    keep: bool,
}

impl LeaseGuard {
    /// Keeps holding after this guard is gone; let go with [`release_all`].
    pub fn keep(mut self) {
        self.keep = true;
    }
}

impl Drop for LeaseGuard {
    fn drop(&mut self) {
        if !self.keep {
            release(&self.resource, &self.holder);
        }
    }
}

fn release(resource: &str, holder: &str) {
    book().release(resource, holder, Timestamp::now());
    leases().changed.notify_waiters();
}

/// Lets go of everything `holder` holds or waits for.
pub fn release_all(holder: &str) {
    let changed = {
        let mut b = book();
        let had = b.rows().iter().any(|r| {
            r.holders.iter().any(|h| h.holder == holder)
                || r.waiting.iter().any(|h| h.holder == holder)
        });
        b.release_all(holder, Timestamp::now());
        had
    };
    if changed {
        leases().changed.notify_waiters();
    }
}

pub fn rows() -> Vec<Leased> {
    book().rows()
}

/// Waits for `resource`, telling `on_wait` what it is waiting behind each
/// time that changes. `patience` of `None` waits as long as it takes;
/// `wanted` going false gives up at once, as when the item is stopped while
/// it waits.
///
/// A port is also tried on the machine before it is granted: something the
/// factory did not start may already be listening there.
pub async fn acquire(
    resource: &str,
    mode: LeaseMode,
    holder: &str,
    patience: Option<Duration>,
    wanted: impl Fn() -> bool,
    mut on_wait: impl FnMut(Option<String>),
) -> Result<LeaseGuard, String> {
    let deadline = patience.map(|p| Instant::now() + p);
    let mut said: Option<String> = None;
    let mut say = |now: Option<String>, on_wait: &mut dyn FnMut(Option<String>)| {
        if now != said {
            said = now.clone();
            on_wait(now);
        }
    };
    loop {
        // Registered before the book is read, so a release between the read
        // and the wait still wakes this.
        let changed = leases().changed.notified();
        tokio::pin!(changed);
        changed.as_mut().enable();

        if !wanted() {
            book().withdraw(resource, holder);
            return Err(format!("Stopped waiting for {resource}."));
        }

        let held_already = book().holds(resource, holder);
        let grant = book().request(resource, mode, holder, Timestamp::now());
        let waiting_on = match grant {
            Grant::Granted => {
                let busy = !held_already && port_of(resource).is_some_and(port_taken);
                if !busy {
                    say(None, &mut on_wait);
                    return Ok(LeaseGuard {
                        resource: resource.to_string(),
                        holder: holder.to_string(),
                        keep: false,
                    });
                }
                // Something outside the factory has the port. Give the lease
                // back, so an item that does not need the port is not held
                // behind this one, and look again shortly.
                release(resource, holder);
                format!("{resource}, held by {OUTSIDE}")
            }
            Grant::Queued { behind, position } => {
                if position > 1 {
                    format!("{resource}, behind {behind} and {} more", position - 1)
                } else {
                    format!("{resource}, behind {behind}")
                }
            }
        };
        say(Some(waiting_on.clone()), &mut on_wait);

        let wait = Duration::from_millis(500);
        let wait = match deadline {
            Some(d) => {
                let left = d.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    book().withdraw(resource, holder);
                    say(None, &mut on_wait);
                    return Err(format!(
                        "Waited {} for {waiting_on}, and it is still taken.",
                        describe(patience.unwrap_or_default())
                    ));
                }
                wait.min(left)
            }
            None => wait,
        };
        let _ = tokio::time::timeout(wait, changed).await;
    }
}

fn describe(d: Duration) -> String {
    let secs = d.as_secs();
    if secs >= 60 {
        format!("{} minutes", secs / 60)
    } else {
        format!("{secs} seconds")
    }
}

fn port_of(resource: &str) -> Option<u16> {
    resource.strip_prefix("tcp:")?.parse().ok()
}

/// Whether something is already listening on `port`, on either loopback or
/// every interface.
fn port_taken(port: u16) -> bool {
    ["127.0.0.1", "0.0.0.0"]
        .iter()
        .any(|host| std::net::TcpListener::bind((*host, port)).is_err())
}

/// The holder name an item leases under.
pub fn holder(id: &WorkItemId) -> String {
    id.to_string()
}

/// The ports `item` must lease before it runs anything: its line's, when it
/// works on this machine's own network. An item with a network of its own
/// has every port to itself.
pub fn ports_for(item: &WorkItem) -> Vec<u16> {
    if item.effective_isolation().is_isolated() {
        return Vec::new();
    }
    item.line.ports.clone()
}

/// Whether `id` is still being worked on, and so still wants what it waits for.
fn still_running(id: &WorkItemId) -> bool {
    super::engine::item(id).is_some_and(|i| i.state == kingdom_core::ItemState::Running)
}

/// Takes every port `item` needs, and keeps them until the item stops,
/// waits on a person or settles. `Err` is why one could not be had in time.
pub async fn hold_ports(item: &WorkItem) -> Result<(), String> {
    let holder = holder(&item.id);
    for p in ports_for(item) {
        let id = item.id.clone();
        let guard = acquire(
            &port(p),
            LeaseMode::Exclusive,
            &holder,
            Some(patience()),
            || still_running(&item.id),
            move |w| super::engine::note_waiting(&id, w),
        )
        .await?;
        guard.keep();
    }
    Ok(())
}

/// A seat to run checks in. Never times out: every seat is let go when its
/// checks end, and checks have their own time limit. `None` when the item
/// stopped while it waited.
pub async fn check_seat(id: &WorkItemId) -> Option<LeaseGuard> {
    let who = id.clone();
    acquire(
        CHECK_SEATS,
        check_seats(),
        &holder(id),
        None,
        || still_running(id),
        move |w| super::engine::note_waiting(&who, w),
    )
    .await
    .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_port_taken_outside_the_factory_is_waited_for() {
        // Every interface, since `port_taken` checks 0.0.0.0 too: a port
        // free only on loopback may be in use elsewhere once we let go.
        let listener = std::net::TcpListener::bind("0.0.0.0:0").unwrap();
        let p = listener.local_addr().unwrap().port();
        let mut seen = Vec::new();
        let refused = acquire(
            &port(p),
            LeaseMode::Exclusive,
            "WO-test-outside",
            Some(Duration::from_millis(300)),
            || true,
            |w| seen.push(w),
        )
        .await;
        let Err(why) = refused else {
            panic!("the port was taken")
        };
        assert!(why.contains(OUTSIDE));
        assert!(seen.iter().flatten().any(|w| w.contains(OUTSIDE)));
        assert!(!rows().iter().any(|r| r.resource == port(p)));

        drop(listener);
        // Inside a plan with a network of its own, the factory mirrors every
        // port a process listens on to the host side and keeps holding it, so
        // the port is genuinely still taken after the drop. There is nothing to
        // grant then; the refusal above is the part of the test that matters.
        if port_taken(p) {
            return;
        }
        let after = acquire(
            &port(p),
            LeaseMode::Exclusive,
            "WO-test-outside",
            Some(Duration::from_secs(2)),
            || true,
            |_| {},
        )
        .await;
        // Once let go it is granted -- unless a test running alongside was
        // handed the same ephemeral port meanwhile, which is still "taken".
        match after {
            Ok(held) => drop(held),
            Err(why) => assert!(why.contains(OUTSIDE) && port_taken(p), "{why}"),
        }
    }

    #[tokio::test]
    async fn a_waiter_is_woken_when_the_holder_lets_go() {
        let resource = "tcp-free:test-wake";
        let first = acquire(resource, LeaseMode::Exclusive, "A", None, || true, |_| {})
            .await
            .unwrap();
        let waiter = tokio::spawn(async move {
            let mut seen = Vec::new();
            let g = acquire(
                resource,
                LeaseMode::Exclusive,
                "B",
                None,
                || true,
                |w| seen.push(w),
            )
            .await
            .unwrap();
            drop(g);
            seen
        });
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(first);
        let seen = tokio::time::timeout(Duration::from_secs(2), waiter)
            .await
            .expect("woken")
            .unwrap();
        assert_eq!(
            seen.first().cloned().flatten().as_deref(),
            Some("tcp-free:test-wake, behind A")
        );
        assert_eq!(seen.last().cloned().flatten(), None);
    }
}
