# Development plan: Kingdom IDE → software factory

> Companion to [`SPEC.md`](SPEC.md) (what we're building) and the
> [mocks](mocks/index.html) (what it looks like). This document covers **the
> order we build it in**. Milestones M0–M5 match SPEC §16's phases P0–P5.

## 0. Ground rules for every step

- **One step ≈ one PR.** Each step leaves `main` working, and the app boots and
  does at least what it did before.
- **Done means:** `cargo test-all`, `cargo fmt --all`, clippy and the wasm check
  all pass (AGENTS.md §4). Docs that the step changes are updated in the same
  PR. A test covers every new state transition.
- **Pure logic goes in core.** The state machine, policy decisions (dispatch,
  gates, risk, sampling, autonomy) and line parsing live in `kingdom-core` as
  pure functions, so they're tested without I/O and stay wasm-safe. `kingdom-app`
  only does I/O and wiring.
- **The model is scripted in tests.** Every end-to-end test runs on the mock
  model (`llm/mock.rs`, pinned with `[[scenario:NAME]]`) and a fake `gh`
  (`KINGDOM_GH`). No test needs a network, a credential or Docker.
- **Rehearse on a realm.** Each milestone adds to a `factory-demo` fixture in
  `mockdata/fixtures.rs` (projects, issues, a fake `gh`) so every milestone can
  be demoed with `KINGDOM_REALM=factory-demo cargo leptos watch`.
- **Naming** follows SPEC §3: factory words in the UI and CSS, standard names
  (`WorkItem`, `Pipeline`, `Stage`, `Stop`, `Lease`…) in code.

## 1. Decisions taken so the plan can start (change any of them)

| Open question (SPEC §17) | Assumed for now | Cost of changing later |
|---|---|---|
| Product name | "Factory" in the UI. Crate and env-var rename (`kingdom-*` → `factory-*`) is **one mechanical step (M0.7) done once you confirm the name** | Low. Isolated to one PR |
| First sources | Manual + GitHub issues + PR review requests (M2) | Low. Sources are a trait |
| Default autonomy | Bug fix and PR review start at **L2**, Feature at **L1**. Higher levels only by approved promotion | Config only |
| What needs review | Decided by quality and risk only: line autonomy, risk class, check confidence, audit sampling. **No review-time budget** and no throttling by QC queue size. Every QC packet states why it needs you | Settled |
| Machines | One local machine until after M5. `Plant` is still a list | Medium (M5.9) |
| Taking over a run | Keep Terminal + the existing conversation (you can `say` into a run). No separate "take over" mode | Low |
| Shipping | **M1–M4 merge locally** (today's `finish_plan` → `worktree::merge`). PR + merge queue arrives in M5.5. Ship is serialised and re-verified on the landing base from M1.9 | Medium |
| Projects | Keep "open a dev folder, projects are scanned". Add a **project filter** on every screen (M0.6) | n/a |

## 2. Architecture decisions

1. **A work item drives plans; it doesn't replace them.** `WorkItem` is new and
   owns the item's lifecycle. Each stage that needs an agent runs as an
   existing `Plan` (worktree, transcript, permissions, `turn::converse`,
   subagents, isolation, services). The item keeps `runs: Vec<PlanId>`. The
   **primary run owns the worktree** and every later build stage works in it.
   This reuses ~30k lines of working, tested code instead of rewriting the
   agent loop. Two limits of today's code shape this:
   - A plan opened by `begin_plan` starts under `Propose`, and its
     conversation offers its own approve/finish buttons. Factory runs are
     therefore **managed plans**: opened with the stage's permissions,
     marked `managed_by: WorkItemId`, and every lifecycle server fn
     (`approve_plan`, `finish_plan`, `set_aside_plan`) refuses a managed plan
     unless the engine calls it. You still watch it and can `say` into it.
   - Subagents (`spawn_agents`) are always `Browse`, share the parent's
     checkout and inherit its namespaces. That's fine for the browser tour,
     but **not for a verifier that must see what the builder can't** (holdouts)
     or for parallel builders. Those are separate managed runs with their own
     workspace and namespace (M3.2, M5.1).
2. **The engine is an event-driven supervisor** (`kingdom-app/src/factory/`).
   It listens on the event bus, calls the pure
   `advance(item, event, pipeline, policy) -> Transition` from core, and
   performs the transition's effects (open a run, run a check, wait at a gate,
   raise a stop). Restarting the server rebuilds its state from the store. It
   never holds anything only in memory.
3. **Stages end explicitly, once per attempt.** Every stage execution is a
   `StageAttempt {item, stage, n, run}` with a durable id. A managed run
   reports through a new `report_stage` tool tagged with that attempt id. The
   engine accepts **exactly one** report for the **current** attempt; stale or
   duplicate reports are refused. After a report it halts the turn
   (`turns::halt`) and waits for the turn guard to drop before advancing, so
   nothing is still editing files when the next stage starts. A managed run
   whose turn ends without a report is a stop (`NoReport`), never an implied
   success. Ordinary, unmanaged conversations are unaffected.
4. **Checks are deterministic where possible.** CI commands, repro red→green,
   diff guards and lease state are code, not model opinion. Models are used
   only for triage, spec, build, the browser tour and the judge.
5. **Storage and recovery.** One JSON document per item (atomic replace, like
   `store.rs`), plus an append-only `events.jsonl` per project that feeds
   metrics and the ledger. The layout is in SPEC §13. The event bus is lossy
   (snapshots, and subagents are missing from global pulses), so **the store is
   the source of truth and the bus is only a wake-up hint.** Side effects go
   through an **outbox** on the item: the engine writes `pending_effect
   {id, kind, args}` *before* acting and clears it after. On restart it
   **reconciles** each pending effect against reality (is the run alive? did
   the worktree HEAD move? does the base already contain the commit?) before
   retrying anything, so a crash can't ship twice or re-run finished work.
6. **Evidence outlives the worktree.** Today finishing a plan removes its
   worktree and its screenshot artifacts. Evidence (check logs, screenshots,
   diff, reports) is copied to `~/.factory/projects/<key>/evidence/WO-n/` as
   it's produced, and QC packets and the ledger point there.
7. **What ships is what was verified.** `worktree::merge` rebases onto the
   latest base right before fast-forwarding, so two individually green items
   can land a combination nobody tested. From M1 on, Ship is **serialised per
   project**: rebase onto the landing base, **re-run the line's checks**, then
   fast-forward. That's done by splitting `merge` into rebase and fast-forward
   halves. PRs and a remote merge queue come later (M5.5), but the safety rule
   comes first.
8. **UI:** the new screens are new Leptos components. The existing
   `Conversation` (4.5k lines) becomes the **Logbook** tab of a work order, and
   `diff_view`/`review_drawer` become the **Diff** tab. Neither is rewritten.

```
kingdom-core/src/
  work.rs        WorkItem, ItemState, TrailEntry, Verdict, Risk, Size
  pipeline.rs    Pipeline, Stage, StageKind, GatePolicy, Autonomy; TOML parsing; built-in lines
  flow.rs        advance() — the state machine; dispatch / gate / sampling / risk policy
  intake.rs      Request, Source, SourceKind, Trust, TriageReport        (M2)
  stop.rs        Stop, StopKind, Remedy                                   (M3)
  lease.rs       Lease, ResourceKey, LeaseMode; pure arbitration         (M3)
  metrics.rs     rollups, control limits, autonomy track record          (M4)
  kaizen.rs      KaizenProposal                                          (M4)
kingdom-app/src/factory/
  mod.rs  engine.rs  executors.rs  store.rs  sources/  checks.rs  guards.rs  leases.rs  metrics.rs
kingdom-app/src/components/factory/
  shell.rs floor.rs intake.rs order.rs qc.rs andon.rs lines.rs plant.rs metrics.rs standards.rs ledger.rs
```

---

## M0: Clear the ground

*Goal: the app looks and talks like the factory and has lost the map, but
every flow that works today still works.*

| Step | What | Notes / done when |
|---|---|---|
| **M0.1 Remove the map** | Delete `crates/kingdom-citymap`, `citymap.rs`, its Axum routes in `main.rs` (`kingdom_citymap::ROUTE`, `citymap::serve`), features, `[profile.*.kingdom-citymap]` entries and `docs/citymap.md`. The home route shows a plain list of plans by project as a temporary floor | `cargo tree` shows no Bevy/wgpu. The wasm bundle shrinks a lot. Tests that pinned map behaviour are deleted, not ported |
| **M0.2 Remove file browsing and hand edits** | Delete `file_tree.rs`, `source_view.rs`, `city_rail.rs`, `edit.rs`, and the server fns `plan_source`, `plan_file_text`, `plan_write_file`, `plan_delete_file`, including their buttons in `conversation.rs`. You steer with rework notes, not by editing files. `list_directory` is also used by `scan.rs`/`review.rs`, so it stays unless those uses go. **Keep** the diff-note fns (`annotate_file`, `send_file_notes`): the diff view uses them. `highlight.rs` (and `syntect`) went too — its only caller was the source viewer | No component references a file tree. Diff review and diff notes still work |
| **M0.3 Factory shell** | Port `mocks/assets/factory.css` to `style/` partials. New `Shell` (brand, top bar, left nav), routes `/floor /intake /qc /andon /lines /plant /metrics /standards /ledger /order/:id`. `/order/:id` temporarily wraps today's `Conversation`. `/plant` hosts today's `SharedResourcesView`. `/pulls` stays until M2.6. Unbuilt screens show "arrives in Mn" | Every nav link resolves. Today's start-plan / approve / finish / review flows are reachable |
| **M0.4 UI vocabulary** | Replace UI strings: king/court/decree/chamber/realm → factory words. Rewrite `system_prompt.rs` text that tells the model it serves a King. Rewrite the AGENTS.md naming table and §1–2 for the factory | `grep -ri "king\b\|court\|decree" style/ src/components` comes back empty (crate names excepted) |
| **M0.5 Profile move** | `~/.factory` with a one-time migration from `~/.kingdom` (extend `profile::migrate`). `FACTORY_*` env vars, with `KINGDOM_*` still read as fallbacks | An existing `~/.kingdom` loads unchanged after the upgrade. Test with a temp `FACTORY_HOME` |
| **M0.6 Project filter** | A top-bar project selector ("All projects" / one project), kept in the URL (`?project=`) and settings. Every list server fn takes `project: Option<ProjectId>` | Filter persists across reloads and deep links |
| **M0.7 Rename crates** *(when the name is confirmed)* | `kingdom-*` → `<name>-*`, binaries, `cargo-leptos` name, docs | Mechanical. Its own PR so it doesn't hide anything else |

**Demo:** the app opens to the new shell. Plans show by project, the map and
file tree are gone, and PR review still works from `/pulls`.

**Status:** M0.1–M0.6 done. M0.6 filters on the client: the list server fns
still return every project, which is cheap at this scale. M0.7 waits on a name.

---

## M1: One line, end to end

*Goal: type a request → it becomes WO-1 on the Bug-fix line → it flows through
the stations by itself → stops at QC → you accept → it merges.*

| Step | What | Notes / done when |
|---|---|---|
| **M1.1 Core types** | `work.rs`, `pipeline.rs`: `WorkItem`, `WorkItemId("WO-n")`, `ItemState {Queued, Running, Waiting(Gate), Stopped, Shipped, Done, Scrapped}`, `StageKind`, `Stage`, `Pipeline`, `GatePolicy {Always, Policy, Never}`, `Autonomy(L0..L4)`, `Risk`, `Size`, `TrailEntry`, `Verdict {Accept, Rework(note), Split, Scrap(reason)}` | Serde round-trip tests. Compiles to wasm |
| **M1.2 State machine** | `flow.rs`: `advance(&WorkItem, Event, &Pipeline, &Policy) -> Transition`. Events: `Dispatched, RunReported{ok, summary}, CheckFailed, Verdict, Stopped, Resumed, Merged` | Table tests: happy path, rework returns to Build, **repair loop bounded** (fails → Build at most N, then `Stop`), scrap, gate needed or not by autonomy × risk |
| **M1.3 Lines as TOML** | Parse `lines/*.toml` (SPEC §4.3), with built-in Bug-fix, PR-review and Fix-PR lines compiled in. Loading order: project `.factory/lines/` > `~/.factory/lines/` > built-in | Errors name the file and field. Unknown stage kinds are refused |
| **M1.4 Item store + outbox** | `factory/store.rs`: `~/.factory/projects/<key>/items/WO-n.json` (atomic replace), numbering, load at boot, `events.jsonl` append per transition. Items carry `attempts` and a `pending_effect` outbox (§2.5) | Restart test: items reload in the same state, with pending effects intact |
| **M1.5 Managed runs** | `factory/runs.rs`: open a `Plan` for a stage attempt with explicit permissions (not `begin_plan`'s `Propose` default), the item's isolation and worktree ownership, `managed_by` set. `approve_plan` / `finish_plan` / `set_aside_plan` refuse managed plans, and the conversation hides those buttons for them | Test: a managed plan can't be finished from the UI path. `say` still works |
| **M1.6 `report_stage` tool** | Available only to managed runs: `{attempt, status: done\|blocked, summary, evidence[]}`. One report per current attempt, stale ones refused. After a report the engine halts the turn and waits for the guard to drop. A managed turn ending with no report → `NoReport` | Mock scenarios `report-done`, `report-blocked`, `report-twice`, `report-stale`, `no-report` |
| **M1.7 Evidence store** | `~/.factory/projects/<key>/evidence/WO-n/`: check logs, report text, diff snapshot and screenshots, copied as produced. Packets and the ledger point here | Survives worktree cleanup and restart |
| **M1.8 Executors** | `factory/executors.rs`. **Reproduce/Build**: a managed run under `Full` with a stage prompt (item + stage + rework notes). **Verify (v1)**: the line's `checks = [{cmd = "..."}]` run in the worktree under the item's isolation, logs saved as evidence. **QC**: wait | Each executor unit-tested with a fake runner |
| **M1.9 Safe ship** | Split `worktree::merge` into rebase-onto-base and fast-forward. Ship is **serialised per project**: rebase → re-run checks → fast-forward → settle exactly as `finish_plan` does (outcome, filed plan, worktree cleanup, events). A failed re-check sends the item back to Build | Test: two green items that conflict semantically. The second is re-verified on top of the first |
| **M1.10 Engine + recovery** | `factory/engine.rs`: supervisor (the store is truth, the bus is a wake-up). Per-station WIP limits, global slot limit, queueing. **Restart reconciliation** of every pending effect (§2.5) before any retry. The retry counter is persisted | Integration tests: mock model drives WO-1 Queued → QC → accept → merged in a temp git repo. **Kill-and-restart at each effect** reaches the same end state with no duplicate run or merge |
| **M1.11 Cost accounting** | Record tokens in/out and request count per model call on the run (only context usage is recorded today). Configurable price table (`$` per Mtok, or premium-request multipliers) → `Cost` per run, rolled up per item | Shown on the item. Needed for budgets in M3 |
| **M1.12 "+ Work order"** | Composer (text, project, line = auto/choose) → `create_work_item` server fn. Until triage exists (M2), "auto" means the Bug-fix line | Replaces the prompt bar as the main way to start work |
| **M1.13 Floor** | Station columns with unit cards, WIP counts, live log. New `ItemPulse` on the event bus + websocket (alongside `PlanPulse`). The UI re-fetches on reconnect, because the bus is lossy | Cards move live as the engine advances. Project filter applies |
| **M1.14 Work order page** | Header, stepper, traveler table (attempts, runs, verdicts, cost). Tabs: **Logbook** (existing `Conversation` per run), **Diff** (existing diff view), **Evidence**, Terminal | Deep link `/order/WO-1` works after restart |
| **M1.15 QC v1** | Inbox of items at QC. Packet: asked/delivered (from `report_stage`), check results, diff summary. Accept / Rework (note) / Scrap (reason) | Rework sends the item back to Build with the note in the next prompt |

**Demo:** "+ Work order: the date picker shows the wrong month" → watch WO-1
move across the floor → QC → accept → merged. Then the same with Rework. Kill
the server mid-Build: on restart WO-1 resumes where it was, with no duplicate
run and no double merge.

**Status:** done. `factory::tests` drives an order through Build → Verify →
QC → accept → one commit on main in a temp repo, refuses a stale report, and
picks up an orphaned effect after a restart; the same flow was driven through
the browser. Where it differs from the steps above:

- Items live per factory (`kingdoms/<key>/items/`), not per project, so
  `WO-n` names one thing whichever project filter is on.
- Managed runs do not get `ask_user_question`; a stuck agent reports
  `blocked`, which stops the item. (M3.6 routes questions to Andon.)
- Checks run in the worktree but not yet inside an isolated line's
  namespace (M3.12).
- Evidence is the check logs; diff snapshots and screenshots come with M3.3.
- The floor polls items every 2s instead of an `ItemPulse` on the bus.
- The order page shows the logbook inline; QC shows the diff summary. The
  tabbed Diff / Evidence / Terminal view is not built.
- Cost counts requests and input tokens; the price table is not built.
- Restart reconciliation is tested for an interrupted agent stage; ship
  reconciles from the plan's recorded outcome but has no kill test.

---

## M2: Real intake and triage

*Goal: work arrives without you typing, and triage explains itself.*

| Step | What | Notes / done when |
|---|---|---|
| **M2.1 Intake types** | `intake.rs`: `Request` (raw payload kept), `Source`, `SourceKind`, `Trust`, `TriageReport {kind, size, risk, confidence, duplicates, line, priority, rationale}` | Pure + tests |
| **M2.2 Sources framework** | `Source` trait (`poll() -> Vec<Request>`), configured in `~/.factory/sources.toml`, de-duplicated by external id, polled on an interval, paused by the top-bar **Intake on/off** switch | Tests with a fake source |
| **M2.3 GitHub issues source** | Through `gh` (as `github.rs` already does): repo + label filter. The body is **untrusted**, metadata is trusted | Fake-`gh` fixture test |
| **M2.4 PR-review-requested source** | `review-requested:@me`, reusing `list_pull_requests` | Fake-`gh` fixture test |
| **M2.5 Triage agent** | ReadOnly run with a `file_triage` tool returning a `TriageReport`. It gets open items and recent requests as duplicate candidates. Untrusted text is wrapped as quoted data in the prompt | Mock scenarios for bug / feature / duplicate / out-of-scope |
| **M2.6 Dispatch policy** | Pure `should_dispatch(report, line, trust)` (SPEC §4.2). Never throttled by the QC queue. Anything else goes to **Needs you** with a drafted action | Table tests |
| **M2.7 Intake screen** | Source cards, tabs (All / Needs you / Triaging / Dispatched / Duplicates / Declined), table, triage panel. Actions: dispatch, change line, merge duplicate, decline with drafted reply (posting needs a click) | Matches `mocks/intake.html` |
| **M2.8 PR review as a line** | `begin_review` becomes the Review stage's executor. Findings show in the QC packet with toggles, edits and an outcome. Post with `post_review`. "Fix these findings" creates a **Fix-PR** item whose executor is `begin_fix` → `push_fix`. Retire the `/pulls` screen (it becomes a source) | Today's review tests still pass under the new driver |
| **M2.9 Risk + QC ranking** | Pure `risk(diff_stats, touched_paths, charter.sensitive_globs, size, trust)`. The QC inbox is sorted by risk, then age. Batch-accept LOW + all green | Table tests |

**Demo:** label an issue in a fake-`gh` realm → it appears in Intake → triage
report → auto-dispatched → QC. A review request arrives as WO-n on the PR
review line.

**Status:** done. `factory::tests` takes a trusted issue through triage to its
line on its own, holds an untrusted one (with a prompt-injection body and a
duplicate) until the user confirms and then runs it HIGH, and reviews a pull
request on the `pr-review` line from a fake `gh` with a bare origin. The same
flows were driven in the browser against a fake `gh`. Where it differs from
the steps above:

- Sources are a `SourceKind` enum with one poll function each, not a trait.
  They are configured in `~/.factory/sources.toml` and polled every 5 minutes
  (`poll_seconds`, at least 30) or on "Poll now".
- Triage is one tool-less JSON call (`TriageReport::from_reply`), not an agent
  run: it needs no tools and is cheaper. Review requests skip the model: they
  always go to `pr-review` as S/LOW.
- Switching intake off stops polling and dispatch, not triage; cleared
  requests wait as **Ready**. An order the user types is dispatched either
  way, and "Automatic" in the composer now means "triage chooses the line".
- Untrusted requests start on their own only on lines that do not build. On a
  line that builds, the user confirms, and the item is HIGH, so it always
  stops at QC.
- Duplicates only point at older requests or unsettled items, so two arrivals
  triaged together never name each other. There is no merge action: a
  duplicate is settled as **Duplicate of X**.
- The drafted reply is shown; nothing posts it.
- `begin_review` is not reused: the Review stage is an ordinary managed run with
  `Permissions::Review` on the PR's worktree, and it may call `submit_review`.
  QC shows the findings card. **Post** files the review and accepts the item;
  **Fix these findings** opens a fix plan through `begin_fix` (not yet a Fix-PR
  work item) and accepts the item. `/pulls` stays for ad-hoc reviews.
- Risk is `risk::assess` on size and untrusted work, combined with triage's
  risk (the higher wins). Diff signals (paths, tests weakened, dependencies)
  are inputs to the same function, filled by M3.5's guards. QC sorts by risk
  and then age. **Accept all LOW + green** takes only items with every check
  passed and no doubts.

---

## M3: Verification you can trust, andon, leases

*Goal: you can believe a green packet, and stops tell you exactly what to do.*

| Step | What | Notes / done when |
|---|---|---|
| **M3.1 Repro-first** | The Reproduce stage must leave a failing test. The engine checks it deterministically: run on base → fail, run on head → pass ("red → green") | Integration test with a toy repo |
| **M3.2 Holdout scenarios** | Stored in the profile (`~/.factory/projects/<key>/scenarios/`), never in the repo. A line with holdouts **requires the `Sealed` tier** for its builder runs (`Isolated` is network-only and still sees the host filesystem). Holdouts are run by a **separate managed verifier run** with its own context and mount namespace, not by a subagent of the builder, which would share its mounts. Only pass/fail plus failure text goes back into rework notes, never the scenario itself | Leak tests: a builder can't read the scenarios path, no scenario text appears in the builder's transcript, rework notes or evidence it can read |
| **M3.3 Browser tour** | Verify subagent (`Browse`) walks the acceptance criteria with `browser_*` and saves screenshots as evidence (`browser_test` exists today) | Screenshots appear in the QC packet |
| **M3.4 Judge** | ReadOnly run on a model whose catalogue vendor differs from the builder's. `file_verdict {score, rationale}`. Threshold set per line | If no other-family model is available, the item stops instead of using the same family |
| **M3.5 Diff guards** | Deterministic: removed or skipped tests (`#[ignore]`, `.skip`, `.only`, deleted test files), assertion-count drops, writes outside declared path ownership, new dependencies (manifest diffs) | Each guard unit-tested on sample diffs |
| **M3.6 Stops (andon)** | `stop.rs` with `StopKind`s + remedies (SPEC §7). Raised by: `ask_user_question` (re-routed from `Attention::Question`), repair loops exhausted, budget (from M1.11), guard trips, `NoReport`, watchdog (no progress for N min; the same tool call repeated N times) | Each remedy is a server fn with a test |
| **M3.7 Andon screen** | Cards with diagnosis + one-click remedies, the "what pulls the cord" table, resolved today. Top-bar red count | Matches `mocks/andon.html` |
| **M3.8 Lease model** | `lease.rs` (pure): `Lease {resource, holder, kind: exclusive\|counted(n)}`, grant/queue/release, "blocked behind WO-x" | Table tests: grant order, counted seats, release wakes the next waiter |
| **M3.9 Port + cache leases** | `factory/leases.rs`: port leases from `namespaces/net.rs` detection, exclusive build-cache writers per target dir. Leases are released when a run ends or crashes | Collision test: two items, one port; the second waits, then runs |
| **M3.10 Browser seats** | Counted browser leases wrapping `browser_*` launches | N+1th tour waits instead of starving the CPU |
| **M3.11 Path ownership** | Items declare paths (from triage/spec). The patch tool refuses writes outside them → `OutOfBounds` stop. Conflicting in-flight items on the same paths are serialised | Unit test on the patch tool, plus an engine test of two overlapping items |
| **M3.12 Per-line isolation** | `isolation =` in the line config replaces the per-plan toggle. Untrusted-source lines default to `Sealed` | The `slirp4netns` refusal still applies |
| **M3.13 Plant screen** | Machine meters + slots, leases table, shared services (today's wells view), isolation tiers | Matches `mocks/plant.html` |

**Demo:** a fix that deletes a test is stopped by the guard. Two items fighting
over :3000 → one queues, and Andon offers "give it a network of its own".

**Status:** done except M3.2, M3.3, M3.4, M3.10 and M3.11 (below).
`factory::tests` covers each of these:

- a bug shown red then green
- a repro that already passes, which stops the item and can be waived once
- a skipped test caught by the guard, then allowed with a reason
- two holders of one port: the item waits and says on whom, then runs
- a port waited on too long, which stops as a collision; "own network" then
  runs it isolated
- a run making the same call over and over, which is stopped

The guard and no-repro stops, the remedy bar, "resolved today" and the plant
were also driven in the browser. Where it differs from the steps above:

- **Repro (M3.1).** Reproduce reports `repro`, the one command that shows
  the bug.
  - The engine runs it on the worktree straight after Reproduce, where it
    must fail. A missing command (exit 126 or 127) counts as no repro.
  - It runs again as the check "repro (red → green)" at Verify and before
    Ship, where it must pass.
  - It does not run on the base commit, because the test is new on the
    worktree.
  - Three tries without a failing repro stop the item as **No failing
    repro**. The remedies are: try again with a hint, continue without one
    (recorded as a doubt), or scrap.
- **Stops (M3.6).** `stop::StopKind` has 11 kinds, and `stop::remedies`
  lists the ways out of each. Remedies that need words (an answer, a note or
  a justification) refuse to go on without them.
  - Managed runs never get `ask_user_question`. A stuck run reports
    `blocked`, which becomes a **Question** stop, and the **Answer** remedy
    hands the answer back to the same run.
  - The watchdog stops an item over its line's `wall_minutes`, counting only
    time since the user last touched it. Spend in dollars is not enforced,
    because cost is tracked in tokens.
  - The watchdog also stops a run whose last five tool calls were identical.
  - A panicking effect becomes a **Fault** stop.
  - One server fn, `apply_remedy`, serves every remedy. Pulling the cord is
    a Stop of kind **Pulled**.
- **Guards (M3.5).** `guards::inspect` reads the unified diff, including
  untracked files. It catches:
  - deleted test files
  - removed tests
  - `#[ignore]`, `.skip` and `.only`
  - fewer assertions
  - new dependencies in Cargo, npm, Python, Go and Ruby manifests

  A guard can raise an item's risk but never lower it. Weakened tests stop
  the item until the user allows them with a reason, which is kept on record.
  Path ownership (M3.11) is deferred.
- **Leases (M3.8, M3.9).** `lease.rs` is pure; `factory/leases.rs` wraps it
  with waiting. There are three kinds of lease:
  - **Ports.** A line declares `ports = [3000]`. A port is also test-bound on
    the machine, so a process outside the factory counts as a holder.
  - **Check seats.** A counted lease of max(2, cores ÷ 4). It replaces the
    build-cache lease: every worktree has its own target directory, so the
    real contention is CPU.
  - **One merge queue per project.** It replaces the old ship mutex.

  How they behave:
  - Ports are held from the first stage that needs them until the item
    leaves Running. Releasing them stops the run's terminals.
  - After 10 minutes of waiting, an item stops as a **Resource collision**.
    "Give it a network of its own" raises the item's isolation, and the run
    is torn down and re-walled between turns (`runs::raise_isolation`). An
    isolated item takes no port leases.
  - Browser seats (M3.10) are deferred.
- **Isolation (M3.12).** A line's `isolation` applies, and an item can raise
  it but never lower it (`WorkItem::effective_isolation`). An untrusted
  request on a line that builds runs **Sealed**.
- **Screens.** `/andon` has stop cards with a remedy bar, a seven-day "what
  pulls the cord" table and "resolved today". The same remedy bar replaces
  Resume on an item's page. `/plant` shows:
  - CPU, memory and slot meters
  - the leases table, with who waits behind whom
  - isolation by line
  - a link to the shared services, which stay at `/resources`

  An item waiting on a lease says so on its card.
- **Deferred:**
  - M3.2: holdout scenarios, which need the Sealed verifier run
  - M3.3: the browser tour
  - M3.4: the cross-family judge
  - M3.10: browser seats
  - M3.11: path ownership

  Each is separable and none blocks M4.

---

## M4: Earned autonomy, metrics, kaizen

*Goal: the factory measures itself, earns autonomy line by line, and proposes
its own improvements.*

| Step | What | Notes / done when |
|---|---|---|
| **M4.1 Metrics rollups** | From `events.jsonl`: throughput, lead time p50/p90, first-pass yield, rework, escapes, cost per verified outcome, QC minutes per item (measured from packet open → verdict) | Pure rollups with tests |
| **M4.2 Metrics screen** | KPIs, by-line table, value stream, models table, and a **control chart** (limits from the previous 60 days, out-of-limit runs flagged) | Matches `mocks/metrics.html` |
| **M4.3 Autonomy + sampling** | Policy uses L0–L4. Sampling is deterministic (a hash of the id, 1-in-N), so tests are stable | Table tests for every level × risk |
| **M4.4 Review-need routing** | One pure function decides whether an item needs QC and returns the reasons (autonomy, HIGH risk, judge below threshold, flaky retry, guard warning, sampled). Shown on every packet. Nothing is held back because of QC queue size or review time | Table tests for each reason |
| **M4.5 Watch + escapes** | After merge, watch for: issue reopened (gh), a revert of the merge, CI on main red. A signal marks the item an **escape**, demotes the line and files a kaizen item | Fake-`gh` tests |
| **M4.6 Ledger screen** | Shipped items, how they shipped, QC, cost, lead time, outcome | Matches `mocks/ledger.html` |
| **M4.7 Lines screen** | Line list, pipeline view, autonomy card with track record, limits/budgets. Edits write the TOML (a form, plus a raw editor) | Round-trip preserves comments (`toml_edit`) |
| **M4.8 Promotion proposals** | When a line meets the bar (SPEC §5.1), raise a proposal. You approve it, and the autonomy change is written to the line file | Demotion stays automatic |
| **M4.9 Standards + kaizen** | Charter file and an explicit "what agents read" recipe (from `system_prompt.rs`). A retro agent runs nightly and after escapes and files `KaizenProposal`s with evidence + an exact diff. **Apply** commits it through a normal work item. Untrusted text is never quoted into a diff | Matches `mocks/standards.html` |

**Demo:** after a few days of realm traffic: yield chart, a promotion proposal
for Bug fix → L3, a kaizen diff to AGENTS.md from repeated rework notes.

**Status:** done. `factory::tests` covers these end to end:

- an L0 line that waits for a go-ahead before it builds
- a reverted ship that escapes and lowers its line
- kaizen proposals that change nothing until approved

Pure table tests in `kingdom-core` cover `autonomy`, `metrics`, `kaizen`,
`charter` and `pipeline.to_toml`. Every screen was also driven in the
browser: verdict, escape, metrics, a line edit, a refused raise, and
acknowledging a demotion. Where it differs from the steps above:

- **Metrics (M4.1, M4.2).** `metrics::compute` reads the items (trails,
  verdicts, costs, outcomes), not `events.jsonl`, so every figure traces back
  to orders.
  - "QC minutes" became a "waiting on you" step in the value stream. How long
    a review takes is not a factory measure.
  - The control chart is a p-chart of first-pass yield, with 3σ limits from
    the 60 days before each day. A day outside its limits names a likely
    cause when the data shows one (the build model changed).
  - The screen has 7/30/90-day windows, six KPIs, a by-line table and a
    by-build-model table.
- **Autonomy and review need (M4.3, M4.4).** `autonomy::review_need` returns
  *every* reason that applies, and QC and the order page show them:
  - HIGH risk
  - a line gate set to `always`
  - level L0–L2
  - MED risk at L3
  - doubts: a check that could not run, a waived repro
  - guard warnings
  - the audit sample

  Some steps work differently:
  - Sampling is every Nth finished item on the line, not a hash. It is just
    as deterministic.
  - There are no judge or flaky-retry reasons, because the judge (M3.4) is
    deferred and checks are not retried.
  - L0 stops before Build for a go-ahead (`Gate.before`), shown as "Start
    the build".
  - L1 is reviewed like L2 until proposals-without-a-build land in M5.
- **Watch (M4.5).** `factory/watch.rs` watches every shipped item for its
  line's window (48h by default) for:
  - a revert commit
  - the item's issue reopened after it shipped
  - red CI on the landed commit

  An escape lowers the line one level in that project, files a **Demoted**
  proposal and runs the retro. An escape on an L0 line lowers nothing.
  - `gh` failing is never a signal.
  - A clean window marks the work verified.
  - The ledger's **Report escape** covers escapes no signal can see.
  - Escape and watch-close amendments are not written to `events.jsonl`.
- **Ledger (M4.6).** All, Watching and Escaped, newest first, with how each
  shipped, its QC verdicts, cost, lead time and outcome.
- **Lines (M4.7).** Shows the pipeline, the L0–L4 ladder with progress to
  the next level, a settings form and a raw TOML editor.
  - Every edit goes to the project's own `.factory/lines/<id>.toml`, through
    `toml_edit` so comments survive. A built-in or profile line is copied
    there first.
  - Autonomy can only be *lowered* here. The server refuses a raise from the
    form or the raw editor alike.
  - Lines and Standards are per project. With "All projects" selected, the
    page shows its own project picker.
- **Promotion (M4.8).** The retro proposes a raise once `track_record` meets
  the `Bar`: 30 finished items, 90% first-pass acceptance and 14 days
  without an escape. Approving the proposal is the only way a level goes up.
- **Standards and kaizen (M4.9).** `.factory/charter.md` is prose for
  agents, and its `## Sensitive paths` globs make a change HIGH risk.
  - The agent recipe shows exactly what a stage reads: base, guidance files
    (used, duplicate or over the limit), charter and stage briefs.
  - The retro is deterministic, not a model. It runs once a day per project,
    after every escape, and on demand. Its rules:
    - collisions on a shared line → isolation
    - repeated QC notes → guidance
    - weakened tests twice → a rule
    - a line at the bar → promotion
  - The retro quotes only the user's own QC notes, never request text, and
    never cites an order twice for one rule.
  - Applying a **Guidance** proposal opens a work order on the Small change
    line rather than editing the file.
  - Proposals live in `<drawer>/kaizen/K-n.json`.

---

## M5: Scale out

*Goal: more kinds of work, real shipping, more sources.*

| Step | What |
|---|---|
| **M5.1 Writable parallel workspaces** | A managed run can own its own worktree branched from the item's base (today `spawn_agents` children are `Browse`-only on one checkout). Workspace leases from M3 cap how many run at once |
| **M5.2 Spec stage + gate** | Reuses `propose_plan` + margin notes as the **spec gate**. The approved spec is stored on the item and fed to every later stage |
| **M5.3 Task split** | The spec run emits tasks with path ownership (M3.11). Overlapping paths are rejected or serialised before any build starts |
| **M5.4 Build ×N + Integrate** | One managed run per task in its own workspace (M5.1), then an **Integrate** stage merges the task branches, resolves conflicts and re-runs every check. This finishes the Feature line |
| **M5.5 Ship via PR** | `gh pr create`, wait for checks, merge through the per-project ship queue (rebase + re-verify each). Per-project setting: local merge or PR |
| **M5.6 CI-failure source** | `gh run list` on main, held for an integrator bisect before dispatch |
| **M5.7 Schedules** | In-process cron. Dependency-bump and chore lines (Airbnb's "sample → tune → sweep") |
| **M5.8 Sentry / Slack** | Sentry API (incident line). Slack is untrusted and always confirmed first |
| **M5.9 Second machine** | Plant over ssh: slots and leases on a remote host. Only if wanted (SPEC §17 Q5) |
| **M5.10 Replay** | "Dry-run on past orders" on the proving ground (realms + mock/real model) to A/B a model or kaizen change before applying it |

---

## 3. Order and dependencies

```
M0.1 ─┬─ M0.2 ─ M0.3 ─ M0.4 ─ M0.5 ─ M0.6            (M0.7 whenever the name is settled)
      │
M1.1 ─ M1.2 ─ M1.3 ─ M1.4 ─┬─ M1.5 ─ M1.6 ─ M1.7 ─ M1.8 ─ M1.9 ─ M1.10 ─┬─ M1.12 ─ M1.13 ─ M1.14 ─ M1.15
                            └─ M1.11 ─────────────────────────────────────┘
M2 needs M1.   M3 needs M1 (M3.6 also needs M1.11).   M4 needs M2 + M3.   M5 needs M3 (M5.1, M5.3 use leases and path ownership) and M4 (M5.7).
```

M0 and M1.1–M1.4 (core only) can run **in parallel**: core has no UI and M0
has no new logic. That's the first two parallel tracks if we split the work.

## 4. Testing strategy

| Layer | How |
|---|---|
| Core policy (`flow`, dispatch, risk, sampling, autonomy, leases, rollups) | Plain table tests. This is where most edge cases live |
| Executors / checks / guards | Unit tests against temp git repos and sample diffs |
| Engine | Integration tests: temp `FACTORY_HOME`, toy git repo, mock model scenarios, fake `gh`. One test per demo above |
| UI | `cargo check` for the wasm target plus a headless-browser smoke script per screen (the same Chromium we used for the mocks) that loads each route on the realm and fails on console errors |
| Manual | The milestone demo on `KINGDOM_REALM=factory-demo` |

Tests never read process env (AGENTS.md §4). Paths and preferences are passed
in.

## 5. Risks

| Risk | Mitigation |
|---|---|
| The engine and today's plan lifecycle disagree (e.g. a user `say`s into a run mid-stage) | The run stays the source of truth for its turn. The engine only reacts to `report_stage` / run end, and managed plans refuse lifecycle calls from outside the engine. Covered by M1.5/M1.10 tests |
| Long-lived engine state lost on restart under `cargo leptos watch` | Outbox + reconciliation. Kill-and-restart tests at every effect (M1.10) |
| Cost can't be priced exactly (Copilot bills premium requests, not tokens) | Record raw tokens + request counts. Pricing is a config table. Budgets can be "requests" instead of `$` |
| Holdouts leak to the builder | Lines with holdouts require `Sealed` builders, verifier is a separate run, leak tests (M3.2) |
| A crash between "merged" and "recorded" ships twice or loses the result | Outbox written before every effect, reconciled against git on restart (§2.5, M1.10) |
| Two green items land a combination nobody tested | Serialised ship with re-verify on the landing base (M1.9) |
| Evidence vanishes when the worktree is cleaned up | Evidence store outside the worktree (M1.7) |
| UI scope creep (ten screens) | Each screen ships only when its backing data exists. The mocks are the spec, not a wish list |
| Model nondeterminism makes the factory flaky in real use | Deterministic checks first, bounded repair loops, stops instead of silent retries, SPC to catch drift |

## 6. Not in this plan

Multi-user and permissions for teammates; a hosted or cloud version; a desktop
shell (Tauri); billing integration; any automatic production deploy (the
factory stops at merge + watch).
