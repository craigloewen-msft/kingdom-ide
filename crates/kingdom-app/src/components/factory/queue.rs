//! The queue: every unfinished work order in the order the line takes them,
//! with buttons to move one to the front, up, down or to the back.

use super::items::{filtered, pill_of, whereabouts};
use super::project_href;
use crate::app::KingdomState;
use kingdom_core::queue::{ordered, Move};
use kingdom_core::WorkItem;
use leptos::prelude::*;

#[component]
pub fn QueuePage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let rows = Memo::new(move |_| ordered(&filtered(state)));
    let shift = Action::new(move |(id, motion): &(String, Move)| {
        let (id, motion) = (id.clone(), *motion);
        async move {
            match crate::factory_api::move_in_queue(id, motion).await {
                Ok(items) => {
                    state.error.set(None);
                    state.items.set(items);
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    view! {
        <div class="factory-page queue">
            <div class="page-head">
                <div>
                    <h1>"Queue"</h1>
                    <p>
                        "Every unfinished work order, in the order the line takes them. \
                         Move one up to have it start sooner when a slot frees."
                    </p>
                </div>
            </div>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
            <Show
                when=move || rows.with(|r| !r.is_empty())
                fallback=|| view! { <div class="card"><p class="muted">"The queue is empty."</p></div> }
            >
                <div class="card flush">
                    <table class="t queue-table">
                        <thead>
                            <tr>
                                <th>"#"</th>
                                <th>"Order"</th>
                                <th>"State"</th>
                                <th>"Where"</th>
                                <th></th>
                            </tr>
                        </thead>
                        <tbody>
                            <For
                                each=move || rows.get().into_iter().enumerate()
                                key=|(n, i)| format!("{n}|{}|{}|{}", i.id, i.state.label(), i.stage)
                                let:row
                            >
                                <QueueRow place=row.0 item=row.1 shift=shift/>
                            </For>
                        </tbody>
                    </table>
                </div>
            </Show>
        </div>
    }
}

#[component]
fn QueueRow(place: usize, item: WorkItem, shift: Action<(String, Move), ()>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let href = project_href(
        &format!("/order/{}", item.id),
        state.project.get_untracked().as_ref(),
    );
    let (label, tint) = pill_of(&item.state);
    let at = whereabouts(&item);
    let id = item.id.to_string();
    let button = move |motion: Move, text: &'static str, title: &'static str| {
        let id = id.clone();
        view! {
            <button class="btn sm" title=title on:click=move |_| { shift.dispatch((id.clone(), motion)); }>
                {text}
            </button>
        }
    };
    view! {
        <tr>
            <td class="faint">{place + 1}</td>
            <td><a href=href>{item.id.to_string()}" \u{b7} "{item.title.clone()}</a></td>
            <td><span class=format!("pill {tint}")>{label}</span></td>
            <td class="small">{at}</td>
            <td class="actions">
                {button(Move::Top, "\u{2912} Top", "Promote to the front of the queue")}
                {button(Move::Up, "\u{2191}", "Move up one place")}
                {button(Move::Down, "\u{2193}", "Move down one place")}
                {button(Move::Bottom, "\u{2913}", "Send to the back of the queue")}
            </td>
        </tr>
    }
}
