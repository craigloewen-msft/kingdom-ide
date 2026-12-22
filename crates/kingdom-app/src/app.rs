//! The application shell and root component.

use crate::api::{get_kingdom, open_kingdom};
use crate::components::factory::{
    AndonPage, Floor, IntakePage, IntakeSourcesPage, LedgerPage, LinesPage, MetricsPage, OrderPage,
    PlantPage, QcInbox, QueuePage, Shell,
};
use crate::components::{Conversation, PullRequestsView, SharedResourcesView};
use kingdom_core::{
    Attention, CityId, Isolation, Kingdom, ModelChoice, Plan, ProjectFilter, WorkspaceMode,
};
use leptos::prelude::*;
use leptos_meta::{provide_meta_context, MetaTags, Stylesheet, Title};
use leptos_router::components::{ParentRoute, Redirect, Route, Router, Routes};
use leptos_router::path;

/// The HTML document shell wrapped around the app during SSR.
pub fn shell(options: LeptosOptions) -> impl IntoView {
    view! {
        <!DOCTYPE html>
        <html lang="en">
            <head>
                <meta charset="utf-8"/>
                <meta name="viewport" content="width=device-width, initial-scale=1"/>
                // Installable as a web app under its own name; see `tls.rs`.
                <link rel="manifest" href="/manifest.webmanifest"/>
                <link rel="icon" href="/icon.svg" type="image/svg+xml"/>
                <meta name="theme-color" content="#16181d"/>
                <AutoReload options=options.clone()/>
                <HydrationScripts options/>
                <MetaTags/>
            </head>
            <body>
                <App/>
            </body>
        </html>
    }
}

/// Width the changes rail beside a work order's logbook opens at.
///
/// Remembered here rather than in the logbook so a width that was dragged
/// survives moving between orders. See [`KingdomState::changes_width`].
pub const DEFAULT_CHANGES_WIDTH: f64 = 240.0;

/// Where the last-used model and effort are remembered between visits.
#[cfg(feature = "hydrate")]
const MODEL_KEY: &str = "kingdom.model";
#[cfg(feature = "hydrate")]
const EFFORT_KEY: &str = "kingdom.effort";
/// Where the last-used workspace mode is remembered. Two keys, because a mode
/// carrying a branch name has to store it and most modes have none.
#[cfg(feature = "hydrate")]
const WORKSPACE_KEY: &str = "kingdom.workspace";
#[cfg(feature = "hydrate")]
const BRANCH_KEY: &str = "kingdom.branch";
/// Where the last-used isolation is remembered.
///
/// Its own key rather than a field of the workspace's, because it is its own
/// axis -- see [`kingdom_core::Isolation`]. The key still reads `network`
/// because that is what is already in every King's browser storage, and the two
/// values it can hold are unchanged: renaming it would silently reset
/// everyone's remembered choice for no gain the King can see.
#[cfg(feature = "hydrate")]
const ISOLATION_KEY: &str = "kingdom.network";
/// Where the project the last work order was filed in is remembered, so the
/// next one targets it without being picked again.
#[cfg(feature = "hydrate")]
const TARGET_KEY: &str = "kingdom.target";

/// The remembered target project, if it is still a project of this folder.
#[cfg_attr(not(feature = "hydrate"), allow(dead_code))]
pub(crate) fn remembered_target(stored: Option<&str>, kingdom: &Kingdom) -> Option<CityId> {
    let id = CityId::new(stored.filter(|s| !s.is_empty())?);
    kingdom.city(&id).map(|c| c.id.clone())
}

/// Keeps the new-work target across visits: written whenever it changes,
/// restored once the folder's projects are known and nothing is chosen yet.
fn remember_target(state: KingdomState) {
    #[cfg(feature = "hydrate")]
    {
        Effect::new(move |_| {
            if let (Some(id), Some(storage)) = (state.selected.get(), local_storage()) {
                let _ = storage.set_item(TARGET_KEY, &id.to_string());
            }
        });
        Effect::new(move |_| {
            let restored = state.kingdom.with(|k| {
                let stored = local_storage().and_then(|s| s.get_item(TARGET_KEY).ok().flatten());
                remembered_target(stored.as_deref(), k)
            });
            if restored.is_some() && state.selected.get_untracked().is_none() {
                state.selected.set(restored);
            }
        });
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = state;
}

/// Shared UI state, provided via context so the three regions stay in sync
/// without threading props through every layer.
#[derive(Clone, Copy)]
pub struct KingdomState {
    /// The kingdom as last loaded from the server.
    pub kingdom: RwSignal<Kingdom>,
    /// The city the user has selected, if any. Used as the target for a new prompt.
    pub selected: RwSignal<Option<CityId>>,
    /// The project filter: empty shows every project.
    ///
    /// Kept in the URL as `?project=` and in the profile -- see
    /// `components::factory::shell`. While it is set it is also the target
    /// for new work, which is why setting it writes [`Self::selected`] too.
    pub project: RwSignal<ProjectFilter>,
    /// Current width of the changes rail beside a work order's logbook.
    pub changes_width: RwSignal<f64>,
    /// False shows only live plans; true also shows settled history.
    pub show_all_plans: RwSignal<bool>,
    /// Set while a folder scan is in flight.
    pub loading: RwSignal<bool>,
    /// Most recent error, shown in the chat dock.
    pub error: RwSignal<Option<String>>,
    /// What the next new plan will be drafted with. `None` until the user has
    /// chosen or a remembered choice has been restored, at which point the
    /// server's catalogue default applies.
    pub choice: RwSignal<Option<ModelChoice>>,
    /// How the next new plan will be isolated on disk.
    pub workspace: RwSignal<WorkspaceMode>,
    /// Whether the next plan gets a network of its own. A separate axis from
    /// `workspace`; see [`kingdom_core::Isolation`].
    pub isolation: RwSignal<Isolation>,
    /// Which folders the next sealed plan will be given.
    ///
    /// `None` until the isolation panel has seeded it from the machine's
    /// offers, which it does the first time the Files tab shows "its own".
    /// Carried to the server by `begin_plan` and recorded on the plan -- see
    /// [`kingdom_core::Plan::mounts`].
    ///
    /// # Why this is here rather than inside the panel
    ///
    /// The panel is unmounted every time it is closed, and a selection that
    /// died with it would reset each time the King glanced at the Network tab
    /// and came back. It also has to outlive the panel by one step: the Start
    /// button is in the composer, not in the picker, and it is Start that sends
    /// this.
    pub mounts: RwSignal<Option<Vec<kingdom_core::services::MountSpec>>>,
    /// Every work item in the factory, as the server last said.
    ///
    /// Its own signal rather than read from `kingdom.items`, because it is
    /// refreshed on a timer (`components::factory::items::watch_items`) and
    /// replacing the kingdom every two seconds would re-run everything that
    /// reads a plan.
    pub items: RwSignal<Vec<kingdom_core::WorkItem>>,
    /// Every intake request, refreshed with `items`.
    pub requests: RwSignal<Vec<kingdom_core::Request>>,
    /// Whether intake is switched on, refreshed with `items`.
    pub intake_on: RwSignal<bool>,
    /// What each plan wants of the King, as the server last said.
    ///
    /// A cache beside the kingdom rather than a field on `Plan`, and the reason
    /// is which channel carries it. A plan's own transcript answers this too --
    /// [`kingdom_core::Plan::wants_attention`] reads it -- but the transcript
    /// only arrives on the *chamber's* socket, so a browser sitting on the floor
    /// would never learn that a plan had stopped to ask something. The rail's
    /// socket carries the answer directly.
    ///
    /// Written by both sockets, so the two cannot disagree: the pulse writes
    /// what the server computed, and the chamber writes what it computes from
    /// the plan it was just handed. Read through
    /// [`KingdomState::attention_of`], which falls back to the plan itself for
    /// a plan neither socket has spoken about yet -- the opening fetch, most
    /// often, which is a plain HTTP response carrying no pulse at all.
    ///
    /// The value is an `Option` inside the map, and that is load-bearing rather
    /// than sloppy. "The server says this plan wants nothing" and "nothing has
    /// been said about this plan" have to stay different answers: a plan whose
    /// question was answered in another tab pulses `None`, and if that were
    /// stored as an *absent* entry the badge would fall back to a transcript
    /// fetched before the answer and go on showing a question nobody is asking.
    pub attention: RwSignal<std::collections::HashMap<kingdom_core::PlanId, Option<Attention>>>,
    /// When each plan last moved, as the server last said.
    ///
    /// Beside `attention` and for exactly the same reason: the rail draws this
    /// for *every* plan, and a plan whose chamber is shut is only ever spoken
    /// about by the rail's socket -- which carries a
    /// [`kingdom_core::PlanPulse`] and no transcript. A rail left to work the
    /// age out from the plans this browser holds would report the age of the
    /// opening fetch, forever, for every plan the King is not looking at.
    ///
    /// A plain [`kingdom_core::Timestamp`] rather than the double `Option` that
    /// one needs, because the two absences that had to stay distinct there are
    /// the same answer here: "the server says this plan has no stamped entries"
    /// and "nothing has been said about this plan" both fall through to the
    /// plan's own transcript, and a plan with no stamps has nothing there
    /// either. Read through [`KingdomState::activity_of`].
    pub last_activity:
        RwSignal<std::collections::HashMap<kingdom_core::PlanId, kingdom_core::Timestamp>>,
}

impl KingdomState {
    fn new() -> Self {
        Self {
            kingdom: RwSignal::new(Kingdom::unopened()),
            selected: RwSignal::new(None),
            project: RwSignal::new(ProjectFilter::all()),
            changes_width: RwSignal::new(DEFAULT_CHANGES_WIDTH),
            show_all_plans: RwSignal::new(false),
            loading: RwSignal::new(false),
            error: RwSignal::new(None),
            choice: RwSignal::new(None),
            workspace: RwSignal::new(WorkspaceMode::default()),
            isolation: RwSignal::new(Isolation::default()),
            mounts: RwSignal::new(None),
            items: RwSignal::new(Vec::new()),
            requests: RwSignal::new(Vec::new()),
            intake_on: RwSignal::new(true),
            attention: RwSignal::new(std::collections::HashMap::new()),
            last_activity: RwSignal::new(std::collections::HashMap::new()),
        }
    }

    /// What a plan wants of the King, however this browser came to know it.
    ///
    /// The cache first, because it is the only half a browser away from the
    /// chamber ever hears; the plan's own transcript second, so a kingdom just
    /// fetched over HTTP still badges correctly before any socket has spoken.
    ///
    /// Note the double `Option`: an entry holding `None` is the server saying
    /// this plan wants nothing, and it wins over the plan's own -- possibly
    /// stale -- transcript. Only a genuinely *missing* entry falls back.
    pub fn attention_of(&self, plan: &Plan) -> Option<Attention> {
        match self.attention.with(|known| known.get(&plan.id).copied()) {
            Some(said) => said,
            None => plan.wants_attention(),
        }
    }

    /// Records what the server says a plan wants, from either socket.
    pub fn note_attention(&self, plan: &kingdom_core::PlanId, needs: Option<Attention>) {
        // Written even when nothing is wanted -- see the field's docs. Cheap:
        // one entry per plan, and the rail is the only reader.
        self.attention.update(|known| {
            known.insert(plan.clone(), needs);
        });
    }

    /// When a plan last moved, as this browser has been told.
    ///
    /// By id rather than by plan, and `None` when no socket has spoken about it
    /// yet: the caller supplies the fallback. That is not a convenience -- the
    /// rail draws this line for every plan and would otherwise have to keep a
    /// whole [`Plan`], transcript and all, alive per row to ask the question.
    /// It reads [`kingdom_core::Plan::last_activity`] once, when the row is
    /// built, and falls back to that.
    ///
    /// The fallback matters only until a socket speaks, which is the opening
    /// HTTP fetch -- a plain response carrying no pulse at all.
    pub fn activity_of(&self, plan: &kingdom_core::PlanId) -> Option<kingdom_core::Timestamp> {
        self.last_activity.with(|known| known.get(plan).copied())
    }

    /// Records when a plan last moved, from either socket.
    ///
    /// Nothing is written for a plan the server reports no moment for: there is
    /// no fact to record, and an entry would only shadow the transcript's own
    /// answer with the same silence.
    pub fn note_activity(&self, plan: &kingdom_core::PlanId, at: Option<kingdom_core::Timestamp>) {
        let Some(at) = at else { return };
        self.last_activity.update(|known| {
            known.insert(plan.clone(), at);
        });
    }

    /// Records the user's choice and remembers it for next time.
    pub fn choose_model(&self, choice: ModelChoice) {
        store_choice(&choice);
        self.choice.set(Some(choice));
        self.save_preferences();
    }

    /// Keep a change saved from Lines in sync with the prompt bar and the
    /// browser's copy, so later preference saves cannot restore an old model.
    pub(crate) fn sync_model(&self, prefs: &crate::api::Preferences) {
        let effort = prefs
            .effort
            .as_deref()
            .and_then(kingdom_core::ModelEffort::from_wire);
        let choice = prefs.model.as_ref().map(|id| ModelChoice::new(id, effort));
        if let Some(c) = &choice {
            store_choice(c);
        } else {
            #[cfg(feature = "hydrate")]
            if let Some(storage) = local_storage() {
                let _ = storage.remove_item(MODEL_KEY);
                let _ = storage.remove_item(EFFORT_KEY);
            }
        }
        self.choice.set(choice);
    }

    /// Records how the next plan should be isolated, and remembers it.
    pub fn choose_workspace(&self, mode: WorkspaceMode) {
        store_workspace(&mode);
        self.workspace.set(mode);
    }

    /// Records whether the next plan gets a network of its own.
    pub fn choose_isolation(&self, mode: Isolation) {
        store_isolation(&mode);
        self.isolation.set(mode);
        self.save_preferences();
    }

    /// Sends the standing model and isolation to the King's profile, so the
    /// next browser or port he opens Kingdom on starts from them too.
    fn save_preferences(&self) {
        let choice = self.choice.get_untracked();
        let preferences = crate::api::Preferences {
            model: choice.as_ref().map(|c| c.model.clone()),
            effort: choice
                .as_ref()
                .and_then(|c| c.effort)
                .map(|e| e.wire_name().to_string()),
            isolation: Some(self.isolation.get_untracked()),
            project: Some(self.project_query()),
        };
        send_preferences(preferences);
    }

    /// Narrows every screen to the chosen projects, or widens it back to all.
    pub fn set_project(&self, project: ProjectFilter) {
        if let Some(p) = project.single() {
            self.selected.set(Some(p.clone()));
        }
        self.project.set(project);
    }

    // An empty string travels through form encoding as "not said".
    fn project_query(&self) -> String {
        let query = self.project.get_untracked().to_query();
        if query.is_empty() {
            ALL_PROJECTS.into()
        } else {
            query
        }
    }

    /// Records the current filter in the profile, so the next visit opens on it.
    pub fn remember_project(&self) {
        send_preferences(crate::api::Preferences {
            project: Some(self.project_query()),
            ..Default::default()
        });
    }
}

#[cfg(feature = "hydrate")]
fn local_storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

/// Restores the remembered choice inside an effect, so it runs only on the
/// client -- reading storage during rendering would make the server emit
/// different markup than hydration expects. Whatever comes back is still passed
/// through the server's catalogue before it is used, so a model withdrawn since
/// it was stored degrades rather than failing a prompt.
fn restore_choice(choice: RwSignal<Option<ModelChoice>>) {
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let Some(storage) = local_storage() else {
            return;
        };
        let Some(model) = storage
            .get_item(MODEL_KEY)
            .ok()
            .flatten()
            .filter(|m| !m.trim().is_empty())
        else {
            return;
        };
        let effort = storage
            .get_item(EFFORT_KEY)
            .ok()
            .flatten()
            .and_then(|e| kingdom_core::ModelEffort::from_wire(&e));
        choice.set(Some(ModelChoice::new(model, effort)));
    });

    #[cfg(not(feature = "hydrate"))]
    let _ = choice;
}

fn store_choice(choice: &ModelChoice) {
    #[cfg(feature = "hydrate")]
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(MODEL_KEY, &choice.model);
        match choice.effort {
            Some(effort) => {
                let _ = storage.set_item(EFFORT_KEY, effort.wire_name());
            }
            // "The model's own default" must be remembered as an absence, not
            // as the `none` level, which is a different request.
            //
            // This arm is reached only when the user presses `default` on the
            // effort row -- never from a change of model, which carries the
            // standing wish across untouched (`ModelChoice::with_model`). A
            // remembered level is therefore forgotten when he says so and at no
            // other time.
            None => {
                let _ = storage.remove_item(EFFORT_KEY);
            }
        }
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = choice;
}

/// Restores the remembered workspace mode, for the same reason and in the same
/// place as [`restore_choice`].
fn restore_workspace(mode: RwSignal<WorkspaceMode>) {
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let Some(storage) = local_storage() else {
            return;
        };
        let Some(stored) = storage.get_item(WORKSPACE_KEY).ok().flatten() else {
            return;
        };
        let restored = match stored.as_str() {
            "in-place" => WorkspaceMode::InPlace,
            "branch" => storage
                .get_item(BRANCH_KEY)
                .ok()
                .flatten()
                .filter(|b| !b.trim().is_empty())
                .map(WorkspaceMode::Branch)
                // A remembered branch that has since been deleted or renamed
                // degrades to a fresh worktree rather than failing the prompt,
                // exactly as a withdrawn model degrades to the default. The
                // fallback is deliberately the isolated one.
                .unwrap_or(WorkspaceMode::Fresh),
            _ => WorkspaceMode::Fresh,
        };
        mode.set(restored);
    });

    #[cfg(not(feature = "hydrate"))]
    let _ = mode;
}

/// Restores the remembered isolation, in the same place and for the same
/// reason as [`restore_workspace`].
fn restore_isolation(mode: RwSignal<Isolation>) {
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        let Some(storage) = local_storage() else {
            return;
        };
        let Some(stored) = storage.get_item(ISOLATION_KEY).ok().flatten() else {
            return;
        };
        // Anything unrecognised means shared. The default is deliberately the
        // *un*isolated one here, the opposite of the workspace's: every
        // isolated mode needs slirp4netns, and a machine that has since lost it
        // should open on the mode that always works rather than on one the
        // server would refuse.
        mode.set(match stored.as_str() {
            "isolated" => Isolation::Isolated,
            "sealed" => Isolation::Sealed,
            _ => Isolation::Shared,
        });
    });

    #[cfg(not(feature = "hydrate"))]
    let _ = mode;
}

/// How the preferences say "every project".
pub(crate) const ALL_PROJECTS: &str = "*";

fn send_preferences(preferences: crate::api::Preferences) {
    // One save in flight at a time, and only the newest waiting behind it:
    // two quick choices sent side by side can land out of order and leave
    // the older one saved.
    #[cfg(feature = "hydrate")]
    {
        use std::cell::RefCell;
        thread_local! {
            static SAVING: RefCell<(bool, Option<crate::api::Preferences>)> =
                const { RefCell::new((false, None)) };
        }
        let start = SAVING.with(|s| {
            let mut s = s.borrow_mut();
            s.1 = Some(preferences);
            !std::mem::replace(&mut s.0, true)
        });
        if start {
            leptos::task::spawn_local(async move {
                while let Some(next) = SAVING.with(|s| s.borrow_mut().1.take()) {
                    if let Err(e) = crate::api::save_preferences(next).await {
                        leptos::logging::warn!("could not remember your choices: {e}");
                    }
                }
                SAVING.with(|s| s.borrow_mut().0 = false);
            });
        }
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = preferences;
}

/// Restores the model and isolation from the King's profile, which outlives
/// any one browser's storage. Runs after the `localStorage` restores, so the
/// profile wins when it has something; when it has nothing yet, what this
/// browser remembered is sent up once so an existing choice carries over.
fn restore_preferences(state: KingdomState) {
    let choice = state.choice;
    let isolation = state.isolation;
    #[cfg(feature = "hydrate")]
    Effect::new(move |_| {
        leptos::task::spawn_local(async move {
            let Ok(stored) = crate::api::load_preferences().await else {
                return;
            };
            if stored.is_empty() {
                let local = choice.get_untracked();
                let has_local = local.is_some()
                    || local_storage()
                        .and_then(|s| s.get_item(ISOLATION_KEY).ok().flatten())
                        .is_some();
                if has_local {
                    send_preferences(crate::api::Preferences {
                        model: local.as_ref().map(|c| c.model.clone()),
                        effort: local
                            .as_ref()
                            .and_then(|c| c.effort)
                            .map(|e| e.wire_name().to_string()),
                        isolation: Some(isolation.get_untracked()),
                        project: None,
                    });
                }
                return;
            }
            state.sync_model(&stored);
            if let Some(mode) = stored.isolation {
                store_isolation(&mode);
                isolation.set(mode);
            }
            // Only when the URL has not already chosen: a deep link wins.
            if let Some(project) = stored
                .project
                .filter(|p| !p.is_empty() && p != ALL_PROJECTS)
            {
                if state.project.get_untracked().is_all() {
                    let mut filter = ProjectFilter::from_query(&project);
                    let known: Vec<CityId> = state
                        .kingdom
                        .with_untracked(|k| k.cities.iter().map(|c| c.id.clone()).collect());
                    if !known.is_empty() {
                        filter.retain_known(&known);
                    }
                    state.set_project(filter);
                }
            }
        });
    });

    #[cfg(not(feature = "hydrate"))]
    let _ = (choice, isolation, state);
}

fn store_isolation(mode: &Isolation) {
    #[cfg(feature = "hydrate")]
    if let Some(storage) = local_storage() {
        let _ = storage.set_item(
            ISOLATION_KEY,
            match mode {
                Isolation::Shared => "shared",
                Isolation::Isolated => "isolated",
                Isolation::Sealed => "sealed",
            },
        );
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = mode;
}

fn store_workspace(mode: &WorkspaceMode) {
    #[cfg(feature = "hydrate")]
    if let Some(storage) = local_storage() {
        match mode {
            WorkspaceMode::Fresh => {
                let _ = storage.set_item(WORKSPACE_KEY, "fresh");
                let _ = storage.remove_item(BRANCH_KEY);
            }
            WorkspaceMode::InPlace => {
                let _ = storage.set_item(WORKSPACE_KEY, "in-place");
                let _ = storage.remove_item(BRANCH_KEY);
            }
            WorkspaceMode::Branch(b) => {
                let _ = storage.set_item(WORKSPACE_KEY, "branch");
                let _ = storage.set_item(BRANCH_KEY, b);
            }
            // Never the King's standing choice: a review opens from the pull
            // requests screen, not from the decree bar, so there is nothing
            // to remember for the next decree.
            WorkspaceMode::PullRequest(_) | WorkspaceMode::PullRequestFix(_) => {}
        }
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = mode;
}

#[component]
pub fn App() -> impl IntoView {
    provide_meta_context();

    let state = KingdomState::new();
    provide_context(state);
    restore_choice(state.choice);
    restore_workspace(state.workspace);
    restore_isolation(state.isolation);
    restore_preferences(state);
    remember_target(state);

    // The factory-wide channel, opened once for the life of the app. It is
    // what lets a plan that has stopped to ask something say so while the user
    // is looking at another screen entirely.
    watch_kingdom(state);

    // Load any folder the server already has open, so a refresh does not send
    // the user back to the folder picker.
    let initial = Resource::new(|| (), |_| get_kingdom());
    Effect::new(move |_| {
        if let Some(Ok(k)) = initial.get() {
            if k.is_open() {
                state.kingdom.set(k);
            }
        }
    });

    view! {
        <Stylesheet id="leptos" href="/pkg/kingdom-ide.css"/>
        <Title text="Factory"/>

        <Show
            // `with`, not `get`: this is the app's outermost gate and re-runs on
            // every push, and `is_open` only asks whether the root is a
            // non-empty string.
            when=move || state.kingdom.with(|k| k.is_open())
            fallback=move || view! { <ChooseKingdom/> }
        >
            // The shell lives on the parent route so it never unmounts: moving
            // between screens is instant and the nav keeps its state.
            <Router>
                <Routes fallback=|| view! { <NoSuchPlace/> }>
                    <ParentRoute path=path!("") view=Shell>
                        <Route path=path!("") view=|| view! { <Redirect path="/floor"/> }/>
                        <Route path=path!("floor") view=Floor/>
                        <Route path=path!("order/:id") view=OrderPage/>
                        // The old address of a plan, kept so links and
                        // bookmarks from before the factory still resolve.
                        <Route path=path!("plan/:id") view=Conversation/>
                        <Route path=path!("pulls") view=PullRequestsView/>
                        <Route path=path!("plant") view=PlantPage/>
                        <Route path=path!("resources") view=SharedResourcesView/>
                        <Route path=path!("intake") view=IntakePage/>
                        <Route path=path!("intake/sources") view=IntakeSourcesPage/>
                        <Route path=path!("qc") view=QcInbox/>
                        <Route path=path!("andon") view=AndonPage/>
                        <Route path=path!("lines") view=LinesPage/>
                        <Route path=path!("metrics") view=MetricsPage/>
                        <Route path=path!("ledger") view=LedgerPage/>
                        <Route path=path!("queue") view=QueuePage/>
                    </ParentRoute>
                </Routes>
            </Router>
        </Show>
    }
}

/// A URL that matches nothing. Rare, but a blank screen would leave the user
/// with no way back.
#[component]
fn NoSuchPlace() -> impl IntoView {
    view! {
        <div class="empty-chamber">
            <p>"Nothing on the floor at this address."</p>
            <a class="back-link" href="/floor">"\u{2190} Back to the floor"</a>
        </div>
    }
}

/// The opening screen: choose which folder is your kingdom.
#[component]
fn ChooseKingdom() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (path, set_path) = signal(String::new());

    // Pre-fill with a likely dev folder so the user usually just presses enter.
    let suggested = Resource::new(|| (), |_| crate::api::suggest_root());
    Effect::new(move |_| {
        if let Some(Ok(s)) = suggested.get() {
            if path.get_untracked().is_empty() {
                set_path.set(s);
            }
        }
    });

    let claim = Action::new(move |p: &String| {
        let p = p.clone();
        async move {
            state.loading.set(true);
            state.error.set(None);
            match open_kingdom(p).await {
                Ok(k) => state.kingdom.set(k),
                Err(e) => state.error.set(Some(e.to_string())),
            }
            state.loading.set(false);
        }
    });

    let submit = move || claim.dispatch(path.get());

    // Raising a proving ground is the safe path, so it gets its own action
    // rather than being something the user must first read about and then type
    // a path to reach.
    let fixtures = Resource::new(|| (), |_| crate::api::list_fixtures());
    let enter = Action::new(move |fixture: &Option<String>| {
        let fixture = fixture.clone();
        async move {
            state.loading.set(true);
            state.error.set(None);
            match crate::api::enter_proving_grounds(fixture).await {
                Ok(k) => state.kingdom.set(k),
                Err(e) => state.error.set(Some(e.to_string())),
            }
            state.loading.set(false);
        }
    });

    view! {
        <div class="choose-kingdom">
            <div class="choose-inner">
                <div class="crown-mark">"\u{2699}"</div>
                <h1>"Factory"</h1>
                <p class="tagline">
                    "Name the folder that holds your projects. \
                     Each one becomes a project on the factory floor."
                </p>

                <div class="path-row">
                    <input
                        class="path-input"
                        r#type="text"
                        placeholder="/home/you/dev"
                        prop:value=move || path.get()
                        on:input=move |ev| set_path.set(event_target_value(&ev))
                        on:keydown=move |ev| {
                            if ev.key() == "Enter" { submit(); }
                        }
                    />
                    <button
                        class="claim-btn"
                        on:click=move |_| { submit(); }
                        disabled=move || state.loading.get()
                    >
                        {move || if state.loading.get() { "Scanning…" } else { "Open factory" }}
                    </button>
                </div>

                // The browser cannot hand a server a real filesystem path, so
                // the user types one. A native file dialog would need the app
                // to ship as a desktop shell.
                <p class="hint">"The server reads this path directly from disk."</p>

                <Show when=move || state.error.get().is_some()>
                    <p class="error">{move || state.error.get().unwrap_or_default()}</p>
                </Show>

                // Deliberately below the real-folder path but unmissable. The
                // screen otherwise demands a path to real work before showing
                // anything at all, which makes pointing the tool at real files
                // the default first act -- exactly what this should not be.
                <div class="proving-grounds">
                    <div class="pg-rule"><span>"or"</span></div>
                    <button
                        class="pg-btn"
                        on:click=move |_| { enter.dispatch(None); }
                        disabled=move || state.loading.get()
                    >
                        "Open a sample factory"
                    </button>
                    <p class="hint">
                        "A synthetic dev folder, generated on demand. Nothing real is \
                         touched, and the same sample comes out the same way every time."
                    </p>
                    <div class="pg-realms">
                        <Suspense>
                            {move || {
                                fixtures
                                    .get()
                                    .and_then(|r| r.ok())
                                    .map(|list| {
                                        list.into_iter()
                                            .skip(1)
                                            .map(|(name, blurb)| {
                                                let id = name.clone();
                                                view! {
                                                    <button
                                                        class="pg-realm"
                                                        title=blurb
                                                        disabled=move || state.loading.get()
                                                        on:click=move |_| {
                                                            enter.dispatch(Some(id.clone()));
                                                        }
                                                    >
                                                        {name}
                                                    </button>
                                                }
                                            })
                                            .collect_view()
                                    })
                            }}
                        </Suspense>
                    </div>
                </div>
            </div>
        </div>
    }
}

/// Keeps the rail in step with every plan in the kingdom, not just the one on
/// screen.
///
/// The counterpart to `conversation.rs::watch_plan`, and deliberately the same
/// shape: a socket owned by an effect, a fixed-delay reconnect with no backoff
/// ladder and no give-up, and a drop that cancels the retry. What differs is
/// what it carries -- a list of [`kingdom_core::PlanPulse`] rather than a plan
/// -- and why it exists at all: the chamber's socket structurally cannot report
/// a plan whose chamber is closed, and "which of my agents needs me?" is a
/// question about exactly those.
///
/// Mounted once, by [`App`], and never unmounted. Browser-only: under SSR there
/// is no socket, and the first render is served from server state.
fn watch_kingdom(state: KingdomState) {
    #[cfg(feature = "hydrate")]
    Effect::new(move |previous: Option<KingdomWatch>| KingdomWatch::open(state, previous));

    #[cfg(not(feature = "hydrate"))]
    let _ = state;
}

/// Applies one pulse: the badge cache first, then whatever else moved.
///
/// Returns false for a plan this browser does not hold, which the caller reads
/// as "refetch". A pulse is deliberately too small to invent a plan from -- see
/// [`kingdom_core::PlanPulse`] -- and half a plan in the rail would be a row
/// leading to an empty chamber.
#[cfg(feature = "hydrate")]
fn absorb(state: KingdomState, pulse: &kingdom_core::PlanPulse) -> bool {
    // The attention is recorded whether or not the plan is known. It costs one
    // map entry and it means the badge is already right at the instant the
    // refetch below lands, rather than one push later.
    state.note_attention(&pulse.id, pulse.needs);
    // The age travels with it, and is the half the browser could not work out
    // for itself: a pulse is all a rail ever hears about a plan whose chamber
    // is shut, and it carries no transcript. See `PlanPulse::last_activity`.
    state.note_activity(&pulse.id, pulse.last_activity);
    state
        .kingdom
        .try_update(|k| k.apply(pulse))
        .unwrap_or(false)
}

/// An open watch on the whole kingdom, which closes itself when dropped.
#[cfg(feature = "hydrate")]
struct KingdomWatch {
    socket: web_sys::WebSocket,
    /// Kept alive for the socket's lifetime: a closure handed to JS and then
    /// dropped on the Rust side would be called after being freed. Same
    /// reasoning as `PlanWatch` in `conversation.rs`.
    _on_message: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::MessageEvent)>,
    _on_close: wasm_bindgen::closure::Closure<dyn FnMut()>,
    /// Cleared on drop, so a retry queued by a closing socket does not reopen
    /// a watch nothing owns.
    retry: std::rc::Rc<std::cell::Cell<Option<i32>>>,
}

#[cfg(feature = "hydrate")]
impl KingdomWatch {
    /// How long to wait before reopening a dropped socket. The server is on
    /// loopback, so a dropped socket means it is restarting.
    const RETRY_MS: i32 = 1000;

    fn open(state: KingdomState, previous: Option<Self>) -> Self {
        use wasm_bindgen::closure::Closure;
        use wasm_bindgen::JsCast;

        // Before opening another, so a re-run cannot leave a socket behind.
        drop(previous);

        let socket = web_sys::WebSocket::new(&Self::url())
            .expect("the rail's watch socket should be constructible");

        let on_message = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(
            move |event: web_sys::MessageEvent| {
                let Some(text) = event.data().as_string() else {
                    return;
                };
                // A message that will not parse means the server sent a shape
                // this bundle does not know -- a stale tab after a rebuild.
                // Dropping it leaves the rail showing the last good state.
                let Ok(pulses) = serde_json::from_str::<Vec<kingdom_core::PlanPulse>>(&text) else {
                    return;
                };

                // Every message is a list, including a single-plan update, so
                // there is one code path here rather than two. See `watch.rs`.
                let unknown = pulses.iter().filter(|p| !absorb(state, p)).count();

                // A plan this browser has never seen -- opened in another tab.
                // One refetch teaches it about all of them at once, and it
                // cannot loop: after it lands, the ids are known.
                if unknown > 0 {
                    leptos::task::spawn_local(async move {
                        if let Ok(k) = crate::api::get_kingdom().await {
                            state.kingdom.set(k);
                        }
                    });
                }
            },
        );
        socket.set_onmessage(Some(on_message.as_ref().unchecked_ref()));

        let retry = std::rc::Rc::new(std::cell::Cell::new(None));
        let on_close = Closure::<dyn FnMut()>::new({
            let retry = retry.clone();
            move || {
                let Some(window) = web_sys::window() else {
                    return;
                };
                let reopen = Closure::once_into_js({
                    let retry = retry.clone();
                    move || {
                        retry.set(None);
                        // Deliberately leaked, exactly as `PlanWatch`'s retry
                        // is: the reopened watch outlives this callback and has
                        // no owner to hand it back to. Bounded by the number of
                        // disconnects in one visit, and the socket it holds is
                        // closed by the browser when the page goes.
                        std::mem::forget(KingdomWatch::open(state, None));
                    }
                });
                if let Ok(handle) = window.set_timeout_with_callback_and_timeout_and_arguments_0(
                    reopen.unchecked_ref(),
                    Self::RETRY_MS,
                ) {
                    retry.set(Some(handle));
                }
            }
        });
        socket.set_onclose(Some(on_close.as_ref().unchecked_ref()));

        Self {
            socket,
            _on_message: on_message,
            _on_close: on_close,
            retry,
        }
    }

    /// The socket's address, derived from the page's own origin so it follows
    /// the server wherever it is served from.
    fn url() -> String {
        let location = web_sys::window()
            .expect("a browser has a window")
            .location();
        let secure = location.protocol().map(|p| p == "https:").unwrap_or(false);
        let host = location.host().unwrap_or_default();
        let scheme = if secure { "wss" } else { "ws" };
        format!("{scheme}://{host}{}", crate::watch::KINGDOM_ROUTE)
    }
}

#[cfg(feature = "hydrate")]
impl Drop for KingdomWatch {
    fn drop(&mut self) {
        // Order matters: clear the close handler before closing, or closing
        // deliberately would schedule the reconnect this drop exists to stop.
        self.socket.set_onclose(None);
        self.socket.set_onmessage(None);
        let _ = self.socket.close();

        if let (Some(handle), Some(window)) = (self.retry.take(), web_sys::window()) {
            window.clear_timeout_with_handle(handle);
        }
    }
}

#[cfg(test)]
mod remembered_target_tests {
    use super::*;

    fn with_project(name: &str) -> Kingdom {
        let mut k = Kingdom::unopened();
        k.cities.push(kingdom_core::City {
            id: CityId::from(name),
            name: name.to_string(),
            path: name.to_string(),
            kind: kingdom_core::CityKind::Unknown,
            file_count: 0,
            has_git: true,
            dirty_files: 0,
            structure: None,
        });
        k
    }

    #[test]
    fn the_last_project_comes_back_while_it_still_exists() {
        let k = with_project("agora");
        assert_eq!(
            remembered_target(Some("agora"), &k),
            Some(CityId::from("agora"))
        );
        assert_eq!(remembered_target(Some("gone"), &k), None);
        assert_eq!(remembered_target(Some(""), &k), None);
        assert_eq!(remembered_target(None, &k), None);
    }
}
