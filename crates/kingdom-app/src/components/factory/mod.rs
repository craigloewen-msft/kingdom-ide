//! The factory's own screens and the shell they hang in.
//!
//! Everything older -- the conversation, the diff, the pull requests screen,
//! the shared-resources screen -- is routed *inside* [`Shell`] rather than
//! rewritten, so every flow that worked before the factory still works.

mod andon;
mod badges;
mod floor;
mod intake;
mod items;
mod order;
mod plant;
mod qc;
mod shell;
mod upcoming;

pub use andon::AndonPage;
pub(crate) use badges::{badge_for, rail_clock, since};
pub use floor::Floor;
pub use intake::IntakePage;
pub use order::OrderPage;
pub use plant::PlantPage;
pub use qc::QcInbox;
pub use shell::{project_href, Shell};
pub use upcoming::Upcoming;
