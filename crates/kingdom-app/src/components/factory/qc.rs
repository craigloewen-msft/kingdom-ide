//! Quality control: every item waiting on the user's judgement.
//!
//! An item is here because its line says it needs a person -- the gate's
//! reason is shown with it, and so is everything that made it uncertain. The
//! user accepts, sends back with a note, or scraps; the line does the rest.

use super::intake::risk_class;
use super::items::filtered;
use super::project_href;
use crate::app::KingdomState;
use kingdom_core::{work::qc_order, ItemState};
use leptos::prelude::*;

#[component]
pub fn QcInbox() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let waiting = Memo::new(move |_| {
        let mut waiting = filtered(state)
            .into_iter()
            .filter(|i| matches!(i.state, ItemState::Waiting(_)))
            .collect::<Vec<_>>();
        waiting.sort_by(qc_order);
        waiting
    });
    let batch = Memo::new(move |_| {
        waiting.with(|w| {
            w.iter()
                .filter(|i| i.batch_acceptable())
                .map(|i| i.id.to_string())
                .collect::<Vec<_>>()
        })
    });
    let accept_batch = Action::new(move |ids: &Vec<String>| {
        let ids = ids.clone();
        async move {
            match crate::factory_api::accept_batch(ids).await {
                Ok(_) => {
                    state.error.set(None);
                    if let Ok(items) = crate::factory_api::list_items().await {
                        state.items.set(items);
                    }
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let list = move || {
        waiting
            .get()
            .into_iter()
            .map(|i| {
                let href = project_href(&format!("/order/{}", i.id), state.project.get().as_ref());
                let why = match &i.state {
                    ItemState::Waiting(g) => kingdom_core::gate::without_line_rule(&g.why),
                    _ => String::new(),
                };
                view! {
                    <a class="item" href=href>
                        <span class="dot blue"></span>
                        <div>
                            <div>
                                <span class=risk_class(i.risk)>{i.risk.label()}</span>
                                <span class="faint tiny">{" "}{i.id.to_string()}" "</span>
                                {i.title.clone()}
                            </div>
                            <div class="small muted">{why}</div>
                        </div>
                    </a>
                }
            })
            .collect_view()
    };

    view! {
        <div class="factory-page qc">
            <div class="page-head">
                <div>
                    <h1>"Quality control"</h1>
                    <p>
                        "Finished work its line says needs a person, with the reason it needs one. \
                         Accept it and it ships; send it back with a note and the line reworks it. \
                         Riskiest first."
                    </p>
                </div>
                <div class="actions">
                    <Show when=move || !batch.with(|b| b.is_empty())>
                        <button
                            class="btn good"
                            title="Every item here that is LOW risk, passed every check and raised no doubt"
                            disabled=move || accept_batch.pending().get()
                            on:click=move |_| {
                                accept_batch.dispatch(batch.get_untracked());
                            }
                        >
                            {move || format!("Accept all LOW + green ({})", batch.with(Vec::len))}
                        </button>
                    </Show>
                </div>
            </div>
            <Show
                when=move || !waiting.with(|w| w.is_empty())
                fallback=|| {
                    view! {
                        <div class="card">
                            <p class="muted">
                                "Nothing is waiting for you. Items arrive here when a line's gate \
                                 or a doubt about the work asks for a person."
                            </p>
                        </div>
                    }
                }
            >
                <div class="inbox">
                    <div class="list">{list}</div>
                </div>
            </Show>
        </div>
    }
}
