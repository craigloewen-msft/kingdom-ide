//! The ship station: landing an item's work, safely.
//!
//! The same steps as the user's Merge button, with one more in the middle:
//! the work is squashed onto the tip of its base, the line's checks are run
//! again **on that commit**, and only then is the base moved forward. Two
//! items that each passed on their own can still break each other; this is
//! where that is caught, and the second goes back to be built again rather
//! than landing.
//!
//! One ship at a time per project, through the project's merge queue lease
//! (see `leases`), so the tip a re-check ran on is still the tip when the
//! base moves. The floor shows who is waiting behind whom.

use kingdom_core::flow::Event;
use kingdom_core::{CheckOutcome, ItemState, LeaseMode, WorkItem};

/// Lands `item`'s work, or says why not. Always returns an event: shipping
/// cannot leave an item without an answer.
pub async fn ship(item: &WorkItem, attempt: u32) -> Event {
    let who = item.id.clone();
    let _held = match super::leases::acquire(
        &super::leases::merge_queue(item.project.as_str()),
        LeaseMode::Exclusive,
        &super::leases::holder(&item.id),
        None,
        || super::engine::item(&item.id).is_some_and(|i| i.state == ItemState::Running),
        move |w| super::engine::note_waiting(&who, w),
    )
    .await
    {
        Ok(held) => held,
        // Stopped while it queued; this answer will be refused.
        Err(why) => return Event::ShipRefused { why },
    };

    let Some(run) = item.run.clone() else {
        return Event::ShipRefused {
            why: format!("{} has no work to land: nothing was ever built.", item.id),
        };
    };
    let found = {
        let Ok(kingdom) = crate::api::lock() else {
            return Event::ShipRefused {
                why: "The factory's records could not be read.".into(),
            };
        };
        kingdom.plan(&run).and_then(|p| {
            let city = kingdom.city(&p.city)?;
            Some((
                p.workspace.clone(),
                std::path::Path::new(&kingdom.root).join(&city.path),
                std::path::PathBuf::from(&kingdom.root),
                p.status.is_settled(),
            ))
        })
    };
    let Some((workspace, city_root, root, settled)) = found else {
        return Event::ShipRefused {
            why: format!("{}'s run is no longer in the records.", item.id),
        };
    };
    if settled {
        return Event::ShipRefused {
            why: format!("{}'s workspace was already closed.", item.id),
        };
    }

    let doing = |what: &str| super::engine::note_doing(&item.id, Some(what.to_string()));
    doing("bringing the work onto the latest base");
    let message = commit_message(item);
    // Whether the base moved since the work was cut. If it did not, the commit
    // that lands is exactly the tree verify already passed, and running every
    // check again would only repeat a full build and test for no new answer.
    let id = &item.id;
    super::engine::note_command_started(id, "ship: rebase onto base", "git rebase + squash");
    let ready = crate::worktree::ready_to_land(&city_root, &workspace, &message).await;
    super::engine::note_command_finished(id, Some(if ready.is_ok() { 0 } else { 1 }));
    let rebased = match ready {
        Ok(crate::worktree::Ready::Land { rebased }) => rebased,
        Ok(crate::worktree::Ready::InPlace(_)) => false,
        Ok(crate::worktree::Ready::Refused(why)) => return Event::ShipRefused { why },
        Ok(crate::worktree::Ready::Diverged(why)) => {
            return Event::ShipNeedsRework {
                why: format!(
                    "It no longer applies cleanly on the latest base. Bring it up to date \
                     and resolve the conflicts.\n\n{why}"
                ),
                results: Vec::new(),
            }
        }
        Err(e) => {
            return Event::ShipRefused {
                why: format!("git failed while preparing to land: {e}"),
            }
        }
    };

    if let Some(stage) = super::executors::checks_before_ship(item).filter(|_| rebased) {
        let bench = match super::executors::Bench::for_item(item) {
            Ok(b) => b,
            Err(why) => return Event::ShipRefused { why },
        };
        let names: Vec<_> = stage.checks.iter().map(|c| c.name.as_str()).collect();
        doing(&format!(
            "ready-to-ship check: running {} on the latest base",
            names.join(", ")
        ));
        let results =
            super::executors::run_checks(&bench, &stage, &format!("ship-{attempt}")).await;
        if results.iter().any(|r| r.outcome == CheckOutcome::Failed) {
            let failed: Vec<_> = results
                .iter()
                .filter(|r| r.outcome == CheckOutcome::Failed)
                .map(|r| r.name.as_str())
                .collect();
            return Event::ShipNeedsRework {
                why: format!(
                    "Re-checked on the latest base before landing, and {} failed. Something \
                     that landed since this was verified conflicts with it.",
                    failed.join(", ")
                ),
                results,
            };
        }
    }

    doing("landing the commit");
    crate::terminal::shutdown(&run);
    crate::namespaces::shutdown(&run);

    super::engine::note_command_started(
        id,
        "ship: landing",
        if workspace.is_isolated() {
            "git land (fast-forward base)"
        } else {
            "git merge --squash"
        },
    );
    let finish = if workspace.is_isolated() {
        crate::worktree::land(&city_root, &workspace).await
    } else {
        crate::worktree::merge(&city_root, &workspace, &message).await
    };
    super::engine::note_command_finished(id, Some(if finish.is_ok() { 0 } else { 1 }));
    let finish = match finish {
        Ok(f) => f,
        Err(e) => {
            return Event::ShipRefused {
                why: format!("git failed while landing: {e}"),
            }
        }
    };

    let landed = match &finish {
        crate::worktree::Finish::Settled(kingdom_core::Outcome::Merged { commit, into }) => {
            Some((commit.clone(), into.clone()))
        }
        _ => None,
    };
    let why = match &finish {
        crate::worktree::Finish::Refused(w) | crate::worktree::Finish::Diverged(w) => w.clone(),
        _ => String::new(),
    };
    let _ = crate::api::conclude(&run, &workspace, &root, None, finish).await;

    match landed {
        Some((commit, into)) => Event::Shipped { commit, into },
        None if why.is_empty() => Event::ShipRefused {
            why: "The work did not land, and git gave no reason.".into(),
        },
        None => Event::ShipRefused { why },
    }
}

/// The one commit an item lands as.
fn commit_message(item: &WorkItem) -> String {
    let title = item.title.trim();
    let title = if title.is_empty() { "Update" } else { title };
    format!("{title}\n\nFactory-Order: {}", item.id)
}
