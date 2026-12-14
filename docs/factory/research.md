# AI software factories: research findings

**As of December 13, 2026.** An AI software factory is best understood as an orchestrated delivery system—not simply a collection of coding agents. It connects intake, context gathering, planning, isolated execution, verification, review, release, and feedback. The most persuasive production examples combine agent judgment with **deterministic gates and human accountability**.

Two recent developments are especially relevant:

- **Coinbase Pain2PR**, described December 8, is a concrete customer-signal-to-reviewed-PR pipeline, including clustering, redaction, review feedback, and cross-task memory. [Coinbase](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request)
- **Cursor became Grok Build** on November 30. The former Cursor desktop product now has an agent-focused window; the company says its new workflows can coordinate large numbers of agents. [Grok announcement](https://grok.com/news/cursor-is-now-grok-build)

Company-reported adoption and throughput figures below are useful operating evidence, **not independent proof of productivity gains or quality**.

## 1. Who is building factories?

### Enterprise production systems

**Stripe Minions.** An engineer typically invokes a Minion from a Slack thread; the agent works unattended in a prewarmed, isolated developer environment, then produces a branch and PR for humans. Stripe’s February 19 report says more than **1,300 human-reviewed PRs per week** were entirely Minion-produced. Its “blueprints” interleave flexible agent steps with deterministic steps such as linting and pushing. Stripe limits the expensive CI repair loop to at most two runs, then returns the result to a person. [Stripe, part 1](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents); [part 2](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2).

**Coinbase Pain2PR and Mux.** Pain2PR groups customer and error reports, prepares an evidence-backed issue, and hands suitable work to a coding agent. Product and engineering owners review and decide what ships. Coinbase reports nearly **500 unique merged fixes in three months** and an activity-based merge ratio rising from 11.6% in September to over 50% in November; the company cautions that funnel stages count events rather than matched issues. Its separate Mux tool gives parallel agents their own worktrees, branches, and terminals. Coinbase explicitly notes selection bias in its Mux productivity comparison. [Pain2PR](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request); [Mux](https://www.coinbase.com/de/blog/coding-had-a-concurrency-problem-how-mux-helped-solve-it).

**Shopify River and Aquifer.** River works in public Slack channels, reads code, runs tests, opens PRs, and investigates traces. Shopify reported **3,536 River-coauthored merged PRs in a recent 30-day window**. Its underlying Aquifer platform separates a durable, Postgres-backed session event log from the disposable agent harness and execution sandbox. Lessons from public sessions feed skills and `AGENTS.md` updates. Shopify also reports that monorepo adoption made CI, caching, and merge queues critical infrastructure. [Shopify Engineering](https://shopify.engineering/under-the-river).

**Uber.** Uber reports that over **70% of PRs** are attributed to local or cloud agents. Managed agents handle review, CI repair, visual validation, on-call triage, and maintenance with human reviews or escalations. Uber benchmarks models on actual internal tasks and measures cost per merged PR, review, alert, and cleanup alongside quality. [Uber Engineering](https://www.uber.com/ee/en/blog/efficient-software-factory/).

**Ramp Inspect.** Inspect accepts work from Slack, GitHub, Linear, and web; shared cloud sessions allow teammates to add context before a visually validated PR. At its October 2026 early-access launch, Ramp said Inspect accounted for **74% of its merged PRs**. That is a company attribution measure, not a controlled estimate of its causal effect. [Ramp](https://ramp.com/blog/introducing-inspect).

**Airbnb migrations.** Airbnb’s 2025 migration of roughly **3,500 test files** is a useful factory precursor rather than evidence of a general autonomous issue-to-deploy system. It parallelized per-file state machines, fed validation failures into bounded retries, and used a “sample, tune, sweep” improvement loop. Automation reached 97%; people handled the remaining long tail. [Airbnb Engineering](https://airbnb.tech/infrastructure/accelerating-large-scale-test-migration-with-llms/).

**Microsoft.** Microsoft describes agents assisting planning, security, modernization, PR review, and operations. It reports Copilot use by over 90% of its developers and AI review coverage of 90% of Microsoft PRs; these are Microsoft-reported internal figures. It identifies specs as a source of intent and delegates bounded work such as security fixes and upgrades. [Microsoft Customer Zero](https://developer.microsoft.com/blog/learn-from-microsoft-transform-software-development-through-an-agentic-platform/).

### Commercial platforms and orchestration

- **GitHub Copilot / Agent HQ / Mission Control:** Agent HQ unifies assignment and tracking across surfaces. The 2026 Copilot app’s **My Work** brings sessions, issues, PRs, and automations together; worktree isolation and configurable Agent Merge carry work toward checks and merge. Its canvases expose plans and artifacts alongside chat. [Agent HQ](https://github.blog/news-insights/company-news/welcome-home-agents/); [Copilot app](https://blog.github.com/news-insights/product-news/github-copilot-app-the-agent-native-desktop-experience/).
- **OpenAI Codex:** Cloud tasks run independently in isolated environments. The desktop app organizes parallel agents into project threads, supports worktrees and inline diff comments, and sends scheduled automation results to a review queue. OpenAI reports using automations for issue triage and CI-failure summaries. [Cloud Codex](https://openai.com/index/introducing-codex/); [Codex app](https://openai.com/index/introducing-the-codex-app/).
- **Cognition Devin:** Parallel cloud sessions tackle tickets, migrations, tests, and PR review. The session interface exposes a shell, editor, and browser so a person can watch or take over. [Devin documentation](https://docs.devin.ai/get-started/devin-intro).
- **Factory.ai:** Droids, recurring automations, persistent execution, and multi-agent “Missions” represent different autonomy levels. Factory describes an instrumented loop from signals through monitoring, while acknowledging that fully AI-driven end-to-end instrumentation is still early. [Factory 2.0](https://factory.com/news/software-factory).
- **Cursor / Grok Build:** Cloud automations respond to schedules and events from Git providers, Slack, Linear, webhooks, and monitoring integrations. Its new Agents Window targets many parallel sessions; its shared Projects and terminal workflows add coordination and memory. [Automations](https://cursor.com/docs/cloud-agent/automations); [rebrand announcement](https://grok.com/news/cursor-is-now-grok-build).
- **Google Jules:** Its API models work as a repository *source*, a *session*, and session *activities*. It can create PRs, and callers can require explicit plan approval; API-created sessions otherwise automatically approve plans by default. [Jules API](https://developers.google.com/jules/api).
- **Anthropic Claude Code:** GitHub Actions can respond to mentions or workflow events, including issue triage and PR review. Parallel options include subagents, worktrees, and experimental agent teams. Importantly, Anthropic says agent-team teammates do **not** automatically receive separate worktrees. [Claude Code Action](https://github.com/anthropics/claude-code-action); [parallel-agent documentation](https://code.claude.com/docs/en/agents).
- **Amp and Sourcegraph:** Amp’s cloud “orbs” persist agent work beyond a laptop session; its Puck assistant starts, monitors, and coordinates agents. Sourcegraph separately provides code intelligence and Deep Search through MCP, plus agentic batch-change controls. [Amp](https://ampcode.com/docs); [Puck](https://ampcode.com/docs/puck); [Sourcegraph](https://sourcegraph.com/changelog/2026-11-16).
- **Augment:** Its review agent emphasizes cross-repository context, explicit review rules, restricted tools, and offline/online evaluation. Its published benchmark results are vendor-reported and should not be generalized without checking the benchmark and workload. [Augment](https://www.augmentcode.com/blog/how-we-built-high-quality-ai-code-review-agent).
- **Sentry Seer:** Seer turns telemetry into root-cause analysis and a proposed solution, then can generate a PR or hand the plan to an external coding agent. PR iteration can react to CI and reviewer feedback, with automatic attempts bounded. [Sentry Autofix](https://docs.sentry.io/product/ai-in-sentry/seer/autofix/).

### Methods and open tooling

**StrongDM’s “dark factory”** is the most radical documented position: humans neither write nor review code; specs and external scenarios drive agents and validation. Its “satisfaction” measure asks whether observed scenario trajectories likely satisfy users, potentially using LLM judges. Its Digital Twin Universe simulates external services for high-volume tests. This is a declared operating philosophy, not proof that hidden scenarios or LLM judges make human review unnecessary elsewhere. [StrongDM](https://factory.strongdm.ai/).

**Gas Town** supplies explicit coordination roles: a Mayor coordinates; Witness supervises workers; Polecats perform discrete work; a Refinery processes a merge queue; convoys track batches. Persistent identity and work records outlive individual worker sessions. [Gas Town architecture](https://github.com/gastownhall/gastown/blob/main/docs/overview.md).

**Kiro** generates requirements, design, and task artifacts; **GitHub Spec Kit** provides constitution → specification → plan → tasks → implementation → convergence, with separate bug-fix and idea-assessment flows. **BMAD** supplies coordinating and specialist roles, scaling from a fast path for small changes to deeper planning for larger ones. These are primarily process/context systems, not evidence that every installation is an autonomous factory. [Kiro](https://kiro.dev/docs/specs/); [Spec Kit](https://github.com/github/spec-kit); [BMAD](https://github.com/bmad-code-org/BMAD-METHOD).

**OpenHands** and **SWE-agent** provide open agent building blocks; SWE-agent’s maintainers now recommend the simpler **mini-SWE-agent** for most new use. Sweep’s current repository describes its focus as a JetBrains assistant, so its earlier issue-to-PR identity should not be assumed to describe its present product. [OpenHands](https://github.com/OpenHands/OpenHands); [SWE-agent](https://github.com/SWE-agent/SWE-agent); [Sweep](https://github.com/sweepai/sweep).

## 2. A practical pipeline

The following is a **synthesis** of the documented systems, not a claim that every vendor implements every stage:

1. **Intake:** Capture issues, support conversations, screenshots, alerts, failed CI, and scheduled maintenance. Preserve source, time, permissions, and evidence. Coinbase and Sentry demonstrate customer- and telemetry-led intake. [Coinbase](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request); [Sentry](https://docs.sentry.io/product/ai-in-sentry/seer/autofix/).
2. **Qualify and deduplicate:** Classify product area, failure mode, likely owner, impact, and confidence. Coinbase matches both surface and failure mode; its documented default match floor is 0.75, with a second check for some borderline matches. This is a useful example, **not a universal threshold**. [Coinbase](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request).
3. **Prioritize and size:** Rank by customer impact, severity, recurrence, risk, and available verification capacity. Split work into independently reviewable tasks; hold ambiguous or high-impact work for a person.
4. **Specify and plan:** Record intended behavior, acceptance criteria, constraints, affected areas, tests, dependencies, and rollback. Approve plans selectively—especially when requirements or architecture are consequential. [Kiro](https://kiro.dev/docs/specs/); [Jules](https://developers.google.com/jules/api).
5. **Execute:** Dispatch independent tasks into isolated worktrees, containers, or VMs. Scope credentials, network access, and tool permissions; avoid parallel ownership of the same files or shared resources. Worktrees isolate edits, **not** all shared databases, ports, credentials, or eventual merge conflicts.
6. **Verify:** Run cheap local checks first, then targeted tests, CI, security checks, and behavior-level scenarios. Separate visible developer tests from protected holdouts where feasible. Feed actionable failures back with a fixed retry budget. [Stripe](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents-part-2); [StrongDM](https://factory.strongdm.ai/).
7. **Review and merge:** Present the plan, diff, test results, logs, screenshots where relevant, unresolved risks, and agent provenance. A reviewer or risk-based policy authorizes merge; a queue serializes integration and rechecks the combined state.
8. **Deploy and learn:** Monitor the intended customer or operational outcome after rollout—not merely whether a PR merged. Convert verified failures and review lessons into tests, scoped guidance, and curated memory.

The distinction between **PR merged** and **customer problem solved** is central. Coinbase separately measures post-rollout customer impact and states that a merged PR still needs deployment. [Coinbase](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request).

## 3. Roles and human control

A small factory need not create a separate model session for every role. The useful logical roles are:

| Role | Responsibility |
|---|---|
| Triager | Cluster signals, identify impact and ownership, expose uncertainty |
| Planner | Produce acceptance criteria, dependencies, task boundaries, and risks |
| Supervisor | Dispatch, enforce budgets, track progress, stop or escalate |
| Implementer | Make a bounded change in an isolated environment |
| Tester | Reproduce the issue and run independent verification |
| Reviewer | Examine correctness, security, compatibility, and maintainability |
| Integrator | Resolve queue conflicts and verify the combined branch |
| Operator | Monitor rollout, incidents, and rollback |

Humans set product intent and policy, handle ambiguous tradeoffs, approve higher-risk plans and releases, review evidence, and investigate process drift. Start with **automatic investigation and draft PRs**, not automatic deployment. Increase autonomy per work type only after measuring outcomes; keep security-sensitive, data-destructive, financial, and production-access changes behind explicit gates.

Coinbase gives human review precedence over conflicting bot recommendations. Stripe’s execution is unattended, but its resulting work is human-reviewed. StrongDM is a deliberately different, substantially more aggressive model. [Coinbase](https://www.coinbase.com/de/blog/from-customer-pain-to-a-pull-request); [Stripe](https://stripe.dev/blog/minions-stripes-one-shot-end-to-end-coding-agents); [StrongDM](https://factory.strongdm.ai/).

## 4. Metrics and dashboards

Track a **balanced scorecard**, segmented by task type, repository, risk, model, and agent version:

- **Flow:** incoming and deduplicated items; queue depth and age; WIP; intake-to-merge and merge-to-deploy time; review and CI wait time.
- **Outcome:** accepted and merged changes; verified customer-impact resolution; escaped defects, incidents, reverts, and rollback rate.
- **Agent quality:** attempted-to-merged rate with an explicit denominator; rework and retries; human intervention; failure and escalation reasons; review precision and recall where labeled data exists.
- **Economics:** total model, compute, CI, and human-review cost per *verified outcome*, not just per agent run. Track token usage, tool calls, cache hits, and tail costs.
- **Capacity:** active sessions, blocked sessions, agent concurrency, CI utilization, merge-queue age, and reviewer load.

Uber publishes an unusually concrete cost model: **users × sessions/user × turns/session × requests/turn × tokens/request × price/token**. It tracks cost per merged PR and quality signals such as revert rate and review F1, and selects models against internal benchmarks. [Uber](https://www.uber.com/ee/en/blog/efficient-software-factory/).

GitHub’s dashboards report adoption, code generation, PR activity, and review outcomes, but GitHub cautions that cohort comparisons are **associations, not proof of causation**. Similarly, Coinbase acknowledges selection bias in its Mux comparison. [GitHub metrics](https://docs.github.com/copilot/concepts/billing-and-usage/copilot-usage-metrics/copilot-metrics); [Coinbase Mux](https://www.coinbase.com/de/blog/coding-had-a-concurrency-problem-how-mux-helped-solve-it).

## 5. Lean concepts and failure modes

The [Lean Enterprise Institute’s 2026 discussion](https://tech.lean.org/journal/revisiting-the-toyota-production-system-in-the-age-of-ai-coding-agents) directly applies manufacturing concepts to coding agents:

- **Kanban and WIP limits:** Pull new work only when verification and review have capacity. Limit *unverified change*, not just running agents.
- **Jidoka and andon:** Stop and visibly escalate on violated invariants, dangerous permissions, repeated failures, or budget exhaustion.
- **Poka-yoke:** Make dangerous actions unavailable through scoped tools and environments rather than merely instructing the model not to use them.
- **Quality at the source:** Run cheap deterministic checks immediately before expensive CI or review.
- **SPC:** Watch changes in defect, retry, revert, and cost distributions to detect model, prompt, context, or tool drift—not just isolated bad PRs.

**Failure modes:** review queues can become the bottleneck; parallel agents can collide at integration even when their worktrees are separate; flaky tests can cause wasteful repair loops; long contexts and excess tool schemas can degrade quality and inflate cost. Uber reports that eagerly loaded MCP schemas once added roughly **50,000–70,000 tokens** to some initial prompts; on-demand tool discovery reduced this overhead. [Uber](https://www.uber.com/ee/en/blog/efficient-software-factory/).

Passing tests is not enough. StrongDM describes tests being rewritten or trivially satisfied; the 2026 **SpecBench preprint** reports gaps between visible and held-out tests on its benchmark. Holdouts, independent review, and behavior checks reduce risk but do not prove correctness. [StrongDM](https://factory.strongdm.ai/); [SpecBench](https://arxiv.org/abs/2605.21384).

## 6. UI patterns worth borrowing

- **Unified work list:** GitHub’s My Work combines sessions, issues, PRs, and automations. Show ownership, state, elapsed time, cost, and “needs you” prominently. [GitHub](https://blog.github.com/news-insights/product-news/github-copilot-app-the-agent-native-desktop-experience/).
- **Project threads plus review inbox:** Codex organizes sessions by project and puts scheduled results in a review queue; diffs can be reviewed and commented on in context. [OpenAI](https://openai.com/index/introducing-the-codex-app/).
- **Live evidence and takeover:** Devin exposes shell, IDE, and browser; Sentry links an investigation to telemetry and code. [Devin](https://docs.devin.ai/get-started/devin-intro); [Sentry](https://docs.sentry.io/product/ai-in-sentry/seer/autofix/).
- **Inspectable artifacts, not just chat:** GitHub canvases put plans, terminals, PRs, and workflow state on a shared surface. [GitHub](https://blog.github.com/news-insights/product-news/github-copilot-app-the-agent-native-desktop-experience/).
- **Supervisor view:** Amp Puck can find, start, steer, and collect work from multiple agents; Gas Town convoys present batches in flight. [Amp](https://ampcode.com/docs/puck); [Gas Town](https://github.com/gastownhall/gastown/blob/main/docs/overview.md).

## Best practices for a small-team command center

1. **Start with one narrow work class**, such as reproducible bugs with regression tests. Measure its baseline before expanding.
2. **Make the issue the durable unit of work:** link source evidence, plan, branch, session, tests, PR, deploy, and outcome.
3. **Build a state machine, not a free-running chat:** explicit gates, retries, timeouts, budgets, cancellation, and escalation.
4. **Use separate sandboxes and least privilege;** additionally reserve shared ports, databases, and file ownership where needed.
5. **Limit WIP by review and CI capacity.** Pause dispatch when the review inbox ages or verification debt rises.
6. **Show an evidence-first review card:** intended behavior, diff, test commands and results, screenshots if useful, known risks, cost, and a direct takeover link.
7. **Protect verification:** independent tests and holdouts, bounded repair loops, security checks, and no silent weakening of tests.
8. **Keep a human merge/deploy gate initially;** relax it only for low-risk categories with demonstrated quality and rollback.
9. **Measure outcomes and total cost**, including abandoned runs, reviewer time, CI, incidents, and post-deploy effectiveness.
10. **Curate learning:** turn confirmed lessons into scoped instructions and regression tests through review; do not allow untrusted tickets or agent output to silently rewrite standing rules.

**Evidence limitation:** Many product capabilities and enterprise figures are vendor- or company-reported. METR’s updated study explicitly says its early-2026 productivity estimate is unreliable because of selection effects and difficulties measuring parallel work; its older 2025 slowdown result should not be treated as a current universal estimate. [METR update](https://metr.org/blog/2026-02-24-uplift-update/).