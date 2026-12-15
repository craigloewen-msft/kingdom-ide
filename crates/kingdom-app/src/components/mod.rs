//! The regions of the factory shell, and the views routed inside it.

mod browser_view;
mod changes_rail;
mod conversation;
mod diff_view;
mod draft_card;
pub mod factory;
mod markdown;
mod note_composer;
mod ports_badge;
pub mod prompt_bar;
mod proposal;
mod pull_requests;
mod resizer;
pub mod review_drawer;
mod review_notes;
mod review_report;

mod terminal_view;
mod wells;

pub use browser_view::BrowserView;
pub use changes_rail::ChangesRail;
pub use conversation::Conversation;
pub use diff_view::DiffView;
pub use draft_card::DraftCard;
pub use markdown::Prose;
pub use ports_badge::PortsBadge;
pub use prompt_bar::PromptBar;
pub use proposal::ProposalCard;
pub use pull_requests::PullRequestsView;
pub use review_drawer::ReviewDrawer;
pub use review_notes::ReviewMargin;
pub use review_report::ReviewReport;

pub use terminal_view::TerminalView;
pub use wells::SharedResourcesView;
