# Kubernetes

A Kubernetes cluster becomes a deploy target with the **kubernetes** driver. The agent
runs in a pod of that cluster, holds the cluster rights alone, and gives the apps of each
stage [a namespace](#the-namespaces-it-makes), kept apart inside it. It drives the cluster it
runs in and no other: no cluster credential ever leaves it.

[Need offerings](need-offerings.md) give apps there their own databases and the like, with nothing typed by hand
(see [Need offerings](#need-offerings) for how they work in a cluster).

## Requirements

- Kubernetes 1.30 or newer, with Linux nodes.
- A network that enforces NetworkPolicy (Calico, Cilium, or a cloud's policy-enforcing
  CNI). Nothing is scheduled on a cluster whose network does not: the agent runs
  `cluster_network_policy` as it starts, and again five minutes after each time it failed.
  Until it passed, no app is applied and no version is prepared, and a rollout
  meanwhile fails with `apply_failed`, naming why.
- An Ingress controller, or Gateway API with a Gateway routes may attach to, for
  anything with a public address. Its data plane runs as pods of the cluster: a
  cloud load balancer sending straight to pod addresses reaches no application, awake
  or asleep, since the namespaces of applications admit only pods. Put it in front of a
  controller in the cluster.
- Room on the nodes for 32 MiB of memory and 50 millicores more per instance of every
  version that declares a TCP port open to the network, whether or not the app
  [scales to zero](scale-to-zero.md#kubernetes): each of its pods carries a sidecar that
  reads whether it is used.
- A StorageClass for the closure store, `ReadWriteMany` where applications run on
  more than one node.

## Installing it

`telo deploy targets enroll` prints the line for a cluster beside the others, with the
enrollment token it shows once:

```sh
kubectl create namespace telo-agent && kubectl -n telo-agent create secret generic telo-agent-enrollment --from-file=token=/dev/stdin && helm install telo-agent oci://ghcr.io/telorun/charts/telo-agent --version <version> --namespace telo-agent --set enrollment.existingSecret=telo-agent-enrollment
```

The `kubectl` commands make the namespace and the Secret holding the token (it reads the
token from standard input); the chart's `enrollment.token` makes that Secret itself, at the
price of the token sitting in the release's values. Install into a namespace of your own
that is none of the agent's (see [the namespaces](#the-namespaces-it-makes)): the chart
refuses a release namespace the agent makes namespaces under. `helm uninstall` removes the
agent and leaves the applications running, and those that were [scaled to zero](scale-to-zero.md#upgrading-and-going-back)
asleep until an agent runs there again; installing again with the same Secret brings
back the same target, and a connection wakes what sleeps. An application meant to run
without an agent has scale to zero turned off first, and the agent's `limits.scaleToZero`
lifted before that where it is set.

The Helm release name stays the same for the life of the install, `helm upgrade` and
installing again included: every namespace the agent made binds `<helm release>-namespace`,
and the role a RoleBinding binds never changes. An agent installed under another name
refuses to start, naming the role its namespaces bind.

The agent's Deployment, ConfigMap, Role, RoleBinding and NetworkPolicy are named
`<helm release>-agent`, or the release name itself where that is `agent` or ends in `-agent`:
the release `telo-agent` has the Deployment `telo-agent`, and so has the release `telo`. Its
service account keeps the release name, as everything named `<helm release>-…` on this page does.
An install of a chart up to 0.10.2 is renamed by its next upgrade (see
[From 0.10.2 or older](#from-0102-or-older)).

The release name is also the install's identity: the chart writes it as `kubernetes.install`,
and the agent labels every namespace it makes, and the chart its pod,
`deploy.telo.run/install: <helm release>`. A namespace is an install's by that label, never by its name, so two
installs in one cluster (a staging and a production target) cannot take, relabel or delete
each other's namespaces even when their `namespacePrefix` values overlap (`acme` and
`acme-app`) or are equal. Give each install a prefix no other's names begin with: an
agent that finds a namespace with its own naming that carries another install's label (or none)
refuses it, saying so and naming the namespace, the other install and `namespacePrefix`. It
does not open for `<prefix>-state`, fails the rollout `apply_failed` for an app's
namespace, fails each volume `storage_unavailable` for an app that runs nothing but
keeps volumes, and fails the session for a session's.

Everything else is a value, so a configuration is a file:

```yaml
# values.yaml: a cluster with Gateway API and one Gateway for routes to attach to
enrollment: { existingSecret: telo-agent-enrollment }
namespacePrefix: telo
instances: { architecture: amd64, nodeSelector: { pool: apps }, tolerations: [{ key: dedicated, value: apps, effect: NoSchedule }], runtimeClassName: gvisor }
routing: { mode: auto }
gateway: { name: public, namespace: gateway-system, dataPlaneNamespaces: [gateway-system] }
certificates: { dns01Issuer: letsencrypt-dns, internalIssuer: telo-internal-ca }
storage: { storageClass: standard-rwo }
closures: { storageClass: standard-rwx, size: 50Gi, accessMode: ReadWriteMany }
network: { egressExcept: [10.0.0.0/8, 169.254.169.254/32] }
limits: { memoryMiB: 65536, instance: { cpuMillicores: 2000 }, preparation: { timeoutSeconds: 900, memoryMiB: 1536, cpuMillicores: 2000 }, grants: [prepare] }
sessions: { user: { uid: 1000, gid: 1000 }, resources: { memoryMiB: 2048, cpuMillicores: 1000 }, containers: { max: 4 } }
```

```yaml
# values.yaml: a cluster with an IngressClass and a certificate held outside Telo
enrollment: { existingSecret: telo-agent-enrollment }
namespacePrefix: telo
routing: { mode: auto, ingressClassName: nginx, ingressTlsSecret: telo-wildcard }
certificates: { external: true }
storage: { storageClass: gp3 }
closures: { storageClass: efs, size: 50Gi, accessMode: ReadWriteMany }
```

The chart refuses what contradicts itself, naming the values: neither or both of
`enrollment.token` and `enrollment.existingSecret`; `routing.mode: gateway` without
`gateway.name`; `routing.ingressTlsSecret` under a Gateway; an issuer beside
`certificates.external`; `gateway.create` without `gateway.name` and `gateway.className`;
and a value it has no name for, `imagePullSecrets` included (it is `image.pullSecrets`).

### Values

| Value | What it does |
| --- | --- |
| `image.repository`, `image.tag`, `image.digest`, `image.pullPolicy` | The agent's image: the chart's own version of it unless `tag` says otherwise, by digest where `digest` is set. |
| `image.pullSecrets` | Secrets of the release namespace that pull it; copied into every namespace that runs it. |
| `enrollment.token`, `enrollment.existingSecret`, `enrollment.existingSecretKey` | The token, or the Secret holding it (under `token` unless the key says otherwise; the name is rendered as a template). Exactly one of the first two. The agent waits while the Secret holds no token. |
| `namespacePrefix` | What every namespace the agent makes begins with (`telo`). |
| `instances.architecture`, `.nodeSelector`, `.tolerations`, `.runtimeClassName` | Where instances are scheduled, and the RuntimeClass they run under. |
| `runtimeImage.repository`, `runtimeImage.pullSecrets` | A mirror of the runtime images, pulled by digest, and what pulls from it. |
| `routing.mode`, `routing.ingressClassName`, `routing.ingressTlsSecret` | [Routing](#routing) on Ingress. |
| `gateway.name`, `.namespace`, `.dataPlaneNamespaces` | The Gateway routes attach to, and where its data plane runs. |
| `gateway.create`, `gateway.className` | Have the chart make that Gateway, with one HTTP listener admitting routes of every namespace, of that GatewayClass. The Gateway API's CRDs must be there. It has no HTTPS listener, so the target takes no [session](#sessions) on it. |
| `certificates.http01Issuer`, `.dns01Issuer`, `.internalIssuer`, `.external` | cert-manager ClusterIssuers, or certificates held outside Telo. |
| `storage.storageClass` | The StorageClass of volumes. |
| `closures.storageClass`, `.size`, `.accessMode` | The [closure store](#closures-and-preparations)'s claim. |
| `network.egressExcept` | CIDR ranges no instance reaches. |
| `limits` | The agent's `limits`: `memoryMiB`, `instance.cpuMillicores`, `preparation.{timeoutSeconds,memoryMiB,cpuMillicores}`, `grants` and `scaleToZero` (`required`: every app [scales to zero](scale-to-zero.md#requiring-it-on-an-agent)). |
| `sessions` | The agent's `sessions`: `user.{uid,gid}`, `resources.{memoryMiB,cpuMillicores}` and `containers.max`, and each [session](#sessions)'s claim: `storageClass` (the cluster's default class where it is left out) and `size` (`10Gi` where it is left out). |
| `resources`, `nodeSelector`, `tolerations` | The agent's own pod. |
| `controlPlane.upstream` | `http://<service>.<release namespace>.svc:<port>` of a control plane in this cluster whose own target this is (rendered as a template; `telo-control-plane` sets it). The agent reaches its control plane there. It routes none of that control plane's hosts: the `telo-control-plane` chart does (see [Its hosts](#its-hosts)). |
| `update` | `automatic` (default) or `manual`, the agent's `update`. |

`helm upgrade` with new values never takes the agent back to an older release: where the
agent has moved its own Deployment to a release newer than the chart's, the chart keeps
that image and release.

**With a GitOps controller** (Argo CD, Flux) owning the chart, set `update: manual`: the
agent then never changes its Deployment, which the controller would put back at its next
sync, and moves with the chart's version instead. Such an agent is reported as unsupported
once its control plane stops serving its release, until the chart is upgraded.

## The namespaces it makes

Every name begins with the prefix the agent is configured with (`telo` unless
`namespacePrefix` says otherwise):

| Namespace | What it holds |
| --- | --- |
| `telo-state` | The agent's records, as Secrets, and the Lease `agent`. It outlives the agent's own install. |
| `telo-closures` | The closure store, which keeps what each deployed version is made of, and the Jobs that prepare versions. It outlives the agent's own install. |
| `telo-stage-<project>-<stage>-<6 characters>` | The apps of one stage: what each runs, the claims of its volumes, and the Job that copies one of them while it is copied (see [One namespace for a stage](#one-namespace-for-a-stage)). |
| `telo-app-<app label>` | One app in a stage, with the same, in a namespace of its own: one with [namespace access](#namespace-access), and one first deployed by an agent or under a chart up to 0.11.0. `<app label>` is the label the app was given in that stage once and for good. |
| `telo-session-<id>` | One editor session: the claim of its workspace and its pods (see [Sessions](#sessions)). |
| `telo-edge` | The proxy that answers forwards and the host another target is sent to (see [Forwards](#forwards)), while there is one of either, and the session router (see [Session hosts](#session-hosts)), while the target takes sessions or shares. |
| `telo-check-a`, `-b`, `-c` | The network check's pods, only while it runs. |

Every namespace the agent makes enforces the `restricted` Pod Security standard and
carries the label `deploy.telo.run/install` (the Helm release name, which says whose it
is) and `deploy.telo.run/machine`; everything in it carries `deploy.telo.run/machine` too. `telo-agent
teardown` removes every stage's and every application's namespace, every session's with its claim, `telo-edge` and `telo-closures`. Without `--purge` it
keeps who the target is, the identity and the release keys, as records of `telo-state`,
and the volumes: a stage's or an application's namespace that holds a volume's claim stays with its
claims alone, everything else of the agent's in it removed, and an app that is deployed again after
the agent is enrolled again finds its volume there. With `--purge` the claims go
with their namespaces, `telo-state` goes too, last, and nothing labelled
`deploy.telo.run/machine` is left. The agent then waits to be removed: its own Deployment is its chart's, which it
has no right to delete, and `helm uninstall` finishes the job.

### One namespace for a stage

The apps of a stage share the namespace
`<namespacePrefix>-stage-<project>-<stage>-<6 characters>`. The project's and the stage's slugs are
cut to 28 characters together, and the 6 characters come from the stage's id, so a stage made again
under an old name is another namespace. Its labels say whose it is:

```console
$ kubectl get namespaces -l deploy.telo.run/role=environment -L deploy.telo.run/project,deploy.telo.run/stage
NAME                                STATUS   AGE   PROJECT   STAGE
telo-stage-acme-production-x7k2p9   Active   2d    acme      production
$ kubectl -n telo-stage-acme-production-x7k2p9 get services
NAME                            TYPE        CLUSTER-IP     EXTERNAL-IP   PORT(S)    AGE
app-billing-productio-k3x9q2    ClusterIP   10.96.41.7     <none>        8080/TCP   2d
app-todo-production-m4p7r1      ClusterIP   10.96.112.30   <none>        8080/TCP   2d
$ kubectl -n telo-stage-acme-production-x7k2p9 get pods -l deploy.telo.run/app-label=todo-production-m4p7r1
```

- `deploy.telo.run/project` and `deploy.telo.run/stage` are the whole slugs, and follow a rename.
  The namespace's name does not, and no policy selects by these two.
- `deploy.telo.run/stage-id` is the stage's id, by which the agent finds the namespace.

**Each app is kept apart in it.** Everything of an app is named `app-<app label>`, with a suffix where
there are several of a kind (`app-<app label>-egress`), and its pods carry
`deploy.telo.run/app-label: <app label>`. Its Service, its workload and its NetworkPolicies select by
that label, the namespace denies all other traffic, only the agent makes pods there, and no app
there is given an account token. So no app reaches a neighbour's port, Secret or volume.
**Whoever you give `kubectl` access to the namespace has access to every app in it**: who may read
Secrets there reads all of them, and deleting the namespace takes the whole stage's apps and
volumes.

**How long it is there.** From the first deployment of the stage's first app until its last app is
deleted and the last of its volumes with it. Deleting one app removes that app's objects alone. A
first deployment that fails leaves the namespace, where the cluster's own account of the failure
stays for as long as the cluster keeps events:

```sh
kubectl -n telo-stage-acme-production-x7k2p9 get events
```

**A deployment waits** while its stage's namespace cannot take it: the namespace is still being
deleted, or the agent cannot read the image pull secrets or the `routing.ingressTlsSecret` that the
namespace is given copies of, which it tries again every 30 seconds. The wait is at most the time the
version is given to start (`startSeconds` and 10 seconds more), after which the deployment fails as
`rollout_timeout`, saying what it waited for. Once the wait is over in time, the version has its whole
time to start. What runs or sleeps in the namespace is kept, scaled and started meanwhile.

**An app keeps the namespace it was first deployed to.** It has one of its own,
`telo-app-<app label>`, where its objects are named `app`, in these cases:

- it was first deployed by an agent up to 0.11.0, or under a chart or beside a control plane from
  before stages had namespaces. No upgrade moves it, since a move would stop it and copy its volumes;
- its first version has [namespace access](#namespace-access).

A stage from before the upgrade therefore stays spread over those namespaces, and its new apps
share one. An app that is moved to this cluster from another target lands in its stage's.

## The rights it holds

The agent holds rights inside a namespace only in the namespaces it makes and, for its own Deployment, its relay, the claimants of [offerings](#need-offerings) and the routes an earlier agent left, in its release namespace. Outside those it reads two objects by name: the Gateway `gateway.name` names, and the EndpointSlice `kubernetes` of `default`, which says at which ports the API server is reached. The chart gives
its service account two ClusterRoles:

- `<helm release>-cluster`, bound across the cluster: making and removing namespaces and
  watching them, listing nodes and IngressClasses, reading the two objects above,
  and writing a RoleBinding — the one that binds the role below, and no other;
- `<helm release>-namespace`, which the chart never binds: what the agent does inside a
  namespace of its own (its objects, its pods, a preparation's or a copy's Job, its Lease), and
  what gives an application [namespace access](#namespace-access) there: writing ServiceAccounts,
  Roles and RoleBindings, with `escalate` and `bind` on the Role `app`, since the agent does not
  hold the rules it gives.

Each namespace it makes is set up in order: made under `restricted`, then the RoleBinding
`agent` there, binding `<helm release>-namespace` to the agent's own service account, and
only then watched. `telo-state` is set up the same way before the agent takes its Lease.
Inside each namespace the agent watches only the kinds it keeps there; it watches nothing
namespaced across the cluster, and it watches its namespaces by the label
`deploy.telo.run/machine`. A refusal in one of its own namespaces makes it put its
RoleBinding there again.

Ownership is by label. The admission policy `<helm release>-confinement` keeps each of
the agent's rules inside its prefix's names and adds the label `deploy.telo.run/install`
holding this install's release name: a namespace is made only with it (and `restricted`),
changed only when the namespace carried it before and carries it after (a relabel cannot
take another's), deleted only when it carries it, and the RoleBinding `agent` is written
only in a namespace that carries it. A namespace without the label is refused like one of
another install; `deploy.telo.run/machine` decides none of it. `cluster_rights` proves
this with a dry run of `<prefix>-check-a` labelled with another install's value.

What gives an application rights is confined to that application: a ServiceAccount, a Role and
a RoleBinding other than `agent` are written, changed and deleted only where they are named `app`
in a namespace `<prefix>-app-…` of this install, never in a stage's, and that RoleBinding binds the Role `app` to the
account `app` of its own namespace and nothing else. The RoleBinding `agent` is never the agent's
to delete. What that account may do beyond its namespace is held by the same policy: see
[Namespace access](#namespace-access).

A NetworkPolicy the agent writes in its release namespace, where they guard its own pod, is an
offering's (see [Need offerings](#need-offerings)): named `<helm release>-offering-` and 16
lowercase hex digits, owned by the Service `<helm release>-relay` alone, selecting the agent's pod,
with no way out and no address range, admitting only namespaces labelled with this install, each by
its name, and only at single TCP ports from 10000 to 29999: a namespace `<prefix>-app-…` as a whole,
and in a namespace `<prefix>-stage-…` one app's pods, by exactly the labels
`deploy.telo.run/workload: app` and `deploy.telo.run/app-label`. The agent changes or
deletes no other there; a dry run of a NetworkPolicy `x` is refused by the policy.

The agent makes and changes no Ingress or HTTPRoute of its release namespace. It may list them
and delete one thing: a route an agent up to 0.10.2 made for its control plane's hosts, named
`control-plane-…` and labelled `deploy.telo.run/scope: control-plane`. It does so once another
route of the namespace leads the same hosts to the same Service; the policy refuses it the
deletion of any other, the `telo-control-plane` chart's own included. An Ingress the
agent writes anywhere carries only the annotations `deploy.telo.run/…`,
`cert-manager.io/cluster-issuer` and `nginx.ingress.kubernetes.io/backend-protocol`, so
none can configure the controller (a `configuration-snippet`). An annotation another
party wrote on an Ingress the agent keeps (a controller's own bookkeeping) is let through
while the agent's write leaves it as it was.

The relay's EndpointSlices are the agent's alone. The chart renders only the Service
`<helm release>-relay`; the agent holding the Lease creates `<helm release>-relay-ipv4` or
`-ipv6` in the release namespace, so a `helm upgrade` has nothing of them to conflict over.
The policy holds a slice the agent writes in the release namespace to those two names, labelled
`kubernetes.io/service-name: <helm release>-relay` and
`endpointslice.kubernetes.io/managed-by: telo-agent`, owned by that Service alone and
leading at most to one pod of the release namespace; a dry run of a slice labelled for
another Service is refused by it. Beside an application the only slice it admits is its Service's:
`app-activator`, labelled `kubernetes.io/service-name: app`, in a namespace `<prefix>-app-…`, and
`app-<app label>-activator`, labelled with the Service `app-<app label>`, in a stage's. It leads at
most to one pod of the release namespace, and is there while the app
[sleeps](scale-to-zero.md#kubernetes). `helm uninstall` removes the Service and Kubernetes
removes the slices with it.

Watches are streams of HTTP/2 connections to the API server, at most 200 to a
connection, so a cluster of a thousand namespaces holds a few dozen connections.

## What the agent's pod needs

- `TELO_AGENT_DRIVER=kubernetes`: the driver is offered in a pod of the cluster it drives,
  and nowhere else.
- Its configuration's `kubernetes` member (see [Configuration](#configuration)), with
  `install`, `relayService` and `namespaceRole` named: the agent refuses to start without
  them.
- Its own image in the pod's annotation `deploy.telo.run/image`, which the pod is given as
  `TELO_AGENT_IMAGE` through the downward API: the agent refuses to start without it. The
  chart writes it by tag unless `image.digest` is set; an update that fails is put back by
  the digest the pod runs, which its container runtime names.
- The labels `deploy.telo.run/role: agent` and `deploy.telo.run/install: <helm release>`,
  which the NetworkPolicies of the closure store, the preparations, the copies, the session
  router's control port and the sessions select it by (the chart sets both on the pod
  template).
- A service account holding [the rights above](#the-rights-it-holds), and in its own
  namespace reading its pods and their ReplicaSets and moving its own Deployment, which
  [updating itself](#updating-itself) takes, creating and writing the relay's EndpointSlices,
  keeping the NetworkPolicies of [offerings](#need-offerings), and listing and deleting
  Ingresses and HTTPRoutes, which the policy holds to those an earlier agent made.
- A readiness probe of `GET /readyz` on port 8090. It answers ready once the agent started,
  its settings are valid, the API server is reached, its control plane answered at the
  agent's generation, and the Lease is held or being waited for. A second agent beside the
  one that runs is ready while it waits, and is sent nothing of the relay: the relay Service
  `<helm release>-relay` selects no pod, and the agent holding the Lease leads it to its own
  pod through the EndpointSlice it makes of the Service's address family,
  `<helm release>-relay-ipv4` or `-ipv6`.

## What it reports

- **Capacity** is the allocatable CPU and memory of the Linux nodes `instances.*`
  selects, within the configuration's `limits` and the target's settings. A version is
  rolled out only where there is room for all of its instances and one more beside them.
- **Output** comes from the cluster's pod log API, and only while a pod is there: a pod
  that was removed takes its output with it. An app that exits before it is healthy has its
  pods removed with the failed rollout, so the last lines it wrote (20 at most, 1000
  characters, its secret values left out) are kept as the deployment's `error.detail`:
  `telo deploy` prints them and Studio shows them under the failed deployment. The API gives stdout and stderr together, so
  every line is shown as stdout, at the time the cluster read it.
- **Health**: a pod is ready once `/readyz` answers; whether the main port accepts
  connections is not part of it, as it is on a machine.
- **Routes** are reported as their routing layer took them; whether a host's certificate
  is issued is reported as unknown.
- **Addresses** are hosts. A cluster answers no port of its own, so on a target with no
  base domain a public address is unaddressed, saying "A cluster answers hosts only: give
  the target a base domain.", and a deployment that needs one fails with
  `routing_unavailable`, naming both steps: give the target a base domain, then deploy
  again. Once the target has a base domain each address shows its host there at once, as
  the address the next deployment is given; nothing is deployed by itself, and that next
  deployment runs with it.

## Volumes

A volume is a PersistentVolumeClaim in its app's namespace, named
`volume-<hash of the volume's id>`, or `app-<app label>-volume-<hash>` in a stage's, which the cluster provisions from `storage.storageClass`,
or from its default StorageClass where that is left out; it is never bound to a volume that
was there before. The target reports this as its one storage offering, `claim`, and a
volume asked for in any other offering is refused with `storage_unavailable`. A volume one
instance writes alone is `ReadWriteOnce`, and its app runs as a StatefulSet of one
replica; a shared one is `ReadWriteMany`, which its StorageClass must provision, or the
claim stays pending and so does the volume. A claim's size is what the volume asks for,
and is not changed afterwards.

An instance sees the claim's `files/` directory at the volume's place below `/state`; the
init container `volumes` (the agent's own image, as the instance's user) makes `files/` and
`copy/` there first. The claim outlives every version and the app itself: an app that goes
leaves its claims alone of what was its own, and with them its namespace, until each volume is
deleted or the app is purged. A volume is ready once its claim is bound, at the
capacity the claim was given.

### Moving an app with its volumes

A move of an app to another target copies its volumes, round after round, from
either end: a cluster sends its claims' files and receives a volume into a new claim, as a
machine does. Each step of a copy runs as a Job `copy-<hash of the volume's id>`
(`app-<app label>-copy-<hash>` in a stage's namespace) beside the app: the agent's own image running as the instance's user under
`restricted`, with no service-account token, the claim mounted, and a Secret of its name
holding a token of its own. Its pod reaches nothing but the agent's relay (the NetworkPolicy
`copies`), and the relay passes on only that copy's chunks, writes from a sender and reads
from a receiver, to the control plane under the agent's credential. What a step did is kept
in the agent's records before the Job goes on, and what the copy knows of the files is kept
beside them, in the claim's `copy/`, so a Job that is killed or evicted is followed by
another that goes on from there: chunks a receiver applied are not read again.

- A round while the app runs reads the claim beside its instance: a claim one
  instance writes alone is mounted on one node at a time, so that round's Job runs on the
  instance's node.
- The final round is sent only once no instance mounts the claim.
- A receiving app starts its first instance only once the final round is verified.
- Once the copy is over, a last Job empties `copy/`; the volume's files stay.

## Forwards

An app moved to another target keeps answering at its hosts here until DNS leads
them there: each host is forwarded to the other target's edge. A target moved to is
reached the same way. The operator sets nothing for either.

- **Forwarding from the cluster.** The agent runs a proxy, the Caddy release it is pinned
  to, as Deployment and Service `proxy` in `telo-edge`, and the routing layer leads each
  forwarded host there in place of the app's own route. The proxy runs under
  `restricted` with no service-account token, takes connections only from the routing
  layer's data plane, and verifies the other edge by the authority it is named with. It
  takes the client's address from the entry the routing layer added to
  `X-Forwarded-For`, and tells the other edge that address alone.
- **Back while still forwarded.** An app moved back to the cluster while the other
  target still forwards to it answers here what that target forwards, never sending it
  back. Once the forward is no longer asked for, the app's own route object is
  made, and the proxy's route at that host goes only once the routing layer took the
  app's.
- **Forwarded to the cluster.** The control plane gives the target a host of its own below
  its default base domain, and the routing layer leads it to the proxy, which answers there
  who a forwarding target is to it. The target reports `https://<that host>` as where it
  is reached — with the authority of `certificates.internalIssuer` where that issuer
  certifies the host on Ingress, and none otherwise, the public authorities verifying it —
  only once the route is taken and the host answers through it. Forwarded requests then
  reach each app's own route as any client's do. With no default base domain no
  other target is sent here; with `routing.mode: none` neither is any, and a forward from
  the cluster is refused.
- **`https` and `grpc` ports.** The proxy asks for everything over HTTP/1.1, so a `grpc` port
  is not reached while its host is forwarded. An `https` port is, where the other target is a
  cluster that routes it by Ingress. Back while still forwarded, neither is reached until the
  app's own route takes the host, as the proxy asks the Service in the clear.

The agent's own pod runs as user 65532, never root, with a read-only root filesystem
(its state directory and `/tmp` are `emptyDir` volumes), every capability dropped, no
privilege escalation and the runtime's default seccomp profile, so it passes `restricted`.

## What an application runs as

Every namespace of applications enforces the `restricted` Pod Security standard. An
instance is a pod that:

- runs as user and group 1000, never root, with every capability dropped, no privilege
  escalation, the runtime's default seccomp profile and a read-only root;
- mounts no service-account token, unless its version is given
  [namespace access](#namespace-access);
- writes only to its state directory (`/state`, gone with the pod), its volumes below
  it (each its claim's `files/`), and `/tmp`;
- reads the version it runs at `/telo`, read-only, which its init container `closure`
  fetched from the closure store and verified before the instance starts;
- has its memory and CPU requested and limited at what the deployment asks;
- runs on Linux nodes, with the node labels, tolerations and RuntimeClass the agent is
  configured with (`instances.*`), gVisor's or Kata's for one.

Its values are an immutable Secret of its namespace, named after the deployment.

**Rollouts.** An app is a Deployment that surges one pod and never has fewer
ready than asked (`maxUnavailable: 0`). A new pod takes traffic once `/readyz` has
answered for 10 seconds. A pod that is replaced stops taking new connections first,
waits the deployment's `drainSeconds`, and is then asked to end. An app with a
volume only one instance may write to is a StatefulSet of one replica instead. Its
replacement is made only after the pod it replaces is gone, even when that pod's node
cannot be reached, so the volume never has two writers.

**Network.** Each namespace denies all traffic, then admits for each app's pods:

- out: the cluster's DNS, the closure store's read port, and any address except
  link-local ones and the ranges in `network.egressExcept`. Another application's pods
  are kept out by their namespace's deny-all policy, those of the same stage too; list ranges there that an application must
  not reach and Telo does not make, such as a database outside the cluster;
- in: its routed ports, from the routing layer's data plane and the proxy of
  `telo-edge`. The data plane is the Gateway's `dataPlaneNamespaces` where they are
  named; otherwise any namespace that is not one of the agent's;
- in, where the version declares a TCP port open to the network: those ports and its
  sidecar's port `status`, from the agent's own pod alone (NetworkPolicy `wakeable`; see
  [Scale to zero](scale-to-zero.md#kubernetes)).

Three more policies, and two more ways out, come with [need offerings](#need-offerings) and
[namespace access](#namespace-access).

## Need offerings

An app that holds a [need offering](need-offerings.md) is reached at its Service,
`app.<prefix>-app-<app label>.svc`, or `app-<app label>.<namespace>.svc` in a stage's namespace, which has an entry for every port open to the network but the
provisioner's. An entry's number is the one the port was first declared with, and stays the same
for the life of the app whatever later versions declare; it changes only where a port
with a public address has to have that number, and claims are then made again. The provisioner's
own port has no entry: the agent calls it on a pod, and a deployment that gives it a public
address fails with `routing_unavailable`.

| NetworkPolicy | There while | Selects | Admits |
| --- | --- | --- | --- |
| `offering` | the app holds an offering | the application's pods | in: the agent's pod to the provisioner's port, the apps that claim from it to the other ports |
| `provisioned` | a version that runs has namespace access | every pod the agent did not make: those a provisioner has made there | in: that namespace and the claimants'; out: the cluster's DNS, that namespace and the API server |
| `egress` | always | the application's pods | gains the apps of the offerings it claims from, with the agent's pod at ports 10000 to 29999, and, with namespace access, the API server |

In a stage's namespace each of these is named `app-<app label>-…`. An app that claims, or that is
claimed from, is named in them by its namespace, and in a stage's namespace by its pods there too:
of two apps of one stage, one claiming, only that one is admitted.

- A deployment that uses a claim starts only once the offering's policies admit its application,
  what runs going on meanwhile, and fails with `apply_failed` after 15 minutes. It waits only for
  the offerings of the claims it uses: one that drops a need, or takes it from another offering, is
  not held back by the offering it leaves. Nobody but the claiming applications reaches the
  offering, sessions included.
- **An offering whose app [scales to zero](scale-to-zero.md#kubernetes) sleeps** while
  nobody is connected to it, and a connection of an application that claims from it starts it, as a
  call of the agent's to its provisioner does. Meanwhile the connections are led to the agent's pod,
  which admits those applications by a NetworkPolicy of its own per offering,
  `<helm release>-offering-<16 hex digits>` in the release namespace, which names them the same way, at the TCP
  ports held for that offering and no other. It is owned by the Service `<helm release>-relay`, so it
  goes with the chart and is written again after an install, and a teardown that leaves the chart
  removes it. A connection held while it starts is carried by the agent until it closes, so an update
  of the agent cuts it.
- **PostgreSQL:** [`cnpg-provisioner`](../provisioners/cnpg/README.md) needs the CloudNativePG
  operator 1.30 or newer in the cluster, and namespace access for its project.

### Namespace access

An application that declares the need
[`Kubernetes.NamespaceAccess`](https://github.com/telorun/telo/blob/main/modules/kubernetes/docs/namespace-access.md)
acts in a namespace of its own, `<prefix>-app-<app label>`, as a provisioner that drives an operator does. It is
given only to apps of the projects the target lists, by id; with none listed, to nobody:

```sh
telo deploy targets update k8s-1 --set 'namespaceAccess.allowedProjectIds=["prj_3kLm8NbV0x2Qa7Rt5Yw1Ze"]'
```

A deployment of any other project that needs it fails with `inputs_missing`, saying that the
target does not allow namespace access for the project. For one of a listed project the agent
makes, in that namespace, the ServiceAccount `app`, the Role `app` holding exactly the rules the
version asks for, and the RoleBinding `app`. The version's pods run as that account, with a token
the kubelet replaces mounted into the application's container alone, and read the need's fields
from their variables. An application that does not declare the need runs as any other: no token
and no rights.

**It is not given in a stage's namespace**, where an app would read every neighbour's Secrets with
it: an app whose first version declares the need has a namespace of its own from then on. Where a later version of an app that is there adds the need, its
deployment fails with `inputs_missing`, and what served goes on serving (where the need is
optional, it goes on without it):

```console
$ telo deploy ./todo
failed  dpl_6RmC1yUf8KsA3bGj7Xh4Dv
  The app needs values it does not have in this stage.  inputs_missing
  cluster (Kubernetes.NamespaceAccess): this app runs in its stage's namespace, where namespace access is not given: deploy it as a new app
$ telo deploy ./todo --name todo-operator --create --accept-source
healthy  dpl_9sVb3NcX7mKq1RtY5wZe2L
```

The new app starts with values, volumes and addresses of its own. Until the old one is deleted, each
deploy names the one it means with `--name`.

- **Listing a project is trusting it with its namespaces.** An application allowed to read Secrets
  also reads those the agent copies there: the image pull secrets, and with
  `routing.ingressTlsSecret` **the certificate and private key of the edge**. One allowed to
  write NetworkPolicies or pods decides who reaches its namespace.
- **What would reach beyond its namespace is refused**, whatever its rules allow, by the admission
  policy `<helm release>-confinement`, as it is to the agent. The account `app`
  - gives no rights and is routed by the agent alone: it writes no ServiceAccount, Role or
    RoleBinding, no Ingress, no object of the Gateway API, no EndpointSlice or Endpoints, which it
    does not delete either, no status of a Service, a pod, a claim, an Ingress or a route, and
    nothing of its Namespace, its status and finalizers included, so its `restricted` standard
    stays;
  - makes Services that lead to its own pods: none with `externalIPs`, `loadBalancerIP`, an
    `externalName`, or an annotation, which a load balancer or a DNS controller would follow, but
    the `cloud.google.com/neg: {"ingress":true}` GKE puts on Services itself. One of type
    `LoadBalancer` is allowed;
  - claims no volume by name and no data source of another namespace, and neither does a
    StatefulSet or a pod it makes;
  - writes NetworkPolicies that let others in, and none with a way out;
  - changes or deletes no NetworkPolicy, Service or claim the agent made there.
- **What it asks others to do is not refused.** An operator that acts on a custom resource does so
  with its own rights: it may make a `LoadBalancer` with any address, a route or a volume, or read a
  Secret of another namespace, for whatever the resource says. Allow a project whose applications
  write custom resources only where you would let it ask that operator yourself. Its pods, their
  priority and what they take of the nodes are bounded by nothing of Telo's: set a ResourceQuota
  where that matters.
- **The API server is admitted by its ports, with no address**: 443 and the ports of its
  endpoints (6443 on many clusters), since networks disagree on whether an address range matches
  it. An application with the access, and the pods it makes, therefore reach *any* address at
  those ports, those of `network.egressExcept` included. Where the EndpointSlice `kubernetes` of
  `default` is not there, the ports are not known and the deployment fails with `apply_failed`.
- **Taking a project off the list** removes the Role and the RoleBinding at once. Pods run on, and
  what they ask of the API server is answered 403. What a provisioner made keeps serving, since
  `provisioned` stays until a version without the need runs or the app is deleted, and new
  claims wait. Listing it again gives the rights back. Neither restarts a pod.
- **An agent that updated itself under a chart from before this** has no right to give it: its
  target offers no namespace access until `helm upgrade`, which the agent notices by itself.

## How objects are kept

The agent applies objects server-side under the field manager `telo-agent`. Each
object carries the hash of what was applied, in the annotation
`deploy.telo.run/applied-hash`. An object is applied again only when:

- what is wanted of it hashes otherwise;
- it was deleted;
- another writer took over a field the agent applied.

The agent watches what it made. A deleted object is applied again on the next event,
and so is a deleted namespace with everything in it. A watch that starts again lists
what it watches and applies what drifted meanwhile. A cluster
whose applications do not change sees no write from the agent. Objects that carry an
app's label and are no longer wanted are removed.

The agent's records are Secrets of `telo-state`. One record is one Secret, or one
Secret naming immutable Secrets of its content when it is larger than one Secret may
be. It changes in one write, made only against the version the agent last saw. A
second agent that believes it holds the cluster cannot overwrite what the first wrote.

**One agent at a time.** An agent takes the Lease `agent` of `telo-state` before it does
anything else, and renews it every 2 seconds. One that cannot renew it for 10 seconds
stops all work and exits. Another agent takes the Lease only once it has watched it go
15 seconds unrenewed, so the one before has stopped by then. An agent that ends lets go
of the Lease, and the next one takes it at once. A second replica of the agent waits.

**Installed again.** The agent's identity is a record of `telo-state` too, so `helm
uninstall` and `helm install` under the same release name with the same enrollment Secret
bring back the same target, holding what it held. The token in that Secret was taken once and is not used again.

## Closures and preparations

A deployed version runs a **closure**: the application with everything it loads,
prepared once for the cluster's platform. The agent keeps closures in the **closure
store** of `telo-closures`, which nothing of the chart owns, so `helm uninstall` leaves it
and every running application with it. What it is made of:

| Object | What it is |
| --- | --- |
| PersistentVolumeClaim `closure-store` | Where archives are kept, by digest. `closures.storageClass`, `closures.size` and `closures.accessMode` shape it. |
| Deployment `closure-store` | The store, from the agent's own image. One replica, replaced only once the one before is gone, on a `ReadWriteOnce` claim; two, spread over nodes, on `ReadWriteMany`. No account token, `restricted`. |
| Service `closure-store` | Port 8080 reads, port 8081 writes. |
| Secret `closure-store-key` | The store's key. Made once, and kept. |

**Who reaches it.** Application namespaces reach the read port and nothing else of it.
The agent alone reaches the write port, and every write is authorised by the key as
well. A read names the closure's digest and presents its token, which only the pods of
versions that run that closure are given: a pod presenting another closure's digest is
answered 403, and nothing lists what is kept. The store keeps an archive only once its
own unpack verified it as the digest it is written under. The agent removes archives no
deployment names any more.

**How an instance gets its version.** Each application pod starts with the init container
`closure`, from the agent's image pinned when the version first rolled out, so updating
the agent restarts no application. It streams the archive from the store, verifies it as
it unpacks it, and only then is it at `/telo`. A corrupted archive fails the init
container, and the instance never starts.

**Preparing a version.** Each preparation is a Job in `telo-closures`, with no account
token, under `restricted`, never retried in place (`backoffLimit: 0`) and ended at
`limits.preparation.timeoutSeconds`. Its pod has three steps over one scratch volume:
`stage` (the agent's image) places a copy of the agent's program and, for an uploaded
archive, fetches that archive and verifies it; `prepare` (the runtime image) runs
`telo deploy prepare`; `pack` (the agent's image) packs what was prepared, following no
link, and uploads it. Its one way out is the agent's **relay**, the Service
`<helm release>-relay` of the agent's namespace, which a NetworkPolicy lets it reach by
address and nothing else: not the closure store, not the API server, not the internet.
The chart's NetworkPolicy on the agent's own pod (selected by `deploy.telo.run/install`
as well as its role, so another install's agent in the same namespace is none of it) admits the
relay's port from preparation pods (`deploy.telo.run/role: preparation` in `telo-closures`),
from a volume copy's pods (`deploy.telo.run/role: copy` in a namespace of
`deploy.telo.run/role: environment`) and from a session's slot pods
(`deploy.telo.run/role: session-slot` in a namespace of `deploy.telo.run/role: session`, see
[Session containers](#session-containers)) alone, every one of those namespaces labelled
`deploy.telo.run/install: <helm release>` too.
It also admits ports 20000 to 29999, where the agent holds the connections of apps that [sleep](scale-to-zero.md#kubernetes), from the routing layer's data plane and `telo-edge` alone. The applications that claim from an
offering reach the ports of that offering there by a policy the agent keeps beside this one (see
[Need offerings](#need-offerings)).
The agent answers there only the address of a preparation pod it knows to be running,
and only what that preparation may ask: registry and source reads through the control
plane, one read of its own application archive, and one upload of its result.

**Building a source.** A source version (a workspace uploaded as it is edited) runs the same Job with
its steps changed: `stage` unpacks the source archive instead, `build` (the runtime image) runs
`telo deploy build` with the packages its lockfile fixes read through the relay's source reads, and `pack`
uploads the application archive the build wrote, read with no link followed. The agent verifies that
archive with its own reader as it arrives and streams it on to the control plane under the fencing token;
nothing is put in the closure store, and the control plane prepares the archive afterwards as any other.

**The preparation's token.** Each preparation has a Secret `prepare-<16 hex>` of its own,
named as its Job and owned by it, holding 32 random bytes under `token`. It is mounted into
`stage` and `pack` and never into `prepare`, which runs what the application brought. The
archive's read and the upload carry `Authorization: Bearer <token>`, and the relay refuses
either without that preparation's token (403), so a pod that took over another's address
gets nothing of it. An agent that restarts while a preparation runs reads its token back
from the Secret. The agent holds the control plane's credential; no preparation ever sees
it.

The agent treats the upload as hostile. It computes the closure's digest itself, holds
it to the closure's size and bounds, reads the closure's contract as it streams it into
the store, and only then sends it to the control plane from the store. A tree holding a
link out of itself, an oversized archive, or one that is not what it claims is refused.
A version that fails its check is reported with its diagnostics.

## Sessions

An editor session is the namespace `telo-session-<id>` (label `deploy.telo.run/role: session`,
`restricted` enforced), holding:

- the claim `storage` (`ReadWriteOnce`, of `sessions.storageClass` or the cluster's default class,
  `sessions.size` or `10Gi`): the session's workspace and its apps' state. It is kept while the
  session is suspended, and goes with the namespace when the session is deleted;
- the pod `front`, the session's front in the agent's image (`telo-agent supervisor front`), which
  serves the session's origin and owns its runs. An init container makes the claim's `workspace`
  and `state` directories as the session's user first;
- a pod per app (`app-<name>`) and one for the session agent (`agent`), each in the image of the
  telo release it runs on, by digest (from `runtimeImage.repository` where it is set), running the
  supervisor's slot role. Each gets the supervisor from the image its front was made with: an init
  container places it at `/runtime/supervisor`, so a slot made after the agent updated speaks what
  its front speaks. Each mounts the claim's `workspace` at `/workspace` and its `state` at
  `/state`, and is placed on the front's node by pod affinity, since the claim is one node's;
- NetworkPolicies: nothing in or out, but the agent's control connection to the front, the front
  to its slots' listeners and to the session agent's port in its slot (`agent`), the slots out to the cluster's DNS and any address but link-local ones
  and `network.egressExcept`, the apps' slots out to the agent's relay and the session's
  containers, the containers in from the apps' slots and out as the slots go, and the session
  router in on the front's session port and the ports the apps and the session agent listen on for
  a host.

Every pod is a bare pod that is never restarted (`restartPolicy: Never`), runs as `sessions.user`
(else user and group 1000) with the claim given to its group, mounts no service-account token, and
is placed where `instances.*` says. The session's resources (`sessions.resources`, else 2048 MiB
and 1000 millicores) are shared: the front a quarter at most, 128 MiB and 250 millicores at most,
and the rest alike to each slot and each of the containers `sessions.containers.max` allows. A
slot keeps the share it was made with until it is made again, since a pod's resources do not
change. A slot pod that cannot be placed on the front's node holds every app of its session back
until it is placed: the agent logs it as a warning, naming the node and what the pod asks.

A restarted agent finds the session's pods as they run, the tokens they were made with in their
own spec, and touches no run. A front that ended (its six hours over, or by itself) or a slot of
another runtime or user is made anew. Nothing is scheduled while the
[network check](#checks) has not passed.

### Session containers

With `sessions.containers.max` above 0, each session is served a container engine of its own, the
subset of the Docker Engine API the `docker` module's `Docker.Engine` sends. Every run of an app is
given `TELO_HOST_CONTAINER_ENGINE_URL=tcp://<ClusterIP of the relay Service>:<its port>` and
`TELO_HOST_CONTAINER_ENGINE_TOKEN`, a token of the session's own. The engine is answered on the
agent's relay: the session is the one whose app slot pod the request comes from, by its address,
and the token must be that session's (401 without one, 403 with another). The session agent's slot
pod, and any other path from a slot, is refused (403); only the apps' slots may reach the relay
port at all. The token is kept in the agent's records until the session's workload stops, so runs
keep reaching the engine across a restart of the agent.

Each container is a bare pod of the session's namespace (`deploy.telo.run/role: session-container`),
never restarted, on no claim and placed by no affinity, with one share of the session's resources
fixed when it is made. It differs from a session container on the docker driver, since the
namespace enforces `restricted`:

- it runs as the numeric user a create names (`User`, `999` or `999:999`), else as
  `sessions.user`, else as 1000, with supplementary group 0. A `User` that is a name or 0 is
  refused (400) naming `User`, so an image that runs only as root does not run here;
- every capability is dropped, privilege escalation is off and the runtime's default seccomp
  profile applies; its root filesystem is writable and it mounts no service-account token;
- there is no limit of processes per container: the node's pod PID limit applies;
- the node pulls its image as the pod starts, so a start answers only once the container runs,
  and an image that cannot be pulled or a pod that cannot be placed fails the start, naming why.

Its ports are reached at the pod's address, which inspect answers as each binding. The containers
go with the session's other pods when it is suspended, stopped or deleted.

A cluster takes sessions only while capability `sessions` is available, judged from the routing
layer: on a Gateway, while it has an `HTTPS` listener whose hostname is `*.<base domain>`, a
wildcard above it, or none (that listener holds the certificate; the agent reads the Gateway as it
tends); on Ingress, `certificates.external`
(with `routing.ingressTlsSecret`, a Secret whose certificate covers `*.<base domain>`), a
`certificates.dns01Issuer` for a public base domain, or a `certificates.internalIssuer` for one no
public authority vouches for. `routing.mode: none`, an HTTP-01 issuer alone, or an app
routing `*.<base domain>` itself leaves it unavailable, naming the value to set. Capability `shares`
is judged the same way.

### Session hosts

Every session host, and every host of a shared run (`telo run --share`), goes through one route:
the session router, `telo-router`, which the agent's image carries beside the agent. While capability
`sessions` or `shares` is available, `telo-edge` holds:

| Object | What it is |
| --- | --- |
| Deployment `router` | Two pods of `telo-router` (`deploy.telo.run/role: router`), replaced one at a time and only once the new one is ready, under `restricted` with no service-account token, placed where `instances.*` says. They run from the agent image the router's build was recorded with: an agent update moves them only when the router itself changed. |
| Service `router` | Port 80 to the pods' 8080. |
| Secret `router` | The token the agent controls the pods with (`token`), made once and kept. |
| Ingress or HTTPRoute `router` | One rule, `*.<default base domain>` to Service `router`. On Ingress it holds one certificate: of `certificates.dns01Issuer` for a public base domain, of `certificates.internalIssuer` for another, or `routing.ingressTlsSecret`'s with `certificates.external`. Under a Gateway, its listener holds the certificate. |
| NetworkPolicy `router` | In: port 8080 from the routing layer's data plane, the control port 8081 from the agent's pod alone. Out: the session pods of this target's session namespaces, and each present share's relay by its address alone. |

The agent hands every router pod the whole table of hosts — each session's origin to its front, each
port host to its app's pod, each share's hosts to its relay — and a host is reported routed once every
ready pod, and at least one, applied a table holding it: a pod that is not ready is sent no request. A pod is ready only once it holds a table, so it is sent no request
before; one whose agent is gone keeps serving its last table. A host no session holds is answered
`404 host_unrouted`. A session writes no route object, Service, EndpointSlice or certificate of its
own, so sessions coming and going change nothing the routing layer sees. The router's objects go once
neither capability is available, and `telo-edge` with them where no forward needs the proxy.

## Routing

`routing.mode` decides which layer routes an app's hosts:

| Mode | Routes on |
| --- | --- |
| `auto` (default) | What is configured before what is installed: a named Gateway (`gateway.name`), then an IngressClass (`routing.ingressClassName`), then the class the cluster marks default. Otherwise the one layer the cluster has. |
| `ingress` | Ingress, of `routing.ingressClassName` or the cluster's default class. |
| `gateway` | Gateway API's HTTPRoute, attached to `gateway.name` in `gateway.namespace`. |
| `none` | Nothing: no host is routed. |

`auto` refuses to start on a cluster with two usable layers and neither configured:

```sh
$ kubectl -n telo-agent logs deploy/telo-agent | tail -1
error: routing.mode auto found two usable layers, IngressClass nginx and Gateway API, and neither is configured. Set routing.mode, gateway.name or routing.ingressClassName.
```

Both layers route `http` ports. `https` and `grpc` ports are routed by Ingress alone,
through the annotation `nginx.ingress.kubernetes.io/backend-protocol`, which ingress-nginx
reads; on a Gateway such a host is refused, with that reason. A Gateway's listener must admit
routes from the `telo-stage-*` and `telo-app-*` namespaces and from `telo-edge`. The route objects of `telo-edge`
are named after the Service they lead to: `router` for the session hosts, `proxy-…` for the proxy's.

**A deployment keeps the protocol it rolled out with.** An agent up to 0.9.0 routed every port
as `http`, and what it rolled out stays routed so after the agent's update. The first
deployment after it routes an `https` or `grpc` port as declared: on Ingress its host then
reaches the port by that protocol; on a Gateway that deployment turns the host from routed to
refused. An Ingress is of one protocol, and the old one is removed before the next is made, as
a controller may refuse two that name one host. So the one deployment that changes a port's
protocol leaves its host unrouted for a moment.

**Timeouts.** An app that [scales to zero](scale-to-zero.md#timeouts-in-front-of-the-app)
holds its first connection until the app is ready, which a routing layer's own timeout may cut
short: Envoy Gateway after 15 seconds, ingress-nginx after 60. The agent sets none on a route.

**Certificates.** On Ingress each host's certificate comes from a cert-manager
ClusterIssuer:

- `certificates.http01Issuer` for a host a public authority vouches for;
- `certificates.dns01Issuer` for a wildcard, and for any host where no HTTP-01 issuer is
  named;
- `certificates.internalIssuer` for a host no public authority vouches for.

With `certificates.external`, certificates are held outside Telo, and
`routing.ingressTlsSecret` names a `kubernetes.io/tls` Secret of the agent's namespace.
Every namespace of applications gets a copy of it. Under a Gateway, the Gateway's listener
holds the certificate.

**The Secrets certificates are issued into** are cert-manager's, and are named
`app-<app label>-tls-<12 hex digits>` in a stage's namespace and `tls-<12 hex digits>` in an app's own. A host
that passes from one app of a stage to another gets a certificate of the new app's at once. By
default cert-manager keeps such a Secret, with the certificate and its private key, after the host
or the app is gone, and the agent does not delete it: in a stage's namespace it stays until that
goes. Once its host is gone you can delete it. Where cert-manager runs with
`--enable-certificate-owner-ref`, it goes by itself.

**Route health** is reported apart from whether the application answers. A route is
`routed` once its layer took it: an Ingress whose controller wrote an address, or an
HTTPRoute its Gateway accepted. It is `refused` when the Gateway said no, with the
Gateway's reason, or when nothing claimed it within two minutes. Ingress has no way to
say no, so a class nobody watches is told by that deadline.

## Updating itself

An agent its control plane no longer serves moves to the control plane's release by
itself. It verifies the release's signature, then changes its own Deployment
(`<helm release>-agent`, or the release name where that ends in `agent`) and nothing else of it: container `agent`'s image becomes the
release's signed multi-platform index, `<repository of its image>@sha256:…`, and the pod
template's annotations `deploy.telo.run/image` and `deploy.telo.run/release` name it.

The chart's Deployment rolls out one pod more and none fewer (`maxSurge: 1`,
`maxUnavailable: 0`). The new agent is ready while it waits for the Lease; the one before
then ends, lets go of the Lease, and the new one takes it. Running applications are not
restarted: each keeps the `closure` image it was pinned to.

If the new pod is not ready within three minutes, the agent puts its image and annotations
back — by the digest its own pod runs, as the cluster's runtime names it, even where the chart
installed it by tag — and reports the update failed, naming what the kubelet said of the new pod — for
example `the next release's pod telo-agent-77aa-y2 waits: ImagePullBackOff (…)`. It tries
again an hour later, if the control plane still serves another release. An agent whose
runtime names no digest of its image does not update itself, since it could not be put
back: install the chart with `image.digest`.

With `update: manual` the agent changes nothing and is reported as unsupported until you
upgrade its chart. Choose it where a GitOps controller (Argo CD, Flux) owns the
Deployment: an image the agent set would be reverted at the controller's next sync.

## Upgrading from 0.11.0 or older

One `helm upgrade` of the agent's chart. Apps deployed for the first time after it share
[their stage's namespace](#one-namespace-for-a-stage). Those already there stay in the namespaces
they have and are not restarted. An agent that updated itself before its chart was upgraded gives new
apps a namespace of their own, which they keep.

**There is no way back past this release once an app runs in a stage's namespace.** An agent up to
0.11.0, as after `helm rollback`, refuses to start and touches nothing:

```console
$ helm -n telo-agent rollback telo-agent
Rollback was a success! Happy Helming!
$ kubectl -n telo-agent logs deploy/telo-agent --previous
the ledger: runs/env_3KfP7sLm9QwX2vBn5RtZ8c does not read
```

Running apps run on, and Kubernetes restarts them where they crash. Apps that were
[scaled to zero](scale-to-zero.md#upgrading-and-going-back), in any namespace, answer nobody until an
agent of this release or a newer one runs, when the next connection starts each. Upgrade again to
have it, and turn scale to zero off before you try an older chart or agent.

## Checks

`telo deploy targets test` runs four checks on a cluster:

| Check | Passes when |
| --- | --- |
| `cluster_version` | The API server is Kubernetes 1.30 or newer. |
| `cluster_rights` | The agent's account may do across the cluster what the driver does there, and in `telo-state` what it does in each namespace it makes, binding `<helm release>-namespace` among it, and, once `namespaceAccess.allowedProjectIds` lists a project, what giving [namespace access](#namespace-access) takes; in its own namespace, it may write the NetworkPolicies of [offerings](#need-offerings). It may not read `kube-system`'s Secrets or pods, create a pod, a ServiceAccount or a Role there, delete a RoleBinding there, list every namespace's Secrets, or bind or escalate any other role. Server-side dry runs of the RoleBinding `agent` in `kube-system`, of deleting the agent's own namespace, of an EndpointSlice there labelled for another Service than the relay, of an EndpointSlice `x` in `telo-state`, of a NetworkPolicy `x` in the agent's own namespace, of a ServiceAccount, a Role and a RoleBinding `app` there, and of making `telo-check-a` labelled `deploy.telo.run/install` with another install's value, are refused by its confinement policy. Each right it lacks or holds beyond these is named. |
| `cluster_network_policy` | Real connections show policies enforced. A pod listens in `telo-check-a` behind a deny-all policy and a policy admitting `telo-check-c`. A pod in `telo-check-b` must not reach it, and one in `telo-check-c` must. |
| `cluster_closure_storage` | The closure store's StorageClass is there (the one named, or the cluster's default), its claim is bound, and the store answers. |

```sh
$ telo deploy targets test k8s-1
k8s-1  kubernetes  failing
  cluster_version          ok      v1.31.2
  cluster_rights           ok      confined by telo-agent-confinement
  cluster_network_policy   failed  a pod in telo-check-b reached telo-check-a across a deny-all policy; this cluster's network does not enforce policies. Install a CNI that does (Calico, Cilium) — nothing is scheduled until then.
  cluster_closure_storage  ok      standard-rwx, ReadWriteMany
```

## The whole stack in one cluster

The chart `oci://ghcr.io/telorun/charts/telo-control-plane` installs a control plane, its
Studio and its share relay, and the agent that makes the same cluster its target `local`,
with one command. The agent is the `telo-agent` chart of the same release, carried inside
it: every value above is written under `agent.` there.

```sh
kubectl create namespace telo
helm install telo oci://ghcr.io/telorun/charts/telo-control-plane --version <version> --namespace telo \
  --set baseDomain=apps.acme.example \
  --set agent.routing.ingressClassName=nginx --set agent.routing.ingressTlsSecret=acme-wildcard \
  --set agent.certificates.external=true
kubectl -n telo exec deploy/telo-control-plane -c control-plane -- /telo-control-plane sign-in
```

The control plane answers at `https://telo.<baseDomain>` (or `controlPlane.host`), Studio
at the same address (or `studio.host`), and applications and sessions at
`<label>.<baseDomain>`. Point one wildcard DNS record, `*.<baseDomain>`, and the control
plane's and Studio's hosts at the routing layer. The chart routes those two hosts itself, on
the layer the agent's values name unless you name another: see [Its hosts](#its-hosts).

The store is SQLite on a claim. With the
[CloudNativePG](https://cloudnative-pg.io) operator in the cluster, one value gives the control
plane a PostgreSQL of its own instead: `--set database.cnpg.enabled=true` (see
[Its database](#its-database)).

| Value | What it does |
| --- | --- |
| `baseDomain` | The base domain of the target `local`, which the control plane makes at its first start (`prepare` granted). Required while `agent.enabled`. It seeds the target once: a later change of the value moves nothing, and the target's domain is changed with `telo deploy targets update local --base-domain <domain>`. |
| `controlPlane.host` | The control plane's host; `telo.<baseDomain>` where it is left out. |
| `deployments.enabled` | `true`. `false` makes a control plane for editor sessions alone (`TELO_CONTROL_PLANE_DEPLOYMENTS_ENABLED`): deploying, promoting, rolling back and redeploying are refused and Studio offers none of them; what already runs keeps running. |
| `studio.enabled`, `studio.host` | Studio, at the control plane's host or at a host of its own. Off, its paths say how Studio desktop connects. |
| `image.*` | The control plane's image, the chart's version unless `tag` or `digest` says otherwise. |
| `replicas` | 1. More only with a PostgreSQL (`database.cnpg.enabled` or `database.existingSecret`), and `blobs.url` and `backups.url` on `s3://`. |
| `database.cnpg.enabled` | `false`. `true` makes the PostgreSQL: a CloudNativePG `Cluster` named `<release>-control-plane-db`. |
| `database.cnpg.instances`, `.storage.size`, `.storage.storageClass`, `.imageName`, `.resources` | The Cluster's own fields of these names: 1 instance, `10Gi`, the cluster's default class, and a PostgreSQL 18 image pinned by tag and digest. |
| `database.existingSecret`, `.existingSecretKey` | A Secret holding the URL of a PostgreSQL you run (under `url` unless the key says otherwise). |
| `database.existingCaSecret`, `.existingCaSecretKey` | A Secret holding the authorities that PostgreSQL's certificate is verified by, where no public one vouches for it (under `ca.crt`). |
| `encryptionKey.existingSecret`, `.existingSecretKey` | A Secret holding the encryption key (under `key`). Where unset, the chart keeps one beside a PostgreSQL: see [The encryption key](#the-encryption-key). |
| `blobs.url`, `blobs.existingSecret` | Where content is kept (`s3://…`), and a Secret whose keys (`AWS_ACCESS_KEY_ID`, …) the control plane is given as they are, for the content alone; the share relay is given neither them nor the session agent's Secret. |
| `backups.url`, `backups.existingSecret` | Where backups go, and a Secret with the same keys for the backups alone, which an `s3://` URL requires. The control plane and the share relay are given it as `TELO_CONTROL_PLANE_BACKUP_AWS_…`. |
| `persistence.storageClass`, `.size` | The claim `<release>-control-plane-state` (`10Gi`), made while the store, blobs or backups are in files, and kept by `helm uninstall`. |
| `name` | What people see the control plane called (`TELO_CONTROL_PLANE_NAME`); its host where left out. |
| `trustedProxies` | The proxies whose `X-Forwarded-For` is believed: the routing layer's data plane. |
| `sessions.maxPerOwner`, `shares.maxConnectedPerOwner`, `shares.maxBytesPerSecond`, `packageUpstream` | The control plane's settings of the same names. |
| `sessions.maxKeptPerOwner`, `sessions.maxRunningSeconds`, `sessions.retentionSeconds` | `TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER`, `…_MAX_SESSION_RUNNING_SECONDS` (0 or 600 to 21600) and `…_SESSION_RETENTION_SECONDS` (0 or 3600 to 3153600000); 0 leaves the default (no cap, 6 hours, 30 days). `maxKeptPerOwner` below `maxPerOwner` is refused at render. |
| `terms.title`, `terms.body` | The terms signing in accepts (`TELO_CONTROL_PLANE_TERMS_FILE`), kept in a ConfigMap the pod reads; one without the other, or the two above 64 KiB as the file is rendered (bytes, not characters), is refused at render, and a change restarts the pod. |
| `sessionAgent.definition`, `sessionAgent.existingSecret` | The co-resident session agent's file (`name`, `title`, `description`, `port`, `portEnv`, `tokenEnv`, `source`, `env`, `secrets`; a key it does not know is refused at render), and a Secret whose keys are the secrets it names. |
| `routing.mode`, `.ingressClassName`, `.ingressTlsSecret`, `gateway.name`, `.namespace`, `certificates.http01Issuer`, `.dns01Issuer`, `.internalIssuer`, `.external` | How the control plane's and Studio's hosts are routed, where that is not as the agent routes: see [Its hosts](#its-hosts). |
| `resources`, `nodeSelector`, `tolerations` | The control plane's pod. The pods of `database.cnpg` take the last two as well. |
| `agent.*` | The `telo-agent` chart's values. `agent.enabled: false` installs a control plane alone; `agent.update` stays `manual` (`helm upgrade` moves the agent with its control plane). |

### Its hosts

The chart routes the control plane's host, and Studio's where it is another, to Service
`<release>-control-plane` at port 80: one Ingress or HTTPRoute per host in the release
namespace, `<release>-control-plane` and `<release>-control-plane-studio`.

With none of the top-level `routing`, `gateway` and `certificates` values set, the agent's
apply (`agent.routing`, `agent.gateway`, `agent.certificates`), so an install with an agent has
nothing to add. **Setting any one of them replaces all three of the agent's sections** for these
hosts, never a part: set there whatever the hosts need, the layer and the certificate alike.
Applications and sessions stay on the agent's.

| `routing.mode` | The hosts are routed on |
| --- | --- |
| `auto` (default) | The Gateway `gateway.name` names, otherwise Ingress of `routing.ingressClassName`. With neither and an agent, Ingress of the class the cluster marks default, or of its one class. |
| `ingress` | Ingress, of `routing.ingressClassName` or the cluster's default class. |
| `gateway` | HTTPRoutes attached to `gateway.name` in `gateway.namespace` (the release namespace where that is unset). |
| `none` | Nothing: you route Service `<release>-control-plane`, port 80, to both hosts yourself. |

The one class of a cluster that marks none default is found by asking the cluster, which
`helm template` and Argo CD do not: name it in `routing.ingressClassName` there.

**Certificates.** On a Gateway, its listener holds them. On Ingress each host needs a source,
and the install is refused without one, naming the values:

- `certificates.external`: the certificate is held outside, the controller's own or the one in
  `routing.ingressTlsSecret`;
- `routing.ingressTlsSecret`, a `kubernetes.io/tls` Secret of the release namespace. The agent's
  (`agent.routing.ingressTlsSecret`) counts for a host one label below `baseDomain` alone;
- `certificates.http01Issuer`, else `certificates.dns01Issuer`, for a host a public authority
  vouches for;
- `certificates.internalIssuer` for a host none does.

Whether the layer took a route is the route's own status to say:

```sh
kubectl -n telo get ingress     # or httproute, on a Gateway
```

### Its database

Without `database` values the store is SQLite on the claim, which one pod holds at a time.

**A PostgreSQL the chart makes.** Install the CloudNativePG operator once for the cluster, then
set `database.cnpg.enabled=true`. It is tested with CloudNativePG 1.30. The chart makes the `Cluster`
`<release>-control-plane-db`, and the operator its database, its user and their credentials, in
the Secret `<release>-control-plane-db-app`. The control plane reads the URL there (`uri`) and
connects over TLS, trusting for it only the Cluster's own authority (`ca.crt` of
`<release>-control-plane-db-ca`), which the operator renews with no restart. The NetworkPolicy
`<release>-control-plane-db` keeps every application and session away from it.

- The release name has at most 33 characters: the Cluster's has at most 50.
- Another major version in `database.cnpg.imageName` upgrades the database in place, offline.
- With one instance a node drain restarts the database; more of them is
  `database.cnpg.instances`.
- The chart configures no backup of the Cluster. The control plane backs its store up once a day,
  to `backups.url` or the claim.

**A PostgreSQL you run.** Put its URL in a Secret and name that in `database.existingSecret`. Its
certificate is verified by the public authorities, or by those in `database.existingCaSecret`
alone where that is set; TLS is then required, and `sslmode=disable` in the URL refuses the
start. For a Cluster of your own CloudNativePG:

```yaml
database: { existingSecret: shop-db-app, existingSecretKey: uri, existingCaSecret: shop-db-ca }
```

**From SQLite to PostgreSQL.** Set either on an install that has run on SQLite. The next start moves
the store into the empty database, with every account, project and target, and the chart takes
the key along. Blobs and backups stay on the claim. To keep those on `s3://` instead, name the
buckets in an upgrade of its own afterwards, since the move reads the claim. That first start on
the database must have succeeded before blobs and backups move, after a reinstall too. Nothing copies
them: the claim stays, and content the bucket does not hold is uploaded and prepared again when
it is needed. Nor is a store moved from one PostgreSQL to another: naming another database
leaves it behind.

A database that does not answer yet is waited for, 5 minutes at most, and the pod has 8 minutes
to start before Kubernetes restarts it.

### The encryption key

What the store holds is sealed by a key. On SQLite the control plane makes one in a file on the
claim. With a PostgreSQL and no `encryptionKey.existingSecret`, the chart keeps it in the Secret
`<release>-control-plane-encryption-key` (`key`): Helm makes that Secret empty, and the init
container `encryption-key` fills it once, with the key of the claim's file where there is one and
a new key otherwise. A Secret that holds a key is never changed by an ordinary upgrade, a reinstall or
a sync. **Never have it replaced**: `helm upgrade --force`, Flux's `upgrade.force` and Argo CD's
`Replace=true` write the chart's empty Secret over it, and the key is then only in your backup.

**Back that key up.** No backup of the control plane or of the database holds it, and the
store cannot be read without it:

```sh
kubectl -n telo get secret telo-control-plane-encryption-key -o jsonpath='{.data.key}' > encryption-key.b64
```

Where the Secret is lost, the next pod to start puts the claim's file, or a new key where there
is none, in the Secret made in its place, and a control plane whose store another key sealed
refuses to start with `encryption_key_mismatch`. Nothing in the store is overwritten. To put the
key back, upgrade with your values and the installed version, which makes the Secret again, then
write the key into it and start the pods anew:

```sh
helm upgrade telo oci://ghcr.io/telorun/charts/telo-control-plane --version <version> -n telo -f values.yaml
kubectl -n telo patch secret telo-control-plane-encryption-key -p "{\"data\":{\"key\":\"$(cat encryption-key.b64)\"}}"
kubectl -n telo rollout restart deployment/telo-control-plane
```

A pod the upgrade itself starts may fill the Secret with another key first and refuse to start;
the patch and the restart mend that too. For the same reason, leave
`encryptionKey.existingSecret` set where an install has used it.

### What it makes

Deployment, Service, ServiceAccount and NetworkPolicy
`<release>-control-plane`; the routes, the database and the key's Secret above; the claim
`<release>-control-plane-state`; and the agent's own objects, the Deployment `<release>-agent`
among them. The pod's containers are `control-plane`, `relay` (the share relay, at the pod's
address, reached by the session routers alone) and `enrollment` (the agent's image, carrying the
control plane's enrollment token into Secret `<release>-enrollment`, which the agent reads), after
the init container `encryption-key` (the agent's image too) where the chart keeps the key. The
pod's account may read and update those two Secrets and nothing else. The NetworkPolicy admits
port 8080 from the agent's pod (the one labelled `deploy.telo.run/install: <release>`) and from namespaces the agent did
not make (the routing layer's data plane), and the relay's port from the session routers of
`<namespacePrefix>-edge` (that namespace labelled `deploy.telo.run/install: <release>` too) alone. The pod pulls with
the secrets of `image.pullSecrets` and, where it runs the agent's image, `agent.image.pullSecrets`,
and those containers with `agent.image.pullPolicy`. With `agent.enabled: false` and a key the
chart keeps, the agent's image is still pulled, for the init container alone.

It refuses at render, naming what to set:

- no host for the control plane; no `baseDomain` while `agent.enabled`; `studio.host` with
  `studio.enabled: false`, or equal to the control plane's host; either host an IP address;
- hosts nothing routes: `agent.enabled: false` with no `gateway.name`, `routing.ingressClassName`
  or `routing.mode`;
- a host on Ingress with no certificate;
- `replicas` above 1 without a PostgreSQL and `s3://` blobs and backups;
- an `s3://` `backups.url` without `backups.existingSecret`;
- `database.cnpg.enabled` beside `database.existingSecret` or `database.existingCaSecret`, or
  with a release name above 33 characters; `database.existingCaSecret` without `database.existingSecret`;
- `agent.update: automatic`; an `agent.enrollment.token`; and what `telo-agent` refuses.

`helm install` and `helm upgrade` also look at the cluster, which `helm template` and Argo CD do
not, and refuse `database.cnpg.enabled` where no CloudNativePG operator is installed; values that
start an empty SQLite store while the release's Cluster is still there; and values that put the
store in a PostgreSQL and the blobs and backups on `s3://` in one step, where the store is still
SQLite on the claim.

### Running it

**Accounts and settings** stay commands in the pod (`kubectl exec -i` for what reads
standard input):

```sh
plane() { kubectl -n telo exec -i deploy/telo-control-plane -c control-plane -- /telo-control-plane "$@"; }
plane sign-in
plane users add ana@acme.example --role deployer --project shop
plane users block ana@acme.example   # also `unblock`, `list`, `remove` and `reset`, by email or id
kubectl get secret oidc -n telo -o jsonpath='{.data.secret}' | base64 -d \
  | plane identity-providers add oidc --issuer https://login.acme.example --client-id telo --client-secret-file -
plane origins add https://studio.acme.example
plane ca set --input - < acme-ca.pem
plane release import --bundle - < telo-control-plane-<version>-linux-amd64.tar
telo deploy targets update local --max-sessions 8
```

**Upgrading** is `helm upgrade`: the control plane and its agent move together, and the
control plane takes a backup before it changes its store's schema. A `helm rollback` across
a schema change is refused `schema_newer`; the way back is `restore` from that backup.
`helm upgrade --reuse-values` leaves out the defaults of values newer than the installed chart,
so setting `database.cnpg.enabled` beside it is refused: use `--reset-then-reuse-values`, or give
your values with `-f`.

Whether an upgrade interrupts the control plane depends on where it keeps its state:

| Store | Blobs and backups | An upgrade |
| --- | --- | --- |
| PostgreSQL | both `blobs.url` and `backups.url` on `s3://` | Rolls (`RollingUpdate`): a new pod is ready before an earlier one stops, with one replica too. |
| PostgreSQL | either one on the claim | Stops the pod, then starts the new one (`Recreate`): the claim is one pod's at a time. |
| SQLite | anywhere | The same: `Recreate`. |

So a PostgreSQL alone does not make upgrades roll; to have them, move blobs and backups to
`s3://` as well (see [Its database](#its-database)). The upgrade that moves them may itself
interrupt the control plane. Deployed applications keep running in every case. A stream or a
`telo run --share` tunnel held by a pod that is replaced is closed, and its client connects again.

**Uninstalling** keeps the state claim, the database (the Cluster
`<release>-control-plane-db`, which goes on running), the encryption key's Secret and everything
the agent made, so installing again under the same release name
brings them back; apps that were scaled to zero stay asleep until an agent runs there
(see [Scale to zero](scale-to-zero.md#upgrading-and-going-back)). Argo CD neither prunes nor
deletes the claim, the Cluster or the key's Secret. To remove everything:

```sh
plane targets teardown --purge
kubectl -n telo exec deploy/telo-agent -- /telo-agent teardown --purge --yes
helm uninstall telo -n telo
kubectl -n telo delete pvc telo-control-plane-state
# with database.cnpg.enabled
kubectl -n telo delete clusters.postgresql.cnpg.io telo-control-plane-db
kubectl -n telo delete secret telo-control-plane-encryption-key
```

**A control plane with no agent** (`agent.enabled=false`, `controlPlane.host` set) is routed by
the chart where you name the layer, here on a Gateway:

```sh
helm install telo oci://ghcr.io/telorun/charts/telo-control-plane --version <version> --namespace telo \
  --set agent.enabled=false --set controlPlane.host=telo.acme.example \
  --set gateway.name=public --set gateway.namespace=gateway-system
```

With `routing.mode=none` you route Service `<release>-control-plane` (port 80) to
`https://<controlPlane.host>` yourself. For Studio desktop alone add `studio.enabled=false`, and in Studio
desktop choose **Add server…** under **Run on** with that address. Its targets are other machines and
clusters, enrolled as ever.

### From 0.10.2 or older

Two installs need one more value, and are refused before anything changes until they have it:

- **No agent, and the hosts routed by you** (`agent.enabled=false` with none of the `routing`,
  `gateway` and `certificates` values): set `routing.mode=none`. Or name the layer and remove your own
  route, and the chart routes the hosts.
- **Hosts on Ingress with no certificate source.** An agent up to 0.10.2 made no route for such a host and said so only in the target's details, so it is unanswered, or you route it yourself. Where you do, set `routing.mode=none`. Otherwise name an issuer or a Secret. Where the controller itself holds the certificate, set `routing.mode=ingress` and `certificates.external=true`, with `routing.ingressClassName` if the class is not the cluster's default. `agent.certificates.external=true` does the same and also routes every application host that was refused for this reason.

A deployer that may not list IngressClasses names the routing layer's class or mode
(`agent.routing.ingressClassName` or `agent.routing.mode`), and the chart lists none.

What else the upgrade does, once:

- **The agent is renamed** where the release name does not end in `agent`: the Deployment `telo` becomes
  `telo-agent`. The earlier one goes before the new one runs, so for as long as its pod takes to
  start there is no agent: running applications are unaffected, while new sessions, deployments and
  connections to what [sleeps](scale-to-zero.md#kubernetes) wait. Commands of your own that name
  `deploy/telo` name `deploy/telo-agent` from then on.
- **The chart takes over the hosts, which stay routed.** It makes its routes beside those the
  agent made (`control-plane-…`), and the new agent removes an old one once the routing layer
  took the chart's where the old one leads: for an Ingress, an Ingress at an address of the old
  one's status; for an HTTPRoute, one on the same Gateway. Every other stays, one without an address
  included, so a host is not left unanswered while its DNS leads to it (another class or controller, or the other routing
  layer): after two minutes the agent's log names it with the command that removes it, to run
  once the host's DNS leads to the chart's route. An upgrade that turns the agent off leaves them to you:
  `kubectl -n telo delete ingress -l deploy.telo.run/scope=control-plane` (or `httproute`).
- **Certificates stay in the Secrets they were issued into** (`tls-…`), which the chart's Ingresses
  name too. Where cert-manager runs with `--enable-certificate-owner-ref`, such a Secret goes with
  the old Ingress and the certificate is issued again, which cert-manager may begin only at its
  periodic resync, hours later. Annotating the chart's Ingress has it looked at at once:
  `kubectl -n telo annotate ingress telo-control-plane reissue=now --overwrite` (and
  `telo-control-plane-studio` where `studio.host` is set).
- **The target's detail `controlPlaneRoutes` is gone**: ask the routes themselves, as
  [above](#its-hosts).

`helm rollback` to such a chart removes the chart's routes, and the earlier agent writes its own
again once it runs: until then the hosts are not answered.

## Configuration

The agent reads the `kubernetes` member of its configuration file. The `telo-agent`
chart writes it from its values, so the names are the chart's:

```yaml
kubernetes:
  namespacePrefix: telo
  stageNamespaces: true                              # the apps of a stage share a namespace
  install: telo-agent                                # <helm release>
  image: { pullSecrets: [acme-pull] }                # what pulls the agent's own image
  relayService: telo-agent-relay                     # <helm release>-relay
  namespaceRole: telo-agent-namespace                # <helm release>-namespace
  confinementPolicy: telo-agent-confinement
  instances: { architecture: amd64, nodeSelector: { pool: apps }, tolerations: [{ key: dedicated, value: apps, effect: NoSchedule }], runtimeClassName: gvisor }
  runtimeImage: { repository: registry.acme.example/telo, pullSecrets: [acme-pull] }
  routing: { mode: auto, ingressClassName: nginx, ingressTlsSecret: acme-wildcard }
  gateway: { name: public, namespace: gateway-system, dataPlaneNamespaces: [gateway-system] }
  certificates: { http01Issuer: letsencrypt-http, dns01Issuer: letsencrypt-dns, internalIssuer: acme-internal-ca }
  storage: { storageClass: standard-rwo }
  closures: { storageClass: standard-rwx, size: 50Gi, accessMode: ReadWriteMany }
  network: { egressExcept: [10.0.0.0/8, 169.254.169.254/32] }
```

The agent refuses to start on contradictory settings, and names them:

- `routing.mode: gateway` without `gateway.name`;
- `routing.ingressTlsSecret` under a Gateway;
- an issuer named beside `certificates.external`.

The agent's own image, which the checks, the closure store and each preparation's `stage`
and `pack` run, is its pod's, never the configuration's. `image.pullSecrets` and
`runtimeImage.pullSecrets` name Secrets of the agent's namespace that are copied into
every namespace running those images. `relayService` is the chart's relay Service, and
`namespaceRole` the ClusterRole the agent binds in each namespace it makes. `stageNamespaces` is no
value of the chart's: it says that the chart's admission policy knows
[stages' namespaces](#one-namespace-for-a-stage), and without it each new app has one of its own.

The top-level `update` (`automatic` unless set) says whether the agent updates itself.

The memory and CPU limits are the configuration's top-level `limits`, as on a machine.
