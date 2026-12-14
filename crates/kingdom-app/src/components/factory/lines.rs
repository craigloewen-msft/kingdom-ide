//! The lines screen: each line's stations, the autonomy it has earned, and
//! its settings.
//!
//! Autonomy is earned, not set. The form and the file editor can lower a
//! line; only an approved promotion on the standards screen raises it, and the
//! server refuses anything else. Every edit is written to the project's own
//! `.factory/lines/<id>.toml`, copied from the built-in line first if need be.

use super::metrics::pct;
use crate::app::KingdomState;
use crate::factory_api::LineCard;
use kingdom_core::{Autonomy, Executor, GatePolicy, Isolation, Risk};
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
                        "The pipelines work flows through. A line earns autonomy by its record \
                         \u{2014} items finished, accepted first time, no escapes \u{2014} and \
                         loses it on an escape. You can always lower one; raising it is a \
                         proposal you approve on the standards screen."
                    </p>
                </div>
                <div class="actions">
                    <ProjectPick project=project set_picked=set_picked/>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            {move || notice.get().map(|n| view! { <div class="callout green small">{n}</div> })}
            {body}
        </div>
    }
}

fn executor_label(e: Executor) -> &'static str {
    match e {
        Executor::Agent => "agent",
        Executor::Checks => "checks",
        Executor::Gate => "you, if needed",
        Executor::Ship => "merge",
        Executor::Pass => "not built yet",
    }
}

#[component]
fn LineView(card: LineCard, project: String, reload: Callback<String>) -> impl IntoView {
    let line = card.line.clone();
    let count = line.stages.len();
    let stages = line
        .stages
        .iter()
        .enumerate()
        .map(|(n, s)| {
            let executor = s.kind.executor();
            let gate = executor == Executor::Gate;
            let policy = match s.gate {
                GatePolicy::Always => "always stops",
                GatePolicy::Never => "stops only on high risk",
                GatePolicy::Policy => "stops when autonomy or risk says",
            };
            let mut notes: Vec<String> = Vec::new();
            if gate {
                notes.push(policy.to_string());
            }
            if let Some(m) = &s.model {
                notes.push(m.clone());
            }
            if !s.checks.is_empty() {
                notes.push(format!("{} checks", s.checks.len()));
            }
            if let Some(w) = &s.window {
                notes.push(format!("watched {w}"));
            }
            view! {
                <div class="pnode" class:gate=gate class:auto={executor == Executor::Pass}>
                    <h4>{s.kind.label()}</h4>
                    <div class="d">{executor_label(executor)}</div>
                    {(!notes.is_empty()).then(|| view! { <div class="k">{notes.join(" \u{b7} ")}</div> })}
                </div>
                {(n + 1 < count).then(|| view! { <div class="parrow">"\u{2192}"</div> })}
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
            <div class="pipeline">{stages}</div>
            <div class="grid g2">
                <AutonomyPanel card=card.clone()/>
                <Settings card=card.clone() project=project.clone() reload=reload/>
            </div>
            <RawEditor card=card project=project reload=reload/>
        </div>
    }
}

#[component]
fn AutonomyPanel(card: LineCard) -> impl IntoView {
    let r = &card.record;
    let level = r.level;
    let toward = (r.finished as f64 / card.bar_items.max(1) as f64).min(1.0);
    let acceptance = r.acceptance();
    let next = (level.0 < Autonomy::MAX).then(|| Autonomy(level.0 + 1));
    let due = card.due.map(|to| {
        view! {
            <div class="callout green small">
                <b>{format!("Earned {to}. ")}</b>
                "A promotion waits for you on the standards screen."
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
