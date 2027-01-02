# Scale to zero

An app that answers one request a day need not hold its instances the rest of the
time. With **scale to zero** its instances stop once nobody has been connected to it for 600
seconds, and the next connection starts them: it waits for the start and is then answered by
the app, which is not told it was started on demand and needs no change.

```sh
telo deploy scale shop-admin -s production --scale-to-zero      # on
telo deploy scale shop-admin -s production --no-scale-to-zero   # off
```

[Studio](studio.md#deploying-to-a-control-plane) has the same switch, **Scale to zero**, on
each app in a stage on its Deployments tab. The command, its output and what an app must expect
of it are Telo's own: see [Scale to zero](https://github.com/telorun/telo/blob/main/docs/deploy/overview.md#scale-to-zero).
This page is what the machines do.

## Where it is on

The setting is the deployer's, per app in a stage, unless the machine it runs on says
otherwise. Each placement answers one of three in `Limits.scaleToZero`:

| Placement | What it means |
| --- | --- |
| `optional` | The deployer chooses; a newly deployed app starts with it off. |
| `required` | Every app there scales to zero, whatever its deployer chose. Turning it off is refused: `scaleToZero: this placement scales every app to zero`. |
| `unavailable` | Nothing there scales to zero. Turning it on is refused: `scaleToZero: this placement cannot scale an app to zero`. |

A placement is `unavailable` where its agent does not offer scale to zero: an agent of a release
before it, [This computer](studio.md#this-computer), and a cluster whose agent still runs under a
chart from before it (see [Upgrading](#upgrading-and-going-back)). A setting a placement's limit
overrides is never rewritten: lifting `required` brings back what the deployer had chosen, and an
app stored off starts at once when it is lifted.

Studio shows the switch on and disabled under `required` ("This placement scales every
app to zero") and off and disabled under `unavailable` ("This placement cannot scale an
app to zero"). A sleeping app reads **Scaled to zero** where the ready count
would be, and a start that failed shows its message with what failed beneath.

### Requiring it on an agent

Whoever runs the machines can make scale to zero the rule, in a place the control plane's own
admin cannot reach: the agent's configuration. Its `limits.scaleToZero` has one value,
`required`. Left out, the deployer chooses.

```yaml
# /etc/telo-agent/config.yaml
limits:
  memoryMiB: 6144
  scaleToZero: required          # every app on this machine scales to zero
```

On Kubernetes it is the chart's value, and a control plane that installs its own agent passes it
through `agent.limits`:

```yaml
# values of the telo-agent release
enrollment: { existingSecret: telo-agent-enrollment }
limits: { scaleToZero: required }
```

```yaml
# values of the telo-control-plane release
agent:
  limits: { memoryMiB: 1024, instance: { cpuMillicores: 1000 }, scaleToZero: required }
```

Every other limit caps a setting of the target; this one caps the app's own setting of
that name, because the target's settings are written by the control plane's admin, who could lift
it. Beyond that:

- **The agent reads it as it starts.** Changing the file takes effect at the agent's next start;
  nothing is published again.
- **It holds while the control plane is unreachable,** or too old to know the setting: the agent
  stops idle apps all the same.
- **No request reaches it:** no protocol call, target setting or API of the control plane changes
  the agent's configuration.
- **A machine its admin enrolls on their own** carries its own configuration, and is limited only
  if its operator writes the same line.
- **An agent of a release before this one refuses to start** with the line, naming
  `/limits/scaleToZero`, so the limit is never silently missing. A chart of that release refuses
  the value when it renders. [This computer](studio.md#this-computer) takes no limit: it does
  not scale to zero.
- **A running app with no TCP port open to the network** is not stopped when the limit arrives (see
  [Apps that suit it](#apps-that-suit-it)).

## What counts as idle

An app is idle after **600 seconds** with nobody connected to any TCP port it opens to the
network. The period is fixed. The agent looks every 30 seconds, and stops the instances with the
stop grace as it does for any stop. The period starts over whenever a connection was seen, a
deployment, `restart`, `resume`, drain or wake started instances, scale to zero came into force
for the app, or the agent started.

- **Used is anyone connected, however quietly.** A WebSocket or a database session that sends
  nothing keeps the app running, and is never cut; so does a pooled connection until it closes.
  So does a connection the app opens to itself.
- **A connection that came and went between two looks counts,** also one that ended in a reset.
- **The agent's own health checks and readiness probes do not count,** and neither do other
  applications' or sessions' networks coming and going.
- **A load balancer that health-checks the app's own port keeps it running:** its connection is a
  connection. Point it at the address the app is routed at, or let it check the routing layer.
- **On Kubernetes, the routing layer may keep upstream connections open between requests.** An
  open one counts, so the app idles out only once the routing layer or the app closes it.
  What to lower is that keep-alive: `upstream-keepalive-timeout` of ingress-nginx, or the
  `connectionIdleTimeout` of an Envoy Gateway `BackendTrafficPolicy`.

How the agent looks differs per machine; see [Per driver](#per-driver).

## A cold start

At zero the app's address leads to the agent, which holds what connects, starts as many
instances as the app asks for (`replicas`), and carries the held connections to the first
instance that is ready, with everything they sent. Ready here is the rollout's health test without
its 10-second hold: `GET /readyz` answers 200 and the port accepts a connection. Every connection
after that goes to the instances directly.

- **At most 256 connections are held for one app.** Beyond that the agent accepts no more
  until one is let go, and up to 256 more wait in each of its ports' queues. One app at its
  bound never keeps another from waking. The agent raises its open-file limit to the hard limit as
  it starts, since each held connection is two open files, and says in its output where it cannot.
- **A held connection stays carried by the agent until either side closes it,** so an update of the
  agent cuts it. New connections go to the instances directly.
- **A start once begun is finished,** whatever became of the connections that asked for it, so a
  client that gave up after 5 seconds of a 20-second start is answered by that same start when it
  tries again.
- **A start that fails** closes what it held and is reported as the app's `scaleErrorCode`
  (`rollout_failed`, `rollout_timeout` or `instance_start_failed`), with `scaleErrorMessage` and
  `scaleErrorDetail`, through every retry until a start succeeds; it reads `failing` in
  `telo deploy status` and Studio,
  and the app stays scaled to zero. The next start waits a second, doubling to a minute at
  most, counted per app; connections that arrive meanwhile are held and answered by that
  start.
- **Instances that find no room are `rollout_timeout`** once the version's `startSeconds` (300 by
  default) pass, with the scheduler's words on Kubernetes.
- **A deployment into a sleeping app is the start its connections wait for.** From when the
  agent takes it up, connections are held for its instances and no other version is started, so a
  single writer never has two; the first ready instance takes them. If the deployment fails they
  are closed, the app sleeps on, and the next connection starts the version that served,
  with no pause. Visitors therefore wait for a new version, and are disconnected if it fails. A
  wake under way whose instances are not ready yet is replaced, and its connections wait for the
  deployment.
- **Turning it off at zero starts the instances at once,** and `restart`, `resume`, a drain and
  every deployment start them too; they then idle out as ever. Changing only `replicas` wakes
  nothing. A suspended app has no activator and wakes on no connection. Where the app
  cannot start, the app reads `pending` and then `failing` with the same
  `scaleErrorCode`s as a start for a connection, and the agent keeps trying until an instance is
  healthy: ready for 10 seconds, as in a rollout.

### Timeouts in front of the app

Nothing in the agent sets a timeout on a route: how long a request may last is the owner of the
gateway's rule for everything behind it. A proxy in front of the app may therefore give up before
a start ends. Raise its limit to at least the app's `startSeconds`, or its cold starts
fail for whoever waits:

| In front | Gives up after | Raise |
| --- | --- | --- |
| Envoy Gateway | 15 seconds | the request timeout, below |
| ingress-nginx | 60 seconds | `proxy-read-timeout` in the controller's ConfigMap (seconds) |
| a proxy of yours | its read timeout | its read timeout |

For Envoy Gateway, apply this once per Gateway, in the Gateway's namespace. It also ends the
15-second cut of downloads and streams that the default applies to every route:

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

## What a sleeping app keeps

- **Its claim on the machine.** Its memory and CPU stay in `allocated` and in admission, so a wake
  finds room and a further deployment is `capacity_exceeded` once the machine is claimed. Scale to
  zero does not let one machine hold more than it could run at once; what it frees is the memory
  and processes really in use. On Kubernetes the pods' requests leave the nodes, so a wake there
  needs a node with room.
- **Its state, over restarts.** It stays asleep, on the same ports, over an update of the agent, a
  restart of the machine or of the agent's container, and a failed start's message is still served.
- **Its health and the time it was checked,** as last seen.
- **Its logs, as far as they last.** `streamLogs` answers 200 at zero: what the agent still has of
  the stopped instances, which may be nothing, then the end; following, the output of the
  instances the next connection starts. It wakes nothing. Output from before an idle stop is not
  kept, so send what is worth keeping to a log sink.

## Apps that suit it

- **A version that declares no TCP port open to the network** can never be started by a
  connection, so where scale to zero is in force it is refused `version_not_wakeable` as a
  deployment (a rollback is not judged) and as `scale` with `true`. One already running when the
  limit arrives keeps running, always on, reads `failing` with `version_not_wakeable` in
  `telo deploy status`, and goes on being deployed to, restarted and rolled back; once a wakeable version is current it
  scales to zero like any other.
- **Work that does not arrive as connections stops with the instances:** timers, schedules and queue
  consumers, every value held in memory, and UDP traffic neither wakes the app nor keeps it running.
  Keep what must survive in a database or a durable directory.
- **An app with no public address** is never called, so it runs only after a deployment, a restart or
  a resume, and idles out again. Neither case is refused: an app may be both, and an address may
  come later.

## Per driver

### Docker and systemd

At zero, the packet filter leads the app's address to a listener of the agent; once an
instance is ready, to the instances again. Two readings say whether the app is quiet: the
host's connection tracking holds no connection to its address (`TIME_WAIT` and `CLOSE` aside), and a
counter of connections opened has not moved since the last look, which catches a connection that
ended in a reset. Where the kernel's connection tracking cannot be read over netlink
(`nf_conntrack_netlink`), every application is taken to be in use and the agent's output says so.

While the agent restarts nothing listens for a sleeping app. The proxy, which outlives the
agent, dials again for 30 seconds, or the app's `holdSeconds` where its version writes alone
to a directory, so a visitor waits and is answered once the agent is back.

### Kubernetes

The Service of the app and Kubernetes' own EndpointSlices of it never change. To idle, the
agent adds the EndpointSlice `app-activator` beside them (`app-<app label>-activator` in
[a stage's namespace](kubernetes.md#one-namespace-for-a-stage)), leading to the pod of the agent that
holds the Lease at a port from 20000 to 29999 that stays the port's own (from 10000 to 19999 for a
port of a [need offering](need-offerings.md) without a public address), then sets the workload to
0. To wake, it sets the workload's replicas, forwards what is held once a pod is ready, and deletes
the slice. A connection to an app that runs never passes through the agent.

- **While no agent holds the Lease, a connection to a sleeping app fails:** seconds during
  an update of the agent, up to about 15 after a crash. The agent that takes the Lease leads what
  sleeps to its own pod at once. A running app never depends on the agent.
- **The activator's ports are reached only by whoever reaches the app's own ports:** the routing
  layer and the agent's edge for the routed ones and, for a [need offering](need-offerings.md), the
  apps that claim from it, at that offering's ports alone. The agent chart's NetworkPolicy admits
  the first (at the agent's `kubernetes.activatorPortRange`, `20000-29999`), and a NetworkPolicy
  `<helm release>-offering-<16 hex digits>` that the agent keeps in its own namespace admits the
  others (at ports of `kubernetes.claimantPortRange`, `10000-19999`, or of the first range where the
  port has a public address too). The chart renders both ranges and has no value for either. Each
  app with a wakeable version has a NetworkPolicy `wakeable` admitting the agent's pod, and
  only it, to the app's ports and to the counter's `status`.
- **An app holding a need offering idles like any other,** and a connection of an app that
  claims from it starts it. That policy is there for as long as somebody claims from the offering
  and it scales to zero, so going to sleep and waking change none. Where it cannot be written, the
  offering runs on, and an app that claims anew waits.
- **A connection held during a wake is carried by the agent until it closes,** one of an app to an
  offering included: a pooled database connection that started the offering may live for hours, and
  an update of the agent cuts it. The app connects again as after any lost connection.
- **A TCP app sees the agent's pod as the peer of a connection held during a wake,** and its real
  peer otherwise. `X-Forwarded-For` is unchanged.
- **The routing layer's data plane must run as pods of the cluster** (see
  [Kubernetes](kubernetes.md#requirements)).
- **Idle is read by a sidecar,** `connection-counter`, which every pod of a wakeable version carries
  from its rollout on, whether or not its app scales to zero, so turning the setting on or
  off replaces no pod. It shares the pod's network and passes no traffic; it counts the connections
  the kernel accepted, however short, and which are open on the app's ports, and the agent takes the
  least idle time over the pods. Where it answers nothing the app is taken to be in use. The app's
  readiness probe asks it, and it asks the app, so its own and the probe's connections are not
  counted.
- **What the sidecar takes of a node:** 32 MiB of memory and 50 millicores of CPU, requested and
  limited alike, **per instance of every wakeable version, whether or not it scales to zero.**
  The pods stay `Guaranteed`. The agent counts it against what the nodes have, and never against the
  app's `limits`, which bound the applications alone.
- **A version an earlier release of the agent rolled out has no sidecar.** Where scale to zero
  comes into force for it, and not when the agent updates, the agent rolls its pods once, finishing
  whenever there is room. Expect that one restart per app. An app that writes alone
  to a durable directory is down for its start time. With no room for the new pod the old one keeps
  answering; freeing room for one pod completes the roll.

### This computer

[This computer](studio.md#this-computer) does not scale to zero. Its placement answers
`unavailable`, and `scale` with `true` there is refused. Its owner suspends what they do not want.

## Upgrading and going back

- **The agent that updated itself under a chart from before this one** keeps that chart's rights and
  policies. It offers scale to zero only where its configuration holds `kubernetes.activatorPortRange`,
  which the chart renders, so until `helm upgrade` the placement answers `unavailable`. After it,
  the placement answers `optional` with no other step. A chart that renders
  `kubernetes.activatorPortRange` and no `kubernetes.claimantPortRange` scales everything to zero but
  a need offering with a port other apps connect to, which stays awake until `helm upgrade`.
- **Before going back to an older chart or agent, wake what sleeps:** turn the setting off on every
  app, and lift the limit where there is one. An agent from before scale to zero knows nothing of the
  slice `app-activator`, and would keep leading connections to an agent that does not answer. One up
  to 0.11.0 refuses to start once any app runs in a stage's namespace (see
  [Upgrading from 0.11.0 or older](kubernetes.md#upgrading-from-0110-or-older)), and then starts
  nothing that sleeps, in whatever namespace, until this release or a newer one runs there again.
- **`helm uninstall` leaves running applications running and sleeping ones asleep** until an agent
  runs there again; a connection to a sleeping one fails meanwhile. Installing again with the same
  enrollment Secret brings the target back, and a connection wakes the app. An app meant to run
  without an agent has scale to zero turned off first, and the limit lifted before that where there
  is one.
