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

/// The lines work can run on: the user's, then the built-ins. The same for
/// every project; `project` is only checked to exist.
/// A line that would not parse is left out here and named in the server log.
#[server(ListLines, "/api")]
pub async fn list_lines(project: String) -> Result<Vec<Pipeline>, ServerFnError> {
    project_root(&kingdom_core::CityId::new(project))?;
    let (lines, errors) = crate::factory::lines::all();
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
    project_root(&project)?;
    let line_id = line
        .filter(|l| !l.trim().is_empty())
        .unwrap_or_else(|| "bug-fix".to_string());
    let line = crate::factory::lines::find(&line_id).map_err(fail)?;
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

/// "Post comment" on an issue's decision at the gate after Design: posts the
/// comment (as the user edited it) on the issue, closes it if `close`, and
/// finishes the order without building. Returns the order.
#[server(AnswerIssue, "/api")]
pub async fn answer_issue(
    id: String,
    comment: String,
    close: bool,
) -> Result<WorkItem, ServerFnError> {
    crate::factory::engine::answer_issue(&kingdom_core::WorkItemId::new(id), &comment, close)
        .await
        .map_err(fail)
}

/// "Review" on the Pull requests screen: the pull request becomes a work
/// order on the PR review line. Returns it.
#[server(ReviewPullRequest, "/api")]
pub async fn review_pull_request(project: String, number: u64) -> Result<WorkItem, ServerFnError> {
    crate::factory::intake::review_pull_request(&kingdom_core::CityId::new(project), number)
        .await
        .map_err(fail)
}

/// "Take it in": a pull request, by its address, becomes a work order --
/// answering the comments on the user's own, reviewing (or re-reviewing)
/// anyone else's. Returns it.
#[server(TakePullRequest, "/api")]
pub async fn take_pull_request(url: String) -> Result<WorkItem, ServerFnError> {
    crate::factory::intake::take_pull_request(&url)
        .await
        .map_err(fail)
}

/// The gate after Design on feedback with nothing to build: post the
/// answers -- as edited, ticked or not -- and finish the order.
#[server(AnswerFeedback, "/api")]
pub async fn answer_feedback(
    id: String,
    plan: Vec<kingdom_core::CommentPlan>,
) -> Result<WorkItem, ServerFnError> {
    crate::factory::engine::answer_feedback(&kingdom_core::WorkItemId::new(id), plan)
        .await
        .map_err(fail)
}

/// Saves the user's edits to a feedback plan -- replies, ticks -- before he
/// approves it to be built or shipped.
#[server(EditFeedback, "/api")]
pub async fn edit_feedback(
    id: String,
    plan: Vec<kingdom_core::CommentPlan>,
) -> Result<WorkItem, ServerFnError> {
    crate::factory::engine::edit_feedback(&kingdom_core::WorkItemId::new(id), plan).map_err(fail)
}

/// "Fix these changes" on a pull request's review: the SAME order leaves
/// the PR review line for the one triage picks from the findings (a bug
/// fix, a change, a feature) and starts that line's work on the pull
/// request's branch; its Ship pushes there. Returns the order.
#[server(FixFindings, "/api")]
pub async fn fix_findings(id: String) -> Result<WorkItem, ServerFnError> {
    let id = kingdom_core::WorkItemId::new(id);
    let (item, findings) = review_and_findings(&id)?;
    let pr = item
        .external
        .clone()
        .filter(|e| e.key.starts_with("pr:"))
        .ok_or_else(|| fail("Only a pull request's review has findings to fix."))?;
    let body = format!("{}\n\n{}", findings.title.trim(), findings.body.trim());
    let line = crate::factory::intake::fix_line(&item.project, &pr, &item.title, &body).await;
    crate::factory::engine::apply(
        &id,
        kingdom_core::flow::Event::Verdict(Verdict::Reroute { line, note: body }),
    )
    .map_err(fail)
}

/// "File comments" on a pull request's review: files them on GitHub, marks
/// the review with what the pull request looked like, and closes it. A new
/// commit or comment after this brings it back through intake as a
/// re-review. Returns the review.
#[server(FileReview, "/api")]
pub async fn file_review(
    id: String,
    comments: Vec<kingdom_core::ReviewComment>,
    event: kingdom_core::ReviewEvent,
) -> Result<WorkItem, ServerFnError> {
    let id = kingdom_core::WorkItemId::new(id);
    let (item, _) = review_and_findings(&id)?;
    let run = item
        .run
        .clone()
        .ok_or_else(|| fail("This review has no run."))?;
    let url = crate::api::post_review_comments(run.to_string(), comments, event).await?;
    let number = item.external.as_ref().map(|e| e.number).unwrap_or(0);
    let root = project_root(&item.project)?;
    // What it looks like now, counting what was just filed. If GitHub cannot
    // be read, the review's own head stands in, and the next poll's count is
    // then "new" -- one extra re-review, rather than a missed one.
    let (head, count) = match crate::github::activity(&root, number).await {
        Ok(a) => a,
        Err(_) => {
            let head = crate::api::lock()?
                .plan(&run)
                .and_then(|p| {
                    p.workspace
                        .mode
                        .pull_request()
                        .map(|pr| pr.head_sha.clone())
                })
                .unwrap_or_default();
            (head, 0)
        }
    };
    crate::factory::engine::amend(&id, |i| {
        let mut next = i.clone();
        next.reviewed = Some(kingdom_core::ReviewedMark {
            head,
            comments: count,
            at: kingdom_core::Timestamp::now(),
            seen_only: false,
        });
        Some(next)
    })
    .map_err(fail)?;
    crate::factory::engine::apply(
        &id,
        kingdom_core::flow::Event::Verdict(Verdict::Close {
            note: format!(
                "Reviewed on GitHub: {url}. A new commit or comment brings it back for a re-review."
            ),
        }),
    )
    .map_err(fail)
}

/// "Seen, no action" on a work order about a pull request or issue: marks
/// it as it stands on GitHub now and closes it. A new commit or comment
/// brings it back through intake. Returns the order.
#[server(SetAsideItem, "/api")]
pub async fn set_aside_item(id: String) -> Result<WorkItem, ServerFnError> {
    let id = kingdom_core::WorkItemId::new(id);
    let item = crate::factory::engine::item(&id)
        .ok_or_else(|| fail("That work order is not in this factory."))?;
    if !matches!(&item.state, kingdom_core::ItemState::Waiting(g) if !g.before) {
        return Err(fail(format!(
            "{id} can be set aside only while it waits at quality control."
        )));
    }
    let external = item
        .external
        .clone()
        .ok_or_else(|| fail("Only a pull request or issue can be set aside as seen."))?;
    let mark = crate::factory::intake::seen_mark(&item.project, &external)
        .await
        .map_err(fail)?;
    crate::factory::engine::amend(&id, |i| {
        let mut next = i.clone();
        next.reviewed = Some(mark.clone());
        Some(next)
    })
    .map_err(fail)?;
    crate::factory::engine::apply(
        &id,
        kingdom_core::flow::Event::Verdict(Verdict::Close {
            note: crate::factory::intake::SEEN_NOTE.into(),
        }),
    )
    .map_err(fail)
}

/// A pull request's review item waiting at QC, and its findings.
#[cfg(feature = "ssr")]
fn review_and_findings(
    id: &kingdom_core::WorkItemId,
) -> Result<(WorkItem, kingdom_core::PullRequestReview), ServerFnError> {
    let item = crate::factory::engine::item(id)
        .ok_or_else(|| fail("That work order is not in this factory."))?;
    if !matches!(item.state, kingdom_core::ItemState::Waiting(_)) {
        return Err(fail(format!("{id} is not waiting for your judgement.")));
    }
    let findings = item
        .run
        .as_ref()
        .and_then(|r| crate::api::lock().ok()?.plan(r)?.pr_review.clone())
        .ok_or_else(|| fail("This review has no findings yet."))?;
    Ok((item, findings))
}

/// Moves an item in the queue, and returns every item, as the queue now stands.
#[server(MoveInQueue, "/api")]
pub async fn move_in_queue(
    id: String,
    motion: kingdom_core::queue::Move,
) -> Result<Vec<WorkItem>, ServerFnError> {
    crate::factory::engine::reorder(&kingdom_core::WorkItemId::new(id), motion).map_err(fail)?;
    Ok(crate::api::lock()?.items.clone())
}

/// Sets how many slots of `kind` the factory runs at once, and returns the
/// cap actually set (held inside its allowed range).
#[server(SetSlotCap, "/api")]
pub async fn set_slot_cap(
    kind: kingdom_core::work::SlotKind,
    n: usize,
) -> Result<usize, ServerFnError> {
    crate::factory::engine::set_most(kind, n).map_err(|e| fail(e.to_string()))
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

/// Starts every named stopped item again, each at the stage it stopped in.
/// Returns the items that moved; one that would not resume is skipped, not fatal.
#[server(ResumeAll, "/api")]
pub async fn resume_all(ids: Vec<String>) -> Result<Vec<WorkItem>, ServerFnError> {
    let moved: Vec<WorkItem> = ids
        .into_iter()
        .filter_map(|id| {
            crate::factory::engine::apply(
                &kingdom_core::WorkItemId::new(id),
                kingdom_core::flow::Event::Resume,
            )
            .ok()
        })
        .collect();
    crate::factory::engine::nudge();
    Ok(moved)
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
pub async fn plant_status(project: String) -> Result<kingdom_core::PlantStatus, ServerFnError> {
    use kingdom_core::{LineIsolation, PlantStatus};
    let project = kingdom_core::ProjectFilter::from_query(&project);
    let (root, projects) = {
        let k = crate::api::lock()?;
        let projects: Vec<(String, std::path::PathBuf)> = k
            .cities
            .iter()
            .filter(|c| project.includes(&c.id))
            .map(|c| (c.name.clone(), std::path::Path::new(&k.root).join(&c.path)))
            .collect();
        (k.root.clone(), projects)
    };
    let mut lines = Vec::new();
    for (name, _path) in projects {
        let (found, _) = crate::factory::lines::all();
        lines.extend(found.into_iter().map(|l| LineIsolation {
            project: name.clone(),
            line: l.name,
            isolation: l.isolation,
            ports: l.ports,
        }));
    }
    Ok(PlantStatus {
        machine: machine(),
        slots_used: crate::factory::engine::busy(&root, kingdom_core::work::SlotKind::Agent),
        slots_total: crate::factory::engine::most(kingdom_core::work::SlotKind::Agent),
        general_slots_used: crate::factory::engine::busy(
            &root,
            kingdom_core::work::SlotKind::General,
        ),
        general_slots_total: crate::factory::engine::most(kingdom_core::work::SlotKind::General),
        leases: crate::factory::leases::rows(),
        lines,
        namespaces_problem: crate::namespaces::availability()
            .err()
            .map(|e| e.to_string()),
        holding: crate::factory::engine::holding(&root),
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

/// Dispatch also confirms that an untrusted request may be worked.
#[server(name = DispatchRequest, prefix = "/api", input = leptos::server_fn::codec::Json)]
pub async fn dispatch_request(
    id: String,
    revision: usize,
    estimate: kingdom_core::intake::Estimate,
) -> Result<WorkItem, ServerFnError> {
    crate::factory::intake::confirm(&request_id(id), revision, estimate).map_err(fail)
}

#[server(DeclineRequest, "/api")]
pub async fn decline_request(id: String, reason: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::decline(&request_id(id), &reason).map_err(fail)
}

/// "Seen, no action" on a request from GitHub: closes it, watched, so a new
/// commit or comment brings it back.
#[server(SetAsideRequest, "/api")]
pub async fn set_aside_request(id: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::set_aside(&request_id(id))
        .await
        .map_err(fail)
}

/// The user says a request triage held as a repeat is not one.
#[server(OverruleDuplicate, "/api")]
pub async fn overrule_duplicate(id: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::overrule_duplicate(&request_id(id)).map_err(fail)
}

/// Sends a request through triage again.
#[server(RetriageRequest, "/api")]
pub async fn retriage_request(id: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::retriage(&request_id(id)).map_err(fail)
}

/// Scraps a request's work order and sends it back to the start of intake.
#[server(RestartRequest, "/api")]
pub async fn restart_request(id: String) -> Result<Request, ServerFnError> {
    crate::factory::intake::restart(&request_id(id))
        .await
        .map_err(fail)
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

// ------------------------------------------------------ measure & improve --

/// A line as the lines screen shows it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LineCard {
    pub line: Pipeline,
    /// The file every project runs it from, as text.
    pub raw: String,
    /// Whether the user already has his own file for it.
    pub own_file: bool,
    pub in_flight: usize,
}

/// One guidance file on the way into an agent's prompt.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct RecipeFile {
    pub path: String,
    pub bytes: usize,
    /// `read`, `duplicate` or `over the limit`.
    pub used: String,
    pub body: String,
}

/// Everything an agent working in a project is given, in order.
#[derive(Debug, Clone, PartialEq, Default, serde::Serialize, serde::Deserialize)]
pub struct Recipe {
    pub base_bytes: usize,
    pub guidance_limit: usize,
    pub guidance: Vec<RecipeFile>,
    pub skills: Vec<(String, String)>,
    pub charter_path: String,
    pub charter: Option<String>,
    /// What risk treats as sensitive here: the defaults and the charter's.
    pub sensitive: Vec<String>,
    /// Each agent stage's brief, by stage name.
    pub stages: Vec<(String, String)>,
    /// The remit each permission level is given, by level.
    pub remits: Vec<(String, String)>,
}

/// Reads a "YYYY-MM-DD" pair into a range, put right against today.
#[cfg(feature = "ssr")]
fn date_range(
    from: &str,
    to: &str,
    now: kingdom_core::Timestamp,
) -> Result<kingdom_core::range::DateRange, ServerFnError> {
    use kingdom_core::range::{day_of, parse_iso, DateRange};
    let read = |s: &str| parse_iso(s).ok_or_else(|| fail(format!("\"{s}\" is not a date.")));
    Ok(DateRange {
        from: read(from)?,
        to: read(to)?,
    }
    .clamp(day_of(now)))
}

/// How the factory is doing over a range of days, for one project or all.
#[server(FactoryMetrics, "/api")]
pub async fn factory_metrics(
    project: String,
    from: String,
    to: String,
) -> Result<kingdom_core::Metrics, ServerFnError> {
    let project = kingdom_core::ProjectFilter::from_query(&project);
    let now = kingdom_core::Timestamp::now().ok_or_else(|| fail("The clock is unreadable."))?;
    let range = date_range(&from, &to, now)?;
    let (start, end) = (range.start(), range.end(now));
    let k = crate::api::lock()?;
    let items: Vec<_> = k
        .items
        .iter()
        .filter(|i| project.includes(&i.project))
        .cloned()
        .collect();
    let triage = kingdom_core::metrics::triage_between(&k.requests, &project, start, end);
    drop(k);
    Ok(kingdom_core::Metrics {
        triage,
        ..kingdom_core::metrics::compute_between(&items, start, end, range.days())
    })
}

/// Where decisions, tokens, time and tool calls went over the last `days`,
/// narrowed to one project and one model when given.
#[server(FactoryInsights, "/api")]
pub async fn factory_insights(
    project: Option<String>,
    model: Option<String>,
    from: String,
    to: String,
) -> Result<kingdom_core::insights::Insights, ServerFnError> {
    use kingdom_core::insights::{Filter, ToolUse};
    use kingdom_core::{Entry, ToolOutcome};
    let k = crate::api::lock()?;
    let mut tools = Vec::new();
    for plan in &k.plans {
        let Some(item) = &plan.managed_by else {
            continue;
        };
        for entry in &plan.transcript {
            let Entry::Tool(t) = entry else { continue };
            let Some(outcome) = &t.outcome else { continue };
            let interrupted = outcome.is_interrupted();
            let (refused, result_bytes) = match outcome {
                ToolOutcome::Done { output, .. } => (false, output.len() as u64),
                ToolOutcome::Refused { reason } => (!interrupted, reason.len() as u64),
            };
            tools.push(ToolUse {
                item: item.to_string(),
                tool: t.tool.clone(),
                model: t.model.clone().unwrap_or_else(|| plan.model.clone()),
                at: t.at,
                ms: t.at.zip(t.settled_at).map(|(a, b)| (b.0 - a.0).max(0)),
                refused,
                interrupted,
                result_bytes,
            });
        }
    }
    let now = kingdom_core::Timestamp::now().ok_or_else(|| fail("The clock is unreadable."))?;
    let range = date_range(&from, &to, now)?;
    Ok(kingdom_core::insights::compute_between(
        &k.items,
        &tools,
        range.start(),
        range.end(now),
        range.days(),
        &Filter { project, model },
    ))
}

/// Every line, for the lines screen. Lines are global: one set for all projects.
#[server(LineCards, "/api")]
pub async fn line_cards() -> Result<(Vec<LineCard>, Vec<String>), ServerFnError> {
    let items = crate::api::lock()?.items.clone();
    let (lines, errors) = crate::factory::lines::all();
    let cards = lines
        .into_iter()
        .map(|line| LineCard {
            raw: crate::factory::lines::raw(&line.id).unwrap_or_default(),
            own_file: crate::factory::lines::own_file(&line.id).exists(),
            in_flight: items
                .iter()
                .filter(|i| i.line.id == line.id && !i.state.is_settled())
                .count(),
            line,
        })
        .collect();
    Ok((cards, errors.iter().map(|e| e.to_string()).collect()))
}

/// Sets fields of a line, by key. See `lines::set_fields`.
#[server(SetLineFields, "/api")]
pub async fn set_line_fields(
    line: String,
    edits: Vec<(String, String)>,
) -> Result<Pipeline, ServerFnError> {
    let edits: Vec<(&str, &str)> = edits
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    crate::factory::lines::set_fields(&line, &edits).map_err(fail)
}

/// Replaces the user's line file with `text`, if it reads as a line.
#[server(SaveLineRaw, "/api")]
pub async fn save_line_raw(line: String, text: String) -> Result<Pipeline, ServerFnError> {
    Pipeline::from_toml(
        &line,
        &format!("{line}.toml"),
        &text,
        kingdom_core::LineOrigin::default(),
    )
    .map_err(|e| fail(e.to_string()))?;
    crate::factory::lines::write_raw(&line, &text).map_err(fail)
}

/// Sets the model one station of a line runs on; empty for the default.
#[server(SetStageModel, "/api")]
pub async fn set_stage_model(
    line: String,
    stage: usize,
    model: String,
) -> Result<Pipeline, ServerFnError> {
    crate::factory::lines::set_stage_model(&line, stage, model.trim()).map_err(fail)
}

/// Sets how hard one station's model reasons; `None` for the model's default.
#[server(SetStageEffort, "/api")]
pub async fn set_stage_effort(
    line: String,
    stage: usize,
    effort: Option<kingdom_core::ModelEffort>,
) -> Result<Pipeline, ServerFnError> {
    crate::factory::lines::set_stage_effort(&line, stage, effort).map_err(fail)
}

/// One kind of agent stage's default model, for the lines screen.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct StageDefault {
    pub kind: kingdom_core::StageKind,
    /// The effective model, including any station override.
    pub model: String,
    /// The model inherited without this station's override.
    pub inherited: String,
    /// Whether the inherited model is a valid explicit preference.
    pub from_profile: bool,
    /// The user's own choice, if he made one.
    pub chosen: Option<String>,
    /// The station's reasoning override, if any.
    pub effort: Option<kingdom_core::ModelEffort>,
}

/// The agent stage kinds a model can be chosen for, in line order.
pub const MODEL_STAGE_KINDS: [kingdom_core::StageKind; 6] = [
    kingdom_core::StageKind::Triage,
    kingdom_core::StageKind::Reproduce,
    kingdom_core::StageKind::Spec,
    kingdom_core::StageKind::Build,
    kingdom_core::StageKind::Integrate,
    kingdom_core::StageKind::Review,
];

/// The model each agent stage kind gets when a line names none, for the
/// lines screen to show and edit.
#[server(StageDefaults, "/api")]
pub async fn stage_defaults() -> Result<Vec<StageDefault>, ServerFnError> {
    use crate::llm::catalogue::{catalogue, run_choice, stage_choice};
    let catalogue = catalogue().await;
    let settings = crate::profile::settings();
    let mut base = settings.clone();
    base.stage_models.clear();
    let run = run_choice(&catalogue, &base);
    let from_profile = base.model.as_deref() == Some(&run.model);
    Ok(MODEL_STAGE_KINDS
        .into_iter()
        .map(|kind| {
            let stage = kingdom_core::Stage::of(kind);
            StageDefault {
                kind,
                model: stage_choice(&catalogue, &settings, &stage, None).model,
                inherited: stage_choice(&catalogue, &base, &stage, None).model,
                from_profile,
                chosen: settings.stage_model(kind).map(str::to_string),
                effort: settings.stage_effort(kind),
            }
        })
        .collect())
}

/// Sets the user's default model for a kind of agent stage; empty returns it
/// to the inherited default.
#[server(SetStageDefault, "/api")]
pub async fn set_stage_default(
    kind: kingdom_core::StageKind,
    model: String,
) -> Result<(), ServerFnError> {
    if !MODEL_STAGE_KINDS.contains(&kind) {
        return Err(ServerFnError::new(format!(
            "{} does not run on a model",
            kind.label()
        )));
    }
    crate::profile::remember_stage_model(kind, Some(model)).map_err(|e| fail(e.to_string()))
}

/// Clear both overrides in one settings write so neither restores the other.
#[server(ResetStageDefault, "/api")]
pub async fn reset_stage_default(kind: kingdom_core::StageKind) -> Result<(), ServerFnError> {
    let mut settings = crate::profile::settings();
    settings.stage_models.remove(kind.key());
    settings.stage_efforts.remove(kind.key());
    crate::profile::save_settings(&settings).map_err(|e| fail(e.to_string()))
}

/// Sets the reasoning level for a kind of agent stage; `None` to inherit.
#[server(SetStageDefaultEffort, "/api")]
pub async fn set_stage_default_effort(
    kind: kingdom_core::StageKind,
    effort: Option<kingdom_core::ModelEffort>,
) -> Result<(), ServerFnError> {
    if !MODEL_STAGE_KINDS.contains(&kind) {
        return Err(ServerFnError::new(format!(
            "{} does not run on a model",
            kind.label()
        )));
    }
    crate::profile::remember_stage_effort(kind, effort).map_err(|e| fail(e.to_string()))
}

/// The user saying shipped work was wrong after all.
#[server(ReportEscape, "/api")]
pub async fn report_escape(id: String, signal: String) -> Result<WorkItem, ServerFnError> {
    crate::factory::watch::escape(&kingdom_core::WorkItemId::new(id), &signal).map_err(fail)
}

/// What an agent working in `project` reads, in the order it reads it.
#[server(AgentRecipe, "/api")]
pub async fn agent_recipe(project: String) -> Result<Recipe, ServerFnError> {
    use crate::llm::system_prompt::{self as sp, GuidanceUse};
    use kingdom_core::charter::{sensitive, CHARTER_FILE};
    use kingdom_core::{Executor, Permissions};
    let root = project_root(&kingdom_core::CityId::new(project))?;
    let factory_root = std::path::PathBuf::from(&crate::api::lock()?.root);
    let charter = std::fs::read_to_string(root.join(CHARTER_FILE)).ok();
    let (lines, _) = crate::factory::lines::all();
    let mut stages: Vec<(String, String)> = Vec::new();
    for stage in lines.iter().flat_map(|l| &l.stages) {
        let label = stage.kind.label().to_string();
        if stage.kind.executor() == Executor::Agent && !stages.iter().any(|(l, _)| *l == label) {
            stages.push((label, stage.kind.brief().to_string()));
        }
    }
    Ok(Recipe {
        base_bytes: sp::base_size(),
        guidance_limit: sp::GUIDANCE_LIMIT,
        guidance: sp::guidance_report(&root, &factory_root)
            .into_iter()
            .map(|(g, used)| RecipeFile {
                bytes: g.body.len(),
                used: match used {
                    GuidanceUse::Read => "read",
                    GuidanceUse::Duplicate => "duplicate",
                    GuidanceUse::OverLimit => "over the limit",
                }
                .into(),
                path: g.path,
                body: g.body,
            })
            .collect(),
        skills: crate::skills::discover(&root)
            .into_iter()
            .map(|s| (s.name, s.description))
            .collect(),
        charter_path: CHARTER_FILE.into(),
        sensitive: sensitive(charter.as_deref()),
        charter,
        stages,
        remits: [
            Permissions::ReadOnly,
            Permissions::Review,
            Permissions::Full,
        ]
        .into_iter()
        .map(|p| (format!("{p:?}"), sp::remit(p)))
        .collect(),
    })
}

/// "New conversation" on a work item's Discuss tab: a fresh side conversation
/// about it. An item may have several at once. Returns its plan id.
///
/// The conversation reads the item's run worktree and can change nothing --
/// see [`kingdom_core::Plan::discussing`]. `question` is the user's first
/// words.
#[server(StartDiscussion, "/api")]
pub async fn start_discussion(id: String, question: String) -> Result<String, ServerFnError> {
    let item_id = kingdom_core::WorkItemId::new(id);
    // What the run changed, read before the lock: it is a git call.
    let workspace = {
        let kingdom = crate::api::lock()?;
        kingdom
            .item(&item_id)
            .and_then(|i| i.run.as_ref())
            .and_then(|r| kingdom.plan(r))
            .map(|p| {
                let mut w = p.workspace.clone();
                w.path = std::path::Path::new(&kingdom.root)
                    .join(&w.path)
                    .to_string_lossy()
                    .into_owned();
                w
            })
    };
    let changed = match workspace {
        Some(w) => crate::review::changes(&w)
            .await
            .files
            .into_iter()
            .map(|f| f.path)
            .collect(),
        None => Vec::new(),
    };
    let mut kingdom = crate::api::lock()?;
    let question = question.trim();
    if question.is_empty() {
        return Err(fail("Ask something to start the discussion."));
    }
    let item = kingdom
        .item(&item_id)
        .cloned()
        .ok_or_else(|| fail("That work order is not in this factory."))?;
    if !can_discuss(&item) {
        return Err(fail(
            "Conversations open only while the work order waits for your verdict.",
        ));
    }
    let run = item
        .run
        .as_ref()
        .and_then(|r| kingdom.plan(r))
        .cloned()
        .ok_or_else(|| fail("No agent has worked on this yet, so there is nothing to discuss."))?;
    let plan_id = kingdom_core::PlanId::new(format!("plan-{}", crate::api::next_plan_number()));
    let mut plan = kingdom_core::Plan::discussing(
        plan_id.clone(),
        &run,
        &item_id,
        &item.title,
        discussion_brief(&item, &changed, question),
    );
    let root = std::path::PathBuf::from(&kingdom.root);
    crate::api::remember(&root, &mut plan);
    crate::events::pulse(&plan);
    kingdom.plans.push(plan);
    drop(kingdom);
    // The first answer: the same entry point the conversation view uses for
    // an unstarted plan, run in the background so Ask returns at once.
    let first = plan_id.to_string();
    tokio::spawn(async move {
        if let Err(e) = crate::api::draft_plan(first).await {
            leptos::logging::warn!("discussion did not start: {e}");
        }
    });
    Ok(plan_id.to_string())
}

/// Whether a new conversation may open about `item`: only while its finished
/// work waits for the user's verdict, so it never reads a retired worktree.
pub fn can_discuss(item: &WorkItem) -> bool {
    item.run.is_some() && matches!(&item.state, kingdom_core::ItemState::Waiting(g) if !g.before)
}

/// "Close" on one discussion: it alone is filed as history; the item and its
/// other discussions are untouched.
#[server(CloseDiscussion, "/api")]
pub async fn close_discussion(plan: String) -> Result<(), ServerFnError> {
    let plan_id = kingdom_core::PlanId::new(plan);
    let mut kingdom = crate::api::lock()?;
    if !kingdom.plan(&plan_id).is_some_and(|p| p.is_discussion()) {
        return Err(fail("That is not a discussion."));
    }
    crate::factory::engine::close_discussion(&mut kingdom, &plan_id);
    Ok(())
}

/// The first message of a discussion: what the work order is, where it
/// stands, and the user's question. The model reads the worktree for the rest.
#[cfg(feature = "ssr")]
pub(crate) fn discussion_brief(item: &WorkItem, changed: &[String], question: &str) -> String {
    let mut brief = format!(
        "I am reviewing work order {} at quality control and want to discuss it \
         before I decide. Nothing you say here changes the work order.\n\n\
         The request was:\n\n{}\n",
        item.id, item.request
    );
    if let Some(r) = &item.report {
        brief.push_str(&format!("\nThe last stage reported:\n\n{}\n", r.summary));
        for e in &r.evidence {
            brief.push_str(&format!("- {e}\n"));
        }
    }
    if !changed.is_empty() {
        brief.push_str("\nThe files it changed:\n");
        for f in changed {
            brief.push_str(&format!("- {f}\n"));
        }
    }
    brief.push_str(&format!(
        "\nThe work is in this workspace; read those files to answer.\n\nMy question: {question}"
    ));
    brief
}

/// What a work order's tool call has printed: the live tail of a command
/// still running, or what the call settled with. `None` when there is
/// nothing to show yet -- a running call that is not a command.
#[server(ToolOutput, "/api")]
pub async fn tool_output(
    item: String,
    plan: String,
    call: String,
) -> Result<Option<String>, ServerFnError> {
    let item = kingdom_core::WorkItemId::new(item);
    let plan = kingdom_core::PlanId::new(plan);
    let (owner, known) = {
        let k = crate::api::lock()?;
        let known = k.plan(&plan).is_some_and(|p| {
            p.transcript
                .iter()
                .any(|e| matches!(e, kingdom_core::Entry::Tool(t) if t.id == call))
        });
        (k.managing_item(&plan), known)
    };
    if owner.as_ref() != Some(&item) || !known {
        return Err(fail("That action is not part of this work order."));
    }
    if let Some((text, true)) = crate::tools::bash::live_output(&plan, &call, 200) {
        return Ok(Some(text));
    }
    let settled = crate::api::snapshot(&plan).and_then(|p| {
        p.transcript.iter().find_map(|e| match e {
            kingdom_core::Entry::Tool(t) if t.id == call && t.outcome.is_some() => {
                Some(t.report().to_string())
            }
            _ => None,
        })
    });
    Ok(settled.or_else(|| crate::tools::bash::live_output(&plan, &call, 200).map(|(t, _)| t)))
}
