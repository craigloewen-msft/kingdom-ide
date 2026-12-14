//! A screen the nav already links to but that is not built yet.

use leptos::prelude::*;

/// Says which screen this is, what it is for and which milestone brings it,
/// so a nav link never leads to a blank page.
#[component]
pub fn Upcoming(
    /// The screen's title, as the nav names it.
    title: &'static str,
    /// One sentence on what it will do.
    blurb: &'static str,
    /// Which milestone of `docs/factory/DEV-PLAN.md` builds it, e.g. `"M2"`.
    milestone: &'static str,
) -> impl IntoView {
    view! {
        <div class="factory-page">
            <div class="page-head">
                <div>
                    <h1>{title}</h1>
                    <p>{blurb}</p>
                </div>
            </div>
            <div class="callout">
                "This station arrives in "<b>{milestone}</b>
                ". The mock in docs/factory/mocks shows what it will look like."
            </div>
        </div>
    }
}
