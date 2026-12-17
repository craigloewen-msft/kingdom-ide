//! The metrics dashboard: decisions, spend, time and tool calls, sliced by
//! project and model, every row opening onto the orders behind it.
//!
//! Every figure comes from [`kingdom_core::insights::compute`].

use super::metrics::{pct, span};
use super::shell::project_href;
use crate::app::KingdomState;
use kingdom_core::insights::{Breakdown, Contributor, Decisions, Insights, Row, Split, ToolRow};
use leptos::prelude::*;

/// What a row's value measures, so it can be written down.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Unit {
    Tokens,
    Ms,
    Count,
}

pub(crate) fn tokens(n: f64) -> String {
    let n = n.max(0.0);
    if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}k", n / 1e3)
    } else {
        format!("{n:.0}")
    }
}

fn amount(unit: Unit, v: f64) -> String {
    match unit {
        Unit::Tokens => tokens(v),
        Unit::Ms => span(Some(v as i64)),
        Unit::Count => format!("{v:.0}"),
    }
}

fn usd(x: Option<f64>) -> String {
    x.map(|x| format!("${x:.2}")).unwrap_or_default()
}

/// How many orders are measured; under a model filter, the two populations
/// apart, since tokens and actions follow the model across orders it only
/// helped on.
pub(crate) fn orders_note(m: &Insights) -> String {
    if m.touched == m.items {
        format!("{} orders measured", m.items)
    } else {
        format!(
            "{} orders mostly on this model (decisions, time) \u{b7} {} it spent on (tokens, actions)",
            m.items, m.touched
        )
    }
}

/// The colour an outcome is drawn in.
fn tone(key: &str) -> &'static str {
    match key {
        "accepted" | "verified" => "green",
        "changes" | "rework" | "watching" => "amber",
        "fix" | "done" => "blue",
        "closed" | "floor" => "violet",
        "scrapped" | "escaped" => "red",
        _ => "grey",
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Decisions,
    Spend,
    Time,
    Tools,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Decisions, "Decisions"),
    (Tab::Spend, "Tokens"),
    (Tab::Time, "Time"),
    (Tab::Tools, "Actions"),
];

/// The dashboard, over `range`; its own project and model filters.
#[component]
pub fn Dashboard(range: Memo<kingdom_core::range::DateRange>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (project, set_project) = signal(String::new());
    let (model, set_model) = signal(String::new());
    let (tab, set_tab) = signal(Tab::Decisions);
    let data = LocalResource::new(move || {
        let shell = Some(state.project.get().to_query()).filter(|q| !q.is_empty());
        let picked = project.get();
        let project = if picked.is_empty() {
            shell
        } else {
            Some(picked)
        };
        let model = Some(model.get()).filter(|m| !m.is_empty());
        let r = range.get();
        let (from, to) = (
            kingdom_core::range::iso(r.from),
            kingdom_core::range::iso(r.to),
        );
        async move { crate::factory_api::factory_insights(project, model, from, to).await }
    });
    let picker = move |label: &'static str,
                       options: Vec<String>,
                       value: ReadSignal<String>,
                       set: WriteSignal<String>| {
        view! {
            <label class="dash-filter">
                <span class="tiny faint">{label}</span>
                <select on:change=move |ev| set.set(event_target_value(&ev))>
                    <option value="" selected=move || value.get().is_empty()>"All"</option>
                    {options
                        .into_iter()
                        .map(|o| {
                            let v = o.clone();
                            view! {
                                <option value=o.clone() selected=move || value.get() == v>{o.clone()}</option>
                            }
                        })
                        .collect_view()}
                </select>
            </label>
        }
    };
    let body = move || match data.get() {
        None => view! { <p class="sub">"Measuring\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok(m)) => {
            let filters = view! {
                <div class="dash-filters">
                    {picker("Project", m.projects.clone(), project, set_project)}
                    {picker("Model", m.models.clone(), model, set_model)}
                    <span class="tiny faint">{orders_note(&m)}</span>
                </div>
            };
            let panel = match tab.get() {
                Tab::Decisions => view! { <DecisionsTab m=m.clone()/> }.into_any(),
                Tab::Spend => view! {
                    <BreakdownTab b=m.spend.clone() unit=Unit::Tokens
                        title="Where the tokens go"
                        sub="Tokens spent, by the stage, project, model or line that spent them. Open a row for the orders behind it."/>
                }
                .into_any(),
                Tab::Time => view! {
                    <BreakdownTab b=m.time.clone() unit=Unit::Ms
                        title="Where the time goes"
                        sub="Hours from request to finish, by what the order was doing: queued, at a station, waiting on you, or stopped."/>
                }
                .into_any(),
                Tab::Tools => view! { <ToolsTab rows=m.tools.clone()/> }.into_any(),
            };
            view! {
                {filters}
                <Tiles m=m.clone()/>
                {panel}
            }
            .into_any()
        }
    };
    view! {
        <div class="dashboard">
            <div class="dash-tabs" role="tablist">
                {TABS
                    .iter()
                    .map(|&(t, label)| {
                        view! {
                            <button role="tab" class="dash-tab" class:on=move || tab.get() == t
                                on:click=move |_| set_tab.set(t)>{label}</button>
                        }
                    })
                    .collect_view()}
            </div>
            {body}
        </div>
    }
}

#[component]
fn Tiles(m: Insights) -> impl IntoView {
    let share = |d: &Decisions, key: &str| {
        let n: f64 = d
            .outcomes
            .iter()
            .filter(|r| r.key == key)
            .map(|r| r.value)
            .sum();
        pct((d.verdicts > 0).then(|| n / d.verdicts as f64))
    };
    let top = |rows: &[Row]| {
        rows.first()
            .map(|r| r.label.clone())
            .unwrap_or("\u{2014}".into())
    };
    let costliest = {
        let mut s = m.spend.by_stage.clone();
        s.sort_by(|a, b| b.value.total_cmp(&a.value));
        top(&s)
    };
    let slowest = {
        let mut s = m.time.by_stage.clone();
        s.sort_by(|a, b| b.value.total_cmp(&a.value));
        top(&s)
    };
    let calls: usize = m.tools.iter().map(|t| t.calls).sum();
    view! {
        <div class="dash-tiles">
            <div class="tile">
                <div class="label">"Designs approved"</div>
                <div class="value green">{share(&m.design, "accepted")}</div>
                <div class="tiny faint">{format!("{} changes requested \u{b7} {} verdicts on {} designs", share(&m.design, "changes"), m.design.verdicts, m.design.items)}</div>
            </div>
            <div class="tile">
                <div class="label">"Ship QC accepted"</div>
                <div class="value green">{share(&m.ship, "accepted")}</div>
                <div class="tiny faint">{format!("{} sent back \u{b7} {} verdicts on {} orders", share(&m.ship, "rework"), m.ship.verdicts, m.ship.items)}</div>
            </div>
            <div class="tile">
                <div class="label">"Tokens"</div>
                <div class="value">{tokens(m.tokens as f64)}</div>
                <div class="tiny faint">{format!("{} \u{b7} costliest: {costliest}", usd(m.usd))}</div>
            </div>
            <div class="tile">
                <div class="label">"Slowest phase"</div>
                <div class="value small">{slowest}</div>
                <div class="tiny faint">{format!("{} actions taken", calls)}</div>
            </div>
        </div>
    }
}

/// A link to an order, and what it contributed.
fn contributors(list: &[Contributor], unit: Unit) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let items = list
        .iter()
        .map(|c| {
            let href = project_href(&format!("/order/{}", c.id), &state.project.get_untracked());
            view! {
                <li>
                    <a href=href class="mono">{c.id.clone()}</a>
                    <span class="grow">{c.title.clone()}</span>
                    <span class="tiny faint">{c.project.clone()}</span>
                    <span class="tiny">{amount(unit, c.value)}</span>
                </li>
            }
        })
        .collect_view();
    view! { <ul class="contributors">{items}</ul> }
}

/// Ranked bars; each opens onto the orders that contributed.
fn ranked(rows: &[Row], unit: Unit) -> impl IntoView {
    if rows.is_empty() {
        return view! { <p class="muted small">"Nothing measured in this window."</p> }.into_any();
    }
    let top = rows
        .iter()
        .map(|r| r.value)
        .fold(f64::MIN_POSITIVE, f64::max);
    rows.iter()
        .map(|r| {
            let tip = format!(
                "{} \u{b7} {} \u{b7} {} orders{}",
                amount(unit, r.value),
                pct(Some(r.share)),
                r.count,
                r.usd.map(|u| format!(" \u{b7} ${u:.2}")).unwrap_or_default()
            );
            view! {
                <details class="rank">
                    <summary>
                        <span class="rank-label">{r.label.clone()}</span>
                        <span class="rank-bar"><i class=tone(&r.key) style=format!("width:{:.1}%", r.value / top * 100.0)></i></span>
                        <span class="rank-value">{tip}</span>
                    </summary>
                    {contributors(&r.contributors, unit)}
                </details>
            }
        })
        .collect_view()
        .into_any()
}

/// A 100% bar of outcomes with its legend.
fn stacked(rows: &[Row]) -> impl IntoView {
    let segs = rows
        .iter()
        .filter(|r| r.value > 0.0)
        .map(|r| {
            let t = format!("{}: {} ({})", r.label, r.value, pct(Some(r.share)));
            view! { <i class=tone(&r.key) style=format!("width:{:.2}%", r.share * 100.0) title=t></i> }
        })
        .collect_view();
    view! { <div class="stack">{segs}</div> }
}

/// A donut of outcomes, with the headline share in the middle.
fn donut(rows: &[Row], headline: String, caption: &'static str) -> impl IntoView {
    const R: f64 = 40.0;
    let circ = 2.0 * std::f64::consts::PI * R;
    let mut offset = 0.0;
    let arcs = rows
        .iter()
        .filter(|r| r.value > 0.0)
        .map(|r| {
            let len = r.share * circ;
            let dash = format!("{len:.2} {:.2}", circ - len);
            let off = format!("{:.2}", -offset);
            offset += len;
            view! {
                <circle class=format!("arc {}", tone(&r.key)) r=R cx="50" cy="50"
                    stroke-dasharray=dash stroke-dashoffset=off>
                    <title>{format!("{}: {}", r.label, pct(Some(r.share)))}</title>
                </circle>
            }
        })
        .collect_view();
    view! {
        <svg class="donut" viewBox="0 0 100 100">
            <circle class="track" r=R cx="50" cy="50"></circle>
            <g transform="rotate(-90 50 50)">{arcs}</g>
            <text x="50" y="50" class="big">{headline}</text>
            <text x="50" y="64" class="cap">{caption}</text>
        </svg>
    }
}

fn legend(rows: &[Row]) -> impl IntoView {
    rows.iter()
        .map(|r| {
            view! {
                <details class="legend-row">
                    <summary>
                        <span class=format!("swatch {}", tone(&r.key))></span>
                        <span class="grow">{r.label.clone()}</span>
                        <b>{pct(Some(r.share))}</b>
                        <span class="tiny faint">{format!("{:.0}", r.value)}</span>
                    </summary>
                    {contributors(&r.contributors, Unit::Count)}
                </details>
            }
        })
        .collect_view()
}

fn splits(title: &'static str, splits: &[Split]) -> impl IntoView {
    view! {
        <div class="split-table">
            <h3>{title}</h3>
            {splits
                .iter()
                .map(|s| {
                    view! {
                        <div class="split-row">
                            <span class="small mono">{s.name.clone()}</span>
                            {stacked(&s.rows)}
                            <span class="tiny faint">{s.total}</span>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

fn gate(title: &'static str, sub: &'static str, d: &Decisions) -> impl IntoView {
    let accepted = d
        .outcomes
        .iter()
        .find(|r| r.key == "accepted")
        .map(|r| r.share);
    let first = pct((d.items > 0).then(|| d.first_time as f64 / d.items as f64));
    let rounds = d
        .rounds
        .map(|r| format!("{r:.1}"))
        .unwrap_or("\u{2014}".into());
    if d.verdicts == 0 {
        return view! {
            <div class="card">
                <h2>{title}</h2>
                <p class="muted small">"No verdicts given here in this window."</p>
            </div>
        }
        .into_any();
    }
    view! {
        <div class="card gate-card">
            <h2>{title}</h2>
            <p class="sub small">{sub}</p>
            <div class="gate-head">
                {donut(&d.outcomes, pct(accepted), "accepted")}
                <div class="legend">{legend(&d.outcomes)}</div>
            </div>
            <div class="row tiny faint">
                {format!("{} verdicts on {} orders \u{b7} {first} accepted the first time \u{b7} {rounds} rounds each", d.verdicts, d.items)}
            </div>
            <h3>"How they ended up"</h3>
            {stacked(&d.ended)}
            <div class="legend">{legend(&d.ended)}</div>
            <div class="grid g2">
                {splits("By project", &d.by_project)}
                {splits("By model", &d.by_model)}
            </div>
        </div>
    }
    .into_any()
}

#[component]
fn DecisionsTab(m: Insights) -> impl IntoView {
    view! {
        <div class="grid g2">
            {gate("Designs", "Your verdicts on proposals, before any code was written.", &m.design)}
            {gate("Ship QC", "Your verdicts on finished work at quality control.", &m.ship)}
        </div>
        <div class="card">
            <h2>"Why the line stopped"</h2>
            <p class="sub small">"Each stop in the window, by kind."</p>
            {ranked(&m.stops, Unit::Count)}
        </div>
    }
}

#[component]
fn BreakdownTab(b: Breakdown, unit: Unit, title: &'static str, sub: &'static str) -> impl IntoView {
    let (by, set_by) = signal(0_usize);
    let views: [(&str, Vec<Row>); 4] = [
        ("Stage", b.by_stage),
        ("Project", b.by_project),
        ("Model", b.by_model),
        ("Line", b.by_line),
    ];
    let names: Vec<&'static str> = views.iter().map(|(n, _)| *n).collect();
    let views = StoredValue::new(views.map(|(_, r)| r));
    view! {
        <div class="card">
            <div class="row card-head">
                <div>
                    <h2>{title}</h2>
                    <p class="sub small">{sub}</p>
                </div>
                <div class="seg right">
                    {names
                        .into_iter()
                        .enumerate()
                        .map(|(i, n)| view! {
                            <button class="btn sm" class:on=move || by.get() == i on:click=move |_| set_by.set(i)>
                                {format!("By {}", n.to_lowercase())}
                            </button>
                        })
                        .collect_view()}
                </div>
            </div>
            <div class="ranks">{move || views.with_value(|v| ranked(&v[by.get()], unit))}</div>
        </div>
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Calls,
    Time,
    Tokens,
    Refused,
}

fn tools_by(rows: &[ToolRow], sort: Sort) -> Vec<ToolRow> {
    let mut v = rows.to_vec();
    match sort {
        Sort::Calls => v.sort_by_key(|t| std::cmp::Reverse(t.calls)),
        Sort::Time => v.sort_by_key(|t| std::cmp::Reverse(t.ms)),
        Sort::Tokens => v.sort_by_key(|t| std::cmp::Reverse(t.est_tokens)),
        Sort::Refused => v.sort_by_key(|t| std::cmp::Reverse(t.refused)),
    }
    v
}

#[component]
fn ToolsTab(rows: Vec<ToolRow>) -> impl IntoView {
    if rows.is_empty() {
        return view! {
            <div class="card"><p class="muted small">"No actions recorded in this window."</p></div>
        }
        .into_any();
    }
    let (sort, set_sort) = signal(Sort::Calls);
    let rows = StoredValue::new(rows);
    let max = |f: fn(&ToolRow) -> f64| {
        rows.with_value(|r| r.iter().map(f).fold(f64::MIN_POSITIVE, f64::max))
    };
    let (top_calls, top_ms, top_tok) = (
        max(|t| t.calls as f64),
        max(|t| t.ms as f64),
        max(|t| t.est_tokens as f64),
    );
    let head = move |label: &'static str, s: Sort| {
        view! {
            <th class="sortable" class:on=move || sort.get() == s on:click=move |_| set_sort.set(s)>{label}</th>
        }
    };
    let body = move || {
        rows.with_value(|r| tools_by(r, sort.get()))
            .into_iter()
            .map(|t| {
                let cell = |v: f64, top: f64, text: String, tone: &'static str| view! {
                    <td class="bar-cell">
                        <i class=tone style=format!("width:{:.1}%", v / top * 100.0)></i>
                        <span>{text}</span>
                    </td>
                };
                let fail = pct((t.calls > 0).then(|| t.refused as f64 / t.calls as f64));
                let projects = t.by_project.iter().map(|(p, n)| format!("{p} {n}")).collect::<Vec<_>>().join(", ");
                let models = t.by_model.iter().map(|(p, n)| format!("{p} {n}")).collect::<Vec<_>>().join(", ");
                view! {
                    <tr>
                        <td class="mono">
                            <details>
                                <summary>{t.tool.clone()}</summary>
                                <div class="tiny faint">{format!("Projects: {projects}")}</div>
                                <div class="tiny faint">{format!("Models: {models}")}</div>
                                {contributors(&t.contributors, Unit::Count)}
                            </details>
                        </td>
                        {cell(t.calls as f64, top_calls, t.calls.to_string(), "blue")}
                        {cell(t.ms as f64, top_ms, format!("{} \u{b7} avg {}", span(Some(t.ms)), span(t.avg_ms)), "amber")}
                        {cell(t.est_tokens as f64, top_tok, tokens(t.est_tokens as f64), "violet")}
                        <td class:no={t.refused > 0} title="Cut off: calls stopped by a server restart or a halt, not failed by the tool.">
                            {format!("{} ({fail})", t.refused)}
                            {(t.interrupted > 0).then(|| view! { <div class="tiny faint">{format!("{} cut off", t.interrupted)}</div> })}
                        </td>
                        <td>{t.items}</td>
                    </tr>
                }
            })
            .collect_view()
    };
    view! {
        <div class="card">
            <h2>"Actions"</h2>
            <p class="sub small">
                "Every tool call the agents made, by tool. Tokens are estimated from the size of \
                 what came back, which the next request has to carry. Click a heading to sort; \
                 open a tool for the orders that used it most."
            </p>
            <table class="t small tools-table">
                <thead>
                    <tr>
                        <th>"Tool"</th>
                        {head("Calls", Sort::Calls)}
                        {head("Time", Sort::Time)}
                        {head("Est. tokens", Sort::Tokens)}
                        {head("Refused", Sort::Refused)}
                        <th>"Orders"</th>
                    </tr>
                </thead>
                <tbody>{body}</tbody>
            </table>
        </div>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_filter_names_both_populations() {
        let mut m = Insights {
            items: 2,
            touched: 2,
            ..Insights::default()
        };
        assert_eq!(orders_note(&m), "2 orders measured");
        m.touched = 5;
        assert!(orders_note(&m).contains("5 it spent on"));
    }

    #[test]
    fn tokens_read_in_thousands_and_millions() {
        assert_eq!(tokens(950.0), "950");
        assert_eq!(tokens(12_300.0), "12.3k");
        assert_eq!(tokens(4_200_000.0), "4.2M");
    }
}
