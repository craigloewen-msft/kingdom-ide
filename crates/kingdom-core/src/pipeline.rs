//! Lines: the route a kind of work takes through the factory.
//!
//! A [`Pipeline`] is an ordered list of [`Stage`]s with the policy that runs
//! them: how much it may do unseen ([`Autonomy`]), how far its agents are
//! walled off ([`Isolation`]), and how many times Verify may send work back to
//! Build before the item stops.
//!
//! Lines are TOML files (SPEC §4.3). A project's `.factory/lines/` wins over the
//! user's `~/.factory/lines/`, which wins over the built-in lines compiled in
//! here. Reading the directories is the server's job; parsing and validating a
//! file is here, so the rules are the same wherever a line comes from.

use crate::{CityKind, Isolation, Permissions};
use serde::{Deserialize, Serialize};
use std::fmt;

/// What a station does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StageKind {
    Triage,
    Reproduce,
    Spec,
    Build,
    Integrate,
    Verify,
    Review,
    Qc,
    Ship,
    Watch,
}

/// How the engine carries a stage out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Executor {
    /// An agent works it, and finishes with `report_stage`.
    Agent,
    /// Commands run in the item's worktree.
    Checks,
    /// The user decides, if policy says a person is needed.
    Gate,
    /// Rebase, re-check, fast-forward.
    Ship,
    /// Not built yet: the item walks straight through, and the trail says so.
    Pass,
}

impl StageKind {
    pub const ALL: [StageKind; 10] = [
        StageKind::Triage,
        StageKind::Reproduce,
        StageKind::Spec,
        StageKind::Build,
        StageKind::Integrate,
        StageKind::Verify,
        StageKind::Review,
        StageKind::Qc,
        StageKind::Ship,
        StageKind::Watch,
    ];

    pub fn key(&self) -> &'static str {
        match self {
            StageKind::Triage => "triage",
            StageKind::Reproduce => "reproduce",
            StageKind::Spec => "spec",
            StageKind::Build => "build",
            StageKind::Integrate => "integrate",
            StageKind::Verify => "verify",
            StageKind::Review => "review",
            StageKind::Qc => "qc",
            StageKind::Ship => "ship",
            StageKind::Watch => "watch",
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            StageKind::Triage => "Triage",
            StageKind::Reproduce => "Reproduce",
            StageKind::Spec => "Spec",
            StageKind::Build => "Build",
            StageKind::Integrate => "Integrate",
            StageKind::Verify => "Verify",
            StageKind::Review => "Review",
            StageKind::Qc => "QC",
            StageKind::Ship => "Ship",
            StageKind::Watch => "Watch",
        }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    pub fn executor(&self) -> Executor {
        match self {
            StageKind::Reproduce
            | StageKind::Spec
            | StageKind::Build
            | StageKind::Integrate
            | StageKind::Review => Executor::Agent,
            StageKind::Verify => Executor::Checks,
            StageKind::Qc => Executor::Gate,
            StageKind::Ship => Executor::Ship,
            StageKind::Triage | StageKind::Watch => Executor::Pass,
        }
    }

    /// What an agent at this station may do unless the line says otherwise.
    pub fn default_permissions(&self) -> Permissions {
        match self {
            StageKind::Review => Permissions::Review,
            StageKind::Triage | StageKind::Watch => Permissions::ReadOnly,
            StageKind::Spec => Permissions::Propose,
            _ => Permissions::Full,
        }
    }

    /// Whether an agent at this station changes the work, so Verify's failures
    /// and QC's rework notes come back to it.
    pub fn builds(&self) -> bool {
        matches!(self, StageKind::Build | StageKind::Integrate)
    }

    /// The job an agent at this station is given, before the item's request.
    pub fn brief(&self) -> &'static str {
        match self {
            StageKind::Reproduce => {
                "Reproduce the problem before anything is fixed. Write a failing test (or a \
                 recorded browser reproduction) that shows it, and run it to prove it fails. \
                 Do not fix the problem yet."
            }
            StageKind::Build => {
                "Make the change. Keep it as small as the request allows, add or update tests \
                 for it, and run the project's tests before you report."
            }
            StageKind::Integrate => {
                "Bring the work together on the latest base branch, resolve any conflicts, \
                 and make sure the tests pass."
            }
            StageKind::Spec => {
                "Before doing anything, propose what you will do: what it changes or checks, \
                 how, what it touches and how it will be tested. Write the full proposal as \
                 markdown at `.kingdom/draft.md` and put a short version in your report. Do \
                 not change any code yet; the user reviews the proposal before any work starts."
            }
            StageKind::Review => {
                "Review the change. Build it, run it, read it, and hand back your findings. If it \
                 has anything a browser can show, start it and walk through the workflow it \
                 changes with `browser_test`: the screenshots and the tester's report are put \
                 in front of the user beside your findings, so he can check it works too. \
                 Pass every blocking or should-fix finding in `fixes` when you report: they \
                 are sent back to be fixed, tested and reviewed again before the user sees \
                 the work. Nits stay in your report only."
            }
            _ => "",
        }
    }
}

impl fmt::Display for StageKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// When a gate stops for the user.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum GatePolicy {
    /// Every item stops here.
    Always,
    /// The line's autonomy and the item's risk decide (SPEC §5).
    #[default]
    Policy,
    /// Never stops, except that HIGH risk always does.
    Never,
}

impl GatePolicy {
    pub fn key(&self) -> &'static str {
        match self {
            GatePolicy::Always => "always",
            GatePolicy::Policy => "policy",
            GatePolicy::Never => "never",
        }
    }
}

/// How much a line may do without a person (SPEC §5.1): L0 to L4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct Autonomy(pub u8);

impl Autonomy {
    pub const MAX: u8 = 4;

    pub fn name(&self) -> &'static str {
        match self.0 {
            0 => "Suggest",
            1 => "Propose",
            2 => "Build to review",
            3 => "Ship with sampling",
            _ => "Lights-out",
        }
    }
}

impl Default for Autonomy {
    fn default() -> Self {
        Autonomy(2)
    }
}

impl fmt::Display for Autonomy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "L{} {}", self.0, self.name())
    }
}

/// One check Verify runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Check {
    pub name: String,
    /// `None` for a named check, resolved by the server (see
    /// [`Check::resolve`]); a check that resolves to nothing is skipped and
    /// makes the item uncertain.
    #[serde(default)]
    pub cmd: Option<String>,
}

impl Check {
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cmd: None,
        }
    }

    pub fn command(name: impl Into<String>, cmd: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            cmd: Some(cmd.into()),
        }
    }

    /// The command to run in a project of `kind`, if there is one.
    ///
    /// `tests` is the one named check today: the project's ordinary test
    /// command, guessed from its stack. Anything else named and not given a
    /// `cmd` has nothing to run yet.
    pub fn resolve(&self, kind: CityKind) -> Option<String> {
        if let Some(cmd) = &self.cmd {
            return Some(cmd.clone());
        }
        match self.name.as_str() {
            "tests" => match kind {
                CityKind::Rust => Some("cargo test --quiet".into()),
                CityKind::Node => Some("npm test --silent".into()),
                CityKind::Python => Some("python -m pytest -q".into()),
                CityKind::Go => Some("go test ./...".into()),
                CityKind::Mixed | CityKind::Unknown => None,
            },
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stage {
    pub kind: StageKind,
    /// The model for this station's agent; `None` uses the factory default.
    #[serde(default)]
    pub model: Option<String>,
    pub permissions: Permissions,
    #[serde(default)]
    pub gate: GatePolicy,
    #[serde(default)]
    pub checks: Vec<Check>,
    /// Extra words for this station's agent, after its standard brief.
    #[serde(default)]
    pub instructions: Option<String>,
    /// For a watch stage: how long shipped work is watched, as written --
    /// `48h`, `2d`, `90m`.
    #[serde(default)]
    pub window: Option<String>,
}

impl Stage {
    pub fn of(kind: StageKind) -> Self {
        Self {
            kind,
            model: None,
            permissions: kind.default_permissions(),
            gate: GatePolicy::default(),
            checks: Vec::new(),
            instructions: None,
            window: None,
        }
    }

    fn gated(mut self, gate: GatePolicy) -> Self {
        self.gate = gate;
        self
    }

    fn checking(mut self, checks: Vec<Check>) -> Self {
        self.checks = checks;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Budget {
    #[serde(default)]
    pub usd: Option<f64>,
    #[serde(default)]
    pub wall_minutes: Option<u32>,
}

/// Where a line was read from.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum LineOrigin {
    #[default]
    BuiltIn,
    /// The user's own, from `~/.factory/lines/`.
    Profile(String),
    /// The project's, from `<project>/.factory/lines/`.
    Project(String),
}

impl LineOrigin {
    pub fn label(&self) -> String {
        match self {
            LineOrigin::BuiltIn => "built in".into(),
            LineOrigin::Profile(p) | LineOrigin::Project(p) => p.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pipeline {
    /// The file stem: `bug-fix` for `bug-fix.toml`.
    pub id: String,
    pub name: String,
    /// Request kinds this line takes: `bug`, `feature`, `pr`.
    #[serde(default)]
    pub accepts: Vec<String>,
    #[serde(default)]
    pub autonomy: Autonomy,
    /// Its own network by default, so two items never collide on a port.
    #[serde(default = "default_isolation")]
    pub isolation: Isolation,
    /// Ports the work binds while it runs. On this machine they are leased,
    /// so two items needing port 3000 take turns instead of colliding.
    #[serde(default)]
    pub ports: Vec<u16>,
    #[serde(default)]
    pub budget: Budget,
    /// How many times Verify may send work back to Build before it stops.
    #[serde(default = "default_repair_loops")]
    pub repair_loops: u32,
    /// At L3, one item in this many goes to QC anyway.
    #[serde(default = "default_sample_every")]
    pub sample_every: u32,
    /// Most items of this line running at once.
    #[serde(default)]
    pub wip: Option<u32>,
    /// The highest risk triage may dispatch to this line without the user.
    #[serde(default = "default_auto_dispatch")]
    pub auto_dispatch: crate::work::Risk,
    pub stages: Vec<Stage>,
    #[serde(default)]
    pub origin: LineOrigin,
}

fn default_repair_loops() -> u32 {
    2
}

fn default_sample_every() -> u32 {
    5
}

fn default_isolation() -> Isolation {
    Isolation::Isolated
}

fn default_auto_dispatch() -> crate::work::Risk {
    crate::work::Risk::Medium
}

impl Pipeline {
    fn built_in(id: &str, name: &str, accepts: &[&str], stages: Vec<Stage>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            accepts: accepts.iter().map(|s| s.to_string()).collect(),
            autonomy: Autonomy::default(),
            isolation: Isolation::Isolated,
            ports: Vec::new(),
            budget: Budget::default(),
            repair_loops: default_repair_loops(),
            sample_every: default_sample_every(),
            wip: None,
            auto_dispatch: default_auto_dispatch(),
            stages,
            origin: LineOrigin::BuiltIn,
        }
    }

    /// Reproduce, fix, verify, review, ship.
    pub fn bug_fix() -> Self {
        Self::built_in(
            "bug-fix",
            "Bug fix",
            &["bug"],
            vec![
                Stage::of(StageKind::Triage),
                Stage::of(StageKind::Spec),
                Stage::of(StageKind::Qc).gated(GatePolicy::Always),
                Stage::of(StageKind::Reproduce),
                Stage::of(StageKind::Build),
                Stage::of(StageKind::Verify).checking(vec![Check::named("tests")]),
                Stage::of(StageKind::Qc),
                Stage::of(StageKind::Ship),
            ],
        )
    }

    /// A small feature or chore: spec, build, verify, review, ship. The spec
    /// is not stopped for on its own; QC shows it beside the result.
    pub fn change() -> Self {
        Self::built_in(
            "change",
            "Small change",
            &["chore"],
            vec![
                Stage::of(StageKind::Triage),
                Stage::of(StageKind::Spec),
                Stage::of(StageKind::Qc).gated(GatePolicy::Always),
                Stage::of(StageKind::Build),
                Stage::of(StageKind::Verify).checking(vec![Check::named("tests")]),
                Stage::of(StageKind::Qc),
                Stage::of(StageKind::Ship),
            ],
        )
    }

    /// A feature change: larger than a small change, so it is proposed
    /// first and the user reviews the proposal before anything is built;
    /// then built, reviewed by an agent, and held for the user at QC.
    pub fn feature() -> Self {
        Self::built_in(
            "feature",
            "Feature change",
            &["feature"],
            vec![
                Stage::of(StageKind::Triage),
                Stage::of(StageKind::Spec),
                Stage::of(StageKind::Qc).gated(GatePolicy::Always),
                Stage::of(StageKind::Build),
                Stage::of(StageKind::Verify).checking(vec![Check::named("tests")]),
                Stage::of(StageKind::Review),
                Stage::of(StageKind::Qc),
                Stage::of(StageKind::Ship),
            ],
        )
    }

    /// The one line a pull request takes. Triage routes it here, the Review
    /// station checks it out read-only and hands back findings, and QC always
    /// stops for the user. From QC he decides what follows: post the comments
    /// he picks, or fix the findings -- a build on the pull request's own
    /// branch (`begin_fix`) that pushes one commit to it, never merges it.
    ///
    /// There is deliberately no separate "fix" line: a pull request is never
    /// landed by the factory, so a Build ► Verify ► Ship line over it would
    /// ship to the wrong place, and nothing could feed it.
    pub fn pr_review() -> Self {
        let mut line = Self::built_in(
            "pr-review",
            "PR review",
            &["pr"],
            vec![
                Stage::of(StageKind::Triage),
                Stage::of(StageKind::Review),
                Stage::of(StageKind::Qc).gated(GatePolicy::Always),
            ],
        );
        line.autonomy = Autonomy(1);
        line
    }

    /// The brief for `kind` on this line. A pull request's review differs
    /// from a feature's: its findings go to the user, not back to a builder.
    pub fn brief(&self, kind: StageKind) -> &'static str {
        if kind == StageKind::Review && self.needs_pull_request() {
            PR_REVIEW_BRIEF
        } else {
            kind.brief()
        }
    }

    pub fn built_ins() -> Vec<Pipeline> {
        vec![
            Self::bug_fix(),
            Self::change(),
            Self::feature(),
            Self::pr_review(),
        ]
    }

    /// Whether the line works on a pull request rather than a plain request,
    /// and so can only be fed from the pull requests screen or intake.
    pub fn needs_pull_request(&self) -> bool {
        self.accepts.iter().any(|a| a == "pr")
    }

    /// Whether any of its agents change the work, as opposed to only reading
    /// it. Untrusted text may start a line that only reads.
    pub fn builds(&self) -> bool {
        self.stages.iter().any(|s| s.kind.builds())
    }

    /// The nearest stage at or before `from` whose agent changes the work:
    /// where failures and rework notes are sent.
    pub fn build_stage_before(&self, from: usize) -> Option<usize> {
        let end = from.min(self.stages.len().saturating_sub(1));
        (0..=end).rev().find(|&i| self.stages[i].kind.builds())
    }

    /// The Spec stage a QC gate at `gate` reviews: the stage just before it,
    /// if that stage is a Spec. Rework there goes back to the Spec.
    pub fn spec_before_gate(&self, gate: usize) -> Option<usize> {
        let prev = gate.checked_sub(1)?;
        (self.stages.get(gate)?.kind == StageKind::Qc
            && self.stages.get(prev)?.kind == StageKind::Spec)
            .then_some(prev)
    }

    /// How long shipped work on this line is watched for escapes, in
    /// milliseconds: its watch stage's window, or [`DEFAULT_WATCH`].
    pub fn watch_window(&self) -> i64 {
        self.stages
            .iter()
            .find(|s| s.kind == StageKind::Watch)
            .and_then(|s| s.window.as_deref())
            .and_then(parse_window)
            .unwrap_or(DEFAULT_WATCH)
    }

    /// The line as a line file, for writing a built-in out to a project so it
    /// can be changed. [`Pipeline::from_toml`] reads it back to the same line.
    pub fn to_toml(&self) -> String {
        let mut out = String::new();
        let mut put = |key: &str, value: String| out.push_str(&format!("{key} = {value}\n"));
        put("name", quote(&self.name));
        put("accepts", list(self.accepts.iter().map(|a| quote(a))));
        put("autonomy", self.autonomy.0.to_string());
        put(
            "isolation",
            quote(match self.isolation {
                Isolation::Shared => "shared",
                Isolation::Isolated => "isolated",
                Isolation::Sealed => "sealed",
            }),
        );
        if !self.ports.is_empty() {
            put("ports", list(self.ports.iter().map(u16::to_string)));
        }
        let mut budget = Vec::new();
        if let Some(usd) = self.budget.usd {
            budget.push(format!("usd = {usd:?}"));
        }
        if let Some(m) = self.budget.wall_minutes {
            budget.push(format!("wall_minutes = {m}"));
        }
        if !budget.is_empty() {
            put("budget", format!("{{ {} }}", budget.join(", ")));
        }
        put("repair_loops", self.repair_loops.to_string());
        put("sample_every", self.sample_every.to_string());
        if let Some(wip) = self.wip {
            put("wip", wip.to_string());
        }
        put(
            "auto_dispatch",
            quote(match self.auto_dispatch {
                crate::work::Risk::Low => "low",
                crate::work::Risk::Medium => "med",
                crate::work::Risk::High => "high",
            }),
        );
        for stage in &self.stages {
            out.push_str("\n[[stage]]\n");
            out.push_str(&format!("kind = {}\n", quote(stage.kind.key())));
            if let Some(model) = &stage.model {
                out.push_str(&format!("model = {}\n", quote(model)));
            }
            if stage.permissions != stage.kind.default_permissions() {
                out.push_str(&format!(
                    "permissions = {}\n",
                    quote(permissions_key(stage.permissions))
                ));
            }
            if stage.kind == StageKind::Qc && stage.gate != GatePolicy::default() {
                out.push_str(&format!("gate = {}\n", quote(stage.gate.key())));
            }
            if !stage.checks.is_empty() {
                let checks = stage.checks.iter().map(|c| match &c.cmd {
                    None => quote(&c.name),
                    Some(cmd) => format!("{{ name = {}, cmd = {} }}", quote(&c.name), quote(cmd)),
                });
                out.push_str(&format!("checks = {}\n", list(checks)));
            }
            if let Some(text) = &stage.instructions {
                out.push_str(&format!("instructions = {}\n", quote(text)));
            }
            if let Some(window) = &stage.window {
                out.push_str(&format!("window = {}\n", quote(window)));
            }
        }
        out
    }

    /// Parses a line file. `id` is the file stem and `file` the name used in
    /// errors.
    pub fn from_toml(
        id: &str,
        file: &str,
        text: &str,
        origin: LineOrigin,
    ) -> Result<Pipeline, LineError> {
        let raw: RawLine = toml::from_str(text).map_err(|e| LineError {
            file: file.into(),
            field: e
                .span()
                .map(|s| format!("line {}", line_of(text, s.start)))
                .unwrap_or_default(),
            message: e.message().to_string(),
        })?;
        raw.validate(id, file, origin)
    }
}

/// A line file that could not be used, naming where.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineError {
    pub file: String,
    /// `stage[2].kind`, or `line 12` when only the position is known.
    pub field: String,
    pub message: String,
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.field.is_empty() {
            write!(f, "{}: {}", self.file, self.message)
        } else {
            write!(f, "{}: {}: {}", self.file, self.field, self.message)
        }
    }
}

/// How long shipped work is watched when its line does not say: two days.
pub const DEFAULT_WATCH: i64 = 48 * 60 * 60 * 1000;

/// Reads a watch window: a whole number and a unit, `m`, `h` or `d`.
/// Milliseconds, or `None` for anything else.
pub fn parse_window(text: &str) -> Option<i64> {
    let text = text.trim();
    let unit = text.chars().last()?;
    let n: i64 = text[..text.len() - unit.len_utf8()].trim().parse().ok()?;
    let ms = match unit {
        'm' => 60 * 1000,
        'h' => 60 * 60 * 1000,
        'd' => 24 * 60 * 60 * 1000,
        _ => return None,
    };
    (n > 0).then(|| n * ms)
}

/// A TOML basic string.
fn quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn list(items: impl Iterator<Item = String>) -> String {
    format!("[{}]", items.collect::<Vec<_>>().join(", "))
}

fn permissions_key(p: Permissions) -> &'static str {
    match p {
        Permissions::ReadOnly => "read_only",
        Permissions::Browse => "browse",
        Permissions::Propose => "propose",
        Permissions::Review => "review",
        Permissions::Full => "full",
    }
}

fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())].matches('\n').count() + 1
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawLine {
    name: String,
    #[serde(default)]
    accepts: Vec<String>,
    #[serde(default)]
    autonomy: Option<u8>,
    #[serde(default)]
    isolation: Option<String>,
    #[serde(default)]
    ports: Vec<u16>,
    #[serde(default)]
    budget: Option<Budget>,
    #[serde(default)]
    repair_loops: Option<u32>,
    #[serde(default)]
    sample_every: Option<u32>,
    #[serde(default)]
    wip: Option<u32>,
    #[serde(default)]
    auto_dispatch: Option<String>,
    #[serde(default, rename = "stage")]
    stages: Vec<RawStage>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStage {
    kind: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    permissions: Option<String>,
    #[serde(default)]
    gate: Option<String>,
    #[serde(default)]
    checks: Vec<RawCheck>,
    #[serde(default)]
    instructions: Option<String>,
    // Read by stations that are not built yet. Accepted so a line written to
    // the SPEC parses today, and so a typo next to them is still caught.
    #[serde(default)]
    #[allow(dead_code)]
    judge_model: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    via: Option<String>,
    #[serde(default)]
    window: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    signals: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum RawCheck {
    Named(String),
    Command {
        #[serde(default)]
        name: Option<String>,
        cmd: String,
    },
}

impl RawLine {
    fn validate(self, id: &str, file: &str, origin: LineOrigin) -> Result<Pipeline, LineError> {
        let bad = |field: String, message: String| LineError {
            file: file.into(),
            field,
            message,
        };

        if self.name.trim().is_empty() {
            return Err(bad("name".into(), "a line needs a name".into()));
        }
        let autonomy = match self.autonomy {
            None => Autonomy::default(),
            Some(n) if n <= Autonomy::MAX => Autonomy(n),
            Some(n) => {
                return Err(bad(
                    "autonomy".into(),
                    format!("{n} is not a level; use 0 to {}", Autonomy::MAX),
                ))
            }
        };
        let isolation = match self.isolation.as_deref().map(str::to_ascii_lowercase) {
            None => Isolation::Isolated,
            Some(s) if s == "shared" => Isolation::Shared,
            Some(s) if s == "isolated" => Isolation::Isolated,
            Some(s) if s == "sealed" => Isolation::Sealed,
            Some(s) => {
                return Err(bad(
                    "isolation".into(),
                    format!("\"{s}\" is not one of shared, isolated, sealed"),
                ))
            }
        };
        if self.sample_every == Some(0) {
            return Err(bad(
                "sample_every".into(),
                "must be at least 1 (1 samples every item)".into(),
            ));
        }
        let auto_dispatch = match self.auto_dispatch.as_deref().map(str::to_ascii_lowercase) {
            None => default_auto_dispatch(),
            Some(r) => match r.as_str() {
                "low" => crate::work::Risk::Low,
                "med" | "medium" => crate::work::Risk::Medium,
                "high" => crate::work::Risk::High,
                _ => {
                    return Err(bad(
                        "auto_dispatch".into(),
                        format!("\"{r}\" is not one of low, med, high"),
                    ))
                }
            },
        };
        if self.stages.is_empty() {
            return Err(bad(
                "stage".into(),
                "a line needs at least one [[stage]]".into(),
            ));
        }

        let mut stages = Vec::with_capacity(self.stages.len());
        for (i, raw) in self.stages.into_iter().enumerate() {
            let at = |f: &str| format!("stage[{i}].{f}");
            let Some(kind) = StageKind::from_key(&raw.kind.to_ascii_lowercase()) else {
                let known: Vec<&str> = StageKind::ALL.iter().map(StageKind::key).collect();
                return Err(bad(
                    at("kind"),
                    format!(
                        "unknown stage kind \"{}\" (known: {})",
                        raw.kind,
                        known.join(", ")
                    ),
                ));
            };
            let permissions = match raw.permissions.as_deref().map(str::to_ascii_lowercase) {
                None => kind.default_permissions(),
                Some(p) => match p.as_str() {
                    "read_only" | "readonly" => Permissions::ReadOnly,
                    "browse" => Permissions::Browse,
                    "propose" => Permissions::Propose,
                    "review" => Permissions::Review,
                    "full" => Permissions::Full,
                    _ => {
                        return Err(bad(
                            at("permissions"),
                            format!(
                                "\"{p}\" is not one of read_only, browse, propose, review, full"
                            ),
                        ))
                    }
                },
            };
            let gate = match raw.gate.as_deref().map(str::to_ascii_lowercase) {
                None => GatePolicy::default(),
                Some(g) => {
                    if kind != StageKind::Qc {
                        return Err(bad(
                            at("gate"),
                            format!("only a qc stage has a gate, and this is {}", kind.key()),
                        ));
                    }
                    match g.as_str() {
                        "always" => GatePolicy::Always,
                        "policy" => GatePolicy::Policy,
                        "never" => GatePolicy::Never,
                        _ => {
                            return Err(bad(
                                at("gate"),
                                format!("\"{g}\" is not one of always, policy, never"),
                            ))
                        }
                    }
                }
            };
            if !raw.checks.is_empty() && kind != StageKind::Verify {
                return Err(bad(
                    at("checks"),
                    format!(
                        "only a verify stage runs checks, and this is {}",
                        kind.key()
                    ),
                ));
            }
            let checks = raw
                .checks
                .into_iter()
                .enumerate()
                .map(|(n, c)| match c {
                    RawCheck::Named(name) => Check::named(name),
                    RawCheck::Command { name, cmd } => Check {
                        name: name.unwrap_or_else(|| format!("check {}", n + 1)),
                        cmd: Some(cmd),
                    },
                })
                .collect();
            if let Some(window) = &raw.window {
                if kind != StageKind::Watch {
                    return Err(bad(
                        at("window"),
                        format!(
                            "only a watch stage has a window, and this is {}",
                            kind.key()
                        ),
                    ));
                }
                if parse_window(window).is_none() {
                    return Err(bad(
                        at("window"),
                        format!("\"{window}\" is not a window; write it like 48h, 2d or 90m"),
                    ));
                }
            }
            stages.push(Stage {
                kind,
                model: raw.model,
                permissions,
                gate,
                checks,
                instructions: raw.instructions,
                window: raw.window,
            });
        }

        Ok(Pipeline {
            id: id.into(),
            name: self.name,
            accepts: self.accepts,
            autonomy,
            isolation,
            ports: self.ports,
            budget: self.budget.unwrap_or_default(),
            repair_loops: self.repair_loops.unwrap_or_else(default_repair_loops),
            sample_every: self.sample_every.unwrap_or_else(default_sample_every),
            wip: self.wip,
            auto_dispatch,
            stages,
            origin,
        })
    }
}

/// Picks the lines in force: earlier lists win by id. Pass the project's,
/// then the user's, then [`Pipeline::built_ins`].
pub fn layered(layers: Vec<Vec<Pipeline>>) -> Vec<Pipeline> {
    let mut out: Vec<Pipeline> = Vec::new();
    for layer in layers {
        for line in layer {
            if !out.iter().any(|l| l.id == line.id) {
                out.push(line);
            }
        }
    }
    out
}

/// The Review brief on a pull-request line: the user's three steps, in the
/// order the review remit asks for them, ending in a report for QC.
pub const PR_REVIEW_BRIEF: &str =
    "Review this pull request. First say what it claims to do. Then test \
     that claim: build and run it, and if anything a browser can show changed, walk that \
     workflow with `browser_test`; otherwise exercise it however it can be run, and run its \
     tests. Then read the code for bugs, risks and missing tests. File your findings and \
     suggested comments with `submit_review`: the user reviews them at quality control. \
     Nothing is sent back to be fixed from here.";

#[cfg(test)]
mod tests {
    use super::*;

    /// A feature request is not a small fix: its line must stop at a Spec
    /// stage so the user reviews the proposal before anything is built.
    #[test]
    fn a_feature_request_line_has_a_proposal_stage_before_building() {
        let line = Pipeline::built_ins()
            .into_iter()
            .find(|l| l.accepts.iter().any(|a| a == "feature") && l.builds())
            .expect("a line accepts features");
        let spec = line.stages.iter().position(|s| s.kind == StageKind::Spec);
        let build = line.stages.iter().position(|s| s.kind == StageKind::Build);
        assert!(
            spec.is_some() && spec < build,
            "line {:?} has no proposal (Spec) stage before Build",
            line.id
        );
    }

    /// Every built-in line proposes first: Triage, Spec, then a QC gate that
    /// always stops, so the user approves the plan before any work. A line that
    /// ships then needs QC again only when policy says so.
    #[test]
    fn every_built_in_line_is_specified_and_approved_before_work() {
        // A pull request's job is fixed -- review it -- so it has no spec.
        for line in Pipeline::built_ins()
            .into_iter()
            .filter(|l| !l.needs_pull_request())
        {
            let kinds: Vec<StageKind> = line.stages.iter().map(|s| s.kind).collect();
            assert_eq!(
                &kinds[..3],
                &[StageKind::Triage, StageKind::Spec, StageKind::Qc],
                "{}",
                line.id
            );
            assert_eq!(line.stages[2].gate, GatePolicy::Always, "{}", line.id);
            assert_eq!(line.spec_before_gate(2), Some(1));
            if line.stages.iter().any(|s| s.kind == StageKind::Ship) {
                let last_qc = line.stages.iter().rposition(|s| s.kind == StageKind::Qc);
                assert_eq!(line.stages[last_qc.unwrap()].gate, GatePolicy::Policy);
            }
        }
    }

    const SPEC_EXAMPLE: &str = r#"
name = "Bug fix"
accepts = ["bug"]
autonomy = 3
isolation = "isolated"
ports = [3000]
budget = { usd = 4.00, wall_minutes = 90 }
repair_loops = 2

[[stage]]
kind = "triage"
[[stage]]
kind = "reproduce"
model = "sonnet-5.5"
permissions = "full"
[[stage]]
kind = "build"
[[stage]]
kind = "verify"
checks = ["ci", { name = "unit", cmd = "cargo test" }]
judge_model = "gpt-6.2-sol"
[[stage]]
kind = "qc"
gate = "policy"
[[stage]]
kind = "ship"
via = "pr+merge_queue"
[[stage]]
kind = "watch"
window = "48h"
signals = ["issue_reopened"]
"#;

    #[test]
    fn the_spec_example_parses() {
        let line =
            Pipeline::from_toml("bug", "bug.toml", SPEC_EXAMPLE, LineOrigin::BuiltIn).unwrap();
        assert_eq!(line.name, "Bug fix");
        assert_eq!(line.autonomy, Autonomy(3));
        assert_eq!(line.isolation, Isolation::Isolated);
        assert_eq!(line.ports, vec![3000]);
        assert_eq!(line.budget.wall_minutes, Some(90));
        assert_eq!(line.stages.len(), 7);
        assert_eq!(line.stages[1].model.as_deref(), Some("sonnet-5.5"));
        assert_eq!(line.stages[3].checks[0], Check::named("ci"));
        assert_eq!(
            line.stages[3].checks[1],
            Check::command("unit", "cargo test")
        );
    }

    #[test]
    fn an_unknown_stage_kind_is_refused_by_field() {
        let text = "name = \"x\"\n[[stage]]\nkind = \"build\"\n[[stage]]\nkind = \"deploy\"\n";
        let err = Pipeline::from_toml("x", "x.toml", text, LineOrigin::BuiltIn).unwrap_err();
        assert_eq!(err.field, "stage[1].kind");
        assert!(err.message.contains("deploy"), "{err}");
        assert!(err.to_string().starts_with("x.toml: stage[1].kind:"));
    }

    #[test]
    fn a_typo_is_refused_with_its_line() {
        let text = "name = \"x\"\n[[stage]]\nkind = \"build\"\nmodle = \"y\"\n";
        let err = Pipeline::from_toml("x", "x.toml", text, LineOrigin::BuiltIn).unwrap_err();
        assert!(err.message.contains("modle"), "{err}");
        assert!(err.field.starts_with("line "), "{err}");
    }

    #[test]
    fn misplaced_settings_are_refused() {
        for (text, field) in [
            (
                "name = \"x\"\n[[stage]]\nkind = \"build\"\ngate = \"always\"\n",
                "stage[0].gate",
            ),
            (
                "name = \"x\"\n[[stage]]\nkind = \"qc\"\nchecks = [\"ci\"]\n",
                "stage[0].checks",
            ),
            (
                "name = \"x\"\nautonomy = 9\n[[stage]]\nkind = \"qc\"\n",
                "autonomy",
            ),
            ("name = \"x\"\n", "stage"),
        ] {
            let err = Pipeline::from_toml("x", "x.toml", text, LineOrigin::BuiltIn).unwrap_err();
            assert_eq!(err.field, field, "{err}");
        }
    }

    #[test]
    fn project_lines_win_over_profile_and_built_in() {
        let mut mine = Pipeline::bug_fix();
        mine.name = "Our bug fix".into();
        let lines = layered(vec![vec![mine], vec![], Pipeline::built_ins()]);
        assert_eq!(lines.len(), Pipeline::built_ins().len());
        assert_eq!(lines[0].name, "Our bug fix");
    }

    #[test]
    fn build_stage_is_found_behind_verify() {
        let line = Pipeline::bug_fix();
        assert_eq!(line.build_stage_before(5), Some(4));
        assert_eq!(line.build_stage_before(3), None);
    }

    #[test]
    fn the_tests_check_resolves_by_stack() {
        let check = Check::named("tests");
        assert_eq!(
            check.resolve(CityKind::Rust).as_deref(),
            Some("cargo test --quiet")
        );
        assert_eq!(check.resolve(CityKind::Unknown), None);
        assert_eq!(Check::named("ci").resolve(CityKind::Rust), None);
    }

    #[test]
    fn a_line_written_out_reads_back_the_same() {
        let mut lines = Pipeline::built_ins();
        let mut odd =
            Pipeline::from_toml("bug", "bug.toml", SPEC_EXAMPLE, LineOrigin::BuiltIn).unwrap();
        odd.stages[2].instructions = Some("Say \"why\",\n\tthen \\ stop.".into());
        odd.wip = Some(2);
        odd.auto_dispatch = crate::work::Risk::Low;
        odd.stages[0].permissions = Permissions::Browse;
        lines.push(odd);
        for line in lines {
            let text = line.to_toml();
            let back = Pipeline::from_toml(&line.id, "x.toml", &text, LineOrigin::BuiltIn)
                .unwrap_or_else(|e| panic!("{e}\n{text}"));
            assert_eq!(back, line, "{text}");
        }
    }

    #[test]
    fn watch_windows_are_read() {
        assert_eq!(parse_window("48h"), Some(DEFAULT_WATCH));
        assert_eq!(parse_window("2d"), Some(DEFAULT_WATCH));
        assert_eq!(parse_window("90m"), Some(90 * 60 * 1000));
        for bad in ["", "h", "0h", "-2h", "2w", "two days"] {
            assert_eq!(parse_window(bad), None, "{bad}");
        }
        let line =
            Pipeline::from_toml("bug", "bug.toml", SPEC_EXAMPLE, LineOrigin::BuiltIn).unwrap();
        assert_eq!(line.watch_window(), DEFAULT_WATCH);
        let text = "name = \"x\"\n[[stage]]\nkind = \"watch\"\nwindow = \"soon\"\n";
        let err = Pipeline::from_toml("x", "x.toml", text, LineOrigin::BuiltIn).unwrap_err();
        assert_eq!(err.field, "stage[0].window");
    }

    #[test]
    fn lines_get_their_own_network_by_default() {
        for line in Pipeline::built_ins() {
            assert_eq!(line.isolation, Isolation::Isolated, "{}", line.id);
        }
        let text = "name = \"x\"\n[[stage]]\nkind = \"build\"\n";
        let line = Pipeline::from_toml("x", "x.toml", text, LineOrigin::BuiltIn).unwrap();
        assert_eq!(line.isolation, Isolation::Isolated);
    }

    #[test]
    fn a_feature_change_is_a_bigger_line_than_a_small_change() {
        let lines = Pipeline::built_ins();
        let feature = lines.iter().find(|l| l.id == "feature").unwrap();
        let small = lines.iter().find(|l| l.id == "change").unwrap();
        assert_eq!(feature.name, "Feature change");
        assert!(feature.accepts.contains(&"feature".to_string()));
        assert!(!small.accepts.contains(&"feature".to_string()));
        assert!(feature.stages.len() > small.stages.len());
        assert!(feature.stages.iter().any(|s| s.kind == StageKind::Spec));
        assert!(feature.stages.iter().any(|s| s.kind == StageKind::Review));
    }

    #[test]
    fn a_small_change_is_specified_before_it_builds() {
        let line = Pipeline::change();
        let spec = line.stages.iter().position(|s| s.kind == StageKind::Spec);
        let build = line.stages.iter().position(|s| s.kind == StageKind::Build);
        assert!(spec.is_some() && spec < build);
        assert!(line.stages.iter().any(|s| s.kind == StageKind::Qc));
    }

    #[test]
    fn a_pull_request_has_one_line_and_it_never_ships() {
        let lines: Vec<_> = Pipeline::built_ins()
            .into_iter()
            .filter(|l| l.needs_pull_request())
            .collect();
        assert_eq!(lines.len(), 1, "one route for a pull request");
        let pr = &lines[0];
        assert_eq!(pr.id, "pr-review");
        assert!(!pr.builds(), "it only reads; the fix is begun from QC");
        assert!(pr.stages.iter().all(|s| s.kind != StageKind::Ship));
        let kinds: Vec<_> = pr.stages.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [StageKind::Triage, StageKind::Review, StageKind::Qc],
            "no spec to approve: the review runs, then the user sees it"
        );
        assert!(pr.brief(StageKind::Review).contains("browser_test"));
        assert!(pr.brief(StageKind::Review).contains("submit_review"));
        assert!(!pr.brief(StageKind::Review).contains("`fixes`"));
        assert_eq!(
            Pipeline::feature().brief(StageKind::Review),
            StageKind::Review.brief()
        );
        assert!(pr
            .stages
            .iter()
            .any(|s| s.kind == StageKind::Qc && s.gate == GatePolicy::Always));
    }

    #[test]
    fn built_ins_survive_a_round_trip() {
        for line in Pipeline::built_ins() {
            let json = serde_json::to_string(&line).unwrap();
            assert_eq!(serde_json::from_str::<Pipeline>(&json).unwrap(), line);
        }
    }
}
