//! The frame every factory screen hangs in: brand, top bar and left nav.
//!
//! Also home to the project filter. The filter lives in the URL
//! (`?project=<name>`) so a deep link carries it, and in the profile so a
//! fresh visit starts where the last one left off. The URL wins when both say
//! something.

use crate::app::KingdomState;
use kingdom_core::{Attention, CityId, ItemState, Plan, PlanStatus, WorkItem};
use leptos::prelude::*;
use leptos_router::components::Outlet;
use leptos_router::hooks::{use_location, use_navigate, use_query_map};

/// One entry in the left nav.
struct NavLink {
    path: &'static str,
    icon: &'static str,
    label: &'static str,
}

/// Where work is operated from: the floor and the screens behind its stations.
const OPERATE: &[NavLink] = &[
    NavLink {
        path: "/floor",
        icon: "\u{25a6}",
        label: "Floor",
    },
    NavLink {
        path: "/queue",
        icon: "\u{2630}",
        label: "Queue",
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
        label: "Stopped work",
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
        Some(p) if path.contains('?') => format!("{path}&project={p}"),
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
    /// The user's own plans awaiting review or stopped. They show in the top
    /// bar, but not on the Quality control or Stopped work badges: those
    /// pages list work items only, and a badge must count what its page shows.
    pub plans_awaiting: usize,
    pub plans_stopped: usize,
}

/// The top bar's and the nav's counts: work items and the user's own plans,
/// under the project filter.
pub(crate) fn tally(
    items: &[WorkItem],
    plans: &[Plan],
    project: Option<&CityId>,
    attention_of: impl Fn(&Plan) -> Option<Attention>,
) -> Tally {
    let mut tally = Tally::default();
    for item in items {
        if project.is_some_and(|c| &item.project != c) {
            continue;
        }
        match item.state {
            ItemState::Queued | ItemState::Running => tally.working += 1,
            ItemState::Waiting(_) => tally.awaiting += 1,
            ItemState::Stopped { .. } => tally.stopped += 1,
            _ => {}
        }
    }
    // Plans a line manages are counted through their item, above.
    for plan in plans
        .iter()
        .filter(|p| !p.is_subagent() && p.managed_by.is_none())
    {
        if project.is_some_and(|c| &plan.city != c) {
            continue;
        }
        let attention = attention_of(plan);
        if attention == Some(Attention::Question) || plan.status == PlanStatus::Failed {
            tally.plans_stopped += 1;
        } else if attention.is_some() || plan.status == PlanStatus::AwaitingReview {
            tally.plans_awaiting += 1;
        } else if plan.is_busy() {
            tally.working += 1;
        }
    }
    tally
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
        state.items.with(|items| {
            state
                .kingdom
                .with(|k| tally(items, &k.plans, project.as_ref(), |p| state.attention_of(p)))
        })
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

    let intake_switch = Action::new(move |on: &bool| {
        let on = *on;
        async move {
            match crate::factory_api::set_intake_on(on).await {
                Ok(()) => state.intake_on.set(on),
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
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
                    let asking = move || {
                        let project = state.project.get();
                        state
                            .requests
                            .with(|rs| super::intake::needing_you(rs, project.as_ref()))
                    };
                    match path {
                        "/intake" => Some((asking(), "hot")),
                        "/floor" => Some((
                            t.working + t.awaiting + t.stopped + t.plans_awaiting + t.plans_stopped,
                            "",
                        )),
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
                <button
                    class="stat intake-switch"
                    class:off=move || !state.intake_on.get()
                    title="Off: sources are not polled and what they bring is not dispatched. Triage still runs, and orders you type still go."
                    on:click=move |_| {
                        intake_switch.dispatch(!state.intake_on.get_untracked());
                    }
                >
                    <span class=move || {
                        if state.intake_on.get() { "dot green" } else { "dot grey" }
                    }></span>
                    {move || if state.intake_on.get() { "Intake on" } else { "Intake off" }}
                </button>
                <span class="stat" title="Work with an agent on it, or queued for one">
                    <span class="dot green" class:pulse=move || { tally.get().working > 0 }></span>
                    <b>{move || tally.get().working}</b>
                    " working"
                </span>
                <span class="stat" title="Work waiting on your judgement">
                    <span class="dot blue"></span>
                    <b>{move || { let t = tally.get(); t.awaiting + t.plans_awaiting }}</b>
                    " awaiting you"
                </span>
                <span class="stat" title="Work that has stopped and needs you to unblock it">
                    <span class="dot red"></span>
                    <b>{move || { let t = tally.get(); t.stopped + t.plans_stopped }}</b>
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
    use kingdom_core::{Isolation, ModelChoice, PlanId, Workspace};

    fn plan(id: &str, status: PlanStatus) -> Plan {
        let mut plan = Plan::opened(
            PlanId::new(id),
            CityId::new("kingdom-ide"),
            "A plan",
            &ModelChoice::new("mock", None),
            Workspace::in_place("/dev/kingdom-ide"),
            Isolation::Shared,
        );
        plan.status = status;
        plan
    }

    /// The nav badge on Quality control and Andon must count what those pages
    /// show. They list work items only; a plan awaiting review or failed is not
    /// on either page, so it must not light either badge -- otherwise the user
    /// sees "2" and clicks through to an empty screen.
    #[test]
    fn the_qc_and_andon_badges_count_only_what_those_pages_list() {
        let plans = vec![
            plan("plan-a", PlanStatus::AwaitingReview),
            plan("plan-b", PlanStatus::AwaitingReview),
            plan("plan-c", PlanStatus::Failed),
        ];
        let t = tally(&[], &plans, None, |_| None);
        assert_eq!(
            t.awaiting, 0,
            "Quality control shows nothing, yet its badge says {}",
            t.awaiting
        );
        assert_eq!(
            t.stopped, 0,
            "Andon shows nothing, yet its badge says {}",
            t.stopped
        );
    }

    #[test]
    fn operate_lists_the_floor_and_its_detail_screens() {
        let paths: Vec<_> = OPERATE.iter().map(|l| l.path).collect();
        assert_eq!(
            paths,
            ["/floor", "/queue", "/intake", "/qc", "/andon", "/pulls"]
        );
    }

    #[test]
    fn a_link_carries_the_project_filter_only_when_there_is_one() {
        assert_eq!(project_href("/qc", None), "/qc");
        assert_eq!(
            project_href("/qc", Some(&CityId::new("agora"))),
            "/qc?project=agora"
        );
        assert_eq!(
            project_href("/intake?request=RQ-1", Some(&CityId::new("agora"))),
            "/intake?request=RQ-1&project=agora"
        );
    }
}
