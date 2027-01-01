---
status: draft
priority: high
depends-on: [2027-01-01-stages-host-apps-together.md, 2027-01-01-stage-moves-and-project-names.md]
packages: [apps/agent, apps/control-plane, apps/studio, packages/agent-protocol, docs]
refinement: not-started
---

# The apps of a stage call each other privately

## Problem

**Apps cannot call each other.** Every app is closed to its neighbours, so microservices of one stage have to go through public URLs.

`2027-01-01-stages-host-apps-together.md` puts the apps of a stage in one place and keeps them closed to each other there. `2027-01-01-stage-moves-and-project-names.md` moves a stage as a whole. This plan opens the calls an app declares, and no others.

**It waits for the Telo release** that ships `plans/2027-01-02-calls-between-apps.md` (planned in telorun/telo). The pin moves to that release first. This plan takes its names and shapes from that one, and needs two outcomes of it:

- An app can declare which app of its stage it calls, at which port, and is given the address.
- A person can choose the app meant where the declared name does not settle it.

## Constraints

None.

## Surface

**Added**

- The control plane and its agents supply the need `App.ApplicationAccess` and serve the deploy protocol feature `applicationAccess`, as the Telo release specifies them.
- Agent protocol feature `applicationAccess`.
- Studio: another app of the stage as a choice where a private call is set.
- A documentation page, `docs/private-calls.md`.

**Changed**

- A stage's apps that are joined by private calls move together when the stage is moved or a target is drained.

**Removed**

- None.

## Vocabulary

None.

## Impact

- **Performance:** none on a request's path in a cluster or on systemd; on Docker a private call passes the agent's existing TCP relay.
- **Complexity:** one more need type in the control plane; an address and an access rule per called port on every driver, and moves that switch a group of apps at once, in the agent.

## Solution

### Private calls

How an app declares a call, how the app meant is found or chosen, and when a deployment is held to it are Telo's. What the platform does with it:

- **Who may call:** only an app that declared it, and only that port of that app. Everyone else of the stage is refused.
- **Not a need claim:** no provisioner, no admin, no stored data and nothing kept for 30 days.

| Target | The address given |
| --- | --- |
| Kubernetes | the callee's Service |
| Docker | the agent's relay, TCP only |
| systemd | the callee's own address, at a fixed port |
| This computer | a fixed port on loopback; nothing is kept apart there |

A private call starts a callee that scaled to zero, and a connection held open keeps it awake.

| Case | What happens |
| --- | --- |
| The callee was never deployed | The address is given, and calls fail until it runs; so two apps may call each other |
| The callee has no such port, or is on another target | The caller's deployment fails, saying which |
| The callee's new version drops a used port | Its deployment succeeds, with an event naming the callers |
| The callee is deleted | Allowed; the caller's next deployment that takes values as they are now fails, naming it |

An optional call whose app was not chosen by hand is left out where the table says the deployment fails.

On Kubernetes, a caller is deployed only once both apps are in the stage's namespace; one still in its old namespace is moved first.

### Joined apps move as one

Apps joined by private calls are moved as one group, in a stage's move and in a drain, so a call never has to cross targets. Where one of a group fails, all of it stays. Apps with no such call move one at a time, as before.

### Documentation

`docs/private-calls.md`, `docs/studio.md`, `docs/scale-to-zero.md`, and the READMEs of the agent, the control plane and the agent protocol.

### Verify

- On every driver a declared caller connects and a sleeping callee wakes; on every driver but This computer an undeclared one is refused.
- A caller still reaches its callee after a changed port number, a rollback and a move.
- A caller of a deleted app takes a rotated credential and is drained.
- A group of six moves whole. A group with two volumes finishes, and one that fails goes back and is left serving where it was.
- No app of a group is started at the destination before every volume of the group was copied once.

## Decisions

- **Private calls are declared by the caller.** Open traffic with DNS names does not work where apps share no network (Docker, systemd, This computer), and a name typed into code cannot be checked.

## Complete example

Ana's stage `production` runs `todo` and `billing` in the namespace `telo-stage-acme-production-x7k2p9`. `todo` declares that it calls `billing`, and its next deployment is given the address. A third app of the stage that declares nothing is refused there. When `billing` has slept, the first call from `todo` starts it.

When Ana moves the stage to another cluster, `todo` and `billing` switch together. If `billing` has no room there, both stay and go on answering each other.
