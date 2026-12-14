//! The frame every factory screen hangs in: brand, top bar and left nav.
//!
//! Also home to the project filter. The filter lives in the URL
//! (`?project=<name>`) so a deep link carries it, and in the profile so a
//! fresh visit starts where the last one left off. The URL wins when both say
//! something.

use crate::app::KingdomState;
use kingdom_core::{Attention, CityId, ItemState, PlanStatus};
use leptos::prelude::*;
use leptos_router::components::Outlet;
use leptos_router::hooks::{use_location, use_navigate, use_query_map};

/// One entry in the left nav.
struct NavLink {
    path: &'static str,
    icon: &'static str,
    label: &'static str,
}

const OPERATE: &[NavLink] = &[
    NavLink {
        path: "/floor",
        icon: "\u{25a6}",
        label: "Floor",
    },
    NavLink {
        path: "/intake",
        icon: "\u{21e3}",
        label: "Intake",
    },
    NavLink {
        path: "/qc",
        icon: "\u{2713}",
        label: "Quality control",
    },
    NavLink {
        path: "/andon",
        icon: "\u{2691}",
        label: "Andon",
    },
    NavLink {
        path: "/pulls",
        icon: "\u{2442}",
        label: "Pull requests",
    },
];

const CONFIGURE: &[NavLink] = &[
    NavLink {
        path: "/lines",
        icon: "\u{21c9}",
        label: "Lines",
    },
    NavLink {
        path: "/standards",
        icon: "\u{a7}",
        label: "Standards & kaizen",
    },
    NavLink {
        path: "/plant",
        icon: "\u{2699}",
        label: "Plant & resources",
    },
];

const MEASURE: &[NavLink] = &[
    NavLink {
        path: "/metrics",
        icon: "\u{25d4}",
        label: "Metrics",
    },
    NavLink {
        path: "/ledger",
        icon: "\u{2263}",
        label: "Shipped ledger",
    },
];

/// `path` with the current project filter carried along, so moving between
/// screens never drops it.
pub fn project_href(path: &str, project: Option<&CityId>) -> String {
    match project {
        Some(p) => format!("{path}?project={p}"),
        None => path.to_string(),
    }
}

/// How many of the user's plans are in each of the three states the top bar
/// counts, under the current filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Tally {
    pub working: usize,
    pub awaiting: usize,
    pub stopped: usize,
}

#[component]
pub fn Shell() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let location = use_location();
    let query = use_query_map();
    let navigate = use_navigate();

    // URL -> state. Only ever *sets*: plenty of links inside older screens
    // carry no query at all, and following one must not silently widen the
    // view to every project. "All projects" is chosen from the select, which
    // writes the state itself.
    Effect::new(move |_| {
        if let Some(p) = query.with(|q| q.get("project")).filter(|p| !p.is_empty()) {
            state.set_project(Some(CityId::new(p)));
        }
    });

    super::items::watch_items(state);

    let tally = Memo::new(move |_| {
        let project = state.project.get();
        let mut tally = state.items.with(|items| {
            let mut tally = Tally::default();
            for item in items {
                if project.as_ref().is_some_and(|c| &item.project != c) {
                    continue;
                }
                match item.state {
                    ItemState::Queued | ItemState::Running => tally.working += 1,
                    ItemState::Waiting(_) => tally.awaiting += 1,
                    ItemState::Stopped { .. } => tally.stopped += 1,
                    _ => {}
                }
            }
            tally
        });
        // Plans a line manages are counted through their item, above.
        let plans = state.kingdom.with(|k| {
            let mut tally = Tally::default();
            for plan in k
                .plans
                .iter()
                .filter(|p| !p.is_subagent() && p.managed_by.is_none())
            {
                if project.as_ref().is_some_and(|c| &plan.city != c) {
                    continue;
                }
                let attention = state.attention_of(plan);
                if attention == Some(Attention::Question) || plan.status == PlanStatus::Failed {
                    tally.stopped += 1;
                } else if attention.is_some() || plan.status == PlanStatus::AwaitingReview {
                    tally.awaiting += 1;
                } else if plan.is_busy() {
                    tally.working += 1;
                }
            }
            tally
        });
        tally.working += plans.working;
        tally.awaiting += plans.awaiting;
        tally.stopped += plans.stopped;
        tally
    });

    let projects = move || {
        state.kingdom.with(|k| {
            k.cities
                .iter()
                .map(|c| (c.id.clone(), c.name.clone()))
                .collect::<Vec<_>>()
        })
    };

    let choose_project = {
        let navigate = navigate.clone();
        move |ev: leptos::ev::Event| {
            let value = event_target_value(&ev);
            let project = (!value.is_empty()).then(|| CityId::new(value));
            let path = location.pathname.get_untracked();
            state.set_project(project.clone());
            state.remember_project();
            navigate(&project_href(&path, project.as_ref()), Default::default());
        }
    };

    // Clearing the folder locally is what returns the app to the opening
    // screen; the server call is what stops the next start reopening it.
    let leave = Action::new(move |(): &()| async move {
        if let Err(e) = crate::api::leave_kingdom().await {
            leptos::logging::warn!("could not close the folder: {e}");
        }
        state.kingdom.set(kingdom_core::Kingdom::unopened());
    });

    let nav_group = move |title: &'static str, links: &'static [NavLink]| {
        let items = links
            .iter()
            .map(|link| {
                let path = link.path;
                let active = move || {
                    let here = location.pathname.get();
                    here == path || (path == "/floor" && here.starts_with("/order/"))
                };
                let count = move || {
                    let t = tally.get();
                    match path {
                        "/floor" => Some((t.working + t.awaiting + t.stopped, "")),
                        "/qc" => Some((t.awaiting, "hot")),
                        "/andon" => Some((t.stopped, "red")),
                        _ => None,
                    }
                    .filter(|(n, _)| *n > 0)
                };
                view! {
                    <a
                        href=move || project_href(path, state.project.get().as_ref())
                        class:active=active
                    >
                        <span class="ico">{link.icon}</span>
                        {link.label}
                        {move || {
                            count()
                                .map(|(n, tint)| {
                                    view! { <span class=format!("count {tint}")>{n}</span> }
                                })
                        }}
                    </a>
                }
            })
            .collect_view();
        view! {
            <div class="group">{title}</div>
            {items}
        }
    };

    view! {
        <div class="factory-shell">
            <div class="brand">
                <span class="logo"></span>
                "Factory"
            </div>
            <div class="topbar">
                <select
                    class="project-filter"
                    title="Show one project, or all of them"
                    on:change=choose_project
                    prop:value=move || {
                        state.project.get().map(|p| p.to_string()).unwrap_or_default()
                    }
                >
                    <option value="">"All projects"</option>
                    {move || {
                        projects()
                            .into_iter()
                            .map(|(id, name)| {
                                let value = id.to_string();
                                let selected = {
                                    let id = id.clone();
                                    move || state.project.get().as_ref() == Some(&id)
                                };
                                view! {
                                    <option value=value selected=selected>
                                        {name}
                                    </option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
                <div class="spacer"></div>
                <span class="stat" title="Work with an agent on it, or queued for one">
                    <span class="dot green" class:pulse=move || { tally.get().working > 0 }></span>
                    <b>{move || tally.get().working}</b>
                    " working"
                </span>
                <span class="stat" title="Work waiting on your judgement">
                    <span class="dot blue"></span>
                    <b>{move || tally.get().awaiting}</b>
                    " awaiting you"
                </span>
                <span class="stat" title="Work that has stopped and needs you to unblock it">
                    <span class="dot red"></span>
                    <b>{move || tally.get().stopped}</b>
                    " stopped"
                </span>
                <a
                    class="btn primary"
                    href=move || {
                        format!(
                            "{}#new-order",
                            project_href("/floor", state.project.get().as_ref()),
                        )
                    }
                >
                    "+ Work order"
                </a>
            </div>
            <nav class="nav">
                {nav_group("Operate", OPERATE)}
                {nav_group("Configure", CONFIGURE)}
                {nav_group("Measure", MEASURE)}
                <div class="foot">
                    <Show when=move || state.kingdom.with(|k| k.sandbox)>
                        <span
                            class="pill amber"
                            title="Synthetic data. Nothing in this folder is real work."
                        >
                            "Proving ground"
                        </span>
                        <br/>
                    </Show>
                    <span title=move || state.kingdom.with(|k| k.root.clone())>
                        {move || state.kingdom.with(|k| k.root.clone())}
                    </span>
                    <br/>
                    {move || state.kingdom.with(|k| k.cities.len())}
                    " projects \u{b7} "
                    <button on:click=move |_| {
                        leave.dispatch(());
                    }>"Change folder"</button>
                </div>
            </nav>
            <main class="factory-main">
                <Outlet/>
            </main>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_carries_the_project_filter_only_when_there_is_one() {
        assert_eq!(project_href("/qc", None), "/qc");
        assert_eq!(
            project_href("/qc", Some(&CityId::new("agora"))),
            "/qc?project=agora"
        );
    }
}
