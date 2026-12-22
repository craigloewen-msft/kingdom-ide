//! The lines screen: each line laid along the seven stations every line
//! walks, the model each agent station runs on, which QC gates stop, and
//! its settings.
//!
//! Which reviews an item goes through is the line's stages and nothing
//! else: a QC gate stops every item or none. Lines are global settings, the
//! same for every project: every edit is written to the user's own
//! `~/.factory/lines/<id>.toml`, copied from the built-in line first if need be.

use crate::app::KingdomState;
use crate::factory_api::LineCard;
use kingdom_core::flow::Station;
use kingdom_core::{Executor, GatePolicy, Isolation, ModelEffort, ModelOption, Risk, StageKind};
use leptos::prelude::*;

#[component]
pub fn LinesPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let cards = LocalResource::new(crate::factory_api::line_cards);
    let (notice, set_notice) = signal(None::<String>);
    let models = LocalResource::new(|| async {
        let options = crate::api::list_models()
            .await
            .map(|c| c.options)
            .unwrap_or_default();
        let defaults = crate::factory_api::stage_defaults()
            .await
            .unwrap_or_default();
        Models { options, defaults }
    });
    provide_context(models);
    let reload_models = Callback::new(move |note: String| {
        set_notice.set(Some(note));
        models.refetch();
    });
    let tester_options =
        Memo::new(move |_| models.get().map(|m| m.options.clone()).unwrap_or_default());
    let reload = Callback::new(move |note: String| {
        set_notice.set(Some(note));
        cards.refetch();
    });

    let body = move || {
        match cards.get() {
        None => view! { <p class="sub">"Reading the lines\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok((cards, problems))) => {
            view! {
                {(!problems.is_empty())
                    .then(|| {
                        view! {
                            <div class="callout amber small">
                                <b>"Some line files could not be read; the factory runs without them."</b>
                                <ul>{problems.into_iter().map(|p| view! { <li class="mono">{p}</li> }).collect_view()}</ul>
                            </div>
                        }
                    })}
                {cards
                    .into_iter()
                    .map(|card| view! { <LineView card=card reload=reload/> })
                    .collect_view()}
            }
            .into_any()
        }
    }
    };

    view! {
        <div class="factory-page lines">
            <div class="page-head">
                <div>
                    <h1>"Lines"</h1>
                    <p>
                        "Settings for the whole factory, in every project: the defaults every \
                         agent uses, the stations that override them, then the lines work runs on."
                    </p>
                </div>
                <div class="actions">
                    <crate::components::prompt_bar::BrowserTesterRow options=tester_options/>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            {move || notice.get().map(|n| view! { <div class="callout green small">{n}</div> })}
            <FactoryDefaults reload=reload_models/>
            <DefaultModels reload=reload_models/>
            <section class="lines-overview">
                <h2>"Lines in use"</h2>
                <p class="sub">"Each line's stations, in the order work walks them. Hover a station for what it does."</p>
                {body}
            </section>
        </div>
    }
}

/// The models on offer and each stage kind's default, loaded once a page.
#[derive(Debug, Clone, Default)]
struct Models {
    options: Vec<ModelOption>,
    defaults: Vec<crate::factory_api::StageDefault>,
}

fn station_blurb(station: Station) -> &'static str {
    match station {
        Station::Triage => "Classifies and routes the request",
        Station::Design => "Designs the change",
        Station::DesignQc => "You approve the design, or send it back",
        Station::Build => "Builds what the design says",
        Station::AgentReview => "Another agent reviews; real findings go back to Build",
        Station::ShipQc => "You approve the result for shipping",
        Station::Ship => "Rebase, merge, watch",
    }
}

fn policy_label(gate: GatePolicy) -> &'static str {
    match gate {
        GatePolicy::Always => "stops every item",
        GatePolicy::Never => "never stops",
    }
}

/// The run's own model and reasoning level: what every agent station runs on
/// unless a station override below says otherwise.
#[component]
fn FactoryDefaults(reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let models = expect_context::<LocalResource<Models>>();
    let prefs =
        LocalResource::new(|| async { crate::api::load_preferences().await.unwrap_or_default() });
    let save = Action::new(move |change: &(Option<String>, Option<String>)| {
        let change = change.clone();
        async move {
            let mut p = crate::api::load_preferences().await.unwrap_or_default();
            if let Some(m) = change.0 {
                p.model = (!m.is_empty()).then_some(m);
                p.effort = None;
            }
            if let Some(e) = change.1 {
                p.effort = (!e.is_empty()).then_some(e);
            }
            p.project = None;
            match crate::api::save_preferences(p.clone()).await {
                Ok(()) => {
                    state.error.set(None);
                    state.sync_model(&p);
                    prefs.refetch();
                    reload.run("Factory default saved.".to_string());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    view! {
        <section class="default-models factory-defaults">
            <h2>"Factory defaults"</h2>
            <p class="sub">"The model and reasoning every agent uses, unless a station says otherwise."</p>
            {move || {
                let m = models.get().unwrap_or_default();
                let p = prefs.get().unwrap_or_default();
                let chosen = p.model.clone().unwrap_or_default();
                let effort = p.effort.as_deref().and_then(ModelEffort::from_wire);
                let ids: Vec<String> = m.options.iter().filter(|o| o.can_act).map(|o| o.id.clone()).collect();
                let unavailable = !chosen.is_empty() && !ids.contains(&chosen);
                let levels = levels_for(&m, Some(chosen.clone()).filter(|c| !c.is_empty()), effort);
                view! {
                    <div class="default-model-row">
                        <span class="kind">"Every agent"</span>
                        <select class="stage-model" on:change=move |ev| { save.dispatch((Some(event_target_value(&ev)), None)); }>
                            <option value="" selected=chosen.is_empty()>"Recommended"</option>
                            {unavailable.then(|| view! {
                                <option value=chosen.clone() selected disabled>{format!("{chosen} (unavailable)")}</option>
                            })}
                            {ids.into_iter().map(|id| {
                                let on = id == chosen;
                                view! { <option value=id.clone() selected=on>{id.clone()}</option> }
                            }).collect_view()}
                        </select>
                        <EffortPick levels=levels effort=effort on_pick=Callback::new(move |e: Option<ModelEffort>| {
                            save.dispatch((None, Some(e.map(|e| e.wire_name().to_string()).unwrap_or_default())));
                        })/>
                    </div>
                }
            }}
        </section>
    }
}

/// The reasoning levels to offer for `model`, or for any model if unknown,
/// keeping `current` even when the model does not list it.
fn levels_for(m: &Models, model: Option<String>, current: Option<ModelEffort>) -> Vec<ModelEffort> {
    let mut levels = match model {
        Some(id) => m
            .options
            .iter()
            .find(|o| o.id == id)
            .map(|o| o.efforts.clone())
            .unwrap_or_default(),
        None => ModelEffort::ALL.to_vec(),
    };
    if let Some(e) = current {
        if !levels.contains(&e) {
            levels.push(e);
        }
    }
    levels
}

/// A reasoning-level picker; the empty choice is the model's own default.
#[component]
fn EffortPick(
    levels: Vec<ModelEffort>,
    effort: Option<ModelEffort>,
    on_pick: Callback<Option<ModelEffort>>,
) -> impl IntoView {
    view! {
        <select
            class="stage-effort"
            title="How hard the model reasons"
            on:change=move |ev| on_pick.run(ModelEffort::from_wire(&event_target_value(&ev)))
        >
            <option value="" selected=effort.is_none()>"Reasoning: default"</option>
            {levels
                .into_iter()
                .map(|e| {
                    let on = Some(e) == effort;
                    view! { <option value=e.wire_name() selected=on>{format!("Reasoning: {}", e.wire_name())}</option> }
                })
                .collect_view()}
        </select>
    }
}

/// One line in the overview: its stations in order, with what each does.
#[component]
fn LineView(card: LineCard, reload: Callback<String>) -> impl IntoView {
    let line = card.line.clone();
    let track = Station::ALL
        .into_iter()
        .filter_map(|station| {
            let here: Vec<usize> = (0..line.stages.len())
                .filter(|&i| Station::of_line_stage(&line, i) == Some(station))
                .collect();
            if here.is_empty() {
                return None;
            }
            let note = here
                .iter()
                .map(|&i| {
                    let s = &line.stages[i];
                    match s.kind.executor() {
                        Executor::Gate => policy_label(s.gate).to_string(),
                        _ => s.kind.label().to_string(),
                    }
                })
                .collect::<Vec<_>>()
                .join(", ");
            Some(view! {
                <span class="line-step" class:gate=station.is_gate() title=station_blurb(station)>
                    <b>{station.label()}</b>
                    {(note != station.label()).then(|| view! { <span class="tiny muted">{format!(" {note}")}</span> })}
                </span>
            })
        })
        .collect::<Vec<_>>();
    let n = track.len();
    let track = track
        .into_iter()
        .enumerate()
        .map(|(i, v)| view! { {v} {(i + 1 < n).then(|| view! { <span class="faint">" \u{2192} "</span> })} })
        .collect_view();

    view! {
        <div class="card line-card">
            <div class="row line-head">
                <h3>{line.name.clone()}</h3>
                {(!line.accepts.is_empty())
                    .then(|| view! { <span class="small muted">{format!("takes {}", line.accepts.join(", "))}</span> })}
                <span class="right small muted">{format!("{} on the line now", card.in_flight)}</span>
            </div>
            <div class="line-track small">{track}</div>
            <details class="line-more">
                <summary class="small muted">"Settings"</summary>
                <Settings card=card.clone() reload=reload/>
                <RawEditor card=card reload=reload/>
            </details>
        </div>
    }
}

/// The model each kind of agent station runs on when a line names none,
/// for every project, with a picker to change it. Kept in the user's profile.
#[component]
fn DefaultModels(reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let reset = Action::new(move |kind: &StageKind| {
        let kind = *kind;
        async move {
            match crate::factory_api::reset_stage_default(kind).await {
                Ok(()) => {
                    state.error.set(None);
                    reload.run(format!("{} now uses the factory defaults.", kind.label()));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let set_effort = Action::new(move |(kind, effort): &(StageKind, Option<ModelEffort>)| {
        let (kind, effort) = (*kind, *effort);
        async move {
            match crate::factory_api::set_stage_default_effort(kind, effort).await {
                Ok(()) => {
                    state.error.set(None);
                    let what = effort.map_or("the inherited level", |e| e.wire_name());
                    reload.run(format!("{} now reasons at {what}.", kind.label()));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let models = expect_context::<LocalResource<Models>>();
    let set = Action::new(move |(kind, model): &(StageKind, String)| {
        let (kind, model) = (*kind, model.clone());
        async move {
            match crate::factory_api::set_stage_default(kind, model.clone()).await {
                Ok(()) => {
                    state.error.set(None);
                    let what = if model.is_empty() {
                        "the factory setting".to_string()
                    } else {
                        model
                    };
                    reload.run(format!("{} now defaults to {what}.", kind.label()));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    view! {
        <section class="default-models">
            <h2>"Station overrides"</h2>
            <p class="sub">
                "Pick a model or reasoning level for one kind of station; it wins over the \
                 factory defaults on every line."
            </p>
            {move || {
                let m = models.get().unwrap_or_default();
                let m2 = m.clone();
                let ids: Vec<String> = m
                    .options
                    .iter()
                    .filter(|o| o.can_act)
                    .map(|o| o.id.clone())
                    .collect();
                m.defaults
                    .clone()
                    .into_iter()
                    .map(|d| {
                        let kind = d.kind;
                        let chosen = d.chosen.clone().unwrap_or_default();
                        let label = if d.from_profile { "Factory" } else { "Recommended" };
                        let inherited = format!("{label} ({})", d.inherited);
                        let now = if !chosen.is_empty() && chosen != d.model {
                            format!("Using {} instead", d.model)
                        } else {
                            d.model.clone()
                        };
                        let mut ids = ids.clone();
                        if !chosen.is_empty() && !ids.contains(&chosen) {
                            ids.push(chosen.clone());
                        }
                        let custom = !chosen.is_empty() || d.effort.is_some();
                        view! {
                            <div class="default-model-row">
                                <span class="kind">{kind.label()}</span>
                                <select
                                    class="stage-model"
                                    title="The model this kind of station runs on by default"
                                    on:change=move |ev| {
                                        set.dispatch((kind, event_target_value(&ev)));
                                    }
                                >
                                    <option value="" selected=chosen.is_empty()>{inherited}</option>
                                    {ids
                                        .into_iter()
                                        .map(|id| {
                                            let on = id == chosen;
                                            view! { <option value=id.clone() selected=on>{id.clone()}</option> }
                                        })
                                        .collect_view()}
                                </select>
                                <EffortPick
                                    levels=levels_for(&m2, Some(d.model.clone()), d.effort)
                                    effort=d.effort
                                    on_pick=Callback::new(move |e| { set_effort.dispatch((kind, e)); })
                                />
                                <span class="now mono">{now}</span>
                                {custom.then(|| view! {
                                    <button class="btn sm" on:click=move |_| { reset.dispatch(kind); }>
                                        "Reset"
                                    </button>
                                })}
                            </div>
                        }
                    })
                    .collect_view()
            }}
        </section>
    }
}

fn isolation_key(i: Isolation) -> &'static str {
    match i {
        Isolation::Shared => "shared",
        Isolation::Isolated => "isolated",
        Isolation::Sealed => "sealed",
    }
}

fn risk_key(r: Risk) -> &'static str {
    match r {
        Risk::Low => "low",
        Risk::Medium => "med",
        Risk::High => "high",
    }
}

/// The few settings worth a form. Anything else is in the file below it.
#[component]
fn Settings(card: LineCard, reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let line = card.line.clone();
    let opt = |x: Option<String>| x.unwrap_or_default();
    let start: Vec<(&'static str, String)> = vec![
        ("wip", opt(line.wip.map(|w| w.to_string()))),
        ("repair_loops", line.repair_loops.to_string()),
        ("isolation", isolation_key(line.isolation).to_string()),
        ("auto_dispatch", risk_key(line.auto_dispatch).to_string()),
        ("budget.usd", opt(line.budget.usd.map(|u| u.to_string()))),
        (
            "budget.wall_minutes",
            opt(line.budget.wall_minutes.map(|m| m.to_string())),
        ),
    ];
    let fields: Vec<(&'static str, RwSignal<String>)> = start
        .iter()
        .map(|(k, v)| (*k, RwSignal::new(v.clone())))
        .collect();
    let field = {
        let fields = fields.clone();
        move |key: &str| {
            fields
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, s)| *s)
                .unwrap()
        }
    };
    let start = StoredValue::new(start);
    let fields = StoredValue::new(fields);
    let (saved, set_saved) = signal(None::<&'static str>);

    let save = Action::new(move |line: &String| {
        let edits: Vec<(String, String)> = fields.with_value(|fields| {
            start.with_value(|start| {
                fields
                    .iter()
                    .zip(start)
                    .filter(|((_, now), (_, was))| now.get_untracked().trim() != was.as_str())
                    .map(|((k, now), _)| (k.to_string(), now.get_untracked().trim().to_string()))
                    .collect()
            })
        });
        let line = line.clone();
        async move {
            if edits.is_empty() {
                set_saved.set(Some("Nothing changed."));
                return;
            }
            match crate::factory_api::set_line_fields(line.clone(), edits).await {
                Ok(_) => {
                    state.error.set(None);
                    reload.run(format!("Settings written to ~/.factory/lines/{line}.toml."));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let isolation = field("isolation");
    let dispatch = field("auto_dispatch");
    let number = move |key: &'static str, label: &'static str, hint: &'static str| {
        let s = field(key);
        view! {
            <label>
                <span>{label}</span>
                <input
                    inputmode="decimal"
                    placeholder=hint
                    prop:value=move || s.get()
                    on:input=move |ev| s.set(event_target_value(&ev))
                />
            </label>
        }
    };
    let key = line.id.clone();

    view! {
        <form class="line-settings" on:submit=move |ev| {
            ev.prevent_default();
            save.dispatch(key.clone());
        }>
            {number("wip", "Most at once", "no limit")}
            {number("repair_loops", "Repair attempts", "3")}
            <label>
                <span>"Walled off"</span>
                <select on:change=move |ev| isolation.set(event_target_value(&ev))>
                    {[("shared", "On this machine"), ("isolated", "A network of its own"), ("sealed", "A machine of its own")]
                        .into_iter()
                        .map(|(k, label)| view! { <option value=k selected=move || isolation.get() == k>{label}</option> })
                        .collect_view()}
                </select>
            </label>
            <label>
                <span>"Starts unasked up to"</span>
                <select on:change=move |ev| dispatch.set(event_target_value(&ev))>
                    {[("low", "Low risk"), ("med", "Medium risk"), ("high", "High risk")]
                        .into_iter()
                        .map(|(k, label)| view! { <option value=k selected=move || dispatch.get() == k>{label}</option> })
                        .collect_view()}
                </select>
            </label>
            {number("budget.usd", "Budget, $ per item", "none")}
            {number("budget.wall_minutes", "Budget, minutes per item", "none")}
            <div class="row">
                <button class="btn sm primary" type="submit" disabled=move || save.pending().get()>
                    "Save settings"
                </button>
                <span class="tiny faint">{move || saved.get()}</span>
            </div>
        </form>
    }
}

/// The line file itself, for anything the form does not cover.
#[component]
fn RawEditor(card: LineCard, reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let text = RwSignal::new(card.raw.clone());
    let save = Action::new(move |line: &String| {
        let line = line.clone();
        let body = text.get_untracked();
        async move {
            match crate::factory_api::save_line_raw(line.clone(), body).await {
                Ok(_) => {
                    state.error.set(None);
                    reload.run(format!("Wrote ~/.factory/lines/{line}.toml."));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let key = card.line.id.clone();
    let heading = if card.own_file {
        "Edit the file"
    } else {
        "Edit the file (saving keeps your own copy, for every project)"
    };

    view! {
        <details class="raw-line">
            <summary class="small">{heading}</summary>
            <textarea
                class="mono"
                rows="18"
                spellcheck="false"
                prop:value=move || text.get()
                on:input=move |ev| text.set(event_target_value(&ev))
            ></textarea>
            <div class="row">
                <button
                    class="btn sm"
                    disabled=move || save.pending().get()
                    on:click=move |_| {
                        save.dispatch(key.clone());
                    }
                >
                    "Save file"
                </button>
            </div>
        </details>
    }
}
