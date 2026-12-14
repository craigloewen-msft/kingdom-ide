// The fake factory every mock screen draws from, so the screens agree.

const PROJECTS = {
  agora: { name: "agora", stack: "Next.js · Mongo", color: "#4aa3ff" },
  calendar: { name: "autotaskcalendar", stack: "Vite · Postgres", color: "#2fbf71" },
  ledger: { name: "ledger-api", stack: "Rust · axum", color: "#f5b301" },
  factory: { name: "factory", stack: "Rust · Leptos", color: "#a879ff" },
};

// Roles, not personalities. Each is a prompt + tool remit + default model.
const AGENTS = {
  triage: { short: "Tr", color: "#3fd0d4", role: "Triager", model: "claude-haiku-5.5" },
  planner: { short: "Pl", color: "#a879ff", role: "Planner", model: "claude-opus-5.5" },
  builder: { short: "Bu", color: "#2fbf71", role: "Builder", model: "claude-sonnet-5.5" },
  tester: { short: "Te", color: "#4aa3ff", role: "Tester", model: "gpt-6.2-sol" },
  reviewer: { short: "Rv", color: "#ff8c8c", role: "Reviewer", model: "gpt-6.3-astra" },
  integrator: { short: "In", color: "#f5b301", role: "Integrator", model: "claude-sonnet-5.5" },
  watcher: { short: "Wa", color: "#b9c2cc", role: "Watcher", model: "claude-haiku-5.5" },
  retro: { short: "Re", color: "#ff9e5e", role: "Retro", model: "claude-opus-5.5" },
};

const STATIONS = [
  { key: "triage", name: "Triage", wip: 6, agent: "triage", desc: "classify · dedupe · size · route" },
  { key: "spec", name: "Spec", wip: 4, agent: "planner", desc: "requirements · acceptance · tasks", gate: "spec approval (per line)" },
  { key: "build", name: "Build", wip: 8, agent: "builder", desc: "isolated worktree + sandbox" },
  { key: "verify", name: "Verify", wip: 6, agent: "tester", desc: "tests · CI · browser · holdouts · judge" },
  { key: "qc", name: "Quality control", wip: 8, agent: null, desc: "your review — risk-ranked", gate: "human" },
  { key: "ship", name: "Ship", wip: 3, agent: "integrator", desc: "merge queue · push · deploy" },
  { key: "watch", name: "Watch", wip: 10, agent: "watcher", desc: "did it actually fix it?" },
];

// state: running | waiting (on you) | stopped (andon) | queued
const ORDERS = [
  { id: "WO-215", title: "TypeError: cannot read 'tz' of undefined in calendar export", type: "incident", project: "calendar", station: "triage", state: "running", agent: "triage", src: "Sentry", age: "2m", cost: 0.04, progress: 40 },
  { id: "WO-216", title: "Dark-mode toggle does nothing on Safari 19", type: "bug", project: "agora", station: "triage", state: "running", agent: "triage", src: "GitHub #3418", age: "6m", cost: 0.03, progress: 70 },
  { id: "WO-217", title: "Dependabot: lodash 4.17.21 → 4.18.2 (CVE-2026-1182)", type: "dep", project: "agora", station: "triage", state: "queued", agent: "triage", src: "Dependabot", age: "9m", cost: 0 },

  { id: "WO-207", title: "Recurring events (daily / weekly / custom RRULE)", type: "feat", project: "calendar", station: "spec", state: "waiting", agent: "planner", src: "You (typed)", age: "1h 12m", cost: 1.85, risk: "high", gateNote: "Spec ready for approval" },
  { id: "WO-213", title: "Export ledger to CSV", type: "feat", project: "ledger", station: "spec", state: "stopped", agent: "planner", src: "Slack #ledger", age: "38m", cost: 0.62, andon: "question" },
  { id: "WO-214", title: "Migrate agora from mongodb driver 5 → 6", type: "chore", project: "agora", station: "spec", state: "running", agent: "planner", src: "Schedule (monthly deps)", age: "14m", cost: 0.41, progress: 55 },

  { id: "WO-205", title: "Split the monolithic settings page", type: "feat", project: "agora", station: "build", state: "running", agent: "builder", src: "GitHub #3390", age: "2h 4m", cost: 4.12, progress: 62, batch: ["205.1 Profile tab", "205.2 Notifications tab", "205.3 Billing tab"] },
  { id: "WO-210", title: "N+1 query on /accounts list", type: "bug", project: "ledger", station: "build", state: "running", agent: "builder", src: "Sentry perf", age: "31m", cost: 0.88, progress: 35 },
  { id: "WO-211", title: "Bump axum 0.8 → 0.9", type: "dep", project: "ledger", station: "build", state: "stopped", agent: "builder", src: "Schedule (monthly deps)", age: "22m", cost: 0.37, andon: "collision" },
  { id: "WO-206", title: "Rate-limit the public API (token bucket per key)", type: "feat", project: "ledger", station: "build", state: "running", agent: "builder", src: "GitHub #551", age: "1h 40m", cost: 3.05, progress: 80 },

  { id: "WO-204", title: "Reminders drift an hour after DST change", type: "bug", project: "calendar", station: "verify", state: "running", agent: "tester", src: "GitHub #1204", age: "54m", cost: 1.21, progress: 65 },
  { id: "WO-202", title: "Replace moment.js with date-fns", type: "chore", project: "calendar", station: "verify", state: "stopped", agent: "tester", src: "You (typed)", age: "3h 10m", cost: 6.40, andon: "flaky" },
  { id: "WO-200", title: "Accessibility pass on the login flow", type: "feat", project: "agora", station: "verify", state: "running", agent: "tester", src: "GitHub #3377", age: "1h 2m", cost: 2.33, progress: 30 },

  { id: "WO-212", title: "Saving a draft twice duplicates the post", type: "bug", project: "agora", station: "qc", state: "waiting", agent: "reviewer", src: "GitHub #3412", age: "41m", cost: 0.96, risk: "low", sampled: true },
  { id: "WO-203", title: "Shared calendars with per-member permissions", type: "feat", project: "calendar", station: "qc", state: "waiting", agent: "reviewer", src: "GitHub #1188", age: "5h 20m", cost: 9.74, risk: "high" },
  { id: "WO-198", title: "Review PR #88 — 'Add OAuth login' by @mira", type: "review", project: "agora", station: "qc", state: "waiting", agent: "reviewer", src: "PR review request", age: "1h 5m", cost: 1.44, risk: "med" },
  { id: "WO-201", title: "Patch-level dependency bumps (7 packages)", type: "dep", project: "agora", station: "qc", state: "waiting", agent: "reviewer", src: "Schedule (weekly deps)", age: "2h", cost: 0.52, risk: "low" },
  { id: "WO-199", title: "500 on /export when account has no entries", type: "incident", project: "ledger", station: "qc", state: "waiting", agent: "reviewer", src: "Sentry", age: "47m", cost: 0.74, risk: "med" },
  { id: "WO-197", title: "Remove the dead `newEditor` feature flag", type: "chore", project: "agora", station: "qc", state: "waiting", agent: "reviewer", src: "Schedule (flag cleanup)", age: "3h", cost: 0.31, risk: "low" },

  { id: "WO-195", title: "Cache tenant lookups in the auth middleware", type: "feat", project: "ledger", station: "ship", state: "running", agent: "integrator", src: "GitHub #548", age: "4m", cost: 2.10, progress: 70, note: "merge queue · position 1 of 2" },
  { id: "WO-196", title: "Fix findings on PR #84 (push to branch)", type: "review", project: "agora", station: "ship", state: "queued", agent: "integrator", src: "From WO-188", age: "1m", cost: 0.66, note: "merge queue · position 2 of 2" },

  { id: "WO-190", title: "500 on /export for archived accounts", type: "incident", project: "ledger", station: "watch", state: "running", agent: "watcher", src: "Sentry", age: "18h", cost: 0.92, note: "error rate 41/h → 0/h · closes in 6h" },
  { id: "WO-191", title: "Calendar week view off-by-one on Sundays", type: "bug", project: "calendar", station: "watch", state: "running", agent: "watcher", src: "GitHub #1199", age: "1d", cost: 1.10, note: "reporter asked to confirm" },
  { id: "WO-209", title: "Autosave fires while typing in IME composition", type: "bug", project: "agora", station: "watch", state: "running", agent: "watcher", src: "GitHub #3401", age: "20h", cost: 0.83, note: "no regressions · closes in 4h" },
];

const ANDON = [
  { id: "andon-collision", order: "WO-211", kind: "Resource collision", lamp: "red", age: "4m",
    what: "Builder's `cargo test` needs port 3000 for the integration server; WO-206's dev server has held it for 41 min.",
    diag: "Both runs are on this machine's network (Isolation: shared). The axum bump does not need a fixed port.",
    actions: ["Give WO-211 a network of its own", "Queue behind WO-206's lease", "Kill WO-206's dev server"] },
  { id: "andon-flaky", order: "WO-202", kind: "Repair loop exhausted", lamp: "red", age: "26m",
    what: "`reminders.spec.ts › fires at local midnight` failed 2 of 5 reruns. The line allows 2 repair attempts; both spent.",
    diag: "Tester believes the test is flaky, not the change: it fails on main 1 in 6 runs too (ran it 12×). Wall-clock dependent.",
    actions: ["Quarantine test + continue", "Spawn order: fix the flaky test", "Send back to Build"] },
  { id: "andon-question", order: "WO-213", kind: "Agent asked a question", lamp: "amber", age: "11m",
    what: "Should the CSV export include voided entries? The issue and the Slack thread disagree.",
    diag: "Issue #560 says 'everything'; Slack (@dan) says accountants only want posted entries. Planner suggests a `--include-voided` flag, default off.",
    actions: ["Use planner's suggestion", "Include voided", "Exclude voided", "Answer in words…"] },
];

const INTAKE = [
  { id: "req-3412", src: "GitHub issue", srcIco: "◉", ref: "agora#3412", title: "Saving a draft twice duplicates the post", who: "@lena-k", age: "48m", state: "dispatched", order: "WO-212", type: "bug", conf: 0.94, size: "S", risk: "low", line: "Bug fix" },
  { id: "req-pr-88", src: "PR review request", srcIco: "⇄", ref: "agora#88", title: "Add OAuth login (GitHub, Google)", who: "@mira", age: "1h 6m", state: "dispatched", order: "WO-198", type: "review", conf: 1, size: "M", risk: "med", line: "PR review" },
  { id: "req-s-7781", src: "Sentry", srcIco: "▲", ref: "calendar · 214 events / 1h", title: "TypeError: cannot read 'tz' of undefined", who: "12 users", age: "2m", state: "triaging", order: "WO-215", type: "incident", conf: 0.71, size: "?", risk: "?", line: "Incident" },
  { id: "req-3418", src: "GitHub issue", srcIco: "◉", ref: "agora#3418", title: "Dark-mode toggle does nothing on Safari 19", who: "@pgarcia", age: "6m", state: "triaging", order: "WO-216", type: "bug", conf: 0.88, size: "S", risk: "low", line: "Bug fix" },
  { id: "req-3419", src: "GitHub issue", srcIco: "◉", ref: "agora#3419", title: "dark mode broken in safari??", who: "@anon42", age: "4m", state: "duplicate", order: "WO-216", type: "bug", conf: 0.91, size: "S", risk: "low", line: "Bug fix", dupOf: "agora#3418" },
  { id: "req-slack-1", src: "Slack", srcIco: "#", ref: "#ledger · @dan", title: "can we get a CSV export for the accountants by friday?", who: "@dan", age: "39m", state: "dispatched", order: "WO-213", type: "feat", conf: 0.82, size: "M", risk: "low", line: "Feature (spec-first)" },
  { id: "req-ci-77", src: "CI failure", srcIco: "✕", ref: "ledger · main · run 4471", title: "main is red: `test_rollover_february` failing since 09:12", who: "GitHub Actions", age: "3m", state: "held", type: "bug", conf: 0.52, size: "?", risk: "med", line: "?", hold: "Low confidence: may be caused by WO-195 in the merge queue. Holding for the integrator's bisect." },
  { id: "req-3420", src: "GitHub issue", srcIco: "◉", ref: "agora#3420", title: "Please rewrite the whole app in Svelte", who: "@someone", age: "15m", state: "declined", type: "feat", conf: 0.9, size: "XL", risk: "high", line: "—", hold: "Declined by triage: out of scope per product charter §2. Reply drafted — needs your OK to post." },
  { id: "req-cron-1", src: "Schedule", srcIco: "⟳", ref: "weekly · Mon 06:00", title: "Patch-level dependency bumps", who: "automation", age: "2h", state: "dispatched", order: "WO-201", type: "dep", conf: 1, size: "S", risk: "low", line: "Dependency bump" },
];

const LINES = {
  bug: {
    name: "Bug fix", types: ["bug"], autonomy: 3, throughput: "34 / wk", yield: 0.82, escapes: 1, cost: "$1.10",
    stations: [
      { n: "Triage", d: "Classify, dedupe, size. Reproduce if cheap.", k: "haiku-5.5 · read-only", auto: true },
      { n: "Reproduce", d: "Write a failing test first. No repro → back to you.", k: "sonnet-5.5 · propose", auto: true },
      { n: "Build", d: "Fix until the repro passes. Own worktree.", k: "sonnet-5.5 · full · shared net", auto: true },
      { n: "Verify", d: "CI · related suites · browser check · 2 holdout scenarios", k: "max 2 repair loops" , auto: true},
      { n: "QC", d: "Sample 1 in 5 when LOW risk & all green. Always if MED+.", k: "policy gate", gate: true },
      { n: "Ship", d: "Open PR, auto-merge via queue", k: "integrator" , auto: true},
      { n: "Watch", d: "24h: issue reopened? error rate? revert?", k: "watcher", auto: true },
    ],
  },
  feature: {
    name: "Feature (spec-first)", types: ["feat"], autonomy: 1, throughput: "6 / wk", yield: 0.64, escapes: 0, cost: "$7.80",
    stations: [
      { n: "Triage", d: "Route, size, find related work", k: "haiku-5.5", auto: true },
      { n: "Spec", d: "Requirements, acceptance criteria, non-goals, task split", k: "opus-5.5 · propose" },
      { n: "Spec gate", d: "You approve, or annotate and send back", k: "human", gate: true },
      { n: "Build ×N", d: "One builder per task, parallel worktrees", k: "sonnet-5.5 · full", auto: true },
      { n: "Integrate", d: "Merge task branches, resolve conflicts, re-run", k: "integrator", auto: true },
      { n: "Verify", d: "CI · browser tour · holdouts · judge vs spec", k: "max 3 repair loops", auto: true },
      { n: "QC", d: "Always", k: "human", gate: true },
      { n: "Ship", d: "PR + merge queue", k: "integrator", auto: true },
      { n: "Watch", d: "7 days of usage/errors", k: "watcher", auto: true },
    ],
  },
  review: {
    name: "PR review", types: ["review"], autonomy: 2, throughput: "11 / wk", yield: 0.9, escapes: 0, cost: "$1.30",
    stations: [
      { n: "Intake", d: "Review requested from you on GitHub", k: "gh", auto: true },
      { n: "Check out", d: "PR head in an isolated worktree. gh logged out, push refused.", k: "sealed by default", auto: true },
      { n: "Review", d: "Read discussion, run it, browser-test it, draft findings", k: "astra-6.3 · review remit", auto: true },
      { n: "QC", d: "Tick, edit, choose Comment / Approve / Request changes", k: "human", gate: true },
      { n: "Post", d: "File one review through your gh", k: "on your press", gate: true },
    ],
  },
  fixpr: {
    name: "Fix PR findings", types: ["review"], autonomy: 1, throughput: "4 / wk", yield: 0.75, escapes: 0, cost: "$2.40",
    stations: [
      { n: "Inherit", d: "Carries the review's logbook", k: "from PR review", auto: true },
      { n: "Plan", d: "Propose the fix", k: "propose", auto: true },
      { n: "Plan gate", d: "You approve", k: "human", gate: true },
      { n: "Build", d: "On the PR's own branch", k: "full", auto: true },
      { n: "Verify", d: "CI + the review's own repro", k: "", auto: true },
      { n: "QC", d: "Always", k: "human", gate: true },
      { n: "Push", d: "One commit, replayed on tip, never forced", k: "push_fix", auto: true },
    ],
  },
  deps: {
    name: "Dependency bump", types: ["dep"], autonomy: 4, throughput: "22 / wk", yield: 0.95, escapes: 0, cost: "$0.30",
    stations: [
      { n: "Schedule", d: "Weekly patch · monthly minor · CVE immediately", k: "cron + Dependabot", auto: true },
      { n: "Bump", d: "Lockfile + changelog read for breaking notes", k: "haiku-5.5", auto: true },
      { n: "Verify", d: "Full CI", k: "max 1 repair", auto: true },
      { n: "QC", d: "Batch approve. Majors always stop.", k: "policy gate", gate: true },
      { n: "Ship", d: "Auto-merge", k: "", auto: true },
    ],
  },
  incident: {
    name: "Incident", types: ["incident"], autonomy: 2, throughput: "5 / wk", yield: 0.8, escapes: 1, cost: "$1.90",
    stations: [
      { n: "Triage", d: "Cluster events, find first-bad deploy, blast radius", k: "haiku-5.5 + Sentry", auto: true },
      { n: "Mitigate?", d: "Suggest revert/flag-off if a deploy is to blame", k: "human", gate: true },
      { n: "Build", d: "Root-cause fix + regression test", k: "sonnet-5.5", auto: true },
      { n: "Verify", d: "CI · replay the failing events", k: "", auto: true },
      { n: "QC", d: "Always", k: "human", gate: true },
      { n: "Ship", d: "Fast lane in merge queue", k: "", auto: true },
      { n: "Watch", d: "Error rate back to baseline?", k: "watcher", auto: true },
    ],
  },
  chore: {
    name: "Migration / chore", types: ["chore"], autonomy: 2, throughput: "9 / wk", yield: 0.58, escapes: 2, cost: "$3.90",
    stations: [
      { n: "Triage", d: "", k: "", auto: true },
      { n: "Sample", d: "Try on 3 files, you look, tune the recipe", k: "Airbnb-style sample → tune → sweep", gate: true },
      { n: "Sweep", d: "Fan out per file / module", k: "builder ×N", auto: true },
      { n: "Verify", d: "CI per shard", k: "", auto: true },
      { n: "QC", d: "Always", k: "human", gate: true },
      { n: "Ship", d: "", k: "", auto: true },
    ],
  },
};

const AUTONOMY = ["Suggest", "Propose", "Build to review", "Ship w/ sampling", "Lights-out"];

function order(id) {
  return ORDERS.find((o) => o.id === id);
}
