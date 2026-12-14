# AGENTS.md

Guidance for any agent (or human) working on **the Factory** (formerly Kingdom
IDE). Read this before writing code here. The references behind it live in
[`docs/`](docs); the factory's spec, mocks and dev plan are in
[`docs/factory/`](docs/factory).

> Keep this file well under **64 KB**. `MOST_GUIDANCE` in
> `crates/kingdom-app/src/llm/system_prompt.rs` discards a guidance file that
> does not fit, so an over-long AGENTS.md reaches no model at all.

## 1. What this product is

A **software factory**. Requests come in, each becomes a work order that agents
build on a line, and the user does quality control. It is not an editor with AI
in it and it does not show the user files: he steers with requests, review notes
and standards, not by typing code.

It exists because of a concrete failure: when several agents work across several
projects on one machine, they collide. Two bind port 3000. Two run `cargo build`
against the same target directory. One rewrites a file another is halfway
through reading. The work is individually fine and collectively broken.

It answers three questions, in priority order:

1. **What is every agent doing right now?**
2. **What shared resources are they holding, and who is blocked behind whom?**
3. **What needs my judgement, and is the evidence good enough to trust it?**

The guiding test:

> Does this make it easier for one person to know and steer what many agents
> are doing, and to trust what they ship?

A file tree fails that test. An andon that says "two work orders want port 3000;
here is the one-click fix" passes it.

The user's scarce resource is *judgement*, not keystrokes and not minutes. A
work order needs him or it does not; how long his review takes is never a
reason to skip it. Spend his attention only where a human decision changes the
outcome, and make the evidence good enough that it can.

## 2. Naming: factory words in the UI, standard names in the code

**The metaphor is presentation, not domain.** It belongs in everything the user
reads, and nowhere the compiler reads.

| Layer | Vocabulary |
|---|---|
| UI copy -- every string the user sees | **factory**: "Work order WO-212 stopped at verify" |
| CSS class names, `style/` | **factory** or plain: `.station`, `.unit`, `.andon` |
| Type names, functions, variables, modules | **standard**: `ToolCall`, `Permissions`, `Plan` |
| Doc comments and commit messages | **standard**: "the model", "a tool call", "the user" |

The reason is asymmetric cost. In the UI the metaphor is the product's voice and
costs a reader nothing. In the code it is a second vocabulary every reader must
learn before they can read a match arm.

The translation, in full (see `docs/factory/SPEC.md` section 3 for the types
the factory adds):

| Shown as | Called in code |
|---|---|
| a work order (today, one per plan) | `Plan`, `PlanId` |
| the floor | `components/factory/floor.rs` |
| a project | `City`, `CityId` |
| the opened folder | `Kingdom` |
| an action, a tool call | `ToolCall`, `ToolOutcome`, `Entry::Tool` |
| the agent | `Speaker::Assistant` |
| you, the user | `Speaker::User` |
| a helper agent, a sub-task | a subagent -- `Plan::spawned`, `SpawnedBy`, `subagents_of` |
| a request (typed) | a prompt -- `slug_for_prompt`, `PromptBar` |
| the work order's log | the conversation -- `Conversation`, `conversation.rs` |
| the browser view | the screencast -- `screencast.rs`, `BrowserView` |
| permissions, access | `Permissions::ReadOnly` / `Full` / `Review` |
| a pull-request review | `Permissions::Review`, `PullRequestReview`, `submit_review` |
| on this machine / a network of its own / a machine of its own | `Isolation::Shared` / `Isolated` / `Sealed` |
| a sandbox | `Sandbox` |
| a shared service | `ServiceSpec`, `RunningService`, `SharedService` |
| the plant (the screen) | `PlantStatus`, `components/factory/plant.rs` |
| shared resources (the screen) | `SharedResource`, `ResourceInventory`, `wells.rs` |
| the andon, a stop, a remedy | `ItemState::Stopped`, `StopKind`, `Remedy`, `stop.rs` |
| a lease, waiting behind someone | `LeaseBook`, `Leased`, `factory/leases.rs` |
| a line's autonomy, L0–L4; earning the next level | `Autonomy`, `autonomy::promotion`, `TrackRecord`, `Bar` |
| why this needs you | `autonomy::review_need`, `ReviewReason` |
| waiting for your go-ahead (L0) | `ItemState::Waiting` with `Gate.before` |
| an escape, the shipped ledger | `WatchOutcome::Escaped`, `factory/watch.rs`, `LedgerPage` |
| the metrics screen | `metrics::compute`, `MetricsPage` |
| standards & kaizen, a proposal, the retro | `KaizenProposal`, `kaizen::retro`, `factory/kaizen.rs` |
| the charter | `.factory/charter.md`, `charter.rs` |
| a proving ground (fixture) | `FixtureSpec`, `fixtures.rs` |
| a language | `Language` |

`Kingdom`, `City` and the `kingdom-*` crate names are historical code names and
stay until the crate rename (DEV-PLAN M0.7). Do not add new code named for the
kingdom; do not show the user the words king, court, decree, chamber or realm.

When you add a concept, name the type for what it is and let the view call it
what the user calls it. If you find yourself writing a glossary comment to
explain an identifier, that is the signal you named it for the UI.

## 3. Architecture

Rust end to end. Axum server, Leptos (WASM) browser UI, one shared domain crate.

```
crates/kingdom-core     Domain model. No I/O, no framework deps.
                        Compiles to BOTH native and wasm32.
crates/kingdom-app      Axum server + Leptos UI in one crate, split by
                        feature flag. Server functions, the agent loop,
                        tools, LLM providers, components.
crates/kingdom-browser  Headless Chrome over CDP (native only).
style/main.scss         All styling. `style/factory/` holds the shell and
                        the primitives the factory screens share.
```

Module-by-module detail is in [`docs/architecture.md`](docs/architecture.md).
How the agent loop works is in [`docs/agent-loop.md`](docs/agent-loop.md); a
plan can be given a network or a machine of its own
([`architecture.md`](docs/architecture.md#how-far-a-plan-is-walled-off)) and a
project or the user can declare shared resources it reaches
([`shared-resources.md`](docs/shared-resources.md)).

**Why one crate builds two targets.** `kingdom-app` compiles twice: natively
with `--features ssr` into the Axum server, and to `wasm32` with
`--features hydrate` into the browser bundle. A `#[server]` function is a real
HTTP call on the client and a direct call on the server, from **one** signature
— so there is no hand-written API client and no schema to keep in sync. Change a
field on `City` and both sides fail to compile together, rather than one side
failing at runtime in front of a user.

**Consequence to respect:** anything in `kingdom-core` must compile to wasm. No
`tokio`, no `std::fs`, no native-only crates. Server-only code goes in
`kingdom-app` behind `#[cfg(feature = "ssr")]`.

**Where state lives.** Everything the factory records about itself is in the
user's own profile — `~/.factory/`, or wherever `FACTORY_HOME` points — not
inside the folder he opened. A `~/.kingdom/` from before the pivot is moved
there once, on first start (`profile::migrate_home`), and every `FACTORY_*`
setting still reads its older `KINGDOM_*` name (`profile::env`):

```
~/.factory/
  settings.json                durable settings: last folder, model, effort, isolation, project filter
  services.toml                shared resources the user keeps for every project
  sources.toml                 where requests come from, and the triage model
  kingdoms/<key>/
    kingdom.json               which root this folder is for
    plans/<plan-id>.json       one document per plan
    items/WO-n.json            one document per work item
    requests/RQ-n.json         one document per request intake took in
    kaizen/K-n.json            one document per kaizen proposal
    plans/<id>--<slug>.md      the plan itself, filed when its worktree goes
    archive/<plan-id>.patch    the work an archived plan set aside
  realms/<name>/               the proving grounds
```

Projects are **not** stored — they are rescanned every open, because disk is their
source of truth. Plans are, because a plan owns a worktree and forgetting it
orphans real work. `store.rs` is the seam. The full reasoning, including the
`<city>/.kingdom/` division, is in
[`docs/architecture.md`](docs/architecture.md#where-state-lives).

## 4. Running it

```bash
cargo leptos serve      # build + serve at http://127.0.0.1:3000
cargo leptos watch      # same, with rebuild on change
```

**Over HTTPS, as an installed app.** Set `FACTORY_TLS_CERT` and
`FACTORY_TLS_KEY` (PEM; `mkcert factory.localhost` makes a trusted pair) and
the same port speaks TLS: open `https://factory.localhost:3000`, then "Install
app" in the browser. The manifest and icon are in `public/`; `tls.rs` is the
seam.

**Rehearse against a proving ground, not your dev folder:**

```bash
FACTORY_REALM=kingdom-mirror FACTORY_SANDBOX=1 cargo leptos watch
```

`FACTORY_REALM` opens that proving ground at boot, so the server comes up on a
populated floor rather than whichever folder was last opened — which matters under `watch`,
where every save restarts the server. It seeds on first use and is instant
thereafter. `FACTORY_SANDBOX=1` makes "I meant to open the fake one" a rule the
server enforces: any folder outside the sandbox root is refused. Both belong in
`.factory.env` (gitignored; copy `.factory.env.example`). The older
`KINGDOM_*` names and `.kingdom.env` still work.

```bash
cargo run -p kingdom-app --bin kingdom-seed -- --list
cargo run -p kingdom-app --bin kingdom-seed -- kingdom-mirror [--force]
```

To change the fake data, edit `crates/kingdom-core/src/mockdata/fixtures.rs` and
re-seed with `--force` — an already-standing proving ground is deliberately
left alone.
It is plain Rust, so a mistyped fixture fails to compile rather than at seed
time.

### The full check before you hand work back

Test it all with one command:

```bash
cargo test-all
```

That alias (`.cargo/config.toml`) is
`cargo test --workspace --no-default-features --features kingdom-app/ssr`, and
it is the *whole* native suite in one invocation: workspace feature unification
gives every crate the features its tests need, and `--no-default-features`
keeps the wasm-only `hydrate` out of a native build.

Three more lines round out the check, and each is the plain cargo command it
looks like:

```bash
cargo fmt --all
cargo clippy --workspace --all-targets --no-default-features --features kingdom-app/ssr
# `kingdom-app` compiles TWICE and no test builds the browser target:
cargo check -p kingdom-app --target wasm32-unknown-unknown --features hydrate --no-default-features
```

No test launches a browser by default, so the suite needs nothing installed. The
exception is opt-in: `cargo test -p kingdom-browser -- --ignored` launches a
real Chrome. The factory finds Chrome itself at runtime — `PATH`, the usual install
locations, or a Chromium that Playwright or Puppeteer already downloaded. Set
`FACTORY_CHROME_EXECUTABLE` only to override a wrong guess.

Two things that actually bite:

- **Always run `cargo fmt --all`, never `rustfmt` on a single file.**
  `cargo fmt` picks each crate's style edition from its manifest; a bare
  `rustfmt` does not, so a file it formats can come out dirty under the check.
- **A test must not read the process environment.** `tools::child_environment`
  pins `FACTORY_MODEL=mock` for a plan working in a checkout of this repository,
  so a test that reads that variable passes on your machine and fails inside
  the factory.
  `llm::catalogue::default_id` takes the preference as a parameter for exactly
  this reason; do the same rather than reaching for `std::env::var` in a
  decision you want to test.

### What a plan needs that the tests do not

The suite runs on a bare machine; *driving a real project* does not, and the gap
is invisible until a plan is halfway through a job:

- **A browser**, for the `browser_*` tools. Any Chrome or Chromium on `PATH`.
  On arm64, Google Chrome has no Linux build — Chromium is the native one.
- **`taskset`**, to hold that browser to its CPU ceiling. Almost always present
  (`util-linux`); without it a browser still runs, simply unconfined.
- **`slirp4netns`**, but only for a plan the user opens with a network of its
  own. Without it such a plan has no DNS, no crates.io and no git, so the factory
  refuses to open one and names the package instead of degrading. Nothing else
  needs it, and the default plan does not.
- **Docker**, but only for a project that declares shared services in
  `<project>/.kingdom/services.toml`, or a user who keeps his own in
  `~/.factory/services.toml`. The factory starts one container per service and
  hands its address to every plan that can reach it. Without a daemon such a
  project refuses to run rather than starting an agent that cannot reach its own
  database. Almost no project needs this and no test does.
- **The GitHub CLI (`gh`), logged in**, but only for the pull requests screen,
  issue intake and watching shipped work for a reopened issue or red CI (a
  `gh` that fails there is no signal, never an escape).
  The factory reads open pull requests through it and holds no token of its own;
  without it the screen says how to install it. `FACTORY_GH` overrides which
  `gh` runs. A review plan's own commands run with `gh` logged out and
  `git push` refused (see `tools::child_environment`), so no model ever writes
  to GitHub. The factory writes twice, each only on the user's press: finishing a
  plan that *fixes* a review's findings pushes one commit to the pull request's
  branch with plain `git push`, never forced (`worktree::push_fix`); and
  "File comments" → "Post" files the comments he ticked and edited as one
  review -- a comment, an approval or a request for changes, as he picks --
  through his `gh` (`github::post_review`).
- **Whatever the project itself needs to run.** That is the *project's*
  prerequisite, not the factory's, and the factory cannot install it.

None is checked up front on purpose — except `slirp4netns`, which *is* checked
before the plan opens, because "you asked for isolation and silently did not get
it" is a worse answer than a refusal. A plan that only reads and proposes needs
none of them, and refusing to start without them would be worse than the
diagnosis.

The browser cannot hand a server a real filesystem path, so the opening screen
asks the user to type one. A native folder picker would require shipping as a
desktop shell (Tauri) — a deliberate later decision, not an oversight.
