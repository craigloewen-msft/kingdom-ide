//! The factory's server functions: what the browser can ask of work items.
//!
//! Compiled on both targets, like `api.rs`: the browser gets the call, the
//! server gets the body. The bodies are thin -- each hands one request to the
//! engine (`factory::engine`), which owns every change to an item.

use kingdom_core::{IntakeOverview, Pipeline, Request, Verdict, WorkItem};
use leptos::prelude::*;

#[cfg(feature = "ssr")]
fn fail(why: impl Into<String>) -> ServerFnError {
    ServerFnError::new(why.into())
}

#[cfg(feature = "ssr")]
fn project_root(project: &kingdom_core::CityId) -> Result<std::path::PathBuf, ServerFnError> {
    let k = crate::api::lock()?;
    let city = k
        .city(project)
        .ok_or_else(|| fail("No such project in this factory."))?;
    Ok(std::path::Path::new(&k.root).join(&city.path))
}

/// Every work item in the open factory, oldest first.
#[server(ListItems, "/api")]
pub async fn list_items() -> Result<Vec<WorkItem>, ServerFnError> {
    Ok(crate::api::lock()?.items.clone())
}

/// One work item.
#[server(GetItem, "/api")]
pub async fn get_item(id: String) -> Result<WorkItem, ServerFnError> {
    crate::factory::engine::item(&kingdom_core::WorkItemId::new(id))
        .ok_or_else(|| fail("That work order is not in this factory."))
}

/// The lines a project can take work on: its own, the user's, the built-ins.
/// A line that would not parse is left out here and named in the server log.
#[server(ListLines, "/api")]
pub async fn list_lines(project: String) -> Result<Vec<Pipeline>, ServerFnError> {
    let root = project_root(&kingdom_core::CityId::new(project))?;
    let (lines, errors) = crate::factory::lines::for_project(&root);
    for e in errors {
        leptos::logging::warn!("a line did not load: {e:?}");
    }
    Ok(lines)
}

/// Puts a request on a line. `line` defaults to the bug-fix line.
#[server(CreateWorkItem, "/api")]
pub async fn create_work_item(
    project: String,
    request: String,
    line: Option<String>,
) -> Result<WorkItem, ServerFnError> {
    let project = kingdom_core::CityId::new(project);
    let root = project_root(&project)?;
    let line_id = line
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "bug-fix".to_string());
    let line = crate::factory::lines::find(&root, &line_id).map_err(fail)?;
    if line.needs_pull_request() {
        return Err(fail(format!(
            "The {} line works on a pull request; start it from the pull requests screen.",
            line.name
        )));
    }
    crate::factory::engine::create(&project, &request, line).map_err(fail)
}

/// The user's judgement on an item waiting at QC.
#[server(QcVerdict, "/api")]
pub async fn qc_verdict(id: String, verdict: Verdict) -> Result<WorkItem, ServerFnError> {
    let verdict = match verdict {
        Verdict::Rework { note } if note.trim().is_empty() => {
            return Err(fail("Say what needs to change, so the line knows."))
        }
        Verdict::Scrap { reason } if reason.trim().is_empty() => {
            return Err(fail("Say why it is being scrapped, for the record."))
        }
        v => v,
    };
    crate::factory::engine::apply(
        &kingdom_core::WorkItemId::new(id),
        kingdom_core::flow::Event::Verdict(verdict),
    )
    .map_err(fail)
}

/// Pulls the cord on one item: whatever it is doing stops, and it waits.
#[server(StopItem, "/api")]
pub async fn stop_item(id: String, why: Option<String>) -> Result<WorkItem, ServerFnError> {
    let why = why
        .filter(|w| !w.trim().is_empty())
        .unwrap_or_else(|| "Stopped by you.".to_string());
    crate::factory::engine::apply(
        &kingdom_core::WorkItemId::new(id),
        kingdom_core::flow::Event::Stop {
            why,
            kind: kingdom_core::StopKind::Pulled,
        },
    )
    .map_err(fail)
}

/// Starts a stopped item again, at the stage it stopped in.
#[server(ResumeItem, "/api")]
pub async fn resume_item(id: String) -> Result<WorkItem, ServerFnError> {
    crate::factory::engine::apply(
        &kingdom_core::WorkItemId::new(id),
        kingdom_core::flow::Event::Resume,
    )
    .map_err(fail)
}

/// Answers a stop with one of the remedies it offers (`stop::remedies`). The
/// kinds that ask for words -- an answer, a note, a reason -- refuse to go on
/// without them.
#[server(ApplyRemedy, "/api")]
pub async fn apply_remedy(
    id: String,
    kind: kingdom_core::RemedyKind,
    text: String,
) -> Result<WorkItem, ServerFnError> {
    let item = crate::factory::engine::apply(
        &kingdom_core::WorkItemId::new(id),
        kingdom_core::flow::Event::Remedy(kingdom_core::Remedy::new(kind, text)),
    )
    .map_err(fail)?;
    crate::factory::engine::nudge();
    Ok(item)
}

/// What the machine is carrying: load, slots, who holds what, and how each
/// line's work is walled off -- the lines of `project` only, if one is named.
#[server(PlantStatusNow, "/api")]
pub async fn plant_status(
    project: Option<String>,
) -> Result<kingdom_core::PlantStatus, ServerFnError> {
    use kingdom_core::{LineIsolation, PlantStatus};
    let (root, projects) = {
        let k = crate::api::lock()?;
        let projects: Vec<(String, std::path::PathBuf)> = k
            .cities
            .iter()
            .filter(|c| project.as_deref().is_none_or(|p| c.id.as_str() == p))
            .map(|c| (c.name.clone(), std::path::Path::new(&k.root).join(&c.path)))
            .collect();
        (k.root.clone(), projects)
    };
    let mut lines = Vec::new();
    for (name, path) in projects {
        let (found, _) = crate::factory::lines::for_project(&path);
        lines.extend(found.into_iter().map(|l| LineIsolation {
            project: name.clone(),
            line: l.name,
            isolation: l.isolation,
            ports: l.ports,
        }));
    }
    Ok(PlantStatus {
        machine: machine(),
        slots_used: crate::factory::engine::busy(&root),
        slots_total: crate::factory::engine::MOST_RUNNING,
        leases: crate::factory::leases::rows(),
        lines,
        namespaces_problem: crate::namespaces::availability()
            .err()
            .map(|e| e.to_string()),
    })
}

/// The machine's cores, load and memory, from `/proc`. Zeros where it cannot
/// be read, rather than an error: the rest of the plant is still worth seeing.
#[cfg(feature = "ssr")]
fn machine() -> kingdom_core::Machine {
    let mut m = kingdom_core::Machine {
        cpus: std::thread::available_parallelism().map_or(0, |n| n.get()),
        ..Default::default()
    };
    if let Ok(load) = std::fs::read_to_string("/proc/loadavg") {
        for (slot, v) in m.load.iter_mut().zip(load.split_whitespace()) {
            *slot = v.parse().unwrap_or(0.0);
        }
    }
    if let Ok(info) = std::fs::read_to_string("/proc/meminfo") {
        for line in info.lines() {
            let kb = || {
                line.split_whitespace()
                    .nth(1)
                    .and_then(|v| v.parse().ok())
                    .unwrap_or(0)
            };
            if line.starts_with("MemTotal:") {
                m.mem_total_kb = kb();
            } else if line.starts_with("MemAvailable:") {
                m.mem_available_kb = kb();
            }
        }
    }
    m
}

/// One saved check log for an item, by file name.
#[server(ItemLog, "/api")]
pub async fn item_log(id: String, name: String) -> Result<String, ServerFnError> {
    let root = std::path::PathBuf::from(&crate::api::lock()?.root);
    crate::factory::executors::read_log(&root, &kingdom_core::WorkItemId::new(id), &name)
        .ok_or_else(|| fail("There is no such log for that work order."))
}

// ---------------------------------------------------------------- intake --

#[cfg(feature = "ssr")]
fn request_id(id: String) -> kingdom_core::RequestId {
    kingdom_core::RequestId::new(id)
}

/// Every intake request, oldest first, and whether intake is switched on.
#[server(ListRequests, "/api")]
pub async fn list_requests() -> Result<(Vec<Request>, bool), ServerFnError> {
    let requests = crate::api::lock()?.requests.clone();
    Ok((requests, crate::factory::intake::is_on()))
}

/// The intake switch, and every configured source with how its last poll went.
#[server(IntakeStatus, "/api")]
pub async fn intake_status() -> Result<IntakeOverview, ServerFnError> {
    Ok(crate::factory::intake::overview())
}

/// Switches intake on or off. Off, nothing is polled or dispatched; triage
/// still runs, so what arrived is ready when it comes back on.
#[server(SetIntakeOn, "/api")]
pub async fn set_intake_on(on: bool) -> Result<(), ServerFnError> {
    crate::factory::intake::switch(on).map_err(fail)
}

/// Polls every source now rather than at the next interval.
#[server(PollSources, "/api")]
pub async fn poll_sources() -> Result<usize, ServerFnError> {
    crate::factory::intake::poll().await.map_err(fail)
}

/// An order for triage to route: the user's words, no line chosen.
#[server(SubmitRequest, "/api")]
pub async fn submit_request(project: String, text: String) -> Result<Request, ServerFnError> {
    let project = kingdom_core::CityId::new(project);
    project_root(&project)?;
    crate::factory::intake::order(&project, &text).map_err(fail)
}

/// The user's dispatch: onto `line`, or the one triage chose. His press is
/// the confirmation an untrusted request needs.
#[server(DispatchRequest, "/api")]
pub async fn dispatch_request(id: String, line: Option<String>) -> Result<WorkItem, ServerFnError> {
    let line = line.filter(|l| !l.trim().is_empty());
    crate::factory::intake::confirm(&request_id(id), line.as_deref()).map_err(fail)
}

#[server(DeclineRequest, "/api")]
pub async fn decline_request(id: String, reason: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::decline(&request_id(id), &reason).map_err(fail)
}

/// Sends a request through triage again.
#[server(RetriageRequest, "/api")]
pub async fn retriage_request(id: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::retriage(&request_id(id)).map_err(fail)
}

/// Accepts every one of `ids` that is still waiting at QC, low risk and
/// green. Returns how many were accepted; anything that has changed since
/// the user looked is left for him.
#[server(AcceptBatch, "/api")]
pub async fn accept_batch(ids: Vec<String>) -> Result<usize, ServerFnError> {
    let mut accepted = 0;
    for id in ids {
        let id = kingdom_core::WorkItemId::new(id);
        let ok = crate::factory::engine::item(&id).is_some_and(|i| i.batch_acceptable());
        if ok
            && crate::factory::engine::apply(
                &id,
                kingdom_core::flow::Event::Verdict(Verdict::Accept),
            )
            .is_ok()
        {
            accepted += 1;
        }
    }
    Ok(accepted)
}
