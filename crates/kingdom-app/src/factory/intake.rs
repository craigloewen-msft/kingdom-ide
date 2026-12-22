//! Intake: requests arriving, being triaged, and going onto lines.
//!
//! A request comes from a source -- a GitHub issue query, the pull requests
//! whose review was asked of the user, or an order typed into the factory --
//! and is kept, one JSON file each, beside the items. Triage is one tool-less
//! model call that answers with a [`TriageReport`]; `kingdom_core::intake::
//! decide` then says whether the request goes straight to its line or waits
//! for the user. Nothing here changes code or writes to GitHub: the most a
//! request can do is become a work item, and only on a line the factory has.
//!
//! The intake switch (`Settings::intake_paused`) stops polling and dispatch,
//! not triage: switched off, cleared requests from sources wait as `Ready`.
//! An order the user typed is dispatched whatever the switch says.

use super::{engine, lines};
use crate::api::lock;
use crate::github;
use crate::llm::{Brief, Budget, CityBrief, Reply, SystemPrompt};
use kingdom_core::intake::{decide, Decision, DispatchReceipt, Estimate, IntakeAction};
use kingdom_core::risk::{assess, RiskSignals};
use kingdom_core::{
    CityId, External, IntakeOverview, ModelChoice, Pipeline, Request, RequestId, RequestState,
    Size, SourceCard, SourceKind, SourceSpec, SourcesFile, Speaker, Timestamp, TriageReport, Trust,
    Turn, WorkItem,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How many requests are triaged at once.
const MOST_TRIAGING: usize = 2;

/// How often sources are polled when `sources.toml` does not say.
const POLL_DEFAULT: Duration = Duration::from_secs(300);

/// The fewest seconds between polls, whatever `sources.toml` says.
const POLL_FLOOR: u64 = 30;

/// The line an order with no other indication goes to.
const DEFAULT_LINE: &str = "bug-fix";

#[derive(Default)]
struct Desk {
    /// Requests being triaged now, by factory root.
    triaging: HashSet<(String, RequestId)>,
    /// Sources being polled now.
    polling: bool,
    last_poll: Option<Instant>,
    /// What each source's last poll found, by source name.
    polls: HashMap<String, PollStatus>,
}

#[derive(Default, Clone)]
struct PollStatus {
    at: Option<Timestamp>,
    trouble: Option<String>,
}

fn desk() -> MutexGuard<'static, Desk> {
    static DESK: OnceLock<Mutex<Desk>> = OnceLock::new();
    DESK.get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------- storage --

fn requests_dir(root: &Path) -> PathBuf {
    crate::profile::kingdom_dir(root).join("requests")
}

pub fn save(root: &Path, request: &Request) -> std::io::Result<()> {
    let dir = requests_dir(root);
    std::fs::create_dir_all(&dir)?;
    let body = serde_json::to_vec_pretty(request)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = dir.join(format!(".{}.tmp", request.id.as_str()));
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, dir.join(format!("{}.json", request.id.as_str())))
}

/// Every request recorded for the factory at `root`, oldest first.
pub fn load(root: &Path, items: &[WorkItem]) -> Vec<Request> {
    let Ok(entries) = std::fs::read_dir(requests_dir(root)) else {
        return Vec::new();
    };
    let mut requests: Vec<Request> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .filter_map(|p| {
            let text = std::fs::read_to_string(&p).ok()?;
            match serde_json::from_str::<Request>(&text) {
                Ok(mut r) => {
                    // Older failed assessments had no suggestion to review.
                    if r.triage.is_none()
                        && matches!(
                            r.state,
                            RequestState::NeedsYou { .. } | RequestState::Duplicate { .. }
                        )
                    {
                        r.triage = Some(fallback(&r, &lines::all().0));
                    }
                    Some(r)
                }
                Err(e) => {
                    leptos::logging::warn!("skipping unreadable request {}: {e}", p.display());
                    None
                }
            }
        })
        .collect();
    // An order can outlive a failed request write. Repair before the engine
    // sees a stale Ready request, even if its file is still unwritable.
    let receipts: HashMap<_, _> = items
        .iter()
        .filter_map(|item| {
            let receipt = item.dispatch_receipt.as_deref()?;
            Some((item.from_request.as_ref()?, (item, receipt)))
        })
        .collect();
    for r in &mut requests {
        let Some(&(item, receipt)) = receipts.get(&r.id) else {
            continue;
        };
        if (r.state.is_open() || matches!(r.state, RequestState::Duplicate { .. }))
            && r.decisions.len() == receipt.revision
            && r.project == item.project
        {
            record_dispatch(root, r, item, receipt);
        }
    }
    requests.sort_by_key(Request::number);
    requests
}

fn next_number(requests: &[Request]) -> u64 {
    requests.iter().map(Request::number).max().unwrap_or(0) + 1
}

/// Changes one request under the lock, saves it, and returns it.
fn change(
    id: &RequestId,
    f: impl FnOnce(&mut Request) -> Result<(), String>,
) -> Result<Request, String> {
    let mut k = lock().map_err(|e| e.to_string())?;
    let root = PathBuf::from(&k.root);
    let request = k
        .requests
        .iter_mut()
        .find(|r| &r.id == id)
        .ok_or_else(|| format!("{} is not in this factory.", id.as_str()))?;
    let mut saved = request.clone();
    f(&mut saved)?;
    saved.updated_at = Timestamp::now();
    save(&root, &saved).map_err(|e| format!("Could not record {}: {e}", id.as_str()))?;
    *request = saved.clone();
    Ok(saved)
}

pub fn request(id: &RequestId) -> Option<Request> {
    lock().ok()?.request(id).cloned()
}

// --------------------------------------------------------------- settings --

pub fn sources_path() -> PathBuf {
    crate::profile::home().join("sources.toml")
}

/// The user's `sources.toml`. No file still takes in every open pull request for
/// review, so they arrive without any setup.
pub fn sources() -> Result<SourcesFile, String> {
    match std::fs::read_to_string(sources_path()) {
        Ok(text) => SourcesFile::parse(&text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(SourcesFile {
            sources: vec![kingdom_core::SourceSpec {
                name: "Pull requests".into(),
                kind: SourceKind::PullRequests,
                projects: vec![],
                labels: vec![],
                line: None,
                trust: None,
                enabled: true,
            }],
            ..SourcesFile::default()
        }),
        Err(e) => Err(format!("Could not read {}: {e}", sources_path().display())),
    }
}

pub fn is_on() -> bool {
    !crate::profile::settings().intake_paused
}

pub fn switch(on: bool) -> Result<(), String> {
    let mut settings = crate::profile::settings();
    settings.intake_paused = !on;
    crate::profile::save_settings(&settings).map_err(|e| e.to_string())?;
    if on {
        desk().last_poll = None;
        engine::nudge();
    }
    Ok(())
}

pub fn overview() -> IntakeOverview {
    let (file, trouble) = match sources() {
        Ok(f) => (f, None),
        Err(e) => (SourcesFile::default(), Some(e)),
    };
    let received: HashMap<String, usize> = lock()
        .map(|k| {
            let mut counts = HashMap::new();
            for r in &k.requests {
                *counts.entry(r.source.clone()).or_insert(0) += 1;
            }
            counts
        })
        .unwrap_or_default();
    let polls = desk().polls.clone();
    IntakeOverview {
        on: is_on(),
        file: sources_path().display().to_string(),
        trouble,
        sources: file
            .sources
            .iter()
            .map(|s| {
                let poll = polls.get(&s.name).cloned().unwrap_or_default();
                SourceCard {
                    name: s.name.clone(),
                    kind: s.kind,
                    projects: s.projects.clone(),
                    labels: s.labels.clone(),
                    line: s.line().map(str::to_string),
                    trust: s.trust(),
                    enabled: s.enabled,
                    last_polled: poll.at,
                    trouble: poll.trouble,
                    received: received.get(&s.name).copied().unwrap_or(0),
                }
            })
            .collect(),
    }
}

// ---------------------------------------------------------------- arrival --

/// What a source hands intake.
pub struct Arrival {
    pub project: CityId,
    pub source: String,
    pub kind: SourceKind,
    pub trust: Trust,
    pub line_hint: Option<String>,
    pub title: String,
    pub body: String,
    pub author: Option<String>,
    pub labels: Vec<String>,
    pub external: Option<External>,
    /// The pull request the work is a fix for, if any.
    pub fixes: Option<External>,
    /// The head a pull request was last reviewed at, for a re-review.
    pub since: Option<String>,
}

/// Records a new request for triage. `None` when it is already recorded --
/// the same issue or pull request seen on an earlier poll.
pub fn receive(arrival: Arrival) -> Result<Option<Request>, String> {
    let title = arrival.title.trim().to_string();
    if title.is_empty() && arrival.body.trim().is_empty() {
        return Err("A request cannot be empty.".into());
    }
    let request = {
        let mut k = lock().map_err(|e| e.to_string())?;
        if k.city(&arrival.project).is_none() {
            return Err("No such project in this factory.".into());
        }
        if let Some(ext) = &arrival.external {
            if k.requests.iter().any(|r| {
                r.project == arrival.project
                    && r.external.as_ref().is_some_and(|e| e.key == ext.key)
            }) {
                return Ok(None);
            }
        }
        let root = PathBuf::from(&k.root);
        let at = Timestamp::now();
        let request = Request {
            id: RequestId::numbered(next_number(&k.requests)),
            project: arrival.project,
            source: arrival.source,
            kind: arrival.kind,
            external: arrival.external,
            title: if title.is_empty() {
                kingdom_core::title_from_prompt(&arrival.body)
            } else {
                title
            },
            body: arrival.body,
            author: arrival.author,
            labels: arrival.labels,
            trust: arrival.trust,
            line_hint: arrival.line_hint,
            fixes: arrival.fixes,
            since: arrival.since,
            state: RequestState::Triaging,
            triage: None,
            decisions: Vec::new(),
            confirmed: false,
            not_duplicate_of: Vec::new(),
            trouble: None,
            received_at: at,
            updated_at: at,
        };
        save(&root, &request).map_err(|e| format!("Could not record the request: {e}"))?;
        k.requests.push(request.clone());
        request
    };
    engine::nudge();
    Ok(Some(request))
}

/// An order typed into the factory with no line chosen: triage picks one.
pub fn order(project: &CityId, text: &str) -> Result<Request, String> {
    let text = text.trim();
    receive(Arrival {
        project: project.clone(),
        source: "Manual".into(),
        kind: SourceKind::Manual,
        trust: Trust::Trusted,
        line_hint: None,
        title: kingdom_core::title_from_prompt(text),
        body: text.to_string(),
        author: None,
        labels: Vec::new(),
        external: None,
        fixes: None,
        since: None,
    })?
    .ok_or_else(|| "That order is already recorded.".to_string())
}

/// The user asked, from the Pull requests screen, for pull request `number`
/// to be reviewed: it is taken in as the poller would take it in, and put
/// straight onto the PR review line, since his press is the triage. Returns
/// the work order -- the one already reviewing it, if there is one.
pub async fn review_pull_request(project: &CityId, number: u64) -> Result<WorkItem, String> {
    let root = {
        let k = lock().map_err(|e| e.to_string())?;
        let city = k.city(project).ok_or("No such project in this factory.")?;
        Path::new(&k.root).join(&city.path)
    };
    let repository = github::repository(&root).await?;
    let (pull, _) = github::view(&root, number).await?;
    let base = format!("pr:{repository}#{number}");
    let live = {
        let k = lock().map_err(|e| e.to_string())?;
        k.items
            .iter()
            .filter(|i| &i.project == project && !i.state.is_settled())
            .find(|i| {
                [&i.external, &i.fixes].iter().any(|e| {
                    e.as_ref()
                        .is_some_and(|e| e.key == base || e.key.starts_with(&format!("{base}@")))
                })
            })
            .cloned()
    };
    if let Some(item) = live {
        return Ok(item);
    }
    let (key, since) = match reviewed_mark(project, &base) {
        Some(mark) => {
            let comments = github::activity(&root, number)
                .await
                .map(|(_, c)| c)
                .unwrap_or(mark.comments + 1);
            (
                kingdom_core::ReviewedMark::rereview_key(&base, &pull.head_sha, comments),
                Some(mark.head),
            )
        }
        None => (base, None),
    };
    // His press is the decision: a key already recorded -- the same head
    // reviewed before, or a request since dismissed -- is not a reason to
    // refuse, so the retake gets a key of its own.
    let key = {
        let k = lock().map_err(|e| e.to_string())?;
        retake_key(&key, |candidate| {
            k.requests.iter().any(|r| {
                &r.project == project && r.external.as_ref().is_some_and(|e| e.key == candidate)
            })
        })
    };
    let received = receive(Arrival {
        project: project.clone(),
        source: "Pull requests".into(),
        kind: SourceKind::PullRequests,
        trust: Trust::Trusted,
        line_hint: Some("pr-review".into()),
        title: pull.title.clone(),
        body: pull.body.clone(),
        author: Some(pull.author.clone()).filter(|a| !a.is_empty()),
        labels: Vec::new(),
        external: Some(External {
            key,
            number,
            url: pull.url.clone(),
        }),
        fixes: None,
        since,
    })?
    .ok_or("That pull request is already taken in; see Intake.")?;
    dispatch(&received.id, Dispatch::DirectReview)
}

/// `key`, or -- when `taken` says it is already recorded -- the first free
/// `retake` variant of it. The part before the first `@` is kept, since that
/// is what names the pull request everywhere else.
pub(crate) fn retake_key(key: &str, taken: impl Fn(&str) -> bool) -> String {
    if !taken(key) {
        return key.to_string();
    }
    let sep = if key.contains('@') { '+' } else { '@' };
    (2..)
        .map(|n| format!("{key}{sep}retake{n}"))
        .find(|k| !taken(k))
        .expect("an unbounded range has a free key")
}

/// Where a pasted pull request goes: the user's own is answered, anyone
/// else's is reviewed -- or reviewed again, if he has reviewed it before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PullRoute {
    Feedback,
    Review,
}

/// The route for a pull request by `author`, read by `me`.
pub(crate) fn pull_route(author: &str, me: &str) -> PullRoute {
    if author.eq_ignore_ascii_case(me) {
        PullRoute::Feedback
    } else {
        PullRoute::Review
    }
}

/// The user pasted a pull request's address (`https://github.com/o/r/pull/12`
/// or `o/r#12`) into Intake. The project is the one whose GitHub repository it
/// is. His own pull request becomes a work order answering its open comments;
/// anyone else's goes onto the PR review line, as a re-review of what moved
/// when he has reviewed it before. Returns the work order -- the one already
/// on it, if there is one.
pub async fn take_pull_request(url: &str) -> Result<WorkItem, String> {
    let (wanted, number) = github::parse_pull_request_url(url).ok_or(
        "That is not a pull request's address. Paste one like \
         https://github.com/owner/repo/pull/12.",
    )?;
    let projects: Vec<(CityId, PathBuf)> = {
        let k = lock().map_err(|e| e.to_string())?;
        k.cities
            .iter()
            .map(|c| (c.id.clone(), Path::new(&k.root).join(&c.path)))
            .collect()
    };
    let mut found = None;
    for (id, root) in projects {
        if github::repository(&root)
            .await
            .is_ok_and(|r| r.to_lowercase() == wanted)
        {
            found = Some((id, root));
            break;
        }
    }
    let (project, root) = found.ok_or_else(|| {
        format!("No project on this floor is a clone of {wanted}. Open the folder that holds it.")
    })?;
    let (pull, _) = github::view(&root, number).await?;
    let me = github::viewer(&root).await?;
    if pull_route(&pull.author, &me) == PullRoute::Review {
        return review_pull_request(&project, number).await;
    }
    let base = format!("pr:{wanted}#{number}");
    let live = {
        let k = lock().map_err(|e| e.to_string())?;
        k.items
            .iter()
            .filter(|i| i.project == project && !i.state.is_settled())
            .find(|i| {
                i.intake_key()
                    .is_some_and(|e| kingdom_core::sync::about(&base, &e.key))
            })
            .cloned()
    };
    if let Some(item) = live {
        return Ok(item);
    }
    let discussion = github::discussion(&root, number).await?;
    let feedback = kingdom_core::Feedback::from_discussion(&discussion, &pull.author);
    if feedback.open.is_empty() {
        return Err(format!(
            "#{number} has no open comments from anyone else, so there is nothing to answer."
        ));
    }
    let line = lines::find("pr-feedback")?;
    let pr = External {
        key: base,
        number,
        url: pull.url.clone(),
    };
    let request = format!(
        "Address the feedback on my pull request #{number}: {}\n\n{}",
        pull.title.trim(),
        feedback.brief()
    );
    engine::create_with(&project, &request, line, |item| {
        item.title = format!("Feedback on #{number}: {}", pull.title.trim());
        item.fixes = Some(pr);
        item.feedback = Some(feedback);
    })
    .inspect(|_| engine::nudge())
}

#[cfg(test)]
mod pull_route_tests {
    use super::*;

    #[test]
    fn his_own_pull_request_is_answered_and_anyone_elses_is_reviewed() {
        assert_eq!(pull_route("Craig", "craig"), PullRoute::Feedback);
        assert_eq!(pull_route("someone", "craig"), PullRoute::Review);
        assert_eq!(pull_route("", "craig"), PullRoute::Review);
    }

    #[test]
    fn a_retake_of_an_already_recorded_key_gets_a_fresh_one_naming_the_same_pull_request() {
        let none = |_: &str| false;
        assert_eq!(retake_key("pr:o/r#4", none), "pr:o/r#4");
        let taken = ["pr:o/r#4", "pr:o/r#4@retake2"];
        let k = retake_key("pr:o/r#4", |c| taken.contains(&c));
        assert_eq!(k, "pr:o/r#4@retake3");
        let k = retake_key("pr:o/r#4@abc:3", |c| c == "pr:o/r#4@abc:3");
        assert_eq!(k, "pr:o/r#4@abc:3+retake2");
        assert_eq!(k.split('@').next(), Some("pr:o/r#4"));
    }
}

/// The line that fixes what a review found on pull request `pr`: triage
/// reads the findings as it reads any request and picks among the lines
/// that build. A bug fix when it cannot be asked or picks none of them.
pub async fn fix_line(project: &CityId, pr: &External, title: &str, findings: &str) -> Pipeline {
    let found = (|| {
        let k = lock().ok()?;
        let city = k.city(project)?;
        Some((city.name.clone(), Path::new(&k.root).join(&city.path)))
    })();
    let Some((name, _root)) = found else {
        return Pipeline::bug_fix();
    };
    let (lines, _) = lines::all();
    let request = Request {
        id: RequestId::new("RQ-0"),
        project: project.clone(),
        source: "Review findings".into(),
        kind: SourceKind::Manual,
        external: None,
        title: format!("Fix the review of {}: {}", pr.label(), title.trim()),
        body: findings.trim().to_string(),
        author: None,
        labels: Vec::new(),
        trust: Trust::Trusted,
        line_hint: None,
        fixes: Some(pr.clone()),
        not_duplicate_of: Vec::new(),
        since: None,
        state: RequestState::Triaging,
        triage: None,
        decisions: Vec::new(),
        confirmed: true,
        trouble: None,
        received_at: None,
        updated_at: None,
    };
    let chosen = ask_model(&request, &name, &lines, &[]).await.ok();
    pick_fix_line(&lines, chosen.as_ref().map(|r| r.line.as_str()))
}

/// The line `chosen` names, if it builds and works on a branch; else the
/// project's bug-fix line.
pub(crate) fn pick_fix_line(lines: &[Pipeline], chosen: Option<&str>) -> Pipeline {
    let fits = |l: &&Pipeline| l.builds() && !l.needs_pull_request();
    chosen
        .and_then(|id| lines.iter().filter(fits).find(|l| l.id == id))
        .or_else(|| lines.iter().filter(fits).find(|l| l.id == "bug-fix"))
        .cloned()
        .unwrap_or_else(Pipeline::bug_fix)
}

// ------------------------------------------------------------------- tick --

/// One pass: poll if it is time, triage what is waiting, dispatch what is
/// cleared. Called from the engine's tick; the slow parts are spawned.
pub fn tick() {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (root, waiting, ready) = match lock() {
        Ok(k) => (
            k.root.clone(),
            k.requests
                .iter()
                .filter(|r| r.state == RequestState::Triaging)
                .map(|r| r.id.clone())
                .collect::<Vec<_>>(),
            // A typed order is the user asking now; only what sources
            // bring in waits for the switch.
            k.requests
                .iter()
                .filter(|r| r.state == RequestState::Ready)
                .map(|r| (r.id.clone(), r.kind == SourceKind::Manual))
                .collect::<Vec<_>>(),
        ),
        Err(_) => return,
    };
    if root.is_empty() {
        return;
    }
    let on = is_on();

    for (id, typed) in ready {
        if on || typed {
            if let Err(e) = dispatch(&id, Dispatch::Automatic) {
                let _ = change(&id, |r| {
                    if r.state != RequestState::Ready {
                        return Err(e);
                    }
                    r.state = RequestState::NeedsYou {
                        why: format!("It could not go onto its line: {e}"),
                    };
                    Ok(())
                });
            }
        }
    }

    {
        let mut d = desk();
        for id in waiting {
            let busy = d.triaging.iter().filter(|(r, _)| *r == root).count();
            if busy >= MOST_TRIAGING {
                break;
            }
            if d.triaging.insert((root.clone(), id.clone())) {
                let root = root.clone();
                runtime.spawn(async move {
                    triage(&id).await;
                    desk().triaging.remove(&(root, id));
                    engine::nudge();
                });
            }
        }
    }

    if on && poll_due() {
        runtime.spawn(async {
            let _ = poll().await;
        });
    }
}

fn poll_due() -> bool {
    let every = sources()
        .ok()
        .and_then(|f| f.poll_seconds)
        .map(|s| Duration::from_secs(s.max(POLL_FLOOR)))
        .unwrap_or(POLL_DEFAULT);
    let d = desk();
    !d.polling && d.last_poll.is_none_or(|t| t.elapsed() >= every)
}

// ------------------------------------------------------------------- poll --

/// Polls every enabled source once. Returns how many new requests arrived.
pub async fn poll() -> Result<usize, String> {
    {
        let mut d = desk();
        if d.polling {
            return Ok(0);
        }
        d.polling = true;
        d.last_poll = Some(Instant::now());
    }
    let result = poll_all().await;
    desk().polling = false;
    result
}

async fn poll_all() -> Result<usize, String> {
    let file = sources()?;
    let (root, projects): (PathBuf, Vec<(CityId, String, PathBuf)>) = {
        let k = lock().map_err(|e| e.to_string())?;
        let root = PathBuf::from(&k.root);
        let projects = k
            .cities
            .iter()
            .map(|c| (c.id.clone(), c.name.clone(), root.join(&c.path)))
            .collect();
        (root, projects)
    };
    if root.as_os_str().is_empty() {
        return Ok(0);
    }
    let mut arrived = 0;
    for source in file.sources.iter().filter(|s| s.enabled) {
        let mut trouble = Vec::new();
        for (id, name, path) in projects.iter().filter(|(_, n, _)| source.covers(n)) {
            if !path.join(".git").exists() {
                if !source.projects.is_empty() {
                    trouble.push(format!("{name} is not a git repository."));
                }
                continue;
            }
            match poll_source(source, id, path, file.most_open()).await {
                Ok((n, held)) => {
                    arrived += n;
                    if held > 0 {
                        trouble.push(format!(
                            "{name}: holding {held} new at the limit of {} open; \
                             more come in as open ones finish.",
                            file.most_open()
                        ));
                    }
                }
                Err(e) => trouble.push(format!("{name}: {e}")),
            }
        }
        desk().polls.insert(
            source.name.clone(),
            PollStatus {
                at: Timestamp::now(),
                trouble: (!trouble.is_empty()).then(|| trouble.join(" ")),
            },
        );
    }
    if arrived > 0 {
        engine::nudge();
    }
    Ok(arrived)
}

/// How many items a listing no longer shows one poll reads one by one. Each
/// is a `gh` call; the rest wait for the next poll.
const MOST_LOOKED_UP: usize = 20;

/// Brings the factory into line with what GitHub says about the source's
/// pull requests or issues: [`kingdom_core::sync::reconcile`] decides, this
/// reads and does. Returns how many requests arrived.
/// Polls one source for one project. Returns how many arrived and how many
/// new ones were held back because `most_open` were already open.
async fn poll_source(
    source: &SourceSpec,
    project: &CityId,
    path: &Path,
    most_open: usize,
) -> Result<(usize, usize), String> {
    let (listed, key) = match source.kind {
        SourceKind::GithubIssues => (github::issues(path, &source.labels).await?, "issue"),
        SourceKind::ReviewRequests => (github::review_requests(path, true).await?, "pr"),
        SourceKind::PullRequests => (github::review_requests(path, false).await?, "pr"),
        SourceKind::Manual => return Ok((0, 0)),
    };
    let (repository, mut listed) = listed;
    // Oldest first, so a backlog held at the limit drains in order.
    listed.sort_by_key(|l| l.number);
    let pull = key == "pr";
    let prefix = format!("{key}:{repository}#");

    // What the listing no longer shows -- reviewed, closed, merged -- is
    // read one by one, while the factory still has a stake in it.
    let shown: std::collections::HashSet<u64> = listed.iter().map(|l| l.number).collect();
    let stale = unlisted(project, &prefix, &shown);
    for number in stale.into_iter().take(MOST_LOOKED_UP) {
        // Unread is no news: nothing is closed because `gh` failed.
        if let Ok(l) = github::one(path, pull, number).await {
            listed.push(l);
        }
    }

    let viewer = if pull {
        github::viewer(path).await.unwrap_or_default()
    } else {
        String::new()
    };
    let mut arrived = 0;
    let mut held = 0;
    for mut l in listed {
        let base = format!("{prefix}{}", l.number);
        // The listing's reviews do not say which commit each was of; the
        // REST API does. Asked only where the user has reviewed at all, or
        // anyone has requested changes.
        if pull
            && l.reviews.iter().any(|r| {
                (!viewer.is_empty() && r.author.eq_ignore_ascii_case(&viewer))
                    || (l.decision == "CHANGES_REQUESTED" && r.state == "CHANGES_REQUESTED")
            })
        {
            match github::reviews(path, l.number).await {
                Ok(rows) => l.reviews = rows,
                // Unread is no news: without the commits the reviews were
                // of, nothing about this one is decided until a later poll.
                Err(_) => continue,
            }
        }
        let remote = kingdom_core::sync::Remote {
            state: kingdom_core::sync::RemoteState::from_github(&l.state),
            draft: l.draft,
            head: l.head.clone(),
            activity: l.comments,
            reviewed: kingdom_core::sync::reviewed_at_head(&viewer, &l.head, &l.reviews, &l.said),
            reviewed_since: kingdom_core::sync::latest_review_at(&viewer, &l.reviews),
            awaiting_author: pull
                && kingdom_core::sync::awaiting_author(
                    &l.decision,
                    &l.author,
                    &l.head,
                    &l.reviews,
                    &l.said,
                ),
            heard_from_viewer: !viewer.is_empty()
                && (l
                    .reviews
                    .iter()
                    .any(|r| r.author.eq_ignore_ascii_case(&viewer))
                    || l.said
                        .iter()
                        .any(|c| c.author.eq_ignore_ascii_case(&viewer))),
        };
        // A request still in intake follows GitHub too: one for something
        // closed, merged, already reviewed, a draft or waiting on its author
        // there is declined.
        let settled = match remote.state {
            kingdom_core::sync::RemoteState::Closed => Some(kingdom_core::sync::CLOSED_NOTE),
            kingdom_core::sync::RemoteState::Merged => Some(kingdom_core::sync::MERGED_NOTE),
            kingdom_core::sync::RemoteState::Open => match remote.reviewed {
                Some(_) => Some("Already reviewed on GitHub."),
                None if pull && remote.draft => Some(kingdom_core::sync::DRAFT_NOTE),
                None if remote.awaiting_author => Some(kingdom_core::sync::AWAITING_NOTE),
                None => None,
            },
        };
        if let Some(reason) = settled {
            decline_waiting(project, &base, reason)?;
        }
        if pull {
            backfill_accepted(project, &base)?;
        }
        let local = {
            let k = lock().map_err(|e| e.to_string())?;
            kingdom_core::sync::Local::of(&k.items, project, &base).map(|(i, l)| (i.id.clone(), l))
        };
        let Some(action) = kingdom_core::sync::reconcile(&remote, local.as_ref().map(|(_, l)| l))
        else {
            continue;
        };
        if takes_in(&action) && !may_take_in(project, most_open) {
            held += 1;
            continue;
        }
        arrived += usize::from(apply_sync(
            source, project, &base, l, &remote, local, action,
        )?);
    }
    Ok((arrived, held))
}

/// Whether `action` opens new work, and so counts against the limit.
fn takes_in(action: &kingdom_core::sync::Sync) -> bool {
    use kingdom_core::sync::Sync;
    matches!(action, Sync::Create | Sync::Reopen | Sync::Rereview { .. })
}

/// Whether `project` has room for another GitHub issue or pull request.
fn may_take_in(project: &CityId, most_open: usize) -> bool {
    lock()
        .map(|k| kingdom_core::intake::open_external(&k.requests, &k.items, project) < most_open)
        .unwrap_or(false)
}

/// The numbers of pull requests or issues under `prefix` the factory still
/// has a stake in -- a request in intake, an open item, or a reviewed one it
/// watches -- that `shown` does not list. Oldest first.
fn unlisted(project: &CityId, prefix: &str, shown: &std::collections::HashSet<u64>) -> Vec<u64> {
    let Ok(k) = lock() else { return Vec::new() };
    let number = |e: &External| {
        let base = format!("{prefix}{}", e.number);
        kingdom_core::sync::about(&base, &e.key).then_some(e.number)
    };
    let waiting: Vec<u64> = k
        .requests
        .iter()
        .filter(|r| &r.project == project && r.state.is_open())
        .filter_map(|r| number(r.external.as_ref()?))
        .collect();
    let mut numbers: Vec<u64> = k
        .items
        .iter()
        .filter(|i| &i.project == project)
        .filter_map(|i| number(i.external.as_ref()?))
        .filter(|n| {
            let base = format!("{prefix}{n}");
            kingdom_core::sync::Local::of(&k.items, project, &base)
                .is_some_and(|(_, l)| l.open || (l.mark.is_some() && !l.closed_on_github))
        })
        .chain(waiting)
        .filter(|n| !shown.contains(n))
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// Declines every request still in intake about `base`, for `reason`.
fn decline_waiting(project: &CityId, base: &str, reason: &str) -> Result<(), String> {
    let waiting: Vec<RequestId> = {
        let k = lock().map_err(|e| e.to_string())?;
        k.requests
            .iter()
            .filter(|r| &r.project == project && r.state.is_open())
            .filter(|r| {
                r.external
                    .as_ref()
                    .is_some_and(|e| kingdom_core::sync::about(base, &e.key))
            })
            .map(|r| r.id.clone())
            .collect()
    };
    for id in waiting {
        close(&id, reason, None)?;
    }
    Ok(())
}

/// Carries out what reconciling decided. Whether a request arrived.
fn apply_sync(
    source: &SourceSpec,
    project: &CityId,
    base: &str,
    l: github::Listed,
    remote: &kingdom_core::sync::Remote,
    local: Option<(kingdom_core::WorkItemId, kingdom_core::sync::Local)>,
    action: kingdom_core::sync::Sync,
) -> Result<bool, String> {
    use kingdom_core::sync::Sync;
    let mark = || kingdom_core::ReviewedMark {
        head: remote.head.clone(),
        comments: remote.activity,
        at: Timestamp::now(),
        seen_only: false,
    };
    let item = local.as_ref().map(|(id, _)| id.clone());
    let arrive = |key: String, title: String, since: Option<String>| {
        receive(Arrival {
            project: project.clone(),
            source: source.name.clone(),
            kind: source.kind,
            trust: source.trust(),
            line_hint: source.line().map(str::to_string),
            title,
            body: l.body.clone(),
            author: Some(l.author.clone()).filter(|a| !a.is_empty()),
            labels: l.labels.clone(),
            external: Some(External {
                key,
                number: l.number,
                url: l.url.clone(),
            }),
            fixes: None,
            since,
        })
        .map(|r| r.is_some())
    };
    match action {
        Sync::Create => arrive(base.to_string(), l.title.clone(), None),
        Sync::Reopen => {
            let n = local.as_ref().map(|(_, l)| l.number).unwrap_or(0);
            arrive(
                format!("{base}~{n}"),
                format!("Reopened: {}", l.title),
                None,
            )
        }
        Sync::Rereview { since } => arrive(
            kingdom_core::ReviewedMark::rereview_key(base, &remote.head, remote.activity),
            format!("Re-review: {}", l.title),
            Some(since),
        ),
        Sync::CreateReviewed => {
            record_reviewed(source, project, base, &l, mark())?;
            Ok(false)
        }
        Sync::MarkAndClose { verdict } => {
            let id = item.ok_or("no item to close")?;
            engine::amend(&id, |i| {
                let mut next = i.clone();
                next.reviewed = Some(mark());
                Some(next)
            })?;
            engine::apply(
                &id,
                kingdom_core::flow::Event::Answered {
                    note: format!(
                        "Reviewed on GitHub: you {verdict}. A new commit or comment \
                         brings it back for a re-review."
                    ),
                },
            )?;
            Ok(false)
        }
        Sync::Remark => {
            let id = item.ok_or("no item to mark")?;
            engine::amend(&id, |i| {
                let mut next = i.clone();
                next.reviewed = Some(mark());
                next.log(
                    Timestamp::now(),
                    kingdom_core::work::TrailKind::Note,
                    "Reviewed again on GitHub; watching from the new head.",
                );
                Some(next)
            })?;
            Ok(false)
        }
        Sync::Close { note } => {
            let id = item.ok_or("no item to close")?;
            engine::apply(
                &id,
                kingdom_core::flow::Event::Answered { note: note.into() },
            )?;
            Ok(false)
        }
        Sync::NoteClosed { note } => {
            let id = item.ok_or("no item to note")?;
            engine::amend(&id, |i| {
                let mut next = i.clone();
                next.log(Timestamp::now(), kingdom_core::work::TrailKind::Note, note);
                Some(next)
            })?;
            Ok(false)
        }
    }
}

/// A pull request first seen already reviewed by the user: recorded as a
/// review he filed, with no work for an agent, so it is watched from here.
fn record_reviewed(
    source: &SourceSpec,
    project: &CityId,
    base: &str,
    l: &github::Listed,
    mark: kingdom_core::ReviewedMark,
) -> Result<(), String> {
    let external = External {
        key: base.to_string(),
        number: l.number,
        url: l.url.clone(),
    };
    engine::record_settled(
        project,
        &format!("Review {}: {}", external.label(), l.title),
        kingdom_core::Pipeline::pr_review(),
        |item| {
            item.title = l.title.clone();
            item.external = Some(external.clone());
            item.reviewed = Some(mark);
            item.log(
                Timestamp::now(),
                kingdom_core::work::TrailKind::Note,
                format!("Taken in from {}.", source.name),
            );
        },
        kingdom_core::flow::Event::Answered {
            note: "Already reviewed on GitHub. A new commit or comment brings it back for a \
                   re-review."
                .into(),
        },
    )?;
    Ok(())
}

/// The latest review the user filed of the pull request keyed `base`, if he
/// has filed one: what it looked like then.
fn reviewed_mark(project: &CityId, base: &str) -> Option<kingdom_core::ReviewedMark> {
    let k = lock().ok()?;
    latest_mark(&k.items, project, base)
}

/// The mark of the newest item about `base` (or a re-review of it) -- `None`
/// if the newest has none, since that one is still being reviewed.
pub(crate) fn latest_mark(
    items: &[WorkItem],
    project: &CityId,
    base: &str,
) -> Option<kingdom_core::ReviewedMark> {
    let reviewed_by = |key: &str| key == base || key.starts_with(&format!("{base}@"));
    items
        .iter()
        .filter(|i| &i.project == project)
        .filter(|i| i.external.as_ref().is_some_and(|e| reviewed_by(&e.key)))
        .max_by_key(|i| i.id.number().unwrap_or(0))?
        .reviewed
        .clone()
}

// ----------------------------------------------------------------- triage --

/// Triages one request and records what was decided. Never fails: a triage
/// that cannot be done leaves the request with the user, saying why.
pub async fn triage(id: &RequestId) {
    let outcome = assess_request(id).await;
    let _ = change(id, |r| {
        // A direct review or background reconciliation can finish first.
        if r.state != RequestState::Triaging {
            return Err("No longer triaging.".into());
        }
        let (report, decision) = match outcome {
            Ok(result) => result,
            Err(e) => {
                r.trouble = Some(e);
                (
                    fallback(r, &lines::all().0),
                    Decision::NeedsYou {
                        why: "Triage failed. Review the provisional estimates before dispatch."
                            .into(),
                    },
                )
            }
        };
        r.state = match decision {
            Decision::Dispatch => RequestState::Ready,
            Decision::Duplicate { of } => RequestState::Duplicate { of },
            Decision::NeedsYou { why } => RequestState::NeedsYou { why },
        };
        r.triage = Some(report);
        Ok(())
    });
}

fn fallback(request: &Request, lines: &[Pipeline]) -> TriageReport {
    let default = match request.kind {
        SourceKind::PullRequests | SourceKind::ReviewRequests => "pr-review",
        _ => DEFAULT_LINE,
    };
    let eligible = |id: &str| lines.iter().find(|l| l.id == id && request.can_use(l));
    let line = request
        .line_hint
        .as_deref()
        .and_then(eligible)
        .or_else(|| eligible(default))
        .or_else(|| lines.iter().find(|l| request.can_use(l)));
    let size = Size::M;
    let risk = assess(&RiskSignals {
        size,
        untrusted_work: request.trust == Trust::Untrusted && line.is_some_and(Pipeline::builds),
        ..Default::default()
    })
    .risk;
    TriageReport {
        kind: "request".into(),
        size,
        risk,
        confidence: 0.0,
        duplicates: vec![],
        line: line.map(|l| l.id.clone()).unwrap_or_default(),
        priority: 3,
        rationale: "Provisional: standard size and route, with risk based on size and source."
            .into(),
        reply: None,
        model: "fallback".into(),
    }
}

async fn assess_request(id: &RequestId) -> Result<(TriageReport, Decision), String> {
    let (request, project_name, _project_root, candidates) = {
        let k = lock().map_err(|e| e.to_string())?;
        let request = k
            .request(id)
            .cloned()
            .ok_or_else(|| format!("{} is gone.", id.as_str()))?;
        let city = k
            .city(&request.project)
            .ok_or("Its project is no longer in this factory.")?;
        let candidates: Vec<(String, String)> = k
            .requests
            .iter()
            // Only older requests: two arriving together must not each
            // name the other.
            .filter(|r| {
                r.project == request.project && r.number() < request.number() && r.state.is_open()
            })
            .map(|r| (r.id.as_str().to_string(), r.title.clone()))
            .chain(
                k.items
                    .iter()
                    .filter(|i| i.project == request.project && !i.state.is_settled())
                    .map(|i| (i.id.to_string(), i.title.clone())),
            )
            // The user has said it is not these.
            .filter(|(id, _)| !request.not_duplicate_of.contains(id))
            .collect();
        (
            request,
            city.name.clone(),
            Path::new(&k.root).join(&city.path),
            candidates,
        )
    };
    let (lines, _) = lines::all();
    let take = |id: &str| lines.iter().find(|l| l.id == id && request.can_use(l));

    // A review request is exactly what it says; there is nothing to guess.
    let mut report = if matches!(
        request.kind,
        SourceKind::ReviewRequests | SourceKind::PullRequests
    ) {
        TriageReport {
            kind: "pr".into(),
            size: Size::S,
            risk: kingdom_core::Risk::Low,
            confidence: 1.0,
            duplicates: Vec::new(),
            line: request
                .line_hint
                .clone()
                .unwrap_or_else(|| "pr-review".into()),
            priority: 3,
            rationale: "A pull request whose review was asked of you.".into(),
            reply: None,
            model: "rule".into(),
        }
    } else {
        ask_model(&request, &project_name, &lines, &candidates).await?
    };
    // The source's own line wins over triage's guess: it is the user's word.
    if let Some(hint) = &request.line_hint {
        if take(hint).is_some() {
            report.line = hint.clone();
        }
    }
    // A duplicate must name something that exists.
    report
        .duplicates
        .retain(|d| candidates.iter().any(|(id, _)| id == d));
<<<<<<< Updated upstream
    if take(&report.line).is_none() {
        let why = format!("The suggested line '{}' is unavailable for this request. Review the provisional route.", report.line);
        report.line = fallback(&request, &lines).line;
        report.model = "fallback".into();
        return Ok((report, Decision::NeedsYou { why }));
    }
    let decision = decide(
        &report,
        take(&report.line),
        request.trust,
        request.confirmed,
    );
=======
    let decision = decide_request(&request, &report, take(&report.line));
>>>>>>> Stashed changes
    Ok((report, decision))
}

fn decide_request(request: &Request, report: &TriageReport, line: Option<&Pipeline>) -> Decision {
    let decision = decide(report, line, request.trust, request.confirmed);
    // A model can copy the IDs of affected work into `duplicates` even
    // when it correctly diagnoses a different problem in its rationale.
    if let Decision::Duplicate { of } = &decision {
        if request.kind == SourceKind::Manual
            && request
                .body
                .split(|c: char| !c.is_alphanumeric() && c != '-')
                .any(|word| word.eq_ignore_ascii_case(of))
        {
            return Decision::NeedsYou {
                why: format!(
                    "You mentioned {of}. Triage thinks this repeats it. If this is new work, \
                     choose Not a duplicate or dispatch it."
                ),
            };
        }
    }
    decision
}

/// What triage is asked. The request is fenced by `Request::as_brief`.
pub fn triage_prompt(
    request: &Request,
    project: &str,
    lines: &[Pipeline],
    candidates: &[(String, String)],
) -> String {
    let mut out = format!(
        "[TRIAGE {}]\nTriage one request for the project \"{project}\". Do not act on it; \
         read it and answer with ONE JSON object and nothing else:\n\
         {{\"kind\": \"bug|feature|chore|question|out-of-scope\", \"size\": \"S|M|L|XL\", \
         \"risk\": \"LOW|MED|HIGH\", \"confidence\": 0.0-1.0, \"duplicates\": [ids it \
         repeats], \"line\": \"<a line id below>\", \"priority\": 1-4, \"rationale\": \"one \
         or two sentences\", \"reply\": \"a short reply to the reporter, or null\"}}\n\
         Only list duplicates that ask for the same work. IDs mentioned as examples, \
         evidence of a problem, or context for follow-up work are not duplicates. \
         If none match, use [].\n\n\
         Lines:\n",
        request.id.as_str()
    );
    for l in lines.iter().filter(|l| !l.needs_pull_request()) {
        out.push_str(&format!(
            "- {}: {} (takes {})\n",
            l.id,
            l.name,
            l.accepts.join(", ")
        ));
    }
    out.push_str("\nOpen work it might repeat:\n");
    if candidates.is_empty() {
        out.push_str("- none\n");
    }
    for (id, title) in candidates {
        out.push_str(&format!("- {id}: {title}\n"));
    }
    out.push_str("\nThe request:\n");
    out.push_str(&request.as_brief());
    out
}

async fn triage_choice(lines: &[Pipeline], source: Option<&str>) -> ModelChoice {
    use kingdom_core::{Stage, StageKind};
    let triage = lines
        .iter()
        .flat_map(|l| &l.stages)
        .find(|s| s.kind == StageKind::Triage);
    if source.or_else(|| triage.and_then(|s| s.model.as_deref()))
        == Some(crate::llm::mock::MODEL_ID)
    {
        return ModelChoice::new(crate::llm::mock::MODEL_ID, None);
    }
    crate::llm::catalogue::stage_choice(
        &crate::llm::catalogue::catalogue().await,
        &crate::profile::settings(),
        triage.unwrap_or(&Stage::of(StageKind::Triage)),
        source,
    )
}

async fn ask_model(
    request: &Request,
    project: &str,
    lines: &[Pipeline],
    candidates: &[(String, String)],
) -> Result<TriageReport, String> {
    let source = sources().ok().and_then(|f| f.triage_model);
    let choice = triage_choice(lines, source.as_deref()).await;
    let model = crate::llm::open(&choice)
        .await
        .map_err(|e| format!("the triage model would not open: {e}"))?;
    let prompt = triage_prompt(request, project, lines, candidates);
    let brief = Brief {
        system_prompt: SystemPrompt {
            city: CityBrief {
                name: project.to_string(),
                ..Default::default()
            },
            ..Default::default()
        },
        turns: vec![Turn::Message(kingdom_core::Message::new(
            Speaker::User,
            prompt,
        ))],
        aside: None,
        tools: Vec::new(),
        budget: Budget::FULL,
    };
    let answer = model
        .take_turn(&brief)
        .await
        .map_err(|e| format!("the triage model failed: {e}"))?;
    // The body is the whole reply; the summary is only a prefix of it, which
    // can end inside the JSON and so must not be read ahead of it.
    let text = match answer.reply {
        Reply::Spoke(draft) => draft.body,
        Reply::Acts(_) => return Err("the triage model tried to act instead of answering".into()),
    };
    let mut report = TriageReport::from_reply(&text)?;
    report.model = choice.model.clone();
    Ok(report)
}

// --------------------------------------------------------------- decisions --

enum Dispatch {
    Automatic,
    DirectReview,
    Manual { revision: usize, estimate: Estimate },
}

pub fn confirm(id: &RequestId, revision: usize, estimate: Estimate) -> Result<WorkItem, String> {
    dispatch(id, Dispatch::Manual { revision, estimate })
}

/// Validate and record under one lock so a tick and a click cannot both win.
fn dispatch(id: &RequestId, mode: Dispatch) -> Result<WorkItem, String> {
    let mut k = lock().map_err(|e| e.to_string())?;
    let index = k
        .requests
        .iter()
        .position(|r| &r.id == id)
        .ok_or("Request not found.")?;
    let mut request = k.requests[index].clone();
    let overruled = matches!(request.state, RequestState::Duplicate { .. });
    let decision = match mode {
        Dispatch::Automatic if request.state == RequestState::Ready => {
            Some(request.decision(IntakeAction::AutoDispatch))
        }
        // The PR screen explicitly requests a review, not acceptance of an estimate.
        Dispatch::DirectReview
            if matches!(request.state, RequestState::Triaging | RequestState::Ready) =>
        {
            None
        }
        Dispatch::Manual { revision, estimate }
            if revision == request.decisions.len()
                && (matches!(
                    request.state,
                    RequestState::Ready | RequestState::NeedsYou { .. }
                ) || overruled)
                && request.triage.is_some() =>
        {
            let mut decision = request.decision(if overruled {
                IntakeAction::DispatchAnyway
            } else {
                IntakeAction::Dispatch
            });
            decision.submitted = Some(estimate);
            Some(decision)
        }
        _ => return Err("This request changed. Review it again before dispatching.".into()),
    };
    let estimate = match &decision {
        Some(d) => d
            .submitted
            .clone()
            .or_else(|| d.suggested.clone())
            .ok_or("Triage is incomplete.")?,
        None => Estimate {
            size: Size::M,
            risk: Default::default(),
            line: "pr-review".into(),
        },
    };
    let line = lines::find(&estimate.line)?;
    if !request.can_use(&line) {
        return Err(format!("This request cannot use the {} line.", line.name));
    }
    let size = estimate.size;
    let triage_risk = estimate.risk;
    let untrusted_work = request.trust == Trust::Untrusted && line.builds();
    let assessed = assess(&RiskSignals {
        size,
        untrusted_work,
        ..Default::default()
    });
    let mut reasons = assessed.reasons;
    if triage_risk > assessed.risk {
        reasons.insert(
            0,
            format!("Estimated at dispatch: {} risk.", triage_risk.label()),
        );
    }
    let risk = triage_risk.max(assessed.risk);

    let text = request.as_brief();
    let item = engine::create_locked(&mut k, &request.project, &text, line, |item| {
        item.title = request.title.clone();
        item.size = size;
        item.risk = risk;
        item.risk_reasons = reasons;
        item.from_request = Some(request.id.clone());
        item.dispatch_receipt = Some(Box::new(DispatchReceipt {
            revision: request.decisions.len(),
            decision: decision.map(|mut d| {
                d.applied = Some(Estimate { risk, ..estimate });
                d.item = Some(item.id.clone());
                d
            }),
        }));
        item.external = request.external.clone();
        item.fixes = request.fixes.clone();
        item.since = request.since.clone();
        // Text from a stranger steers this work: it gets a machine of its
        // own, with nothing of the user's it was not given.
        if untrusted_work {
            item.isolation = Some(kingdom_core::Isolation::Sealed);
        }
    })?;
    record_dispatch(
        Path::new(&k.root),
        &mut request,
        &item,
        item.dispatch_receipt
            .as_deref()
            .expect("set at order creation"),
    );
    k.requests[index] = request;
    engine::nudge();
    Ok(item)
}

fn record_dispatch(root: &Path, request: &mut Request, item: &WorkItem, receipt: &DispatchReceipt) {
    if let RequestState::Duplicate { of } = &request.state {
        if !request.not_duplicate_of.contains(of) {
            request.not_duplicate_of.push(of.clone());
        }
    }
    request.confirmed |= !matches!(
        receipt.decision.as_ref().map(|d| d.action),
        Some(IntakeAction::AutoDispatch)
    );
    if let Some(d) = &receipt.decision {
        request.decisions.push(d.clone());
    }
    request.state = RequestState::Dispatched {
        item: item.id.clone(),
    };
    request.updated_at = item.created_at;
    // The order and its receipt are already durable. Don't report a failed
    // dispatch to the caller or invite another attempt.
    if let Err(e) = save(root, request) {
        leptos::logging::warn!(
            "Could not save dispatch of {} to {}: {e}; will recover on open",
            request.id,
            item.id
        );
    }
}

/// What a pull request or issue set aside as seen is closed with.
pub const SEEN_NOTE: &str = "Seen, no action. A new commit or comment brings it back.";

/// The base key (`pr:o/r#4`) an external key is about, without any
/// re-review or reopening suffix.
fn base_key(key: &str) -> &str {
    key.split(['@', '~']).next().unwrap_or(key)
}

/// How `external` stands on GitHub now, as a seen-only mark. Refuses when
/// GitHub cannot be read: a guessed mark would bring it back at once, or never.
pub async fn seen_mark(
    project: &CityId,
    external: &External,
) -> Result<kingdom_core::ReviewedMark, String> {
    let root = {
        let k = lock().map_err(|e| e.to_string())?;
        k.city(project)
            .map(|c| std::path::Path::new(&k.root).join(&c.path))
            .ok_or("No such project in this factory.")?
    };
    let pull = external.key.starts_with("pr:");
    let l = github::one(&root, pull, external.number)
        .await
        .map_err(|e| format!("Could not read it from GitHub, so it is not set aside: {e}"))?;
    Ok(kingdom_core::ReviewedMark {
        head: l.head,
        comments: l.comments,
        at: Timestamp::now(),
        seen_only: true,
    })
}

/// Sets a request from GitHub aside as seen: records it as a closed work
/// order carrying a seen-only mark, so intake watches it, and closes the
/// request.
pub async fn set_aside(id: &RequestId) -> Result<Request, String> {
    let r = request(id).ok_or_else(|| format!("{} is not in this factory.", id.as_str()))?;
    if !r.state.is_open() {
        return Err(format!("{} is not waiting in intake.", id.as_str()));
    }
    let ext = r
        .external
        .clone()
        .ok_or("Only a pull request or issue can be set aside as seen.")?;
    let mark = seen_mark(&r.project, &ext).await?;
    let pull = ext.key.starts_with("pr:");
    let watched = External {
        key: base_key(&ext.key).to_string(),
        ..ext
    };
    engine::record_settled(
        &r.project,
        &r.title,
        if pull {
            kingdom_core::Pipeline::pr_review()
        } else {
            kingdom_core::Pipeline::change()
        },
        |item| {
            item.title = r.title.clone();
            item.external = Some(watched);
            item.reviewed = Some(mark);
        },
        kingdom_core::flow::Event::Answered {
            note: SEEN_NOTE.into(),
        },
    )?;
    close(id, "Seen, no action.", Some(IntakeAction::Seen))
}

pub fn decline(id: &RequestId, reason: &str) -> Result<Request, String> {
    close(id, reason, Some(IntakeAction::Decline))
}

fn close(id: &RequestId, reason: &str, action: Option<IntakeAction>) -> Result<Request, String> {
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Say why it is declined, for the record.".into());
    }
    change(id, |r| {
        if !r.state.is_open() && !matches!(r.state, RequestState::Duplicate { .. }) {
            return Err("No longer waiting in intake.".into());
        }
        if let Some(action) = action {
            r.decisions.push(r.decision(action));
        }
        r.state = RequestState::Declined {
            reason: reason.to_string(),
        };
        Ok(())
    })
}

/// Whether a request's work order lets it be restarted, and if so whether
/// it must be scrapped first. An unsettled one is scrapped; a completed one
/// may be revived only while the pull request it is attached to is open
/// (`pr_open`, asked of GitHub by the caller), and is left as it is.
pub(crate) fn may_restart(
    item: Option<&WorkItem>,
    pr_open: Option<Result<bool, String>>,
) -> Result<bool, String> {
    let Some(item) = item else { return Ok(false) };
    if !item.state.is_settled() {
        return Ok(true);
    }
    let Some(number) = item.pull_request_number() else {
        return Err(format!(
            "{} is completed and has no pull request to revive it for.",
            item.id.as_str()
        ));
    };
    match pr_open {
        Some(Ok(true)) => Ok(false),
        Some(Ok(false)) => Err(format!(
            "PR #{number} is no longer open, so {} cannot be revived.",
            item.id.as_str()
        )),
        Some(Err(e)) => Err(format!("Could not ask GitHub about PR #{number}: {e}")),
        None => Err(format!("Could not ask GitHub about PR #{number}.")),
    }
}

/// Takes a request back to the very start: scraps the work order it was
/// dispatched as, if that is still unsettled, and sends it through triage
/// again with nothing confirmed. A completed work order is revived this way
/// only while its pull request is still open.
pub async fn restart(id: &RequestId) -> Result<Request, String> {
    let r = request(id).ok_or_else(|| format!("{} is not in this factory.", id.as_str()))?;
    if let RequestState::Dispatched { item } = &r.state {
        let found = engine::item(item);
        let pr_open = match &found {
            Some(i) if i.state.is_settled() => {
                match (i.pull_request_number(), engine::project_root(&i.project)) {
                    (Some(n), Some(root)) => Some(
                        crate::github::pull_state(&root, n)
                            .await
                            .map(|s| matches!(s, crate::github::PullState::Open { .. })),
                    ),
                    _ => None,
                }
            }
            _ => None,
        };
        if may_restart(found.as_ref(), pr_open)? {
            engine::apply(
                item,
                kingdom_core::flow::Event::Verdict(kingdom_core::Verdict::Scrap {
                    reason: "Restarted from intake".into(),
                }),
            )?;
        }
    }
    let previous = r.state;
    let r = change(id, |r| {
        if r.state != previous {
            return Err("This request changed.".into());
        }
        r.decisions.push(r.decision(IntakeAction::Restart));
        r.state = RequestState::Triaging;
        r.triage = None;
        r.trouble = None;
        r.confirmed = false;
        Ok(())
    })?;
    engine::nudge();
    Ok(r)
}

/// Every request or item triage says `r` repeats: the one it was held as a
/// repeat of, and all those triage listed. Empty if it is not held as one.
pub(crate) fn claimed_repeats(r: &Request) -> Vec<String> {
    let listed = r.triage.iter().flat_map(|t| t.duplicates.iter().cloned());
    let mut all: Vec<String> = match &r.state {
        RequestState::Duplicate { of } => std::iter::once(of.clone()).chain(listed).collect(),
        RequestState::NeedsYou { .. } => listed.collect(),
        _ => Vec::new(),
    };
    let mut seen = Vec::new();
    all.retain(|id| {
        let new = !seen.contains(id);
        seen.push(id.clone());
        new
    });
    all
}

/// The user says a request triage held as a repeat is not one: it is
/// triaged again on its own, and never named a repeat of that one again.
pub fn overrule_duplicate(id: &RequestId) -> Result<Request, String> {
    let r = change(id, |r| {
        let repeats = claimed_repeats(r);
        if repeats.is_empty() {
            return Err(format!("{} is not held as a repeat.", id.as_str()));
        }
        r.decisions.push(r.decision(IntakeAction::NotDuplicate));
        for of in &repeats {
            if !r.not_duplicate_of.contains(of) {
                r.not_duplicate_of.push(of.clone());
            }
        }
        r.state = RequestState::Triaging;
        r.triage = None;
        r.trouble = None;
        Ok(())
    })?;
    engine::nudge();
    Ok(r)
}

/// Sends a request back through triage.
pub fn retriage(id: &RequestId) -> Result<Request, String> {
    let r = change(id, |r| {
        if !matches!(
            r.state,
            RequestState::NeedsYou { .. } | RequestState::Ready | RequestState::Duplicate { .. }
        ) {
            return Err("No longer awaiting a decision.".into());
        }
        r.decisions.push(r.decision(IntakeAction::Retriage));
        r.state = RequestState::Triaging;
        r.triage = None;
        r.trouble = None;
        Ok(())
    })?;
    engine::nudge();
    Ok(r)
}

/// Gives a settled, accepted pull-request review that was never posted the
/// mark of the head `plan_head` its plan read, so the pull request is watched
/// like a posted review. A review accepted at QC rather than posted left none,
/// and without one a pull request that moved on was never raised again.
/// Anything else -- scrapped, still open, already marked -- is left alone.
pub(crate) fn backfill_mark(item: &mut WorkItem, plan_head: &str) {
    let accepted = matches!(item.state, kingdom_core::ItemState::Done { .. });
    let pull = item
        .external
        .as_ref()
        .is_some_and(|e| e.key.starts_with("pr:"));
    if accepted && pull && item.reviewed.is_none() && !plan_head.is_empty() {
        item.reviewed = Some(kingdom_core::ReviewedMark {
            head: plan_head.to_string(),
            comments: 0,
            at: Timestamp::now(),
            seen_only: false,
        });
    }
}

/// Fills in the mark [`backfill_mark`] describes for the item about `base`,
/// from the head its review plan read.
fn backfill_accepted(project: &CityId, base: &str) -> Result<(), String> {
    let found = {
        let k = lock().map_err(|e| e.to_string())?;
        kingdom_core::sync::Local::of(&k.items, project, base).and_then(|(i, _)| {
            let head = k
                .plan(i.run.as_ref()?)?
                .workspace
                .mode
                .pull_request()?
                .head_sha
                .clone();
            Some((i.id.clone(), head))
        })
    };
    let Some((id, head)) = found else {
        return Ok(());
    };
    engine::amend(&id, |i| {
        let mut next = i.clone();
        backfill_mark(&mut next, &head);
        (next.reviewed != i.reviewed).then_some(next)
    })?;
    Ok(())
}

#[tokio::test]
async fn triage_and_lines_inherit_the_same_saved_model_until_overridden() {
    use crate::factory_api::{reset_stage_default, stage_defaults};
    use crate::llm::catalogue::{tests::option, TEST_CATALOGUE};
    use kingdom_core::{CredentialState, ModelCatalogue, ModelEffort, StageKind};
    let dir = tempfile::tempdir().unwrap();
    let _profile = crate::profile::testing::Profile::at(dir.path());
    let catalogue = ModelCatalogue {
        options: vec![
            option("astra", false),
            option("opus", true),
            option("haiku", false),
        ],
        default_id: "opus".into(),
        credential: CredentialState::Ready,
        detail: String::new(),
    };
    TEST_CATALOGUE
        .scope(catalogue, async {
            crate::profile::remember_preferences(&crate::api::Preferences {
                model: Some("astra".into()),
                ..Default::default()
            })
            .unwrap();
            assert_eq!(triage_choice(&[], None).await.model, "astra");
            let mut lines = [Pipeline::feature()];
            lines[0].stages[0].model = Some("opus".into());
            assert_eq!(triage_choice(&lines, None).await.model, "opus");
            assert_eq!(triage_choice(&lines, Some("haiku")).await.model, "haiku");
            crate::profile::remember_stage_model(StageKind::Review, Some("opus".into())).unwrap();
            crate::profile::remember_stage_effort(StageKind::Review, Some(ModelEffort::Low))
                .unwrap();
            for row in stage_defaults().await.unwrap() {
                assert_eq!(row.inherited, "astra");
                assert!(row.from_profile);
                assert_eq!(
                    row.model,
                    if row.kind == StageKind::Review {
                        "opus"
                    } else {
                        "astra"
                    }
                );
            }
            reset_stage_default(StageKind::Review).await.unwrap();
            assert!(stage_defaults()
                .await
                .unwrap()
                .iter()
                .all(|row| row.model == "astra" && row.effort.is_none()));
            crate::profile::remember_preferences(&crate::api::Preferences::default()).unwrap();
            assert_eq!(triage_choice(&[], None).await.model, "haiku");
        })
        .await;
}

#[cfg(test)]
mod pr_tests {
    use super::latest_mark;

    /// Only what opens new work waits for room under the limit; closing and
    /// marking still follow GitHub, which is what frees room.
    #[test]
    fn only_new_work_counts_against_the_open_limit() {
        use kingdom_core::sync::Sync;
        assert!(super::takes_in(&Sync::Create));
        assert!(super::takes_in(&Sync::Reopen));
        assert!(super::takes_in(&Sync::Rereview { since: "h".into() }));
        assert!(!super::takes_in(&Sync::Close { note: "x" }));
        assert!(!super::takes_in(&Sync::Remark));
        assert!(!super::takes_in(&Sync::CreateReviewed));
    }

    /// WO-171: a request set aside is watched under the pull request's own
    /// key, whichever re-review or reopening it arrived as.
    #[test]
    fn set_aside_watches_the_base_key() {
        assert_eq!(super::base_key("pr:o/r#4"), "pr:o/r#4");
        assert_eq!(super::base_key("pr:o/r#4@abc+3"), "pr:o/r#4");
        assert_eq!(super::base_key("issue:o/r#9~12"), "issue:o/r#9");
    }
    use kingdom_core::{CityId, External, Pipeline, ReviewedMark, WorkItem, WorkItemId};

    fn review(n: u64, key: &str, mark: Option<&str>) -> WorkItem {
        let mut i = WorkItem::new(
            WorkItemId::new(format!("WO-{n}")),
            CityId::new("p"),
            "r",
            Pipeline::pr_review(),
            None,
        );
        i.external = Some(External {
            key: key.into(),
            number: 4,
            url: String::new(),
        });
        i.reviewed = mark.map(|h| ReviewedMark {
            head: h.into(),
            comments: 1,
            at: None,
            seen_only: false,
        });
        i
    }

    /// WO-149 (PR 56): a review accepted at QC without being posted left no
    /// mark, so when the pull request moved on no re-review was raised and the
    /// open pull request was shown nowhere. A poll must fill in the mark from
    /// the head the review's plan read, and then raise the re-review.
    #[test]
    fn an_accepted_unposted_review_comes_back_when_the_pull_request_moves() {
        use kingdom_core::sync::{reconcile, Local, Remote, RemoteState, Sync};
        let p = CityId::new("p");
        let base = "pr:o/r#4";
        let mut accepted = review(1, base, None);
        accepted.state = kingdom_core::ItemState::Done {
            note: "Every stage is done.".into(),
        };
        let moved = Remote {
            state: RemoteState::Open,
            draft: false,
            head: "h2".into(),
            activity: 0,
            reviewed: None,
            awaiting_author: false,
            heard_from_viewer: false,
            reviewed_since: None,
        };
        let mut items = vec![accepted];
        super::backfill_mark(&mut items[0], "h1");
        let (_, local) = Local::of(&items, &p, base).unwrap();
        assert_eq!(
            reconcile(&moved, Some(&local)),
            Some(Sync::Rereview { since: "h1".into() }),
            "PR moved past the accepted review; it must come back"
        );
        // Unmoved, but GitHub never heard from him (WO-158, PR 62): it
        // still needs his review there, so it comes back.
        let still = Remote {
            head: "h1".into(),
            ..moved.clone()
        };
        assert_eq!(reconcile(&still, Some(&local)), Some(Sync::Reopen));
        // Unmoved and he did post: nothing to raise.
        let posted = Remote {
            heard_from_viewer: true,
            ..still.clone()
        };
        assert_eq!(reconcile(&posted, Some(&local)), None);

        // A scrapped review stays the user's call: no mark, nothing raised.
        let mut scrapped = review(2, base, None);
        scrapped.state = kingdom_core::ItemState::Scrapped {
            reason: "no".into(),
        };
        let mut items = vec![scrapped];
        super::backfill_mark(&mut items[0], "h1");
        assert!(items[0].reviewed.is_none());
        let (_, local) = Local::of(&items, &p, base).unwrap();
        assert_eq!(reconcile(&moved, Some(&local)), None);
    }

    #[test]
    fn provisional_estimates_use_compatible_hints_and_source_risk() {
        use kingdom_core::{Request, Risk, Size};
        let mut r: Request = serde_json::from_value(serde_json::json!({
            "id":"RQ-1", "project":"p", "source":"issues", "kind":"github-issues",
            "title":"Broken link", "body":"", "trust":"untrusted", "state":"Triaging",
            "line_hint":"change"
        }))
        .unwrap();
        let lines = Pipeline::built_ins();
        let report = super::fallback(&r, &lines);
        assert_eq!((report.size, report.risk), (Size::M, Risk::High));
        assert_eq!(report.line, "change");
        assert!(matches!(
            kingdom_core::intake::decide(&report, Some(&Pipeline::change()), r.trust, false),
            kingdom_core::intake::Decision::NeedsYou { .. }
        ));
        r.line_hint = Some("pr-review".into());
        assert_eq!(super::fallback(&r, &lines).line, "bug-fix");
        assert!(super::fallback(&r, &[Pipeline::pr_review()])
            .line
            .is_empty());
    }

    #[test]
    fn a_fix_goes_on_the_line_triage_picked_if_it_builds() {
        let lines = [
            Pipeline::bug_fix(),
            Pipeline::change(),
            Pipeline::feature(),
            Pipeline::pr_review(),
        ];
        assert_eq!(super::pick_fix_line(&lines, Some("feature")).id, "feature");
        assert_eq!(super::pick_fix_line(&lines, Some("change")).id, "change");
        assert_eq!(
            super::pick_fix_line(&lines, Some("pr-review")).id,
            "bug-fix"
        );
        assert_eq!(super::pick_fix_line(&lines, Some("nope")).id, "bug-fix");
        assert_eq!(super::pick_fix_line(&lines, None).id, "bug-fix");
        assert_eq!(super::pick_fix_line(&[], None).id, "bug-fix");
    }

    #[test]
    fn the_newest_review_of_a_pull_request_decides_whether_it_comes_back() {
        let p = CityId::new("p");
        let base = "pr:o/r#4";
        assert_eq!(latest_mark(&[], &p, base), None, "never reviewed");
        let first = review(1, base, Some("a"));
        assert_eq!(
            latest_mark(std::slice::from_ref(&first), &p, base)
                .unwrap()
                .head,
            "a"
        );
        // A re-review under way, not yet filed: nothing to raise again.
        let again = review(2, &format!("{base}@b+2"), None);
        assert_eq!(latest_mark(&[first.clone(), again], &p, base), None);
        let filed = review(2, &format!("{base}@b+2"), Some("b"));
        assert_eq!(latest_mark(&[first, filed], &p, base).unwrap().head, "b");
        // Another pull request is not mistaken for this one.
        assert_eq!(
            latest_mark(&[review(3, "pr:o/r#40", Some("z"))], &p, base),
            None
        );
    }
}

#[cfg(test)]
mod restart_tests {
    use super::may_restart;
    use kingdom_core::intake::External;
    use kingdom_core::{CityId, ItemState, Pipeline, WorkItem, WorkItemId};

    fn item(settled: bool, pr: bool) -> WorkItem {
        let mut i = WorkItem::new(
            WorkItemId::numbered(7),
            CityId::new("web"),
            "A change",
            Pipeline::change(),
            None,
        );
        if settled {
            i.state = ItemState::Scrapped {
                reason: "done with".into(),
            };
        }
        if pr {
            i.external = Some(External {
                key: "pr:o/r#40".into(),
                number: 40,
                url: String::new(),
            });
        }
        i
    }

    #[test]
    fn an_unsettled_work_order_is_scrapped_first() {
        assert_eq!(may_restart(Some(&item(false, false)), None), Ok(true));
        assert_eq!(may_restart(None, None), Ok(false));
    }

    #[test]
    fn a_completed_work_order_is_revived_only_while_its_pr_is_open() {
        let done = item(true, true);
        assert_eq!(may_restart(Some(&done), Some(Ok(true))), Ok(false));
        assert!(may_restart(Some(&done), Some(Ok(false))).is_err());
        assert!(may_restart(Some(&done), Some(Err("gh down".into()))).is_err());
        assert!(may_restart(Some(&item(true, false)), None).is_err());
    }
}
