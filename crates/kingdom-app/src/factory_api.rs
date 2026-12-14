//! The factory's server functions: what the browser can ask of work items.
//!
//! Compiled on both targets, like `api.rs`: the browser gets the call, the
//! server gets the body. The bodies are thin -- each hands one request to the
//! engine (`factory::engine`), which owns every change to an item.

use kingdom_core::{Pipeline, Verdict, WorkItem};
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
        kingdom_core::flow::Event::Stop { why },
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

/// One saved check log for an item, by file name.
#[server(ItemLog, "/api")]
pub async fn item_log(id: String, name: String) -> Result<String, ServerFnError> {
    let root = std::path::PathBuf::from(&crate::api::lock()?.root);
    crate::factory::executors::read_log(&root, &kingdom_core::WorkItemId::new(id), &name)
        .ok_or_else(|| fail("There is no such log for that work order."))
}
