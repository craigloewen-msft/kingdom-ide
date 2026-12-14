//! The factory: work items moving down lines, driven by an engine.
//!
//! The state machine is pure and lives in `kingdom_core::flow`. Everything
//! here is what it needs from the machine: requests arriving ([`intake`]),
//! somewhere to keep items ([`store`]), the lines they run on ([`lines`]),
//! the agent runs that do a stage's work ([`runs`]), the deterministic
//! stations ([`executors`], [`ship`]), the leases that keep items from
//! colliding over what they share ([`leases`]) and the loop that drives them
//! all ([`engine`]). After shipping, [`watch`] looks for escapes, and
//! [`kaizen`] files and applies what the retro proposes.

pub mod engine;
pub mod executors;
pub mod intake;
pub mod kaizen;
pub mod leases;
pub mod lines;
pub mod runs;
pub mod ship;
pub mod store;
pub mod watch;

#[cfg(test)]
mod tests;
