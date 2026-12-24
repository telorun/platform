---
status: draft
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio, packages/agent-protocol, docs]
refinement: not-ready
---

# Scale to zero: an environment runs only while it is used

## Problem

A deployed environment runs its instances all the time, even when it answers one request a day: a webhook receiver, an admin tool, a preview environment, a need provisioner called only when a claim changes. Every host pays their memory and processes for nothing. A deployer has no way to say "start this when someone connects, stop it when nobody has for a while", which Knative, KEDA, Azure Container Apps and Cloud Run all offer as scale to zero.

Whoever runs the machines also needs to make it the rule rather than an option. A provider running one control plane per tenant, with a free plan whose tenants get scale to zero, must make every environment on its machines scale to zero and refuse always on. The tenant is the admin of its control plane, so the rule must sit where that admin cannot lift it: the machine's configuration.

The deploy protocol's members, rules and codes and the `telo deploy scale --scale-to-zero` flags are `plans/2026-12-23-scale-to-zero.md` in telorun/telo ("the contract" below). This half implements them and waits for the telo release carrying them and a pin bump.

## Constraints

- Must be able to enforce scale to zero for the whole control plane or agent instance

## Surface

**Added**

- Control plane, as the contract defines them: feature `scale.toZero` listed; `Scale.scaleToZero`, `Environment.scaleToZero`, `Environment.scaledToZero` and `Limits.scaleToZero` served; `network_port_missing` raised.
- Agent configuration: `limits.scaleToZero` in `/etc/telo-agent/config.yaml`, whose one value is `required`: every environment on this agent scales to zero. Left out, the deployer chooses.
- Helm values: `limits.scaleToZero` on the `telo-agent` chart, `agent.limits.scaleToZero` on `telo-control-plane`.
- Agent configuration the chart renders: `kubernetes.activatorPortRange`, `"20000-29999"`; no Helm value.
- Agent protocol: feature `scaleToZero`; member `scaleToZero` of an environment's item and of `held`; observed `scaledToZero`; `facts.limits.scaleToZero`; outcome code `network_port_missing` in `scaling`.
- Kubernetes, seen in the cluster: container `connection-proxy` (the agent's hidden command of that name) with port `connections` in the pods of an environment that scales to zero, answering `GET /idle` with `idleSeconds`; EndpointSlice `app-activator` beside a sleeping environment's Service `app`; ports 20000 to 29999 of the agent pod, admitted by the agent chart's NetworkPolicy; the right to write those slices, in the agent chart's `<release>-namespace` ClusterRole and its confinement policy.
- Studio: a **Scale to zero** switch on the environment, and **Scaled to zero** where the ready count is.
- `docs/scale-to-zero.md`.

**Changed**

- As the contract defines them: `Scale.replicas` optional; `scale` refused with `network_port_missing`; `Environment.replicas`, `readyReplicas` and `scaleStatus` of an environment that scales to zero; `DeploymentSpec.inputs` on every deployment past `preparing`, with typed `ports`.
- Kubernetes: the Service `app` leads to a named target port in place of a number.

**Removed**

None.

## Vocabulary

None. Net count 0.

## Impact

**Performance:** nothing changes for an environment that does not scale to zero. On Kubernetes one that does passes its traffic through a small proxy in its own pod and is asked for its quiet time once per look; on the host driver it passes through the agent. The first connection to a sleeping environment waits for a whole start: the app's boot, and on Kubernetes scheduling, volumes and the closure too.
**Complexity:** one activator in the agent, switched per driver; a connection counter in the packet filter; a frozen container and answer held by a vector; one connection-copying proxy shared by the activator, the host driver and the pod container; an idle look per driver; one stored boolean, one limit and one state carried through the agent protocol; and new rights, a policy line and an ingress rule in the agent chart.

## Solution

### The setting and the limit

- **Asked.** The control plane stores the deployer's boolean per environment (`false` for a new one) and sends it on the environment's item, a change in place like `replicas`. It is sent only to an agent listing `scaleToZero`, and only when true. `held` carries it back, so a control plane restored from a backup keeps it.
- **Limit.** The machine's operator writes `limits.scaleToZero: required`. The agent applies it over what was asked, so it holds while the control plane is unreachable, and reports it as `facts.limits.scaleToZero`. The agent reads it at start, and nothing is published again when it changes.
- **An agent newer than its control plane** enforces its limit all the same. It withholds only what it says until an answer's `features` hold `scaleToZero`: `facts.limits.scaleToZero`, `scaledToZero`, `held.scaleToZero` and the code `network_port_missing` in `scaling`.
- **Served.** `Limits.scaleToZero` is `required` where the agent reports the limit, `optional` where it lists the feature without the limit, `unavailable` where it lists no feature. `Environment.scaleToZero` is the limit over what was asked. `scaleStatus` and the refusals are the contract's.
- **An agent too old for the setting refuses to start** with it, naming `/limits/scaleToZero`, since its configuration is closed; the chart's closed values refuse it at render. So enforcement is never silently missing.
- **No protocol call reaches the agent's configuration**, so a host admin cannot lift the limit. A machine the admin enrolls itself carries its own configuration and is limited only if its operator writes the same line.

No target setting sits at this limit's path; the configuration schema and the docs say so.

### Which versions can sleep

Wakeable is the contract's rule, judged from the version's declared ports: at least one with `transport: tcp` and `exposure: network`. The control plane judges `scale` and every deployment by it. The agent judges what already runs by the same ports, read from the closure's contract: a version that is not wakeable when the limit arrives keeps running and is reported in `scaling` with `network_port_missing`. It stays always on until it is deployed again with such a port, or suspended; the docs say so.

An app whose work does not arrive as connections (a timer, a queue consumer) stops when idle, and one with no public address is never called, so it runs only after a deployment, a restart or a resume. The docs say so; neither is refused, since an app may do both and an address may come later.

### The activator

At zero, the agent's activator holds the environment's wakeable ports that its driver gives an address to (today the routed ones). The first connection to any of them starts `replicas` instances. The activator holds that connection and those arriving meanwhile, forwards them once an instance is ready, and switches the environment's address back to the instances. A connection held during the start stays spliced through it until either side closes, so an agent update cuts it; new ones go to the instances directly. The docs say so.

- **Ready** is the rollout's health test without its 10-second hold: `GET /readyz` answers 200 and the port accepts a connection.
- **At most 256 connections are held per environment.** Beyond that the activator accepts no more until one is let go, and the rest wait in the listen queue.
- **A start once begun is finished**, whatever became of the connections that asked for it, so a caller that gave up is answered at its retry.
- **A failed start** closes the held connections and is reported in `scaling` with the contract's `rollout_failed`, `rollout_timeout` or `instance_start_failed`, `scaledToZero` staying true. The next start waits the agent's existing restart pause (1 second doubling to 60), counted per environment and cleared by a successful start. Connections during the pause are held and answered by that start.
- **Transitions** are the contract's. Zero is entered only by idling out. Turning scale to zero off, or lifting the limit over a stored `false`, starts the instances at once. Changing only `replicas` wakes nothing. A deployment, `restart`, `resume` or drain starts and judges instances as today, and they then idle out. A suspended environment has no activator.
- **Who may wake an environment is who may reach it running.** On Docker and systemd the activator's listener is reached only through the service address. On Kubernetes the agent pod admits ports 20000 to 29999 only from the sources an app's own routed ports admit: the routing layer and the agent's edge, never another environment, a session or a preparation.
- **A sleeping environment keeps its claim** on the machine's memory and CPU, in `allocated` and in admission, so a wake finds room; its memory and processes are really freed. On Kubernetes its pods' requests leave the nodes, so a wake there needs a node with room and otherwise fails as a rollout does. The docs say that scale to zero does not let one machine hold more than it could run at once.

### Idle

An environment is idle after **600 seconds**, a constant of the agent, with no connection to any of those ports. The agent looks every 30 seconds and stops the instances with the stop grace, as any stop.

### Per driver

- **Docker and systemd.** At zero, the packet filter's service map leads the environment's service address to an activator listener of the agent; once ready, to the instances. A look finds the environment quiet when the host's connection tracking holds no connection to the service address in a TCP state other than `TIME_WAIT` and `CLOSE`, and a counter in each service port's address-translation chain, which counts connections opened, has not moved since the last look. Before the agent writes such a chain, alone or with the whole table, it reads the counters in the same turn, and the new counter is only a new baseline: application and session networks come and go without starting any period over. The counter is written without a value, so a moving one is never taken for drift. The period starts over when a connection was seen, when a deployment, `restart`, `resume`, drain or wake started instances, when the agent started, and when the old counter could not be read. The agent's own health checks go to an instance directly, so they never count.
- **Kubernetes, switching.** The Service keeps its selector, and Kubernetes its own slices, always. To idle, the agent adds the slice `app-activator`, leading to activator ports of the agent pod holding the Lease, then sets the workload to 0. To wake, it sets `replicas`, and once a pod is ready forwards what is held and deletes the slice. New connections to an active environment therefore never depend on the agent; a sleeping one cannot wake while no agent holds the Lease (seconds at an update, up to about 15 after a crash).
- **Kubernetes, idle.** Where scale to zero is in force, each pod runs `connection-proxy`: it passes every connection on those ports to the app and answers `GET /idle` on `connections` with `idleSeconds`: whole seconds since the last connection closed, or since it started if there was none; 0 while one is open. The agent takes the least over the pods, and reads no answer as in use, logged. Only the agent is admitted to that port. Its image is pinned in the version's run record, as the closure init container's is, so an agent update replaces no app pod. A newer agent therefore writes this container for, and reads this answer from, an older image: neither ever changes meaning, and a vector beside the closure store's holds both. It listens on ports the app does not declare, and the Service names its target ports, so pods with and without it serve side by side; the `routed` policy admits both.
- **Kubernetes, coming into force.** A wakeable version running without the proxy has its pods replaced once, at once; every such environment, when the limit arrives. With more than one writer allowed, no request is refused, and if the new pod is never ready the old ones keep serving, always on. A `single-writer` environment refuses requests from the old pod's stop to the new one's readiness, as at every deployment, with `readyReplicas` 0 meanwhile, and is down if the new pod is never ready, as after a failed `restart`. A replacement that fails is `failing` with the rollout's code. Turning the setting off leaves the proxy until the next deployment, so turning it on again replaces nothing. The docs tell an operator to expect one restart per environment.
- **Kubernetes, an older chart.** An agent that updated itself still runs under its old chart's rights and policies. It lists `scaleToZero` only where its configuration holds `kubernetes.activatorPortRange`, which the new chart renders from the value its NetworkPolicy uses, and checks the slice right only then. Until `helm upgrade` the placement is `unavailable`; the docs say so.
- **Kubernetes, addresses.** A TCP app sees `127.0.0.1` as its peer; `X-Forwarded-For` is unchanged.
- **Host driver** (and so `telo-studio-server`): the activator stays in the path and counts its own connections, since this driver promises no isolation or throughput.

On Kubernetes the routing layer may keep upstream connections open between requests. An open one counts, so idling starts once the routing layer or the app closes it; the docs name the keep-alive as what to lower. They also say that a load balancer health-checking the app's own port keeps it running.

A proxy in front may give up before a cold start ends (Envoy Gateway after 15 seconds by default, ingress-nginx after 60). The agent changes no timeout; the docs state these numbers and what to raise to at least `startSeconds`: a Gateway's request timeout, `proxy-read-timeout` of ingress-nginx, the read timeout of an operator's own proxy.

### Studio

The environment gains a **Scale to zero** switch, sent through `scale`. Under `required` it is on and disabled ("This placement scales every environment to zero"), under `unavailable` off and disabled ("This placement cannot scale an environment to zero"). A `network_port_missing` refusal is shown at the switch. A sleeping environment shows **Scaled to zero** in place of `1/1 ready`, and a failing scale its outcome's sentence.

### Documentation and release

- `docs/scale-to-zero.md`: the setting, the 600 seconds, cold starts and the timeouts in front of them, what counts as idle, what a sleeping environment keeps, apps unsuitable for it, the per-driver behaviour, and requiring it on an agent; linked from `docs/kubernetes.md`, `docs/machines.md` and `docs/studio.md`.
- `docs/self-hosting.md` "The agent's configuration" and the agent README: the new `limits` member.
- Both charts' values and closed schemas; the agent's configuration schema.
- The agent-protocol README and conformance documents: the item member, `held`, `scaledToZero`, the limit and the feature.
- The `CLAUDE.md` of the agent, the control plane and Studio.
- A migration storing the deployer's boolean.
- An `Added` fragment via `telo release add` for `apps/agent`, `apps/control-plane`, `apps/studio` and `packages/agent-protocol`.

### Verify

- On Docker, systemd, the host driver and a kind cluster (once with an Ingress, once with a Gateway), an HTTP app at zero answers its first request, with no change to it. A WebSocket opened at zero completes, and open and silent for 15 minutes keeps the app running.
- The activator and `connection-proxy`, tested directly, carry raw TCP: a server that speaks first and one that waits for its client.
- An app whose only network TCP port has no address deploys `healthy`, idles out under `required` too, and reads `scaledToZero: true` and `applied`; `restart` runs it for one more idle period.
- A client that gives up after 5 seconds of a 20-second start is answered at its next request by that same start.
- An app of one environment can neither wake nor reach another through the activator, on Docker, systemd and Kubernetes.
- On a machine whose memory is all claimed, partly by sleeping environments, a sleeping one still wakes and a further deployment is `capacity_exceeded`.
- After 600 seconds without a connection no instance runs, `scaledToZero` is true and `readyReplicas` 0. Health checks and readiness probes alone do not keep it up; a 10 ms request every 30 seconds does, for an hour, also where every connection ends in a reset.
- On Docker, systemd and Kubernetes, a new connection to an active environment does not pass through the agent.
- On Kubernetes, with the agent stopped, a rollout and an eviction of an active environment drop no request but those on connections opened during its last wake, and an agent update replaces no app pod.
- Adding the limit on a kind cluster replaces each wakeable environment's pods once, and all are at zero after the idle period; an app with several instances drops no request, a single writer returns within its start time, and turning the setting off and on again replaces nothing.
- The new agent under the previous chart answers `unavailable` and its rights check passes; after `helm upgrade` it answers `optional` with no other step.
- On systemd, with a session network made and removed every minute, an unused environment idles out after about 600 seconds, and one called every 5 minutes never does. A moved counter rewrites no table.
- 300 connections during one cold start are all answered, never more than 256 held.
- An app that exits after 3 seconds, called every 2 seconds, soon starts at most about once a minute and reports `rollout_failed`; once fixed, the next start answers and clears it.
- With `limits.scaleToZero: required`: `listPlacements` answers `required`; `scale` with `false` is 422 at `/body/scaleToZero`; an environment stored `false` idles out; no target setting changes this. Removing the line serves `false` again and starts it.
- An environment running a version with no network TCP port when the limit arrives keeps running and reads `failing` with `network_port_missing`; its next deployment fails with that code.
- An agent under its limit reporting to a control plane without the feature is refused no report and still stops idle environments.
- The container the agent writes and the `idleSeconds` answer match their vector.
- An agent of the previous release given the line refuses to start, naming `/limits/scaleToZero`; a placement whose agent lacks the feature answers `unavailable`.
- A suspended environment wakes on no connection.
- A control plane restored from a backup taken before the setting was turned on adopts it from `held`.
- The contract's conformance vectors pass against the control plane.

## Decisions

- **The limit is the agent's, not the control plane's.** The provider runs the machine that pays, a tenant cannot reach its configuration, and it enforces for the whole agent. A `TELO_CONTROL_PLANE_…` variable loses: it would also bind machines the tenant runs at its own cost, needs every environment published again when it changes, and the contract rejects it.
- **No target setting.** The host admin can write one, so it could enforce nothing.
- **One word at `limits.scaleToZero`**, the path clients read as `Limits.scaleToZero`. Under `instance` loses: it is not what one instance may be given. An `environment` group loses: a level with one member.
- **The idle period is a constant.** A target setting loses: the tenant could stretch it until the limit means nothing. An agent key loses for now: nobody has asked for another period, and it can be added later.
- **The activator is in the path only at zero** (the Knative activator pattern). Always in the path loses: an agent restart would cut every connection of every such app, at every release.
- **On Kubernetes the agent adds a slice; it never owns the Service's.** A Service without a selector, its slice written by the agent, loses: a rollout or an eviction while the agent restarts would drop requests.
- **A proxy in the pod, not a socket sampler.** Samples miss short requests, so an app in use would be stopped, and the kernel's counters include the readiness probe. Metrics of the routing layer lose: every controller has others.
- **Two readings on Docker and systemd.** Tracked connections alone miss one that ended in a reset, or any where the operator shortened the kernel's timeouts; the counter alone would stop an app holding a silent WebSocket. Connection-tracking events lose: a subscription drops them under load and needs a full read to recover.
- **A wakeable version with no address still sleeps.** Keeping it running loses: declaring a port and no address would keep an app always on under `required`. Judging a deployment by its routes loses: an address can come after it.
- **A sleeping environment keeps its claim.** Releasing it loses: the next visitor of an accepted app could find the machine full.
- **The agent sets no timeout on an HTTPRoute.** One long enough for a cold start would cut longer downloads and streams, and an Ingress has no such field.
- **The proxy arrives by replacing the pods at once.** Waiting for the next deployment loses: what runs when the limit arrives would stay always on, perhaps for good. The proxy in every pod of every environment loses: it would put every always-on app behind it.
- **The chart's port range says whether a cluster agent can.** Probing its rights loses: it cannot see a missing ingress rule, and an environment put to sleep there could never wake.
- **No systemd socket units:** they hand the app an inherited socket, and Telo's servers bind their own.
- **Quiet connections are never cut.** Nothing tells a pooled connection from a quiet WebSocket or database session; a pooled one only delays the stop.
- **Held connections are bounded and a failed start pauses**, so a slow start cannot exhaust the agent's file descriptors and a broken app cannot start in a tight loop.

## Examples

### Requiring it on an agent

Before, a free tenant's `telo-control-plane` values cap only size:

```yaml
# values of the telo-control-plane release
agent:
  limits: { memoryMiB: 1024, instance: { cpuMillicores: 1000 } }
```

After:

```yaml
# values of the telo-control-plane release
agent:
  limits: { memoryMiB: 1024, instance: { cpuMillicores: 1000 }, scaleToZero: required }
```

A `telo-agent` release of its own:

```yaml
# values of the telo-agent release
enrollment: { existingSecret: telo-agent-enrollment }
limits: { scaleToZero: required }
```

What the chart renders into the agent's configuration beside it, never written by hand:

```yaml
kubernetes: { activatorPortRange: "20000-29999" }
```

A machine:

```yaml
# /etc/telo-agent/config.yaml
limits:
  memoryMiB: 6144
  scaleToZero: required          # every environment on this machine scales to zero
```

An agent of a release before this one refuses the line, so the limit is never silently ignored:

```console
$ sudo docker logs --tail 1 telo-agent
/etc/telo-agent/config.yaml: /limits/scaleToZero is not a member
```

The tenant, admin of its control plane, cannot turn it off there:

```console
$ telo deploy scale shop-admin -s production --no-scale-to-zero
error  scaleToZero: this placement scales every environment to zero  validation_failed

$ telo deploy ./workers/shop-worker -s production
error  Nothing can start this app on demand: it declares no network port.  network_port_missing
```

### Choosing it for one environment

On an agent without the limit:

```console
$ telo deploy scale shop-admin -s production --scale-to-zero
replicas 1  scales to zero  applied

$ curl https://admin.shop.example/healthz      # after ten quiet minutes: waits for the start, then answers
ok
```

A worker with no network port that already ran when the limit arrived keeps running and says so:

```console
$ telo deploy status shop-worker
shop-worker · workspace: commit 9b1e07d, telo 0.150.0

STAGE                 RUNS                          STATE
production (default)  commit 9b1e07d, telo 0.150.0  up to date
                        scale  failing  network_port_missing
```

### In the cluster

The slice beside a sleeping environment's Service, gone once it runs:

```yaml
apiVersion: discovery.k8s.io/v1
kind: EndpointSlice
metadata:
  name: app-activator
  namespace: telo-app-shop-admin-production-a1b2c3
  labels:
    kubernetes.io/service-name: app
    endpointslice.kubernetes.io/managed-by: telo-agent
addressType: IPv4
endpoints:
  - addresses: [10.42.0.17]      # the agent pod holding the Lease
    conditions: { ready: true }
ports:
  - { name: p8080, port: 20000, protocol: TCP }
```

The Service, before:

```yaml
apiVersion: v1
kind: Service
metadata: { name: app, namespace: telo-app-shop-admin-production-a1b2c3 }
spec:
  type: ClusterIP
  selector: { deploy.telo.run/workload: app }
  ports:
    - { name: p8080, port: 8080, targetPort: 8080, protocol: TCP }
```

After, whether or not the environment scales to zero:

```yaml
apiVersion: v1
kind: Service
metadata: { name: app, namespace: telo-app-shop-admin-production-a1b2c3 }
spec:
  type: ClusterIP
  selector: { deploy.telo.run/workload: app }
  ports:
    - { name: p8080, port: 8080, targetPort: p8080, protocol: TCP }
```

In a pod without the proxy the app's container names its port 8080 `p8080`. In one with it, `connection-proxy` holds that name and passes connections on to 8080.

What the agent asks each running pod:

```http
GET /idle HTTP/1.1
Host: 10.42.1.23
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{ "idleSeconds": 412 }
```

### Agent protocol

An environment's item asking for it; `scaleToZero` is the new member:

```json
{
  "state": "present",
  "environmentId": "env_0000000001",
  "generation": 13,
  "names": { "project": "shop", "stage": "production", "app": "shop-admin", "label": "shop-admin-production-a1b2c3" },
  "deployment": {
    "id": "dpl_0000000001",
    "trigger": "deploy",
    "application": { "name": "ShopAdmin", "version": "1.2.3" },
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
    "inputs": { "enc": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", "ciphertext": "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB" },
    "hostValues": { "publicUrlTemplate": null, "publicUrlSecondaryTemplate": null },
    "mounts": [],
    "resources": { "cpuMillicores": 1000, "memoryMiB": 512 },
    "timeouts": { "startSeconds": 300, "drainSeconds": 10, "stopSeconds": 60 }
  },
  "retained": [],
  "replicas": 1,
  "scaleToZero": true,
  "suspended": false,
  "routes": [],
  "holdSeconds": 30
}
```

The agent's report once it sleeps and its last start failed; without the failure `scaling` is null:

```json
{
  "environmentId": "env_0000000001",
  "generation": 13,
  "relation": "current",
  "names": { "project": "shop", "stage": "production", "app": "shop-admin", "label": "shop-admin-production-a1b2c3" },
  "state": "running",
  "deployment": {
    "deploymentId": "dpl_0000000001",
    "status": "healthy",
    "startedAt": "2026-12-01T00:00:00Z",
    "finishedAt": "2026-12-01T00:00:10Z",
    "outcome": null
  },
  "serving": {
    "deploymentId": "dpl_0000000001",
    "closureDigest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "since": "2026-12-01T00:00:10Z"
  },
  "health": "healthy",
  "replicas": { "wanted": 1, "ready": 0 },
  "scaledToZero": true,
  "scaling": {
    "code": "rollout_failed",
    "message": "The application ended before it was healthy.",
    "detail": "exit code 1"
  },
  "instances": [],
  "routes": [],
  "held": null,
  "movedToTargetId": null
}
```

The worker kept running under the limit:

```json
{
  "environmentId": "env_0000000002",
  "generation": 7,
  "relation": "current",
  "names": { "project": "shop", "stage": "production", "app": "shop-worker", "label": "shop-worker-production-d4e5f6" },
  "state": "running",
  "deployment": {
    "deploymentId": "dpl_0000000002",
    "status": "healthy",
    "startedAt": "2026-12-01T00:00:00Z",
    "finishedAt": "2026-12-01T00:00:10Z",
    "outcome": null
  },
  "serving": {
    "deploymentId": "dpl_0000000002",
    "closureDigest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "since": "2026-12-01T00:00:10Z"
  },
  "health": "healthy",
  "replicas": { "wanted": 1, "ready": 1 },
  "scaledToZero": false,
  "scaling": {
    "code": "network_port_missing",
    "message": "Nothing can start this app on demand: it declares no network port.",
    "detail": null
  },
  "instances": [
    {
      "label": "a1",
      "deploymentId": "dpl_0000000002",
      "state": "ready",
      "run": 1,
      "startedAt": "2026-12-01T00:00:00Z",
      "readyAt": "2026-12-01T00:00:10Z",
      "health": { "checkedAt": "2026-12-01T00:20:10Z", "ready": true, "accepting": true },
      "lastExit": null
    }
  ],
  "routes": [],
  "held": null,
  "movedToTargetId": null
}
```

The sleeping environment as a control plane restored from an older backup learns it, `held.scaleToZero` included:

```json
{
  "environmentId": "env_0000000001",
  "generation": 13,
  "relation": "unlisted",
  "names": { "project": "shop", "stage": "production", "app": "shop-admin", "label": "shop-admin-production-a1b2c3" },
  "state": "running",
  "deployment": {
    "deploymentId": "dpl_0000000001",
    "status": "healthy",
    "startedAt": "2026-12-01T00:00:00Z",
    "finishedAt": "2026-12-01T00:00:10Z",
    "outcome": null
  },
  "serving": {
    "deploymentId": "dpl_0000000001",
    "closureDigest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
    "since": "2026-12-01T00:00:10Z"
  },
  "health": "healthy",
  "replicas": { "wanted": 1, "ready": 0 },
  "scaledToZero": true,
  "scaling": null,
  "instances": [],
  "routes": [],
  "held": {
    "deployment": {
      "id": "dpl_0000000001",
      "trigger": "deploy",
      "application": { "name": "ShopAdmin", "version": "1.2.3" },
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
      "inputs": {
        "enc": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        "ciphertext": "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB"
      },
      "hostValues": { "publicUrlTemplate": null, "publicUrlSecondaryTemplate": null },
      "mounts": [],
      "resources": { "cpuMillicores": 1000, "memoryMiB": 512 },
      "timeouts": { "startSeconds": 300, "drainSeconds": 10, "stopSeconds": 60 },
      "contract": {
        "application": { "name": "ShopAdmin", "version": "1.2.3", "description": null },
        "entry": "app/telo.yaml",
        "inputs": {
          "variables": [],
          "secrets": [],
          "ports": [
            {
              "name": "http",
              "description": null,
              "required": false,
              "env": "PORT",
              "default": 8080,
              "arg": null,
              "protocol": "tcp",
              "transport": "tcp",
              "exposure": "network"
            }
          ]
        },
        "needs": { "needs": [] }
      }
    },
    "replicas": 1,
    "scaleToZero": true,
    "suspended": false,
    "volumeIds": []
  },
  "movedToTargetId": null
}
```

Both sides list the word in `features`:

```json
{ "features": ["sessions", "scaleToZero"] }
```

The limit, in the report's `facts`:

```json
{ "limits": { "memoryMiB": 6144, "scaleToZero": "required" } }
```
