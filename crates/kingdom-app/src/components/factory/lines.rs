//! The lines screen: each line laid along the seven stations every line
//! walks, the model each agent station runs on, the autonomy the line has
//! earned, and its settings.
//!
//! Autonomy is earned, not set. The form and the file editor can lower a
//! line; "Raise" lifts it one level once its record clears the bar, and the
//! server refuses anything else. Every edit is written to the project's own
//! `.factory/lines/<id>.toml`, copied from the built-in line first if need be.

use super::metrics::pct;
use crate::app::KingdomState;
use crate::factory_api::LineCard;
use kingdom_core::flow::Station;
use kingdom_core::{Autonomy, Executor, GatePolicy, Isolation, ModelOption, Risk, StageKind};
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
        <Show when=move || state.project.with(|p| p.is_none())>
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
    let tester_options =
        Memo::new(move |_| models.get().map(|m| m.options.clone()).unwrap_or_default());
    let (notice, set_notice) = signal(None::<String>);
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
                         skip a station. Pick the model each agent station runs on; a \
                         station left on its default gets a cheap model for triage, the \
                         strongest for design and review, and a standard one for building."
                    </p>
                </div>
                <div class="actions">
                    <crate::components::prompt_bar::BrowserTesterRow options=tester_options/>
                    <ProjectPick project=project set_picked=set_picked/>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            {move || notice.get().map(|n| view! { <div class="callout green small">{n}</div> })}
            {body}
        </div>
    }
}

/// The models on offer and each stage kind's default, loaded once a page.
#[derive(Debug, Clone, Default)]
struct Models {
    options: Vec<ModelOption>,
    defaults: Vec<(StageKind, String)>,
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
        GatePolicy::Always => "always stops",
        GatePolicy::Never => "stops only on high risk",
        GatePolicy::Policy => "stops when autonomy or risk says",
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
            <div class="grid g2">
                <AutonomyPanel card=card.clone() project=project.clone() reload=reload/>
                <Settings card=card.clone() project=project.clone() reload=reload/>
            </div>
            <RawEditor card=card project=project reload=reload/>
        </div>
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
                    .find(|(k, _)| *k == kind)
                    .map(|(_, id)| format!("Default ({id})"))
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

#[component]
fn AutonomyPanel(card: LineCard, project: String, reload: Callback<String>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let line_id = card.line.id.clone();
    let raise = Action::new(move |_: &()| {
        let (project, line) = (project.clone(), line_id.clone());
        async move {
            match crate::factory_api::promote_line(project, line).await {
                Ok(l) => {
                    state.error.set(None);
                    reload.run(format!("{} raised to {}.", l.name, l.autonomy));
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let r = &card.record;
    let level = r.level;
    let toward = (r.finished as f64 / card.bar_items.max(1) as f64).min(1.0);
    let acceptance = r.acceptance();
    let next = (level.0 < Autonomy::MAX).then(|| Autonomy(level.0 + 1));
    let due = card.due.map(|to| {
        view! {
            <div class="callout green small">
                <b>{format!("Earned {to}. ")}</b>
                <button class="btn sm primary" disabled=move || raise.pending().get() on:click=move |_| {
                    raise.dispatch(());
                }>
                    {format!("Raise to {to}")}
                </button>
            </div>
        }
    });

    view! {
        <div class="autonomy-panel">
            <div class="autonomy">
                {(0..=Autonomy::MAX)
                    .map(|n| {
                        view! {
                            <span class:on={n == level.0} class:below={n < level.0}>
                                {format!("L{n}")}
                            </span>
                        }
                    })
                    .collect_view()}
            </div>
            <div class="level-name">{level.to_string()}</div>
            <p class="small">{card.meaning.clone()}</p>
            {match next {
                None => view! { <p class="small muted">"The top of the ladder."</p> }.into_any(),
                Some(next) => {
                    view! {
                        <div class="bar-to-next">
                            <div class="tiny muted">{format!("Toward {next}")}</div>
                            <div class="stream-row">
                                <span class="small">"Finished at this level"</span>
                                <span class="tiny faint right">{format!("{} of {}", r.finished, card.bar_items)}</span>
                                <div class="bar green"><i style=format!("width:{:.0}%", toward * 100.0)></i></div>
                            </div>
                            <div class="stream-row">
                                <span class="small">"Accepted first time"</span>
                                <span class="tiny faint right">
                                    {format!("{} (needs {})", pct(acceptance), pct(Some(card.bar_accepted)))}
                                </span>
                                <div class={if acceptance.unwrap_or(0.0) >= card.bar_accepted { "bar green" } else { "bar" }}>
                                    <i style=format!("width:{:.0}%", acceptance.unwrap_or(0.0) * 100.0)></i>
                                </div>
                            </div>
                            <div class="small" class:no={r.recent_escapes > 0}>
                                {if r.recent_escapes == 0 {
                                    format!("No escapes in the last {} days.", card.bar_clean_days)
                                } else {
                                    format!("{} escape(s) in the last {} days.", r.recent_escapes, card.bar_clean_days)
                                }}
                            </div>
                            {(!card.missing.is_empty())
                                .then(|| {
                                    view! {
                                        <ul class="small missing">
                                            {card.missing.iter().map(|m| view! { <li>{m.clone()}</li> }).collect_view()}
                                        </ul>
                                    }
                                })}
                            {card.next_meaning.clone().map(|m| view! { <p class="tiny faint">{format!("At {next}: {m}")}</p> })}
                        </div>
                    }
                    .into_any()
                }
            }}
            {due}
        </div>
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
        ("autonomy", line.autonomy.0.to_string()),
        ("wip", opt(line.wip.map(|w| w.to_string()))),
        ("sample_every", line.sample_every.to_string()),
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

    let autonomy = field("autonomy");
    let isolation = field("isolation");
    let dispatch = field("auto_dispatch");
    let level = line.autonomy.0;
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
            <label>
                <span>"Autonomy"</span>
                <select on:change=move |ev| autonomy.set(event_target_value(&ev))>
                    {(0..=level)
                        .map(|n| {
                            view! {
                                <option value=n.to_string() selected=n == level>
                                    {Autonomy(n).to_string()}
                                </option>
                            }
                        })
                        .collect_view()}
                </select>
            </label>
            {number("wip", "Most at once", "no limit")}
            {number("sample_every", "At L3, check one in", "10")}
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
            <p class="tiny faint">"Autonomy only goes down here. To raise it, a line has to earn it."</p>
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
