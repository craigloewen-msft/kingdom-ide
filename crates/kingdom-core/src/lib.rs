//! # kingdom-core
//!
//! The domain model for Kingdom IDE. This crate is deliberately free of I/O and
//! of any dependency on Leptos, Axum or the filesystem, because it compiles to
//! **both** the native server and the `wasm32` browser bundle. Every type the UI
//! renders and the server produces is defined exactly once, right here.
//!
//! ## The metaphor, as types
//!
//! | Metaphor            | Type        | Meaning                                    |
//! |---------------------|-------------|--------------------------------------------|
//! | Kingdom             | [`Kingdom`] | the dev folder you opened                  |
//! | City                | [`City`]    | one project directory inside it            |
//! | Architectural Plan  | [`Plan`]    | a proposal, drafted by a model, awaiting review |
//!
//! A plan is deliberately both the unit of work and the unit of review. There
//! is no separate agent entity: the user reviews proposals, not agents, and
//! which model is drafting is an attribute of the plan.
//!
//! See `AGENTS.md` at the repository root for the philosophy behind this.

pub mod autonomy;
pub mod charter;
pub mod discussion;
pub mod flow;
pub mod guards;
pub mod ids;
pub mod intake;
pub mod kaizen;
pub mod lease;
pub mod metrics;
pub mod mockdata;
pub mod model;
pub mod naming;
pub mod permissions;
pub mod pipeline;
pub mod plant;
pub mod proposal;
pub mod pull_request;
pub mod queue;
pub mod review;
pub mod risk;
pub mod sample;
pub mod services;
pub mod stop;
pub mod work;

pub use autonomy::{Bar, Promotion, ReviewReason, TrackRecord};
pub use discussion::{
    discussion_brief, Discussion, DiscussionDelta, ReviewThread, SubmittedReview, ThreadComment,
};
pub use ids::*;
pub use intake::{
    Decision, External, IntakeOverview, Request, RequestId, RequestState, SourceCard, SourceKind,
    SourceSpec, SourcesFile, TriageReport, Trust,
};
pub use kaizen::{Change, KaizenProposal, KaizenState};
pub use lease::{Grant, Held, LeaseBook, LeaseMode, Leased};
pub use metrics::Metrics;
pub use model::*;
pub use permissions::*;
pub use pipeline::{
    Autonomy, Budget, Check, Executor, GatePolicy, LineError, LineOrigin, Pipeline, Stage,
    StageKind,
};
pub use plant::{LineIsolation, Machine, PlantStatus};
pub use pull_request::{
    comments_to_file, PullRequest, PullRequestList, PullRequestRef, PullRequestReview,
    Recommendation, ReviewComment, ReviewDecision, ReviewEvent,
};
pub use review::*;
pub use services::{
    ManifestError, ManifestTrouble, ResourceInventory, ResourceKind, ServiceManifest, ServiceScope,
    ServiceSpec, ServiceState, SharedResource,
};
pub use stop::{Remedy, RemedyKind, RemedyOption, StopKind};
pub use work::*;
