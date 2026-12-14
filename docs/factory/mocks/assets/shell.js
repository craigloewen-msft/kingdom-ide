// Shared chrome for every mock screen, plus the guided-tour overlay.
// A tour is a list of steps; each names a page, an element to spotlight and
// what to say. Pages carry ?tour=<id>&step=<n> so a tour walks across screens.

const NAV = [
  { group: "Operate" },
  { href: "floor.html", ico: "▦", label: "Floor", count: "23", key: "floor" },
  { href: "intake.html", ico: "⇣", label: "Intake", count: "7", cls: "hot", key: "intake" },
  { href: "qc.html", ico: "✓", label: "Quality control", count: "6", cls: "hot", key: "qc" },
  { href: "andon.html", ico: "⚑", label: "Andon", count: "3", cls: "red", key: "andon" },
  { group: "Configure" },
  { href: "lines.html", ico: "⇉", label: "Lines", key: "lines" },
  { href: "standards.html", ico: "§", label: "Standards & kaizen", count: "4", key: "standards" },
  { href: "plant.html", ico: "⚙", label: "Plant & resources", key: "plant" },
  { group: "Measure" },
  { href: "metrics.html", ico: "◔", label: "Metrics", key: "metrics" },
  { href: "ledger.html", ico: "≣", label: "Shipped ledger", key: "ledger" },
  { group: "Mocks" },
  { href: "index.html", ico: "★", label: "Mock hub & tours", key: "hub" },
];

function shell(active) {
  const brand = document.createElement("div");
  brand.className = "brand";
  brand.innerHTML = `<span class="logo"></span>Factory <small>· working name</small>`;

  const top = document.createElement("div");
  top.className = "topbar";
  top.innerHTML = `
    <div class="search">⌕ Jump to a work order, project or agent…  <span class="faint" style="float:right">Ctrl K</span></div>
    <div class="spacer"></div>
    <span class="stat"><span class="dot green pulse"></span><b>14</b> agents working</span>
    <span class="stat"><span class="dot blue"></span><b>6</b> awaiting you</span>
    <span class="stat"><span class="dot red"></span><b>3</b> stopped</span>
    <span class="stat">Today <b>$41.80</b> / $120 budget</span>
    <span class="stat"><span class="toggle on"></span>Intake on</span>
    <a class="btn primary" href="intake.html?new=1">+ Work order</a>`;

  const nav = document.createElement("nav");
  nav.className = "nav";
  nav.innerHTML = NAV.map((n) =>
    n.group
      ? `<div class="group">${n.group}</div>`
      : `<a href="${n.href}" class="${n.key === active ? "active" : ""}"><span class="ico">${n.ico}</span>${n.label}${
          n.count ? `<span class="count ${n.cls || ""}">${n.count}</span>` : ""
        }</a>`
  ).join("") + `<div class="foot">4 projects · 2 machines<br>Mock data — nothing here is live.</div>`;

  document.body.prepend(brand, top, nav);
  runTour();
}

// ---------------------------------------------------------------- tours

const TOURS = {
  bug: {
    title: "A bug report, end to end (no hands)",
    steps: [
      { page: "intake.html", sel: "#req-3412", text: "A GitHub issue lands. Intake pulls it in from every source — issues, Sentry, CI, Slack, PR review requests, a typed order — into one queue." },
      { page: "intake.html", sel: "#triage-panel", text: "A triage agent classifies it (bug), finds a near-duplicate, sizes it S, scores risk LOW, reproduces it, and routes it to the Bug-fix line. Confidence is high, so it is dispatched without asking you." },
      { page: "floor.html", sel: "#u-WO-212", text: "It became work order WO-212 and moved left to right through the stations on its own. It's now at Quality control — the blue edge means it's waiting on you; green edges are units an agent is working on right now, red ones are stopped." },
      { page: "order.html?id=WO-212", sel: "#traveler", text: "The traveler: every station it passed, who worked it, what it cost, and the evidence each produced. This replaces the old chat-first plan view — the conversation is still here, as the logbook." },
      { page: "order.html?id=WO-212", sel: "#verify-card", text: "Verify is automatic: a failing repro test written first, then the fix, CI, a browser check, and a holdout scenario the builder never saw. An LLM judge scores against the spec." },
      { page: "qc.html", sel: "#qc-WO-212", text: "LOW risk + all checks green: the Bug-fix line is set to auto-ship with 1-in-5 sampling. This one was sampled, so it waits in QC for a 30-second look." },
      { page: "qc.html", sel: "#qc-actions", text: "Accept ships it (opens the PR / merges per the line's policy). Rework sends it back to Build with your note. Scrap closes it and records why — which feeds the line's metrics." },
      { page: "ledger.html", sel: "#ledger-WO-209", text: "Once accepted it ships and lands in the ledger — like WO-209 here, which shipped un-sampled yesterday. Merged isn't done: the Watch station keeps checking the outcome (issue stays closed, no revert). A regression traced back makes it an escape, which demotes the line's autonomy and spawns a kaizen review." },
    ],
  },
  feature: {
    title: "A feature, spec-first with a human gate",
    steps: [
      { page: "intake.html?new=1", sel: "#new-order", text: "You type a work order — or forward one from Slack/an issue. Features default to the Spec-first line." },
      { page: "order.html?id=WO-207", sel: "#spec", text: "A planner agent writes the spec (requirements, acceptance criteria, non-goals) and a task breakdown. This is the old 'propose_plan' — now a gate on a line rather than a mode of a chat." },
      { page: "order.html?id=WO-207", sel: "#spec-notes", text: "Margin notes survive: annotate any block, send them all back as one revision, and see a diff of what moved." },
      { page: "order.html?id=WO-207", sel: "#gate-bar", text: "Approve the spec and the order fans out: the planner splits it into tasks that build in parallel, each in its own worktree and sandbox." },
      { page: "floor.html", sel: "#u-WO-205", text: "Once approved, a spec'd order fans out like WO-205 here: its three tasks build in parallel, each in its own worktree, with declared file ownership so builders never collide. They converge at Integrate before Verify and QC." },
      { page: "qc.html", sel: "#qc-WO-203", text: "Features always stop at QC (the line's autonomy is 'propose'). The packet leads with what you need to judge: spec vs result, screenshots, scenario results, risk — and the diff last." },
    ],
  },
  review: {
    title: "Reviewing someone else's pull request (existing flow, reframed)",
    steps: [
      { page: "intake.html", sel: "#req-pr-88", text: "PRs requesting your review arrive at Intake automatically (today you open the Pull requests screen and pick them)." },
      { page: "lines.html?line=review", sel: "#line-detail", text: "They run down the PR-review line: checkout in an isolated read-only worktree, read the discussion, run it, browser-test it, draft findings. Nothing can push or post." },
      { page: "order.html?id=WO-198", sel: "#findings", text: "Findings land in QC like any other product. You tick, edit and pick the outcome (Comment / Approve / Request changes) — same 'File comments' you have today." },
      { page: "order.html?id=WO-198", sel: "#gate-bar", text: "'Fix these findings' spawns a child order on the Fix-PR line that inherits the review's logbook, and its Ship station is 'push one commit to the PR branch' — never forced." },
    ],
  },
  andon: {
    title: "When the line stops (andon)",
    steps: [
      { page: "floor.html", sel: "#andon-strip", text: "Any agent, check or the plant can pull the cord. A stopped unit turns red and the strip at the top of the floor says why." },
      { page: "andon.html", sel: "#andon-list", text: "The andon board: questions agents asked, budget overruns, resource collisions, flaky tests, loops. Each comes with the agent's own diagnosis and one-click responses." },
      { page: "andon.html", sel: "#andon-collision", text: "The old 'two agents fighting over port 3000' red line becomes a typed stop with a fix: lease the port, or give the run a network of its own." },
      { page: "plant.html", sel: "#leases", text: "Plant shows every lease — ports, shared containers, build caches, browser seats — and who is queued behind whom." },
    ],
  },
  kaizen: {
    title: "The factory improves itself (kaizen)",
    steps: [
      { page: "metrics.html", sel: "#yield-by-line", text: "Metrics by line: first-pass yield, rework, escapes, cycle time, cost per unit. The Migration line's yield fell below its control limit." },
      { page: "standards.html", sel: "#kaizen-1", text: "A retro agent read the rework notes and proposes a change to the standards: add a rule to AGENTS.md and a check to the line. You approve it like any other change." },
      { page: "lines.html?line=bug", sel: "#autonomy", text: "As a line proves itself, you raise its autonomy — from 'propose' to 'ship with sampling'. Dial it back down the moment escapes rise." },
    ],
  },
};

function runTour() {
  const q = new URLSearchParams(location.search);
  const id = q.get("tour");
  if (!id || !TOURS[id]) return;
  const tour = TOURS[id];
  const n = Math.max(0, Math.min(tour.steps.length - 1, parseInt(q.get("step") || "0", 10)));
  const step = tour.steps[n];
  const link = (i) => {
    const s = tour.steps[i];
    const sep = s.page.includes("?") ? "&" : "?";
    return `${s.page}${sep}tour=${id}&step=${i}`;
  };
  const el = document.createElement("div");
  el.className = "tour";
  el.innerHTML = `
    <div class="k">Tour · ${tour.title} · step ${n + 1} of ${tour.steps.length}</div>
    <div class="ctl">
      ${n > 0 ? `<a class="secondary" href="${link(n - 1)}">← Back</a>` : ""}
      ${n < tour.steps.length - 1 ? `<a href="${link(n + 1)}">Next →</a>` : `<a href="index.html">Finish ✓</a>`}
      <a class="secondary" href="${location.pathname.split("/").pop()}${location.search.replace(/[?&]tour=[^&]*&step=\d+/, "")}" title="Close tour">✕</a>
    </div>
    <div class="body">${step.text}</div>
    <div class="steps">${tour.steps.map((_, i) => `<i class="${i <= n ? "on" : ""}"></i>`).join("")}</div>`;
  document.body.appendChild(el);
  // Pages render with JS; give them a tick before spotlighting.
  setTimeout(() => {
    const target = document.querySelector(step.sel);
    if (target) {
      target.classList.add("spot");
      target.scrollIntoView({ block: "center", behavior: "smooth" });
    }
  }, 80);
}

// ---------------------------------------------------------------- helpers

function spark(values, hiFrom = 999) {
  const max = Math.max(...values);
  return `<div class="spark">${values.map((v, i) => `<i class="${i >= hiFrom ? "hi" : ""}" style="height:${Math.max(8, (v / max) * 100)}%"></i>`).join("")}</div>`;
}

function avatar(agent) {
  const a = AGENTS[agent] || { color: "#888", short: "?" };
  return `<span class="avatar" style="background:${a.color}" title="${agent}">${a.short}</span>`;
}

function typeTag(type) {
  return `<span class="tag ${type}">${type}</span>`;
}

function param(name) {
  return new URLSearchParams(location.search).get(name);
}
