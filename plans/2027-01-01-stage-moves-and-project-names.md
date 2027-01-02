---
status: draft
priority: high
depends-on: [2027-01-01-stages-host-apps-together.md]
packages: [apps/agent, apps/control-plane, apps/studio, docs]
refinement: not-started
---

# A stage is moved as a whole, and no project gets a name nobody gave

## Problem

- **A stage can be spread out.** Changing a stage's target moves nothing; only apps added later go to the new one. Only draining a whole target moves apps, and it takes every other stage there along.
- **Projects still get names nobody gave.** `2027-01-01-stages-host-apps-together.md` ends that in Studio. `telo deploy` still names a new project after the workspace's directory, and the control plane gives the slug `project` to one whose name gives none.

**This plan waits for the Telo release** that ships `plans/2027-01-01-stage-moves-and-project-names.md` (planned in telorun/telo). The pin moves to that release first. This plan takes its names and shapes from that one, and needs two outcomes of it:

- A client can ask for a whole stage to be moved to another target.
- The CLI never names a project by itself, and a person at a terminal can always choose a new one over a host's only project. Pipelines on a host with one project keep working.

## Constraints

None.

## Surface

**Added**

- The control plane serves `stages.move`, with its agents, as the Telo release specifies it.
- Studio: **Move stage…**.

**Changed**

- `updateStage` with another target: 409 `stage_in_use` at `/body/placement` once an app was ever deployed in the stage. Before that, its apps follow the stage.
- `createProject` without a `slug`, under a name that gives none (such as `日本`): 422 `validation_failed` at `/body/slug`; today the slug becomes `project`.
- `drainTarget`, `deleteTarget` and `Forward.record`: as the Telo release specifies them for a host serving `stages.move`.

**Removed**

- None.

## Vocabulary

None.

## Impact

- **Performance:** none on the path of a request to an app that was not moved; one to a moved app's old address is forwarded, as after a drain.
- **Complexity:** one stage operation in the control plane, and addresses a target forwards long after a stage left it.

## Solution

### One placement per stage

A stage is on one target. Another target is refused once an app was ever deployed in the stage, and the stage is moved on request, as a drain moves an app: each app serves where it was until its new place is healthy, except that an app with volumes stops for their last round. One that cannot move is named and stays. Each app moves on its own, at most four at a time.

On another cluster the stage's namespace keeps its name after the prefix, which is that install's own.

A stage already spread over targets keeps running. Moving it to the placement it already has gathers the rest.

### Projects

The CLI's questions come with the Telo release. The control plane refuses a name that gives no slug instead of inventing one.

### Documentation

`docs/studio.md`, `docs/self-hosting.md`, `docs/kubernetes.md`, and the READMEs of the agent and the control plane. The docs no longer say that `telo deploy` names a project after the workspace's directory.

### Verify

- Every address of a moved stage answers as before.
- An app with a volume that fails at the destination of a stage's move serves again where it was.
- A stage spread over two targets is gathered by moving it to its own placement.
- Another target given to `updateStage` is refused once an app was deployed, and accepted before.
- A project named `日本` without a slug is refused, and nothing is created.

## Decisions

- **Another target is refused, not obeyed.** An older client that changes a placement was promised that nothing moves.
- **Independent of Telo Console** (`plans/2027-01-01-telo-console.md`). This plan owns how a stage's placement changes. The console's **Stages** page offers a move once something was deployed, never a plain edit.

## Complete example

Ana's stage `production` runs `todo` and `billing` on one cluster. She chooses **Move stage…** and another cluster. Both apps keep their addresses, and each serves from the old cluster until it runs on the new one, in a namespace of the same name, `telo-stage-acme-production-x7k2p9`.

If `billing` has no room there, it is named and stays, still serving, while `todo` moves. Once there is room, the same move takes `billing` along.
