//! The agent runs that do a work item's stages.
//!
//! One run (a [`Plan`] with `managed_by` set) per item, opened the first time
//! an agent stage starts and kept for the item's life. The worktree and the
//! conversation carry over from stage to stage, so the builder can read what
//! reproduce found, and the user reads one log per item. What the model is
//! *shown* of earlier stages is narrower than the log -- see [`briefed`].
//!
//! A stage attempt is one turn: the run's remit is set from the stage, it is
//! told what the stage is for and which attempt this is, and the turn ends
//! when it calls `report_stage` (or runs out of rounds). The engine reads the
//! report afterwards; nothing here decides what happens next.

use crate::api::{lock, update};
use crate::llm::catalogue;
use kingdom_core::{
    Entry, ModelChoice, Plan, PlanId, Speaker, ToolCall, ToolOutcome, Turn, WorkItem, WorkItemId,
    WorkspaceMode,
};

/// The run an item's stages happen in, opened if it has none yet.
pub async fn ensure(item: &WorkItem) -> Result<PlanId, String> {
    if let Some(run) = &item.run {
        let kingdom = lock().map_err(|e| e.to_string())?;
        match kingdom.plan(run) {
            Some(plan) if !plan.status.is_settled() => return Ok(run.clone()),
            // A fix whose run already pushed and settled, sent back by Ship
            // (its pull request conflicts on GitHub): a fresh checkout of
            // the branch as it now stands, below.
            Some(_) if item.fixes.is_some() => {}
            Some(_) => {
                return Err(format!(
                    "{}'s workspace has already been closed, so there is nowhere to work.",
                    item.id
                ))
            }
            // Forgotten from the records -- open a fresh one below.
            None => {}
        }
    }
    open(item).await
}

async fn open(item: &WorkItem) -> Result<PlanId, String> {
    let choice = catalogue::run_choice(&catalogue::catalogue().await, &crate::profile::settings());

    let city_root = {
        let kingdom = lock().map_err(|e| e.to_string())?;
        let city = kingdom
            .city(&item.project)
            .ok_or_else(|| format!("{}'s project is no longer in this factory.", item.id))?;
        std::path::Path::new(&kingdom.root).join(&city.path)
    };

    let isolation = item.effective_isolation();
    if isolation.is_isolated() {
        crate::namespaces::availability().map_err(|e| e.to_string())?;
    }

    let id = PlanId::new(format!("plan-{}", crate::api::next_plan_number()));
    let mut plan = match (pull_request_of(item), &item.fixes) {
        (Some(number), _) => open_on_pull_request(&id, item, &city_root, number, &choice).await?,
        (None, Some(pr)) => {
            let workspace = fix_workspace(&city_root, pr.number).await?;
            Plan::opened(
                id.clone(),
                item.project.clone(),
                &item.request,
                &choice,
                workspace,
                isolation,
            )
        }
        (None, None) => {
            let workspace = crate::worktree::prepare(
                &city_root,
                &WorkspaceMode::default(),
                &kingdom_core::slug_for_prompt(&item.title),
            )
            .await
            .map_err(|e| format!("Could not cut a workspace for {}: {e}", item.id))?;
            Plan::opened(
                id.clone(),
                item.project.clone(),
                &item.request,
                &choice,
                workspace,
                isolation,
            )
        }
    };
    plan.title = item.title.clone();
    plan.managed_by = Some(item.id.clone());
    crate::api::open_plan(plan, None).map_err(|e| e.to_string())?;

    super::engine::set_run(&item.id, &id)?;
    Ok(id)
}

/// A checkout of pull request `number`'s own branch, for an item that fixes
/// it: read fresh from GitHub, refused up front if it could never be pushed.
async fn fix_workspace(
    city_root: &std::path::Path,
    number: u64,
) -> Result<kingdom_core::Workspace, String> {
    let (pull, remote) = crate::github::view(city_root, number).await?;
    let pr = kingdom_core::PullRequestRef::of(&pull, remote);
    if let Some(why) = pr.unpushable() {
        return Err(why);
    }
    crate::worktree::prepare(city_root, &WorkspaceMode::PullRequestFix(pr), "")
        .await
        .map_err(|e| format!("Could not check out #{number}'s branch: {e}"))
}

/// The pull request an item is about, if it is about one.
fn pull_request_of(item: &WorkItem) -> Option<u64> {
    item.external
        .as_ref()
        .filter(|e| e.key.starts_with("pr:"))
        .map(|e| e.number)
}

/// A run checked out on a pull request's head, as a pull request's review opens
/// one: read again from GitHub, fetched into its own worktree, with the
/// push-refusing hook written and the review's remit.
async fn open_on_pull_request(
    id: &PlanId,
    item: &WorkItem,
    city_root: &std::path::Path,
    number: u64,
    choice: &ModelChoice,
) -> Result<Plan, String> {
    use kingdom_core::{pull_request, NoteKind, PullRequestRef};

    let (pull, remote) = crate::github::view(city_root, number).await?;
    let discussion = crate::github::discussion(city_root, number).await;
    let mode = WorkspaceMode::PullRequest(PullRequestRef::of(&pull, remote));
    let workspace = crate::worktree::prepare(city_root, &mode, "")
        .await
        .map_err(|e| format!("Could not check out #{number} for {}: {e}", item.id))?;
    let mut pull = pull;
    if let Some(checked_out) = workspace.mode.pull_request() {
        pull.head_sha = checked_out.head_sha.clone();
    }
    let mut plan = Plan::opened_for_review(
        id.clone(),
        item.project.clone(),
        pull_request::review_title(&pull),
        pull_request::review_prompt(&pull, "", discussion.as_ref().ok()),
        choice,
        workspace.clone(),
        item.effective_isolation(),
    );
    if let Ok(d) = discussion {
        plan.pr_discussion = Some(d);
    }
    if let Err(e) = crate::tools::write_review_hooks(std::path::Path::new(&workspace.path)) {
        plan.note(
            NoteKind::Failed,
            format!("The hook that stops this checkout pushing could not be written ({e})."),
        );
    }
    Ok(plan)
}

/// What the run is told at the start of a stage attempt.
///
/// `charter` is the project's `.factory/charter.md`. It is given whole once,
/// at the first attempt of the line's first agent stage -- the run keeps one
/// conversation for the whole item, so later stages already have it.
///
/// `request_told` says the run's conversation already holds the request --
/// it opens with it, or for a pull request with the review prompt that
/// quotes its description -- so the stage points back to it rather than
/// sending it again. A long PR body repeated at every stage and every
/// retry would otherwise fill the model's context.
pub fn stage_prompt(
    item: &WorkItem,
    stage: usize,
    attempt: u32,
    charter: Option<&str>,
    request_told: bool,
) -> String {
    let Some(s) = item.line.stages.get(stage) else {
        return String::new();
    };
    let mut out = format!(
        "{}\n\n{}",
        stage_header(&item.id, &item.title, s.kind.label(), attempt),
        item.line.brief(s.kind)
    );
    if let Some(extra) = s.instructions.as_deref().filter(|t| !t.trim().is_empty()) {
        out.push_str("\n\n");
        out.push_str(extra.trim());
    }
    // A sent-back attempt leads with what the user said this time; the
    // request itself is already in this run's conversation.
    if item.rework.is_none() {
        if request_told {
            out.push_str("\n\nThe request is at the start of this conversation.");
        } else {
            out.push_str(&format!("\n\nThe request:\n{}", item.request.trim()));
        }
    }
    let first_agent_stage = item
        .line
        .stages
        .iter()
        .position(|s| s.kind.executor() == kingdom_core::Executor::Agent);
    if let Some(charter) = charter.map(str::trim).filter(|c| !c.is_empty()) {
        if first_agent_stage == Some(stage) && attempt == 1 {
            out.push_str(&format!(
                "\n\nThe project's charter ({}), which every change here must keep to:\n{charter}",
                kingdom_core::charter::CHARTER_FILE
            ));
        }
    }
    if s.kind == kingdom_core::StageKind::Spec {
        if let Some(n) = item.issue_number() {
            out.push_str(&format!("\n\n{}", issue_brief(n)));
        }
    }
    if let Some(feedback) = &item.feedback {
        if s.kind.builds() && feedback.needs_build() {
            out.push_str(&format!(
                "\n\nThis is the user's own pull request, and you are on its branch. Make \
                 these changes, which answer its reviewers, and nothing else:\n{}",
                feedback.fix_list()
            ));
        }
    }
    if let Some(note) = &item.rework {
        out.push_str(&format!("\n\nThis was sent back to you:\n{note}"));
    }
    if s.kind == kingdom_core::StageKind::Reproduce && !item.waives(kingdom_core::stop::WAIVE_REPRO)
    {
        out.push_str(
            "\n\nLeave a test that fails because of the problem, and pass the one command \
             that runs it as `repro`. The factory runs it now, where it must fail, and \
             again after the fix, where it must pass.",
        );
    } else if let Some(repro) = &item.repro {
        out.push_str(&format!(
            "\n\nThe problem is shown by `{repro}`, which fails now. It must pass when you \
             are done, and you must not weaken it."
        ));
    }
    out.push_str(&format!(
        "\n\nWhen this stage's job is done, call report_stage with attempt {attempt}, \
         status \"done\", a short summary and your evidence. If you cannot finish it, \
         call report_stage with status \"blocked\" and say what is in the way."
    ));
    out
}

/// What Design is told about an item that came from GitHub issue `number`:
/// a fix is one answer, a reply is the other, and the user picks.
pub fn issue_brief(number: u64) -> String {
    format!(
        "This came from GitHub issue #{number}. Fixing it in code is one answer; a reply is \
         the other. Recommend a reply when the issue is in the wrong place, asks for \
         something out of scope, needs more information before anyone can act, repeats \
         another issue, or is already fixed. Either way, pass `issue` to report_stage: \
         `recommendation` (`fix` or `comment`), `reason` (a sentence for the user), \
         `comment` (the reply to the issue's author -- draft one even when you recommend \
         a fix, so the user can choose it) and `close` (whether to close the issue with \
         it). Nothing is posted until the user approves it; do not promise anything in \
         the comment the project has not decided."
    )
}

/// The line a stage prompt opens with: `[WO-12 Title -- Build, attempt 2]`.
///
/// One function for the writer and for [`is_stage_prompt`], which finds where
/// each attempt begins in a run's conversation by this header; the two must
/// not drift apart.
fn stage_header(item: &WorkItemId, title: &str, stage: &str, attempt: u32) -> String {
    format!("[{item} {title} -- {stage}, attempt {attempt}]")
}

/// Whether `body` is a stage prompt for `item`, rather than words the user
/// said in its run.
fn is_stage_prompt(item: &WorkItemId, body: &str) -> bool {
    let Some(rest) = body.strip_prefix(&format!("[{item} ")) else {
        return false;
    };
    // The title is the user's and may hold anything, brackets included, so the
    // header is recognised by how it ends: "-- <stage>, attempt <n>]".
    rest.match_indices(", attempt ").any(|(at, sep)| {
        let tail = &rest[at + sep.len()..];
        let digits = tail.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && tail[digits..].starts_with(']') && rest[..at].contains(" -- ")
    })
}

/// What a run's model is shown of its conversation so far.
///
/// One run carries every stage of an item -- spec, build, review, build again,
/// review again -- so after a few round trips most of its conversation is
/// attempts that are over. Each is passed on by what it is worth to the one
/// now running:
///
/// - **This attempt**: in full.
/// - **An earlier attempt by this same model that reported**: in full. It is
///   this model's own reading and reasoning, and dropping it would have every
///   build that review sends back re-read the files the last one read. Results
///   from settled stages already go on the wire short (`SETTLED_REPLAYED` in
///   `llm/copilot.rs`), so keeping them is cheap.
/// - **An earlier attempt by another model that reported**: its prompt and its
///   report, without the narration and thinking that came with them. Another
///   model's words replayed to this one as its own is what tripped the
///   gateway's safety filter on every retry of WO-164, and the report is what
///   that stage was for.
/// - **An earlier attempt that never reported**: only the user's own words.
///   Whatever it held -- a filtered reply, a loop, a run out of rounds -- is
///   what the next attempt is retrying, and resending it is how three retries
///   became three identical failures. Its edits are still in the worktree.
///
/// The user's own words are never dropped, and everything before the first
/// stage prompt -- the request -- is kept as it is. A call recorded before
/// [`ToolCall::model`] existed counts as this model's. Only the wire is
/// affected; the record on disk keeps everything.
pub fn briefed(turns: Vec<Turn>, item: &WorkItemId, model: &str) -> Vec<Turn> {
    let starts: Vec<usize> = turns
        .iter()
        .enumerate()
        .filter(|(_, t)| {
            matches!(t, Turn::Message(m) if m.speaker == Speaker::User && is_stage_prompt(item, &m.body))
        })
        .map(|(i, _)| i)
        .collect();
    let (Some(&first), Some(&current)) = (starts.first(), starts.last()) else {
        return turns;
    };

    let mut out = turns[..first].to_vec();
    for bounds in starts.windows(2) {
        let attempt = &turns[bounds[0]..bounds[1]];
        let calls = || {
            attempt.iter().filter_map(|t| match t {
                Turn::Tool(c) => Some(c),
                Turn::Message(_) => None,
            })
        };
        let reported = calls().any(accepted_report);
        let own = calls().all(|c| c.model.as_deref().is_none_or(|m| m == model));
        if reported && own {
            out.extend_from_slice(attempt);
            continue;
        }
        for (i, turn) in attempt.iter().enumerate() {
            match turn {
                // The prompt itself only where there is a report answering it.
                Turn::Message(m) if m.speaker == Speaker::User && (i > 0 || reported) => {
                    out.push(turn.clone())
                }
                Turn::Tool(c) if reported && accepted_report(c) => {
                    let mut report = c.clone();
                    report.narration = None;
                    report.reasoning = None;
                    out.push(Turn::Tool(report));
                }
                _ => {}
            }
        }
    }
    out.extend_from_slice(&turns[current..]);
    out
}

/// A `report_stage` call the engine took, as opposed to one it refused.
fn accepted_report(call: &ToolCall) -> bool {
    call.tool == "report_stage"
        && matches!(
            &call.outcome,
            Some(ToolOutcome::Done { output, .. }) if output == crate::tools::report_stage::REPORTED
        )
}

/// Runs one attempt at an agent stage, to the end of its turn.
///
/// `Ok` means the turn ran; whether it reported is for the caller to read off
/// the item. `Err` is a stage that could not even start.
pub async fn run_stage(id: &WorkItemId, stage: usize, attempt: u32) -> Result<(), String> {
    let item = super::engine::item(id).ok_or_else(|| format!("{id} is gone."))?;
    let run = ensure(&item).await?;
    let Some(spec) = item.line.stages.get(stage).cloned() else {
        return Err(format!("{id} has no stage {stage}."));
    };

    let model_override = routine_model(&run, &spec).await;

    raise_isolation(&run, &item).await?;

    let charter = super::engine::project_root(&item.project).and_then(|root| {
        std::fs::read_to_string(root.join(kingdom_core::charter::CHARTER_FILE)).ok()
    });
    let (brief, workspace, city_name, choice) = {
        let mut kingdom = lock().map_err(|e| e.to_string())?;
        let plan = kingdom
            .plan(&run)
            .cloned()
            .ok_or_else(|| format!("{id}'s run is gone."))?;
        let city = kingdom
            .city(&plan.city)
            .cloned()
            .ok_or_else(|| format!("{id}'s project is gone."))?;
        let brief = crate::llm::CityBrief::from_city(&city, &plan.workspace);
        let request_told = plan
            .transcript
            .iter()
            .any(|e| matches!(e, Entry::Message(m) if m.speaker == Speaker::User));
        let prompt = stage_prompt(&item, stage, attempt, charter.as_deref(), request_told);
        update(&mut kingdom, &run, |p| {
            p.permissions = spec.permissions;
            p.hear_queued();
            p.status = kingdom_core::PlanStatus::Drafting;
            p.working_on = Some(format!("{}, attempt {attempt}", spec.kind.label()));
            p.say(Speaker::User, prompt);
        });
        (
            brief,
            plan.workspace.clone(),
            city.name,
            model_override.unwrap_or_else(|| plan.choice()),
        )
    };

    // Spawned so a panic inside the turn is caught here rather than taking
    // the engine's task down with it; see `api::draft_plan`.
    let handle = tokio::spawn({
        let run = run.clone();
        async move {
            crate::turn::converse(
                run,
                brief,
                workspace,
                city_name,
                choice,
                crate::turn::MOST_ROUNDS,
            )
            .await
        }
    });
    match handle.await {
        Ok(_) => Ok(()),
        Err(_) => {
            crate::api::repair_after_panic(&run);
            Ok(())
        }
    }
}

/// Re-read defaults on each attempt, even when the run predates a change.
async fn routine_model(run: &PlanId, stage: &kingdom_core::Stage) -> Option<ModelChoice> {
    if crate::api::snapshot(run)?.model == crate::llm::mock::MODEL_ID {
        return None;
    }
    Some(catalogue::stage_choice(
        &catalogue::catalogue().await,
        &crate::profile::settings(),
        stage,
        None,
    ))
}

/// Walls the run off further when the item now needs it -- the user gave it a
/// network of its own after it collided over a port. Only between turns:
/// what the run already started is on the old network and is stopped first,
/// because a process cannot be moved into a namespace.
async fn raise_isolation(run: &PlanId, item: &WorkItem) -> Result<(), String> {
    let wanted = item.effective_isolation();
    let current = crate::api::snapshot(run)
        .map(|p| p.isolation)
        .unwrap_or_default();
    if current.at_least(wanted) == current {
        return Ok(());
    }
    crate::namespaces::availability().map_err(|e| e.to_string())?;
    crate::terminal::shutdown(run);
    crate::namespaces::shutdown(run);
    let mut kingdom = lock().map_err(|e| e.to_string())?;
    update(&mut kingdom, run, |p| p.isolation = wanted);
    Ok(())
}

/// Lets go of an item's run without landing it: its work is archived as a
/// patch, as a user's archived plan is. For an item scrapped, or done without
/// anything to land.
pub async fn retire(item: &WorkItem) {
    let Some(run) = &item.run else { return };
    let found = {
        let Ok(kingdom) = lock() else { return };
        kingdom
            .plan(run)
            .filter(|p| !p.status.is_settled())
            .and_then(|p| {
                let city = kingdom.city(&p.city)?;
                Some((
                    p.workspace.clone(),
                    std::path::Path::new(&kingdom.root).join(&city.path),
                    std::path::PathBuf::from(&kingdom.root),
                ))
            })
    };
    let Some((workspace, city_root, root)) = found else {
        return;
    };
    if crate::turns::is_running(run) {
        crate::turns::halt(run);
    }
    crate::terminal::shutdown(run);
    crate::namespaces::shutdown(run);
    let patch = crate::store::archive_patch(&root, run);
    let finish = match crate::worktree::archive(&city_root, &workspace, &patch, &item.title).await {
        Ok(f) => f,
        Err(e) => crate::worktree::Finish::Refused(e.to_string()),
    };
    let _ = crate::api::conclude(run, &workspace, &root, None, finish).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::catalogue::{tests::option, TEST_CATALOGUE};
    use kingdom_core::{CityId, CredentialState, Isolation, ModelCatalogue, StageKind, Workspace};

    #[tokio::test]
    async fn build_inherits_the_saved_factory_model_instead_of_recommended_opus() {
        let _gate = crate::api::tests::GLOBAL_KINGDOM.lock().await;
        let dir = tempfile::tempdir().unwrap();
        let _profile = crate::profile::testing::Profile::at(dir.path());
        let astra = "copilot/gpt-6.3-astra";
        let opus = "copilot/claude-opus-5.5";
        let catalogue = ModelCatalogue {
            options: vec![option(astra, false), option(opus, true)],
            default_id: opus.into(),
            credential: CredentialState::Ready,
            detail: String::new(),
        };
        crate::profile::remember_preferences(&crate::api::Preferences {
            model: Some(astra.into()),
            ..Default::default()
        })
        .unwrap();
        assert_eq!(crate::profile::preferences().model.as_deref(), Some(astra));
        assert_eq!(
            crate::profile::settings().stage_model(StageKind::Build),
            None
        );

        // Even a run opened on Astra can be switched to Opus at Build.
        let run = PlanId::new("plan-inherit-model");
        let current = ModelChoice::new(astra, None);
        lock().unwrap().insert(Plan::opened(
            run.clone(),
            CityId::new("c1"),
            "Add a greeting",
            &current,
            Workspace::in_place(dir.path().to_string_lossy()),
            Isolation::Shared,
        ));
        let choice = TEST_CATALOGUE
            .scope(
                catalogue.clone(),
                routine_model(&run, &kingdom_core::Stage::of(StageKind::Build)),
            )
            .await
            .unwrap_or(current);
        assert_eq!(choice.model, astra);

        // Retrying on the same run must pick up a newly saved default.
        crate::profile::remember_preferences(&crate::api::Preferences {
            model: Some(opus.into()),
            ..Default::default()
        })
        .unwrap();
        let retry = TEST_CATALOGUE
            .scope(
                catalogue,
                routine_model(&run, &kingdom_core::Stage::of(StageKind::Build)),
            )
            .await
            .unwrap_or(choice);
        lock().unwrap().plans.retain(|p| p.id != run);
        assert_eq!(retry.model, opus);
    }
}
