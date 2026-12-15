//! The plant: what the machine the factory runs on is carrying (SPEC §9).
//!
//! The server fills this in; the plant page draws it.

use crate::lease::Leased;
use crate::Isolation;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Machine {
    pub cpus: usize,
    /// One, five and fifteen minute load averages.
    pub load: [f32; 3],
    pub mem_total_kb: u64,
    pub mem_available_kb: u64,
}

impl Machine {
    /// Share of memory in use, 0..=1.
    pub fn memory_used(&self) -> f32 {
        if self.mem_total_kb == 0 {
            return 0.0;
        }
        1.0 - self.mem_available_kb as f32 / self.mem_total_kb as f32
    }

    /// The one-minute load over the cores, 0.. (above 1 is overloaded).
    pub fn cpu_pressure(&self) -> f32 {
        if self.cpus == 0 {
            return 0.0;
        }
        self.load[0] / self.cpus as f32
    }
}

/// How far a line's work is walled off, and the ports it needs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineIsolation {
    pub project: String,
    pub line: String,
    pub isolation: Isolation,
    pub ports: Vec<u16>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct PlantStatus {
    pub machine: Machine,
    pub slots_used: usize,
    pub slots_total: usize,
    /// Slots for work no agent is present for: checks, commands, shipping.
    pub general_slots_used: usize,
    pub general_slots_total: usize,
    pub leases: Vec<Leased>,
    pub lines: Vec<LineIsolation>,
    /// Why a network or machine of its own cannot be had here, if it cannot.
    pub namespaces_problem: Option<String>,
    /// The slot each running item holds now: an agent's while its run waits
    /// on the model, a general one while it waits on a tool call.
    #[serde(default)]
    pub holding: Vec<(crate::work::WorkItemId, crate::work::SlotKind)>,
}
