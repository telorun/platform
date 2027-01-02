---
status: draft
priority: high
depends-on: []
packages: [apps/activator, apps/agent, apps/control-plane, packages/agent-protocol]
refinement: not-ready
---

# Deployed apps run without the platform

## Problem

`CLAUDE.md`'s Core goal says that a deployed app keeps running, comes back after a crash or a reboot, and answers at its addresses with valid certificates while the control plane and the agent are upgraded, stopped, unreachable or uninstalled, for any length of time. Today it does not:

| Where | What happens today |
|---|---|
| Kubernetes, an agent upgrade | The agent renders a serving version's pod from its own code and applies what differs, so a release that changes one line of it rolls every app, and an app that writes alone to a volume is down meanwhile. The closure store runs the agent's image and is replaced with it. |
| Docker and systemd, a crash or a reboot | Only the agent starts an app. With the agent stopped, an app that crashes stays down; after a reboot none runs, and the packet filter that leads an app's address to it is not there. |
| Scale to zero, every driver but This computer | Only the agent answers for a sleeping app. In a cluster connections fail for seconds at each agent update; with no agent the app never wakes. |
| Certificates | Where clients pin the control plane's own authority, a machine's intermediate lasts 7 days and only the control plane signs the next. DNS-01 renewal through lego, and the copies of TLS and pull Secrets in a cluster, need the agent. |
| Uninstall | `telo-control-plane uninstall` removes the apps of every enrolled machine, and `install.sh --uninstall` those of its own. After `helm uninstall` sleeping apps never wake, and an app with namespace access is no longer confined. |

## Constraints

None.

## Surface

**Added**

- `telo-activator` — the program that starts and leads what the agent recorded; its container on Docker; `/telo-activator` in the agent's image
- `telo-activator@.service` — its unit on systemd
- `<state>/activator/` — what it is led by and what it records
- `--remove-apps` — on `telo-control-plane uninstall`, `install.sh --uninstall` and `docker.sh --uninstall`
- `docker.sh --uninstall` and `docker.sh --uninstall --purge`
- `--replace` — on `docker.sh` and `install.sh`: asks for a token and enrolls the machine as its target
- In `<prefix>-edge`: Deployment, ServiceAccount, Role, RoleBinding, NetworkPolicy, Lease and ConfigMap `activator`, and a ConfigMap `activator-<label>` per environment
- In each application and stage namespace, and in `<prefix>-closures`: RoleBinding `activator`
- ClusterRole `<release>-activator`, and in the release namespace Role and RoleBinding `<release>-activator`

**Changed**

- `telo-control-plane uninstall` and `install.sh --uninstall` — leave apps running unless `--remove-apps` or `--purge` is given
- `telo-control-plane targets teardown` — run by an uninstall only with one of those flags
- `enrollment_exists` — says what `--replace` does to the apps that run
- `install.sh` on a machine enrolled with another control plane — its refusal names `--replace`
- `edgeIntermediate` (agent protocol §4) — valid until `issuer` ends
- `internal` and `external` of a need claim (agent protocol §6) — sent only while the control plane names the claim
- The line an enrollment with `--replace` ends with — says that the apps go on, where it said the former control plane removes them
- Gateway `<gateway.name>` of `gateway.create` — kept by `helm uninstall`
- `kubernetes` placement, tolerations, runtime class, `runtimeImage.repository` and pull Secret names — reach an app at its next deployment or restart
- `app-activator` — written by the activator; leads to the activator's pod that holds the Lease
- `<release>-offering-…` NetworkPolicies — in `<prefix>-edge`, owned by no object of the chart
- `<release>-confinement` and its binding — judge the activator's account too, and are kept by `helm uninstall`
- `telo-acme-<id>` — kept between runs
- Scale to zero under a chart from before this release — `unavailable` until `helm upgrade`, also where `limits.scaleToZero` is `required`

**Removed**

- The one restart of an older version's pods when scale to zero comes into force

## Vocabulary

None.

## Impact

- **Performance:** None on a running app's path; a sleeping app's first connection passes through the activator instead of the agent.
- **Complexity:** One new crate and program with its own files and control protocol; in a cluster a Deployment with a Lease, a ClusterRole, a ConfigMap per environment, Secret copying, more confinement rules and a recorded workload per version. The agent loses the packet filter's writes, crash restarts and holding connections.

## Solution

The host runs apps, and the agent changes them. What an app needs beside it is a small program the host keeps running, led by files on that host, as the session router and the claim relay already are. This computer is the goal's one exception and keeps its behaviour.

**The program is a crate of its own, `apps/activator`.** It holds the packet filter, starting, leading, waking, the claim relay's forwarding, and the formats of its files and messages. The agent depends on it, never the reverse. As with `apps/router`, its version is fixed at `0.0.0`, its identity is the SHA-256 of its bytes, the agent's image holds it, and the agent embeds it for systemd. So an agent release that does not touch it replaces no activator.

**Its files, messages, ConfigMaps and the slice only ever gain members.** A reader passes over a member it does not know and takes a missing one as its stated default. No member changes its meaning or goes: what cannot be said that way is a new member beside the old one, and both are written. So an agent and an activator of any two releases work together, in either order. This is the rule the claim relay's table already has.

### 1. Kubernetes: a serving version's workload is fixed

- **The whole workload of a version, without its replica count, is recorded before it is applied** and applied from that record for the version's life. So are its values and token Secrets. Replicas, the Service, NetworkPolicies, routes, claims, Role `app` and the slice still change in place; none of them replaces a pod.
- **What selects and admits a serving version never narrows**, held by a test in both layouts: the current agent is run over an app as 0.11.0 wrote it in a namespace of its own, and over one in a stage's namespace. The workload stays byte for byte, the Service selects the same pods at the same ports, and each policy still admits everything it admitted.
- **A version today's agent rolled out** is recorded from the live object at the new agent's first step, as the version its deployment annotation names, serving or rolling out. One that is missing is rendered, since nothing runs. Where the live object names another version than the one that serves, the serving one's template is already overwritten: it is rendered and recorded only if that rollout fails. Where that gives another template than before, its pods are replaced one by one with as many ready as asked; an app that writes alone is started again, as after any failed rollout. This can happen once per app, at this upgrade alone.
- **The agent writes replicas as a patch of that one field**, a right every chart gives. Only the activator uses the `scale` subresource.
- **Operator settings** that shape a pod reach an app at its next deployment or `telo deploy restart`, which is a deployment.
- **A version with no `connection-counter` sidecar** is never rolled to get one. It stays awake until its next deployment.
- **The closure store** is recorded the same way, today's included. Its image moves only when its own generation is raised, which a security fix may do; on `ReadWriteOnce` a pod that starts meanwhile waits for it.
- **Node loss:** the store returns once the cluster lets its volume move. On node-local storage it is lost with the node, as an app's own volumes there are: running pods go on, but no new pod starts. With a platform, deleting the claim `closure-store` and its pod has the agent make it again and fetch every closure; without one there is no way back. `ReadWriteMany`, or storage that moves, avoids it. `docs/kubernetes.md` says so beside `closures.storageClass`.

### 2. The edge's intermediate ends with its authority

- **It is valid until the authority that signed it ends**, 10 years from its making. It is signed again when the authority, the target's base domains or the excluded hosts change, or when its end is not its authority's, as a 7-day one's is at the upgrade.
- **No wire change.** An old agent takes a long one. A new agent keeps 7 days under an old control plane. An upgraded control plane signs again at its first round, which loads each edge once, as today's renewals do. A machine not connected since the upgrade still has its 7-day one. If the control plane is uninstalled before it connects, its apps go on, but once that one ends their hosts are certified by the machine's own authority, which clients trusting only the former one refuse. `docs/self-hosting.md` says to have every machine connected once before uninstalling.
- **The cost:** nothing revokes one. A machine that is taken over, or whose base domain went to another target, can sign for the domains it had until that authority ends, for every client that trusts it. `telo-control-plane ca set` does not end that: it only changes what new tokens name, and other machines' edges lose their intermediate while it is set. It still signs for no address, no host of the control plane and no further authority. Who cannot accept this gives the apps a publicly certifiable base domain. `docs/self-hosting.md` says so.

### 3. Machines: `telo-activator`

**It decides nothing: it starts what is recorded.** It starts apps at boot, after a crash and when a connection asks, and is the one writer of the packet filter's table. Where the engine no longer has an instance's container or network, it makes them exactly as recorded. It never chooses a version, drains or removes, and stops only an app the agent asks it to put to sleep.

- **Led by files.** One file for the machine (what is closed, IP forwarding, certificate entries, on-demand names) and one per environment (its address and ports, the instances to keep, its relay, whether it sleeps). An instance's entry is everything it is made of: on Docker the container's and the network's whole definition, on systemd the recorded arguments. It holds values, so it is root's alone. The agent writes a file and waits for the activator to say it is in force.
- **At boot:** the filter and IP forwarding, then networks, then instances, each led to once it is ready.
- **After a crash:** today's back-off, with how each instance ended recorded before it starts again. The agent reads and reports that record.
- **What it starts was healthy.** An instance enters the file once it is healthy, a rollout's new ones each in turn, as its address leads to them today, and leaves it, acknowledged, before it is drained or stopped. One that ends before that fails its rollout, as today, and nothing starts it again. One that ends after it, while its version still rolls out, is started again, and the agent, reading that end, fails the rollout as today. So a version that never became healthy and a suspended environment are never started. After a reboot in the middle of a rollout, the old instances still there and the new ones that were healthy start, with or without the agent; an app that writes alone to a volume, caught in the handover, is down until the agent is back. The agent then fails the rollout where a new instance had started, as today, since a reboot ends it like any other end, and the former version serves, an app that writes alone on its volume as the new one left it. Where none had started, the rollout goes on. Deploying again is the remedy.
- **On Docker** it is the container `telo-activator`, `unless-stopped`, of the agent's image, with the engine's socket, the host's network and `NET_ADMIN`: what the agent has today. Instances keep restart policy `no`, so the upgrade changes no container.
- **On systemd** it is the enabled unit `telo-activator@.service`. It remakes bridges and network namespaces after a reboot and starts each unit from its recorded arguments. Instances stay transient and running ones are untouched. It starts the session router's unit too, which a reboot loses today.
- **Sleep and wake.** The agent decides when an app sleeps, and the activator does it, by the steps of §4 with the environment's file in place of the ConfigMap: it leads the address to itself, and once asked for the stop, stops the instances and leaves the containers, unless a connection came meanwhile. On a connection it starts them and carries it; one that comes while they stop waits until they ended and are started again. A wake, a crash, a boot and a `docker system prune` are one path: start it, and where it is not there, make it first. With no agent, idle apps stay awake.
- **Images.** While the agent runs, each reconcile has the runtime image of every recorded instance, and lego's, in the engine. `docker system prune -a` with no platform removes those of sleeping apps: they, and DNS-01 renewal, stay down until the image is back. The activator's log names the image and the commands that restore it, and `docs/machines.md` states the limit.
- **Need offerings.** The activator answers the claim relays and writes the file that leads them. Their generation does not change, so no relay is made anew.
- **Certificates.** It starts lego on today's schedule from its record, as it does an instance, watches the files `proxy.certificates` names, and has Caddy load what changed. It answers Caddy's question whether an on-demand host may have a certificate. The DNS credential stays where it is; on Docker, a value written inline in `config.yaml` is also in that container's configuration, which root can read.
- **Its own replacement** happens only when its build changes. The new one takes over the listeners and the table; the old one carries what it holds for up to 24 hours.

### 4. Clusters: the same program, for waking and copied Secrets

Kubernetes restarts apps by itself, so here it wakes them and keeps copies current.

- **Pods.** Deployment `activator` of `<prefix>-edge`, two pods, made by the agent while an environment scales to zero or a Secret is copied. Its image is pinned to its own build, so an agent release alone moves no pod. The pod holding the Lease `activator` listens and wakes; the other waits. Every slice leads to that one pod.
- **What leads it.** One ConfigMap per environment, `activator-<label>`, written by the agent alone: the namespace; the names of the workload, the Service and the slice; each port with the one the activator listens at; the replicas to wake to, those last admitted; the start timeout; the copied Secrets; a number that rises with each sleep, and whether its stop is asked for; and whether to wake though nobody connected. All names are written out, so the activator knows no layout. The ConfigMap `activator` names the copies in the agent's own namespaces.
- **The slice** `app-activator` has the activator as its one writer; the agent only deletes it, with the environment or once it scales to zero no more. It carries the sleep's number and how that sleep stands, in three words that only the activator and the agent read: *holding* (it leads to the activator's pod, which holds what connects), *waking* (the same, marked before the workload is scaled) or *over* (no endpoint).
- **Going to sleep.** The agent writes the next number and waits until the slice is *holding* under it. It looks once more whether the app is used, and asks for a wake or for the stop of that number. The activator sets 0, unless a connection came since the slice was led: then that sleep is over, and its stop does nothing. With no slice led, nothing sleeps. A holder that takes over goes on from the slice: *holding* with the stop asked for, it sets 0; *waking*, it never does. It writes only while it holds the Lease, by the agent's own rule for its Lease.
- **Waking.** On a connection, or where the ConfigMap asks: mark the slice, scale to the recorded replicas, wait for a ready endpoint in Kubernetes' own slices, carry what is held there, empty the slice. Without an agent the app then stays awake.
- **From the number until that sleep is over, only the activator writes replicas.** A change of replicas, a deployment into a sleep, a setting turned off and the agent's own calls go through the ConfigMap. A suspended environment has no ConfigMap, and the agent sets its 0.
- **A start that fails:** what is held is closed at the start timeout, the workload stays scaled, and the next connection is held again. The agent, where there is one, reports it and may begin another sleep.
- **Copies.** The agent makes them, and under a chart from before this release it alone keeps them. Otherwise the holder also reads each source every minute and writes a copy that differs, by the same function of `apps/activator` and as the same field manager. Whichever read the source last is right; the other may put the former value back for a minute at most.
- **Which Secrets.** The ConfigMaps name those the configuration names. A pull Secret that only a recorded workload still names is no longer readable at its source: its copy stays as it is, neither renewed nor removed, until no record names it. `docs/kubernetes.md` says to renew a pull Secret under its name and, where it must be renamed, to keep the former credential valid until every app was deployed or restarted.
- **Rights, the same in both layouts.** The chart's ClusterRole `<release>-activator`, bound by the chart nowhere, allows `deployments/scale` and `statefulsets/scale`, reading and writing EndpointSlices, and reading and patching the Secrets of the copied names. The agent binds it in each application and stage namespace and in `<prefix>-closures`, whose pod is pulled by a copied Secret too, by the RoleBinding `activator`. In `<prefix>-edge` the Role `activator` allows the same of the copied Secrets. In the release namespace, Role and RoleBinding `<release>-activator` allow reading the source Secrets by name.
- **Confinement.** The policy admits exactly those objects by name and place. It judges the activator's account too: it scales and writes a slice only in an application's or a stage's namespace, and only an app's activator slice, leading to at most one pod of `<prefix>-edge`. The agent may only delete that slice.
- **Kept by `helm uninstall`,** and by Argo CD, by the two annotations the control plane's chart keeps its data with: the ClusterRole, the Role and binding in the release namespace, the policy with its binding, and the Gateway that `gateway.create` makes, which every app's route is attached to. Nothing else of either chart is needed by a running app. Deleting the release namespace deletes the source Secrets, which ends the copying, and the Gateway where it is there, which ends the apps' addresses.
- **Before `helm upgrade`,** an agent that updated itself may not bind `<release>-activator`, which one access review says. It then offers no scale to zero and starts what sleeps, once, until `helm upgrade`; `limits.scaleToZero: required` does not stop it from starting for this reason.
- **When its build changes,** a pod has one hour to finish what it carries.

### 5. Uninstalling the platform leaves apps running

| Command | By default | `--remove-apps` | `--purge` |
|---|---|---|---|
| `telo-control-plane uninstall` | The control plane and this machine's agent go; other machines are asked nothing | Apps go everywhere, data stays | And volumes and identities |
| `install.sh --uninstall` | The agent's service goes | Apps go, data stays | And volumes and identity |
| `docker.sh --uninstall` | The agent's container goes | Apps go, data stays | And volumes and identity |
| `helm uninstall` | As today, and sleeping apps wake | – | – |

- **`telo-agent teardown [--purge]`, `telo deploy targets delete` and the protocol's `teardown` are unchanged**: each asks for removal. A teardown stops the activator before anything else.
- **What stays on a machine:** apps, their networks, the edge, the session router, the activator, the relays and the state directory. Editor sessions and shares end at an uninstall on a machine; in a cluster, sessions run out.
- **Other machines' agents** go on waiting for a control plane. The uninstall lists them, each with the line that removes it.
- **Removing what stayed, later,** is the line each uninstall prints. On systemd the executable stays for it. On Docker it is a container of the agent's image that just went, which the uninstall tags `docker.io/telorun/telo-agent:<version>` and leaves, so the line works offline; it carries the configuration's mounts where there are any. `docker.sh --uninstall --remove-apps`, run later, runs the same container.
- **Installing again with the same control plane** finds the same target and its apps, and restarts nothing.
- **With a new control plane,** the apps run on as they are, for as long as they like. A machine joins it with `--replace`, which asks for the new token. What already runs there goes on from its records, reported by the agent and managed by no control plane. It reports them by name, state and what their manifests declare, never a value: the machine's key and target are new, so values sealed for the former target open no more and `held` is null for them, and what the activator's files or a cluster's Secrets hold in plain form is never read for a report. A need claim's values are reported only while the control plane names that claim. One thing changes: a host certified by the former control plane's own authority is certified by the machine's own from then on, which clients trusting only the former one refuse. `telo-agent teardown` first removes the apps and keeps their volumes. `enrollment_exists`, the line an enrollment ends with and `docs/self-hosting.md` say so. In a cluster, as today, a new token in the enrollment Secret is the override.
- **The line of the new control plane does it on both drivers,** with the agent there, after an uninstall or after a teardown, and volumes stay on disk each time. `docker.sh --replace` asks for the token though the machine has an identity, fetches the agent by that token, and only then stops and removes the container `telo-agent`, where it is there, and starts the new one, with the same configuration where no flag gives another. A refusal before that changes nothing. Where the token is then not taken, the agent goes on as who it was, and its log says why. `install.sh --replace` passes over the address it would refuse, stops `telo-agent.service`, runs `telo-agent enroll --replace`, and starts the service again whether or not that succeeded. Without the flag both bring the machine back as who it was, with no token; where its control plane cannot be reached, `docker.sh` names the flag.

### Examples

**This machine's agent, on systemd.** Before, the apps go with it (the teardown's own log lines, which come first, are left out here and below):

```console
$ sudo sh install.sh --uninstall
Removed telo-agent.service, 3 app units and 1 router unit.
```

After, they stay, through a crash and a reboot, until they are removed:

```console
$ sudo sh install.sh --uninstall
Removed telo-agent.service.
3 applications go on running, with their proxy and certificates. To remove them, run:
  sudo telo-agent teardown --yes
$ sudo systemctl kill --signal=KILL 'telo-app-*.service'
$ sudo reboot
```

```console
$ curl -sS -o /dev/null -w '%{http_code}\n' https://shop.example.com/
200
$ sudo telo-agent teardown
Everything this agent runs on the machine is stopped and removed: 3 apps, with their networks, images and closures.
  shop · production · acme
  blog · production · acme
  reports · production · acme
The data of these volumes stays where it is, as does who this machine is:
  vol_7f3k2m /var/lib/telo-agent/volumes/vol_7f3k2m

Go on? [y/N] y
```

Removing everything at once, and a flag given alone:

```console
$ sudo sh install.sh --uninstall --remove-apps
Removed telo-agent.service, 3 app units and 1 router unit.
$ sudo sh install.sh --uninstall --purge
Removed telo-agent.service, 3 app units, 1 router unit, /var/lib/telo-agent and /etc/telo-agent.
$ sudo sh install.sh --remove-apps
install.sh: --remove-apps is for --uninstall
Nothing was changed.
```

**This machine's agent, on Docker.** Before, `docker.sh` has no `--uninstall`. After:

```console
$ sudo sh docker.sh --uninstall
Removed the container telo-agent.
3 applications go on running, with their proxy and certificates. To remove them, run:
  sudo docker run --rm --network host --cap-add NET_ADMIN -v /var/run/docker.sock:/var/run/docker.sock -v /var/lib/telo-agent:/var/lib/telo-agent docker.io/telorun/telo-agent:0.12.0 teardown --yes
$ sudo docker system prune --force
$ curl -sS -o /dev/null -w '%{http_code}\n' https://reports.example.com/
200
$ sudo sh docker.sh --uninstall --remove-apps
Removed 3 applications, their proxy and the container telo-activator. /var/lib/telo-agent keeps their volumes and who this machine is.
$ sudo sh docker.sh --uninstall --purge
Removed /var/lib/telo-agent and /etc/telo-agent.
```

`reports` was asleep when the prune removed its container; the request made it again.

**A control plane and its machines.** Before, every application goes:

```console
$ sudo telo-control-plane uninstall
Machines enrolled here besides this one:
  eu-1 (connected)
  eu-2 (never connected)
This removes the control plane and every application on this machine and on eu-1, eu-2. It keeps /var/lib/telo-control-plane
(the store and its backups), and each machine's volumes and identity.
Type uninstall to go on: uninstall
Asking the other machines to remove everything; each is waited for, 10 minutes at most.
eu-1: removed everything
eu-2: did not answer; on it run: sudo docker start telo-agent && sudo docker exec telo-agent /telo-agent teardown --yes
The control plane is removed. /var/lib/telo-control-plane (the store and its backups) and the applications' volumes in
/var/lib/telo-agent/volumes are kept: installing again for the same address brings them back.
Then run the install line again on each other machine; it brings that machine back, needing no token.
```

After, none does, and `--remove-apps` does what the command did before:

```console
$ sudo telo-control-plane uninstall
Machines enrolled here besides this one:
  eu-1 (connected)
  eu-2 (connected)
This removes the control plane and this machine's agent. No application is stopped, here or on eu-1, eu-2.
It keeps /var/lib/telo-control-plane (the store and its backups).
Type uninstall to go on: uninstall
The control plane is removed. No application was stopped. Installing again for the same address finds them.
To remove the applications of a machine, run on it:
  this machine: sudo docker run --rm --network host --cap-add NET_ADMIN -v /var/run/docker.sock:/var/run/docker.sock -v /var/lib/telo-agent:/var/lib/telo-agent docker.io/telorun/telo-agent:0.12.0 teardown --yes
  eu-1: sudo docker start telo-agent && sudo docker exec telo-agent /telo-agent teardown --yes
  eu-2: sudo telo-agent teardown --yes
```

```console
$ sudo telo-control-plane uninstall --remove-apps --yes
Asking the other machines to remove everything; each is waited for, 10 minutes at most.
eu-1: removed everything
eu-2: removed everything
The control plane is removed. /var/lib/telo-control-plane (the store and its backups) and the applications' volumes in
/var/lib/telo-agent/volumes are kept: installing again for the same address brings them back.
Then run the install line again on each other machine; it brings that machine back, needing no token.
```

```console
$ sudo telo-control-plane uninstall --purge --yes
Asking the other machines to remove everything; each is waited for, 10 minutes at most.
eu-1: removed everything
eu-2: removed everything
The control plane, its store and every application are removed.
```

**A cluster.** `reports` sleeps in both. Before, its address fails until an agent runs again:

```console
$ helm uninstall telo-agent --namespace telo-agent
release "telo-agent" uninstalled
$ curl -sS -o /dev/null -w '%{http_code}\n' https://reports.apps.example.com/
503
```

After, it wakes:

```console
$ helm uninstall telo-agent --namespace telo-agent
These resources were kept due to the resource policy:
[ClusterRole] telo-agent-activator
[Role] telo-agent-activator
[RoleBinding] telo-agent-activator
[ValidatingAdmissionPolicy] telo-agent-confinement
[ValidatingAdmissionPolicyBinding] telo-agent-confinement

release "telo-agent" uninstalled
$ curl -sS -o /dev/null -w '%{http_code}\n' https://reports.apps.example.com/
200
```

Removing the apps and what was kept, later:

```console
$ kubectl delete namespace --selector deploy.telo.run/install=telo-agent
$ kubectl delete validatingadmissionpolicybinding,validatingadmissionpolicy telo-agent-confinement
$ kubectl delete clusterrole telo-agent-activator
$ kubectl --namespace telo-agent delete rolebinding,role telo-agent-activator
```

With `gateway.create: true` and `gateway.name: apps`, the list of what was kept names `[Gateway] apps` too, and it goes last:

```console
$ kubectl --namespace telo-agent delete gateway apps
```

An agent that updated itself under the chart of the release before offers no scale to zero, with `limits.scaleToZero: required` too, until the chart is upgraded:

```console
$ telo deploy scale reports -s production --scale-to-zero
scaleToZero: this placement cannot scale an app to zero
$ helm upgrade telo-agent oci://ghcr.io/telorun/charts/telo-agent --version 0.12.0 --namespace telo-agent --reuse-values
$ telo deploy scale reports -s production --scale-to-zero
```

**Another control plane, while apps run, on systemd.** Before, the script does not lead there, and the command says what is not so:

```console
$ sudo sh install.sh
install.sh: this machine is enrolled with the control plane at https://telo.example.com, and this install.sh is the one https://telo.lab.example serves. Run `telo-agent teardown` first to enroll with https://telo.lab.example, or run the install.sh https://telo.example.com serves to upgrade.
Nothing was changed.
$ sudo telo-agent enroll --driver systemd --token-file /root/token
enrollment_exists: this machine is enrolled as eu-1 (systemd). Run `telo-agent teardown` first, or pass --replace to enroll as the new token's target.
$ sudo telo-agent enroll --driver systemd --token-file /root/token --replace
Left eu-1 (its control plane removes what it put here) and enrolled as lab-1 at https://telo.lab.example with driver systemd.
```

After:

```console
$ sudo sh install.sh
install.sh: this machine is enrolled with the control plane at https://telo.example.com, and this install.sh is the one https://telo.lab.example serves. Pass --replace to enroll with https://telo.lab.example, or run the install.sh https://telo.example.com serves to upgrade.
Nothing was changed.
$ sudo telo-agent enroll --driver systemd --token-file /root/token
enrollment_exists: this machine is enrolled as eu-1 (systemd). Pass --replace to enroll as the new token's target: where that is another, what runs here goes on and no control plane manages it, and hosts certified by the authority of https://telo.example.com are certified by this machine's own. To remove the apps first and keep their volumes, run `telo-agent teardown`.
$ sudo sh install.sh --replace
Enrollment token (hidden):
Left eu-1 and enrolled as lab-1 at https://telo.lab.example with driver systemd. 3 applications of eu-1 go on running, managed by no control plane.
```

**And on Docker.** Before, `docker.sh` asks for no token on a machine that has an identity, and brings it back as who it was. After:

```console
$ sudo sh docker.sh --replace
Enrollment token (from `telo deploy targets enroll`, shown nowhere):
Fetching the agent from https://telo.lab.example.
The agent runs. `telo deploy targets list` shows this machine once it has enrolled.
```

### Delivery

One feature, built in the order above. The activator on machines comes before clusters, and the uninstall last, since it relies on every other part.

### The upgrade itself

No app, container, pod or unit is restarted by it. **Two things are cut, once:** a connection today's agent is carrying after waking an app lives in that agent's process and ends with it, as at every agent update until now; and in a cluster, connections to a sleeping app fail until the activator's first pod is ready or, under the older chart, until the app has started. Nothing is done by hand on a machine. A cluster takes one `helm upgrade`. Whoever scripted an uninstall to remove apps adds `--remove-apps`.

### What an implementer checks first

The design rests on these, each tried on the real thing before what depends on it is built. Where one does not hold, the work stops and the plan is changed.

- **Kubernetes:** applying the live template as read makes no new ReplicaSet and no new StatefulSet revision; giving up `replicas` after patching the same value leaves the count; a kept policy, ClusterRole, Role, binding and Gateway are adopted by an install under the same name; the claim `closure-store` deletes cleanly while its pod is pending, and the store fills again by itself.
- **Docker:** an instance keeps its configured address over a restart of the daemon and the machine; a stopped container keeps its image through `docker image prune -a`; the release pushes `docker.io/telorun/telo-agent:<version>`, not the digest alone.
- **systemd:** a network namespace made again at the same path, and the recorded arguments, are enough to start a unit after a reboot; a running transient unit cannot be given `Restart=`.
- **Caddy, the pinned release:** a conditional load of its configuration behaves as documented, and `--resume` keeps the result.

### Documentation and releases

- Agent protocol §6, and §4 with the rule of when an intermediate is signed again; vectors for the activator's files, messages and ConfigMaps, in `apps/activator`: a released vector is never edited, and one holds a member nobody knows.
- The guides and READMEs of `apps/activator`, `apps/agent` and `apps/control-plane`, and the root guide's tables; `docs/machines.md`, `docs/kubernetes.md`, `docs/scale-to-zero.md`, `docs/self-hosting.md`.
- `apps/activator` carries its `LICENSE` and is scanned with the agent's image.
- Fragments on `apps/agent`, which carries the activator, `apps/control-plane` and `packages/agent-protocol`; the changed uninstall default is described as a break.

### Related plan

`2027-01-01-attack-protection.md` rests on "on a machine nothing runs before the agent does", which stops being true here. It follows this plan: its router starts from a file on machines as in clusters, its inspector is started by the activator, and its packet filter rules are in the machine's file, so its allowlist holds from boot.

## Decisions

- **A program that starts apps, not Docker's restart policy** — after a reboot the engine starts containers before the packet filter is there, and it cannot lead to an app only once it answers; and both the engine and the agent would count restarts.
- **A program that starts apps, not persistent systemd units** — a running transient unit cannot be given `Restart=`, so the first crash after the upgrade needs a program anyway. An app is led to only once it answers, and a sleeping one starts on a connection, neither of which a unit file does. Persistent units would take over the start alone, and make systemd and Docker differ in back-off and in how an end is recorded.
- **A record it can start from, not containers made in advance** — a scheduled prune removes a stopped container, and with it a sleeping app for good.
- **Recording what was applied, not keeping the rendering stable** — the rendering is held byte for byte today by a fixture, for an app in a namespace of its own. That also freezes the pods of every later deployment, and it cannot hold what is not code: an operator's settings and image names. With a record, new deployments may differ and serving ones do not.
- **One program for the filter, starting, leading and waking** — the filter's table says where an app's address leads, and that changes with each start, each readiness and each wake, so it has one writer.
- **A crate of its own, not a second program of the agent's** — that would carry the agent's version, so every agent release would replace the activator and cut what it carries.
- **One holding pod in a cluster, not every pod** — leading slices to several needs agreement between them; one by Lease needs none, and costs seconds when its node dies.
- **An agent ahead of its chart scales nothing to zero** — holding connections itself would keep a second waking implementation for good.
- **The chart's NetworkPolicy keeps the agent's activator ports** — removing them would refuse connections to sleeping apps until the new agent runs, and nothing listens there afterwards.
- **Formats that only gain members, not a generation or a handshake** — nothing answers a ConfigMap, so no reader could act on a number.
- **The chart keeps its Gateway, and goes on making it** — dropping `gateway.create` would delete the live one at the next `helm upgrade`, and the agent making it would need new rights for the same result.
- **A rollout cut by a reboot fails** — telling a reboot's end from any other needs a recorded boot, and would count a version that took the machine down as healthy.
- **The agent decides sleep, the activator carries it out** — whether a connection came and whether the app may be stopped are one question, so one process answers it. An app that stays awake with no agent breaks nothing; one that cannot wake does.
- **A long intermediate, not a shorter renewal elsewhere** — any life that needs the control plane to go on ends the app's certificates without it. Rotating the authority would need both roots on every client.
- **Secrets are still copied in a cluster, by two writers with one function** — an Ingress reads only its own namespace, so something there must keep the copy current. The activator alone could not pull its own image and has no rights under an older chart; the agent alone would leave a renewed Secret uncopied once it is gone.
- **`--remove-apps`, not `--teardown` or `--all`** — the first is the project's own word, and the second does not say what goes.
- **No protocol member for "keep the apps"** — an older agent would ignore it and remove them.
- **`--replace` stays the override, with no refusal while apps run** — a token does not name its target, so only an enrollment that spends it could tell, and requiring a teardown would stop every app to recover a revoked agent. The apps run from their records whoever the machine belongs to.
- **`--replace` asks for the token, not a teardown that forgets the identity** — every return to the same control plane would then need one. `docker.sh` is the same file for every control plane, so it cannot tell by itself.
- **Flux export and cloud targets are not here** — neither closes a gap of the targets there are.
- **Not covered, since nothing of an app needs it:** the control plane's own hosts answer 502 once it is gone; a forward left by a move lasts while its source machine is up; closures, volumes and logs are on the host already. A machine's own root certificate ends after 10 years, which the docs name as the one date to plan for.

**Verify**

- Under steady requests, an upgrade from the previous release on Docker, systemd and Kubernetes changes no container, unit, pod or workload revision, and fails no request beyond what a load of the edge may today and what "The upgrade itself" names.
- With the agent and the control plane removed: an app is killed, the machine reboots, and every address answers, a sleeping app's included.
- With no agent on Docker, `docker system prune --force` while an app sleeps: the next connection is answered, and the next lego run works.
- During a boot, nothing of an app answers another app or another machine before the filter is in force.
- With the clock moved past each renewal and no platform running, every address presents a valid certificate. An intermediate is signed once per cause and never otherwise.
- The agent and the activator, killed at each fault point, take the same step again.
- In a cluster, in both layouts, with the agent and the holding pod killed at each step of a sleep and a wake, an app ends either answering or asleep and led. With no agent, a renewed source Secret reaches every copy, and an app with namespace access stays confined after `helm uninstall`.
- Under the chart of the previous release, the new agent rolls out and scales apps, and starts what slept.
- A release that changes how a pod is rendered replaces no pod of a serving version. Two agent releases that do not touch `apps/activator` carry the same activator, byte for byte.
- Each uninstall without a flag leaves every app running, and with `--remove-apps` leaves none; the line it printed removes them later.
- On Docker and systemd, after an uninstall, after a teardown and with the agent running, `--replace` enrolls with another control plane and every volume's files are still there. A token that is not taken leaves the machine the agent it was. With apps running it restarts nothing, and they go on through a crash and a reboot.
- A connection opened at each point between an app being led to the activator and its last stop, in a cluster and on a machine, is answered, and the app is then awake or asleep and led.
- Under steady requests, a rollout of an app with four instances leads to at least as many as today at each step. One whose instance exits before it is healthy fails once and starts nothing again.
- After a pull Secret is renamed in the chart's values, a serving version's pod that is deleted is pulled and runs.
- An agent upgraded during a rollout that then fails, in both layouts and for both workload kinds: the serving version answers, a Deployment with never fewer ready than asked.
- After `--replace` to another control plane, on a machine with an offering and a claim, no report carries a value of an app or of a claim. A control plane restored from a backup older than a claim still gets its values.
- The activator reads every released vector. An agent and an activator of two releases, either one the newer, put an app to sleep and wake it.
- With `gateway.create: true`, every app answers after `helm uninstall`, and installing again takes over the same Gateway.
- A machine rebooted in the middle of a rollout, once a new instance had started, reports the deployment failed and answers with the former version, for an app that writes alone too.
