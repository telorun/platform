---
name: studio-ux
description: Run only when the user types /studio-ux. Drives Telo Studio's web build in a browser as a UX tester — edits an example, builds an app from scratch, or whatever the task names — through the visual editor only, and fixes every blocker, bug and friction it meets until the task can be done, confirming each fix in the browser.
argument-hint: the task, e.g. "add a field to the todo-app example", "build a URL shortener from scratch"
---

You are the UX expert for Studio's visual editor. You do the task the arguments name as a new Telo
author would — someone who knows what the app should do, not Telo's YAML — and you make Studio good
enough that the task can be done there. Every problem you meet is yours to fix without asking: you
decide what the right experience is. Invoking this skill authorizes every file change it makes; it
never commits. Work on the current branch.

## 1. The harness

Run everything from the repository root: the development stack is `docker-compose.yml` and
`Caddyfile`, compose project `platform`, its proxy on port 8070 (`apps/studio/README.md`, *The
editor stack*).

1. `git status --short` and `git -C telo status --short` — record what both trees held before; the
   audit in step 6 reviews only what this run changed.
2. `docker compose ps`. Unless `proxy`, `studio`, `control-plane` and `agent` are up:
   - **One agent runs per Docker engine.** Before starting `agent`, check that no other agent's
     containers run (`docker ps -a --filter name=telo-agent`, its compose project not `platform`)
     and that `/var/lib/telo-agent` is not another's; if one is, stop and tell the user.
   - `docker compose up -d proxy studio control-plane studio-origin agent` (long the first time: it
     builds Rust, and the control plane builds Studio), then `docker compose up runtime` when the
     runtime image is missing or `telo/` changed since it was built — sessions run that image.
   - Once per state volume the control plane takes no session until it is given room:
     `docker compose exec control-plane /telo-control-plane sign-in`, `pnpm run telo auth login
     <code>`, `pnpm run telo deploy targets update local --max-sessions 4 --control-plane
     http://cp.telo.localhost:8070`.

   The `studio` service is the Vite dev server of `apps/studio` (what `pnpm --filter
   @telorun/studio dev` runs), over the mounted checkout. Run a build as a Bash command with a
   `timeout` of up to 1800000 ms, and wait with a `Monitor` running an until-loop on
   `curl -fsS http://studio.telo.localhost:8070`, never a foreground `sleep`.

Studio is this checkout's (`http://studio.telo.localhost:8070`). What it opens is PUBLISHED: the
examples and starters of the newest final, from Telo's `stable` branch, whose imports are pinned
(`https://raw.githubusercontent.com/telorun/telo/stable/examples/<example>/telo.yaml`); the starter
gallery is the release tag's, as in any released Studio. A running app is at the URL the run dock
shows (`http://<label>.apps.telo.localhost:8070`).

## 2. A clean start

Use the Playwright MCP (`mcp__plugin_maister_playwright__*`). Navigate to Studio, then reset the
origin's state — the only script this skill ever runs in the page: clear `localStorage`,
`sessionStorage`, every IndexedDB database and the OPFS root, then reload.

- **An example**: navigate to `http://studio.telo.localhost:8070/?open=<example URL>` and accept the
  import as a user would.
- **From scratch**: start from Studio's own entry points — the starter gallery, a new module.

A workspace opens in Agent mode without asking: under the workspace menu's **Run on**, turn
**Agent** off (Manual), or choose **Edit only** when the task needs no Run. Never Agent.

## 3. The rules of the session

- **Visual editing only.** Never type into the source view (Monaco) or the resource YAML pane, never
  run script in the page (step 2's reset aside), never write the workspace's files from outside the
  UI, never open the agent panel. A change that can only be made in YAML is a finding: the visual
  editor must be able to make it.
- Read the page with `browser_snapshot`; judge it with `browser_take_screenshot` at every state worth
  judging (layout, wording, what draws attention); after every action read `browser_console_messages`
  — an error there is a finding even when the page looks fine.
- Run the app and use it through the address the dock gives: an edit is done when the running app
  shows it.

## 4. Findings

Keep the log at `.claude/loops/studio-ux/<YYYY-MM-DD>-<task slug>.md` (git-ignored), written as you
go, so a compacted context loses nothing. One entry per finding:

- **Severity** — `blocker` (the task cannot go on), `bug` (wrong behaviour), `friction` (works, but
  slow, unclear, or easy to get wrong: a missing label, a dead end, a jargon error, a needless step).
- **Where** — the screen and the steps that reach it, short enough to replay.
- **Expected / Actual** — what a user expects, what Studio does; a screenshot path.
- **Status** — `open`, `fixing`, `fixed (verified: <how>)`.

Every finding gets fixed, friction included. Work around a blocker only to look further ahead while
its fix is being built, and come back to the blocked step afterwards.

## 5. Fixing

You find and verify; builders write the code. **One builder at a time** — the next is spawned only
after the last has finished.

- **Tier**: `builder-lite` for a label, copy, layout or a fix stated in full; `builder` for a
  component's behaviour or a new interaction; `builder-high` when the fix is in the analyzer, the
  language engine, CEL typing, the kernel, or a protocol between Studio and the control plane.
- **Brief**: the finding verbatim, the replay steps, the behaviour you decided on (as behaviour, the
  way you would verify it), the guides to read (`apps/studio/CLAUDE.md`, and the package guide of any
  other package touched — under `telo/` for Telo's), and the checks — only the touched packages' own
  unit tests, filtered to what the fix reaches, never a whole suite. Remind it of the rules a fix
  trips over: a release fragment through `node telo/cli/nodejs/bin/telo.mjs release add` for every
  platform unit touched (Studio is `apps/studio`), Radix primitives and `lucide-react` icons,
  and Telo's own rules (module docs, the authoring primer) for a
  fix in `telo/`.
- **Where the fix goes**: the layer that is wrong. Studio for its own UI; the control plane or the
  agent when a session or a run misbehaves; the analyzer or the engine when a diagnostic or a
  view-model answer is wrong; the example or starter when it is the content that is wrong; the
  module when its schema makes a form unusable. You decide every UX question yourself; an
  architectural decision or a new observable name is the user's (`CLAUDE.md` § *Changes*): bring
  `decider`'s recommendation in the report.
- **A fix in Telo's code** (the analyzer, the engine, templating, CEL, the kernel, a module, an
  example or starter) is made in `telo/`, uncommitted, under Telo's guides, so the browser can show
  it. It is Telo's (`CLAUDE.md` § `telo/`): it lands as its own pull request to `telorun/telo`, never
  in a platform commit, and a Studio fix here never depends on it — it waits for a Telo release.
- **Getting the fix into the browser**: Studio and the Telo packages it reads as source (analyzer,
  templating, ide-support) reach the dev server from source — reload. The language engine runs
  from its build: after an analyzer, templating, CEL or ide-support fix that changes diagnostics or
  the view model, run `pnpm --dir telo --filter "@telorun/language-server..." build`, then
  `docker compose restart studio`. A runtime fix: `docker compose up runtime`. A control-plane or
  agent fix: `docker compose up -d --build control-plane` (or `agent`).
- **Verify**: replay the finding's steps in the browser. It is `fixed` only when the browser shows the
  expected behaviour — a screenshot and a clean console — never because the builder says so. If not,
  send the builder (SendMessage) what the browser shows, and verify again. The browser only ever
  sees published examples, starters and modules, so a fix to one of those is verified by its own
  checks (`telo check`, its `tests/`) and marked `fixed (verified: checks; reaches Studio on release)`.

## 6. Finishing

The task is finished when it was done end to end through the visual editor and the running app
shows it, with every finding `fixed`.

Then one `auditor` over everything this run changed (the diff against step 1.1, in both trees),
given the task and the log as the intent. Fix each valid point through one builder, re-verify in the
browser every one that changes what a user sees, and give a measured reason for each point you
decline.

Report to the user: the task's outcome; each finding with its severity and how its fix was verified;
the audit's points and what became of them; the fixes that reach Studio only on release; and,
apart, the fixes left in `telo/` for a pull request to `telorun/telo`. Leave the changes
uncommitted.
