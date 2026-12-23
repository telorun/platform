---
name: implement
description: Run only when the user types /implement, or when the backlog skill hands over a scope file. Never invoke it yourself otherwise, whatever the task. Implements one task whose design is settled — named in the arguments, pointed at by the user, or just agreed in this conversation — with as many builders as it needs, up to 3 rounds of audit and fixes (another only after a blocked audit), then /pr.
argument-hint: a task, a path to one (a backlog entry, a plan section, an issue), or nothing for the design just agreed in this conversation
---

Carry one settled task to a green pull request: builders build it, up to 3 rounds of audit and
fixes answer the review, `/pr` lands it. Write no report files; briefs go in the builder's prompt.

## 1. Settle the task

The task is what the arguments name or point at, or — with no arguments — the design this
conversation just agreed. Record `git status` first, so you know what the tree held before.

Stop and ask, building nothing, only when no task can be identified, or when a public-surface
question is still open (a key, flag, env var, wire field, diagnostic code, package boundary) or a
name the user never confirmed: those are the user's (`CLAUDE.md` § *Changes*), so send them to
`decider` in one call and bring its answer to the user as the recommendation. Never decline a task as too big, and
never split it into several `/implement` runs or pull requests: size is what parts are for, all in
this one run. Build in the current tree unless the arguments ask for another worktree.

**What belongs to Telo is not built here.** A change to `telo/` is Telo's (`CLAUDE.md` § `telo/`): it
is not a part of this task, and a part that cannot work without unreleased Telo behaviour waits for
a Telo release — report it and build nothing that depends on it.

Otherwise cut the task into **parts**, as few as it needs — one is the norm. Split only along a real
boundary: a different package or runtime, work that must land first, or more than one builder's
context holds. Each part is one complete change, never an MVP or an adjacent fix.

Each part's brief: intent in one sentence, the conversation's decisions verbatim, acceptance
criteria as behaviour, paths it may touch, quick checks that prove it, and its tier. Quick checks
are only what the part reaches — `cargo test -p <crate>`, the touched package's own tests, the
touched manifest tests through `pnpm run telo` — never a whole suite. A part touching a released
unit carries its fragment, `node telo/cli/nodejs/bin/telo.mjs release add --unit <path> --kind
<Kind> --body "…"` (a change to `apps/router`, `packages/sessions` or `packages/process-containment`
names `apps/agent`).

## Tiers

- `lite` (`builder-lite`) — mechanical: the brief and an existing pattern fully determine the
  change. In doubt between `lite` and `standard`, take `lite`.
- `standard` (`builder`) — any settled work, new surface included. In doubt between `standard` and
  `high`, take `standard`.
- `high` (`builder-high`) — the builder must design something hard: a protocol between the
  programs (the agent protocol, the runner protocol a session front speaks), a mechanism changed
  across the control plane, agent and router or across Rust and Studio that the decisions do not
  spell out, session lifecycle and teardown, process containment, durable state or concurrency.
  Merely touching those areas is `standard`.

## Build it yourself

Do a part (or a fix item) yourself, with no builder, only when **all** hold: you already read every
file it touches; the conversation settled its one shape; it is a few files and a few dozen lines,
test included; it stays inside the brief's paths and the decided surface. Hold it to
`.claude/agents/builder.md`'s standard.

## 2. Build

One part at a time, a fresh builder each. A brief after the first also carries
the earlier builders' *For the next builder* notes.

- Questions before building go to `decider` in one call; return its decisions to the same builder.
- A `builder-lite` that escalates hands the part to a fresh `builder`.
- A builder that stops on a blocker stops the build: report it, start no later part.

## 3–4. Rounds: audit, then fixes

At most 3 rounds. Each round:

1. **Audit.** A fresh `auditor` reviews the whole working-tree diff against all the briefs, and
   from round 2 on with the findings declined so far. Audit even work you built yourself. A
   `green` verdict with no red builder check goes straight to step 5.
2. **Fixes.** Fix every blocking finding and every red builder check. Judge each non-blocking
   finding: fix it when it is a real defect or a real improvement within the task, otherwise
   decline it with a one-line reason for the final message.
3. **Next.** An audit that was not `blocked` makes this the last round: go to step 5. A `blocked`
   audit starts the next round; after round 3 go to step 5 anyway, and the final message lists
   the blocking findings round 3 fixed as not re-audited.

Do yourself what *Build it yourself* allows and any doc or comment replacement the auditor states
in full. Group the rest by part, one fresh builder per part: `builder-lite` when every item states
its fix, otherwise `builder`, `builder-high` only when an item reopens a `high` part's design; an
item spanning parts goes to one `builder`.

A finding that the settled design cannot work as written goes to `decider`; build its answer in
the same round and report it — stop for approval only when it overrules something the user
explicitly asked for, or adds an observable name or architectural decision the user has not made. A declined finding, every pre-existing defect and every finding that is
Telo's go in the final message, never in the tree. Never two builders at once.

## 5. Verify, then `/pr`

Re-run every part's quick checks and read the output. Anything red: stop and report it, no pull
request. All green: when the task is a plan under `plans/`, set its `status: done` and drop its
`tracking:` in this change — every part built is the plan implemented. A Verify item no check here
can run (another OS, a real cluster, a load test) and a fix CI asks for while the change lands do not
keep it open: name the unrun items in the final message instead. Then invoke `pr`, passing a scope
naming this change if the tree held other work before step 1.

Final message: `/pr`'s result, then findings left unfixed and why, builders' *Choices*,
pre-existing defects found, and what the task needs of Telo.

## Handed a scope file by a campaign

`backlog` hands over a scope file, in its worktree, on the branch it created for it. Its intent,
decisions, acceptance, paths and gate are the settled task. Nobody is there to ask:

- **Step 1.** Never stop to ask; an open question goes to `decider`. Each part's quick checks are
  the gate commands that apply to it.
- **Step 2.** A builder that stops on a question or blocker gets `decider`'s answer in a fresh
  builder of its tier. The same part stopping a second time, or a stop no decision answers (a
  refused call, a tool or environment failure), stops the build.
- **Step 5.** Invoke `pr` with the branch's base and what the scope file says the commit and PR
  body carry — its decisions, major ones first. `pr` follows the campaign's identity rules.
