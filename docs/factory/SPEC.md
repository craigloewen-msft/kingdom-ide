# The software factory: product and implementation spec

> **Status:** proposal for review. Nothing here is built yet.
> **Mocks:** [`mocks/index.html`](mocks/index.html). Open it in a browser and
> take the five guided tours.
> **Research it rests on:** [`research.md`](research.md), cited below as §n.
> **Name:** "Factory" is a working name. Avoid "Foundry", which is already
> taken by a Microsoft product.
>
> **Superseded (WO-126):** autonomy levels (L0–L4), promotion, demotion after an
> escape, risk-based gating and the audit sample are removed. A line's QC
> stages alone decide which reviews an item goes through: each gate is
> `always` or `never`. Read every mention of autonomy below as history.

## 1. The pivot in one paragraph

Kingdom IDE was a command surface for watching many agents work on one machine.
The factory keeps the useful parts: worktree-isolated runs, permissions, the
review flow, isolation tiers, shared services and port arbitration. It drops the
map, the file tree and the kingdom metaphor. It also changes the unit of
attention. The user no longer starts conversations. **Requests come in from
everywhere, get triaged onto a production line, flow through stations staffed
by agents, and stop only where the line's policy says a human must judge.** The
user's job is quality control and running the plant: clear stops, judge output,
tune the lines, and grant each line more autonomy once it has earned it.

### The guiding test, rewritten

> Does this let one person ship more *verified* work per hour of their
> attention, without losing the ability to say why any unit shipped?

Each part of that test rules out something:

- **"Verified"** means merged is not done. The Watch station confirms the
  outcome. Escapes count against the line. (§4, Uber, StrongDM.)
- **"Hour of their attention"** means the user's judgement is spent only where
  it's needed. Whether an item needs review is decided by quality and risk
  (line autonomy, risk class, check results, sampling), never by how much
  review time is left. (§5, Lean jidoka: build quality in so inspection is the
  exception.)
- **"Why any unit shipped"** means every unit carries a traveler: who touched
  it, at which station, with what evidence, at what cost. (§6, the evidence-first
  review pattern from Devin, Copilot "My Work" and Factory.ai.)

## 2. What the research says to copy

These are the [best practices](research.md#best-practices-for-a-small-team-command-center),
condensed into design commitments:

| # | Commitment | Seen at (§) | Where it lives in the mocks |
|---|---|---|---|
| 1 | One intake queue for every source, with automatic triage that shows its reasoning | Coinbase Pain2PR, Sentry Seer, Copilot (§1) | Intake |
| 2 | Work is routed to a **line**, a versioned recipe of stations, models and gates | Stripe Minions blueprints, Gas Town convoys, Spec Kit (§1–2) | Lines |
| 3 | Spec-first for anything bigger than S, with a human gate on the spec, not the code | Kiro, Spec Kit, BMAD, Amazon (§1–2) | Order: spec gate |
| 4 | Bounded repair loops (default 2), then stop and say why | Stripe (§2) | Andon: "repair loop exhausted" |
| 5 | Verification the builder can't game: sealed holdout scenarios, a judge from another model family, a guard against weakened tests | StrongDM, Ramp, Anthropic (§1, §5) | Order: verify card |
| 6 | Evidence-first QC packets ranked by risk, with batch accept for low risk | Devin, Copilot, Factory.ai (§6) | Quality control |
| 7 | Autonomy is per line and earned from a track record, demoted automatically after an escape | Shopify River, Airbnb, StrongDM (§3) | Lines → autonomy |
| 8 | Anything shared is leased, so a collision is a queue rather than a mystery | Gas Town Refinery, Uber (§1, §5) | Plant |
| 9 | Andon: any agent, check or budget can stop the line, and a stop arrives with a diagnosis and one-click fixes | Toyota/TPS (§5) | Andon |
| 10 | Scorecard by line: flow, yield, escapes, and cost per *verified* outcome | DORA, Uber, Lean SPC (§4–5) | Metrics |
| 12 | Untrusted input (issue bodies, Slack, PR text) never edits standards or widens a remit | Prompt-injection guidance (§5) | Guard rails |

## 3. Vocabulary

AGENTS.md's rule still holds: **the metaphor belongs in the UI, standard names
in the code.** The metaphor itself changes from kingdom to factory.

| Shown as (UI, CSS) | Called in code | Notes |
|---|---|---|
| request | `Request` | A raw signal from a source, before triage |
| source | `Source` | GitHub issues, PR review requests, Sentry, CI, Slack, schedules, email, manual |
| work order, unit | `WorkItem` | The thing that flows. Id `WO-212` |
| line | `Pipeline` | Recipe: ordered stages, policy, budgets, autonomy |
| station | `Stage` | One step on a pipeline: triage, spec, build, review, QC, ship, watch |
| gate | `Gate` | A stage that waits for a human verdict |
| run | `Run` | One agent executing one stage for one item (today's `Plan` turn loop) |
| traveler | `Trail` | Append-only history of a work item: stages, runs, verdicts, cost |
| evidence packet | `EvidencePacket` | What QC sees: intent vs. result, checks, screenshots, diff summary |
| andon, a stop | `Stop`, `StopKind` | Anything that halts an item and needs a human |
| autonomy level L0–L4 | `Autonomy` | Per pipeline |
| plant | `Plant` | Machines, slots, services |
| lease | `Lease` | Exclusive or shared claim on a port, service, cache, path or browser seat |
| shared service | `SharedService` | Today's "well", unchanged underneath |
| standard | `Standard` | AGENTS.md, skills, charter, holdouts, line recipes |
| holdout scenario | `Scenario { sealed: true }` | Acceptance test hidden from builders |
| ledger | `Ledger`, `Outcome` | Shipped items and whether their outcome held |
| escape | `Outcome::Escaped` | A shipped item later traced to a regression |

The **roles** an agent plays are ordinary code names: `Role::{Triager, Planner,
Builder, Tester, Reviewer, Integrator, Watcher, Retro}`.

## 4. The flow

```
 Sources ─► Intake ─► Triage ─┬─► Line: Bug fix ───────► Reproduce ► Build ► [QC] ► Ship ► Watch
                              ├─► Line: Feature ─► Spec ► [Spec gate] ► Build×N ► Integrate ► [QC] ► Ship ► Watch
                              ├─► Line: PR review ─► Check out ► Review ► [QC] ─┬─► Post comments
                              │                                                 └─► Fix ► Build ► Push to the PR
                              ├─► Line: Dependency bump ─► Bump ► [QC?] ► Ship
                              ├─► Line: Incident ─► Mitigate? ► Build ► [QC] ► Ship ► Watch
                              ├─► Line: Migration/chore ─► Sample ► Sweep ► [QC] ► Ship
                              └─► needs you / duplicate / declined
            [ ] = gate.  Whether a gate stops a given item depends on the line's autonomy and the item's risk.
```

### 4.1 Intake and sources

Each `Source` has a **default line**, a **trust level** (trusted / untrusted)
and a **filter** (labels, repos, error-rate threshold, branch). Intake turns
every signal into a `Request` and keeps the raw payload.

| Source | First version | Trust | Default line |
|---|---|---|---|
| Manual "+ Work order" | P1 | trusted | chosen by triage |
| GitHub issues (label filter) | P2 | untrusted body, trusted metadata | Bug / Feature |
| PR review requested from you | P2 | untrusted | PR review (today's flow) |
| CI failure on main | P5 | trusted | Bug fix, held for the integrator's bisect |
| Sentry new issue ≥ N events/h | P5 | trusted | Incident |
| Slack channel or mention | P5 | untrusted; the user confirms dispatch | triage decides |
| Schedule (cron) | P5 | trusted | Dependency / chore |

"Untrusted" decides what an agent may *do* because of that text. It can never
widen a remit, touch standards or skip a gate. It does not decide whether the
item gets worked.

### 4.2 Triage

A cheap, fast model classifies each request. It produces a `TriageReport`:
kind, size (S/M/L/XL), risk (LOW/MED/HIGH, see §5.2), confidence, duplicates
(open and recently closed), a repro attempt for bugs (browser, when cheap), a
priority, and the line it chose. The report is always shown (Intake → detail
panel).

It **auto-dispatches** only when *all* of the following hold:
confidence ≥ 0.85, size ≤ M, risk ≤ the line's auto-dispatch ceiling, the
and the source is trusted or the user has confirmed it. The size of the QC
queue never holds work back (§6).
Otherwise the request waits in **Needs you** with a drafted action: dispatch,
merge as a duplicate, decline with a drafted reply, or ask the reporter. When
triage declines a request, citing the project charter, it drafts a reply but
never posts it unasked.

### 4.3 Lines

A line is a TOML file. Lines are versioned in git like any other standard.

```toml
# <project>/.factory/lines/bug.toml (or ~/.factory/lines/ for every project)
name = "Bug fix"
accepts = ["bug"]
autonomy = 3                 # Ship with sampling (see §5)
isolation = "isolated"       # Shared | Isolated | Sealed: today's Isolation
budget = { usd = 4.00, wall_minutes = 90 }
repair_loops = 2

[[stage]]
kind = "triage"
[[stage]]
kind = "reproduce"            # must produce a failing test or browser repro first
model = "sonnet-5.5"
permissions = "full"
[[stage]]
kind = "build"
model = "sonnet-5.5"
permissions = "full"
[[stage]]
kind = "qc"
gate = "policy"               # always | policy | never
[[stage]]
kind = "ship"
via = "pr+merge_queue"
[[stage]]
kind = "watch"
window = "48h"
signals = ["issue_reopened", "sentry_rate", "revert"]
```

The mocks show seven starter lines (`mocks/assets/data.js` → `LINES`). Two of
them are today's flows: **PR review** is `begin_review` → findings →
`post_review`, and **Fix PR findings** is `begin_fix` → `push_fix`.

### 4.4 Stations

Every line walks the same seven stations, left to right (`flow::Station`); a
line may skip one. The floor shows a column for each, and the lines screen
lays each line along them with a model picker on every agent station.

| # | Station | Stages | Default model |
|---|---|---|---|
| 1 | Triage | Triage | the cheapest on offer (Haiku-class): it only classifies |
| 2 | Design | Spec | the strongest (Opus first) |
| 3 | Design QC | the QC gate before Build | the user: approve, or send back with notes |
| 4 | Build | Reproduce, Build, Integrate | a mid-tier model (Sonnet-class) |
| 5 | Agent review | Review -- Feature change only | the strongest; findings beyond nits go back to Build |
| 6 | Ship QC | the QC gate after Build | the user: approve or reject shipping |
| 7 | Ship | Ship, Watch | -- |

A model named on a line's stage overrides the default
(`llm::catalogue::stage_model_id`). A run on the offline mock stays on it.

| Stage | Role | Default remit | Done when | Stops when |
|---|---|---|---|---|
| Triage | Triager | ReadOnly (+Browse for repro) | `TriageReport` filed | Low confidence, untrusted and unconfirmed |
| Reproduce | Tester | Full | A failing test or recorded browser repro exists | Can't reproduce (asks the user or the reporter) |
| Spec | Planner | Propose | Spec with acceptance criteria, non-goals, task split, file ownership | Ambiguity (asks) |
| Spec gate | the user | none | Approved; margin notes send it back | n/a |
| Build | Builder (×N in parallel for split tasks) | Full | It has run the tests and they pass; the guards find no weakened test | Budget, loop detected, lease timeout, test weakened |
| Integrate | Integrator | Full | Task branches merged, conflicts resolved, re-run green | Conflict it can't resolve |
| QC | the user | none | Accept / rework (with note) / split / scrap | n/a |
| Ship | Integrator | git push / PR only | Rebased and merged via the merge queue; runs no tests | Conflict (back to Build), refused merge |
| Watch | Watcher | ReadOnly | Window closes with no regression signal | Signal fires, then **escape** |

Review findings or a merge conflict at Ship go back to Build with the failure attached,
at most `repair_loops` times. After that the item **stops** (§7). It never
retries silently.

## 5. Gates, risk and autonomy

### 5.1 Autonomy levels (per line)

| Level | Name | What happens at QC |
|---|---|---|
| L0 | Suggest | Agents propose only. Nothing is built without a gate at every stage |
| L1 | Propose | Spec gate plus QC on every item |
| L2 | Build to review | No spec gate for S/M; QC on every item |
| L3 | Ship with sampling | LOW-risk and all-green items ship unseen except a sample (default 1 in 5); MED and HIGH always stop |
| L4 | Lights-out | Ships unless a check or a risk rule stops it; audit by ledger and random spot checks |

**Promotion is earned, not set.** Once a line meets its bar the lines
screen offers **Raise**, and the server refuses a raise the record has not earned. Default bar: ≥ 30
items at the current level, ≥ 90% accepted at QC without rework, 0 escapes in
14 days. The user presses it. **Demotion is automatic**: one escape drops the
line a level.

### 5.2 Risk

Risk is computed, never guessed by the builder:

- **HIGH**: touches paths the charter marks sensitive (auth, payments, data
  migrations, infra, secrets); deletes or weakens tests; the item is XL; or the
  source is untrusted and the work goes beyond a repro.
- **MED**: size L; touches public API or schema; new dependency; judge score
  below 0.9.
- **LOW**: everything else, with every check green.

HIGH always stops at QC, whatever the autonomy level.

### 5.3 The QC packet

QC is **evidence first and diff last** (mock: Quality control). A packet shows:

1. **Asked for vs. delivered**, one sentence each.
2. Checks: repro red→green, CI, browser tour, holdouts n/m, judge score. Each
   has its artefact (log, screenshot, recording).
3. A screenshot or recording of the changed behaviour where there is UI.
4. Diff summary (files, +/−), with the full diff one click away.
5. Why it's here (sampled, the line always stops, risk rule …) with a link to
   change that policy.
6. Actions: **Accept & ship** (A), **Rework** with a note (R), **Split** (S),
   **Scrap** with a reason (X).

The inbox is ranked by risk, then age. Low-risk all-green items can be
batch-accepted. Every verdict is recorded and feeds yield.

## 6. Flow control: WIP, dispatch and what needs review

- Every station has a **WIP limit**. A full station leaves upstream work queued
  rather than spinning up more agents.
- **Review is decided by need, not by time.** An item goes to QC only when it
  needs a human: its line's autonomy requires it, its risk class is HIGH, a
  check is uncertain (judge below threshold, flaky retry, guard warning), or it
  was picked by the line's audit sample. Every packet says *why* it needs you.
  Dispatch is never throttled by the size of the QC queue or by how long
  reviews take; quality decides, not the user's calendar.
- **Cost budgets** apply per item, per line per day, and across the whole
  factory per day. Crossing one is a stop, never a silent kill.
- The **Intake on/off** switch in the top bar pauses all dispatch, a single
  big red button.

## 7. Andon: stops

Anything can pull the cord: an agent (`ask_user_question`), a check, the plant,
a budget or a watchdog. A `Stop` carries what happened, where, the agent's
diagnosis, and **one-click remedies** specific to its kind:

| `StopKind` | Typical remedies |
|---|---|
| `Question` | Planner's suggestion · option A/B · answer in words |
| `RepairLoopExhausted` | Quarantine flaky test + continue · spawn an order to fix the test · send back to Build |
| `BudgetExceeded` | Raise once · raise for the line · scrap |
| `ResourceCollision` | Give it a network of its own · queue behind the holder · stop the holder |
| `TestWeakened` | Reject change · allow with justification |
| `LoopDetected` / `Stale` | Nudge with a note · take over · scrap |
| `Conflict` | Let the integrator retry · take over |
| `MainRed` | Holds every Ship on the project until green; the integrator bisects |

## 8. Verification

The heart of "lights-out" is that the builder cannot grade its own homework.

1. **Repro first.** Bug lines must produce a failing test or a recorded browser
   repro before Build starts (the `browser_test` tool already does this kind
   of check).
2. **CI** in the item's worktree, under its isolation tier.
3. **Browser tour.** A Browse-remit tester walks the acceptance criteria in a
   real browser and records screenshots (today's `browser_*` tools and the
   screencast).
4. **Holdout scenarios.** Acceptance scenarios stored in the user's profile
   (`~/.factory/projects/<key>/scenarios/`), never in the repo, and marked
   `sealed`. They are **never placed in a builder's context**: builders on a
   line with holdouts run on the `Sealed` tier so they can't read that path,
   and the scenarios are run by a separate verifier run, not a subagent of the
   builder. Only pass/fail and failure text flow back. Escapes become new
   holdouts (mock K-4). This follows StrongDM (§1).
5. **Judge.** A model from a *different family* than the builder scores the
   result against the spec and the acceptance criteria, and explains the score.
6. **Poka-yoke guards**, deterministic checks that stop the item: deleted or
   skipped tests, weakened assertions, coverage drop on touched files, edits
   outside the declared file ownership, new dependencies on a "no new deps"
   line.

## 9. Ship and watch

- **Ship** enters a per-project **merge queue** (a lease, §10). Items are
  serialised, rebased onto the landing base and **re-verified there** before
  landing, Refinery-style (§1, Gas Town). What lands is always what was
  checked. Locally this is rebase → re-check → fast-forward; with PR transport
  it's a PR through the same queue.
- **Watch** stays open for the line's window. Signals are: issue reopened,
  error rate on touched endpoints (Sentry), a revert, or the reporter saying
  "still broken". A fired signal marks the item an **escape**, demotes the line
  (§5.1).
- The **ledger** lists everything that left the factory, how it shipped, who
  saw it at QC, what it cost and whether its outcome held.

## 10. Plant: machines, isolation and leases

This is where the existing code is strongest, and it mostly needs re-framing.

- **Machines.** One local machine at first. A remote machine over ssh comes
  later (P5+), which is why `Plant` is a list from day one. Each machine has
  agent slots (concurrency) and resource meters.
- **Isolation tiers** stay as they are, `Isolation::{Shared, Isolated,
  Sealed}`, but become **per line policy** rather than a per-plan toggle.
  Untrusted-source lines default to `Sealed`.
- **Leases** generalise today's port-collision detection into a single
  arbiter:

| Resource | Mode | Example |
|---|---|---|
| `tcp:<port>` (host net) | exclusive | dev server on 3000 |
| shared service (Docker) | shared, per-item db/schema name | `agora-db` |
| build cache / target dir | exclusive writer, shared readers | `target/` |
| browser seat | counted (N per machine), CPU-pinned | Chromium ×4 |
| merge queue | serialised per project | `merge queue: ledger-api` |
| path ownership | exclusive, declared by the planner | `src/settings/**` |

  A run that can't get a lease **queues** with a visible "blocked behind WO-x".
  A lease held past its timeout becomes a `ResourceCollision` stop with
  remedies. Path ownership is what lets parallel builders in one feature avoid
  stepping on each other.
- **Shared services** (today's wells) are unchanged: `services.toml` in the
  project or the profile, started on first need and stopped after the last.
  **Digital twins** (a stub of Stripe, GitHub and so on, per StrongDM) are just
  services with a `twin = true` flag that lines can require during Build.

## 11. Metrics

Shown per line, per project and per model (mock: Metrics):

- **Flow**: shipped, lead time p50/p90, WIP, the value stream (where time goes,
  including *waiting on the user*).
- **Quality**: first-pass yield (accepted at QC without rework), rework rate,
  escapes, verified outcomes. Yield is drawn as an **SPC control chart** with
  limits from the previous 60 days. A run outside the limits is flagged with
  the likely cause (model switch, standards change).
- **Cost**: cost per *verified outcome* (models + CI + machine), not per PR.
- **The user's time**: minutes of QC per shipped item.
- **Models**: pass@QC and $/item by role and model, plus a reviewer model's
  precision/recall against the user's verdicts. "Dry-run on N past orders"
  replays history on the proving ground (today's realms and mock LLM) to A/B a
  model or a standards change before it goes live.

## 12. Standards

- **Standards** are files: the project charter (scope, non-goals, sensitive
  paths), AGENTS.md, skills and line recipes. They change only through the
  user's own commit or an edit on the lines screen.
- A standards-and-kaizen screen with a retro agent filing proposals was built
  in M4.9 and removed: the lines screen is where the user steers a line.

## 13. Data model and storage

```rust
// kingdom-core (to be renamed factory-core): no I/O, compiles to wasm
struct WorkItem  { id, project, request: RequestId, pipeline: PipelineId,
                   kind, size, risk, priority, stage: StageId, state: ItemState,
                   trail: Vec<TrailEntry>, cost: Cost, worktree: Option<Worktree> }
enum  ItemState  { Queued, Running(RunId), Waiting(Gate), Stopped(StopId), Shipped, Watching, Done(Outcome), Scrapped(Reason) }
struct Pipeline  { id, name, accepts, stages: Vec<Stage>, autonomy: Autonomy, isolation: Isolation, budget, repair_loops, wip }
struct Stage     { kind: StageKind, role: Role, model, permissions: Permissions, gate: GatePolicy, checks: Vec<Check> }
struct Run       { id, item, stage, role, model, started, ended, cost, conversation: Conversation }  // today's Plan loop
struct Stop      { id, item, kind: StopKind, diagnosis, remedies: Vec<Remedy>, raised_by }
struct Lease     { resource: ResourceKey, holder: WorkItemId, mode, since, queue: Vec<WorkItemId> }
struct EvidencePacket { asked, delivered, checks: Vec<CheckResult>, media, diff_summary, why_here }
enum  Outcome    { Verified, Escaped { evidence }, Unknown }
```

The state machine is pure and lives in core, so every transition can be tested
without I/O: `fn advance(item, event, &Pipeline, &Policy) -> Transition`.

```
~/.factory/                     (renamed from ~/.kingdom/; KINGDOM_HOME → FACTORY_HOME)
  settings.json                 daily $ cap, default models
  services.toml                 the user's own shared services
  lines/*.toml                  the user's own lines (apply to every project)
  sources.toml                  connected sources + trust + filters
  projects/<key>/
    items/<WO-id>.json          one document per work item (trail + effect outbox)
    events.jsonl                append-only transitions (feeds metrics)
    evidence/<WO-id>/           check logs, screenshots, diffs; outlives the worktree
    scenarios/                  sealed holdouts, never in the repo
    requests/<id>.json          raw request payloads
    ledger.jsonl                append-only shipped/outcome log
    metrics/                    daily rollups
  realms/<name>/                proving grounds (unchanged)
<project>/.factory/
  charter.md  lines/*.toml  services.toml
```

Per AGENTS.md, projects are still rescanned rather than stored, and anything
that owns a worktree is persisted.

## 14. What happens to today's code

| Today | Becomes | Action |
|---|---|---|
| `Plan`, turn loop (`turn.rs`, `turns.rs`), conversation | `Run`: one agent, one stage | **Keep.** Rename and drive it from the pipeline engine |
| `Permissions::{ReadOnly, Browse, Propose, Review, Full}` | A stage's remit | **Keep** as is |
| `propose_plan` + margin notes (`proposal/`, `review_notes.rs`) | The spec gate | **Keep** and re-skin |
| `begin_review`, `submit_review`, `post_review`, `github.rs` | The PR review line | **Keep**, now fed by intake |
| `begin_fix`, `push_fix` | The fix branch out of PR review's QC | **Keep** |
| `spawn_agents` | Build ×N fan-out | **Keep** |
| `browser_*`, `browser_test`, `kingdom-browser`, screencast | Reproduce, browser tour, QC media | **Keep** |
| `Isolation`, `namespaces/` | Per-line isolation policy | **Keep** |
| Wells, `services/`, `ServiceSpec` | Plant → shared services, digital twins | **Keep** and re-skin |
| Port detection (`ports_badge.rs`) | Lease arbiter | **Generalise** |
| `ask_user_question` | `Stop::Question` | **Keep** and route to andon |
| `events.rs` bus | Floor live log, andon, metrics feed | **Keep** |
| `terminal.rs`, `terminal_view.rs` | "Terminal" / "Take over" on an order | **Demote** to a drawer |
| `store.rs`, `profile.rs` | Work-item store | **Rework** the schema (§13) |
| Realms, `kingdom-seed`, mock LLM | Proving ground for dry-runs and A/B | **Keep** |
| `kingdom-citymap` (Bevy map), `citymap.rs` | none | **Remove** |
| `file_tree.rs`, `source_view.rs`, `highlight.rs`, `scan.rs` file views | none (diff summary + full diff only) | **Remove** (keep the scan for project detection) |
| City rail, sidebar, prompt bar as the home screen | Floor, Intake, the "+ Work order" composer | **Replace** |
| Kingdom / city / king vocabulary | Factory vocabulary (§3) | **Rename** in UI. Code names were already standard |

## 15. Screens

| Screen | Answers | Mock |
|---|---|---|
| Floor | What is every unit doing, where is it stuck, are we within WIP and budget? | `floor.html` |
| Intake | What came in, how did triage read it, what needs me? | `intake.html`, `?new=1` |
| Work order (traveler) | Everything about one unit | `order.html?id=WO-212` (bug), `WO-207` (spec gate), `WO-198` (PR review) |
| Quality control | What must I judge, riskiest first? | `qc.html` |
| Andon | What stopped, why, and what's the one-click fix? | `andon.html` |
| Lines | How is each kind of work made, and how much autonomy has it earned? | `lines.html` |
| Plant & resources | Machines, slots, leases, services, isolation | `plant.html` |
| Metrics | Is the factory getting better, and at what cost? | `metrics.html` |
| Shipped ledger | What left, and did it hold? | `ledger.html` |

## 16. Build plan

Each phase ships something usable and keeps `cargo test-all` green. The
step-by-step breakdown is in [`DEV-PLAN.md`](DEV-PLAN.md).

| Phase | Delivers | Proves |
|---|---|---|
| **P0: strip and rename** | Remove citymap, file tree and source view; app shell with the new nav; `~/.factory` with a migration from `~/.kingdom`; UI vocabulary | Nothing lost that the factory needs |
| **P1: one line, manual intake** | `WorkItem`, `Pipeline` and the pure state machine in core; the Bug fix line from TOML; "+ Work order"; the Floor; runs reuse the plan loop; a traveler page; QC with accept/rework/scrap | The loop end to end on one machine |
| **P2: real intake** | GitHub issues and PR review requests as sources; triage agent and report; PR review and Fix-findings lines on the new engine; QC inbox ranking and batch accept | Work arrives without the user typing |
| **P3: trustworthy verify** | Repro-first, holdout scenarios (sealed), cross-family judge, poka-yoke guards; andon with stops and remedies; lease arbiter (ports, caches, merge queue, paths) | Output can be trusted unseen |
| **P4: earned autonomy** | Metrics and SPC; autonomy levels, sampling and auto-demotion; review-need routing; ledger and Watch; and Raise on the lines screen | The factory improves and runs itself where safe |
| **P5: more sources, more plant** | Sentry, CI, Slack and schedule sources; Feature (Build ×N + Integrate), Incident, Deps and Chore lines; remote machine; digital twins | Scale |

## 17. Open questions for you

1. **Name.** Keep "Factory" as the product name, or something else? The crate
   rename (`kingdom-*` → `factory-*`) is part of P0 either way.
2. **First sources.** Is GitHub issues + PR review requests (P2) the right
   first pair, or does Sentry or CI matter more to you?
3. **Default autonomy.** Should new lines start at L1 (Propose) or L2 (Build to
   review)? The mocks assume Bug fix and Deps have already earned L3.
4. ~~Review budget~~ — decided: there is none. Review is routed by need
   (risk, autonomy, check confidence, sampling), never by time.
5. **Multiple machines.** Is a second machine (devbox over ssh) real for you
   soon, or can the plant stay single-machine until after P5?
6. **Where the user steers mid-run.** The mocks offer Terminal / Browser / Take
   over on every order. Is taking over a run something you want, or should
   rework notes be the only steering?
