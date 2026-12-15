//! The prompt bar: where the user starts a new task.
//!
//! Deliberately *only* the composer, plus the two controls that answer "what
//! will draft this, and will it work?" before a prompt is spent. A plan's
//! conversation lives in its own conversation at `/plan/:id`, so this bar turns
//! a sentence and a chosen city into a plan and then gets out of the way by
//! navigating there.

use crate::api::{begin_plan, list_branches, list_models, mount_offers, network_available};
use crate::app::KingdomState;
use kingdom_core::{
    City, CityId, CredentialState, Isolation, ModelCatalogue, ModelChoice, ModelEffort,
    ModelOption, WorkspaceMode,
};
use leptos::prelude::*;
use leptos_router::hooks::use_navigate;

#[component]
pub fn PromptBar() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let navigate = use_navigate();

    let (draft, set_draft) = signal(String::new());
    let (showing_models, set_showing_models) = signal(false);
    let (showing_workspace, set_showing_workspace) = signal(false);
    let (showing_isolation, set_showing_isolation) = signal(false);

    let catalogue = Resource::new(|| (), |_| list_models());

    // The prompt targets whichever project is selected, so picking a project
    // and typing here are one continuous gesture.
    let target_name = Memo::new(move |_| {
        let id = state.selected.get()?;
        // `with`, not `get`: reading one name should not clone the kingdom.
        state
            .kingdom
            .with(|k| k.city(&id).map(|c: &City| c.name.clone()))
    });

    let choice = resolved_choice(state, catalogue);

    let start = Action::new(move |prompt: &String| {
        let prompt = prompt.clone();
        let city = state.selected.get_untracked().map(|c| c.to_string());
        // Send what the chip promised, not the raw stored value: they differ
        // exactly when a remembered model has left the catalogue.
        let chosen = choice.get_untracked();
        let workspace = state.workspace.get_untracked();
        let isolation = state.isolation.get_untracked();
        // What the isolation panel holds, sent with the prompt rather than
        // written to a manifest as it was ticked. Only a sealed plan has a
        // fence for it to describe; the server drops it otherwise.
        let mounts = state.mounts.get_untracked();
        let navigate = navigate.clone();

        async move {
            match begin_plan(
                prompt,
                city,
                chosen,
                Some(workspace),
                Some(isolation),
                mounts,
            )
            .await
            {
                // Opening makes no model call, so the user
                // lands in the conversation while the model is still thinking.
                // The conversation itself kicks off the drafting.
                Ok(plan) => {
                    state.error.set(None);
                    let href = format!("/plan/{}", plan.id);
                    // Insert rather than refetch: opening claimed nothing, so
                    // the new plan is the only thing that changed. Navigating
                    // without it would land the conversation on a plan its own
                    // copy of the kingdom does not yet know about.
                    state.kingdom.update(|k| k.plans.push(plan));
                    navigate(&href, Default::default());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let ready = Memo::new(move |_| target_name.get().is_some() && !start.pending().get());

    // The composer grows with what is typed into it, and shrinks back when the
    // decree is spent. Driven off the draft rather than off `input` so that
    // clearing it on submit resets the height too.
    let composer = NodeRef::<leptos::html::Textarea>::new();
    Effect::new(move |_| {
        draft.track();
        if let Some(el) = composer.get() {
            autogrow(&el);
        }
    });

    let submit = move || {
        let text = draft.get().trim().to_string();
        if text.is_empty() || !ready.get_untracked() {
            return;
        }
        set_draft.set(String::new());
        start.dispatch(text);
    };

    view! {
        <section class="decree-bar">
            <div class="decree-row">
                <span class="decree-target" class:none={move || target_name.get().is_none()}>
                    {move || match target_name.get() {
                        Some(name) => format!("\u{2192} {name}"),
                        None => "\u{2192} choose a project".to_string(),
                    }}
                </span>

                // A textarea, so a decree can have more than one line: Enter
                // sends, Shift+Enter is left to the browser and makes a line.
                <textarea
                    class="decree-input"
                    node_ref=composer
                    rows="1"
                    placeholder=move || match target_name.get() {
                        Some(name) => format!("Describe the work for {name}\u{2026}"),
                        None => "Choose a project first\u{2026}".to_string(),
                    }
                    prop:value=move || draft.get()
                    disabled={move || !ready.get()}
                    on:input=move |ev| set_draft.set(event_target_value(&ev))
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" && !ev.shift_key() {
                            // Otherwise the newline lands in the box we are
                            // about to clear.
                            ev.prevent_default();
                            submit();
                        }
                    }
                />

                <button
                    class="start-btn"
                    disabled={move || !ready.get()}
                    on:click=move |_| submit()
                >
                    {move || if start.pending().get() { "Opening\u{2026}" } else { "Start" }}
                </button>

                // Which model the next plan opens with. The choice is recorded
                // on the plan, so it is settled here rather than mid-draft.
                // This chip is the only answer to "what will draft this?" --
                // there is no separate provider badge, because the mock is a
                // model in the list like any other.
                <button
                    class="model-chip"
                    title="Choose the model and how hard it thinks"
                    on:click=move |_| {
                        set_showing_workspace.set(false);
                        set_showing_isolation.set(false);
                        set_showing_models.update(|s| *s = !*s);
                    }
                >
                    {move || match choice.get() {
                        Some(c) => c.label(),
                        None => "\u{2026}".to_string(),
                    }}
                    <span class="chip-chevron">"\u{2304}"</span>
                </button>

                // Where the next plan will work. Beside the model chip because
                // they are the same kind of decision: both are settled before a
                // prompt is spent, and both are recorded on the plan.
                <button
                    class="workspace-chip"
                    class:isolated={move || state.workspace.get() != WorkspaceMode::InPlace}
                    title="Choose where this work happens"
                    on:click=move |_| {
                        set_showing_models.set(false);
                        set_showing_isolation.set(false);
                        set_showing_workspace.update(|s| *s = !*s);
                    }
                >
                    {move || state.workspace.get().label()}
                    <span class="chip-chevron">"\u{2304}"</span>
                </button>

                // How far the next plan is walled off. Beside the other two
                // because it is the same kind of decision -- settled before a
                // prompt is spent, recorded on the plan, and not changeable
                // afterwards.
                //
                // The chip reads a constant "Isolation" rather than the current
                // network mode, because it now opens a panel that will hold
                // more than one setting: a chip that named one of them would
                // stop being true the moment a second tab arrives. What it does
                // keep is a mark when anything inside is off its default, so
                // the King can still see he asked for something out of the
                // ordinary without opening it.
                <button
                    class="isolation-chip"
                    class:isolated={move || state.isolation.get().is_isolated()}
                    title="Choose how far this work order is walled off"
                    on:click=move |_| {
                        set_showing_models.set(false);
                        set_showing_workspace.set(false);
                        set_showing_isolation.update(|s| *s = !*s);
                    }
                >
                    "Isolation"
                    <Show when=move || state.isolation.get().is_isolated()>
                        <span class="chip-mark">"\u{2022}"</span>
                    </Show>
                    <span class="chip-chevron">"\u{2304}"</span>
                </button>
            </div>

            <Show when={move || showing_models.get()}>
                <ModelPicker
                    catalogue=catalogue
                    chosen={Signal::derive(move || choice.get())}
                    on_close=move || set_showing_models.set(false)
                />
            </Show>

            <Show when={move || showing_workspace.get()}>
                <WorkspacePicker on_close=move || set_showing_workspace.set(false)/>
            </Show>

            <Show when={move || showing_isolation.get()}>
                <IsolationPicker
                    city={Signal::derive(move || state.selected.get())}
                    on_close=move || set_showing_isolation.set(false)
                />
            </Show>

            <Show when={move || state.error.get().is_some()}>
                <p class="decree-error">{move || state.error.get().unwrap_or_default()}</p>
            </Show>
        </section>
    }
}

/// What the model chip shows, and what the next plan will carry: the user's own
/// choice if he has made one, otherwise the catalogue's default.
///
/// Passed through the catalogue before it is shown, because the server
/// resolves the same way before drafting -- a chip advertising a model that has
/// left the catalogue would be a promise the prompt cannot keep.
///
/// Shared by the decree bar and the pull-request review composer, so the two
/// chips cannot disagree about the one setting they both show.
pub(super) fn resolved_choice(
    state: KingdomState,
    catalogue: Resource<Result<ModelCatalogue, ServerFnError>>,
) -> Memo<Option<ModelChoice>> {
    Memo::new(move |_| {
        let wanted = state.choice.get();
        match catalogue.get() {
            Some(Ok(c)) => Some(c.resolve(wanted.as_ref())),
            // Before the catalogue lands there is nothing to check against, so
            // show the user's own choice rather than a placeholder.
            _ => wanted,
        }
    })
}

/// Size a composer to its own contents, up to a cap.
///
/// Capped because the composer shares the screen with the thing being decided
/// on -- the map here, the chamber log there -- and a pasted essay must not
/// swallow it. Past the cap the box scrolls instead.
///
/// **Measuring a textarea is not cheap, and this runs on every keystroke.**
/// Writing `height:auto` dirties layout and reading `scroll_height` then forces
/// the browser to lay out the whole document before it can answer. In a chamber
/// with a long transcript that is hundreds of entries laid out per character:
/// measured at ~50ms per keystroke on a 426-entry log, against 0.5ms with the
/// log detached. That is the whole of why typing in an old chat crawled.
///
/// So the measurement is avoided where it can be and deferred where it cannot:
///
/// 1. Where the browser supports `field-sizing: content`, the stylesheet sizes
///    the box itself (see `_decree-bar.scss`) and this does nothing at all.
/// 2. Otherwise the measure is coalesced onto the next animation frame, so a
///    burst of typing costs one reflow rather than one per character.
///
/// **The reset-then-measure inside [`measure_and_set`] is not redundant, and
/// cannot be skipped.** It looks like an obvious thing to guard with "only
/// measure if the height would change". It is not, because `scroll_height` never
/// reports less than the height already set. A box grown to 80px reports 80 even
/// when its content now needs 20, so the guard reads as "nothing to do" in
/// exactly the case that needs doing, and the composer grows with a long decree
/// and never shrinks back after it is sent. Deciding it wants to be *shorter*
/// requires the reset; there is no cheaper question to ask first. Deferring the
/// reflow is the saving, not skipping it.
pub(crate) fn autogrow(el: &web_sys::HtmlTextAreaElement) {
    // The stylesheet is already doing this, without touching layout.
    if css_sizes_fields() {
        return;
    }

    #[cfg(feature = "hydrate")]
    {
        use wasm_bindgen::closure::Closure;
        use wasm_bindgen::JsCast;

        // One pass per frame per element. The flag lives on the element because
        // that is what is being coalesced -- three composers can be on screen at
        // once, and a pending measure for one must not swallow another's.
        const PENDING: &str = "data-autogrow-pending";
        if el.has_attribute(PENDING) {
            return;
        }
        let Some(window) = web_sys::window() else {
            // No window to schedule against: measure now rather than never.
            measure_and_set(el);
            return;
        };
        let _ = el.set_attribute(PENDING, "");

        let deferred = el.clone();
        let frame = Closure::once_into_js(move || {
            let _ = deferred.remove_attribute(PENDING);
            measure_and_set(&deferred);
        });
        if window
            .request_animation_frame(frame.unchecked_ref())
            .is_err()
        {
            // Scheduling failed, so nothing will clear the flag or size the box.
            let _ = el.remove_attribute(PENDING);
            measure_and_set(el);
        }
    }

    // No frames to wait for off the browser, and no `Closure` to build one with.
    #[cfg(not(feature = "hydrate"))]
    measure_and_set(el);
}

/// Whether the browser sizes a textarea to its contents on its own.
///
/// Asked by setting the property and reading it back: a browser that does not
/// know `field-sizing` discards the declaration and hands back an empty string.
/// That avoids pulling in a web-sys feature for one question, and it asks the
/// CSS engine the same thing `@supports` asks it in the stylesheet -- so the two
/// cannot disagree about which path is live.
///
/// Cached, because the answer cannot change within a session and this sits on
/// the keystroke path.
fn css_sizes_fields() -> bool {
    use std::cell::Cell;
    thread_local! {
        static SUPPORTED: Cell<Option<bool>> = const { Cell::new(None) };
    }

    SUPPORTED.with(|cached| {
        if let Some(known) = cached.get() {
            return known;
        }
        let answer = probe_field_sizing();
        cached.set(Some(answer));
        answer
    })
}

#[cfg(feature = "hydrate")]
fn probe_field_sizing() -> bool {
    use wasm_bindgen::JsCast;

    web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.create_element("textarea").ok())
        .and_then(|probe| probe.dyn_into::<web_sys::HtmlElement>().ok())
        .is_some_and(|probe| {
            let style = web_sys::HtmlElement::style(&probe);
            let _ = style.set_property("field-sizing", "content");
            !style
                .get_property_value("field-sizing")
                .unwrap_or_default()
                .is_empty()
        })
}

/// There is no CSS engine on the server to ask, and nothing rendering to size.
#[cfg(not(feature = "hydrate"))]
fn probe_field_sizing() -> bool {
    false
}

/// The measurement itself: reset, read, and set. Forces a reflow -- see
/// [`autogrow`] for who is allowed to call it and how often.
fn measure_and_set(el: &web_sys::HtmlTextAreaElement) {
    const MAX_PX: i32 = 160;

    // Fully qualified: leptos's own `style()` extension trait is in scope here
    // and shadows web-sys's.
    let style = web_sys::HtmlElement::style(el);
    // Measured from `auto`: scroll_height never shrinks below the height
    // already set, so without this the box could only ever grow.
    let _ = style.set_property("height", "auto");
    let wanted = el.scroll_height();
    let _ = style.set_property("height", &format!("{}px", wanted.min(MAX_PX)));
    let _ = style.set_property(
        "overflow-y",
        match wanted > MAX_PX {
            true => "auto",
            false => "hidden",
        },
    );
}

/// The picker: which model, and how hard it thinks.
///
/// Recommended models first, the rest behind a toggle -- the full Copilot
/// catalogue runs to dozens of entries, most of which the user will never pick,
/// and a wall of them costs more attention than it saves.
///
/// This is also where a broken credential surfaces. There is no separate status
/// badge: a thin list and the reason it is thin belong in the same place, at
/// the moment the user notices the models he expected are missing.
#[component]
pub(super) fn ModelPicker(
    catalogue: Resource<Result<ModelCatalogue, ServerFnError>>,
    chosen: Signal<Option<ModelChoice>>,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (show_all, set_show_all) = signal(false);

    /// Named so a user who cannot see the model he wants knows exactly what to
    /// set, rather than reading the source to find out.
    const EXAMPLE: &str = "# .kingdom.env \u{2014} either credential path works

# 1. a token you already hold
KINGDOM_API_KEY=gho_\u{2026}

# 2. or a command that prints one (the default)
KINGDOM_API_KEY_HELPER=agency auth github

# optional: which model the picker opens on
KINGDOM_MODEL=copilot/claude-opus-5";

    // Shown only when something is actually wrong, so a healthy model does not
    // spend the user's attention on setup instructions he does not need.
    let needs_help = Memo::new(
        move |_| matches!(catalogue.get(), Some(Ok(c)) if c.credential != CredentialState::Ready),
    );

    let options = Memo::new(move |_| match catalogue.get() {
        Some(Ok(c)) => c.options,
        _ => Vec::new(),
    });

    // Recommended only, until the user asks for everything -- except when
    // nothing is recommended at all. That happens exactly when no credential
    // works and the offline mock is the only model left: filtering it out would
    // leave the user staring at an empty picker with no way to draft.
    let visible = Memo::new(move |_| {
        let all = show_all.get();
        let options = options.get();
        let any_recommended = options.iter().any(|o| o.recommended);
        options
            .into_iter()
            .filter(|o| all || !any_recommended || o.recommended)
            .collect::<Vec<_>>()
    });

    let hidden_count = Memo::new(move |_| {
        let options = options.get();
        match options.iter().any(|o| o.recommended) {
            true => options.iter().filter(|o| !o.recommended).count(),
            false => 0,
        }
    });

    // The effort row belongs to the chosen model: offering a level it does not
    // declare would earn an opaque 400 rather than a harder answer.
    let efforts = Memo::new(move |_| {
        let id = chosen.get()?.model;
        options
            .get()
            .into_iter()
            .find(|o| o.id == id)
            .map(|o| o.efforts)
    });

    // Changing model keeps the user's standing effort, even when this model
    // cannot honour it. Whether a level is sendable is `resolve`'s decision --
    // made on the `choice` memo above and again server-side in `begin_plan` --
    // so dropping it here would protect nothing and would mean that merely
    // passing through the mock erases a preference set weeks ago.
    //
    // Read from `state.choice` rather than from `chosen`, and that distinction
    // is the whole fix: `chosen` is the *resolved* view, already stripped of any
    // level the currently selected model does not declare. Carrying that across
    // would lose the wish on the way out of an effortless model instead of on
    // the way in -- the same bug, one click later.
    let pick_model = move |option: &ModelOption| {
        let next = match state.choice.get_untracked() {
            Some(wish) => wish.with_model(option.id.clone()),
            // Nothing chosen yet, so there is no wish to carry.
            None => ModelChoice::new(option.id.clone(), None),
        };
        state.choose_model(next);
    };

    // The one caller for which `None` is itself a choice: the user asking for
    // the model's own default, which is what clears the remembered level. Takes
    // the model from the resolved `chosen`, which is the one actually selected.
    let pick_effort = move |effort: Option<ModelEffort>| {
        if let Some(current) = chosen.get_untracked() {
            state.choose_model(ModelChoice::new(current.model, effort));
        }
    };

    view! {
        <div class="model-picker">
            <div class="picker-head">
                <span class="picker-title">"Draft with"</span>
                <button class="picker-close" on:click=move |_| on_close()>"\u{2715}"</button>
            </div>

            <p class="setup-detail">
                {move || match catalogue.get() {
                    Some(Ok(c)) => c.detail,
                    Some(Err(e)) => e.to_string(),
                    None => "Asking which models the agent can use\u{2026}".to_string(),
                }}
            </p>

            <Show when={move || needs_help.get()}>
                <pre class="setup-code">{EXAMPLE}</pre>
            </Show>

            <ul class="model-list">
                <For each={move || visible.get()} key=|o: &ModelOption| o.id.clone() let:option>
                    {
                        let id = option.id.clone();
                        let is_chosen = Memo::new(move |_| {
                            chosen.get().is_some_and(|c| c.model == id)
                        });
                        let picked = option.clone();
                        view! {
                            <li>
                                <button
                                    class="model-row"
                                    class:chosen={move || is_chosen.get()}
                                    on:click=move |_| pick_model(&picked)
                                >
                                    <span class="model-name">{option.label.clone()}</span>
                                    // Copilot ships dated aliases that share a
                                    // display name (three distinct "GPT-4o"s),
                                    // so the api name -- which is what the chip
                                    // and the plan record -- is what tells them
                                    // apart.
                                    <span class="model-api-name">
                                        {option.id.rsplit('/').next().unwrap_or(&option.id).to_string()}
                                    </span>
                                    <span class="model-vendor">{option.vendor.clone()}</span>
                                    <span class="model-window">
                                        {kingdom_core::window_label(option.context_window)}
                                    </span>
                                </button>
                            </li>
                        }
                    }
                </For>
            </ul>

            <Show when={move || hidden_count.get() > 0 && !show_all.get()}>
                <button class="picker-more" on:click=move |_| set_show_all.set(true)>
                    {move || format!("Show all {} models", options.get().len())}
                </button>
            </Show>

            <Show when={move || efforts.get().is_some_and(|e| !e.is_empty())}>
                <div class="effort-row">
                    <span class="effort-label">"Effort"</span>
                    // "Default" is not a level: it sends no field at all, which
                    // is a different request from any named effort.
                    <button
                        class="effort-btn"
                        class:chosen={move || chosen.get().is_some_and(|c| c.effort.is_none())}
                        on:click=move |_| pick_effort(None)
                    >
                        "default"
                    </button>
                    <For
                        each={move || efforts.get().unwrap_or_default()}
                        key=|e: &ModelEffort| *e
                        let:effort
                    >
                        <button
                            class="effort-btn"
                            class:chosen={move || {
                                chosen.get().is_some_and(|c| c.effort == Some(effort))
                            }}
                            on:click=move |_| pick_effort(Some(effort))
                        >
                            {effort.wire_name()}
                        </button>
                    </For>
                </div>
            </Show>

            <BrowserTesterRow options=options/>
        </div>
    }
}

/// Which model browser tests are handed to. Kept in the King's profile
/// rather than on the plan: it is a standing decision about cost, not about
/// one piece of work. Shown in the prompt bar and on the Lines screen.
/// "Automatic" lets the server pick MAI Flash, else the cheapest that will
/// do (`llm::catalogue::browser_tester_id`).
#[component]
pub fn BrowserTesterRow(options: Memo<Vec<ModelOption>>) -> impl IntoView {
    let saved = Resource::new(|| (), |_| crate::api::load_browser_model());
    let pick = move |ev: leptos::ev::Event| {
        let value = event_target_value(&ev);
        let model = (!value.is_empty()).then_some(value);
        leptos::task::spawn_local(async move {
            if let Err(e) = crate::api::save_browser_model(model).await {
                leptos::logging::warn!("could not remember the tester: {e}");
            }
        });
    };

    view! {
        <div class="effort-row tester-row">
            <span class="effort-label">"Browser tests"</span>
            <Suspense fallback=|| ()>
                {move || {
                    let current = saved.get().and_then(Result::ok).flatten().unwrap_or_default();
                    let can_act: Vec<ModelOption> =
                        options.get().into_iter().filter(|o| o.can_act).collect();
                    view! {
                        <select class="tester-select" on:change=pick>
                            <option value="" selected=current.is_empty()>
                                "Automatic (MAI Flash, else cheapest)"
                            </option>
                            {can_act
                                .into_iter()
                                .map(|o| {
                                    let chosen = o.id == current;
                                    view! {
                                        <option value=o.id.clone() selected=chosen>
                                            {o.label.clone()}
                                        </option>
                                    }
                                })
                                .collect_view()}
                        </select>
                    }
                }}
            </Suspense>
        </div>
    }
}

/// The workspace picker: where the next plan's work actually happens.
///
/// Three options rather than a toggle, because they are three genuinely
/// different bargains -- isolation with a new branch, isolation continuing
/// existing work, and no isolation at all -- and collapsing any two of them
/// would hide the one the user most needs to make on purpose.
#[component]
fn WorkspacePicker(on_close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (showing_branches, set_showing_branches) = signal(false);

    let current = Memo::new(move |_| state.workspace.get());

    // Reloaded whenever the selected city changes: branches are per repository,
    // and offering another project's would be worse than offering none.
    let branches = Resource::new(
        move || state.selected.get().map(|c| c.to_string()),
        |city| async move {
            match city {
                Some(c) => list_branches(c).await.unwrap_or_default(),
                None => Vec::new(),
            }
        },
    );

    let choose = move |mode: WorkspaceMode| {
        state.choose_workspace(mode);
        on_close();
    };

    let is_fresh = Memo::new(move |_| current.get() == WorkspaceMode::Fresh);
    let is_in_place = Memo::new(move |_| current.get() == WorkspaceMode::InPlace);
    let is_branch = Memo::new(move |_| matches!(current.get(), WorkspaceMode::Branch(_)));

    view! {
        <div class="workspace-picker">
            <div class="picker-head">
                <span class="picker-title">"Work in"</span>
                <button class="picker-close" on:click=move |_| on_close()>"\u{2715}"</button>
            </div>

            <ul class="workspace-list">
                <li>
                    <button
                        class="workspace-row"
                        class:chosen={move || is_fresh.get()}
                        on:click=move |_| choose(WorkspaceMode::Fresh)
                    >
                        <span class="workspace-name">"A fresh worktree"</span>
                        <span class="workspace-detail">
                            "A new checkout under .kingdom/, on a branch of its own."
                        </span>
                    </button>
                </li>

                <li>
                    <button
                        class="workspace-row"
                        class:chosen={move || is_branch.get()}
                        on:click=move |_| set_showing_branches.update(|s| *s = !*s)
                    >
                        <span class="workspace-name">
                            {move || match current.get() {
                                WorkspaceMode::Branch(b) => format!("A branch \u{2014} {b}"),
                                _ => "A specific branch\u{2026}".to_string(),
                            }}
                        </span>
                        <span class="workspace-detail">
                            "Checked out into its own worktree, same as above."
                        </span>
                    </button>

                    <Show when={move || showing_branches.get()}>
                        <ul class="branch-list">
                            {move || match branches.get() {
                                Some(list) if !list.is_empty() => list
                                    .into_iter()
                                    .map(|b| {
                                        let picked = b.clone();
                                        let name = b.clone();
                                        view! {
                                            <li>
                                                <button
                                                    class="branch-row"
                                                    class:chosen={move || {
                                                        current.get()
                                                            == WorkspaceMode::Branch(name.clone())
                                                    }}
                                                    on:click=move |_| {
                                                        choose(WorkspaceMode::Branch(picked.clone()))
                                                    }
                                                >
                                                    {b.clone()}
                                                </button>
                                            </li>
                                        }
                                    })
                                    .collect_view()
                                    .into_any(),
                                // Distinguishing "no branches" from "still
                                // looking" matters: the first means this city
                                // is not a git repository at all.
                                Some(_) => view! {
                                    <li class="branch-empty">
                                        "No branches here \u{2014} this project is not under git."
                                    </li>
                                }
                                .into_any(),
                                None => view! {
                                    <li class="branch-empty">"Reading the branches\u{2026}"</li>
                                }
                                .into_any(),
                            }}
                        </ul>
                    </Show>
                </li>

                <li>
                    <button
                        class="workspace-row"
                        class:chosen={move || is_in_place.get()}
                        on:click=move |_| choose(WorkspaceMode::InPlace)
                    >
                        <span class="workspace-name">"This folder"</span>
                        <span class="workspace-detail">
                            "The project directory itself. No isolation."
                        </span>
                    </button>
                </li>
            </ul>
        </div>
    }
}

/// Which half of the isolation panel is showing.
///
/// Two tabs rather than one list, because the King asks two questions --
/// "whose ports?" and "whose files?" -- and the old panel made him read three
/// paragraphs to find the row that answered both at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsolationTab {
    Network,
    Files,
}

/// How far the next plan is walled off from the machine and from its siblings.
///
/// # Two tabs over a three-rung ladder
///
/// [`kingdom_core::Isolation`] is unchanged and still a ladder: `Shared`,
/// `Isolated`, `Sealed`. This panel is a **projection** of it onto the two axes
/// the King actually thinks in, and the mapping is total in one direction:
///
/// | Network | Files | is |
/// |---|---|---|
/// | host | host | `Shared` |
/// | its own | host | `Isolated` |
/// | its own | its own | `Sealed` |
///
/// The fourth square -- a filesystem of its own on the King's network -- does
/// not exist, and not by omission: the holder is one `unshare`, and `--mount`
/// is added to `--net` rather than used instead of it (see `namespaces::net`).
/// So while the Files tab says "its own", the Network tab shows "Host network"
/// **disabled, with the reason** -- the same shape this panel already uses for
/// a missing `slirp4netns`, and for the same argument: an option quietly
/// missing teaches nothing.
///
/// # What this panel deliberately no longer does
///
/// It does not list the project's shared services. That footnote cost a
/// `shared_resources()` call on every open, which reaches `docker version` with
/// no timeout -- so on a machine where Docker is slow or absent the panel sat
/// waiting on a daemon in order to print a sentence about databases, and then
/// changed height when it landed. `/resources` is where a well is reviewed.
///
/// # Which city
///
/// `city` is the project whose machine offers the Files tab lists. The decree
/// bar passes the map's selection; the review composer passes the project
/// whose pull request is being reviewed, which need not be the same one.
#[component]
pub(super) fn IsolationPicker(
    city: Signal<Option<CityId>>,
    on_close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (tab, set_tab) = signal(IsolationTab::Network);

    // Asked once per opening rather than cached: slirp4netns can be installed
    // while Kingdom runs, and the King who just installed it on our own advice
    // should not have to restart the server to be believed.
    let available = Resource::new(|| (), |_| network_available());

    // `None` -> still asking; `Some(None)` -> available; `Some(Some(why))` -> not.
    let refusal = Signal::derive(move || match available.get() {
        Some(Ok(reason)) => reason,
        // A server that could not answer is treated as "cannot", with its own
        // words: the alternative is offering an option that then fails.
        Some(Err(e)) => Some(e.to_string()),
        None => None,
    });
    // Disabled while the answer is still coming, so a fast click cannot choose
    // an option that turns out to be unavailable.
    let barred = Signal::derive(move || match available.get() {
        Some(_) => refusal.get().is_some(),
        None => true,
    });

    // Fetched when the **panel** opens rather than when the Files tab is
    // reached, so switching tabs shows a list instead of a spinner. It is a
    // `PATH` walk and a handful of `stat`s -- cheap enough to pay for eagerly,
    // unlike the Docker call this panel used to make.
    //
    // Keyed on the city alone. It used to carry a `revision` a checkbox bumped
    // to force a refetch after writing to a manifest; nothing writes now, so
    // re-reading the machine would only throw the list away and draw the
    // spinner again -- which was the reset the King was complaining about.
    let city = Memo::new(move |_| city.get());
    let offers = Resource::new(
        move || city.get(),
        |city| async move { mount_offers(city.map(|c| c.to_string())).await.ok() },
    );

    let is_network = Memo::new(move |_| tab.get() == IsolationTab::Network);

    view! {
        <div class="workspace-picker isolation-picker">
            <div class="picker-head">
                <span class="picker-title">"Isolation"</span>

                <div class="iso-tabs">
                    // Each tab carries the answer it currently holds, so both
                    // settings can be read without opening both.
                    <button
                        class="iso-tab"
                        class:chosen={move || is_network.get()}
                        on:click=move |_| set_tab.set(IsolationTab::Network)
                    >
                        "Network"
                        <span class="iso-tab-value">
                            {move || match state.isolation.get().is_isolated() {
                                true => "its own",
                                false => "host",
                            }}
                        </span>
                    </button>
                    <button
                        class="iso-tab"
                        class:chosen={move || !is_network.get()}
                        on:click=move |_| set_tab.set(IsolationTab::Files)
                    >
                        "Files"
                        <span class="iso-tab-value">
                            {move || match state.isolation.get().is_sealed() {
                                true => "its own",
                                false => "host",
                            }}
                        </span>
                    </button>
                </div>

                <button class="picker-close" on:click=move |_| on_close()>"\u{2715}"</button>
            </div>

            // One box of a fixed height for both tabs. The panel sits directly
            // above the composer, and a body that grew as an answer landed --
            // or as a tab was switched -- moved the Start button out from under
            // the King's cursor. It scrolls inside instead.
            <div class="iso-body">
                <Show
                    when=move || is_network.get()
                    fallback=move || view! {
                        <FileChoices
                            offers=offers
                            refusal=refusal
                            barred=barred
                        />
                    }
                >
                    <NetworkChoices refusal=refusal barred=barred/>
                </Show>
            </div>
        </div>
    }
}

/// Whose ports the next plan takes.
///
/// # Why the unavailable case is a disabled row and not a hidden one
///
/// Without `slirp4netns` an isolated plan cannot reach DNS, crates.io or git,
/// so Kingdom refuses to open one at all. The option is therefore shown
/// *disabled, with the reason and the command to fix it*, rather than quietly
/// omitted -- a King who never learns the feature exists cannot decide he wants
/// it, and one whose prompt is refused after he has typed it learns the same
/// thing at a worse moment.
#[component]
fn NetworkChoices(refusal: Signal<Option<String>>, barred: Signal<bool>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let current = Memo::new(move |_| state.isolation.get());

    // A filesystem of its own always brings a network of its own with it, so
    // this row is not the King's to press while the Files tab says "its own".
    // Said on the row rather than by removing it.
    let held_by_files = Memo::new(move |_| current.get().is_sealed());

    view! {
        <ul class="workspace-list">
            <li>
                <button
                    class="workspace-row"
                    class:chosen={move || !current.get().is_isolated()}
                    disabled={move || held_by_files.get()}
                    on:click=move |_| state.choose_isolation(Isolation::Shared)
                >
                    <span class="workspace-name">"Host network"</span>
                    <span class="workspace-detail">
                        "Your ports, shared with everything else on this \
                         machine: two work orders that both want :3000 will collide."
                    </span>
                </button>
            </li>

            <li>
                <button
                    class="workspace-row"
                    class:chosen={move || current.get().is_isolated()}
                    disabled={move || barred.get()}
                    on:click=move |_| {
                        // Sealed is already a network of its own; pressing this
                        // must not quietly give the plan the King's files back.
                        if !current.get_untracked().is_sealed() {
                            state.choose_isolation(Isolation::Isolated);
                        }
                    }
                >
                    <span class="workspace-name">"Its own network"</span>
                    <span class="workspace-detail">
                        "Its own loopback: it can take :3000 without touching \
                         yours, and the ports it opens are forwarded back to you."
                    </span>
                </button>
            </li>

            <Show when=move || held_by_files.get()>
                <p class="iso-note">
                    "A work order with a file system of its own always has its own \
                     network too. Set Files back to the host machine to share \
                     yours."
                </p>
            </Show>

            // The reason, and the command that fixes it. Kingdom does not
            // install anything on the King's machine; it says what to install.
            <Show when=move || refusal.get().is_some()>
                <p class="network-unavailable">{move || refusal.get().unwrap_or_default()}</p>
            </Show>
        </ul>
    }
}

/// Whose files the next plan sees, and which of the King's it is lent.
///
/// The checkboxes sit under the second row only, because what a plan may see is
/// a question the first row does not raise: a plan on the host machine has
/// everything already.
///
/// It takes the same refusal the Network tab does, and for a reason that is not
/// obvious from this side: a filesystem of its own is built by the *same*
/// holder as a network of its own, so a machine without `slirp4netns` cannot
/// give a plan either. Offering it here and refusing it at Start would move the
/// bad news to the worst possible moment.
#[component]
fn FileChoices(
    offers: Resource<Option<Vec<kingdom_core::services::MountCandidate>>>,
    refusal: Signal<Option<String>>,
    barred: Signal<bool>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let current = Memo::new(move |_| state.isolation.get());
    let sealed = Memo::new(move |_| current.get().is_sealed());

    view! {
        <ul class="workspace-list">
            <li>
                <button
                    class="workspace-row"
                    class:chosen={move || !sealed.get()}
                    on:click=move |_| {
                        // Down one rung, not two: the network is a separate
                        // question, answered on the tab beside this one.
                        // Dropping it here would undo a choice this control
                        // does not name.
                        if current.get_untracked().is_sealed() {
                            state.choose_isolation(Isolation::Isolated);
                        }
                    }
                >
                    <span class="workspace-name">"Host machine"</span>
                    <span class="workspace-detail">
                        "Your files are its files, writable: it can change \
                         anything you have."
                    </span>
                </button>
            </li>

            <li>
                <button
                    class="workspace-row"
                    class:chosen={move || sealed.get()}
                    disabled={move || barred.get()}
                    on:click=move |_| state.choose_isolation(Isolation::Sealed)
                >
                    <span class="workspace-name">"Own file system"</span>
                    <span class="workspace-detail">
                        "Its workspace, its own processes and a read-only \
                         system \u{2014} and nothing else of yours but what you \
                         tick below."
                    </span>
                </button>

                <Show when=move || sealed.get()>
                    <MountChecklist offers=offers/>
                </Show>
            </li>

            // The same refusal the Network tab prints, under the row it refuses.
            <Show when=move || refusal.get().is_some()>
                <p class="network-unavailable">{move || refusal.get().unwrap_or_default()}</p>
            </Show>
        </ul>
    }
}

/// What is ticked when the King first opens the Files tab.
///
/// **Everything, bar one.** A sealed plan that cannot build is a sealed plan
/// nobody uses, and the old default -- nothing, assemble your toolchain by hand
/// each time -- made the mode expensive enough to avoid. So every offer the
/// machine actually has starts ticked.
///
/// The exception is [`kingdom_core::services::off_by_default`], which today
/// means `~/.ssh`. Ticking that by default would hand every agent the King's
/// private key -- the means to push as him, and to reach anything that trusts
/// that key -- because it was convenient. `known_extras` has always said
/// Kingdom will not do that, and a default is exactly where such a promise is
/// kept or broken. It is one click away for the plan that genuinely needs it.
///
/// An offer the *project* declared is included whether or not it would
/// otherwise be: it is part of what that project needs in order to run.
fn default_selection(
    offers: &[kingdom_core::services::MountCandidate],
) -> Vec<kingdom_core::services::MountSpec> {
    let mut out: Vec<kingdom_core::services::MountSpec> = Vec::new();
    for offer in offers {
        // A project's own declaration is not the King's to opt out of here.
        let required = offer.already() && !offer.removable();
        for folder in &offer.folders {
            if !required && kingdom_core::services::off_by_default(&folder.path) {
                continue;
            }
            if out.iter().any(|held| held.path == folder.path) {
                continue;
            }
            out.push(folder.clone());
        }
    }
    out
}

/// The folders a sealed plan may see, as boxes that tick and untick.
///
/// # Why this is here and not only on the resources screen
///
/// A mount *is* a shared resource and `/resources` is where they live -- but
/// this is the one moment the King is actually deciding what a plan may see,
/// and sending him to another screen to make the decision he is already making
/// is how a feature goes unused. The screen remains the place to review every
/// project's at once; this is the place to say yes and no.
///
/// # Why a tick writes nothing
///
/// It used to write. Every box called `declare_mount` or `withdraw_mount`,
/// which edited `~/.kingdom/services.toml` and then bumped a revision the
/// offers resource was keyed on -- so the whole list fell back to "Looking..."
/// and redrew on every single click. That was the jarring reset, and it was the
/// visible half of a worse problem: a tick meant for *this* plan silently
/// changed what every **later** sealed plan would see, and a plan's fence was
/// re-read from that mutable file on every turn.
///
/// So the selection lives in a signal, nothing is written, and the whole list
/// is sent once when the King presses Start -- see
/// [`kingdom_core::Plan::mounts`]. The manifests keep their own job: a
/// project's `<city>/.kingdom/services.toml` still says what that project needs
/// in order to run, and is shown here ticked and fixed because it is part of
/// what the plan will get and is not this panel's to overrule.
#[component]
fn MountChecklist(
    offers: Resource<Option<Vec<kingdom_core::services::MountCandidate>>>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();

    // Seeded from the offers the moment they land, and only then: this reads
    // `mounts` without tracking it, so ticking a box cannot re-run the seed and
    // undo the tick.
    Effect::new(move |_| {
        let Some(found) = offers.get().flatten() else {
            return;
        };
        if state.mounts.get_untracked().is_some() {
            return;
        }
        state.mounts.set(Some(default_selection(&found)));
    });

    // What is ticked right now, as paths, for drawing the boxes.
    let chosen = Memo::new(move |_| {
        state
            .mounts
            .get()
            .unwrap_or_default()
            .into_iter()
            .map(|m| m.path)
            .collect::<Vec<_>>()
    });

    // Adding and removing a whole offer at once: a toolchain is several folders
    // and half of one is a toolchain that does not work -- `~/.cargo` without
    // `~/.rustup` is a cargo that re-downloads the toolchain on every build.
    let toggle = move |folders: Vec<kingdom_core::services::MountSpec>, on: bool| {
        state.mounts.update(|held| {
            let list = held.get_or_insert_with(Vec::new);
            for folder in folders {
                let at = list.iter().position(|m| m.path == folder.path);
                match (on, at) {
                    (true, None) => list.push(folder),
                    // Already there: keep the more permissive mode, the same
                    // rule `services::mounts_for` follows.
                    (true, Some(i)) => {
                        if folder.mode.is_writable() {
                            list[i].mode = folder.mode;
                        }
                    }
                    (false, Some(i)) => {
                        list.remove(i);
                    }
                    (false, None) => {}
                }
            }
        });
    };

    view! {
        <div class="quick-add">
            // What a sealed plan has before any of this is considered. Drawn
            // because its absence was read as a lack: the offer list is built
            // from PATH and deliberately skips everything under /usr, /etc,
            // /dev and /proc -- so the panel never mentioned /usr/bin and it
            // looked as though a sealed plan had no tools at all. It has all of
            // them.
            <p class="quick-add-head">"Always included:"</p>
            <ul class="quick-add-list always-list">
                {kingdom_core::services::always_included()
                    .iter()
                    .map(|(what, why)| {
                        view! {
                            <li>
                                <span class="mount-row fixed always-row">
                                    <span class="always-mark">"\u{2713}"</span>
                                    <span class="quick-add-why">{*what}</span>
                                    <span class="quick-add-paths">{*why}</span>
                                </span>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>

            <p class="quick-add-head">"Also let it see:"</p>

            <Suspense fallback=|| view! { <p class="quick-add-empty">"Looking\u{2026}"</p> }>
                {move || {
                    let found = offers.get().flatten().unwrap_or_default();
                    if found.is_empty() {
                        return view! {
                            <p class="quick-add-empty">
                                "Nothing to add: every tool on your PATH is already \
                                 part of the read-only system a sealed work order gets."
                            </p>
                        }
                            .into_any();
                    }
                    view! {
                        <ul class="quick-add-list">
                            {found
                                .into_iter()
                                .map(|offer| {
                                    let folders = offer.folders.clone();
                                    let shown = folders
                                        .iter()
                                        .map(|f| f.path.clone())
                                        .collect::<Vec<_>>()
                                        .join("  ");
                                    // Said per offer, because "it can write
                                    // there" is the part worth being sure of.
                                    let writable = folders.iter().any(|f| f.mode.is_writable());
                                    // Declared by the project rather than by
                                    // him: always in, and not his to untick.
                                    let fixed = offer.already() && !offer.removable();
                                    let paths: Vec<String> =
                                        folders.iter().map(|f| f.path.clone()).collect();
                                    let on = Memo::new({
                                        let paths = paths.clone();
                                        move |_| {
                                            fixed
                                                || chosen
                                                    .get()
                                                    .iter()
                                                    .any(|p| paths.contains(p))
                                        }
                                    });
                                    view! {
                                        <li>
                                            <label class="mount-row" class:fixed=fixed>
                                                <input
                                                    class="mount-box"
                                                    type="checkbox"
                                                    prop:checked=move || on.get()
                                                    disabled=fixed
                                                    on:change={
                                                        let folders = folders.clone();
                                                        move |_| {
                                                            toggle(
                                                                folders.clone(),
                                                                !on.get_untracked(),
                                                            )
                                                        }
                                                    }
                                                />
                                                <span class="quick-add-why">{offer.why.clone()}</span>
                                                <span class="quick-add-paths">{shown}</span>
                                                <span class="quick-add-mark">
                                                    {if fixed {
                                                        "this project".to_string()
                                                    } else if writable {
                                                        "writable".to_string()
                                                    } else {
                                                        String::new()
                                                    }}
                                                </span>
                                            </label>
                                        </li>
                                    }
                                })
                                .collect_view()}
                        </ul>
                    }
                        .into_any()
                }}
            </Suspense>

            <CustomMount offers=offers/>
        </div>
    }
}

/// A folder of the King's own naming, added to the list.
///
/// # Why this exists
///
/// Everything above is discovered -- read off `PATH`, or one of the well-known
/// extras. That covers toolchains and misses the thing a particular job needs:
/// a data directory, a sibling checkout, a folder of fixtures. Without this the
/// only way to lend one to a plan is to find `services.toml` and write TOML by
/// hand, which is a thing nobody does, so the answer in practice was "you
/// cannot".
///
/// Validated here to the same rule the manifest parser applies -- absolute, or
/// `~`-rooted -- because a relative path has no meaning: there is no working
/// directory a mount is resolved against, and guessing one would silently share
/// the wrong folder. Saying so here costs a sentence; finding out at `pivot_root`
/// costs a plan that will not open.
#[component]
fn CustomMount(
    offers: Resource<Option<Vec<kingdom_core::services::MountCandidate>>>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (draft, set_draft) = signal(String::new());
    let (writable, set_writable) = signal(false);
    let (complaint, set_complaint) = signal(Option::<String>::None);

    let add = move || {
        let path = draft.get_untracked().trim().to_string();
        if path.is_empty() {
            return;
        }
        if !path.starts_with('/') && !path.starts_with('~') {
            set_complaint.set(Some(
                "A folder must be an absolute path, or start with `~` for your \
                 home directory."
                    .to_string(),
            ));
            return;
        }
        set_complaint.set(None);
        state.mounts.update(|held| {
            let list = held.get_or_insert_with(Vec::new);
            let mode = match writable.get_untracked() {
                true => kingdom_core::services::MountMode::Rw,
                false => kingdom_core::services::MountMode::Ro,
            };
            match list.iter_mut().find(|m| m.path == path) {
                // Named twice. Keep the more permissive of the two rather than
                // adding a second block for one folder.
                Some(held) => held.mode = mode,
                None => list.push(kingdom_core::services::MountSpec { path, mode }),
            }
        });
        set_draft.set(String::new());
    };

    // Everything the King added by hand, which is exactly what is selected
    // and not named by any offer above. Derived rather than flagged on the
    // mount itself: a `MountSpec` is what goes into a manifest, and "a person
    // typed this one" is a fact about this panel rather than about the folder.
    let mine = Memo::new(move |_| {
        let discovered: Vec<String> = offers
            .get()
            .flatten()
            .unwrap_or_default()
            .into_iter()
            .flat_map(|offer| offer.folders)
            .map(|f| f.path)
            .collect();
        state
            .mounts
            .get()
            .unwrap_or_default()
            .into_iter()
            .filter(|m| !discovered.contains(&m.path))
            .collect::<Vec<_>>()
    });

    view! {
        <div class="custom-mount">
            <div class="custom-mount-row">
                <input
                    class="custom-mount-path"
                    type="text"
                    placeholder="/a/folder, or ~/somewhere"
                    prop:value=move || draft.get()
                    on:input=move |ev| set_draft.set(event_target_value(&ev))
                    on:keydown=move |ev| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            add();
                        }
                    }
                />
                <label class="custom-mount-rw" title="Let the agent write there">
                    <input
                        type="checkbox"
                        prop:checked=move || writable.get()
                        on:change=move |_| set_writable.update(|w| *w = !*w)
                    />
                    "rw"
                </label>
                <button class="custom-mount-add" on:click=move |_| add()>"Add"</button>
            </div>

            <Show when=move || complaint.get().is_some()>
                <p class="network-unavailable">{move || complaint.get().unwrap_or_default()}</p>
            </Show>

            <ul class="quick-add-list">
                {move || {
                    mine.get()
                        .into_iter()
                        .map(|spec| {
                            let path = spec.path.clone();
                            let writable = spec.mode.is_writable();
                            view! {
                                <li>
                                    <span class="mount-row">
                                        <button
                                            class="custom-mount-drop"
                                            title="Stop sharing this"
                                            on:click={
                                                let path = path.clone();
                                                move |_| {
                                                    let path = path.clone();
                                                    state
                                                        .mounts
                                                        .update(move |held| {
                                                            if let Some(list) = held.as_mut() {
                                                                list.retain(|m| m.path != path);
                                                            }
                                                        })
                                                }
                                            }
                                        >
                                            "\u{2715}"
                                        </button>
                                        <span class="quick-add-why">"Yours"</span>
                                        <span class="quick-add-paths">{path}</span>
                                        <span class="quick-add-mark">
                                            {match writable {
                                                true => "writable",
                                                false => "",
                                            }}
                                        </span>
                                    </span>
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
        </div>
    }
}
