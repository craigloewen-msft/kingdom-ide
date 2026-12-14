//! Small pieces every factory screen draws a plan with: its badge, and how long
//! ago it last moved.

use kingdom_core::{Attention, Permissions, PlanStatus, Timestamp};
use leptos::prelude::*;

/// How often a list of plans re-reads the clock, in milliseconds.
///
/// The finest thing an age line says is a whole minute, so half of that bounds
/// the lag at a number nobody can catch being wrong.
#[cfg(feature = "hydrate")]
const TICK_MS: u64 = 30_000;

/// How long ago something happened, written for a glance in a rail.
///
/// Four bands, chosen for what the number is *for* -- "has this agent gone
/// quiet?" -- rather than for precision:
///
/// | Since | Reads as | Why |
/// |---|---|---|
/// | under a minute | `just now` | still moving; a number here would be noise |
/// | under an hour | `6m ago` | the range where quiet becomes suspicious |
/// | under a day | `3h ago` | it stopped, and roughly when |
/// | -- | `5d ago` | history |
///
/// Empty for a moment nothing is known about, and that is deliberate: a plan
/// recorded before the log was timed has no age, and every alternative --
/// `0m ago`, `unknown`, a dash -- is either a claim or a word taking up a line
/// the King reads thirty of. Silence is what "not known" looks like.
///
/// A moment in the *future* reads `just now` rather than a negative. Both stamps
/// come from the same machine in practice, so the only way to get one is a clock
/// stepping under a running rail, and "just now" is the least wrong thing to say
/// about an entry made a second in the future.
pub(crate) fn since(now: Option<Timestamp>, at: Option<Timestamp>) -> String {
    let (Some(Timestamp(now)), Some(Timestamp(at))) = (now, at) else {
        return String::new();
    };

    let seconds = (now - at).max(0) / 1_000;
    if seconds < 60 {
        return "just now".to_string();
    }
    let minutes = seconds / 60;
    if minutes < 60 {
        return format!("{minutes}m ago");
    }
    let hours = minutes / 60;
    if hours < 24 {
        return format!("{hours}h ago");
    }
    format!("{}d ago", hours / 24)
}

/// The rail's one clock, ticking every `TICK_MS`.
///
/// The sibling of `conversation.rs`'s `ticking_clock`, and the same shape for
/// the same two reasons: one timer for every row rather than one per row,
/// because a rail of thirty plans would otherwise wake thirty times to redraw
/// thirty strings; and browser-only, because [`Timestamp::now`] is deliberately
/// `None` on wasm and the server has no reason to guess at a number it cannot
/// keep current.
///
/// It differs in two respects. **It never stops**: the chamber's clock ticks
/// only while a deed is in flight, because a settled deed's elapsed time cannot
/// change, but an age can and does -- a plan that has done nothing for an hour
/// is exactly what the rail is trying to show -- so stopping when nothing runs
/// would freeze precisely the rows worth reading. Twice a minute is what makes
/// that affordable. And because it never stops it is never *restarted* either,
/// which is why plain `on_cleanup` suffices here: that function owns its
/// interval handle to survive an effect that re-runs on every turn, and this one
/// is started once, when the rail is built.
pub(crate) fn rail_clock() -> Memo<Option<Timestamp>> {
    let (now, set_now) = signal(None::<Timestamp>);

    #[cfg(feature = "hydrate")]
    {
        use crate::components::conversation::browser_now;

        // Read straight away, so an age appears on first paint rather than
        // thirty seconds into the visit.
        set_now.set(browser_now());

        if let Ok(handle) = leptos::leptos_dom::helpers::set_interval_with_handle(
            move || set_now.set(browser_now()),
            std::time::Duration::from_millis(TICK_MS),
        ) {
            on_cleanup(move || handle.clear());
        }
    }

    #[cfg(not(feature = "hydrate"))]
    let _ = set_now;

    Memo::new(move |_| now.get())
}

/// What one plan's badge says, and what colour it is.
///
/// Pure, and tested below, because it is the whole of the rail's answer to "is
/// anything waiting on me?" -- the question this rail exists for -- and every
/// wrong answer is a plan the King either chases for nothing or leaves blocked
/// for an hour.
///
/// What a plan *wants* outranks the status it is in, and that is the point
/// rather than a nicety. A status describes where a plan is in its life; an
/// [`Attention`] describes whose move it is. They are genuinely independent: a
/// plan parked on a question is `Drafting` and blocked, and painting it the
/// working green says the opposite of the truth.
///
/// Under both of those sits a third question, and it is the one a live plan is
/// most often asked: *what stage is this agent at?* An agent reading the code
/// to draw a plan up and an agent changing files under an accepted one are both
/// `PlanStatus::Drafting` -- the status cannot tell them apart and never will,
/// because approval moves [`Permissions`] and nothing else. So a working plan
/// that wants nothing is badged by its remit rather than its status, and
/// `Drafting` no longer reaches the rail as a word at all.
///
/// The order is deliberate and is the whole of the ranking: whose move it is
/// first, then what stage the work is at, then where the plan is in its life.
pub(crate) fn badge_for(
    status: PlanStatus,
    needs: Option<Attention>,
    permissions: Permissions,
) -> (&'static str, &'static str) {
    match (needs, status) {
        (Some(needs), _) => (needs.label(), needs.css_suffix()),
        (None, PlanStatus::Drafting) => (permissions.label(), permissions.css_suffix()),
        (None, status) => (status.label(), status.css_suffix()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fault this feature exists for. A plan that has stopped to ask
    /// something is still `Drafting`, so a badge read off the status alone says
    /// "Drafting" in the working green -- the same thing it says for a plan
    /// cheerfully running a build, while this one sits blocked on the King.
    #[test]
    fn a_plan_waiting_on_the_king_says_so_rather_than_drafting() {
        assert_eq!(
            badge_for(
                PlanStatus::Drafting,
                Some(Attention::Question),
                Permissions::Propose
            ),
            ("Question", "asking"),
        );
        assert_eq!(
            badge_for(
                PlanStatus::Drafting,
                Some(Attention::Question),
                Permissions::Full
            ),
            ("Question", "asking"),
            "a question outranks the stage as well as the status -- an agent \
             with hands that stops to ask is still blocked on the King"
        );
    }

    /// The two halves of the product's stance, told apart.
    ///
    /// Both of these plans are `PlanStatus::Drafting` and always will be: one
    /// is reading the code to draw a plan up, the other is changing files under
    /// a plan the King accepted. The status is identical, the remit is not, and
    /// the remit is the thing he actually wants to know at a glance.
    #[test]
    fn a_live_plan_is_badged_by_its_stage_rather_than_by_drafting() {
        assert_eq!(
            badge_for(PlanStatus::Drafting, None, Permissions::Propose),
            ("Exploring", "exploring"),
        );
        assert_eq!(
            badge_for(PlanStatus::Drafting, None, Permissions::Full),
            ("Working", "working"),
        );

        assert_ne!(
            badge_for(PlanStatus::Drafting, None, Permissions::Propose),
            badge_for(PlanStatus::Drafting, None, Permissions::Full),
            "an agent still exploring and one carrying out an accepted plan \
             must never read alike -- that identity is the whole fault here"
        );
    }

    /// The stage is read only where it is true. A settled plan's remit is
    /// whatever it happened to hold when it stopped, and badging "Working" over
    /// a merged plan would report finished work as still running.
    #[test]
    fn a_settled_plan_is_never_badged_by_its_remit() {
        for permissions in [
            Permissions::ReadOnly,
            Permissions::Propose,
            Permissions::Full,
        ] {
            assert_eq!(
                badge_for(PlanStatus::Merged, None, permissions),
                ("Merged", "merged"),
            );
            assert_eq!(
                badge_for(PlanStatus::AwaitingReview, None, permissions),
                ("Awaiting review", "review"),
            );
            // Settled history wants nothing and must not be tinted as though
            // it did -- a failed plan reads as failed, not as its remit.
            assert_eq!(
                badge_for(PlanStatus::Failed, None, permissions),
                ("Failed", "failed"),
            );
        }
    }

    /// The distinction the rail already drew, kept: "Awaiting review" is true
    /// both of a plan that merely finished speaking and of one holding a plan
    /// out to be started, and only the second is something to act on.
    #[test]
    fn a_standing_proposal_still_reads_as_a_proposal() {
        assert_eq!(
            badge_for(
                PlanStatus::AwaitingReview,
                Some(Attention::Proposal),
                Permissions::Propose
            ),
            ("Proposal", "review"),
        );
        assert_eq!(
            badge_for(PlanStatus::AwaitingReview, None, Permissions::Propose),
            ("Awaiting review", "review"),
        );
    }

    /// The four bands, at each boundary.
    ///
    /// Worth pinning at the edges rather than in the middle of each range,
    /// because every one of them is an integer division that is off by one if
    /// the comparison is: `59m ago` must not become `0h ago`, and the last
    /// second of a day must not become `0d ago`.
    #[test]
    fn an_age_says_the_coarsest_true_thing() {
        let now = Some(Timestamp(100 * 86_400_000));
        let ago = |ms: i64| since(now, Some(Timestamp(100 * 86_400_000 - ms)));

        assert_eq!(ago(0), "just now");
        assert_eq!(ago(59_000), "just now");
        assert_eq!(ago(60_000), "1m ago");
        assert_eq!(ago(6 * 60_000), "6m ago");
        assert_eq!(ago(59 * 60_000), "59m ago");
        assert_eq!(ago(60 * 60_000), "1h ago");
        assert_eq!(ago(3 * 3_600_000), "3h ago");
        assert_eq!(ago(23 * 3_600_000 + 3_599_000), "23h ago");
        assert_eq!(ago(24 * 3_600_000), "1d ago");
        assert_eq!(ago(5 * 86_400_000), "5d ago");
    }

    /// Nothing known reads as nothing said.
    ///
    /// Both halves can be missing independently and for different reasons: a
    /// plan whose log predates timing has no moment, and the clock itself is
    /// `None` under SSR, where there is no browser to read it. Either way the
    /// row draws an empty line rather than inventing a number -- and the span is
    /// rendered regardless, so hydration finds the shape the server left.
    #[test]
    fn an_unknown_moment_says_nothing_at_all() {
        assert_eq!(since(Some(Timestamp(60_000)), None), "");
        assert_eq!(since(None, Some(Timestamp(0))), "");
        assert_eq!(since(None, None), "");
    }

    /// A stamp from the future is a clock that stepped, not a plan that will
    /// move later. `just now` is the least wrong thing to say about it; the
    /// arithmetic must not run backwards into `-1m ago`.
    #[test]
    fn a_moment_in_the_future_reads_as_now() {
        assert_eq!(
            since(Some(Timestamp(0)), Some(Timestamp(600_000))),
            "just now"
        );
    }
}
