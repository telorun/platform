---
status: done
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio, packages/agent-protocol, docs]
refinement: ready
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

- Control plane, as the contract defines them: feature `scale.toZero` listed; `Scale.scaleToZero`, `Environment.scaleToZero`, `Environment.scaledToZero`, `Environment.scaleErrorMessage`, `Environment.scaleErrorDetail` and `Limits.scaleToZero` served; `version_not_wakeable` raised.
- Agent configuration: `limits.scaleToZero` in `/etc/telo-agent/config.yaml`, whose one value is `required`: every environment on this agent scales to zero. Left out, the deployer chooses.
- Helm values: `limits.scaleToZero` on the `telo-agent` chart, `agent.limits.scaleToZero` on `telo-control-plane`.
- Agent configuration the chart renders: `kubernetes.activatorPortRange`, `"20000-29999"`; no Helm value.
- Agent protocol: feature `scaleToZero`; member `scaleToZero` of an environment's item and of `held`; observed `scaledToZero`; `facts.limits.scaleToZero`.
- Kubernetes, seen in the cluster: container `connection-counter` (the agent's hidden command of that name, with `--port`, `--health-port` and `--listen`) with port `status` in the pods of every wakeable version, answering `GET /idle` with `idleSeconds`, and `GET /readyz`; EndpointSlice `app-activator` beside a sleeping environment's Service `app`; ports 20000 to 29999 of the agent pod, admitted by the agent chart's NetworkPolicy; NetworkPolicy `wakeable` in the namespace of an environment running a wakeable version, admitting the agent pod to the wakeable ports and `status`; the right to write those slices, in the agent chart's `<release>-namespace` ClusterRole and its confinement policy.
- Studio: a **Scale to zero** switch on the environment, its hints "This placement scales every environment to zero" and "This placement cannot scale an environment to zero", and **Scaled to zero** where the ready count is.
- `docs/scale-to-zero.md`.

**Changed**

- As the contract defines them: `Scale.replicas` optional; `scale` refused with `version_not_wakeable`; `Environment.replicas`, `readyReplicas`, `scaleStatus`, `health` and `healthCheckedAt` of an environment that scales to zero; `streamLogs` answers a stream at zero.
- Kubernetes: the readiness probe of a wakeable version's app asks `connection-counter`, which asks the app.

**Removed**

None.

## Vocabulary

None. Net count 0.

## Impact

**Performance:** no traffic of a running environment passes through anything new. On Kubernetes every pod of a wakeable version, scaling to zero or not, carries a small sidecar taking 32 MiB and 50 millicores of its node, asked for its quiet time once per look. The first connection to a sleeping environment waits for a whole start: the app's boot, and on Kubernetes scheduling, volumes and the closure too.
**Complexity:** one activator in the agent, switched in two ways (the packet filter on Docker and systemd, a slice on Kubernetes); a connection counter in the packet filter; a counting sidecar, frozen with its answers by a vector; two idle readings; two members of the agent's run record; one stored boolean, a failure's stored message and detail, one limit and one state carried through the agent protocol; a NetworkPolicy per environment; and new rights, a policy line and an ingress rule in the agent chart.

## Solution

### The setting and the limit

- **Asked.** The control plane stores the deployer's boolean per environment (`false` for a new one) and sends it on the environment's item, a change in place like `replicas`. It is sent only to an agent listing `scaleToZero`, and only when true. `held` carries it back, so a control plane restored from a backup keeps it.
- **Limit.** The machine's operator writes `limits.scaleToZero: required`. The agent applies it over what was asked, so it holds while the control plane is unreachable, and reports it as `facts.limits.scaleToZero`. The agent reads it at start, and nothing is published again when it changes.
- **An agent newer than its control plane** enforces its limit all the same. It withholds only what it says until an answer's `features` hold `scaleToZero`: `facts.limits.scaleToZero`, `scaledToZero` and `held.scaleToZero`.
- **Served.** `Limits.scaleToZero` is `required` where the agent reports the limit, `optional` where it lists the feature without the limit, `unavailable` where it lists no feature. `Environment.scaleToZero` is true under `required`, false under `unavailable`, and what was asked under `optional`. `Environment.scaledToZero` is what the agent last reported, and false at once where the setting is no longer in force or the environment is suspended, with `scaleStatus` `pending` until the instances are ready. `scaleStatus` and the refusals are the contract's. While `scaleStatus` is `failing`, `scaleErrorMessage` and `scaleErrorDetail` are the message and detail the agent already sends in `scaling`, stored beside the code from now on; the detail is withheld by the code's side as a deployment's is.
- **An agent too old for the setting refuses to start** with it, naming `/limits/scaleToZero`, since its configuration is closed; the chart's closed values refuse it at render. So enforcement is never silently missing.
- **No protocol call reaches the agent's configuration**, so a host admin cannot lift the limit. A machine the admin enrolls itself carries its own configuration and is limited only if its operator writes the same line.

Every other limit sits at the path of the target setting it caps. This one caps the environment's setting of that name; the configuration schema and the docs say so.

### Which versions can sleep

Wakeable is the contract's rule, judged from the version's declared ports: at least one with `transport: tcp` and `exposure: network`. It is one function of the agent-protocol crate, used by both sides.

- **The control plane judges** `scale` and deployments as the contract says: a deployment other than a `rollback` fails with `version_not_wakeable` where scale to zero is in force and the current version is wakeable or absent; `scale` is 409 where `true` would newly turn the setting on for a current version that is not wakeable.
- **The agent never stops a version that is not wakeable**, and says nothing of it. The control plane, which holds the declarations, the setting and the limit, serves `failing` with `version_not_wakeable` for it, computed whenever one of the three changes. A failure the agent reports in `scaling` wins over it. Such an environment stays deployable, and always on until a wakeable version is current; the docs say so.

An app whose work does not arrive as connections (a timer, a queue consumer) stops when idle, and one with no public address is never called, so it runs only after a deployment, a restart or a resume. The docs say so; neither is refused, since an app may do both and an address may come later.

### The activator

At zero, the agent's activator holds the environment's wakeable ports that its driver gives an address to (today the routed ones). Connections are led to it before the last instances are told to stop, so none is refused in between. The first connection to any of them starts `replicas` instances. The activator holds that connection and those arriving meanwhile, forwards them once an instance is ready, and switches the environment's address back to the instances. A connection held during the start stays spliced through it until either side closes, so an agent update cuts it; new ones go to the instances directly. The docs say so.

- **Ready** is the rollout's health test without its 10-second hold: `GET /readyz` answers 200 and the port accepts a connection.
- **At most 256 connections are held per environment.** Beyond that the activator accepts no more until one is let go, and up to 256 more wait in each listener's queue. The agent raises its open-file limit to the hard limit at start, and logs a failure to; systemd's usual soft limit of 1024 would be used up by a few busy starts.
- **A start once begun is finished** unless the agent ends or a deployment replaces it, whatever became of the connections that asked for it, so a caller that gave up is answered at its retry.
- **A failed start** closes the held connections and is reported in `scaling` with the contract's `rollout_failed`, `rollout_timeout` or `instance_start_failed`, and no other code, `scaledToZero` staying true. A start that finds no node with room is `rollout_timeout` once `startSeconds` pass, with the scheduler's words in the detail. The next start waits the agent's existing restart pause (1 second doubling to 60), counted per environment and cleared by a successful start. Connections during the pause are held and answered by that start.
- **A deployment into a sleeping environment is the start its connections wait for.** From when the agent takes it up, connections are held for its instances, and no other version is started. The first ready instance takes them, without the 10-second hold. If the deployment fails they are closed, the environment sleeps on, and the next connection starts the serving version at once: a failed deployment is its own outcome, never in `scaling`, and adds nothing to the pause. Where an instance was ready and then failed within the hold, connections are led back to the activator before it is stopped. A wake under way whose instances are not ready is replaced: what was starting is stopped, and its connections wait for the deployment. The docs say that visitors wait for the new version, and are disconnected if it fails.
- **Recorded.** The environment's run record keeps two things. One is that it is asleep, written once the last instance stopped and cleared once one is ready, with the outcome of the last start where it failed. The other is one activator port per wakeable port, for the life of the port's name, as service ports are kept, so that no environment's visitors are ever led to another's app. A wake cut short by the agent's end is asleep again: what was starting is stopped, and the next connection starts it.
- **Transitions** are the contract's. Zero is entered only by idling out. Turning scale to zero off, or lifting the limit over a stored `false`, starts the instances at once. Changing only `replicas` wakes nothing. A deployment, `restart`, `resume` or drain starts and judges instances as today, and they then idle out. A suspended environment has no activator.
- **Output.** `streamLogs` on a sleeping environment answers 200: what the agent still has of the stopped instances, which may be nothing, then `end`; or, following, `live` and then the output of the instances the next connection starts. The agent's log tail does the same with no instance running, and wakes nothing.
- **Who may wake an environment is who may reach it running.** On Docker and systemd the activator's listener is reached only through the service address. On Kubernetes the agent pod admits ports 20000 to 29999 only from the sources an app's own routed ports admit: the routing layer and the agent's edge, never another environment, a session or a preparation.
- **A sleeping environment keeps its claim** on the machine's memory and CPU, in `allocated` and in admission, so a wake finds room; its memory and processes are really freed. On Kubernetes its pods' requests leave the nodes, so a wake there needs a node with room. The docs say that scale to zero does not let one machine hold more than it could run at once.

### Idle

An environment is idle after **600 seconds**, a constant of the agent, with no connection to any of those ports. The agent looks every 30 seconds and stops the instances with the stop grace, as any stop. On every driver the period starts over when a connection was seen, when a deployment, `restart`, `resume`, drain or wake started instances, when scale to zero came into force, and when the agent started.

### Per driver

- **Docker and systemd.** At zero, the packet filter's service map leads the environment's service address to an activator listener of the agent; once ready, to the instances. A look finds the environment quiet when the host's connection tracking holds no connection to the service address in a TCP state other than `TIME_WAIT` and `CLOSE`, and a counter in each service port's address-translation chain, which counts connections opened, has not moved since the last look. Before the agent writes such a chain, alone or with the whole table, it reads the counters in the same turn, and the new counter is only a new baseline: application and session networks come and go without starting any period over. The counter is written without a value, so a moving one is never taken for drift. The period also starts over when the old counter could not be read. The agent's own health checks go to an instance directly, so they never count. While the agent restarts, nothing listens for a sleeping environment, and the edge, which outlives the agent, dials again for 30 seconds or the environment's `holdSeconds`, as it does today, so a visitor waits. The docs give that bound.
- **Kubernetes, switching.** The Service keeps its selector, and Kubernetes its own slices, always. To idle, the agent adds the slice `app-activator`, leading to activator ports of the agent pod holding the Lease, then sets the workload to 0. The slice names the agent pod in `targetRef`, as the agent's relay slices do. To wake, it sets `replicas`, and once a pod is ready forwards what is held and deletes the slice. New connections to an active environment therefore never depend on the agent; a sleeping one cannot wake while no agent holds the Lease (seconds at an update, up to about 15 after a crash).
- **Kubernetes, idle.** Every pod of a wakeable version carries the native sidecar `connection-counter` from its rollout on, whether or not the environment scales to zero, so turning the setting on or off changes no pod. It shares the pod's network and passes no traffic. It reads two things the kernel keeps for the pod: how many TCP connections were accepted, a counter that misses none however short, and which are open on the wakeable ports. It answers `GET /idle` on `status` with `idleSeconds`: whole seconds since a connection was last seen, or since it started if there was none; 0 while one is open. The agent takes the least over the pods, and reads no answer as in use, logged. A connection the app opens to itself counts as use; the docs say so.
- **Kubernetes, the readiness probe.** The app's probe asks `GET /readyz` of the sidecar, which asks the app and passes on its answer. The sidecar thus knows which connections are its own and the probe's, and subtracts those; any other counts as use.
- **Kubernetes, a frozen sidecar.** Its image is pinned in the version's run record, as the closure init container's is, so an agent update replaces no app pod. A newer agent therefore writes this container for, and reads these answers from, an older image: none ever changes meaning, and a vector beside the closure store's holds the container and both answers. It requests and is limited to 32Mi of memory and 50m of CPU, equal so that the pod stays `Guaranteed`, and stands last in `initContainers`, so it adds nothing to what the closure's fetch asks. Admission counts it per instance against what the nodes have, never against `limits`, which bound the applications alone.
- **Kubernetes, versions rolled out by an earlier agent.** They run without the sidecar, which reads as in use. Where scale to zero is in force and the run record names no sidecar image, the agent records one: the pod template changes, and Kubernetes rolls the pods once, finishing whenever there is room. This one restart per environment has no status of its own; a pod that finds no node is reported as today. The docs tell an operator to expect it, and that a `single-writer` environment is down for its start time.
- **Kubernetes, the agent's way in.** App namespaces admit nobody by default. The NetworkPolicy `wakeable`, where a wakeable version runs, admits the agent pod, and only it, to the wakeable ports, where it checks and forwards at a wake, and to `status`.
- **Kubernetes, an older chart.** An agent that updated itself still runs under its old chart's rights and policies. It lists `scaleToZero` only where its configuration holds `kubernetes.activatorPortRange`, which the new chart renders from the value its NetworkPolicy uses, and checks the slice right only then. Until `helm upgrade` the placement is `unavailable`; the docs say so.
- **Kubernetes, addresses.** A TCP app sees the agent pod as the peer of a connection held during a wake, and its real peer otherwise; `X-Forwarded-For` is unchanged.
- **Kubernetes, uninstalling.** `helm uninstall` leaves running applications running and sleeping ones asleep until an agent runs there again. The docs say so, and that an app meant to run without an agent has scale to zero turned off first, the limit lifted before that where there is one.
- **Host driver** (This computer, inside `telo-studio-server`): it does not scale to zero. It does not list `scaleToZero`, so its placement answers `unavailable`. `telo-studio-server` writes that agent's configuration itself, so no operator can set the limit there. The docs say so.

On Kubernetes the routing layer may keep upstream connections open between requests. An open one counts, so idling starts once the routing layer or the app closes it; the docs name the keep-alive as what to lower. They also say that a load balancer health-checking the app's own port keeps it running.

A proxy in front may give up before a cold start ends (Envoy Gateway after 15 seconds by default, ingress-nginx after 60). The agent changes no timeout; the docs state these numbers and what to raise to at least `startSeconds`: `proxy-read-timeout` of ingress-nginx, the read timeout of an operator's own proxy. For Envoy Gateway they give the whole `BackendTrafficPolicy` below, applied once per Gateway, and say that it also ends the 15-second cut of downloads and streams.

### Studio

The environment gains a **Scale to zero** switch, sent through `scale` and enabled only where the control plane lists `scale.toZero` and the placement is `optional`. Under `required` it is on and disabled ("This placement scales every environment to zero"), under `unavailable` off and disabled ("This placement cannot scale an environment to zero"). A `version_not_wakeable` refusal is shown at the switch. A sleeping environment shows **Scaled to zero** in place of `1/1 ready`, and a failing scale its `scaleErrorMessage`, with `scaleErrorDetail` beneath.

### Documentation and release

- `docs/scale-to-zero.md`: the setting, the 600 seconds, the 256 held connections, cold starts and the timeouts in front of them, what counts as idle, what a sleeping environment keeps, what the sidecar takes of a node, apps unsuitable for it, the per-driver behaviour, and requiring it on an agent; linked from `docs/kubernetes.md` (whose uninstall text changes), `docs/machines.md` and `docs/studio.md`.
- `docs/kubernetes.md`, its requirements: the routing layer's data plane runs as pods of the cluster. A cloud load balancer sending straight to pod addresses reaches no application, awake or asleep, since an app's namespace admits only pods; it goes in front of a controller in the cluster.
- `docs/self-hosting.md` "The agent's configuration" and the agent README: the new `limits` member.
- Both charts' values and closed schemas; the agent's configuration schema.
- The agent-protocol README and conformance documents: the item member, `held`, `scaledToZero`, the limit and the feature.
- The `CLAUDE.md` of the agent, the control plane and Studio.
- A migration storing the deployer's boolean and a scale failure's message and detail.
- An `Added` fragment via `telo release add` for `apps/agent`, `apps/control-plane`, `apps/studio` and `packages/agent-protocol`.

### Verify

- On Docker, systemd and a kind cluster (once with an Ingress, once with a Gateway), an HTTP app at zero answers its first request, with no change to it. A WebSocket opened at zero completes, and open and silent for 15 minutes keeps the app running.
- The activator, tested directly, carries raw TCP: a server that speaks first and one that waits for its client.
- An app whose only network TCP port has no address deploys `healthy`, idles out under `required` too, and reads `scaledToZero: true` and `applied`; `restart` runs it for one more idle period.
- A client that gives up after 5 seconds of a 20-second start is answered at its next request by that same start.
- An app of one environment can neither wake nor reach another through the activator, on Docker, systemd and Kubernetes.
- On a machine whose memory is all claimed, partly by sleeping environments, a sleeping one still wakes and a further deployment is `capacity_exceeded`.
- After 600 seconds without a connection no instance runs, `scaledToZero` is true and `readyReplicas` 0. Health checks and readiness probes alone do not keep it up; a 10 ms request every 30 seconds does, for an hour, also where every connection ends in a reset, and on Kubernetes also under `runtimeClassName: gvisor`.
- On Docker, systemd and Kubernetes, a new connection to an active environment does not pass through the agent.
- On Kubernetes, with the agent stopped, a rollout and an eviction of an active environment drop no request but those on connections opened during its last wake, and an agent update replaces no app pod.
- On a kind cluster, turning the setting on, off and on again changes no pod of a version this agent rolled out, a single writer's included, reads `applied` throughout, and an environment quiet for an hour before runs 600 seconds more.
- An app rolled out by the previous agent is rolled once when the limit arrives, then idles out; an app with several instances drops no request. With no free room it keeps answering; freeing room for one pod completes every roll with no other step.
- Upgrading the agent on a kind cluster with a running app changes neither its pod nor its Service.
- On Docker, systemd and Kubernetes, once with a `single-writer` volume: a connection one second after a deployment into a sleeping environment is answered by the new version, and no instance of the old one was started. Where the new version exits at once, the connection is closed, `scaledToZero` stays true and `scaling` null, and the next connection is answered by the previous version with no pause. A connection held by a wake when a deployment arrives is answered by the new version.
- With 10,000 open connections to an app for an hour, `connection-counter` stays within its 32Mi and no readiness probe fails; the pod's `qosClass` is `Guaranteed`. This passes before a release freezes the container.
- On an agent capped at `memoryMiB: 1024` and `instance.cpuMillicores: 1000`, a 512 MiB, 1000m app deploys twice in a row.
- After an agent update, a reboot and a kill of the agent's container, sleeping environments stay asleep on the same activator ports, and a failed start's message is still served.
- With the agent stopped for 10 seconds on Docker and systemd, a request to a sleeping app is answered once the agent is back.
- On a full cluster a wake reads `applied` until `startSeconds` pass, then `failing` with `rollout_timeout` and the scheduler's words; freeing room lets the next connection succeed and clears it.
- Turning the setting off at zero answers `scaledToZero: false` and `pending` at once, before the agent reports.
- `helm uninstall` and an install with the same enrollment Secret leave a sleeping app asleep, and a connection wakes it.
- On Envoy Gateway an app that starts in 25 seconds answers its first request with the documented policy.
- `streamLogs` at zero answers 200 and `end`; following, it prints the next start's output and wakes nothing itself; suspended it is 204.
- This computer's placement answers `unavailable`, and `scale` with `true` there is 422 at `/body/scaleToZero`.
- The new agent under the previous chart answers `unavailable` and its rights check passes; after `helm upgrade` it answers `optional` with no other step.
- On systemd, with a session network made and removed every minute, an unused environment idles out after about 600 seconds, and one called every 5 minutes never does. A moved counter rewrites no table.
- 300 connections during one cold start are all answered, never more than 256 held; while one environment is at its bound another wakes and answers. An agent started with a soft open-file limit of 1024 runs with its hard limit.
- An app that exits after 3 seconds, called every 2 seconds, soon starts at most about once a minute and reports `rollout_failed` with `scaleErrorMessage` and `scaleErrorDetail` set through every retry; once fixed, the next start answers and clears all three.
- With `limits.scaleToZero: required`: `listPlacements` answers `required`; `scale` with `false` is 422 at `/body/scaleToZero`; an environment stored `false` idles out; no target setting changes this. Removing the line serves `false` again and starts it.
- An environment running a version with no network TCP port when the limit arrives keeps running and reads `failing` with `version_not_wakeable` while its agent's `scaling` is null; a failed `replicas` change on it shows that failure's code; its deployments and rollbacks go on; lifting the limit clears it. The same version deployed into a new environment there fails with `version_not_wakeable`, and `scale` with `true` for it where the setting is optional is 409.
- An agent under its limit reporting to a control plane without the feature is refused no report and still stops idle environments.
- The container the agent writes, the `idleSeconds` answer and the `/readyz` answer match their vector.
- An agent of the previous release given the line refuses to start, naming `/limits/scaleToZero`; a placement whose agent lacks the feature answers `unavailable`.
- A suspended environment wakes on no connection.
- A control plane restored from a backup taken before the setting was turned on adopts it from `held`.
- The contract's conformance vectors pass against the control plane.

## Decisions

- **The limit is the agent's, not the control plane's.** The provider runs the machine that pays, a tenant cannot reach its configuration, and it enforces for the whole agent. A `TELO_CONTROL_PLANE_…` variable loses: it would also bind machines the tenant runs at its own cost, needs every environment published again when it changes, and the contract rejects it.
- **No target setting.** The admin of the control plane writes those, and here that is the tenant, who could lift it.
- **One word at `limits.scaleToZero`**, the path clients read as `Limits.scaleToZero`. Under `instance` loses: it is not what one instance may be given. An `environment` group loses: a level with one member.
- **The idle period is a constant.** A target setting loses: the tenant could stretch it until the limit means nothing. An agent key loses for now: nobody has asked for another period, and it can be added later.
- **The activator is in the path only at zero** (the Knative activator pattern). Always in the path loses: an agent restart would cut every connection of every such app, at every release.
- **On Kubernetes the agent adds a slice; it never owns the Service's.** A Service without a selector, its slice written by the agent, loses: a rollout or an eviction while the agent restarts would drop requests.
- **A counter beside the app, not a proxy in front of it.** A proxy loses: it takes the app's port numbers and hides its peers. A socket sampler alone loses: samples miss short requests, so an app in use would be stopped. Metrics of the routing layer lose: every controller has others. The kernel's counter includes the readiness probe, which is why the probe goes through the sidecar.
- **Two readings on Docker and systemd.** Tracked connections alone miss one that ended in a reset, or any where the operator shortened the kernel's timeouts; the counter alone would stop an app holding a silent WebSocket. Connection-tracking events lose: a subscription drops them under load and needs a full read to recover.
- **A wakeable version with no address still sleeps.** Keeping it running loses: declaring a port and no address would keep an app always on under `required`. Judging a deployment by its routes loses: an address can come after it.
- **A sleeping environment keeps its claim.** Releasing it loses: the next visitor of an accepted app could find the machine full.
- **The agent sets no timeout on an HTTPRoute.** How long a request may last is the gateway owner's rule for everything behind it, and a controller need not support the field. A chart value for it loses: it repeats a setting the gateway has, and an Ingress has no such field.
- **The sidecar is in every pod of a wakeable version from its rollout.** Adding it when scale to zero comes into force loses: the contract changes the setting in place with no restart, and a single writer would be down for its start time. Only versions of an earlier agent are rolled for it; leaving those loses, since what runs when the limit arrives would stay always on, perhaps for good.
- **The chart's port range says whether a cluster agent can.** Probing its rights loses: it cannot see a missing ingress rule, and an environment put to sleep there could never wake.
- **A connection never starts the old version beside a rollout.** Starting it loses: a single writer cannot have two. Keeping connections through a failed deployment and a second start loses: that is up to twice `startSeconds`, longer than clients wait.
- **No systemd socket units:** they hand the app an inherited socket, and Telo's servers bind their own.
- **Quiet connections are never cut.** Nothing tells a pooled connection from a quiet WebSocket or database session; a pooled one only delays the stop.
- **Held connections are bounded per environment**, so one environment's visitors never use up what all of them share. One bound for the whole agent loses: a single flooded app would take it, and no other could wake.
- **A failed start pauses**, so a broken app cannot start in a tight loop.
- **Sleep is recorded, waking is not.** Deriving sleep from the cluster or the packet filter loses: a reboot empties the one, and every sleeping app would start at once. A recorded wake would save one cold start at an agent update.
- **No listener is handed to a new agent.** On machines the edge already dials again while the agent restarts.
- **The control plane says a running version is not wakeable, not the agent.** Reporting it loses: a second copy of a fact the control plane holds, which could disagree.
- **The host driver does not scale to zero.** Its one user owns the machine and suspends what they do not want; it would need an activator always in the path and an idle reading of its own.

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
shop-admin · production
error  https://cp.acme.dev: The setting is refused. (scaleToZero: this placement scales every environment to zero)  validation_failed

$ telo deploy ./workers/mail-worker -s production 2>&1 | tail -n 2      # a new app
failed  dep_52
  Nothing can start this app on demand: it declares no TCP port open to the network.  version_not_wakeable
```

### Choosing it for one environment

On an agent without the limit:

```console
$ telo deploy scale shop-admin -s production --scale-to-zero
shop-admin · production
replicas 1  scales to zero  applied

$ telo deploy status shop-admin      # after ten quiet minutes
shop-admin · workspace: commit 4f2a9c1, telo 0.150.0

STAGE                 RUNS                          STATE
production (default)  commit 4f2a9c1, telo 0.150.0  up to date
                        state  scaled to zero

$ curl https://admin.shop.example/healthz      # waits for the start, then answers
ok

$ telo deploy status shop-admin
shop-admin · workspace: commit 4f2a9c1, telo 0.150.0

STAGE                 RUNS                          STATE
production (default)  commit 4f2a9c1, telo 0.150.0  up to date
                        state  scales to zero when idle

$ telo deploy scale shop-worker -s production --scale-to-zero
shop-worker · production
error  https://cp.acme.dev: Version 2.1.0 declares no TCP port open to the network.  version_not_wakeable
```

A worker with no network port that already ran when a limit arrived keeps running and says so:

```console
$ telo deploy status shop-worker
shop-worker · workspace: commit 9b1e07d, telo 0.150.0

STAGE                 RUNS                          STATE
production (default)  commit 9b1e07d, telo 0.150.0  up to date
                        scale  failing  version_not_wakeable
                          Nothing can start this app on demand: it declares no TCP port open to the network.
```

An app whose start on a connection found no node with room:

```console
$ telo deploy status shop-admin
shop-admin · workspace: commit 4f2a9c1, telo 0.150.0

STAGE                 RUNS                          STATE
production (default)  commit 4f2a9c1, telo 0.150.0  up to date
                        state  scaled to zero
                        scale  failing  rollout_timeout
                          The app's instances did not become ready in time.
                          0/3 nodes are available: 3 Insufficient memory.
```

### Cold starts behind Envoy Gateway

Applied once by whoever runs the Gateway, in its namespace:

```yaml
apiVersion: gateway.envoyproxy.io/v1alpha1
kind: BackendTrafficPolicy
metadata: { name: cold-starts, namespace: gateway }
spec:
  targetRefs:
    - { group: gateway.networking.k8s.io, kind: Gateway, name: public }
  timeout:
    http: { requestTimeout: "0s" }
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
    targetRef: { kind: Pod, namespace: telo, name: telo-agent-7c9d5b6f4-x2k8p }
ports:
  - { name: p8080, port: 20000, protocol: TCP }
```

An app's pod, the members this plan changes, before:

```yaml
containers:
  - name: app
    ports: [{ containerPort: 8080, protocol: TCP }]
    readinessProbe: { httpGet: { path: /readyz, port: 9180 }, periodSeconds: 2 }
```

After, for every wakeable version, whether or not its environment scales to zero. `connection-counter` stands after the init containers already there:

```yaml
initContainers:
  - name: connection-counter
    image: ghcr.io/telorun/telo-agent@sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd
    restartPolicy: Always
    args: [connection-counter, --port, "8080", --health-port, "9180", --listen, ":9181"]
    ports: [{ name: status, containerPort: 9181, protocol: TCP }]
    resources: { requests: { cpu: 50m, memory: 32Mi }, limits: { cpu: 50m, memory: 32Mi } }
    securityContext:
      allowPrivilegeEscalation: false
      readOnlyRootFilesystem: true
      runAsNonRoot: true
      capabilities: { drop: [ALL] }
containers:
  - name: app
    ports: [{ containerPort: 8080, protocol: TCP }]
    readinessProbe: { httpGet: { path: /readyz, port: 9181 }, periodSeconds: 2 }
```

Who reaches it, beside the policies already there:

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: wakeable, namespace: telo-app-shop-admin-production-a1b2c3 }
spec:
  podSelector: { matchLabels: { deploy.telo.run/workload: app } }
  policyTypes: [Ingress]
  ingress:
    - from:
        - namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: telo } }
          podSelector: { matchLabels: { deploy.telo.run/role: agent, deploy.telo.run/install: telo-agent } }
      ports:
        - { port: 8080, protocol: TCP }
        - { port: 9181, protocol: TCP }
```

What the agent chart adds to the ingress of the agent pod's own NetworkPolicy, for a Gateway whose data plane runs in `envoy-gateway-system`:

```yaml
- from:
    - namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: envoy-gateway-system } }
    - namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: telo-edge, deploy.telo.run/install: telo-agent } }
  ports: [{ port: 20000, endPort: 29999, protocol: TCP }]
```

And to the `<release>-namespace` ClusterRole; the confinement policy admits a slice in an app's namespace only under the name `app-activator`, leading at most to one pod of the release namespace:

```yaml
- apiGroups: [discovery.k8s.io]
  resources: [endpointslices]
  verbs: [get, list, watch, create, patch, delete]
```

What the agent asks each running pod:

```http
GET /idle HTTP/1.1
Host: 10.42.1.23:9181
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{ "idleSeconds": 412 }
```

What the readiness probe asks, answered with the app's own status, and 503 where the app does not answer:

```http
GET /readyz HTTP/1.1
Host: 10.42.1.23:9181
```

```http
HTTP/1.1 200 OK
Content-Length: 0
```

```http
HTTP/1.1 503 Service Unavailable
Content-Length: 0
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
  "routes": [
    {
      "need": null,
      "port": "http",
      "at": { "type": "host", "host": "admin.shop.example" },
      "use": "address",
      "certificate": { "type": "acme" },
      "forwardedFrom": [],
      "certificateAttempt": 0
    }
  ],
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
    "message": "The app's instances keep exiting (exit code 1).",
    "detail": "Error: connect ECONNREFUSED 10.0.3.7:5432"
  },
  "instances": [],
  "routes": [
    {
      "need": null,
      "port": "http",
      "at": { "type": "host", "host": "admin.shop.example" },
      "use": "address",
      "certificate": { "issuer": "Example CA", "notAfter": "2027-03-01T00:00:00Z" },
      "routing": "routed",
      "tls": "ready",
      "message": null,
      "checkedAt": "2026-12-01T00:00:10Z"
    }
  ],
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
  "routes": [
    {
      "need": null,
      "port": "http",
      "at": { "type": "host", "host": "admin.shop.example" },
      "use": "address",
      "certificate": { "issuer": "Example CA", "notAfter": "2027-03-01T00:00:00Z" },
      "routing": "routed",
      "tls": "ready",
      "message": null,
      "checkedAt": "2026-12-01T00:00:10Z"
    }
  ],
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
