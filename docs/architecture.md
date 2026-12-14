# Architecture

The crate-by-crate map of Kingdom. [`AGENTS.md`](../AGENTS.md) carries the
one-line version and the invariants; this is the reference behind it.

## The crates

Rust end to end. Axum server, Leptos (WASM) browser UI, one shared domain crate.

```
crates/
  kingdom-core/     Domain model. No I/O, no framework deps. Compiles to
                    BOTH native and wasm32 — keep it that way.
    ids.rs          Newtyped IDs (CityId, PlanId)
    model.rs        Kingdom, City, Plan, Proposal; Folder/SourceFile/Language
    permissions.rs  Permissions = what a plan may do to the world
    proposal.rs     Splitting a proposal into the blocks the King annotates,
                    and diffing a revision against its predecessor. Shared
                    deliberately: the browser splits to offer a target and the
                    server splits to quote it back, and two answers to "where
                    does a block begin" is how those come to disagree
    pull_request.rs A pull request as listed, the reference a review's
                    workspace carries, the court's findings and their
                    recommendation, and the review's opening message. Pure
    review.rs       What a plan changed, and how one file differs, as pure
                    data, already paired for a side-by-side view. FileText and
                    FileStamp live here too: one file whole and byte-exact for
                    editing, and the cheap "is this still what I opened?"
    naming.rs       slugify — a plan's title turned into its branch name
    palette.rs      WHICH AGENT did this: one hue per plan, light for lines
                    added and dark for removed. The third colour axis, and it
                    needs its own: PlanStatus::color says what an agent is
                    DOING and Language::tint says what the code IS.
                    `assign_banners` is hash-with-de-collision — stable across
                    restarts, but two live plans are NEVER the same colour
    services.rs     The services/mounts manifest, its validation, the scopes,
                    and rendering a block back out. Pure and wasm-safe
    work.rs         The factory's unit of work: WorkItem ("WO-n"), its
                    state, trail, report, checks, verdicts and cost. Pure
    pipeline.rs     A line: its stages, checks, gates, autonomy and risk
                    rules, and the built-in lines. Pure
    flow.rs         The item state machine: advance(item, event) is the ONLY
                    way an item changes. Pure, table-tested
    stop.rs         Why an item stopped (StopKind), the remedies each stop
                    offers, loop detection and the time budget. Pure
    guards.rs       Reading a unified diff for weakened tests and new
                    dependencies. Pure
    lease.rs        Who holds a port, a seat or a merge queue, and who
                    queues behind them (LeaseBook). Pure
    plant.rs        What the plant screen shows: machine, slots, leases,
                    isolation by line. Pure
    autonomy.rs     Whether an item needs a person (review_need, with EVERY
                    reason), a line's track record, and whether it has
                    earned the next level (promotion). Pure
    metrics.rs      Throughput, lead time, first-pass yield and its p-chart,
                    escapes, cost, the value stream -- from items. Pure
    kaizen.rs       KaizenProposal and the deterministic retro that files
                    them, each with its evidence. Pure
    charter.rs      .factory/charter.md, and its sensitive-path globs. Pure
    sample.rs       Placeholder starter plans
    mockdata/       The Proving Grounds: synthetic fixtures, in Rust.
                    fixtures.rs is THE FAKE DATA

  kingdom-app/      Server + UI in one crate, split by feature flag.
    main.rs         Axum binary                              (ssr)
                    Also ties the server's lifetime to its parent's: cargo-leptos
                    spawns it into its own process group, so Ctrl+C never reaches
                    it directly and a parent that dies abruptly would otherwise
                    leave it holding the port forever
    bin/kingdom-seed.rs   Seeds a proving ground             (ssr)
    lib.rs          wasm entry point                         (hydrate)
    api.rs          #[server] functions — the browser/server bridge, and
                    nothing else. The kingdom's records live behind `lock`,
                    `update`, `snapshot` and `remember` here
    turn.rs         Taking turns with the model: the agent loop (`converse`),
                    the subagents it sends, and how a turn settles or stops.
                    Carved out of api.rs because one is a request and the other
                    a conversation that outlives the request that started it.
                    Stopping is shared with api::stop_plan through turns.rs
                    rather than by either side reaching into the other   (ssr)
    scan.rs         Filesystem scanning                      (ssr)
    github.rs       Reading open pull requests through `gh`, and filing
                    the review comments the King picked (post_review,
                    event COMMENT, only on his press). Pushing a finished
                    fix is plain git, in worktree::push_fix      (ssr)
    factory/        The engine that moves work items down lines   (ssr)
      engine.rs     The loop: dispatch within slot and WIP limits, perform
                    each item's pending effect, feed the answer to
                    flow::advance (`apply`, the single funnel), and on
                    restart pick up effects nobody is performing
      runs.rs       One managed Plan per item (`managed_by`), one turn per
                    stage attempt, ended by the report_stage tool
      executors.rs  Running a stage's checks (inside the run's namespaces
                    when it is walled off), logs kept as evidence; the
                    repro's red run and its red → green check
      ship.rs       Landing an item: squash onto the base, re-run checks on
                    that commit, then fast-forward. One ship per project,
                    through the project's merge-queue lease
      leases.rs     The live LeaseBook: waiting for ports (also tried on the
                    machine), check seats and merge queues, with patience
      store.rs      items/WO-n.json and events.jsonl in the profile
      lines.rs      Lines from .factory/lines/*.toml, ~/.factory/lines/,
                    then the built-ins; edits always land in the project's
                    own file (copied first), through toml_edit
      watch.rs      Watching shipped work for escapes: a revert, its issue
                    reopened, red CI. gh failing is never a signal
      kaizen.rs     Filing, applying and dismissing kaizen proposals; the
                    daily and after-escape retro
      intake.rs     Requests: sources from ~/.factory/sources.toml polled
                    through gh, a one-shot triage call per request, and
                    dispatch onto a line (or "needs you")
    factory_api.rs  The work-item, intake, remedy and plant server fns the
                    factory screens use                  (both targets)
    events.rs       Publishing a plan's changes to its watchers, and a digest
                    of every plan to the rail                 (ssr)
    watch.rs        The chamber's push socket, and the rail's
    screencast.rs   The King's live view of a plan's browser  (ssr)
    namespaces/     Namespaces of a plan's own. ssr, Linux only at runtime
      mod.rs        The holder, the registry, and enter_prefix. ONE holder
                    process per plan
      net.rs        slirp4netns, forwards and relays, and a watch on
                    /proc/<holder>/net/tcp for ports the agent opened
      mount.rs      The mount set, a pivot_root into it, a resolver of its own,
                    and the folders the King allows in
    terminal.rs     The King's own shell, in a plan's workspace and its
                    network. One shell per plan, outliving any socket
    artifact.rs     Serving a file a plan's work left behind, from
                    <workspace>/.kingdom/artifacts/ -- kept until the plan is
                    merged or archived                       (ssr)
    profile.rs      The user's own ~/.factory (moved once from ~/.kingdom);
                    profile::env reads FACTORY_* then KINGDOM_*  (ssr)
    review.rs       What a plan changed against the default branch, and one
                    file's diff, read with git                (ssr)
    store.rs        The kingdom's records on disk            (ssr)
    turns.rs        Which plans have a turn running in this process  (ssr)
    services.rs     The registry, the conversation with Docker, the ledger,
                    and the manifest writer                  (ssr)
    worktree.rs     Preparing and disposing of a plan's workspace. A plan
                    lands as ONE commit named for the plan, squashed and
                    rebased in its own worktree, then fast-forwarded into the
                    King's branch -- no merge commit, nothing naming Kingdom.
                    A fix plan pushes that commit to its pull request  (ssr)
    llm/            Drafting plans with a model              (ssr)
                    mod.rs (Model/Provider traits, Brief, Reply/Answer),
                    system_prompt.rs (everything the model is told, ported from
                    Phoenix IDE, with permissions LAST), mock.rs (offline),
                    copilot.rs, catalogue.rs, credential.rs
    skills.rs       Finding a project's skills on disk       (ssr)
    tools/          What the court can do with its own hands (ssr)
                    mod.rs (Tool trait, Sandbox = the workspace boundary, the
                    one place Permissions become a list of tools, and
                    child_environment — what a plan's bash/tmux children get
                    beyond what the server inherited: empty for an ordinary
                    project, and for a checkout of this repo FACTORY_MODEL=mock
                    and a FACTORY_HOME inside the workspace, so a rehearsal server
                    cannot spend the King's credential or write into his
                    profile), think (not offered to a model that reasons
                    natively), read_file, read_image, search, skill,
                    bash, tmux, patch, browser, profile, propose_plan,
                    submit_review (a review's findings, ending the turn as
                    propose_plan does), spawn_agents, ask_user_question

    app.rs          Shell, routes, shared UI state
    components/     factory/ (the shell: brand, top bar with the project
                    filter, left nav; the floor; intake; QC; the andon and
                    its remedy bar; the plant; badges; metrics; the shipped
                    ledger; lines; standards & kaizen), prompt_bar.rs, conversation.rs
                    (a work order's page),
                    pull_requests.rs (`/pulls`: open pull requests and asking
                    for a review), review_report.rs (the findings card),
                    markdown.rs (the agent's prose: markdown, and mermaid
                    fences drawn as diagrams. Raw HTML is escaped, never passed
                    through — the text is model output and it lands via
                    inner_html), browser_view.rs, resizer.rs (the drag handle
                    the changes rail and the focused panel share),
                    changes_rail.rs over review_drawer.rs, and diff_view.rs
                    (that and the browser view are alternatives for one panel,
                    see `Aside`, and every line of a diff takes a note),
                    note_composer.rs (the one box a note is written in, shared
                    with the proposal's margin), review_notes.rs,
                    wells.rs (the shared-resources screen), ports_badge.rs,
                    proposal/ (mod.rs the card, body.rs the annotatable blocks,
                    notes.rs the gathered margin, diff.rs a revision against
                    what it revises)

  kingdom-browser/  Headless Chrome over CDP. Native only.
                    The Tool impls over it live in kingdom-app.
    session.rs      Per-plan Chrome, finding one on the machine, and the
                    operations the tools call. Three things are load-bearing
                    and easy to undo: HOVER_SETTLE, which rests the pointer on
                    a target before pressing it (chromiumoxide moves and
                    presses in one CDP batch, so a page that decides what a
                    click means from what is hovered never sees the move —
                    which is why a canvas could not be clicked); DEFAULT_VIEWPORT,
                    chosen against the app's own responsive thresholds; and
                    WebGL, on by default, held affordable by two ceilings that
                    are both needed.
                    A session also ends: on the plan settling, after
                    FACTORY_BROWSER_IDLE, and by sweep_orphans at startup for
                    browsers a killed server never closed
    screencast.rs   CDP screencast, relayed to the spyglass. Paced by holding
                    the CDP ack, the only throttle Chrome offers: unpaced it
                    ran at 68fps and doubled the cost of the browser it watched
    profile.rs      Metrics, CPU/trace/coverage, the per-run perf reading
    perf.rs         The in-page helper injected before any page script

style/main.scss     All styling
```

## Why one crate builds two targets

`kingdom-app` compiles twice: natively with `--features ssr` into the Axum
server, and to `wasm32` with `--features hydrate` into the browser bundle.
A `#[server]` function is a real HTTP call on the client and a direct call on
the server, from **one** signature.

This is the main reason the project is Rust on both ends. There is no
hand-written API client and no schema to keep in sync: change a field on `City`
and both sides fail to compile together, rather than one side failing at runtime
in front of a user.

**Consequence to respect:** anything in `kingdom-core` must compile to wasm.
No `tokio`, no `std::fs`, no native-only crates. Server-only code goes in
`kingdom-app` behind `#[cfg(feature = "ssr")]`.

```mermaid
flowchart TB
  subgraph Browser["Browser — wasm32, feature: hydrate"]
    Map["/ — the kingdom map + decree bar"]
    Side["Left rail: Cities / Plans"]
    Chat["/plan/:id — the plan's chamber"]
  end
  subgraph Server["Axum — native, feature: ssr"]
    SF["server functions"]
    Scan["Kingdom scanner"]
    Store["In-memory state"]
  end
  Core["kingdom-core — shared domain types"]
  FS[("Your dev folder")]

  Browser <-->|"typed calls"| Server
  Scan --> FS
  Core -.->|"compiled into both"| Browser
  Core -.-> Server
```

## How far a plan is walled off

The first real answer to the product's second question — *what shared resources
are these agents holding?* — for two of them: **ports** and **the disk**.

`Isolation` is one axis with three rungs, chosen per plan and **off by default**:

| Shown as | In code | What it gets |
|---|---|---|
| Host network, host machine | `Isolation::Shared` | Nothing of its own. The default. |
| Its own network | `Isolation::Isolated` | Its own loopback and ports, forwarded back to the King |
| Own file system | `Isolation::Sealed` | That, plus its own filesystem and process table |

The King chooses on **two tabs** — Network and Files — because those are the two
questions he actually has. The panel is a projection of the one enum rather than
a second model of it: host/host is `Shared`, own/host is `Isolated`, own/own is
`Sealed`, and the fourth square does not exist because the holder is one
`unshare` in which `--mount` is *added* to `--net`. That square is said rather
than hidden — with Files on "own file system", the Network tab's host row is
disabled and carries the reason.

Its own axis rather than more `WorkspaceMode` variants, because "can this agent
trample my folder?" and "can it trample my port?" are independent questions.
Within the axis the three are a **ladder**, not a menu: each rung is the one
below plus more, which is what lets `is_isolated()` stay the single question
~100 call sites already ask. `Plan::isolation` carries
`#[serde(alias = "network")]`, because the field was called `network` while it
only answered about the network and plan records on disk say so.

### One holder, several namespaces

Exactly one holder process per plan, taking whichever namespaces that plan asked
for. Two holders — one for the network, one for the mounts — was tried and
**rejected on a measurement**: two separately created user namespaces are
siblings, and an unprivileged process may not enter a sibling user namespace. It
works only when the server happens to run as root, and where it fails it fails
in the worst way, attaching the network and silently not the mounts.

```mermaid
flowchart LR
  K["King's browser"] -->|"127.0.0.1:47983"| S["slirp4netns (host)"]
  S -->|"tap0 to 10.0.2.100:3000"| A["the agent's dev server"]
  H["Kingdom server"] -->|"add_hostfwd / remove_hostfwd"| S
  H -.->|"polls /proc/holder/net/tcp"| A
```

Three unprivileged processes per isolated plan: an `unshare` **holder** that
owns the namespace and keeps it alive between tool calls, **slirp4netns** giving
it a way out, and `nsenter` putting everything else in. `bash`, `tmux`, Chrome
and the King's terminal all prepend `namespaces::enter_prefix`, which is **empty
for a shared-network plan** — that emptiness is what makes the default path
behave exactly as it did before this existed.

Six things learned by running it:

- **`nsenter` needs `--preserve-credentials`.** Re-entering a namespace you made
  yourself otherwise fails with `setgroups failed`. A test pins the flag: its
  absence is not a compile error, it is a tool that mysteriously will not run.
- **Port discovery costs one file read.** `/proc/<holder>/net/tcp` read from the
  host *is* the namespace's table. Only state `0A` counts.
- **A forward can only ever land on `tap0`**, and the relay is written in Rust
  rather than reaching for `socat`, which would otherwise become a prerequisite.
- **The namespace lives in a process, not on disk.** A restarted server has an
  empty registry while plan records still say `Isolated`, so every entry point
  calls `namespaces::ensure` before reading the prefix, and `reclaim_previous`
  kills what the last server left — identified by namespace and command line,
  never by pid alone. Skipping that `ensure` in `terminal.rs` was a real bug:
  the King got a shell on his *own* network while the header said otherwise.
  Nothing here may fall back to the host network silently. A second version of
  the same trap hit **tmux**, whose socket is named from the plan id and is
  found again after a restart regardless — so `ensure_server` compares the
  daemon's `/proc/<pid>/ns/net` against the namespace the plan should be in, and
  restarts on a mismatch rather than trusting that a live daemon is the right
  one.
- **Teardown is defined over the namespace, not over a list of pids.** Killing
  the holder is not enough: a namespace dies when its *last* process does, so
  one survivor keeps it alive for the life of the machine. Only a sealed plan
  has `--pid` to reap its own strays; an isolated plan does not, so anything
  that daemonised inside it is reparented away and off every tree Kingdom
  knows. Found as twenty stray `dbus-daemon --session` processes — a session
  bus libdbus autolaunches by itself when `DBUS_SESSION_BUS_ADDRESS` is unset,
  which inside a fresh namespace it always is — pinning one orphaned namespace
  with no holder, slirp or relay left. `net::sweep` therefore kills every pid
  whose `/proc/<pid>/ns/net` matches, and is bounded by two rules: it refuses
  to sweep the server's *own* network (where that set is the King's whole
  session), and it runs while the holder still pins the namespace, so the
  inode cannot be recycled mid-scan.
- **The browser's two wrappers nest; they do not compete.** CPU confinement
  (`taskset`) and namespace entry (`nsenter`) both want to be the executable
  chromiumoxide launches, and setting `chrome_executable` twice silently keeps
  only the last. They are composed, `nsenter -> taskset -> chrome`, so an
  isolated plan's browser is confined *and* in its own network — which matters
  more since WebGL became the default.

**An isolated plan cannot reach the host's loopback**, by design: slirp4netns
runs with `--disable-host-loopback`, so the King's own `127.0.0.1:3000` answers
nothing from inside. That is the collision being prevented, with one surprising
consequence: such a plan cannot browse the factory's own server.

**It is not a security boundary.** A process in the namespace still has the
whole filesystem and the King's uid. It cannot take another plan's port; it can
still delete his home directory. The same admission `Sandbox::root` makes about
paths: a limit people can see beats a guarantee that does not hold.

`slirp4netns` is **required**, not optional. Without it a namespace has only
`lo` — no DNS, no crates.io, no git — so Kingdom refuses to open an isolated
plan and names the package, rather than degrading to something that breaks every
build.

### What a sealed plan can see

Its workspace and its project's `.git` (writable), a read-only `/usr` and
`/etc`, a private `/tmp`, a fresh `/proc` — and whatever folders the King has
allowed in, declared as `[[mount]]` blocks in the same manifests that declare
shared services. [`shared-resources.md`](shared-resources.md) has the format.

The isolation panel's **Files** tab offers a checkbox per folder, built from his
own `PATH`, because that is the only honest answer to "which tools do I have". A
recognised entry brings the folders its tool actually needs — `~/.cargo` without
`~/.rustup` gives a `cargo` that re-downloads the toolchain, measured — and an
unrecognised one is offered read-only. Windows folders under `/mnt/c` are
dropped: WSL appends the whole Windows `PATH`, which put twenty-five unusable
`.exe` directories in front of the four that mattered.

A box ticks **and unticks**: `services::declare_mount` appends the block and
`services::withdraw_mount` cuts it out again, both editing the text rather than
re-serialising, so the comments in the file survive either. A folder the
*project* declared is shown ticked and fixed — part of what the plan will see,
and living in somebody's committed manifest, which a picker must not edit
because a box was clicked. A folder shared by hand is listed too, even if its
tool has left `PATH` or the folder is gone: a stale line is the one most worth
clearing.

Seven things about the mount namespace that were measured rather than assumed,
each a silent wrong answer rather than an error:

- **`nsenter --wdns`, not `--wd` and not `current_dir`.** Every caller sets the
  working directory host-side, and that path is resolved *before* the mount
  namespace is entered — so a sealed plan ran every command in `/`.
- **The host-side path check has to know about `/app` as well.** The workspace
  has two names *inside* the namespace, and the prompt tells the model to use
  the short one — but `tools::Sandbox::resolve` runs out in the server, where
  only the real path exists. It refused `/app/public/index.html` as "outside
  this plan's workspace" while naming a root the prompt had just called the
  same directory. Every tool that takes a path was affected and only for sealed
  plans, because `bash` and `tmux` execute *inside*, where `/app` is real.
  `resolve` now maps the alias onto the root **after** normalising `..` away
  and **before** the boundary check, so `/app/../etc/passwd` is still refused.
- **tmux is stamped with its holder** rather than asked for `#{pid}`, which in a
  PID namespace is that namespace's numbering and named an unrelated host
  process.
- **The tmux socket directory crosses the private `/tmp`**, or the daemon is
  invisible to the 14 host-side calls that drive it.
- **The browser profile crosses it too**, for the same reason and found much
  later: the CPU shim is written into the profile on the host and executed
  *inside* by the `nsenter` wrapper, so a private `/tmp` left every `browser_*`
  tool failing with `nsenter: failed to execute …: No such file or directory`.
  It is also the one bind whose source may not exist yet — a profile is created
  when a browser first launches, long after the holder built its root — so it is
  created before it is mounted rather than assumed.
- **And binding it was only half the answer: the host must never *replace* that
  directory.** A bind holds an inode, not a path, so `remove_dir_all` followed
  by `create_dir_all` — which is what every browser launch did, to clear a
  stale `SingletonLock` — leaves the plan's mount pointing at an unlinked inode
  and gives back the *identical* `nsenter` error with the bind perfectly in
  place. Measured both ways on a namespace built by hand: deleted and recreated,
  the shim is not found and nothing inside can even write to the profile;
  emptied in place, the shim runs and Chrome starts. `clear_profile` is that
  rule, and its test asserts the profile's inode rather than its emptiness —
  emptiness alone is true of the broken version too.
- **A resolver of our own, installed *after* the pivot**: `/etc/resolv.conf` is
  an **absolute** symlink to somewhere unmounted on both WSL and
  systemd-resolved machines, so DNS fails while the network is perfectly up.
  Done before `pivot_root` the kernel resolves that symlink against the *host's*
  root, so the bind lands outside the new root entirely; `/etc` is read-only
  besides, so there is no binding over the link. What works is filling in the
  file the link already points at, once inside. This survived a long time
  because the test only asserted the script *contained* `10.0.2.3` and
  `/etc/resolv.conf` — true of a script whose bind never worked. The ordering is
  now what is asserted, and the failure is reported rather than swallowed by
  `|| true`.
- **`/bin` is a symlink and must not be mounted.** Every current distribution is
  merged-usr; only a genuinely split-usr host gets binds.

Two further bugs were found only by running it: the private `/tmp` was mounted
*after* the binds beneath it, hiding a workspace under `/tmp`; and `/proc` was
never created in the new root, which killed the holder and surfaced a second
later as an unrelated `nsenter` error. Both have regression tests.

A third was found the same way, and only under parallel load: **a sealed plan is
ready when its holder has finished building its root, not when the holder
exists.** `ensure` used to return as soon as slirp's API socket appeared, while
the script was still mounting and had not yet pivoted — so a caller entering in
that window saw the old root, no private `/tmp` and no resolver. The holder
`exec`s `sleep` as its last act, so pid 1 becoming `sleep` is the script's own
report that it finished, and that is what is now waited for.

The live tests that prove all of this are opt-in, because the suite must run on
a bare machine:

```bash
cargo test-all -- --ignored live::
```

One of them needs the server binary built first, because the helper below *is*
that binary and `current_exe` under the test harness is the harness:

```bash
cargo build -p kingdom-app --bin kingdom-app --no-default-features --features ssr
FACTORY_HELPER_BINARY=target/debug/kingdom-app \
  cargo test-all -- --ignored a_symlink_out_of_the_workspace_is_not_followed
```

### The file tools run inside the plan, not beside it

`bash`, `tmux` and the King's terminal enter the namespace through `nsenter`.
The tools that take a *path* — `read_file`, `patch`, `search`, `read_image` —
did not: they ran in the server process, on the King's own filesystem, held
inside the workspace by the string comparison in `tools::Sandbox::resolve`.

That is the honest boundary for a plan working on the King's machine, and it is
what `Sandbox::root` has always admitted to. For a **sealed** plan it was a
promise the mechanism could not keep, and one measurement shows why — a symlink
at `<workspace>/innocent.txt` pointing outside:

```text
  host-side std::fs::read : Ok("the King's private key\n")
  inside the namespace    : No such file or directory
```

The path named is genuinely inside the workspace, so `resolve` passes it and the
kernel follows the link. The agent can create that link itself — `bash` runs
inside, and writing a symlink needs no target — and the workspace is
bind-mounted, so it appears on the host where the file tools would follow it.
Both halves are ordinary; only their meeting point was wrong.

So those four now run inside too. `tools::inside` re-enters **this same binary**
in a hidden `--tool` mode, the way `main.rs` already does for `--relay`, and the
tool runs on a filesystem where only mounted things exist. `ToolOutcome` is
already `Serialize`, so the wire format is the domain type and there is no
second shape to keep in step. Four things this pays for:

- **The binary is bound in at `/kingdom-helper`**, as a *file* rather than a
  directory — a bind onto a `mkdir`ed target fails with `Not a directory` and
  takes the holder with it. `target/debug/` is not mounted for an arbitrary
  project, so `nsenter` would otherwise have nothing to execute.
- **Permissions travel with the call.** They decide *which* `patch` exists —
  under `Propose` it may write only the plan's draft — so a helper defaulting to
  `Full` would hand a proposing plan the unrestricted editor.
- **Clipboards travel out and back.** They live in the server's memory because
  they outlive one call; the helper is a fresh process each time. Dropped, the
  thing clipboards exist for — moving code between two files — would paste
  nothing.
- **A helper that cannot be reached is a refusal, never a fall-back.** Running
  on the King's filesystem after he asked for a machine of its own is the
  outcome the feature exists to prevent, and it is the same rule `bash` and
  `terminal.rs` already apply to a network they cannot enter.

It applies only to sealed plans: `Shared` and `Isolated` have no filesystem of
their own to enter, so there is nothing to gain and a subprocess to lose.

## A database of the city's own

The other half of the second question. Network isolation stops agents colliding
over a port; this is for the resources that are meant to be **shared**. A
project's database is not a collision to prevent — it is a common good every
agent must reach, started once and stopped once.

Shown to the King as **the well**; a shared service in code. What he can do and
every field of a manifest is in
[`shared-resources.md`](shared-resources.md); what follows is the mechanism.

`services::reconcile` is the only thing that starts or stops one, driven by the
**live agent population** rather than by any single plan: handed every live,
non-subagent plan, it raises what they can reach (once per scope) and stops what
nobody is left drawing from. `api::reconcile_wells` calls it at the four moments
that population changes — a kingdom opened, a plan opened, a plan finished, a
kingdom closed — which is what makes a server restart invisible to five agents
that had a database. Taking a turn and opening a shell call `services::require`,
which waits for a raise in flight and refuses if a promised well is missing; it
raises no container, but it *is* where `namespaces::net::open_wells` stands the
relay onto an isolated plan's own loopback — that relay belongs to one plan's
namespace, so it cannot be done by the per-scope pass.

A resource declares **what kind of thing it is** — `ResourceKind`, carrying what
that kind needs, which for the one kind there is (`docker`) is an image and a
volume. The split that follows from it is the one that matters: `services/mod.rs`
holds what is true of *sharing* — the reference count, the two levels,
`reconcile`'s invariant, the ledger — and `services/docker.rs` holds the
conversation with a daemon. There is no trait: one runtime behind a `dyn` proves
nothing, and an exhaustive `match` makes the compiler name every place a second
kind must decide something. See
[`shared-resources.md`](shared-resources.md#what-kind-of-thing-it-is-type).

A well is declared at one of **two levels**, and the level decides only which
file the declaration lives in:

| Level | File | Reached by | Registry key |
|---|---|---|---|
| a project | `<city>/.kingdom/services.toml`, committed | plans on that project | the city's key |
| the King's machine | `$FACTORY_HOME/services.toml`, never committed | plans on **every** project | `host` |

Everything downstream is a function of that key — the network `kingdom-<key>`,
the container `kingdom-<key>-<name>`, the `/24` hashed from it, the reference
count. So the second level cost a `Scope` type rather than a branch in six
places, and a host well is stopped when the last plan *anywhere* lets go.
`scopes_for` returns host first so a project's own declaration wins where the
two collide: the more specific statement is the one the project meant.

The plant & resources screen lists every well with the plans drawing from it,
which is what makes "isolated, yet still reaching the database" visible.

```mermaid
flowchart LR
  subgraph Plans["five plans, five namespaces"]
    P1["plan 1 :3000"]
    P2["plan 2 :3000"]
    P5["plan 5 :3000"]
  end
  W["mongo:7 @ 172.31.x.10:27017"]
  P1 --> W
  P2 --> W
  P5 --> W
  K["King's machine"] -->|"direct, via the bridge route"| W
  K -->|"slirp forwards"| Plans
```

The design turns on **one measurement**, taken from inside a real namespace:

| Probe | Result |
|---|---|
| namespace → container on a bridge (`172.17.0.2`, `172.31.77.10`) | **reachable** |
| namespace → host loopback (`127.0.0.1`, a published port) | **refused** |

`slirp4netns --disable-host-loopback` blocks `127.0.0.1` and *nothing else*, so
a Docker bridge is just another host route. The obvious design is therefore the
one that cannot work: publishing the container and pointing plans at
`127.0.0.1` is exactly the second line. Kingdom publishes **nothing** and gives
each service a fixed address on a per-scope network instead. The converse is
what lets a plan use the friendly address anyway: the loopback that is refused
is the **host's**, and the plan's own is empty and free, so Kingdom relays each
service onto it.

Seven things worth knowing:

- **The address is assigned, not allocated** — from the service's position in
  the manifest, which is what makes it knowable *before* the container exists,
  and therefore printable in the badge and reachable by the relay.
- **It is an IP, not a name.** Docker's DNS resolves service names only between
  containers on the same network; neither the host nor a plan's namespace can
  resolve `db`.
- **Plans find it at `localhost`, and nowhere else.** No environment variable is
  set for a shared resource: one address, learned one way. `services::address_for`
  is the single place that decides it, read by the system prompt, the ports
  badge and the resources screen alike.
- **An isolated plan is given `localhost`, not the IP** — `open_wells` stands a
  relay on `127.0.0.1:<port>` *inside that plan's namespace*. A plan on the
  machine's network keeps the IP, because binding its `127.0.0.1` would take the
  King's real port. Matched by **container**, not port number: two resources can
  want `:6379`, only one gets the loopback, and the other must not be sent into
  the first one's data.
- **A well's port is never forwarded back to the King.** Its relay listens
  inside the namespace, so `forwardable` drops it, or the ports badge would
  offer him a MongoDB socket to open in a browser tab.
- **Reference counted by plan id, not by an integer.** A plan closed twice
  cannot decrement twice and strand the four still using it. A test pins that.
- **Adopted on restart, not killed** — the one place this deliberately differs
  from `reclaim_previous`. A stale namespace is worthless; a stale database
  holds state. The container is stopped rather than removed and its named volume
  kept.

**The host needs nothing built.** `docker network create --subnet` installs a
host route via its own `br-*` interface, so the King can open the address
directly. An in-process TCP proxy was drafted for this and deleted: it re-solved
a problem the kernel had already solved.

**Not a sandbox**, the same admission `namespaces/` makes: a container Kingdom
starts is an ordinary container, visible to `docker ps`, and a plan can run
`docker` itself. **Docker missing is a refusal**, on the rule
`NetworkError::SlirpMissing` sets — a city that declares a database and silently
runs without one fails later in a way that reads as a bug in the project.

The `shopfront` realm is the rehearsal: one city, one MongoDB, and a real
runnable Node ledger for five agents to write to at once. Unlike every other
fixture its files are real code, because a claim about the network cannot be
tested with sized filler.

## Where state lives

Everything Kingdom records about itself lives in the King's own profile —
`~/.factory/`, or wherever `FACTORY_HOME` points — rather than inside the folder
he opened:

```
~/.factory/
  settings.json                  durable IDE settings: last kingdom, model, effort, isolation
  services.toml                  shared resources the King keeps for every project
  sources.toml                   where requests come from, and the triage model
  kingdoms/<key>/
    kingdom.json                 which root this folder is for
    plans/<plan-id>.json         one document per plan
    plans/<id>--<slug>.md        the plan itself, filed when its worktree goes
    items/WO-n.json              one document per work item
    requests/RQ-n.json           one document per request intake took in
    events.jsonl                 every item transition, appended
    evidence/WO-n/               check logs, kept after the worktree goes
    kaizen/K-n.json              one document per kaizen proposal
    archive/<plan-id>.patch      the work an archived plan set aside
  realms/<name>/                 the proving grounds
```

`services.toml` sits at the top rather than under `kingdoms/<key>/` because a
host well is offered to every kingdom the King opens — that is the whole
difference between it and a project's own. It also means a plan rehearsing
Kingdom itself declares and sees its own, since `tools::child_environment`
points such a plan at a `FACTORY_HOME` inside its workspace.

`<key>` is the folder's own name plus a hash of its resolved path, so two
projects both called `dev` do not share a drawer. It is derived and never
authoritative: `kingdom.json` holds the real root.

Cities are **not** stored — they are rescanned every open, because disk is their
source of truth. Plans are, because a plan owns a worktree and forgetting it
orphans real work.

**Why out here.** Which folder was last opened is the one fact that cannot be
read from inside a kingdom not yet opened, so it has nowhere else to live — and
that is what lets the server come up on the floor instead of the folder picker.
The rest followed it: a plan record is Kingdom's bookkeeping, not the user's
repository's, and `realms/` used to default to a *relative* path, so which
proving grounds existed depended on where the server was launched from.

A kingdom recorded under the old layout is migrated on open. It **copies** and
never deletes — a plan record is the one thing disk cannot tell us again, so a
bug in that path must be survivable.
