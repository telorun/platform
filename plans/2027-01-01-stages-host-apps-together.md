---
status: draft
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio, packages/agent-protocol, docs, scripts]
refinement: in-progress
---

# A stage is one place for its apps: one namespace, in a project somebody named

## Problem

A stage (`staging`, `production`) is meant to hold the apps of a project, but today it only groups them by name.

- **No place in the cluster.** Each app of a stage gets a namespace of its own, `telo-app-<generated label>`. Nothing there says which project or stage it belongs to, and three microservices in `production` are three unrelated namespaces.
- **A failed first deployment leaves nothing to look at.** Its namespace is removed with its pods and events, so whoever looks for it finds nothing.
- **Projects get names nobody gave.** Studio names a new project after the first app deployed. A project `MyTodo` that later holds `billing` misleads everywhere its name shows. Studio uses a host's only project without saying so, even the `default` made for offerings, and offers no way to make a second.
- **"Environment" means the wrong thing.** Telo uses it for one app in one stage, while readers expect a place that hosts many.

This plan waits for no Telo release. Two plans build on it, and each waits for one:

- `2027-01-01-stage-moves-and-project-names.md`: a stage is moved to another target as a whole.
- `2027-01-02-calls-between-apps.md`: the apps of a stage call each other.

## Constraints

None.

## Surface

**Added**

- Namespace `<namespacePrefix>-stage-<project slug>-<stage slug>-<6 random characters>`, such as `telo-stage-acme-production-x7k2p9`: the apps of one stage. Long slugs are cut.
- Labels `deploy.telo.run/project` and `deploy.telo.run/stage` on that namespace: the full slugs, kept current.
- Agent configuration `kubernetes.stageNamespaces`, always written by the new chart; no chart value.
- Target check `stage_namespace`: names each app not yet in its stage's namespace, and why.
- Agent protocol feature `stages`: an environment item's `stage` (`id`, `label`, `projectSlug`, `slug`), where `label` is the namespace's name after `<namespacePrefix>-stage-`, and the `namespace` the agent observed for it.
- Studio, **Deploy to…**: the field **Project**, the choice **New project…**, and the fields **Project name** and **Short name**.

**Changed**

- `Placement.namespace` of a stage on a cluster: the stage's namespace, null until it is known. `updateStage` accepts the same value back unchanged.
- Namespace `<namespacePrefix>-app-<app label>`: made only for an app with namespace access, and holds what that app creates, never an app.
- After a first deployment that fails, the stage's namespace stays.
- The field **Environment** of Studio's deploy dialog becomes **Destination**. Docs, Studio and the control plane's own sentences say "the app in the stage" and never call one app an environment. Codes and wire members keep their names.

**Removed**

- None. An app that is already deployed keeps its old namespace until it has moved.

## Vocabulary

None.

## Impact

- **Performance:** none on a request's path.
- **Complexity:** a move between two namespaces of one cluster, and policies that select pods where they selected a namespace, in the agent; a namespace name per stage in the control plane.

## Solution

### The stage is the place

"Stage" keeps its name. It is both where apps run together and a step they are promoted through, and only that word says the second. Promotion, stage order, `--stage`, the marker's `stages:`, tokens and trusts do not change.

| Word | Meaning |
| --- | --- |
| project | holds stages and apps; named by a person |
| stage | an ordered place that hosts many apps, on one placement |
| the app in the stage | one app there, with its instances, values, volumes and addresses |
| deployment | one attempt to have that app run a version |

### One namespace per stage

The control plane mints the namespace's name once, when the stage is created. The agent puts `<namespacePrefix>-stage-` before it; the rest, `<project slug>-<stage slug>-<6 random characters>`, has at most 36 characters. The slugs share 28: the stage keeps at least 12, the project at least 16, and either uses what the other leaves. With the longest prefix, 20 characters, the namespace is exactly 63. Existing stages get a name at the upgrade. A renamed project or stage changes the two readable labels and never the namespace.

`kubectl get namespaces -L deploy.telo.run/project,deploy.telo.run/stage` lists every stage with its full names. No policy selects by those two labels, since they change.

**Lifetime.** The namespace is made with the stage's first deployment or volume on that cluster. It goes once the stage is deleted and no volume is left. One app's failure or removal takes only that app's objects. Two first deployments at the same moment use the name the stage already has, and making the namespace twice changes nothing.

**Kept apart inside it.** Sharing a namespace gives no app anything of another's:

- Each app's objects are named `app-<app label>`, and the agent applies and prunes them as a scope of their own.
- The namespace denies all traffic. Each app's policies select its own pods.
- Policies of need claims admit a namespace and a pod together, never a namespace alone.
- Only the agent makes pods there, so no app can mount another's Secret or volume.
- No app gets an account token, except one with namespace access.
- `restricted` Pod Security holds for the whole namespace.

**Namespace access.** An app that declares `Kubernetes.NamespaceAccess` runs in the stage's namespace like any other. Its account `app-<app label>` is bound to a Role in `<prefix>-app-<app label>` alone, where it makes what it makes. Rights in the stage's namespace would let it read every neighbour's Secrets. Databases an existing provisioner made stay where they are.

**Rights.** The chart's admission policy admits namespaces `<prefix>-stage-…` of its own install, and that one binding across two namespaces. It confines the accounts `app-<app label>` of `<prefix>-stage-…` as it confines `app` in `<prefix>-app-…` today, and its rules for offerings and for waking a sleeping app cover `<prefix>-stage-…` too. An agent whose chart is older has no `kubernetes.stageNamespaces` and keeps the old layout, as does one whose control plane does not speak `stages`.

### Existing apps move once

After an app is next healthy in its old namespace, the agent moves it into the stage's. Nothing restarts because of the upgrade, and no deployment waits for a move to begin.

The move has the steps a drain has, within one cluster: volumes are copied while the app serves, the app stops for the last round, and it starts in the new place. The agent's edge proxy answers its addresses meanwhile. TLS Secrets go along, so no certificate is issued again. Nothing passes through the control plane. Each step is recorded before it is taken, so an agent killed anywhere goes on from there.

| What happens | What follows |
| --- | --- |
| No room, or the copy fails | The new copy is removed and the app keeps serving where it was |
| It is not healthy after it stopped in the old place | Changes are copied back and the old one starts |
| That copy back fails too | The old one starts on its data as it was when it stopped |
| A new deployment arrives | It cancels a move that has not stopped the app, and otherwise waits for it |
| The app is suspended | It stays until it runs again |

The old claim is removed only once the app is healthy in the new place. A move that failed is tried again after the next healthy deployment, or on `telo deploy targets test`. The check `stage_namespace` says what has not moved.

### A stage on several targets

Changing a stage's placement does what it does today: it is for apps added later, and none moves. A stage spread over targets that way keeps running, with one namespace per cluster, named the same after the prefix. Draining a target moves its apps off it, as today.

### Projects are named by a person

A project a person creates gets no name from an app, a workspace, a directory or a repository. The project `default`, which the control plane makes for seeded offerings, stays as it is.

**Studio.** **Deploy to…** always shows **Project**:

- A project named by `telo-workspace.yaml` is shown.
- Otherwise it lists the host's projects and **New project…**. None is selected, even a host's only one, and **Deploy** is disabled, saying "Choose a project." With none, only the name is asked for.
- **Project name** starts empty and suggests nothing. **Deploy** is disabled, saying "Name the project to deploy."
- **Short name** is made from the typed name as it is typed, and can be edited. A taken one is refused at the field and never numbered.
- **New project…** is disabled, with the reason, for a sign-in that may not create one.

**CLI.** `telo deploy` still names a new project after the workspace's directory, and the docs say so. That changes with `2027-01-01-stage-moves-and-project-names.md`.

The stage's default `production` and the app's name from its manifest stay as they are. Both are shown before anything is created.

### Documentation

`docs/kubernetes.md` (namespaces, rights, volumes, namespace access, upgrading), `docs/self-hosting.md`, `docs/studio.md`, `docs/need-offerings.md`, `docs/scale-to-zero.md`, `docs/environment-variables.md`, and the READMEs of the agent, the control plane and the agent protocol.

### Verify

- Two apps of `production` run in one namespace, and two simultaneous first deployments share it.
- After a first deployment that fails, the namespace is there and lists its project and stage.
- Every length of prefix and slugs gives a namespace of at most 63 characters.
- Projects named `app`, `app-shop` and `session` get `<prefix>-stage-…` namespaces, and the policy refuses an account, Role or RoleBinding named `app` there.
- No app reaches a neighbour's port, Secret or volume; one with namespace access reads no neighbour's Secret.
- An app with a volume moves into the stage's namespace with its data and URL. Killing the agent at each step loses nothing.
- An agent under the older chart, and a new agent beside an older control plane, keep the old layout.
- On an empty host Studio creates no project until a name is typed.
- On a host whose only project is `default`, Studio deploys nothing until a project is chosen.
- Promoting to `production` still takes the stage before it.
- `e2e.yml` upgrades a cluster from the last released chart with a running app and its volume.

## Decisions

- **"Stage" keeps its name.** "Environment" is the more common word for a shared place but does not say that apps are promoted through it. Renaming would change every flag, marker and script, and turn the meaning of `environment` around.
- **No second level below a stage.** Regions, previews and sandboxes are stages. One promotion never covers several places at once.
- **"Deployment" stays one attempt.** It starts, ends and can fail. Kubernetes' long-lived meaning names one of its workload types, and an app with a single-writer volume is another.
- **Renaming one app in one stage to "service" on the wire is not in this plan.** It needs generation 2 of the deploy protocol, nothing here waits for it, and it can be approved or dropped alone.
- **The namespace's name ends in random characters.** Without them two installs, or a project made again under an old name, would collide. The readable labels make up for it.
- **The namespace's name holds the project, though nothing needs it to.** An operator reads it where labels do not show: in errors, logs, dashboards and `kubectl -n`. After a rename it shows the old name, and the labels the current one.
- **The namespace's name is minted once.** A namespace cannot be renamed, and following a rename would move every app.
- **36 characters after `<namespacePrefix>-stage-`, not the 24 of an app's label.** The namespace's name is in no hostname.
- **The fixed word `stage` stays in the namespace's name.** The chart's policy tells kinds of namespace apart by the text after the prefix. Without the word, a project named `app` would fall under the rules for `<prefix>-app-…`. It costs the slugs six characters, and the labels hold the full names.
- **The namespace stays after a failed first deployment.** Removing it takes the cluster's events with it.
- **A second namespace for namespace access.** The alternative, such an app alone in its stage, would force existing provisioners out of theirs.
- **Apps move by copying their volumes.** Binding the same PersistentVolume again needs a right over the whole cluster that cannot be held to one install. Each volume takes double the space while it moves.
- **A move waits for a healthy deployment.** Moving everything at the upgrade would restart every app unasked.
- **No project is preselected, not even a host's only one.** It may be the `default` made for offerings, which no client can tell from a person's.
- **The project `default` stays.** The control plane makes it for its own offerings; nobody is creating a project there.
- **The short name comes from the typed name.** It is shown and can be changed, so nothing is decided unseen.
- **Independent of Telo Console** (`plans/2027-01-01-telo-console.md`). That plan owns the **Projects** view, members and who may create projects. This one owns how a project is named. Whichever ships second uses the other's form.

## What people with a running install notice

- **One `helm upgrade`** of the agent's chart. Apps then move one by one, each after its next deployment, with a short stop for an app with a volume.
- **Room for a second copy** of each volume while it moves.
- **`kubectl` access to a stage's namespace reaches every app in it.** Whoever may read Secrets there reads all of them, and deleting the namespace takes the whole stage down.
- **A seeded offering is open to its own project alone**, as today. Apps in a new project can use it once an admin opens it with `telo deploy offerings update`.

## Complete example

Ana deploys the first app of a new project from Studio. **Project** offers only a name, so she types `Acme`; **Short name** shows `acme`. She leaves the stage at `production` and deploys `todo`. Then she deploys `billing` from the same workspace, where **Project** already shows `Acme`.

The cluster lists one namespace:

| Namespace | `project` | `stage` | Runs |
| --- | --- | --- | --- |
| `telo-stage-acme-production-x7k2p9` | `acme` | `production` | `todo`, `billing` |

Ana adds the stage `staging`. It gets a namespace of its own, and promoting `todo` from `staging` to `production` deploys there exactly what `staging` runs, as it does today.
