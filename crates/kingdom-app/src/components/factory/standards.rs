//! The standards screen: what every agent is given, and the improvements the
//! factory proposes to it (SPEC §10).
//!
//! Kaizen proposals come from the retro, which reads the record -- rework,
//! escapes, stops, lines that have earned more autonomy -- and files what it
//! finds. Nothing changes until the user applies a proposal; dismissing one
//! needs a reason, so the same idea is not proposed again blind.

use super::lines::{chosen_project, ProjectPick};
use super::project_href;
use crate::app::KingdomState;
use crate::factory_api::Recipe;
use kingdom_core::{Change, KaizenProposal, KaizenState};
use leptos::prelude::*;

#[component]
pub fn StandardsPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (picked, set_picked) = signal(None::<String>);
    let project = chosen_project(state, picked);
    let proposals = LocalResource::new(crate::factory_api::list_kaizen);
    let recipe = LocalResource::new(move || {
        let project = project.get();
        async move {
            match project {
                Some(p) => crate::factory_api::agent_recipe(p).await.map(Some),
                None => Ok(None),
            }
        }
    });
    let (retro_note, set_retro_note) = signal(None::<String>);
    let retro = Action::new(move |_: &()| {
        let project = state.project.get_untracked().map(|p| p.to_string());
        async move {
            match crate::factory_api::run_retro(project).await {
                Ok(0) => set_retro_note.set(Some("Nothing new to propose.".into())),
                Ok(n) => {
                    set_retro_note.set(Some(format!("{n} new proposal(s).")));
                    proposals.refetch();
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let changed = Callback::new(move |_: ()| proposals.refetch());

    let kaizen = move || match proposals.get() {
        None => view! { <p class="sub">"Reading proposals\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok(mut all)) => {
            let filter = state.project.get();
            all.retain(|k| filter.as_ref().is_none_or(|p| &k.project == p));
            all.sort_by_key(|k| (!k.is_open(), std::cmp::Reverse(k.number())));
            if all.is_empty() {
                return view! {
                    <div class="card">
                        <p class="muted">
                            "No proposals yet. The retro runs once a day and files one when the \
                             record shows something worth changing."
                        </p>
                    </div>
                }
                .into_any();
            }
            all.into_iter()
                .map(|k| view! { <Proposal k=k changed=changed/> })
                .collect_view()
                .into_any()
        }
    };

    let recipe_view = move || match recipe.get() {
        None => view! { <p class="sub">"Reading the recipe\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok(None)) => {
            view! { <p class="muted">"Open a project to see its recipe."</p> }.into_any()
        }
        Some(Ok(Some(r))) => view! { <RecipeView r=r/> }.into_any(),
    };

    view! {
        <div class="factory-page standards">
            <div class="page-head">
                <div>
                    <h1>"Standards & kaizen"</h1>
                    <p>
                        "Improvements the factory proposes from its own record, and exactly what \
                         every agent is given before it starts. Nothing changes until you apply it."
                    </p>
                </div>
                <div class="actions">
                    <span class="tiny faint">{move || retro_note.get()}</span>
                    <button class="btn" disabled=move || retro.pending().get() on:click=move |_| {
                        retro.dispatch(());
                    }>
                        "Run the retro now"
                    </button>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            <h2 class="section">"Kaizen proposals"</h2>
            <div class="proposals">{kaizen}</div>
            <div class="row section-head">
                <h2 class="section">"The agent recipe"</h2>
                <span class="right"></span>
                <ProjectPick project=project set_picked=set_picked/>
            </div>
            {recipe_view}
        </div>
    }
}

fn state_pill(s: &KaizenState) -> (&'static str, &'static str) {
    match s {
        KaizenState::Open => ("Open", "blue"),
        KaizenState::Applied { .. } => ("Applied", "green"),
        KaizenState::Dismissed { .. } => ("Dismissed", ""),
    }
}

#[component]
fn Proposal(k: KaizenProposal, changed: Callback<()>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (reason, set_reason) = signal(String::new());
    let (dismissing, set_dismissing) = signal(false);
    let act = Action::new(move |(id, dismiss): &(String, bool)| {
        let (id, dismiss) = (id.clone(), *dismiss);
        let why = reason.get_untracked();
        async move {
            let done = if dismiss {
                crate::factory_api::dismiss_kaizen(id, why).await
            } else {
                crate::factory_api::apply_kaizen(id).await
            };
            match done {
                Ok(_) => {
                    state.error.set(None);
                    changed.run(());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let (label, tint) = state_pill(&k.state);
    let open = k.is_open();
    let city = state
        .kingdom
        .with_untracked(|kd| kd.city(&k.project).map(|c| c.name.clone()))
        .unwrap_or_else(|| k.project.to_string());
    let change = match &k.change {
        Change::Guidance { file, append } => view! {
            <div class="small">{format!("Add to {file}:")}</div>
            <div class="diff">
                <div class="fh">{file.clone()}</div>
                {append
                    .lines()
                    .map(|l| view! { <div class="l add">{format!("+ {l}")}</div> })
                    .collect_view()}
            </div>
            <div class="tiny faint">
                "Applying opens a work order on the change line to make this edit, so it is built and checked like any other."
            </div>
        }
        .into_any(),
        other => view! { <div class="change small"><b>{other.describe()}</b></div> }.into_any(),
    };
    let settled = match &k.state {
        KaizenState::Open => None,
        KaizenState::Applied { note, .. } => Some(format!("Applied: {note}")),
        KaizenState::Dismissed { reason, .. } => Some(format!("Dismissed: {reason}")),
    };
    let apply_label = match k.change {
        Change::Demoted { .. } => "Acknowledge",
        Change::Guidance { .. } => "Open a work order",
        _ => "Apply",
    };
    let project = state.project.get_untracked();
    let orders = k
        .items
        .iter()
        .map(|id| {
            let href = project_href(&format!("/order/{id}"), project.as_ref());
            view! { <a class="mono small" href=href>{id.to_string()}</a> }
        })
        .collect_view();
    let id = StoredValue::new(k.id.clone());

    view! {
        <div class="card proposal" class:closed=!open>
            <div class="row">
                <span class="mono faint">{k.id.clone()}</span>
                <b>{k.title.clone()}</b>
                <span class=format!("pill {tint}")>{label}</span>
                <span class="right tiny faint">{format!("{city} \u{b7} {}", k.raised_by)}</span>
            </div>
            <p class="small">{k.why.clone()}</p>
            {(!k.evidence.is_empty())
                .then(|| {
                    view! {
                        <ul class="small evidence">
                            {k.evidence.iter().map(|e| view! { <li>{e.clone()}</li> }).collect_view()}
                        </ul>
                    }
                })}
            {(!k.items.is_empty()).then(|| view! { <div class="row wrap tiny">"Orders: "{orders}</div> })}
            {change}
            {settled.map(|s| view! { <div class="tiny muted">{s}</div> })}
            <Show when=move || open>
                <div class="row">
                    <button
                        class="btn sm good"
                        disabled=move || act.pending().get()
                        on:click=move |_| {
                            act.dispatch((id.get_value(), false));
                        }
                    >
                        {apply_label}
                    </button>
                    <button class="btn sm ghost" on:click=move |_| set_dismissing.update(|d| *d = !*d)>
                        "Dismiss\u{2026}"
                    </button>
                </div>
                <Show when=move || dismissing.get()>
                    {
                        view! {
                            <div class="row">
                                <input
                                    class="grow"
                                    placeholder="Why not? (kept, so it is not proposed again blind)"
                                    prop:value=move || reason.get()
                                    on:input=move |ev| set_reason.set(event_target_value(&ev))
                                />
                                <button
                                    class="btn sm"
                                    disabled=move || act.pending().get() || reason.with(|r| r.trim().is_empty())
                                    on:click=move |_| {
                                        act.dispatch((id.get_value(), true));
                                    }
                                >
                                    "Dismiss"
                                </button>
                            </div>
                        }
                    }
                </Show>
            </Show>
        </div>
    }
}

fn kb(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    }
}

#[component]
fn RecipeView(r: Recipe) -> impl IntoView {
    let used: usize = r
        .guidance
        .iter()
        .filter(|g| g.used == "read")
        .map(|g| g.bytes)
        .sum();
    let share = used as f64 / r.guidance_limit.max(1) as f64;
    view! {
        <div class="grid g-main-side recipe">
            <div class="card">
                <h2>"In the order an agent reads it"</h2>
                <ol class="recipe-steps">
                    <li>
                        <b>"The factory's own instructions"</b>
                        <span class="tiny faint">{format!(" {}", kb(r.base_bytes))}</span>
                    </li>
                    <li>
                        <b>"Guidance files"</b>
                        <span class="tiny faint">{format!(" {} of {} allowed", kb(used), kb(r.guidance_limit))}</span>
                        <div class={if share > 0.9 { "bar red" } else { "bar" }}>
                            <i style=format!("width:{:.0}%", (share * 100.0).min(100.0))></i>
                        </div>
                        <table class="t small">
                            <tbody>
                                {r.guidance
                                    .iter()
                                    .map(|g| {
                                        let tint = if g.used == "read" { "green" } else { "red" };
                                        let body = g.body.clone();
                                        view! {
                                            <tr>
                                                <td class="mono">{g.path.clone()}</td>
                                                <td>{kb(g.bytes)}</td>
                                                <td><span class=format!("pill {tint}")>{g.used.clone()}</span></td>
                                            </tr>
                                            <tr class="guidance-body">
                                                <td colspan="3">
                                                    <details>
                                                        <summary class="tiny">"read it"</summary>
                                                        <pre>{body}</pre>
                                                    </details>
                                                </td>
                                            </tr>
                                        }
                                    })
                                    .collect_view()}
                            </tbody>
                        </table>
                        {r.guidance.is_empty().then(|| view! { <p class="tiny muted">"No AGENTS.md or similar in this project."</p> })}
                    </li>
                    <li>
                        <b>"The charter"</b>
                        <span class="tiny faint mono">{format!(" {}", r.charter_path)}</span>
                        {match r.charter.clone() {
                            Some(text) => view! { <pre class="charter">{text}</pre> }.into_any(),
                            None => view! {
                                <p class="tiny muted">
                                    "No charter yet. A charter says what this project is for and what is \
                                     off-limits; the first agent stage of every order reads it, and any \
                                     paths it marks sensitive raise an item's risk."
                                </p>
                            }
                            .into_any(),
                        }}
                    </li>
                    <li>
                        <b>"The stage brief"</b>
                        {r.stages
                            .iter()
                            .map(|(name, brief)| {
                                view! {
                                    <details>
                                        <summary class="small">{name.clone()}</summary>
                                        <pre>{brief.clone()}</pre>
                                    </details>
                                }
                            })
                            .collect_view()}
                    </li>
                </ol>
            </div>
            <div class="side">
                <div class="card">
                    <h2>"Treated as sensitive"</h2>
                    <p class="tiny faint">"Touching one of these makes an item high risk, so a person sees it."</p>
                    <div class="row wrap">
                        {r.sensitive.iter().map(|s| view! { <code class="chip">{s.clone()}</code> }).collect_view()}
                    </div>
                </div>
                <div class="card">
                    <h2>"Skills"</h2>
                    {if r.skills.is_empty() {
                        view! { <p class="tiny muted">"None installed."</p> }.into_any()
                    } else {
                        view! {
                            <dl class="kv small">
                                {r.skills
                                    .iter()
                                    .map(|(n, d)| view! { <dt>{n.clone()}</dt><dd>{d.clone()}</dd> })
                                    .collect_view()}
                            </dl>
                        }
                        .into_any()
                    }}
                </div>
                <div class="card">
                    <h2>"Remits"</h2>
                    {r.remits
                        .iter()
                        .map(|(level, text)| {
                            view! {
                                <details>
                                    <summary class="small">{level.clone()}</summary>
                                    <pre>{text.clone()}</pre>
                                </details>
                            }
                        })
                        .collect_view()}
                </div>
            </div>
        </div>
    }
}
