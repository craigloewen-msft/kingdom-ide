//! Tools: what the model can do with its own hands.
//!
//! Server-only, for the same reason `llm/` is. Named for what it is rather than
//! given a metaphor noun -- the metaphor is carried by
//! [`kingdom_core::ToolCall`], and inventing a second name for the plumbing
//! would only obscure where the subprocess is spawned. The precedent is set at
//! the top of `llm/mod.rs`.
//!
//! # The boundary
//!
//! Every tool is rooted at the plan's workspace, and [`Sandbox`] is the only
//! thing that knows where that is. A tool receives paths already resolved and
//! checked; it cannot reach outside because it is never told how to.
//!
//! That check lives here, at the seam, rather than in each tool. A check every
//! tool has to remember is a check the next tool will forget, and the tool that
//! forgets is the one that quietly edits a file in somebody else's checkout.
//!
//! For a **sealed** plan the seam does more than check: it sends the tools that
//! touch files into the plan's own filesystem, so the kernel confines them
//! rather than the comparison above. A path rule cannot survive a symlink that
//! points out of the workspace; a mount namespace does not have to. See
//! [`inside`].
//!
//! Read [`Sandbox::resolve`] before adding a tool that touches the filesystem,
//! and [`Sandbox::root`] before adding one that spawns a process -- the
//! guarantee is real for the first and deliberately weaker for the second.

pub mod ask_user_question;
pub mod bash;
pub mod browser;
pub mod browser_test;
// Running a path-taking tool inside a sealed plan's own filesystem, so the
// kernel confines it rather than a string comparison. See the module docs.
pub mod inside;
pub mod patch;
pub mod profile;
pub mod propose_plan;
pub mod read_file;
pub mod read_image;
// Ending a stage of a run the factory manages. Offered only to such a run.
pub mod report_stage;
pub mod search;
pub mod skill;
pub mod spawn_agents;
// Handing findings on a pull request back. The sibling of `propose_plan`.
pub mod submit_review;
pub mod think;
pub mod tmux;

use kingdom_core::{ToolOutcome, WaitBudget, Workspace};
use serde_json::Value;
use std::path::{Component, Path, PathBuf};

/// Where a plan's artifacts live, relative to its workspace.
///
/// Inside `worktree::WORKTREE_DIR` on purpose: that directory is already
/// excluded from the project's repository, which is what keeps a screenshot out
/// of both `git status` and `git add -A`. See [`Sandbox::artifact_path`].
pub const ARTIFACT_DIR: &str = ".kingdom/artifacts";

/// Clears away everything a plan's tools left for the King to look at.
///
/// Called from `api::finish_plan` and nowhere else, and that is the whole point
/// of it existing: a picture is worth keeping for as long as the plan is, so it
/// goes when the plan is *really* over -- merged or archived -- and at no other
/// moment. Nothing during a turn, and nothing on a merge git refused: such a
/// plan is still in play and the King is still reading it.
///
/// A plan working in a worktree has already had its whole checkout removed by
/// then, so this finds nothing and says nothing. It exists for the plan working
/// **in place**, whose workspace is the user's own project folder and survives
/// the ending -- without this, a directory of screenshots would sit there
/// forever with nothing left that knows what it was for.
///
/// Deliberately quiet, on the same terms as `tmux::dismiss` and
/// `browser::dismiss`: the work has already landed by the time this runs, and
/// failing a completed merge over an undeletable PNG would be a far worse
/// outcome than a directory the King can remove himself.
pub fn discard_artifacts(workspace: &Workspace) {
    let dir = Path::new(&workspace.path).join(ARTIFACT_DIR);
    match std::fs::remove_dir_all(&dir) {
        Ok(()) => {}
        // Never written, or gone with the worktree. Nothing to report.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => leptos::logging::warn!("could not remove {}: {e}", dir.display()),
    }
}

// `Permissions` moved down into the domain -- it crosses the wire now, because
// the conversation view renders differently while a plan is only proposing.
// Re-exported at its historical path so every existing `tools::Permissions`
// keeps resolving (move-down, re-export-up).
pub use kingdom_core::Permissions;

/// Every tool available under a given permission level.
///
/// A plain list rather than a registry with registration macros, for the same
/// reason `llm::providers()` is: a literal is the version of this a reader can
/// take in at a glance, and a tool that is not in this list does not exist.
/// Order is the order the model is shown them in.
///
/// This is the *only* definition of what a permission level permits. Both the
/// list a model is shown ([`crate::llm::ToolSpec::all`]) and the list it may
/// actually run ([`invoke`]) come through here, which is what stops the two
/// disagreeing -- a model that invents `bash` under read-only permissions must
/// not be handed `bash`.
///
/// # Why `Propose` writes only its own draft
///
/// A proposing plan gets `patch`, scoped to one markdown file
/// ([`patch::Patch::for_draft`], [`propose_plan::DRAFT`]). It cannot touch the
/// project. This is Phoenix's shape: its Explore mode carries a `patch` scoped
/// to the tasks directory for exactly the same reason.
///
/// The reason is not containment. This list is **not a sandbox** -- see
/// [`Sandbox::root`], which says plainly that the path boundary does not contain
/// a shell, and a proposing plan holds `bash`. Withholding tools here buys no
/// guarantee Kingdom can keep.
///
/// What the scoped patch buys is somewhere for the model to *put the plan* while
/// it works it out. Without it the plan has to be produced whole, from memory,
/// in a single `propose_plan` call -- and the observed result was a plan that
/// investigated for 21 rounds, re-deciding the same names over and over, and
/// never proposed at all. `propose_plan`'s module docs carry that story in full.
///
/// So the list still states the job, as it always did; only the sentence
/// changed. Offering the editing tool *unrestricted* says "you may change the
/// project"; offering it scoped to a draft says "you may write down what you
/// would change". The system prompt says the rest in words.
pub fn all(permissions: Permissions) -> Vec<Box<dyn Tool>> {
    // Reads: everything, at every level. Looking at a picture is a read, so it
    // sits with the other reads rather than with the browser tools it was built
    // to pair with -- a subagent surveying a project may legitimately want to
    // look at a screenshot somebody already took; it still cannot take one.
    //
    // `skill` is here for the same reason: invoking one returns instructions and
    // changes nothing. Whether those instructions can then be *carried out* is
    // decided by the rest of this list, which is the boundary that already
    // exists -- so a proposing plan may read a deployment skill and still not be
    // able to deploy.
    let mut tools: Vec<Box<dyn Tool>> = vec![
        Box::new(think::Think),
        Box::new(read_file::ReadFile),
        Box::new(search::Search),
        Box::new(read_image::ReadImage),
        Box::new(skill::Skill),
    ];

    // Looking at a running page: Browse and above. A subagent is born here --
    // see `Permissions::Browse` -- so an errand can open the app its parent
    // just started and say what it actually does, rather than reasoning about
    // it from the source. None of these touch the worktree, which is what lets
    // several errands hold one at once.
    //
    // Each drives a *per-plan* Chrome, keyed by plan id in `tools::browser`, so
    // an errand never steers the session the King is watching.
    //
    // A review above all: trying the pull request in a browser before reading
    // its code is the first thing it is asked to do.
    //
    // Only a subagent drives a browser directly. A plan the King opened holds
    // `browser_test` instead, which hands the clicking to a cheaper model: a
    // browser pass is many small rounds, and paying the planning model's price
    // for each was the waste this removes. See `browser_test`.
    if matches!(permissions, Permissions::Browse) {
        tools.extend::<Vec<Box<dyn Tool>>>(vec![
            Box::new(browser::BrowserNavigate),
            Box::new(browser::BrowserClick),
            Box::new(browser::BrowserType),
            Box::new(browser::BrowserKeyPress),
            Box::new(browser::BrowserEval),
            Box::new(browser::BrowserWaitForSelector),
            Box::new(browser::BrowserTakeScreenshot),
            Box::new(browser::BrowserResize),
            Box::new(browser::BrowserRecentConsoleLogs),
            Box::new(browser::BrowserClearConsoleLogs),
            // Driving a browser at all is more than read-only, and profiling
            // drives one -- it navigates, clicks and throttles a real page. It
            // changes nothing outside the page, so it belongs with them.
            Box::new(profile::BrowserProfile),
        ]);
    }

    // Acting on the world without changing the project: Propose and above.
    // A review is here too: testing a pull request means building it and
    // running it, which is a shell and a long-running server.
    if matches!(
        permissions,
        Permissions::Propose | Permissions::Review | Permissions::Full
    ) {
        tools.extend::<Vec<Box<dyn Tool>>>(vec![
            Box::new(bash::Bash),
            Box::new(tmux::TmuxRun),
            Box::new(tmux::Tmux),
            Box::new(ask_user_question::AskUserQuestion),
        ]);
    }

    // Testing a page, through a cheaper subagent. Everywhere the browser tools
    // used to be, except in the subagent itself, which has them directly.
    if matches!(
        permissions,
        Permissions::Propose | Permissions::Review | Permissions::Full
    ) {
        tools.push(Box::new(browser_test::BrowserTest));
    }

    // Putting a plan to the user: only while proposing. A plan with full
    // permissions is already carrying out a proposal they accepted and cannot
    // propose its way to more authority; a subagent answers to the plan that
    // sent it, and nothing about it is ever waiting on the user.
    //
    // The scoped `patch` arrives with it, because the two are one mechanism:
    // the draft is what `propose_plan` names, and the write is what points the
    // model back at `propose_plan`.
    if matches!(permissions, Permissions::Propose) {
        tools.push(Box::new(patch::Patch::for_draft(propose_plan::DRAFT)));
        tools.push(Box::new(propose_plan::ProposePlan));
    }

    // Handing findings back: only while reviewing. The same pairing as
    // proposing -- a `patch` scoped to the one file, and the call that names it
    // -- with a different exit, and no door to `Full` behind it.
    if matches!(permissions, Permissions::Review) {
        tools.push(Box::new(patch::Patch::for_report(propose_plan::DRAFT)));
        tools.push(Box::new(submit_review::SubmitReview));
    }

    // Ending a factory stage: wherever a stage can run. `turn::converse` offers
    // it only to a run the factory manages, and the call itself refuses one
    // that is not -- it is listed here so `invoke` can find it.
    if !matches!(permissions, Permissions::Browse) {
        tools.push(Box::new(report_stage::ReportStage));
    }

    // Changing the project: only once the user has said so.
    if matches!(permissions, Permissions::Full) {
        tools.extend::<Vec<Box<dyn Tool>>>(vec![
            Box::new(patch::Patch::unrestricted()),
            // Withheld while proposing for a duller reason than `patch`: a
            // subagent of a proposing plan is a case nobody has needed yet. It
            // would inherit `ReadOnly`, which is probably right -- but guessing
            // at an unasked-for shape is how the lease machinery happened.
            Box::new(spawn_agents::SpawnAgents),
        ]);
    }

    tools
}

/// How long a call to `tool` will wait, before it is run.
///
/// The counterpart to [`invoke`], and separate from it because the answer is
/// wanted at a different moment: the call is *recorded* before it runs, so the
/// chamber can show a command while it is still going, and the budget has to be
/// on it at that point or the King watches a figure appear only once it no
/// longer matters.
///
/// An unknown tool, or one outside these permissions, waits for nothing as far
/// as anyone can tell: it is about to be refused by [`invoke`] and never waits
/// at all.
pub fn waits_for(tool: &str, input: &Value, shop: &Sandbox) -> Option<WaitBudget> {
    all(shop.permissions())
        .into_iter()
        .find(|t| t.name() == tool)
        .and_then(|t| t.waits_for(input))
}

/// Runs one tool call by name, inside the workspace's bounds and its
/// permissions.
///
/// The single point where a name from a model becomes work on a real machine.
/// An unknown name is a refusal reported back to the model rather than an
/// error: models hallucinate tool names, and being told "there is no such tool"
/// is something a model can recover from in one turn.
///
/// A tool that exists but is outside the current permissions gets a *different*
/// answer, and the difference earns its keep. "There is no such tool" is true
/// from where a model stands -- it was never shown the tool -- but it is a dead
/// end: the obvious recovery is to give up on the whole approach. Saying that
/// the tool exists and is not available *yet* points at the actual next move,
/// which for a proposing plan is to put a plan to the user.
pub async fn invoke(tool: &str, input: Value, shop: &Sandbox) -> ToolOutcome {
    if let Some(t) = all(shop.permissions())
        .into_iter()
        .find(|t| t.name() == tool)
    {
        // A sealed plan's file tools run inside its own filesystem rather than
        // reaching into it from the host, so the kernel is what confines them
        // instead of a path comparison. See [`inside`] for the symlink that
        // makes the difference concrete.
        //
        // `!inside_already` keeps this from recursing: the helper calls this
        // same function on the far side, where the plan is sealed too, and
        // without the guard it would re-enter forever.
        if shop.isolation().is_sealed() && !shop.inside_already() && inside::runs_inside(tool) {
            return match inside::run_inside(tool, &input, shop).await {
                Ok(outcome) => outcome,
                // Refused, never run on the host. A sealed plan quietly
                // reading the King's own filesystem after he asked for a
                // machine of its own is the one outcome this must not produce
                // -- the same rule `bash` and the terminal apply to a network
                // they cannot enter.
                Err(reason) => Refusal::Refused(format!(
                    "`{tool}` could not be run inside this plan's own filesystem, so it \
                     was not run at all: {reason}. Running it on the machine's filesystem \
                     would be the wrong answer rather than a lesser one."
                ))
                .into(),
            };
        }
        return t.run(input, shop).await;
    }

    // Known to Kingdom, but not at this level. Worth distinguishing, because
    // the model is not wrong about the tool existing -- only about what it may
    // do right now.
    let exists_elsewhere = [
        Permissions::ReadOnly,
        Permissions::Browse,
        Permissions::Propose,
        Permissions::Review,
        Permissions::Full,
    ]
    .into_iter()
    .any(|p| all(p).iter().any(|t| t.name() == tool));

    match (exists_elsewhere, shop.permissions()) {
        (true, Permissions::Propose) => Refusal::Refused(format!(
            "`{tool}` is not available while you are drawing up a plan. Put the plan to \
             the user with `propose_plan`; if they start you on it, you will have it."
        ))
        .into(),
        (true, Permissions::Review) => Refusal::Refused(format!(
            "`{tool}` is not available while you are reviewing a pull request. You judge \
             this code rather than change it: put what you would change in your report and \
             hand it back with `submit_review`."
        ))
        .into(),
        (true, Permissions::ReadOnly) => Refusal::Refused(format!(
            "`{tool}` is not available to a subagent. You were sent to read and report, \
             so report what you found to the plan that sent you."
        ))
        .into(),
        // Told apart from `ReadOnly` on purpose: this subagent *can* act on a
        // page, so "you were sent to read" would contradict the browser tools
        // it is holding, and a refusal a model cannot square with its own tool
        // list earns a retry of the same call.
        (true, Permissions::Browse) => Refusal::Refused(format!(
            "`{tool}` is not available to a subagent. You can read the project and drive \
             the browser, but you cannot run commands or change anything -- report what \
             you found to the plan that sent you, and let it act."
        ))
        .into(),
        _ => Refusal::NoSuchTool(tool.to_string()).into(),
    }
}

/// What a tool may do, and where.
///
/// Handed to every call. Holds the workspace rather than a bare path so a tool
/// can tell an isolated plan from one working directly in the city -- the
/// guarantee it is operating under differs between them, and a tool that cannot
/// tell cannot say so.
///
/// It carries [`kingdom_core::Isolation`] for a narrower reason, and only one:
/// a sealed plan's workspace exists inside its namespace under **two** names,
/// and [`Sandbox::resolve`] has to accept both. See
/// [`crate::namespaces::mount::WORKSPACE_AT`].
///
/// It also carries *which call this is*. Most tools never look: a command does
/// not care which plan asked for it. But a tool that has to reach back out --
/// to put a question in front of the user and wait for his answer -- needs
/// something the browser can name when it answers, and the tool call it is
/// already being rendered as is exactly that. Minting a second identifier would
/// mean keeping two in step for no gain.
#[derive(Debug, Clone)]
pub struct Sandbox {
    workspace: Workspace,
    plan: kingdom_core::PlanId,
    /// The tool call this call is recorded as, once it is running. `None`
    /// outside a turn, which is the case tests construct.
    tool_call: Option<String>,
    /// How much of the world this plan may touch. See [`Permissions`].
    permissions: Permissions,
    /// Whether the model driving this turn can look at a picture.
    ///
    /// The third narrowing, beside [`Permissions`] and `Model::can_act`, and the
    /// only one a *tool* needs at run time rather than at offer time.
    /// `ToolSpec::for_model` handles the others by withholding the tool
    /// entirely, which does not work here: `browser_take_screenshot` is worth
    /// offering to a blind model -- the King still sees the picture in the
    /// chamber -- it simply must not be handed the base64.
    ///
    /// Defaults to true, so a caller that never says is assumed sighted. The
    /// cost of being wrong that way is bytes; the other way it is a model told
    /// nothing about an image it could have read.
    sighted: bool,
    /// How far this plan is walled off from the machine.
    ///
    /// Read by [`Sandbox::resolve`] alone, and only to answer one question:
    /// does this plan's workspace have a second name? Defaults to
    /// [`kingdom_core::Isolation::Shared`], which has none -- so a caller that
    /// never says gets exactly the boundary that existed before this field did.
    isolation: kingdom_core::Isolation,
    /// Whether this sandbox is *already* inside the plan's own filesystem.
    ///
    /// True only in the helper process -- see [`crate::tools::inside`]. It is
    /// what stops [`invoke`] handing a call straight back to another helper
    /// forever: on the far side the plan is still sealed, so the sealed test
    /// alone would recurse.
    ///
    /// A field rather than an inference from the environment because it is a
    /// fact about *this call*, and a tool that had to guess would guess wrong
    /// the first time somebody ran the server inside a container.
    inside_already: bool,
}

/// A refusal: the tool would not run, and why.
///
/// The reason is written for the *model*, not for the user. It is fed back as
/// the call's result, so it has to be actionable -- "that path is outside the
/// workspace" lets a model correct itself, where a bare "refused" earns a retry
/// of exactly the same call.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    #[error("{}", outside_workspace(.path, .root, .alias.as_deref()))]
    OutsideWorkspace {
        path: String,
        root: String,
        /// The other name this same workspace answers to, when it has one.
        ///
        /// `Some("/app")` for a sealed plan, and the reason this field exists:
        /// such a plan is *told* by its system prompt that its work is at
        /// `/app`, so a refusal naming only the long host path names a
        /// directory the model has been assured is the same one it just asked
        /// about. That reads as a contradiction rather than as a correction,
        /// and a refusal a model cannot act on earns a retry of the same call.
        alias: Option<String>,
    },

    #[error("{tool} was called with arguments it cannot read: {detail}")]
    BadArguments { tool: String, detail: String },

    #[error("There is no tool called {0} here.")]
    NoSuchTool(String),

    #[error("{0}")]
    Refused(String),
}

/// The words [`Refusal::OutsideWorkspace`] is rendered with.
///
/// A function rather than a format string because the sealed case names two
/// paths and says they are one directory, which no single `#[error]` literal
/// can express without claiming something false in the other case.
fn outside_workspace(path: &str, root: &str, alias: Option<&str>) -> String {
    let where_it_may_go = match alias {
        Some(alias) => format!("{alias} (the same directory as {root})"),
        None => root.to_string(),
    };
    format!(
        "{path} is outside this plan's workspace. Everything this plan may \
         touch is under {where_it_may_go}; use a path inside it."
    )
}

impl From<Refusal> for ToolOutcome {
    fn from(refusal: Refusal) -> Self {
        ToolOutcome::Refused {
            reason: refusal.to_string(),
        }
    }
}

impl Sandbox {
    /// A sandbox with the model's full hands, which is what a plan the user
    /// opened gets.
    pub fn new(workspace: Workspace) -> Self {
        Self {
            workspace,
            plan: kingdom_core::PlanId::new(String::new()),
            tool_call: None,
            permissions: Permissions::Full,
            sighted: true,
            isolation: kingdom_core::Isolation::Shared,
            inside_already: false,
        }
    }

    /// Marks this sandbox as one already standing inside the plan's own
    /// filesystem. See the field, and [`crate::tools::inside`].
    pub fn already_inside(mut self) -> Self {
        self.inside_already = true;
        self
    }

    /// Whether this call is already running inside the plan's filesystem.
    pub fn inside_already(&self) -> bool {
        self.inside_already
    }

    /// How far this plan is walled off from the machine.
    pub fn isolation(&self) -> kingdom_core::Isolation {
        self.isolation
    }

    /// Records how far this plan is walled off from the machine.
    ///
    /// The one caller is the turn loop, which is where a plan's isolation is
    /// known. See the field, and [`Sandbox::resolve`] where it is spent.
    pub fn walled_off_by(mut self, isolation: kingdom_core::Isolation) -> Self {
        self.isolation = isolation;
        self
    }

    /// Records whether the model driving this turn can look at a picture.
    ///
    /// See the field. The one caller is `api.rs`, which asks the model the same
    /// question [`crate::llm::ToolSpec::for_model`] asks it.
    pub fn seen_by_a_sighted_model(mut self, sighted: bool) -> Self {
        self.sighted = sighted;
        self
    }

    /// Whether a tool should bother handing this model an image.
    pub fn sighted(&self) -> bool {
        self.sighted
    }

    /// Narrows what this sandbox may do. See [`Permissions`].
    pub fn under(mut self, permissions: Permissions) -> Self {
        self.permissions = permissions;
        self
    }

    /// How much of the world this plan may touch.
    pub fn permissions(&self) -> Permissions {
        self.permissions
    }

    /// Names the plan these tools work for.
    pub fn for_plan(mut self, plan: kingdom_core::PlanId) -> Self {
        self.plan = plan;
        self
    }

    /// A copy of this sandbox bound to one recorded call.
    ///
    /// Cloned per call rather than mutated, so a tool cannot see the id of a
    /// call that is not its own -- which is what would let one tool answer
    /// another's question.
    pub fn for_tool_call(&self, tool_call: impl Into<String>) -> Self {
        Self {
            tool_call: Some(tool_call.into()),
            ..self.clone()
        }
    }

    /// Which plan this call belongs to.
    pub fn plan(&self) -> &kingdom_core::PlanId {
        &self.plan
    }

    /// The tool call this call is recorded as.
    pub fn tool_call(&self) -> Option<&str> {
        self.tool_call.as_deref()
    }

    /// Where a tool should put a file it wants the King to be able to look at.
    ///
    /// `<workspace>/.kingdom/artifacts/<stem>-<nanos>.<ext>`, with the directory
    /// created. One definition rather than one per tool module, because the two
    /// ends of an artifact must agree: what a tool writes here is recorded
    /// through [`Sandbox::relative`] and later opened again through
    /// [`Sandbox::resolve`] by [`crate::artifact`], and a second copy of this
    /// rule is a second place for them to drift apart.
    ///
    /// # Why under `.kingdom/` rather than at the workspace root
    ///
    /// These files used to be written as `.kingdom-<stem>-<nanos>.<ext>` beside
    /// the project's own files, where nothing ignored them. That is not a
    /// tidiness complaint -- it is why the King's screenshots kept vanishing.
    /// Two measured consequences, both from real plan records:
    ///
    /// - A name git reports as untracked sits in the middle of the plan's own
    ///   `git status`, so the court cleared it away **mid-plan** -- four plans
    ///   ran `rm -f .kingdom-browser-screenshot-*.png` while still working, one
    ///   of them deleting all twenty-two pictures it had shown. The model was
    ///   reasoning correctly from what it could see.
    /// - [`crate::worktree`] commits with `git add -A` before merging, so
    ///   anything the court *did* leave would land in the user's project.
    ///
    /// `.kingdom/` is already excluded from the repository by
    /// `worktree::exclude_worktree_dir`, so a file here is invisible to both:
    /// nothing to tidy, and nothing to commit. It goes when the worktree goes,
    /// which is the King's rule -- cleared on merge or archive, and not before.
    ///
    /// The nanosecond serial is load-bearing beyond uniqueness: `artifact.rs`
    /// serves these immutably, so a URL is the same bytes forever.
    pub fn artifact_path(&self, stem: &str, extension: &str) -> PathBuf {
        let serial = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = self.root().join(ARTIFACT_DIR);
        // Best-effort: the write that follows reports its own failure, and a
        // second error message about the directory would say the same thing
        // twice in less useful words.
        let _ = std::fs::create_dir_all(&dir);
        dir.join(format!("{stem}-{serial}.{extension}"))
    }

    /// The directory everything this plan does happens under.
    ///
    /// **This is a path-level guarantee, not a sandbox.** It is enforced for
    /// every path a tool is given, which contains the tools that take paths
    /// entirely. It does *not* contain a shell: `bash` is handed this as its
    /// working directory, and a command that types an absolute path or `cd /`
    /// goes wherever it likes. That is a real hole and it is stated here rather
    /// than implied away, because a guarantee people believe in and that does
    /// not hold is worse than a limit they can see.
    ///
    /// **For a sealed plan the OS is the boundary instead**, and both halves of
    /// that sentence are now true: `bash` and `tmux` run inside the plan's
    /// namespaces, and so do the tools that take paths -- see
    /// [`crate::tools::inside`]. The path rule still runs, but it is no longer
    /// the only thing standing between a plan and the King's disk, which
    /// matters because a path rule cannot survive a symlink pointing out of the
    /// workspace and a mount namespace does not have to.
    ///
    /// For a `Shared` or `Isolated` plan this paragraph's first half is still
    /// the whole truth: the King chose to work on his own filesystem, and the
    /// only thing bounding a tool is the check above.
    pub fn root(&self) -> &Path {
        Path::new(&self.workspace.path)
    }

    /// True when this plan works in a worktree of its own.
    ///
    /// False means the user chose to work directly in the city, so the boundary
    /// below is the project itself and gives no isolation from his own
    /// checkout. That is a choice he made knowingly and the tools honour it --
    /// but it must be a *visible* weaker guarantee rather than an accident,
    /// which is why this is exposed rather than hidden.
    pub fn is_isolated(&self) -> bool {
        self.workspace.is_isolated()
    }

    /// Turns a path from a model into one a tool may actually use.
    ///
    /// Relative paths are taken as relative to the workspace; absolute paths
    /// are permitted only if they are already inside it.
    ///
    /// The check is done on a *lexically normalised* path, and `..` is resolved
    /// here rather than handed to the filesystem, so `a/../../etc/passwd` is
    /// rejected on its way in. Canonicalising instead would be stricter about
    /// symlinks but only works on paths that already exist -- which would make
    /// "create a new file" unexpressible, so the normalisation is lexical and
    /// the symlink caveat is real: a symlink already inside the workspace and
    /// pointing out of it is followed. Worktrees are cut by us and contain no
    /// such link unless something put one there.
    ///
    /// # The second name a sealed plan's workspace has
    ///
    /// A sealed plan's workspace is mounted twice inside its namespace: at its
    /// real host path, and again at [`crate::namespaces::mount::WORKSPACE_AT`]
    /// -- which is where its
    /// commands start and what its system prompt tells it to use. So the model
    /// says `/app/public/index.html`, and this function, which knows only the
    /// host path, used to refuse it *while naming a root the prompt has just
    /// assured the model is the same directory*. Every path-taking tool failed
    /// that way, and only for sealed plans: `bash` and `tmux` run **inside**
    /// the namespace, where `/app` genuinely exists, so they were fine and the
    /// asymmetry hid the bug.
    ///
    /// Translated **before** the boundary check rather than by widening it, so
    /// there is still exactly one root and one comparison. The order is
    /// load-bearing: normalising first means `/app/../etc/passwd` has become
    /// `/etc/passwd` before the alias is looked for, so it never matches and is
    /// refused exactly as it always was. `strip_prefix` is component-wise, so
    /// `/apple` is not `/app`.
    ///
    /// Only when the plan is actually sealed. For a plan on the King's own
    /// filesystem `/app` is an ordinary directory it has no business writing
    /// to, and rewriting the path there would turn this check into an escape
    /// hatch.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, Refusal> {
        let root = normalise(self.root());
        let candidate = Path::new(path);

        let joined = if candidate.is_absolute() {
            candidate.to_path_buf()
        } else {
            root.join(candidate)
        };

        let normalised = normalise(&joined);
        let resolved = self.through_the_alias(&normalised, &root);

        if !resolved.starts_with(&root) {
            return Err(Refusal::OutsideWorkspace {
                path: path.to_string(),
                root: root.display().to_string(),
                alias: self.workspace_alias().map(str::to_string),
            });
        }

        Ok(resolved)
    }

    /// The other name this plan's workspace answers to, if it has one.
    ///
    /// `None` for every plan but a sealed one -- see [`Sandbox::resolve`].
    fn workspace_alias(&self) -> Option<&'static str> {
        self.isolation
            .is_sealed()
            .then_some(crate::namespaces::mount::WORKSPACE_AT)
    }

    /// An already-normalised path with the alias spelled out as the real root.
    ///
    /// Left untouched when there is no alias, when the path is not under it, or
    /// when the workspace *is* the alias -- the last of which cannot happen
    /// today but would otherwise silently double the prefix.
    fn through_the_alias(&self, normalised: &Path, root: &Path) -> PathBuf {
        let Some(alias) = self.workspace_alias() else {
            return normalised.to_path_buf();
        };
        let alias = Path::new(alias);
        if root == alias {
            return normalised.to_path_buf();
        }
        match normalised.strip_prefix(alias) {
            Ok(inside) => root.join(inside),
            Err(_) => normalised.to_path_buf(),
        }
    }

    /// The other direction: a resolved path as the workspace sees it.
    ///
    /// For recording rather than for opening. A [`kingdom_core::ToolArtifact`]
    /// names a file relative to the workspace, so the record does not carry a
    /// fact about one machine and a viewer has something it can hand back
    /// through [`Sandbox::resolve`] -- which is what keeps the boundary in one
    /// place rather than two.
    ///
    /// `None` for a path outside the workspace, which the caller should read as
    /// "nothing to record" rather than as an error: the tool has already done
    /// its work, and a file with no serveable path is simply one the chamber
    /// cannot show.
    pub fn relative(&self, path: &Path) -> Option<String> {
        Some(
            normalise(path)
                .strip_prefix(normalise(self.root()))
                .ok()?
                .to_string_lossy()
                .into_owned(),
        )
    }
}

/// Collapses `.` and `..` without touching the filesystem.
///
/// Deliberately not [`std::fs::canonicalize`]: that requires the path to exist,
/// and a tool must be able to name a file it is about to create.
fn normalise(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            // Popping past the root leaves it empty, which then fails the
            // `starts_with` check above -- an escape attempt cannot normalise
            // its way into looking like the root itself.
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The environment a plan's child processes run under, beyond what this
/// server inherited.
///
/// # The city's shared services set nothing here
///
/// Deliberately, and this is where that decision is most visible. A plan finds
/// a shared resource at `localhost` on the resource's own port -- see
/// `services::address_for` -- so there is no variable to inject and nothing for
/// a command to read. Kingdom used to set `MONGODB_URI` and its kind from the
/// manifest; that was a second way to learn one address, and the two could
/// disagree.
///
/// # A Kingdom checking out Kingdom
///
/// Empty for an ordinary project: a plan working on somebody else's repository
/// gets the machine as it is, and imposing variables on it would be Kingdom
/// reaching into work that is none of its business.
///
/// It is *not* empty when the workspace is a Kingdom checkout, because that is
/// the one case where a child process is another Kingdom -- a rehearsal server
/// the plan starts to look at its own work -- and the two collide in ways only
/// this side can see:
///
/// - **`KINGDOM_HOME`.** Unset, `profile::home()` resolves to the King's real
///   `~/.kingdom`, so a rehearsal writes its throwaway plan records into the
///   King's own drawer. Pointed inside the workspace they arrive and depart
///   with it. This is the resource collision this product exists to surface,
///   happening inside the product.
/// - **`KINGDOM_MODEL`.** The child inherits whatever credential this server
///   has, so its picker opens on a *recommended* paid model and a plan testing
///   a button spends the King's quota to do it. `mock` is the honest default
///   for a rehearsal. A default rather than a restriction -- the picker still
///   offers everything, and a plan that genuinely needs a real model can
///   choose one or override this in the command it runs.
///
/// None of it is forced: these are applied to the child before it runs, so a
/// command that names its own value inline still wins.
///
/// # A review cannot reach GitHub
///
/// The other case that is not empty, and the one that is about the King's
/// standing rather than his resources. A plan reviewing a pull request is told
/// its findings are for him alone, and these make the accidental breach of
/// that fail rather than succeed -- see [`review_environment`].
pub fn child_environment(shop: &Sandbox) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if shop.permissions() == Permissions::Review {
        out.extend(review_environment(shop.root()));
    }
    if runs_a_kingdom(shop.root()) {
        out.extend(kingdom_environment(shop));
    }
    if let Some(dir) = shared_cargo_target(shop.root()) {
        out.push(("CARGO_TARGET_DIR".to_string(), dir.display().to_string()));
        if which("sccache") {
            out.push(("RUSTC_WRAPPER".to_string(), "sccache".to_string()));
        }
    }
    out
}

fn which(program: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(program).is_file()))
}

/// A cargo target directory of the plan's own, beside its siblings'.
///
/// It used to be one directory shared by every plan, and that was slower in
/// practice: cargo holds an exclusive lock on a target directory for a whole
/// build, so concurrent plans queued behind one another ("Blocking waiting for
/// file lock"), and each worktree's own crates never shared artifacts anyway
/// because their paths differ. Dependencies are shared instead through
/// `sccache` when it is installed, which takes no such lock.
///
/// Original rationale, still true for the location:
///
/// A plan works in a fresh worktree at `<project>/.kingdom/<plan-id>`, and a
/// fresh worktree has an empty `target/`, so without this every plan compiled
/// every dependency from scratch -- minutes of work, repeated per plan, and
/// gigabytes of duplicate artifacts. Dependencies are keyed by package and
/// features, not by path, so plans can share them; cargo's own lock on the
/// directory keeps two concurrent builds from corrupting it.
///
/// Kept apart from the project's own `target/` (under it, in `plans/`) so a
/// plan never contends with, or invalidates, the user's own build.
///
/// `None` outside a plan worktree, or when the workspace is not a Rust
/// project. An explicit `CARGO_TARGET_DIR` in a command still wins.
pub fn shared_cargo_target(root: &Path) -> Option<std::path::PathBuf> {
    if !root.join("Cargo.toml").is_file() {
        return None;
    }
    let parent = root.parent()?;
    if parent.file_name()? != ".kingdom" {
        return None;
    }
    let project = parent.parent()?;
    Some(project.join("target").join("plans").join(root.file_name()?))
}

/// Where a review's push-refusing git hook is written, relative to its
/// workspace. Under `.kingdom/`, so it is excluded from the repository and goes
/// with the worktree.
pub const REVIEW_HOOKS_DIR: &str = ".kingdom/review-hooks";

/// Where a review's `gh` looks for a login, and finds none.
const REVIEW_GH_DIR: &str = ".kingdom/gh-logged-out";

/// What a reviewing plan's commands run under, so nothing they do speaks to
/// GitHub on the King's behalf.
///
/// Three locks, because each alone has a known way round it, measured rather
/// than assumed:
///
/// - **`pushInsteadOf`** rewrites every push URL to one that does not exist, so
///   `git push origin` fails at once. It does not cover a remote with an
///   explicit `pushurl`, nor a push straight to a URL.
/// - **`core.hooksPath`** points at a `pre-push` hook that refuses, which
///   covers both of those. [`write_review_hooks`] writes it. It does not cover
///   `--no-verify`, which the first lock does.
/// - **`gh` logged out**: an empty config directory and no token, so `gh pr
///   review`, `gh pr comment` and `gh pr merge` have no identity to act with.
///   The model needs nothing from `gh` -- the pull request's description is in
///   its first message.
///
/// Set through `GIT_CONFIG_COUNT` rather than written to the repository's
/// config, so the King's own repository and his own terminal are untouched.
///
/// **Not a sandbox**, in the same words `Sandbox::root` uses: a command could
/// still find a credential somewhere else and use it deliberately. What this
/// stops is the plausible accident -- a model that "helpfully" posts its
/// review, or pushes a fix to the author's branch.
fn review_environment(root: &Path) -> Vec<(String, String)> {
    let hooks = root.join(REVIEW_HOOKS_DIR).display().to_string();
    let gh = root.join(REVIEW_GH_DIR).display().to_string();
    vec![
        ("GIT_CONFIG_COUNT".to_string(), "2".to_string()),
        (
            "GIT_CONFIG_KEY_0".to_string(),
            "url.file:///kingdom-review-does-not-push/.pushInsteadOf".to_string(),
        ),
        ("GIT_CONFIG_VALUE_0".to_string(), String::new()),
        ("GIT_CONFIG_KEY_1".to_string(), "core.hooksPath".to_string()),
        ("GIT_CONFIG_VALUE_1".to_string(), hooks),
        ("GH_CONFIG_DIR".to_string(), gh),
        ("GH_TOKEN".to_string(), String::new()),
        ("GITHUB_TOKEN".to_string(), String::new()),
        ("GH_ENTERPRISE_TOKEN".to_string(), String::new()),
        ("GH_PROMPT_DISABLED".to_string(), "1".to_string()),
    ]
}

/// Writes the hook [`review_environment`] points git at.
///
/// Called by `api::begin_review` once a review's checkout is cut. Best-effort
/// in the sense that a failure is returned for the caller to report, not
/// swallowed: a review whose hook could not be written still has the other two
/// locks, but the King should know one is missing.
pub fn write_review_hooks(root: &Path) -> std::io::Result<()> {
    let dir = root.join(REVIEW_HOOKS_DIR);
    std::fs::create_dir_all(&dir)?;
    std::fs::create_dir_all(root.join(REVIEW_GH_DIR))?;
    let hook = dir.join("pre-push");
    std::fs::write(
        &hook,
        "#!/bin/sh\n\
         echo \"Kingdom: this checkout is a review of a pull request, and a review does not \
         push. Put the change you would make in your report instead.\" >&2\n\
         exit 1\n",
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))?;
    }
    Ok(())
}

/// The rehearsal-server half of [`child_environment`].
fn kingdom_environment(shop: &Sandbox) -> Vec<(String, String)> {
    vec![
        (
            crate::profile::HOME_VAR.to_string(),
            shop.root()
                .join(".kingdom")
                .join("profile")
                .display()
                .to_string(),
        ),
        ("FACTORY_MODEL".to_string(), "mock".to_string()),
        // An older checkout reads only the old names.
        (
            format!("{}HOME", crate::profile::LEGACY_PREFIX),
            shop.root()
                .join(".kingdom")
                .join("profile")
                .display()
                .to_string(),
        ),
        ("KINGDOM_MODEL".to_string(), "mock".to_string()),
    ]
}

/// Whether this workspace is a checkout of Kingdom itself.
///
/// Asked of a file only Kingdom has, rather than of the directory's name: a
/// worktree is named for a plan id, and a fork or a rename would answer wrongly
/// either way.
///
/// Public because two things need the same answer and must not disagree about
/// it: [`child_environment`], which points a rehearsal server at the mock, and
/// the system prompt, which tells the plan that has been done for it.
pub fn runs_a_kingdom(root: &Path) -> bool {
    root.join("crates")
        .join("kingdom-app")
        .join("Cargo.toml")
        .is_file()
}

/// One thing the model can do.
///
/// Stateless: every tool is a singleton and all per-call context arrives in the
/// [`Sandbox`]. That is what lets one instance serve every plan at once
/// without a tool ever holding a plan's path in a field, which is the mistake
/// that would make the boundary above a suggestion.
#[async_trait::async_trait]
pub trait Tool: Send + Sync {
    /// The name the model calls it by, and the name recorded on the tool call.
    fn name(&self) -> &'static str;

    /// What it does, written for a model.
    fn description(&self) -> String;

    /// JSON Schema for the arguments.
    fn input_schema(&self) -> Value;

    /// Runs the tool.
    ///
    /// Returns a [`ToolOutcome`] rather than a `Result` because both endings
    /// are results the model must be *told*: a refusal it never hears about is
    /// a call it makes again immediately. Errors that are not the model's
    /// business -- a poisoned lock, a vanished plan -- belong to the caller,
    /// not here.
    async fn run(&self, input: Value, shop: &Sandbox) -> ToolOutcome;

    /// How long this call will wait before it stops waiting, read from the
    /// arguments the model sent.
    ///
    /// The chamber puts this on the deed's line, so the King can tell a build
    /// that has forty seconds left from a browser call that ran out thirty
    /// seconds ago. `None` -- the default, and the answer for most tools -- is
    /// "this does not wait on anything", and the line simply shows how long it
    /// has been going.
    ///
    /// **It lives on the tool because the numbers do.** Every default here is a
    /// constant inside the tool that parses it, and the arguments are the
    /// model's own JSON. A table of these kept next to the view would be a
    /// second copy of the tool surface: wrong the first time anybody changed a
    /// default, and wrong silently, since a figure on a line looks equally
    /// confident either way.
    ///
    /// Answered from the arguments alone, never by starting anything. This is
    /// called while the call is being *recorded*, before [`Tool::run`].
    fn waits_for(&self, _input: &Value) -> Option<WaitBudget> {
        None
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn each_plan_of_a_rust_project_gets_its_own_target_dir() {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path();
        let ws = project.join(".kingdom").join("plan-1");
        std::fs::create_dir_all(&ws).unwrap();
        assert_eq!(super::shared_cargo_target(&ws), None, "not Rust");
        std::fs::write(ws.join("Cargo.toml"), "").unwrap();
        assert_eq!(
            super::shared_cargo_target(&ws),
            Some(project.join("target").join("plans").join("plan-1"))
        );
        std::fs::write(project.join("Cargo.toml"), "").unwrap();
        assert_eq!(super::shared_cargo_target(project), None, "not a plan");
        let env =
            super::child_environment(&Sandbox::new(Workspace::in_place(ws.display().to_string())));
        assert!(env.iter().any(|(k, _)| k == "CARGO_TARGET_DIR"));
    }

    use super::*;

    fn sandbox() -> Sandbox {
        Sandbox::new(Workspace::in_place("/dev/city"))
    }

    /// An ordinary project is handed the machine as it is.
    ///
    /// Kingdom imposing variables on a repository that is not its own would be
    /// reaching into work that is none of its business, and would be invisible
    /// to whoever later wondered why their build behaved differently here.
    #[test]
    fn a_project_that_is_not_kingdom_gets_no_environment_of_ours() {
        let dir = tempfile::tempdir().expect("a temporary workspace");
        let shop = Sandbox::new(Workspace::in_place(dir.path().display().to_string()));

        assert!(child_environment(&shop).is_empty());
    }

    /// A review's commands cannot push, measured by pushing.
    ///
    /// Three pushes, one per way round a single lock: through a remote's
    /// fetch URL (the `pushInsteadOf` catches it), through a remote with its
    /// own `pushurl` (the hook catches it) and straight to a path (the hook
    /// again). Each must leave the remote empty. A commit still works -- the
    /// court may need one to run a tool -- so the locks are on pushing alone.
    #[test]
    fn a_review_cannot_push_by_any_of_the_obvious_routes() {
        let dir = tempfile::tempdir().unwrap();
        let remote = dir.path().join("remote.git");
        let work = dir.path().join("work");
        let git = |cwd: &Path, args: &[&str], env: &[(String, String)]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(cwd)
                .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .env("GIT_AUTHOR_NAME", "K")
                .env("GIT_AUTHOR_EMAIL", "k@k")
                .env("GIT_COMMITTER_NAME", "K")
                .env("GIT_COMMITTER_EMAIL", "k@k")
                .output()
                .unwrap()
        };
        assert!(
            git(dir.path(), &["init", "-q", "--bare", "remote.git"], &[])
                .status
                .success()
        );
        assert!(git(dir.path(), &["init", "-q", "work"], &[])
            .status
            .success());
        let remote_url = remote.display().to_string();
        git(&work, &["remote", "add", "origin", &remote_url], &[]);
        git(&work, &["remote", "add", "pushy", &remote_url], &[]);
        git(
            &work,
            &["remote", "set-url", "--push", "pushy", &remote_url],
            &[],
        );

        let shop = Sandbox::new(Workspace::in_place(work.display().to_string()))
            .under(Permissions::Review);
        write_review_hooks(&work).unwrap();
        let env = child_environment(&shop);

        assert!(
            git(&work, &["commit", "-q", "--allow-empty", "-m", "x"], &env)
                .status
                .success(),
            "committing is not what is being stopped"
        );
        for push in [
            vec!["push", "origin", "HEAD:refs/heads/a"],
            vec!["push", "pushy", "HEAD:refs/heads/b"],
            vec!["push", &remote_url, "HEAD:refs/heads/c"],
        ] {
            assert!(!git(&work, &push, &env).status.success(), "{push:?} pushed");
        }
        let listed = git(&work, &["ls-remote", "origin"], &[]);
        assert!(listed.stdout.is_empty(), "the remote received something");

        // And `gh` has no identity to speak with.
        let token = env
            .iter()
            .find(|(k, _)| k == "GH_TOKEN")
            .map(|(_, v)| v.as_str());
        assert_eq!(token, Some(""));
        assert!(env
            .iter()
            .any(|(k, v)| k == "GH_CONFIG_DIR" && v.starts_with(&*work.to_string_lossy())));

        // A plan that is not a review is left exactly as it was.
        let ordinary =
            Sandbox::new(Workspace::in_place(work.display().to_string())).under(Permissions::Full);
        assert!(child_environment(&ordinary).is_empty());
    }

    /// A Kingdom checkout gets both, and `KINGDOM_HOME` lands *inside* the
    /// workspace.
    ///
    /// That last part is the point of the variable rather than a detail: left
    /// unset the child resolves the King's real `~/.kingdom` and a rehearsal
    /// writes throwaway plan records into his own drawer. A value outside the
    /// workspace would be the same fault with extra steps.
    #[test]
    fn a_kingdom_checkout_is_pointed_at_the_mock_and_its_own_profile() {
        let dir = tempfile::tempdir().expect("a temporary workspace");
        let crates = dir.path().join("crates").join("kingdom-app");
        std::fs::create_dir_all(&crates).expect("the marker's directory");
        std::fs::write(crates.join("Cargo.toml"), "[package]\n").expect("the marker");

        let shop = Sandbox::new(Workspace::in_place(dir.path().display().to_string()));
        let environment = child_environment(&shop);

        let home = environment
            .iter()
            .find(|(key, _)| key == crate::profile::HOME_VAR)
            .map(|(_, value)| value.clone())
            .expect("a rehearsal keeps its own records");
        assert!(
            Path::new(&home).starts_with(dir.path()),
            "{home} is not inside the workspace"
        );

        assert!(
            environment
                .iter()
                .any(|(key, value)| key == "FACTORY_MODEL" && value == "mock"),
            "a rehearsal must not open on a model that costs the King money"
        );
    }

    /// The invariant the whole tool surface rests on. It is tested here, at the
    /// seam, because this is the only place it is enforced -- every tool gets it
    /// by construction, and a tool that could opt out would make it worthless.
    ///
    /// Traversal is the case worth pinning: `..` inside an otherwise innocent
    /// relative path is what an escape actually looks like, and resolving it
    /// lexically here is what stops the filesystem resolving it later.
    #[test]
    fn a_path_that_leaves_the_workspace_is_refused() {
        let shop = sandbox();

        for escape in [
            "../secrets",
            "src/../../secrets",
            "/etc/passwd",
            "src/./../../..",
        ] {
            assert!(
                matches!(shop.resolve(escape), Err(Refusal::OutsideWorkspace { .. })),
                "{escape:?} leaves the workspace and must be refused"
            );
        }
    }

    /// The other half: the boundary must not be so eager that ordinary work is
    /// impossible. A relative path is workspace-relative, an absolute path
    /// already inside is fine, and a `..` that stays within bounds is a legal
    /// way to name a sibling.
    #[test]
    fn ordinary_paths_resolve_inside_the_workspace() {
        let shop = sandbox();

        assert_eq!(
            shop.resolve("src/main.rs").unwrap(),
            PathBuf::from("/dev/city/src/main.rs")
        );
        assert_eq!(
            shop.resolve("/dev/city/src/main.rs").unwrap(),
            PathBuf::from("/dev/city/src/main.rs")
        );
        assert_eq!(
            shop.resolve("src/../tests/it.rs").unwrap(),
            PathBuf::from("/dev/city/tests/it.rs"),
            "`..` that stays inside is ordinary, not an escape"
        );
    }

    /// A sibling directory sharing the workspace's name as a prefix is *not*
    /// inside it. Path prefix checks done on strings get this wrong, and the
    /// failure is silent: `/dev/city-old` would be writable by a plan that
    /// believes it is confined to `/dev/city`.
    #[test]
    fn a_sibling_with_a_shared_prefix_is_not_inside() {
        assert!(matches!(
            sandbox().resolve("/dev/city-old/secrets"),
            Err(Refusal::OutsideWorkspace { .. })
        ));
    }

    /// A sealed sandbox, which is the only kind whose workspace has two names.
    fn sealed() -> Sandbox {
        sandbox().walled_off_by(kingdom_core::Isolation::Sealed)
    }

    /// A sealed plan may name its own work at `/app`, which is what it was told
    /// to do.
    ///
    /// The exact call from the report this fixes: `read_file` on
    /// `/app/public/index.html` came back "outside this plan's workspace",
    /// naming a root the system prompt had just told the model was the *same
    /// directory*. Every tool that takes a path failed the same way, because
    /// they all resolve through here.
    #[test]
    fn a_sealed_plan_may_name_its_work_at_the_alias() {
        let shop = sealed();

        assert_eq!(
            shop.resolve("/app/public/index.html").unwrap(),
            PathBuf::from("/dev/city/public/index.html")
        );
        assert_eq!(
            shop.resolve("/app").unwrap(),
            PathBuf::from("/dev/city"),
            "the alias alone is the workspace root"
        );
        // And the real path still works, because inside the namespace both are
        // genuinely there. A model that used one spelling in round three and
        // the other in round four must not be told it has moved.
        assert_eq!(
            shop.resolve("/dev/city/public/index.html").unwrap(),
            PathBuf::from("/dev/city/public/index.html")
        );
    }

    /// The alias must not become a way round the check it sits in front of.
    ///
    /// This is the case the ordering exists for: `resolve` normalises `..`
    /// away *before* looking for the alias, so `/app/../etc/passwd` is already
    /// `/etc/passwd` by then and matches nothing. Were the two swapped, the
    /// alias would rewrite it to the workspace root and hand back an escape.
    #[test]
    fn the_alias_is_not_a_way_out_of_the_workspace() {
        let shop = sealed();

        for escape in [
            "/app/../etc/passwd",
            "/app/../../etc/passwd",
            "/app/public/../../secrets",
            // Not the alias at all: `strip_prefix` is component-wise, so a
            // directory that merely starts with the same letters is outside.
            "/apple/secrets",
            "/application",
            // And the ordinary refusals are untouched.
            "/etc/passwd",
            "../secrets",
        ] {
            assert!(
                matches!(shop.resolve(escape), Err(Refusal::OutsideWorkspace { .. })),
                "{escape:?} leaves the workspace and must be refused even for a \
                 sealed plan"
            );
        }
    }

    /// The alias exists only where it is true.
    ///
    /// For a plan on the King's own filesystem `/app` is an ordinary directory
    /// -- quite possibly somebody's project -- and translating it would turn
    /// this check into an escape hatch rather than a boundary.
    #[test]
    fn a_plan_that_is_not_sealed_has_no_alias() {
        for isolation in [
            kingdom_core::Isolation::Shared,
            kingdom_core::Isolation::Isolated,
        ] {
            let shop = sandbox().walled_off_by(isolation);
            assert!(
                matches!(
                    shop.resolve("/app/public/index.html"),
                    Err(Refusal::OutsideWorkspace { .. })
                ),
                "{isolation:?} has no filesystem of its own, so /app is somebody \
                 else's directory"
            );
        }

        // The default, for every caller that never says: `artifact.rs`, the
        // directory listing and the diff route all build a sandbox this way.
        assert!(matches!(
            sandbox().resolve("/app/public/index.html"),
            Err(Refusal::OutsideWorkspace { .. })
        ));
    }

    /// A refusal names the path the model is actually using.
    ///
    /// A sealed plan is told by its prompt that its work is at `/app`. A
    /// refusal that answered with only the long host path would be telling it
    /// to use a directory it has been assured is the same one -- which reads as
    /// a contradiction rather than a correction, and earns a retry of the very
    /// same call.
    #[test]
    fn a_sealed_plans_refusal_names_the_path_it_was_given() {
        let refused = sealed()
            .resolve("/etc/passwd")
            .expect_err("/etc/passwd is outside any workspace")
            .to_string();

        assert!(
            refused.contains("/app"),
            "a sealed plan must be told where it may go in the words it was \
             given: {refused}"
        );
        assert!(
            refused.contains("/dev/city"),
            "and the real path too, since both work: {refused}"
        );

        // A plan with no alias is told exactly what it always was -- no mention
        // of a directory that means nothing to it.
        let ordinary = sandbox()
            .resolve("/etc/passwd")
            .expect_err("still outside")
            .to_string();
        assert!(
            !ordinary.contains("/app"),
            "a plan on the King's own filesystem has no second name: {ordinary}"
        );
    }

    /// The round trip a recorded artifact depends on: what `relative` names,
    /// `resolve` must find again.
    ///
    /// These are the two ends of one path -- a tool writes a file and records
    /// where it put it, and later the artifact route is handed that record and
    /// has to open the same file. If they ever disagree the symptom is a
    /// picture that 403s in a chamber, with nothing in either function looking
    /// wrong on its own.
    #[test]
    fn what_the_workspace_names_it_can_find_again() {
        let shop = sandbox();
        let written = shop.resolve("shots/a.png").unwrap();

        let recorded = shop.relative(&written).expect("a path inside is nameable");
        assert_eq!(recorded, "shots/a.png", "records must not carry the root");
        assert_eq!(
            shop.resolve(&recorded).unwrap(),
            written,
            "a recorded path must resolve back to the file it named"
        );

        assert!(
            shop.relative(Path::new("/dev/elsewhere/a.png")).is_none(),
            "a file outside the workspace has no name this plan can serve"
        );

        // The same round trip starting from the *alias*, which is the spelling
        // a sealed plan's model is told to use. `resolve` hands back host paths
        // whichever name it was given, so the record is identical and the
        // artifact route -- which knows nothing of namespaces -- still finds
        // the file. Had the alias leaked into what is recorded, every picture a
        // sealed plan took would 403 in the chamber.
        let sealed = sealed();
        let through_the_alias = sealed.resolve("/app/shots/a.png").unwrap();
        assert_eq!(through_the_alias, written, "both names, one file");
        assert_eq!(
            sealed.relative(&through_the_alias).as_deref(),
            Some("shots/a.png"),
            "a record must carry neither root"
        );
    }

    /// Where a picture is put, and why it is put there.
    ///
    /// The regression this pins is the one the whole change exists for: these
    /// files used to land at the workspace *root*, where git reported them as
    /// untracked and the court dutifully deleted them mid-plan. Under
    /// `.kingdom/` they are already excluded (see
    /// `worktree::exclude_worktree_dir`), so there is nothing to tidy and
    /// nothing for `git add -A` to sweep into the user's history.
    ///
    /// The round trip is asserted here too, rather than trusted: what
    /// `artifact_path` writes must be nameable by [`Sandbox::relative`] and
    /// openable again by [`Sandbox::resolve`], because that is the chain
    /// `artifact.rs` serves a chamber's `<img>` through.
    #[test]
    fn a_picture_is_put_where_git_will_not_see_it() {
        let dir = tempfile::tempdir().expect("a temporary workspace");
        let shop = Sandbox::new(Workspace::in_place(dir.path().display().to_string()));

        let path = shop.artifact_path("browser-screenshot", "png");

        assert_eq!(
            path.parent(),
            Some(dir.path().join(ARTIFACT_DIR).as_path()),
            "a picture at the workspace root is one the court will delete: {}",
            path.display()
        );
        assert!(
            path.parent().is_some_and(Path::is_dir),
            "the directory must exist, or the write that follows fails"
        );
        assert!(path.extension().is_some_and(|e| e == "png"));

        // Two captures in the same instant are still two files. The serial is
        // also what lets `artifact.rs` serve these immutably.
        assert_ne!(
            shop.artifact_path("browser-screenshot", "png"),
            shop.artifact_path("browser-screenshot", "png"),
            "one name for two pictures loses one of them"
        );

        let recorded = shop.relative(&path).expect("a path inside is nameable");
        assert!(
            recorded.starts_with(ARTIFACT_DIR),
            "the record is what the chamber asks for: {recorded}"
        );
        assert_eq!(
            shop.resolve(&recorded).unwrap(),
            path,
            "a recorded artifact must resolve back to the file it named"
        );
    }

    /// A plan's pictures go when the plan does, and not one moment sooner.
    ///
    /// The King's rule, stated as a test because the two halves are easy to get
    /// individually right and jointly wrong: `finish_plan` calls this only for
    /// a `Settled` ending, and this removes only the artifacts -- the project
    /// it is standing in is the user's own folder when the plan works in place.
    #[test]
    fn ending_a_plan_clears_its_pictures_and_nothing_else() {
        let dir = tempfile::tempdir().expect("a temporary workspace");
        let workspace = Workspace::in_place(dir.path().display().to_string());
        let shop = Sandbox::new(workspace.clone());

        let picture = shop.artifact_path("browser-screenshot", "png");
        std::fs::write(&picture, b"not really a png").unwrap();
        let theirs = dir.path().join("src.rs");
        std::fs::write(&theirs, b"fn main() {}").unwrap();

        discard_artifacts(&workspace);

        assert!(!picture.exists(), "a settled plan's pictures are cleared");
        assert!(
            !dir.path().join(ARTIFACT_DIR).exists(),
            "and so is the directory that held them"
        );
        assert!(
            theirs.exists(),
            "the user's own files are not this function's business"
        );

        // A plan that never took a picture, and a worktree already removed, are
        // the ordinary cases -- not failures to report.
        discard_artifacts(&workspace);
        discard_artifacts(&Workspace::in_place("/dev/gone-with-the-worktree"));
    }

    /// The invariant subagents rest on, and the level that was added beside it.
    ///
    /// Subagents run in parallel inside their parent's worktree, which is only
    /// safe because they cannot write. That is enforced here, at the seam, and
    /// nowhere else -- so this is where it is worth pinning, beside the path
    /// check it sits next to for the same reason.
    ///
    /// The refusal matters as much as the absence: a model under read-only
    /// permissions was never shown `bash`, but models invent tool names, and
    /// one that invents this one must not be handed it.
    #[tokio::test]
    async fn a_survey_cannot_reach_the_tools_that_touch_the_world() {
        let surveying = sandbox().under(Permissions::ReadOnly);

        for forbidden in [
            "bash",
            "patch",
            "tmux_run",
            "browser_navigate",
            "spawn_agents",
        ] {
            assert!(
                !all(Permissions::ReadOnly)
                    .iter()
                    .any(|t| t.name() == forbidden),
                "{forbidden} must not be offered to a survey"
            );
            assert!(
                matches!(
                    invoke(forbidden, serde_json::json!({}), &surveying).await,
                    ToolOutcome::Refused { .. }
                ),
                "{forbidden} must be refused even when a survey asks for it by name"
            );
        }

        // The other half: a survey is not crippled. It exists to read and
        // report, and it must still be able to.
        for allowed in ["think", "read_file", "search"] {
            assert!(
                all(Permissions::ReadOnly)
                    .iter()
                    .any(|t| t.name() == allowed),
                "{allowed} is how a survey does its job"
            );
        }
    }

    /// A review may run the pull request and look at it, writes only its
    /// report, and holds no door to more authority.
    #[tokio::test]
    async fn a_review_runs_and_browses_but_cannot_edit_or_propose() {
        let reviewing = sandbox().under(Permissions::Review);
        let names: Vec<&str> = all(Permissions::Review).iter().map(|t| t.name()).collect();

        for needed in ["bash", "tmux_run", "browser_test", "submit_review", "patch"] {
            assert!(
                names.contains(&needed),
                "{needed} is how a review does its job"
            );
        }
        for forbidden in ["propose_plan", "spawn_agents"] {
            assert!(
                !names.contains(&forbidden),
                "{forbidden} must not be offered to a review"
            );
            assert!(
                matches!(
                    invoke(forbidden, serde_json::json!({}), &reviewing).await,
                    ToolOutcome::Refused { reason } if reason.contains("reviewing a pull request")
                ),
                "{forbidden} must be refused by name, in words a reviewer can act on"
            );
        }

        // The `patch` it holds is the scoped one: anything but the report is
        // refused, with the exit named.
        let dir = tempfile::tempdir().unwrap();
        let shop = Sandbox::new(Workspace::in_place(dir.path().display().to_string()))
            .under(Permissions::Review);
        let edit = invoke(
            "patch",
            serde_json::json!({
                "path": "src/lib.rs",
                "patches": [{ "operation": "overwrite", "newText": "x" }]
            }),
            &shop,
        )
        .await;
        assert!(
            matches!(&edit, ToolOutcome::Refused { reason } if reason.contains("submit_review")),
            "{edit:?}"
        );
        assert!(!dir.path().join("src/lib.rs").exists());

        // And no other level can hand findings back.
        for other in [
            Permissions::ReadOnly,
            Permissions::Browse,
            Permissions::Propose,
            Permissions::Full,
        ] {
            assert!(
                !all(other).iter().any(|t| t.name() == "submit_review"),
                "{other:?}"
            );
        }
    }

    /// What a subagent is actually born as: reads, plus a browser, and nothing
    /// that can change anything.
    ///
    /// This is the level every errand runs under -- see `SUBAGENT_PERMISSIONS`
    /// -- so it carries the invariant the read-only test above carries: several
    /// errands share one worktree, and that is only safe while none of them can
    /// write. A browser does not write, which is the whole argument for
    /// widening; `bash` does, which is why it stays out even though the browser
    /// went in.
    ///
    /// The refusal is tested as well as the absence, for the reason the
    /// neighbouring tests give: the list a model is shown and the list it may
    /// run must not disagree.
    #[tokio::test]
    async fn a_browsing_subagent_may_drive_a_page_and_change_nothing() {
        let verifying = sandbox().under(Permissions::Browse);

        for forbidden in [
            "bash",
            "patch",
            "tmux_run",
            "tmux",
            "spawn_agents",
            "propose_plan",
            "ask_user_question",
        ] {
            assert!(
                !all(Permissions::Browse)
                    .iter()
                    .any(|t| t.name() == forbidden),
                "{forbidden} must not be offered to a browsing subagent"
            );
            assert!(
                matches!(
                    invoke(forbidden, serde_json::json!({}), &verifying).await,
                    ToolOutcome::Refused { .. }
                ),
                "{forbidden} must be refused even when a subagent asks for it by name"
            );
        }

        // The point of the level. Without these it is an ordinary survey, and
        // an errand sent to check a page would have to reason about it from the
        // source.
        for allowed in [
            "think",
            "read_file",
            "search",
            "read_image",
            "browser_navigate",
            "browser_click",
            "browser_eval",
            "browser_take_screenshot",
            "browser_recent_console_logs",
            "browser_profile",
        ] {
            assert!(
                all(Permissions::Browse).iter().any(|t| t.name() == allowed),
                "{allowed} is how a browsing subagent does its job"
            );
        }
    }

    /// The Propose level: what a plan drawing one up may and may not do.
    ///
    /// The load-bearing claim moved when `patch` did. It used to be that
    /// `patch` was absent entirely, so its mere presence was the alarm. Now it
    /// is present and *scoped*, and the thing that must not leak is the
    /// scope: a proposing plan may write its own draft and nothing else.
    ///
    /// So this pins the boundary where it actually lives -- by calling the tool
    /// and checking the project is unchanged -- rather than by the tool's name.
    /// A scope that silently widened would put every prompt back to editing
    /// files before the user has seen a plan, and nothing else in the system
    /// would notice.
    ///
    /// The refusal is tested as well as the absence for the same reason as
    /// above: the list a model is *shown* and the list it may *run* must not
    /// disagree, and a model that invents `spawn_agents` must not be handed it.
    #[tokio::test]
    async fn proposing_may_look_and_run_but_not_change_the_project() {
        let proposing = sandbox().under(Permissions::Propose);

        for forbidden in ["spawn_agents"] {
            assert!(
                !all(Permissions::Propose)
                    .iter()
                    .any(|t| t.name() == forbidden),
                "{forbidden} must not be offered while drawing up a plan"
            );
            assert!(
                matches!(
                    invoke(forbidden, serde_json::json!({}), &proposing).await,
                    ToolOutcome::Refused { .. }
                ),
                "{forbidden} must be refused even when a proposing plan asks by name"
            );
        }

        // `patch` *is* offered now, because the model needs somewhere to write
        // the plan down -- see the note on `all`. What must still hold is that
        // it cannot reach the project.
        assert!(
            all(Permissions::Propose)
                .iter()
                .any(|t| t.name() == "patch"),
            "a proposing plan drafts with `patch`; without it there is nowhere \
             to put the plan and it never stops investigating"
        );

        let root = tempfile::tempdir().unwrap();
        let writing = Sandbox::new(Workspace::in_place(root.path().to_str().unwrap()))
            .under(Permissions::Propose);
        std::fs::write(root.path().join("main.rs"), "fn main() {}\n").unwrap();

        let refused = invoke(
            "patch",
            serde_json::json!({
                "path": "main.rs",
                "patches": [{"operation": "overwrite", "newText": "owned\n"}]
            }),
            &writing,
        )
        .await;

        assert!(
            matches!(refused, ToolOutcome::Refused { .. }),
            "a proposing plan must not edit the project: {refused:?}"
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("main.rs")).unwrap(),
            "fn main() {}\n",
            "the file must be untouched"
        );

        // Proposing is meant to be a *strong* explorer: it can run the failing
        // test it is proposing to fix, and look at the app it is changing.
        for allowed in [
            "think",
            "read_file",
            "search",
            "bash",
            "browser_test",
            "propose_plan",
        ] {
            assert!(
                all(Permissions::Propose)
                    .iter()
                    .any(|t| t.name() == allowed),
                "{allowed} is how a proposing plan does its job"
            );
        }

        // `propose_plan` is the one tool that belongs to this level *alone*: a
        // plan already working has nothing left to be granted, and a subagent
        // reports to the plan that sent it rather than to the user.
        for other in [Permissions::ReadOnly, Permissions::Full] {
            assert!(
                !all(other).iter().any(|t| t.name() == "propose_plan"),
                "only a proposing plan puts work to the user"
            );
        }
    }

    /// The distinction the deed line's whole rendering rests on, checked at the
    /// two tools that sit on opposite sides of it.
    ///
    /// `bash` reaching `wait_seconds` is the design working -- the command runs
    /// on and a handle comes back -- while `browser_click` reaching its timeout
    /// has failed outright. The chamber colours one and not the other, so an
    /// inverted variant here would either cry alarm over every cold build or go
    /// quiet on the calls actually going wrong. Neither looks broken on screen,
    /// which is why it is pinned rather than left to reading.
    #[test]
    fn a_shell_asks_for_patience_and_a_browser_sets_a_deadline() {
        let shop = sandbox();
        // Browser tools are a subagent's alone; `bash` is checked under Full.
        let browsing = sandbox().under(Permissions::Browse);

        assert_eq!(
            waits_for("bash", &serde_json::json!({ "cmd": "cargo build" }), &shop),
            Some(WaitBudget::Patience { seconds: 30 }),
            "nothing is killed when a shell's wait elapses, so it is never a deadline"
        );
        assert_eq!(
            waits_for(
                "browser_click",
                &serde_json::json!({ "selector": ".btn" }),
                &browsing
            ),
            Some(WaitBudget::Deadline { seconds: 30 }),
            "a browser call that runs out of time has failed, and nothing is left running"
        );
    }

    /// The model's own figure wins where it gave one, and each tool's own
    /// default stands in where it did not.
    ///
    /// The defaults differ per tool and per *operation* -- 15s to act on a page
    /// that is there, 30s to wait for one to arrive -- and the point of asking
    /// the tool rather than a table is that these stay true when somebody edits
    /// them. This is the test that fails when the two copies drift.
    #[test]
    fn a_wait_is_the_models_own_where_it_gave_one_and_the_tools_default_otherwise() {
        let shop = sandbox();
        // Browser tools are a subagent's alone; `bash` is checked under Full.
        let browsing = sandbox().under(Permissions::Browse);

        assert_eq!(
            waits_for(
                "bash",
                &serde_json::json!({ "cmd": "sleep 100", "wait_seconds": 0 }),
                &shop
            ),
            Some(WaitBudget::Patience { seconds: 0 }),
            "asking not to wait at all is a wait of zero, not an absent budget"
        );
        assert_eq!(
            waits_for(
                "browser_navigate",
                &serde_json::json!({ "url": "http://localhost", "timeout": "2m" }),
                &browsing
            ),
            Some(WaitBudget::Deadline { seconds: 120 }),
            "a timeout is read in the tool's own vocabulary, so `2m` is two minutes"
        );
        assert_eq!(
            waits_for(
                "browser_navigate",
                &serde_json::json!({ "url": "http://localhost" }),
                &browsing
            ),
            Some(WaitBudget::Deadline { seconds: 15 }),
            "acting on a page that is already there gets the shorter default"
        );
        assert_eq!(
            waits_for(
                "browser_wait_for_selector",
                &serde_json::json!({ "selector": "#app" }),
                &browsing
            ),
            Some(WaitBudget::Deadline { seconds: 30 }),
            "waiting for a page to become something gets the longer one"
        );
    }

    /// A budget is a claim about waiting, so the tools that do not wait must not
    /// make one. Silence on the line means "this simply takes as long as it
    /// takes", and a figure there would have the King watching a countdown that
    /// governs nothing.
    #[test]
    fn a_tool_that_does_not_wait_says_nothing() {
        let shop = sandbox();

        assert_eq!(
            waits_for(
                "read_file",
                &serde_json::json!({ "path": "src/lib.rs" }),
                &shop
            ),
            None
        );
        assert_eq!(
            waits_for(
                "bash",
                &serde_json::json!({ "op": "peek", "handle": "b-1" }),
                &shop
            ),
            None,
            "a peek answers from what is already known and returns at once"
        );
        assert_eq!(
            waits_for(
                "tmux_run",
                &serde_json::json!({ "cmd": "npm run dev" }),
                &shop
            ),
            None,
            "without `readiness` a tmux window is opened and not waited on"
        );
        assert_eq!(
            waits_for(
                "tmux_run",
                &serde_json::json!({
                    "cmd": "npm run dev",
                    "readiness": { "text": "listening on", "timeout_seconds": 45 }
                }),
                &shop
            ),
            Some(WaitBudget::Patience { seconds: 45 }),
            "and with it, the command still outlives the watching -- so, patience"
        );

        // Not a tool at all: about to be refused, and it never waits.
        assert_eq!(waits_for("nonesuch", &serde_json::json!({}), &shop), None);
    }
}
