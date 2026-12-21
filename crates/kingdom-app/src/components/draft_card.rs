//! The draft a plan's model has written but not put to the user.
//!
//! A factory stage writes its proposal at `.kingdom/draft.md` and reports the
//! stage rather than proposing, and a pull-request review drafts its findings
//! in the same file before submitting them. Either way the user would
//! otherwise not see it until it became a proposal or a review, or never. Shown
//! wherever a plan's conversation is shown: the plan page, a work order's
//! logbook and a pull-request review. All three use this one card.

use crate::api::plan_draft;
use crate::components::Prose;
use kingdom_core::PlanId;
use leptos::prelude::*;

#[component]
pub fn DraftCard(
    plan: PlanId,
    /// Changes whenever the plan does, so the draft is read again as the
    /// model rewrites it.
    #[prop(into)]
    version: Signal<usize>,
    /// Hide the card when a proposal or a review already shows the same text.
    #[prop(into)]
    hidden: Signal<bool>,
) -> impl IntoView {
    let draft = Resource::new(
        move || version.get(),
        move |_| {
            let plan = plan.to_string();
            async move { plan_draft(plan).await.ok().flatten() }
        },
    );
    // Closed by default; remembered here so a re-read of the draft does not
    // shut a drawer the user opened.
    let open = RwSignal::new(false);
    view! {
        <Transition>
            {move || {
                (!hidden.get())
                    .then(|| draft.get().flatten())
                    .flatten()
                    .map(|text| {
                        view! {
                            <details
                                class="card draft-card"
                                prop:open=move || open.get()
                                on:toggle=move |ev| {
                                    let now = event_target::<web_sys::HtmlDetailsElement>(&ev)
                                        .open();
                                    if now != open.get_untracked() {
                                        open.set(now);
                                    }
                                }
                            >
                                <summary>"Draft (not yet put to you)"</summary>
                                <Prose text=text class="proposal-body"/>
                            </details>
                        }
                    })
            }}
        </Transition>
    }
}
