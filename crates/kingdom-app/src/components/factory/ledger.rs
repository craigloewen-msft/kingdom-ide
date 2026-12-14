//! The shipped ledger: everything finished, how it finished, and whether it
//! stayed shipped.
//!
//! A shipped item is watched for a while after it lands (SPEC §9). The
//! factory reads revert commits, reopened issues and red builds itself; the
//! user can report what it cannot see, which lowers the line just the same.

use super::items::{day_clock, filtered, outcome_of, pill_of};
use super::metrics::span;
use super::order::absorb;
use super::project_href;
use crate::app::KingdomState;
use kingdom_core::{ItemState, WatchOutcome, WorkItem};
use leptos::prelude::*;

#[derive(Clone, Copy, PartialEq)]
enum Filter {
    All,
    Watching,
    Escaped,
}

#[component]
pub fn LedgerPage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (show, set_show) = signal(Filter::All);
    let rows = Memo::new(move |_| {
        let mut settled: Vec<WorkItem> = filtered(state)
            .into_iter()
            .filter(|i| i.state.is_settled())
            .filter(|i| match show.get() {
                Filter::All => true,
                Filter::Watching => matches!(i.outcome, Some(WatchOutcome::Watching { .. })),
                Filter::Escaped => matches!(i.outcome, Some(WatchOutcome::Escaped { .. })),
            })
            .collect();
        settled.sort_by_key(|i| std::cmp::Reverse(i.finished().map(|t| t.0)));
        settled
    });

    let tab = move |which: Filter, label: &'static str| {
        view! {
            <button class="btn sm" class:on=move || show.get() == which on:click=move |_| set_show.set(which)>
                {label}
            </button>
        }
    };

    view! {
        <div class="factory-page ledger">
            <div class="page-head">
                <div>
                    <h1>"Shipped ledger"</h1>
                    <p>
                        "Everything finished, newest first. Shipped work is watched after it lands \
                         \u{2014} a revert, a reopened issue or a red build counts as an escape, \
                         and an escape lowers its line's autonomy."
                    </p>
                </div>
                <div class="actions seg">
                    {tab(Filter::All, "All")}
                    {tab(Filter::Watching, "Watching")}
                    {tab(Filter::Escaped, "Escaped")}
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            <Show
                when=move || rows.with(|r| !r.is_empty())
                fallback=|| view! { <div class="card"><p class="muted">"Nothing finished here yet."</p></div> }
            >
                <div class="card flush">
                    <table class="t ledger-table">
                        <thead>
                            <tr>
                                <th>"Order"</th>
                                <th>"Line"</th>
                                <th>"Finished"</th>
                                <th>"Lead"</th>
                                <th>"Since"</th>
                                <th></th>
                            </tr>
                        </thead>
                        <tbody>
                            <For each=move || rows.get() key=|i| format!("{}|{}|{}", i.id, i.outcome.as_ref().map(|o| o.key()).unwrap_or(""), i.state.label()) let:item>
                                <LedgerRow item=item/>
                            </For>
                        </tbody>
                    </table>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn LedgerRow(item: WorkItem) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (open, set_open) = signal(false);
    let (signal_text, set_signal_text) = signal(String::new());
    let report = Action::new(move |(id, signal): &(String, String)| {
        let (id, signal) = (id.clone(), signal.clone());
        async move {
            match crate::factory_api::report_escape(id, signal).await {
                Ok(item) => {
                    state.error.set(None);
                    set_open.set(false);
                    absorb(state, item);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let (label, tint) = pill_of(&item.state);
    let href = project_href(
        &format!("/order/{}", item.id),
        state.project.get_untracked().as_ref(),
    );
    let city = state
        .kingdom
        .with_untracked(|k| k.city(&item.project).map(|c| c.name.clone()))
        .unwrap_or_else(|| item.project.to_string());
    let detail = match &item.state {
        ItemState::Shipped { commit, into } => {
            format!("{} on {into}", commit.chars().take(8).collect::<String>())
        }
        ItemState::Done { note } => note.clone(),
        ItemState::Scrapped { reason } => reason.clone(),
        _ => String::new(),
    };
    let lead = span(item.finished().zip(item.created_at).map(|(f, c)| f.0 - c.0));
    let outcome = outcome_of(&item);
    let escapable = matches!(item.state, ItemState::Shipped { .. })
        && !matches!(item.outcome, Some(WatchOutcome::Escaped { .. }));
    let id = item.id.to_string();
    let escaped = matches!(item.outcome, Some(WatchOutcome::Escaped { .. }));

    view! {
        <tr class:escaped=escaped>
            <td>
                <a href=href>
                    <span class="faint mono">{item.id.to_string()}</span>
                    " "
                    {item.title.clone()}
                </a>
                <div class="tiny faint">
                    {city}" \u{b7} "{detail}
                    {item.external.clone().map(|e| view! {
                        " \u{b7} "
                        <a href=e.url.clone() target="_blank" rel="noopener">{e.label()}</a>
                    })}
                </div>
            </td>
            <td class="small">{item.line.name.clone()}</td>
            <td class="small">
                <span class=format!("pill {tint}")>{label}</span>
                " "
                <span class="faint">{day_clock(item.finished())}</span>
            </td>
            <td class="small">{lead}</td>
            <td class="small">
                {outcome
                    .map(|(label, tint, detail)| {
                        view! {
                            <span class=format!("pill {tint}") title=detail.clone()>{label}</span>
                            <div class="tiny faint">{detail}</div>
                        }
                    })}
            </td>
            <td class="right">
                <Show when=move || escapable>
                    <button class="btn sm ghost" on:click=move |_| set_open.update(|o| *o = !*o)>
                        "Report escape"
                    </button>
                </Show>
            </td>
        </tr>
        <Show when=move || open.get()>
            {
                let id = id.clone();
                view! {
                    <tr class="escape-form">
                        <td colspan="6">
                            <div class="row">
                                <input
                                    class="grow"
                                    placeholder="What went wrong after it shipped? (a customer bug, a broken page, \u{2026})"
                                    prop:value=move || signal_text.get()
                                    on:input=move |ev| set_signal_text.set(event_target_value(&ev))
                                />
                                <button
                                    class="btn sm danger"
                                    disabled=move || report.pending().get() || signal_text.with(|s| s.trim().is_empty())
                                    on:click={
                                        let id = id.clone();
                                        move |_| {
                                            report.dispatch((id.clone(), signal_text.get_untracked()));
                                        }
                                    }
                                >
                                    "Mark escaped"
                                </button>
                            </div>
                            <p class="tiny faint">
                                "This lowers the line one level and files the reason on the standards screen."
                            </p>
                        </td>
                    </tr>
                }
            }
        </Show>
    }
}
