//! The floor: every piece of work in the factory, grouped by where it stands.
//!
//! Work orders stand in station columns, one per kind of stage. Below them,
//! the conversations the user holds with one agent directly -- the pre-factory
//! way of working, kept for the jobs that are a conversation rather than an
//! order.

use super::items::{filtered, ItemCard};
use super::order::absorb;
use super::{badge_for, project_href, rail_clock, since};
use crate::app::KingdomState;
use crate::components::conversation::clock;
use crate::components::PromptBar;
use kingdom_core::flow::{station_of, Station};
use kingdom_core::{Attention, CityId, Plan, PlanStatus, Request, WorkItem};
use leptos::prelude::*;

/// The station a direct conversation stands at, or `None` once it is settled.
///
/// Pure, so the rule is tested rather than eyeballed: a question outranks
/// everything, because a plan parked on one needs the user whatever its
/// status says.
pub(crate) fn station_of_plan(plan: &Plan, attention: Option<Attention>) -> Option<Station> {
    match (attention, plan.status) {
        (Some(Attention::Question), _) | (_, PlanStatus::Failed) => Some(Station::ShipQc),
        (_, PlanStatus::Merged | PlanStatus::Archived) => None,
        (Some(Attention::Proposal), _) => Some(Station::DesignQc),
        (Some(_), _) | (_, PlanStatus::AwaitingReview) => Some(Station::ShipQc),
        (None, PlanStatus::Drafting) => Some(Station::Build),
    }
}

/// The station an open request stands at: triage, waiting on the user or not
/// -- a request has no design yet.
fn station_of_request(request: &Request) -> Option<Station> {
    match request.state {
        ref s if s.is_open() => Some(Station::Triage),
        _ => None,
    }
}

/// What a station holds, under its name.
fn station_blurb(station: Station) -> &'static str {
    match station {
        Station::Triage => "Issues, pull requests and requests being classified",
        Station::Design => "An agent is designing the change",
        Station::DesignQc => "A design waiting for your go-ahead or notes",
        Station::Build => "An agent is building what the design says",
        Station::AgentReview => "Another agent is reviewing the change",
        Station::ShipQc => "Finished work waiting for your judgement",
        Station::Ship => "The last check, and the merge queue",
    }
}

/// The detail screens a station's header links to.
fn station_links(station: Station) -> &'static [(&'static str, &'static str)] {
    match station {
        Station::Triage => &[("/intake", "Intake"), ("/pulls", "Pull requests")],
        Station::Design | Station::Build | Station::AgentReview => &[],
        Station::DesignQc => &[("/qc", "Reviews")],
        Station::ShipQc => &[("/qc", "Reviews"), ("/andon", "Stopped")],
        Station::Ship => &[("/queue", "Queue"), ("/ledger", "Ledger")],
    }
}

/// How many settled items "Recently finished" shows.
const SETTLED_SHOWN: usize = 12;

#[component]
pub fn Floor() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let now = rail_clock();

    // The new-work target follows the filter, so "+ Work order" under a
    // filtered floor files the order in that project without asking again.
    Effect::new(move |_| {
        if let Some(project) = state.project.get().single().cloned() {
            state.selected.set(Some(project));
        }
    });

    let items = Memo::new(move |_| filtered(state));

    let finished = Memo::new(move |_| {
        let mut done: Vec<WorkItem> = items.with(|items| {
            items
                .iter()
                .filter(|i| i.state.is_settled())
                .cloned()
                .collect()
        });
        done.sort_by_key(|i| std::cmp::Reverse(i.updated_at));
        done.truncate(SETTLED_SHOWN);
        done
    });

    let plans = Memo::new(move |_| {
        let project = state.project.get();
        state.kingdom.with(|k| {
            let mut plans: Vec<Plan> = k
                .plans
                .iter()
                .filter(|p| !p.is_subagent() && p.managed_by.is_none() && !p.is_discussion())
                .filter(|p| project.includes(&p.city))
                .cloned()
                .collect();
            plans
                .sort_by_key(|p| std::cmp::Reverse(state.activity_of(&p.id).or(p.last_activity())));
            plans
        })
    });

    let requests = Memo::new(move |_| {
        let project = state.project.get();
        state.requests.with(|rs| {
            rs.iter()
                .filter(|r| project.includes(&r.project))
                .cloned()
                .collect::<Vec<_>>()
        })
    });

    let stations = Station::ALL
        .iter()
        .map(|&station| {
            let here = Memo::new(move |_| {
                items.with(|items| {
                    items
                        .iter()
                        .filter(|i| station_of(i) == Some(station))
                        .cloned()
                        .collect::<Vec<_>>()
                })
            });
            let plans_here = Memo::new(move |_| {
                plans.with(|ps| {
                    ps.iter()
                        .filter(|p| station_of_plan(p, state.attention_of(p)) == Some(station))
                        .cloned()
                        .collect::<Vec<_>>()
                })
            });
            let requests_here = Memo::new(move |_| {
                requests.with(|rs| {
                    rs.iter()
                        .filter(|r| station_of_request(r) == Some(station))
                        .cloned()
                        .collect::<Vec<_>>()
                })
            });
            let count = move || {
                here.with(|h| h.len())
                    + plans_here.with(|p| p.len())
                    + requests_here.with(|r| r.len())
            };
            let links = station_links(station)
                .iter()
                .map(|&(path, label)| {
                    view! {
                        <a class="small" href=move || project_href(path, &state.project.get())>
                            {label}" \u{2192}"
                        </a>
                        " "
                    }
                })
                .collect_view();
            view! {
                <section
                    class=format!("station station-{}", station.key())
                    class:gate=station.is_gate()
                >
                    <header>
                        <div class="name">
                            {station.label()}
                            <span class="n">{count}</span>
                        </div>
                        <div class="meta">{station_blurb(station)}</div>
                        <div class="meta">{links}</div>
                    </header>
                    <div class="items">
                        <For
                            each=move || requests_here.get()
                            key=|r: &Request| (r.id.clone(), r.state.key())
                            let:request
                        >
                            <RequestCard request=request/>
                        </For>
                        <For
                            each=move || here.get()
                            key=|i: &WorkItem| (i.id.clone(), i.state.key(), i.stage, i.trail.len())
                            let:item
                        >
                            <ItemCard item=item/>
                        </For>
                        <For
                            each=move || plans_here.get()
                            key=move |p: &Plan| {
                                (
                                    p.id.clone(),
                                    p.status,
                                    p.title.clone(),
                                    state.attention_of(p),
                                    p.permissions,
                                )
                            }
                            let:plan
                        >
                            <PlanCard plan=plan station=station now=now/>
                        </For>
                    </div>
                </section>
            }
        })
        .collect_view();

    let project_name = move || {
        state.project.get().single().cloned().map(|id| {
            state
                .kingdom
                .with(|k| k.city(&id).map(|c| c.name.clone()))
                .unwrap_or_else(|| id.to_string())
        })
    };

    view! {
        <div class="factory-page floor">
            <div class="page-head">
                <div>
                    <h1>"Floor"</h1>
                    <p>
                        "Every work order in "
                        {move || project_name().unwrap_or_else(|| "every project".into())}
                        ", at the station it is at. You don't drive the agents \u{2014} \
                         you file the work, clear stops, and judge what reaches you."
                    </p>
                </div>
            </div>
            <div id="new-order" class="card new-order">
                <h2>"New work order"</h2>
                <OrderComposer/>
            </div>
            <div class="line stations">{stations}</div>
            <Show when=move || !finished.with(|f| f.is_empty())>
                <div class="card finished">
                    <h2>"Recently finished"</h2>
                    <div class="finished-list">
                        <For
                            each=move || finished.get()
                            key=|i: &WorkItem| (i.id.clone(), i.state.key())
                            let:item
                        >
                            <ItemCard item=item/>
                        </For>
                    </div>
                </div>
            </Show>
            <details class="card direct">
                <summary>
                    <b>"Talk to one agent directly"</b>
                    <span class="muted small">
                        " \u{2014} outside any line; it joins the stations above"
                    </span>
                </summary>
                <PromptBar/>
            </details>
        </div>
    }
}

/// Files a request on a line.
///
/// "Automatic" leaves the line to intake's triage: the order is filed as a
/// request, and the user lands on it in the intake screen. Lines that work on
/// a pull request are not offered: they start from a review request.
#[component]
fn OrderComposer() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let navigate = leptos_router::hooks::use_navigate();
    let (request, set_request) = signal(String::new());
    let (line, set_line) = signal(String::new());
    let (project, set_project) = signal(None::<CityId>);
    // The project last chosen here, from the profile; loaded on the client only.
    let remembered = LocalResource::new(|| async {
        crate::api::load_order_project()
            .await
            .ok()
            .flatten()
            .map(CityId::new)
    });
    let remember = move |p: CityId| {
        leptos::task::spawn_local(async move {
            if let Err(e) = crate::api::save_order_project(p.to_string()).await {
                leptos::logging::warn!("could not remember the project: {e}");
            }
        });
    };

    // Your pick, then the filter, then the last project chosen here, then the
    // first project.
    let target = Memo::new(move |_| {
        let remembered = remembered.get().flatten();
        state.kingdom.with(|k| {
            order_target(
                project.get(),
                state.project.get().single().cloned(),
                remembered,
                &k.cities.iter().map(|c| c.id.clone()).collect::<Vec<_>>(),
            )
        })
    });
    let lines = LocalResource::new(move || {
        let target = target.get();
        async move {
            match target {
                Some(p) => crate::factory_api::list_lines(p.to_string())
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|l| !l.needs_pull_request())
                    .map(|l| (l.id, l.name))
                    .collect::<Vec<_>>(),
                None => Vec::new(),
            }
        }
    });

    let file = Action::new(move |(project, request, line): &(CityId, String, String)| {
        let (project, request, line) = (project.to_string(), request.clone(), line.clone());
        let navigate = navigate.clone();
        async move {
            if line.is_empty() {
                match crate::factory_api::submit_request(project, request).await {
                    Ok(r) => {
                        set_request.set(String::new());
                        state.error.set(None);
                        let mut filter = state.project.get_untracked();
                        if !filter.includes(&r.project) {
                            filter.toggle(&r.project);
                        }
                        let href = project_href(&format!("/intake?request={}", r.id), &filter);
                        // A poll may already have a newer triage result.
                        state.requests.update(|requests| {
                            if !requests.iter().any(|old| old.id == r.id) {
                                requests.push(r);
                            }
                        });
                        navigate(&href, Default::default());
                    }
                    Err(e) => state.error.set(Some(e.to_string())),
                }
                return;
            }
            match crate::factory_api::create_work_item(project, request, Some(line)).await {
                Ok(item) => {
                    set_request.set(String::new());
                    state.error.set(None);
                    let href = project_href(
                        &format!("/order/{}", item.id),
                        &state.project.get_untracked(),
                    );
                    absorb(state, item);
                    navigate(&href, Default::default());
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let submit = move || {
        let text = request.get_untracked();
        let Some(project) = target.get_untracked() else {
            state
                .error
                .set(Some("Open a folder with a project in it first.".into()));
            return;
        };
        if text.trim().is_empty() || file.pending().get_untracked() {
            return;
        }
        file.dispatch((project.clone(), text, line.get_untracked()));
        remember(project);
    };

    view! {
        <div class="order-composer">
            <textarea
                rows="3"
                placeholder="Describe the problem or the change. The line reproduces, builds, checks and brings it to you."
                prop:value=move || request.get()
                on:input=move |ev| set_request.set(event_target_value(&ev))
                on:keydown=move |ev| {
                    if ev.key() == "Enter" && (ev.ctrl_key() || ev.meta_key()) {
                        ev.prevent_default();
                        submit();
                    }
                }
            ></textarea>
            <div class="row">
                <label class="small muted">"Project"</label>
                <select
                    prop:value=move || target.get().map(|p| p.to_string()).unwrap_or_default()
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        let picked = (!v.is_empty()).then(|| CityId::new(v));
                        if let Some(p) = picked.clone() {
                            remember(p);
                        }
                        set_project.set(picked);
                    }
                >
                    {move || {
                        state
                            .kingdom
                            .with(|k| {
                                k.cities
                                    .iter()
                                    .map(|c| {
                                        let id = c.id.clone();
                                        let selected = move || target.get().as_ref() == Some(&id);
                                        view! {
                                            <option value=c.id.to_string() selected=selected>
                                                {c.name.clone()}
                                            </option>
                                        }
                                    })
                                    .collect_view()
                            })
                    }}
                </select>
                <label class="small muted">"Line"</label>
                <select
                    prop:value=move || line.get()
                    on:change=move |ev| set_line.set(event_target_value(&ev))
                >
                    <option value="">"Automatic (triage chooses)"</option>
                    <Suspense>
                        {move || {
                            lines
                                .get()
                                .map(|ls| {
                                    ls.into_iter()
                                        .map(|(id, name)| view! { <option value=id>{name}</option> })
                                        .collect_view()
                                })
                        }}
                    </Suspense>
                </select>
                <span class="right"></span>
                <button
                    class="btn primary"
                    disabled=move || file.pending().get() || request.with(|r| r.trim().is_empty())
                    on:click=move |_| submit()
                >
                    {move || if file.pending().get() { "Filing\u{2026}" } else { "File work order" }}
                </button>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
        </div>
    }
}

/// Which project a new work order goes to: the user's pick here, then the
/// floor's filter, then the project last chosen here if it still exists, then
/// the first project.
fn order_target(
    picked: Option<CityId>,
    filter: Option<CityId>,
    remembered: Option<CityId>,
    cities: &[CityId],
) -> Option<CityId> {
    picked
        .or(filter)
        .or_else(|| remembered.filter(|r| cities.contains(r)))
        .or_else(|| cities.first().cloned())
}

/// One plan on the floor, as a unit card.
#[component]
fn PlanCard(
    plan: Plan,
    station: Station,
    now: Memo<Option<kingdom_core::Timestamp>>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (badge, tint) = badge_for(plan.status, state.attention_of(&plan), plan.permissions);
    let recorded = plan.last_activity();
    let id = plan.id.clone();
    let moved_at = Memo::new(move |_| state.activity_of(&id).or(recorded));
    let age = move || since(now.get(), moved_at.get());
    let age_hover = move || match moved_at.get() {
        Some(at) => format!("Last activity at {}", clock(Some(at))),
        None => String::new(),
    };
    let href = {
        let id = plan.id.clone();
        move || project_href(&format!("/order/{id}"), &state.project.get())
    };
    let edge = match station {
        Station::Design | Station::Build | Station::AgentReview => "running",
        Station::ShipQc if plan.status == PlanStatus::Failed => "stopped",
        Station::DesignQc | Station::ShipQc | Station::Triage => "waiting",
        Station::Ship => "",
    };
    let city = state
        .kingdom
        .with(|k| k.city(&plan.city).map(|c| c.name.clone()))
        .unwrap_or_else(|| plan.city.to_string());

    view! {
        <a class=format!("unit {edge}") href=href title=plan.summary.clone()>
            <div class="title">{plan.title.clone()}</div>
            <div class="meta">
                <span class="proj">{city}</span>
                <span class=format!("plan-badge plan-{tint}")>{badge}</span>
                <span class="age" title=age_hover>{age}</span>
            </div>
        </a>
    }
}

/// One open request in triage, as a unit card.
#[component]
fn RequestCard(request: Request) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let href = {
        let id = request.id.clone();
        move || project_href(&format!("/intake?request={id}"), &state.project.get())
    };
    let kind = request
        .triage
        .as_ref()
        .map(|t| t.kind.clone())
        .unwrap_or_else(|| "request".into());
    view! {
        <a class="unit waiting" href=href>
            <div class="title">
                <span class="faint tiny">{request.id.to_string()}" "</span>
                {request.title.clone()}
            </div>
            {request.triage.as_ref().map(|t| view! {
                <div class="tiny muted">{format!("{} risk · {} · {}", t.risk.label(), t.size.label(), t.line)}</div>
            })}
            <div class="meta">
                <span class="tag chore">{kind}</span>
                <span class="proj">{request.source.clone()}</span>
                <span class="pill">{request.state.label()}</span>
            </div>
        </a>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, Isolation, ModelChoice, PlanId, Workspace};

    #[test]
    fn the_order_project_prefers_pick_then_filter_then_remembered() {
        let id = |s: &str| CityId::new(s.to_string());
        let cities = [id("a"), id("b"), id("c")];
        assert_eq!(
            order_target(Some(id("c")), Some(id("b")), Some(id("a")), &cities),
            Some(id("c"))
        );
        assert_eq!(
            order_target(None, Some(id("b")), Some(id("c")), &cities),
            Some(id("b"))
        );
        assert_eq!(
            order_target(None, None, Some(id("c")), &cities),
            Some(id("c"))
        );
        // A remembered project that is gone falls back to the first.
        assert_eq!(
            order_target(None, None, Some(id("gone")), &cities),
            Some(id("a"))
        );
        assert_eq!(order_target(None, None, None, &[]), None);
    }

    fn plan(status: PlanStatus) -> Plan {
        let mut plan = Plan::opened(
            PlanId::new("plan-1"),
            CityId::new("forge"),
            "Fix the date picker",
            &ModelChoice::new("mock", None),
            Workspace::in_place("/dev/forge"),
            Isolation::Shared,
        );
        plan.status = status;
        plan
    }

    #[test]
    fn a_question_or_failure_needs_quality_control() {
        let qc = Some(Station::ShipQc);
        assert_eq!(
            station_of_plan(&plan(PlanStatus::Drafting), Some(Attention::Question)),
            qc
        );
        assert_eq!(station_of_plan(&plan(PlanStatus::Failed), None), qc);
        assert_eq!(station_of_plan(&plan(PlanStatus::AwaitingReview), None), qc);
    }

    #[test]
    fn a_proposal_is_design_qc_and_a_drafting_plan_is_building() {
        assert_eq!(
            station_of_plan(&plan(PlanStatus::Drafting), Some(Attention::Proposal)),
            Some(Station::DesignQc)
        );
        assert_eq!(
            station_of_plan(&plan(PlanStatus::Drafting), None),
            Some(Station::Build)
        );
        assert_eq!(station_of_plan(&plan(PlanStatus::Merged), None), None);
        assert_eq!(station_of_plan(&plan(PlanStatus::Archived), None), None);
    }
}
