//! The plant: what the machine is carrying and who holds what.
//!
//! Load and memory, the factory's run slots, every lease -- ports, check
//! seats, merge queues -- with its holders and who queues behind them, and how
//! each line's work is walled off. The shared containers a project declares
//! are on the resources screen, linked from here.

use super::project_href;
use crate::app::KingdomState;
use kingdom_core::{LeaseMode, Leased, PlantStatus};
use leptos::prelude::*;

const POLL_MS: u64 = 3_000;

fn percent(share: f32) -> String {
    format!("{:.0}%", (share * 100.0).clamp(0.0, 999.0))
}

fn meter_class(share: f32) -> &'static str {
    if share >= 0.9 {
        "bar red"
    } else if share >= 0.7 {
        "bar"
    } else {
        "bar green"
    }
}

/// What a lease is, in words: a port, the check seats, a project's queue.
pub(crate) fn describe(lease: &Leased) -> String {
    let r = &lease.resource;
    if let Some(port) = r.strip_prefix("tcp:") {
        format!("Port {port}")
    } else if let Some(project) = r.strip_prefix("merge:") {
        format!("Merge queue · {project}")
    } else if r == "seat:checks" {
        "Check seats".to_string()
    } else {
        r.clone()
    }
}

#[component]
pub fn PlantPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let status = LocalResource::new(move || {
        let project = state.project.get().map(|p| p.to_string());
        async move { crate::factory_api::plant_status(project).await }
    });

    #[cfg(feature = "hydrate")]
    if let Ok(handle) = leptos::leptos_dom::helpers::set_interval_with_handle(
        move || status.refetch(),
        std::time::Duration::from_millis(POLL_MS),
    ) {
        on_cleanup(move || handle.clear());
    }
    #[cfg(not(feature = "hydrate"))]
    let _ = POLL_MS;

    let body = move || {
        let Some(result) = status.get() else {
            return view! { <p class="sub">"Reading the plant…"</p> }.into_any();
        };
        match result {
            Err(e) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
            Ok(plant) => view! { <Plant plant=plant/> }.into_any(),
        }
    };

    view! {
        <div class="factory-page plant">
            <div class="page-head">
                <div>
                    <h1>"Plant"</h1>
                    <p>
                        "What this machine is carrying, and who holds what. Work that needs a \
                         port takes it in turn; work that would rather not wait can be given a \
                         network of its own."
                    </p>
                </div>
                <div class="actions">
                    <a class="btn" href=move || project_href("/resources", state.project.get().as_ref())>
                        "Shared services →"
                    </a>
                </div>
            </div>
            {body}
        </div>
    }
}

#[component]
fn Plant(plant: PlantStatus) -> impl IntoView {
    let m = &plant.machine;
    let cpu = m.cpu_pressure();
    let mem = m.memory_used();
    let slots = if plant.slots_total == 0 {
        0.0
    } else {
        plant.slots_used as f32 / plant.slots_total as f32
    };
    let general = if plant.general_slots_total == 0 {
        0.0
    } else {
        plant.general_slots_used as f32 / plant.general_slots_total as f32
    };
    let leases = plant.leases.clone();
    let lines = plant.lines.clone();

    view! {
        <div class="grid g3">
            <div class="kpi">
                <div class="label">"CPU"</div>
                <div class="value">{percent(cpu)}</div>
                <div class=meter_class(cpu)><i style=format!("width:{}", percent(cpu.min(1.0)))></i></div>
                <div class="tiny faint">
                    {format!("load {:.2} {:.2} {:.2} on {} cores", m.load[0], m.load[1], m.load[2], m.cpus)}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"Memory"</div>
                <div class="value">{percent(mem)}</div>
                <div class=meter_class(mem)><i style=format!("width:{}", percent(mem))></i></div>
                <div class="tiny faint">
                    {format!(
                        "{:.1} of {:.1} GiB free",
                        m.mem_available_kb as f64 / 1_048_576.0,
                        m.mem_total_kb as f64 / 1_048_576.0,
                    )}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"Agent slots"</div>
                <div class="value">{format!("{} / {}", plant.slots_used, plant.slots_total)}</div>
                <div class=meter_class(slots)><i style=format!("width:{}", percent(slots))></i></div>
                <div class="tiny faint">"Agents working at once; the rest queue."</div>
            </div>
            <div class="kpi">
                <div class="label">"General slots"</div>
                <div class="value">{format!("{} / {}", plant.general_slots_used, plant.general_slots_total)}</div>
                <div class=meter_class(general)><i style=format!("width:{}", percent(general))></i></div>
                <div class="tiny faint">"Checks, builds and ships running at once, with no agent."</div>
            </div>
        </div>
        {plant.namespaces_problem.clone().map(|p| view! {
            <div class="callout">
                <b>"No network of its own here. "</b>{p}
                " Work that collides over a port can only wait its turn."
            </div>
        })}
        <div class="grid g-main-side">
            <div class="card">
                <h2>"Leases"</h2>
                <Show
                    when={
                        let empty = leases.is_empty();
                        move || !empty
                    }
                    fallback=|| view! { <p class="sub small">"Nothing is held. Every port, seat and queue is free."</p> }
                >
                    <table class="t small leases">
                        <tr>
                            <th>"Resource"</th>
                            <th>"Held by"</th>
                            <th>"Waiting"</th>
                        </tr>
                        {leases
                            .iter()
                            .map(|l| {
                                let seats = match l.mode {
                                    LeaseMode::Exclusive => String::new(),
                                    LeaseMode::Counted(n) => format!(" ({} of {n})", l.holders.len()),
                                };
                                let held = l.holders.iter().map(|h| h.holder.clone()).collect::<Vec<_>>().join(", ");
                                let waiting = l.waiting.iter().map(|h| h.holder.clone()).collect::<Vec<_>>().join(", ");
                                let contested = !l.waiting.is_empty();
                                view! {
                                    <tr class:contested=contested>
                                        <td>{describe(l)}<span class="faint">{seats}</span></td>
                                        <td>{held}</td>
                                        <td class:red=contested>{if contested { waiting } else { "—".to_string() }}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </table>
                </Show>
            </div>
            <div class="card">
                <h2>"Isolation by line"</h2>
                <table class="t small">
                    {lines
                        .into_iter()
                        .map(|l| {
                            let ports = if l.ports.is_empty() {
                                String::new()
                            } else {
                                format!(
                                    " · ports {}",
                                    l.ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", ")
                                )
                            };
                            view! {
                                <tr>
                                    <td>{l.project}<span class="faint">" / "{l.line}</span></td>
                                    <td class="faint">{l.isolation.label()}{ports}</td>
                                </tr>
                            }
                        })
                        .collect_view()}
                </table>
            </div>
        </div>
    }
}
