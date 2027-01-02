---
status: done
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio, packages/agent-protocol, docs, scripts]
refinement: not-ready
---

# A stage is one place for its apps: one namespace, in a project somebody named

## Problem

A stage (`staging`, `production`) is meant to hold the apps of a project, but today it only groups them by name.

- **No place in the cluster.** Each app of a stage gets a namespace of its own, such as `telo-app-todo-production-a1b2c3`. It says the app and the stage, both cut, and not the project. Three microservices in `production` are three unrelated namespaces.
- **A failed first deployment takes its namespace with it.** The deployment keeps why it failed and the app's last lines, but what the cluster itself noted, its events, is gone.
- **Projects get names nobody gave.** Studio names a new project after the first app deployed. A project `MyTodo` that later holds `billing` misleads everywhere its name shows. Studio uses a host's only project without saying so, even the `default` made for offerings, and offers no way to make a second.
- **"Environment" means the wrong thing.** Telo uses it for one app in one stage, while readers expect a place that hosts many.

This plan waits for no Telo release. Two plans build on it, and each waits for one:

- `2027-01-01-stage-moves-and-project-names.md`: a stage is moved to another target as a whole.
- `2027-01-02-calls-between-apps.md`: the apps of a stage call each other.

## Constraints

None.

## Surface

**Added**

- Namespace `<namespacePrefix>-stage-<project slug>-<stage slug>-<6 characters>`, such as `telo-stage-acme-production-x7k2p9`: the apps of one stage. Long slugs are cut.
- Labels on that namespace: `deploy.telo.run/project` and `deploy.telo.run/stage`, the full slugs, kept current; and `deploy.telo.run/stage-id`, the stage's id.
- Pod label `deploy.telo.run/app-label`, the app's label, in a stage's namespace only.
- Agent configuration `kubernetes.stageNamespaces`, always written by the new chart; no chart value.
- Agent protocol: the optional member `stageId` of an environment's item.
- A third reason in the detail of `inputs_missing` for namespace access: the app runs in its stage's namespace.
- Studio, **Deploy to…**: the field **Project**, the choice **New project…**, and the fields **Project name** and **Slug**.

**Changed**

- Namespace `<namespacePrefix>-app-<app label>`: made for a new app only where it has namespace access, or where the chart or the control plane is older. An app that has one keeps it for good.
- In a stage's namespace, each object of an app is named `app-<app label>`, with a suffix where there are several (`app-<app label>-egress`); in a namespace of its own it is named `app`, as today. A host's TLS Secret, which cert-manager makes, is named `app-<app label>-tls-<12 hex>` there, and `tls-<12 hex>` in a namespace of its own, as today.
- After a first deployment that fails, the stage's namespace stays.
- The chart refuses a release namespace beginning `<namespacePrefix>-stage-`.
- The field **Environment** of Studio's deploy dialog becomes **Destination**. Docs, Studio, and the sentences the control plane and the agent report say "the app in the stage" and never call one app an environment. Where Telo's deploy protocol gives an example sentence that does, the control plane writes its own. Codes, wire members and log fields keep their names.
- The sentence of `inputs_missing`, from either: "The app needs values it does not have in this stage."

**Removed**

- None.

## Vocabulary

None.

## Impact

- **Performance:** none on a request's path.
- **Complexity:** two namespace layouts in the agent for good, one of them with policies that select pods where they selected a namespace; one recorded value per app. One member more in what the control plane sends.

## Solution

### The stage is the place

"Stage" keeps its name. It is both where apps run together and a step they are promoted through, and only that word says the second. Promotion, stage order, `--stage`, the marker's `stages:`, tokens and trusts do not change.

| Word | Meaning |
| --- | --- |
| project | holds stages and apps; named by a person |
| stage | an ordered place that hosts many apps |
| the app in the stage | one app there, with its instances, values, volumes and addresses |
| deployment | one attempt to have that app run a version |

### No app changes its namespace

The agent chooses an app's namespace once, before it makes the first object of it, and records it in the record it already keeps of the app. It never works it out again. The first line that holds decides:

| Case | Namespace |
| --- | --- |
| The app was deployed before this release | `<prefix>-app-<app label>`, as it is |
| No record, but that namespace is there, is this install's and is not being deleted | the same, so a kept volume is found again |
| No record, but the stage's namespace holds a volume of the app | the stage's, for the same reason |
| The chart has no `kubernetes.stageNamespaces`, or the item no `stageId` | `<prefix>-app-<app label>` |
| The version declares `Kubernetes.NamespaceAccess` | `<prefix>-app-<app label>` |
| Otherwise | the stage's |

So nothing moves and nothing restarts because of an upgrade, and the upgrade leaves every object of an existing app as it is. A stage from before the upgrade stays spread over its old namespaces; its new apps share one. An app that is moved to another target, by a drain today, lands in the stage's namespace there.

**An older agent.** One started over the records of apps in a stage's namespace, as after `helm rollback`, refuses to start, again at each restart: `the ledger: runs/<environment id> does not read`. It touches nothing; otherwise it would start the stage's apps a second time, empty, at the same addresses. Apps that are running run on, and Kubernetes restarts them. Apps scaled to zero, in every namespace, answer nobody, since the agent is what wakes them. The way back is forward: after `helm upgrade` to this release or a newer one, the next connection wakes each. An earlier release passes over a member it does not know, so the namespace is recorded by giving a member it reads a form it cannot read.

### One namespace per stage

The agent makes the name: the two slugs the item already carries, cut to 28 characters together, and 6 characters computed from the stage's id. The stage keeps at least 12 of the 28, the project at least 16, and either uses what the other leaves. With the longest prefix, 20 characters, the namespace is exactly 63. The agent finds a stage's namespace by `deploy.telo.run/stage-id`, so a renamed project or stage changes the two readable labels and never the namespace. No policy selects by those two, since they change.

**Lifetime.** The namespace is there while the record of any app names it. A record lasts while the app is in the stage, running or not, or a volume of it is kept. So a failed first deployment leaves the namespace, and one app's removal takes only that app's objects. A stage whose last app and volume are gone has no namespace until its next app. A deployment that arrives while the old one is still going waits for it.

**Kept apart inside it.** Sharing a namespace gives no app anything of another's:

- Each app's objects carry its label in their names, and the agent applies and prunes them as a scope of their own. What belongs to the namespace, such as its policies and copied pull Secrets, is one more scope.
- The namespace denies all traffic. An app's pods carry `deploy.telo.run/app-label` beside `deploy.telo.run/workload: app`. Its Service, its workload, its policies, the agent's watch of its pods and the placing of a volume copy's Job select by both. In a namespace of its own an app keeps today's labels and selectors, whenever it was deployed: a workload's selector cannot be changed, and a new pod label would restart it.
- Policies of need claims name an app in a stage's namespace, claimant or offering, by its namespace and its pods together. One in `<prefix>-app-…` is named by its namespace alone, as today, so no policy of an existing offering changes.
- Only the agent makes pods there, so no app can mount another's Secret or volume.
- No app there gets an account token.
- A host's TLS Secret is named after its app as well as its host. A host that passes from one app of the stage to another gets a certificate of the new app's at once, as between two namespaces today. With one name for both, cert-manager would leave the new app's until its next resync, hours later.
- The agent does not delete these Secrets. cert-manager makes them, and by default keeps one after its host or app is gone.
- `restricted` Pod Security holds for the whole namespace.

**Namespace access.** An app whose first version declares `Kubernetes.NamespaceAccess` has `<prefix>-app-<app label>` as its only namespace, as today. Rights in the stage's would let it read every neighbour's Secrets. Where a later version of an app in the stage's namespace adds the need, its deployment fails with `inputs_missing`, or goes on without the need where that is optional; what served goes on serving. A new app gets it: `telo deploy ./todo --name todo-operator`, answered "a new app", or with `--create --accept-source` in CI. It starts with values, volumes and addresses of its own. Until the old app is deleted, each deploy names the one it means with `--name`.

**Rights.** The chart's admission policy admits namespaces `<prefix>-stage-…` of its own install for what the agent makes there, and refuses a ServiceAccount, Role or RoleBinding of an app in them. Its rules for waking a sleeping app cover them too. Its rule for need offerings admits a peer in `<prefix>-stage-…` only with a pod selector of exactly `deploy.telo.run/workload: app` and one `deploy.telo.run/app-label`, and a peer in `<prefix>-app-…` only without one, as today.

### Projects are named by a person

A project a person creates gets no name from an app, a workspace, a directory or a repository. The project `default`, which the control plane makes for seeded offerings, stays as it is.

**Studio.** **Deploy to…** always shows **Project**:

- A project named by `telo-workspace.yaml` is shown.
- Otherwise it lists the host's projects and **New project…**. None is selected, even a host's only one. With none, only the name is asked for.
- **Project name** starts empty and suggests nothing.
- **Slug** is made from the typed name as it is typed, and can be edited. Its hint is the one Studio has for a Telo Cloud project: "Lowercase letters, digits and hyphens." A taken one is refused at the field and never numbered.
- **New project…** is disabled, with the reason, for a sign-in that may not create one.

**CLI.** `telo deploy` still names a new project after the workspace's directory, and the docs say so. That changes with `2027-01-01-stage-moves-and-project-names.md`.

The stage's default `production` and the app's name from its manifest stay as they are. Both are shown before anything is created.

### Documentation and release

- `docs/kubernetes.md` (namespaces and why there are two layouts, rights, volumes, namespace access, upgrading, going back), `docs/self-hosting.md`, `docs/studio.md`, `docs/need-offerings.md`, `docs/scale-to-zero.md`, `docs/environment-variables.md`, and the READMEs of the agent, the control plane and the agent protocol.
- One release fragment per unit and kind.

## Examples

### The namespaces of a cluster

`todo` and `billing` are deployed to `production` of the project `acme`. Before, each has a namespace of its own, and none says the project:

```console
$ kubectl get namespaces -l deploy.telo.run/install=telo-agent,deploy.telo.run/role=environment
NAME                                 STATUS   AGE
telo-app-billing-productio-k3x9q2    Active   2d
telo-app-todo-production-m4p7r1      Active   2d
```

After, on a new install:

```console
$ kubectl get namespaces -l deploy.telo.run/role=environment -L deploy.telo.run/project,deploy.telo.run/stage
NAME                                STATUS   AGE   PROJECT   STAGE
telo-stage-acme-production-x7k2p9   Active   2d    acme      production
$ kubectl -n telo-stage-acme-production-x7k2p9 get services
NAME                            TYPE        CLUSTER-IP     EXTERNAL-IP   PORT(S)    AGE
app-billing-productio-k3x9q2    ClusterIP   10.96.41.7     <none>        8080/TCP   2d
app-todo-production-m4p7r1      ClusterIP   10.96.112.30   <none>        8080/TCP   2d
$ kubectl -n telo-stage-acme-production-x7k2p9 get pods -l deploy.telo.run/app-label=todo-production-m4p7r1
NAME                                          READY   STATUS    RESTARTS   AGE
app-todo-production-m4p7r1-6c9f7d8b5d-q8zlw   2/2     Running   0          2d
```

On a cluster where the two ran before the upgrade, they stay, and `reports`, deployed after it, gets the stage's namespace:

```console
$ kubectl get namespaces -l deploy.telo.run/role=environment -L deploy.telo.run/project,deploy.telo.run/stage
NAME                                 STATUS   AGE   PROJECT   STAGE
telo-app-billing-productio-k3x9q2    Active   40d
telo-app-todo-production-m4p7r1      Active   40d
telo-stage-acme-production-x7k2p9    Active   5m    acme      production
```

### The agent's configuration

What the chart writes. Before:

```yaml
kubernetes:
  namespacePrefix: telo
  install: telo-agent
  relayService: telo-agent-relay
  namespaceRole: telo-agent-namespace
  confinementPolicy: telo-agent-confinement
  activatorPortRange: 20000-29999
  claimantPortRange: 10000-19999
```

After:

```yaml
kubernetes:
  namespacePrefix: telo
  stageNamespaces: true
  install: telo-agent
  relayService: telo-agent-relay
  namespaceRole: telo-agent-namespace
  confinementPolicy: telo-agent-confinement
  activatorPortRange: 20000-29999
  claimantPortRange: 10000-19999
```

### What the control plane sends

The item of `todo`. Before, it has no `stageId`; the rest is unchanged:

```json
{
  "state": "present",
  "environmentId": "env_3KfP7sLm9QwX2vBn5RtZ8c",
  "generation": 1,
  "names": { "project": "acme", "stage": "production", "app": "todo", "label": "todo-production-m4p7r1" },
  "projectId": "prj_7Hq2ZkV9sYb4WnE1tRc6Jd",
  "stageId": "stg_2WsX6cRf8VbG4nHy1JmK9p",
  "deployment": {
    "id": "dpl_4f1kQz8Xw2LrT6vNcB3m5p",
    "trigger": "deploy",
    "application": { "name": "Todo", "version": "1.0.0" },
    "closure": {
      "key": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
      "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
      "bytes": 1000000,
      "missing": false
    },
    "version": { "type": "archive", "digest": "sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee" },
    "provenance": null,
    "origin": null,
    "platform": { "os": "linux", "arch": "amd64", "libc": "gnu", "abi": "telo-10" },
    "runtime": {
      "telo": "0.150.0",
      "kernel": "node",
      "artifacts": [
        {
          "type": "image",
          "reference": "docker.io/telorun/node:0.150.0-slim",
          "digest": "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
        }
      ]
    },
    "entry": "app/telo.yaml",
    "ports": [{ "name": "http", "port": 8080, "protocol": "tcp" }],
    "mainPort": "http",
    "environment": [{ "name": "PORT", "source": { "from": "port", "port": "http" }, "need": null }],
    "inputs": null,
    "hostValues": { "publicUrlTemplate": null, "publicUrlSecondaryTemplate": null },
    "mounts": [],
    "resources": { "cpuMillicores": 1000, "memoryMiB": 512 },
    "timeouts": { "startSeconds": 300, "drainSeconds": 10, "stopSeconds": 60 }
  },
  "retained": [],
  "replicas": 1,
  "suspended": false,
  "routes": [],
  "holdSeconds": 30
}
```

### Namespace access added later

`todo` runs in the stage's namespace, and its next version declares the need `cluster`:

```console
$ telo deploy ./todo
failed  dpl_6RmC1yUf8KsA3bGj7Xh4Dv
  The app needs values it does not have in this stage.  inputs_missing
  cluster (Kubernetes.NamespaceAccess): this app runs in its stage's namespace, where namespace access is not given: deploy it as a new app
$ telo deploy ./todo --name todo-operator --create --accept-source
healthy  dpl_9sVb3NcX7mKq1RtY5wZe2L
$ kubectl get namespaces -l deploy.telo.run/role=environment -L deploy.telo.run/project,deploy.telo.run/stage
NAME                                STATUS   AGE   PROJECT   STAGE
telo-app-todo-opera-produc-h5d8w3   Active   1m
telo-stage-acme-production-x7k2p9   Active   2d    acme      production
```

### A first deployment that fails

The cluster cannot pull the runtime image from the registry `runtimeImage` names. Before, the deployment says so and the namespace is gone:

```console
$ telo deploy ./todo
failed  dpl_8HdG4aRo6JxU1eNp3Ty9Kw
  No instance became healthy in time.  rollout_timeout
  ImagePullBackOff: Back-off pulling image "registry.acme.example/telo/node@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
$ kubectl get namespaces -l deploy.telo.run/role=environment
No resources found
```

After, the deployment says the same, and the cluster's own account is there for as long as the cluster keeps events, an hour by default:

```console
$ kubectl get namespaces -l deploy.telo.run/role=environment -L deploy.telo.run/project,deploy.telo.run/stage
NAME                                STATUS   AGE   PROJECT   STAGE
telo-stage-acme-production-x7k2p9   Active   6m    acme      production
$ kubectl -n telo-stage-acme-production-x7k2p9 get events --field-selector reason=BackOff
LAST SEEN   TYPE     REASON    OBJECT                                            MESSAGE
1m          Normal   BackOff   pod/app-todo-production-m4p7r1-6c9f7d8b5d-q8zlw   Back-off pulling image "registry.acme.example/telo/node@sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
```

### Going back to an older chart

`todo` runs and `reports` sleeps in the stage's namespace. The older agent refuses to start; `todo` answers, and `reports` does not until the upgrade is made again:

```console
$ helm -n telo-agent rollback telo-agent
Rollback was a success! Happy Helming!
$ kubectl -n telo-agent logs deploy/telo-agent --previous
the ledger: runs/env_3KfP7sLm9QwX2vBn5RtZ8c does not read
$ curl -s -o /dev/null -w '%{http_code}\n' https://todo.acme.example
200
$ helm -n telo-agent upgrade telo-agent oci://ghcr.io/telorun/charts/telo-agent --reuse-values > upgrade.log
$ curl -s -o /dev/null -w '%{http_code}\n' https://reports.acme.example
200
```

### A release namespace the chart refuses

```console
$ helm install telo-agent oci://ghcr.io/telorun/charts/telo-agent --namespace telo-stage-tools --create-namespace --set enrollment.existingSecret=telo-agent-enrollment
Error: INSTALLATION FAILED: execution error at (telo-agent/templates/validate-values.yaml:13:4): the release namespace "telo-stage-tools" is a name the agent makes namespaces under (prefix "telo"): install into another namespace, or set namespacePrefix.
```

### Deploying from Studio

Ana deploys the first app of a new project, on a host that holds only the project `default`. Before, `todo` lands in `default` and Studio does not say so. After:

| Ana does | **Deploy to…** shows |
| --- | --- |
| opens the dialog | **Project** empty, with `default` and **New project…**; **Deploy** disabled: "Choose a project." |
| chooses **New project…** | **Project name** and **Slug**, both empty; **Deploy** disabled: "Name the project to deploy." |
| types `Default` | **Slug** `default`, refused: "The slug default is taken." |
| types `Acme` | **Slug** `acme`; stage `production`, app `todo`; **Deploy** enabled |
| deploys, then opens it for `billing` | **Project** `Acme`, from `telo-workspace.yaml` |

She then adds the stage `staging`. It gets a namespace of its own with its first app, and promoting `todo` from `staging` to `production` deploys there exactly what `staging` runs, as it does today.

## Verify

- Two apps of `production` run in one namespace, and two simultaneous first deployments share it.
- After a first deployment that fails, the namespace is there with its labels and holds no object of that app.
- Every length of prefix and slugs gives a namespace of at most 63 characters, and a rename changes the two readable labels alone.
- Of two apps, deleting one leaves the namespace; deleting the other with its volume kept leaves it; deleting the volume removes it. A new app deployed at that moment becomes healthy.
- No app reaches a neighbour's port, Secret or volume. Of two apps in one stage, one claiming from an offering, only that one connects to it, asleep or awake.
- Projects named `app`, `app-shop` and `session` get `<prefix>-stage-…` namespaces, and the policy refuses a ServiceAccount, Role or RoleBinding of an app there.
- The CNPG provisioner, deployed first after the upgrade, works unmodified in a namespace of its own.
- `e2e.yml` upgrades a cluster from the last released chart with a running app and its volume: the pod, the volume claim and the namespace are the same afterwards, and the namespace still is after the app's next deployment.
- A new agent under the old chart runs an app, and the chart's upgrade changes no object of it.
- An agent of the last release, started over the records of an app in a stage's namespace, exits naming the record and makes nothing. A running app still answers. After `helm upgrade`, a connection wakes an app that slept throughout, in both layouts.
- A new agent under the last released chart deploys a new claimant of an offering that scales to zero, and it connects while the offering sleeps. The chart's upgrade leaves that offering's policy unchanged, and the new chart refuses a stage's peer without a pod selector.
- Two apps of one stage each answer only their own requests, and on two nodes a volume copy's Job runs on its own app's node.
- After the agent is torn down with volumes kept and enrolled again, an app finds its volume, in both layouts, also where its last version asks for namespace access it does without.
- A new agent beside an older control plane uses `<prefix>-app-…`, and an older agent ignores `stageId`.
- On Ingress with an issuer, a host moved from one app of a stage to another is served with a certificate from the new app's own Secret without waiting for cert-manager's resync, with and without `--enable-certificate-owner-ref`. The first app's other hosts keep theirs.
- No message or detail that a deployment, an address or an offering reports from this control plane or agent contains the word "environment", and `inputs_missing` has one sentence whichever of the two found it.
- On an empty host Studio creates no project until a name is typed, and on a host whose only project is `default` it deploys nothing until one is chosen.
- Promoting to `production` still takes the stage before it.

## Decisions

- **"Stage" keeps its name.** "Environment" is the more common word for a shared place but does not say that apps are promoted through it. Renaming would change every flag, marker and script, and turn the meaning of `environment` around.
- **No second level below a stage.** Regions, previews and sandboxes are stages. One promotion never covers several places at once.
- **"Deployment" stays one attempt.** It starts, ends and can fail. Kubernetes' long-lived meaning names one of its workload types, and an app with a single-writer volume is another.
- **Renaming one app in one stage to "service" on the wire is not in this plan.** It needs generation 2 of the deploy protocol, nothing here waits for it, and it can be approved or dropped alone.
- **Existing apps are not moved into the stage's namespace.** A move inside a cluster copies volumes, or binds them again with a right over the whole cluster, and stops the app. An upgrade of the platform would stop apps unasked, and one caught without its agent would stay down. Whoever claims from a moved provisioner would hold a dead address.
- **The namespace is recorded, not worked out.** The agent updates itself before its chart is upgraded. An app placed by what the chart says would be made again, empty, in another namespace at that upgrade.
- **The agent makes the namespace's name, not the control plane.** It is Kubernetes' alone, and the control plane serves Docker and systemd too. So `Placement.namespace` stays null, and `kubectl` is where the namespace is looked up.
- **The name ends in characters of the stage's id.** Without them two installs, or a project made again under an old name, would collide.
- **The name holds the project, though nothing needs it to.** An operator reads it where labels do not show: in errors, logs, dashboards and `kubectl -n`. After a rename it shows the old name, and the labels the current one.
- **The name follows no rename.** A namespace cannot be renamed, and following one would move every app.
- **36 characters after `<namespacePrefix>-stage-`, not the 24 of an app's label.** The namespace's name is in no hostname.
- **The fixed word `stage` stays in the name.** The chart's policy tells kinds of namespace apart by the text after the prefix. Without the word, a project named `app` would fall under the rules for `<prefix>-app-…`. It costs the slugs six characters, and the labels hold the full names.
- **An app with namespace access stays out of the stage's namespace.** In it, with a second namespace for what it makes, short Service names and same-namespace policies would stop working for every provisioner. Such an app alone in its stage would force existing provisioners out of theirs.
- **The failed app's own objects still go.** Kept, they would hold Secrets and room for an app nobody runs.
- **TLS Secrets of removed hosts are not deleted by the agent.** It may not read Certificates, so it cannot tell when one is gone, and cert-manager makes a Secret deleted too early again. An owner set on the Secret would take certificates in use along when an Ingress is replaced.
- **No project is preselected, not even a host's only one.** It may be the `default` made for offerings, which no client can tell from a person's.
- **The project `default` stays.** The control plane makes it for its own offerings; nobody is creating a project there.
- **The slug comes from the typed name.** It is shown and can be changed, so nothing is decided unseen.
- **Independent of Telo Console** (`plans/2027-01-01-telo-console.md`). That plan owns the **Projects** view, members and who may create projects. This one owns how a project is named. Whichever ships second uses the other's form.

## What people with a running install notice

- **One `helm upgrade`** of the agent's chart. Apps deployed for the first time after it share their stage's namespace; those already there stay where they are.
- **No way back past this release** once an app runs in a stage's namespace: an older agent refuses to start. Running apps run on. Apps scaled to zero, in any namespace, answer nobody until `helm upgrade` brings this release or a newer one back. Turn scale to zero off before trying an older chart or agent.
- **`kubectl` access to a stage's namespace reaches every app in it.** Whoever may read Secrets there reads all of them, and deleting the namespace takes the whole stage's apps down.
- **TLS Secrets of removed apps stay.** On Ingress with cert-manager, the Secret with a removed host's certificate and private key stays until the stage's namespace goes; before, it went with the app's own namespace. Its name, `app-<app label>-tls-…`, says whose it was, and it can be deleted once the host is gone. Where cert-manager runs with `--enable-certificate-owner-ref`, it goes by itself.
- **A seeded offering is open to its own project alone**, as today. Apps in a new project can use it once an admin opens it with `telo deploy offerings update`.
