//! The lines screen: each line laid along the seven stations every line
//! walks, the model each agent station runs on, which QC gates stop, and
//! its settings.
//!
//! Which reviews an item goes through is the line's stages and nothing
//! else: a QC gate stops every item or none. Every edit is written to the project's own
//! `.factory/lines/<id>.toml`, copied from the built-in line first if need be.

use crate::app::KingdomState;
use crate::factory_api::LineCard;
use kingdom_core::flow::Station;
use kingdom_core::{Executor, GatePolicy, Isolation, ModelOption, Risk, StageKind};
use leptos::prelude::*;

/// The project a per-project screen shows: the filter's, or -- when the
/// filter shows every project -- the one picked on the page, defaulting to
/// the first.
pub(crate) fn chosen_project(
    state: KingdomState,
    picked: ReadSignal<Option<String>>,
) -> Signal<Option<String>> {
    // Derived, not a `Memo`: a memo that changes while hydrating does not
    // wake a `LocalResource` that already read it, so a deep link to
    // `?project=` would keep the first city's lines.
    Signal::derive(move || {
        state
            .project
            .get()
            .single()
            .map(|p| p.to_string())
            .or_else(|| picked.get())
            .or_else(|| {
                state
                    .kingdom
                    .with(|k| k.cities.first().map(|c| c.id.to_string()))
            })
    })
}

/// The picker that stands in for the filter on a per-project screen.
#[component]
pub(crate) fn ProjectPick(
    project: Signal<Option<String>>,
    set_picked: WriteSignal<Option<String>>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    view! {
        <Show when=move || state.project.with(|p| p.single().is_none())>
            <label class="small muted project-pick">
                "Project "
                <select on:change=move |ev| set_picked.set(Some(event_target_value(&ev)))>
                    {move || {
                        let now = project.get();
                        state
                            .kingdom
                            .with(|k| {
                                k.cities
                                    .iter()
                                    .map(|c| {
                                        let id = c.id.to_string();
                                        let on = now.as_deref() == Some(id.as_str());
                                        view! {
                                            <option value=id.clone() selected=on>{c.name.clone()}</option>
                                        }
                                    })
                                    .collect_view()
                            })
                    }}
                </select>
            </label>
        </Show>
    }
}

#[component]
pub fn LinesPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (picked, set_picked) = signal(None::<String>);
    let project = chosen_project(state, picked);
    let cards = LocalResource::new(move || {
        let project = project.get();
        async move {
            match project {
                Some(p) => crate::factory_api::line_cards(p).await,
                None => Ok((Vec::new(), Vec::new())),
            }
        }
    });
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

    let body = move || match cards.get() {
        None => view! { <p class="sub">"Reading the lines\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok((cards, problems))) => {
            let project = project.get_untracked().unwrap_or_default();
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
                    .map(|card| view! { <LineView card=card project=project.clone() reload=reload/> })
                    .collect_view()}
            }
            .into_any()
        }
    };

    view! {
        <div class="factory-page lines">
            <div class="page-head">
                <div>
                    <h1>"Lines"</h1>
                    <p>
                        "Every line walks the same seven stations, left to right: Triage, \
                         Design, Design QC, Build, Agent review, Ship QC, Ship. A line may \
                         skip a station. A station left on its default runs on the model \
                         set under Default models below; a model picked on the station \
                         itself wins for that line."
                    </p>
                </div>
                <div class="actions">
                    <crate::components::prompt_bar::BrowserTesterRow options=tester_options/>
                    <ProjectPick project=project set_picked=set_picked/>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            {move || notice.get().map(|n| view! { <div class="callout green small">{n}</div> })}
            <DefaultModels reload=reload_models/>
            {body}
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

#[component]
fn LineView(card: LineCard, project: String, reload: Callback<String>) -> impl IntoView {
    let line = card.line.clone();
    let track = Station::ALL
        .into_iter()
        .map(|station| {
            let here: Vec<usize> = (0..line.stages.len())
                .filter(|&i| Station::of_line_stage(&line, i) == Some(station))
                .collect();
            let skipped = here.is_empty();
            let stages = here
                .into_iter()
                .map(|i| {
                    let s = line.stages[i].clone();
                    let executor = s.kind.executor();
                    let detail = match executor {
                        Executor::Agent => view! {
                            <StageModel project=project.clone() line=line.id.clone() index=i stage=s.clone() reload=reload/>
                        }
                        .into_any(),
                        Executor::Gate => view! { <div class="k">{policy_label(s.gate)}</div> }.into_any(),
                        Executor::Ship => view! { <div class="k">"merge"</div> }.into_any(),
                        Executor::Pass if s.kind == StageKind::Triage => {
                            view! { <StageModel project=project.clone() line=line.id.clone() index=i stage=s.clone() reload=reload/> }
                                .into_any()
                        }
                        Executor::Pass => view! { <div class="k">"walks through"</div> }.into_any(),
                    };
                    view! {
                        <div class="stage">
                            <div class="small">{s.kind.label()}</div>
                            {detail}
                            {s.window.clone().map(|w| view! { <div class="k">{format!("watched {w}")}</div> })}
                        </div>
                    }
                })
                .collect_view();
            view! {
                <div class="pnode" class:gate=station.is_gate() class:skipped=skipped>
                    <h4>{station.label()}</h4>
                    <div class="d">{station_blurb(station)}</div>
                    {if skipped {
                        view! { <div class="k">"not on this line"</div> }.into_any()
                    } else {
                        stages.into_any()
                    }}
                </div>
            }
        })
        .collect_view();

    view! {
        <div class="card line-card">
            <div class="row line-head">
                <h2>{line.name.clone()}</h2>
                <span class="mono tiny faint">{format!("{}.toml", line.id)}</span>
                <span class="pill">{if card.own_file { "this project's file".to_string() } else { line.origin.label() }}</span>
                {(!line.accepts.is_empty())
                    .then(|| view! { <span class="small muted">{format!("takes {}", line.accepts.join(", "))}</span> })}
                <span class="right small muted">{format!("{} on the line now", card.in_flight)}</span>
            </div>
            <div class="pipeline stations7">{track}</div>
            <Settings card=card.clone() project=project.clone() reload=reload/>
            <RawEditor card=card project=project reload=reload/>
        </div>
    }
}

/// The model each kind of agent station runs on when a line names none,
/// for every project, with a picker to change it. Kept in the user's profile.
#[component]
fn DefaultModels(reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let models = expect_context::<LocalResource<Models>>();
    let set = Action::new(move |(kind, model): &(StageKind, String)| {
        let (kind, model) = (*kind, model.clone());
        async move {
            match crate::factory_api::set_stage_default(kind, model.clone()).await {
                Ok(()) => {
                    state.error.set(None);
                    let what = if model.is_empty() {
                        "its built-in default".to_string()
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
            <h2>"Default models"</h2>
            <p class="sub">
                "What each kind of station runs on when its line leaves it on the default, \
                 in every project."
            </p>
            {move || {
                let m = models.get().unwrap_or_default();
                let ids: Vec<String> = m
                    .options
                    .iter()
                    .filter(|o| o.can_act)
                    .map(|o| o.id.clone())
                    .collect();
                m.defaults
                    .into_iter()
                    .map(|d| {
                        let kind = d.kind;
                        let chosen = d.chosen.clone().unwrap_or_default();
                        let built_in = d
                            .built_in
                            .clone()
                            .map(|b| format!("Built-in ({b})"))
                            .unwrap_or_else(|| "Built-in (the run's model)".to_string());
                        let now = d.model.clone().unwrap_or_else(|| "the run's model".to_string());
                        let mut ids = ids.clone();
                        if !chosen.is_empty() && !ids.contains(&chosen) {
                            ids.push(chosen.clone());
                        }
                        let custom = !chosen.is_empty();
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
                                    <option value="" selected=!custom>{built_in}</option>
                                    {ids
                                        .into_iter()
                                        .map(|id| {
                                            let on = id == chosen;
                                            view! { <option value=id.clone() selected=on>{id.clone()}</option> }
                                        })
                                        .collect_view()}
                                </select>
                                <span class="now mono">{now}</span>
                                {custom.then(|| view! {
                                    <button class="btn sm" on:click=move |_| { set.dispatch((kind, String::new())); }>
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

/// The model picker for one agent station of a line.
#[component]
fn StageModel(
    project: String,
    line: String,
    index: usize,
    stage: kingdom_core::Stage,
    reload: Callback<String>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let models = expect_context::<LocalResource<Models>>();
    let current = stage.model.clone().unwrap_or_default();
    let kind = stage.kind;
    let label = kind.label();
    let set = Action::new(move |model: &String| {
        let (project, line, model) = (project.clone(), line.clone(), model.clone());
        async move {
            match crate::factory_api::set_stage_model(project, line.clone(), index, model.clone())
                .await
            {
                Ok(_) => {
                    state.error.set(None);
                    let what = if model.is_empty() {
                        "its default".to_string()
                    } else {
                        model
                    };
                    reload.run(format!("{label} on {line} now runs on {what}."));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    view! {
        <select
            class="stage-model"
            title="The model this station runs on"
            on:change=move |ev| {
                set.dispatch(event_target_value(&ev));
            }
        >
            {move || {
                let m = models.get().unwrap_or_default();
                let default = m
                    .defaults
                    .iter()
                    .find(|d| d.kind == kind)
                    .and_then(|d| d.model.clone())
                    .map(|id| format!("Default ({id})"))
                    .unwrap_or_else(|| "Default (the run's model)".to_string());
                let mut ids: Vec<String> = m.options.iter().filter(|o| o.can_act).map(|o| o.id.clone()).collect();
                if !current.is_empty() && !ids.contains(&current) {
                    ids.push(current.clone());
                }
                let cur = current.clone();
                view! {
                    <option value="" selected=cur.is_empty()>{default}</option>
                    {ids
                        .into_iter()
                        .map(|id| {
                            let on = id == cur;
                            view! { <option value=id.clone() selected=on>{id.clone()}</option> }
                        })
                        .collect_view()}
                }
            }}
        </select>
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
fn Settings(card: LineCard, project: String, reload: Callback<String>) -> impl IntoView {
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

    let save = Action::new(move |(project, line): &(String, String)| {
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
        let (project, line) = (project.clone(), line.clone());
        async move {
            if edits.is_empty() {
                set_saved.set(Some("Nothing changed."));
                return;
            }
            match crate::factory_api::set_line_fields(project, line.clone(), edits).await {
                Ok(_) => {
                    state.error.set(None);
                    reload.run(format!("Settings written to .factory/lines/{line}.toml."));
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
    let key = (project, line.id.clone());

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
fn RawEditor(card: LineCard, project: String, reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let text = RwSignal::new(card.raw.clone());
    let save = Action::new(move |(project, line): &(String, String)| {
        let (project, line) = (project.clone(), line.clone());
        let body = text.get_untracked();
        async move {
            match crate::factory_api::save_line_raw(project, line.clone(), body).await {
                Ok(_) => {
                    state.error.set(None);
                    reload.run(format!("Wrote .factory/lines/{line}.toml."));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let key = (project, card.line.id.clone());
    let heading = if card.own_file {
        "Edit the file"
    } else {
        "Edit the file (saving gives this project its own copy)"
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
