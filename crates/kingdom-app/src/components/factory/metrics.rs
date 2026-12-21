//! The metrics screen: what the factory has done, measured (SPEC §11).
//!
//! Every figure comes from [`kingdom_core::metrics::compute`], so a number
//! here can always be traced to the orders behind it.

use super::items::date_of;
use crate::app::KingdomState;
use kingdom_core::metrics::{ChartDay, ModelRow, SpendArea, SpendDay};
use kingdom_core::Metrics;
use leptos::prelude::*;

/// A share as "87%", or a dash when there is nothing to divide.
pub(crate) fn pct(x: Option<f64>) -> String {
    x.map(|x| format!("{:.0}%", x * 100.0))
        .unwrap_or_else(|| "\u{2014}".to_string())
}

/// A duration as "2d 4h", "3h 20m" or "12m".
pub(crate) fn span(ms: Option<i64>) -> String {
    let Some(ms) = ms else {
        return "\u{2014}".to_string();
    };
    let minutes = ms / 60_000;
    let (days, hours, mins) = (minutes / 1_440, minutes / 60 % 24, minutes % 60);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {mins}m")
    } else {
        format!("{}m", mins.max(0))
    }
}

fn usd(x: Option<f64>) -> String {
    x.map(|x| format!("${x:.2}"))
        .unwrap_or_else(|| "\u{2014}".to_string())
}

/// Today's day number, from the browser's clock.
fn today() -> i64 {
    kingdom_core::range::day_of(kingdom_core::Timestamp(super::items::clock()))
}

#[component]
pub fn MetricsPage() -> impl IntoView {
    use kingdom_core::range::{iso, parse_iso, DateRange};
    let state = expect_context::<KingdomState>();
    let query = leptos_router::hooks::use_query_map();
    let navigate = leptos_router::hooks::use_navigate();
    // The range lives in the address, so a reload or a shared link keeps it.
    let range = Memo::new(move |_| {
        let q = query.get();
        let today = today();
        match (
            q.get("from").and_then(|s| parse_iso(&s)),
            q.get("to").and_then(|s| parse_iso(&s)),
        ) {
            (Some(from), Some(to)) => DateRange { from, to }.clamp(today),
            _ => DateRange::last(30, today),
        }
    });
    let set_range = Callback::new(move |r: DateRange| {
        let r = r.clamp(today());
        navigate(
            &format!("?from={}&to={}", iso(r.from), iso(r.to)),
            leptos_router::NavigateOptions {
                replace: true,
                scroll: false,
                ..Default::default()
            },
        );
    });
    let metrics = LocalResource::new(move || {
        let project = state.project.get().to_query();
        let r = range.get();
        async move { crate::factory_api::factory_metrics(project, iso(r.from), iso(r.to)).await }
    });

    let body = move || match metrics.get() {
        None => view! { <p class="sub">"Measuring\u{2026}"</p> }.into_any(),
        Some(Err(e)) => view! { <div class="callout red">{e.to_string()}</div> }.into_any(),
        Some(Ok(m)) => view! { <Board m=m/> }.into_any(),
    };

    view! {
        <div class="factory-page metrics">
            <div class="page-head">
                <div>
                    <h1>"Metrics"</h1>
                    <p>
                        "How your designs and ship reviews went, where the tokens and hours go, \
                         and which actions the agents lean on. Each figure is computed from the \
                         orders themselves; open any row for the orders behind it."
                    </p>
                </div>
                <div class="actions">
                    <RangePicker range=range set_range=set_range/>
                </div>
            </div>
            <super::dashboard::Dashboard range=range/>
            <h2 class="section">"Flow and quality"</h2>
            {body}
        </div>
    }
}

#[component]
fn Board(m: Metrics) -> impl IntoView {
    let f = &m.flow;
    let q = &m.quality;
    let finished = f.shipped + f.done;
    view! {
        <div class="grid g3 kpis">
            <div class="kpi">
                <div class="label">"Finished"</div>
                <div class="value">{finished}</div>
                <div class="tiny faint">
                    {format!("{} shipped, {} reviews done, {} scrapped; {} on the floor", f.shipped, f.done, f.scrapped, f.wip)}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"Lead time"</div>
                <div class="value">{span(f.lead_p50)}</div>
                <div class="tiny faint">
                    {format!("median, request to finished; 90th percentile {}", span(f.lead_p90))}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"First-pass yield"</div>
                <div class="value">{pct(q.first_pass_yield)}</div>
                <div class="tiny faint">
                    {format!("{} of {} judged at QC accepted the first time", q.first_pass, q.reviewed)}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"Rework"</div>
                <div class="value">{pct(q.rework_rate)}</div>
                <div class="tiny faint">{format!("{} items sent back at least once", q.reworked)}</div>
            </div>
            <div class="kpi" class:alarm={q.escapes > 0}>
                <div class="label">"Escapes"</div>
                <div class="value">{q.escapes}</div>
                <div class="tiny faint">
                    {format!("went wrong after shipping; {} verified, {} still watched", q.verified, q.watching)}
                </div>
            </div>
            <div class="kpi">
                <div class="label">"Cost per verified"</div>
                <div class="value">{usd(m.cost.usd_per_verified)}</div>
                <div class="tiny faint">
                    {format!(
                        "{} tokens in all{}",
                        m.cost.tokens,
                        m.cost
                            .tokens_per_verified
                            .map(|t| format!(", {t} per verified item"))
                            .unwrap_or_default(),
                    )}
                </div>
            </div>
        </div>
        <div class="grid g-main-side">
            <div class="card">
                <h2>"First-pass yield, day by day"</h2>
                <p class="sub small">
                    "Each day's share of items accepted at QC the first time, against limits drawn \
                     from the 60 days before it. A red point is outside them: something changed."
                </p>
                <PChart days=m.chart.clone()/>
            </div>
            <div class="card">
                <h2>"Where the time goes"</h2>
                <p class="sub small">"Of all the hours finished items spent between request and finish."</p>
                <div class="stream">
                    {m
                        .stream
                        .iter()
                        .map(|s| {
                            let wait = s.key == "you";
                            view! {
                                <div class="stream-row">
                                    <span class="small">{s.label.clone()}</span>
                                    <span class="tiny faint right">
                                        {format!("{} \u{b7} {}", span(Some(s.ms)), pct(Some(s.share)))}
                                    </span>
                                    <div class={if wait { "bar red" } else { "bar" }}>
                                        <i style=format!("width:{:.1}%", s.share * 100.0)></i>
                                    </div>
                                </div>
                            }
                        })
                        .collect_view()}
                </div>
            </div>
        </div>
        <div class="grid g-main-side">
            <div class="card">
                <h2>"Spend, day by day"</h2>
                <p class="sub small">"What the items that finished each day cost, in dollars where the model has a price."</p>
                {spend_days(&m.cost.per_day)}
            </div>
            <div class="card">
                <h2>"Where the money goes"</h2>
                <p class="sub small">"Spend by project and by line, costliest first."</p>
                <div class="stream">{spend_areas(&m.cost.by_area)}</div>
            </div>
        </div>
        <div class="card">
            <h2>"Model usage"</h2>
            <p class="sub small">
                "Every model call, including the helper agents each work order sent, costliest first."
            </p>
            {model_usage(&m.model_usage)}
        </div>
        <div class="grid g2">
            <div class="card">
                <h2>"By line"</h2>
                <table class="t small">
                    <thead>
                        <tr>
                            <th>"Line"</th>
                            <th>"Finished"</th>
                            <th>"First pass"</th>
                            <th>"Escapes"</th>
                            <th>"Stops"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {m
                            .lines
                            .iter()
                            .map(|l| {
                                view! {
                                    <tr>
                                        <td>{l.name.clone()}</td>
                                        <td>{l.finished}</td>
                                        <td>{pct(l.first_pass_yield)}</td>
                                        <td class:no={l.escapes > 0}>{l.escapes}</td>
                                        <td>{l.stops}</td>
                                    </tr>
                                }
                            })
                            .collect_view()}
                    </tbody>
                </table>
            </div>
            <div class="card">
                <h2>"By build model"</h2>
                <table class="t small">
                    <thead>
                        <tr>
                            <th>"Model"</th>
                            <th>"Finished"</th>
                            <th>"First pass"</th>
                            <th>"Escapes"</th>
                            <th title="What this model itself spent per order it built">"Model spend / item"</th>
                            <th title="Whole order cost per item, every model it used included">"Order cost / item"</th>
                        </tr>
                    </thead>
                    <tbody>
                        {m.models.iter().map(model_row).collect_view()}
                    </tbody>
                </table>
            </div>
        </div>
    }
}

fn spend_days(days: &[SpendDay]) -> impl IntoView {
    let priced = days.iter().any(|d| d.usd.is_some());
    let value = |d: &SpendDay| {
        if priced {
            d.usd.unwrap_or(0.0)
        } else {
            d.tokens as f64
        }
    };
    let top = days
        .iter()
        .map(value)
        .fold(0.0_f64, f64::max)
        .max(f64::MIN_POSITIVE);
    let label = move |d: &SpendDay| {
        if priced {
            usd(Some(d.usd.unwrap_or(0.0)))
        } else {
            format!("{} tokens", d.tokens)
        }
    };
    view! {
        <div class="spend-days">
            {days
                .iter()
                .map(|d| {
                    let title = format!("{}: {}", date_of(Some(d.day)), label(d));
                    view! {
                        <div class="spend-day" title=title>
                            <i style=format!("height:{:.1}%", value(d) / top * 100.0)></i>
                        </div>
                    }
                })
                .collect_view()}
        </div>
    }
}

fn model_usage(rows: &[kingdom_core::metrics::ModelUsage]) -> impl IntoView {
    if rows.is_empty() {
        return view! { <p class="small faint">"No model calls recorded in this range."</p> }
            .into_any();
    }
    view! {
        <table class="t small">
            <thead>
                <tr>
                    <th>"Model"</th>
                    <th>"Items"</th>
                    <th>"Requests"</th>
                    <th>"Tokens in"</th>
                    <th>"Tokens out"</th>
                    <th>"Cost"</th>
                </tr>
            </thead>
            <tbody>
                {rows
                    .iter()
                    .map(|r| {
                        view! {
                            <tr>
                                <td class="mono">{r.model.clone()}</td>
                                <td>{r.items}</td>
                                <td>{r.requests}</td>
                                <td>{r.tokens_in}</td>
                                <td>{r.tokens_out}</td>
                                <td>{usd(Some(r.usd))}</td>
                            </tr>
                        }
                    })
                    .collect_view()}
            </tbody>
        </table>
    }
    .into_any()
}

fn spend_areas(areas: &[SpendArea]) -> impl IntoView {
    let priced = areas.iter().any(|a| a.usd.is_some());
    let value = |a: &SpendArea| {
        if priced {
            a.usd.unwrap_or(0.0)
        } else {
            a.tokens as f64
        }
    };
    let top = areas
        .iter()
        .map(value)
        .fold(0.0_f64, f64::max)
        .max(f64::MIN_POSITIVE);
    areas
        .iter()
        .map(|a| {
            let kind = match a.kind.as_str() {
                "line" => "line",
                _ => "project",
            };
            let amount = if priced { usd(a.usd) } else { format!("{} tokens", a.tokens) };
            view! {
                <div class="stream-row">
                    <span class="small">{format!("{} \u{b7} {}", a.name, kind)}</span>
                    <span class="tiny faint right">{format!("{amount} \u{b7} {} items", a.items)}</span>
                    <div class="bar"><i style=format!("width:{:.1}%", value(a) / top * 100.0)></i></div>
                </div>
            }
        })
        .collect_view()
}

fn model_row(r: &ModelRow) -> impl IntoView {
    let per = match (r.usd_per_item, r.tokens_per_item) {
        (Some(_), _) => usd(r.usd_per_item),
        (None, Some(t)) => format!("{t} tokens"),
        _ => "\u{2014}".to_string(),
    };
    view! {
        <tr>
            <td class="mono">{r.model.clone()}</td>
            <td>{r.finished}</td>
            <td>{pct(r.first_pass_yield)}</td>
            <td class:no={r.escapes > 0}>{r.escapes}</td>
            <td>{per}</td>
            <td>{usd(r.order_usd_per_item)}</td>
        </tr>
    }
}

const W: f64 = 600.0;
const H: f64 = 160.0;
const PAD: f64 = 8.0;

/// The p-chart: each day's first-pass yield, its centre line and 3σ limits.
#[component]
fn PChart(days: Vec<ChartDay>) -> impl IntoView {
    if days.iter().all(|d| d.n == 0) {
        return view! {
            <p class="muted small">"Nothing has been judged at QC in this window yet."</p>
        }
        .into_any();
    }
    let step = (W - 2.0 * PAD) / (days.len().max(2) - 1) as f64;
    let x = move |i: usize| PAD + i as f64 * step;
    let y = |p: f64| PAD + (1.0 - p.clamp(0.0, 1.0)) * (H - 2.0 * PAD);
    let path = |pick: &dyn Fn(&ChartDay) -> Option<f64>| {
        let mut d = String::new();
        let mut pen = false;
        for (i, day) in days.iter().enumerate() {
            match pick(day) {
                Some(v) => {
                    d.push_str(&format!(
                        "{}{:.1},{:.1} ",
                        if pen { "L" } else { "M" },
                        x(i),
                        y(v)
                    ));
                    pen = true;
                }
                None => pen = false,
            }
        }
        d
    };
    let upper = path(&|d| d.n.gt(&0).then_some(d.upper).flatten());
    let lower = path(&|d| d.n.gt(&0).then_some(d.lower).flatten());
    let center = path(&|d| d.center);
    let line = path(&|d| d.p);
    let points = days
        .iter()
        .enumerate()
        .filter_map(|(i, d)| {
            let p = d.p?;
            let title = format!(
                "{}: {} of {} first time{}",
                date_of(Some(d.day)),
                pct(Some(p)),
                d.n,
                d.cause
                    .as_ref()
                    .map(|c| format!(" \u{2014} {c}"))
                    .unwrap_or_default(),
            );
            Some(view! {
                <circle class:out=d.out cx=format!("{:.1}", x(i)) cy=format!("{:.1}", y(p)) r="3.5">
                    <title>{title}</title>
                </circle>
            })
        })
        .collect_view();
    let causes = days
        .iter()
        .filter(|d| d.out)
        .map(|d| {
            let why = d
                .cause
                .clone()
                .unwrap_or_else(|| "no cause the data shows".to_string());
            view! {
                <li>
                    <b>{format!("{} out of limits", pct(d.p))}</b>
                    " "
                    <span class="muted">{why}</span>
                </li>
            }
        })
        .collect_view();

    view! {
        <svg class="pchart" viewBox=format!("0 0 {W} {H}") preserveAspectRatio="none">
            <path class="limit" d=upper></path>
            <path class="limit" d=lower></path>
            <path class="center" d=center></path>
            <path class="yield" d=line></path>
            {points}
        </svg>
        <div class="row tiny faint">
            <span>{date_of(days.first().map(|d| d.day))}</span>
            <span class="right">{date_of(days.last().map(|d| d.day))}</span>
        </div>
        <ul class="small causes">{causes}</ul>
    }
    .into_any()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_span_reads_in_the_largest_units_that_fit() {
        assert_eq!(span(Some(12 * 60_000)), "12m");
        assert_eq!(span(Some(200 * 60_000)), "3h 20m");
        assert_eq!(span(Some((52 * 60 + 5) * 60_000)), "2d 4h");
        assert_eq!(span(None), "\u{2014}");
    }
}

/// The range control: a button naming the range, arrows that step it by its
/// own length, and a panel of presets and a custom from/to.
#[component]
fn RangePicker(
    range: Memo<kingdom_core::range::DateRange>,
    set_range: Callback<kingdom_core::range::DateRange>,
) -> impl IntoView {
    use kingdom_core::range::{iso, parse_iso, presets, DateRange};
    let (open, set_open) = signal(false);
    let (from, set_from) = signal(String::new());
    let (to, set_to) = signal(String::new());
    let show = move |_| {
        let r = range.get_untracked();
        set_from.set(iso(r.from));
        set_to.set(iso(r.to));
        set_open.update(|o| *o = !*o);
    };
    let custom = move || match (parse_iso(&from.get()), parse_iso(&to.get())) {
        (Some(f), Some(t)) if f <= t => Some(DateRange { from: f, to: t }),
        _ => None,
    };
    let apply = move |_| {
        if let Some(r) = custom() {
            set_range.run(r);
            set_open.set(false);
        }
    };
    let today_iso = move || iso(today());
    let escape = window_event_listener(leptos::ev::keydown, move |e| {
        if e.key() == "Escape" {
            set_open.set(false);
        }
    });
    on_cleanup(move || escape.remove());
    view! {
        <div class="range-picker">
            <button class="btn sm" title="Earlier" aria-label="Earlier"
                on:click=move |_| set_range.run(range.get_untracked().shift(-1))>"\u{2039}"</button>
            <button class="btn sm range-trigger" aria-haspopup="dialog" aria-expanded=move || open.get().to_string() on:click=show>
                {move || {
                    let r = range.get();
                    let name = presets(today())
                        .into_iter()
                        .find(|(_, p)| *p == r)
                        .map(|(n, _)| n.to_string());
                    format!("{} \u{00b7} {}", r.describe(), name.unwrap_or_else(|| format!("{} days", r.days())))
                }}
            </button>
            <button class="btn sm" title="Later" aria-label="Later"
                disabled=move || { range.get().to >= today() }
                on:click=move |_| set_range.run(range.get_untracked().shift(1))>"\u{203a}"</button>
            <Show when=move || open.get()>
                <div class="range-scrim" on:click=move |_| set_open.set(false)></div>
                <div class="range-panel" role="dialog" aria-label="Pick a date range">
                    <div class="range-presets">
                        {presets(today())
                            .into_iter()
                            .map(|(name, r)| view! {
                                <button class="btn sm" class:on=move || range.get() == r
                                    on:click=move |_| { set_range.run(r); set_open.set(false); }>{name}</button>
                            })
                            .collect_view()}
                    </div>
                    <div class="range-custom">
                        <label>"From"
                            <input type="date" prop:value=from max=move || to.get()
                                on:input=move |e| set_from.set(event_target_value(&e))/>
                        </label>
                        <label>"To"
                            <input type="date" prop:value=to min=move || from.get() max=today_iso
                                on:input=move |e| set_to.set(event_target_value(&e))/>
                        </label>
                        <p class="muted small">{move || match custom() {
                            Some(r) if r.days() > kingdom_core::range::MAX_DAYS =>
                                format!("{} days; the last 365 will be measured.", r.days()),
                            Some(r) => format!("{} days", r.days()),
                            None => "Pick a start on or before the end.".to_string(),
                        }}</p>
                        <div class="range-actions">
                            <button class="btn sm" on:click=move |_| set_open.set(false)>"Cancel"</button>
                            <button class="btn sm on" disabled=move || custom().is_none() on:click=apply>"Apply"</button>
                        </div>
                    </div>
                </div>
            </Show>
        </div>
    }
}
