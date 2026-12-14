# Software factory: proposal

The proposed pivot of Kingdom IDE into a software factory. Requests come in,
agents work them through production lines, and you run quality control.

- [`research.md`](research.md): how teams build AI software factories today, with sources.
- [`SPEC.md`](SPEC.md): the product and implementation spec: concepts, flow,
  autonomy, verification, plant, metrics, data model, reuse map, build plan and
  open questions.
- [`DEV-PLAN.md`](DEV-PLAN.md): the build plan: milestones M0–M5 broken into
  PR-sized steps, with decisions, dependencies, testing and risks.
- [`mocks/index.html`](mocks/index.html): clickable HTML mocks. Open the file in
  a browser (or `python3 -m http.server -d docs/factory/mocks` and visit
  http://localhost:8000). Start with the five guided tours on the hub page.

The mocks are static and use fake data from `mocks/assets/data.js`. Nothing is
wired to the app.
