//! The changes rail: the column left of the transcript, listing every file the
//! run has changed.
//!
//! The factory shows *what changed*, never the project's whole file tree: the
//! user inspects output, not inventory. A row opens the file as a diff.
//!
//! # Why the summary is not fetched here
//!
//! The badge has to be right whether or not the drawer is mounted, and the
//! diff panel needs the same numbers to know when a file it is showing has
//! moved on. So the signals are held one level up, in `conversation.rs`, where
//! both readers can see them, and passed down: this rail drives the *fetching*
//! through [`super::review_drawer::fetch_changes`] but does not own the answer.

use crate::app::{KingdomState, DEFAULT_CHANGES_WIDTH};
use crate::components::resizer::{restore_width, Bounds, Grows, Resizer};
use crate::components::review_drawer::fetch_changes;
use crate::components::ReviewDrawer;
use kingdom_core::{ChangeSummary, PlanId};
use leptos::prelude::*;

const BOUNDS: Bounds = Bounds {
    min: 180.0,
    max: 420.0,
    default: DEFAULT_CHANGES_WIDTH,
};

const WIDTH_KEY: &str = "factory.changes_width";

/// The column left of the transcript: the run's changed files.
#[component]
pub fn ChangesRail(
    plan: PlanId,
    /// What the run has changed, shared with the diff panel so the two cannot
    /// disagree about what is in the workspace. Filled by this rail.
    summary: RwSignal<Option<ChangeSummary>>,
    /// Set while a fetch is in flight.
    looking: RwSignal<bool>,
    /// How many transcript entries the run has. Not read for its value -- every
    /// tick of it means the model may have touched a file.
    activity: Memo<usize>,
    /// The file the panel beside the transcript is showing as a diff, if any.
    open_file: Memo<Option<String>>,
    /// Called with a path when the user picks a changed file.
    on_diff: Callback<String>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    restore_width(state.changes_width, WIDTH_KEY, BOUNDS);

    Effect::new({
        let plan = plan.clone();
        move |_| {
            activity.track();
            fetch_changes(plan.clone(), summary, looking);
        }
    });

    // The only way to ask again when nothing is running: the refetch above is
    // driven by the model acting, so a settled run would otherwise show what
    // was true when the page opened.
    let refresh = {
        let plan = plan.clone();
        move |_| fetch_changes(plan.clone(), summary, looking)
    };

    let changed = Memo::new(move |_| summary.get().map(|s| s.files.len()).unwrap_or(0));

    view! {
        <aside class="changes-rail" style:width=move || format!("{}px", state.changes_width.get())>
            <section class="rail-pane rail-review">
                <div class="rail-pane-head">
                    <span class="rail-pane-label">"Changes"</span>
                    <Show when=move || { changed.get() > 0 }>
                        <span class="rail-pane-count">{move || changed.get()}</span>
                    </Show>
                    <span class="rail-pane-spacer"></span>
                    <button
                        class="rail-refresh"
                        class:looking=move || looking.get()
                        title="Look again for changes"
                        on:click=refresh
                    >
                        "\u{21bb}"
                    </button>
                </div>
                <ReviewDrawer
                    summary=summary
                    looking=looking
                    open_file=open_file
                    on_open=on_diff
                />
            </section>

            <Resizer
                width=state.changes_width
                grows=Grows::Rightwards
                bounds=BOUNDS
                storage_key=WIDTH_KEY
                class="changes-rail-resizer"
            />
        </aside>
    }
}
