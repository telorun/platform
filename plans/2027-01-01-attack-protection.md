---
status: draft
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/router, apps/inspector, docs, scripts, .github]
refinement: not-ready
---

# The edge stops attacks by default, and a machine can be closed to all but listed addresses

## Problem

Every public request to a deployed application passes an edge, and nothing there judges it.

- **No attack is recognised.** A scanner asking for `/.env` or a request carrying SQL injection reaches the application as any other.
- **No sender is limited.** One client can take all of an application's capacity, and nothing bans an address.
- **An application can attack others.** What it sends to the internet is not limited, so one that is hostile or taken over can send spam, scan networks or flood a website from the operator's address. An editor session can do the same.
- **Password spraying goes unnoticed.** The control plane counts failures per account only, so one password tried over many accounts is never slowed.
- **A sign-in flood locks people out.** Two password hashes run at once; further sign-ins are refused `overloaded`.
- **Nobody can be kept out by address.** A customer whose applications may be reached only from their own network needs a firewall or proxy outside Telo. A refusal such as `403` is not enough for them: it confirms that something is there.

## Constraints

None.

## Surface

**Added**

Agent configuration (`/etc/telo-agent/config.yaml`, and the values of the `telo-agent` chart where noted):

- `allowedAddresses`: addresses and CIDRs, IPv4 and IPv6. Once set, no other address can connect to the machine's web ports. Not a chart value.
- `protection.enabled`: `true` by default; also a chart value.
- `protection.scanners`, `.exploits`, `.passwordGuessing`, `.floods`, `.outboundAbuse`: `block` (the default), `detect` or `disabled`; also chart values.
- `protection.bodyExploits`: the same three, `detect` by default; also a chart value.
- `protection.neverBan`: addresses and CIDRs that are judged but never banned; also a chart value.
- `protection.environments.<environment id>`: for one application, another mode of `exploits`, `bodyExploits`, `passwordGuessing` or `outboundAbuse`, and `excludedRules` (rule ids not applied); also a chart value.
- `proxy.trustedProxies`: whose `X-Forwarded-For` is believed on 80 and 443, for a CDN that connects there. Behind a proxy of your own it stays `proxy.behind.trustedProxies`.
- Chart value `routing.trustedProxies`: the same in a cluster.
- Chart value `router.replicas`: how many router pods run, 2 by default, at least 1; `kubernetes.router.replicas` in the agent's configuration.

Each chart value is `agent.<name>` in the `telo-control-plane` chart.

Commands:

- `telo-agent protection status [--json]`, an object of `enabled`, `modes`, `inspector` (`running`, `unavailable`, `disabled`), `allowedAddresses`, `unrenewableCertificates` (`host`, `until`), `bans` (`address`, `until`, `incidentId`), `unknownEnvironments`, `suspectedProxies`, `unprotectedPorts` (`environmentId`, `port`, `protocol`), `configurationError`, `clientAddressesVisible` and `port25Refused`.
- `telo-agent protection incidents [--json]`, an object of `incidents` (`id`, `at`, `action` (`blocked`, `detected`, `limited`), `class`, `message`, `address`, `environmentId`, `sessionId`, `method`, `path`, `ruleId`, `count`).
- `telo-agent protection unban <address>`

Answers, each `application/problem+json`:

- `403 address_banned` and `403 request_blocked`, both with the member `incidentId`; `415 encoding_unsupported`; `503 inspection_unavailable`.

Header:

- `X-Forwarded-Port`, the port the visitor connected to, which the edge sets on every request it hands on, over one a client sends.

Programs:

- `telo-inspector --listen <socket path>`, in the agent's release.

The router:

- `telo-router --inspector <socket path>`: where its inspector answers. On a machine `<state>/inspector/<sha256>/inspector.sock`, in a pod `/inspector/inspector.sock` on a volume the two containers share.
- `telo-router --table <file>`: in a cluster, the applications' routes it starts from, the Secret `router-table` in `<prefix>-edge`.
- Control protocol, generation 2: a route's `environmentId`, `port`, `holdSeconds`, `modes`, `excludedRules` and `forwardedFrom`; the table's `modes`, `neverBan` and `trustedProxies`; the messages `status`, `incidents` and `unban`.

**Changed**

- `control-plane.sh` and `docker.sh` give the agent `/etc/telo-agent`, read-only, whether or not `config.yaml` is there, and merge the file with what `--behind-proxy` and `--trusted-proxies` set; `proxy.behind` set in both is refused. `docker.sh` run again makes an agent container that lacks the directory anew, its applications running on; until then the agent says at each start and in `protection status` that it does not see the file.
- On Docker the files a `proxy.certificates` entry names belong under `/etc/telo-agent`. One the agent cannot see is a fault that says so, and the certificate read last stays in force.
- The agent takes a changed `protection`, `allowedAddresses`, `proxy.certificates` and `proxy.trustedProxies` without a restart.
- In the control protocol a route has a `host` or a `port`. A `host` may be a family, `*.<name>`, which stands for one label; an exact host wins over it. The `remove` of a `change` lists hosts, families and port numbers.
- The edge sends the control plane `X-Forwarded-For` with the one client address it determined.
- A common password is refused when one is set, and after many failures from one network its sign-ins are slowed.
- `telo-router` carries the requests of every application, not only those of sessions and shares; on a machine only while protection is on.
- In a cluster, the Ingress or HTTPRoute of an application's `http` port is made in `<prefix>-edge` and leads to the Service `router`, whose pods always run, `router.replicas` of them. Those of `https` and `grpc` ports stay as they are. The agent's Ingresses carry `nginx.ingress.kubernetes.io/canary: "false"`.

**Removed**

- None.

## Vocabulary

None.

## Impact

- **Performance:** One more local hop for every request to an application, and inspection of its URL, headers and up to 64 KiB of a structured body. By estimate 100–250 MB more memory in use per machine, at most 256 MiB for the inspector and the router's raised limit, measured before the inspector ships. As today, what Telo's own programs use is not taken off what a machine offers applications; `limits.memoryMiB` does that. While a new build takes over, two inspectors run for about a minute, longer only while an old request's body still arrives. In a cluster `router.replicas` pods always run, each requesting the router's memory and the inspector's: about 1 GiB with the default of two. There the hop is over the cluster's network, and the router opens a connection to the application for every request, where most ingress controllers keep theirs: by estimate a millisecond or less each, unmeasured.
- **Complexity:** High. The session router becomes the path of every application, a Go program joins the release with its own scans and updates, cluster routes move to another namespace, and the agent's packet filter, its configuration and the control plane's sign-in each gain a part.

## Solution

**Waits on:** for `telo-router` alone, a Telo release whose `http-transport` accepts 64 KiB of headers, as the edge does today; it accepts 32 KiB and 100 fields. Developed in `telorun/telo`.

Numbers marked * are starting points that the measurement or the tests may move.

### The allowlist

**An address that is not listed gets no answer at all.** The agent's packet filter drops everything it sends to ports 80 and 443 and to the machine's application ports, IPv4 and IPv6 alike, so to that sender the ports time out. It applies to the whole machine: the control plane, if it is there, and every application, session, share and custom domain.

- **The drop is by destination port and holds for open connections too**, so an address taken off the list loses what it had open. Connections the machine makes itself are not affected.
- **The edge holds the same list.** After a reboot the edge starts before the agent and could answer for a moment. Its own configuration closes an unlisted connection before a certificate is shown, and on port 80 without an answer. In that moment an outsider sees an open port that closes, and nothing else.
- **It fails closed.** At start, a list that does not read is refused, naming the entry. A later edit that does not read leaves the list in force as it was, and the log and `protection status` say so. Where the kernel refuses the rule, the edge does not listen.
- **It is independent of `protection`.** Listed addresses are still judged and can still be banned.

**What stays reachable:** SSH and every port that is not Telo's, and the machine's own programs, applications and sessions. The machine still answers a ping; hiding it altogether is the hosting provider's firewall.

**Everybody else who needs the machine must be on the list:** people, CI that deploys, machines that forward to this one while an application moves, and, on the control plane's machine, every other machine enrolled there. The install says so and names the command that lists the machines; one left out shows as not connected. An operator who locks themselves out corrects the list over SSH.

**A move from an open machine opens nothing.** The destination judges the client's address, which the forwarding machine names, and closes the connection when it is not listed.

**Certificates must not need a visit from outside.** Let's Encrypt's ordinary challenge connects to the machine, so with an allowlist a host takes its certificate by DNS challenge, from files, or from the machine's own authority. A host that has none of these keeps the certificate it has until that ends; the log and `protection status` name it with that date and the `proxy.certificates` entry to add. Without a certificate in hand, or once it has ended, the host is `refused`, and a deployment whose own address it is fails `routing_unavailable`, naming the same entry. This is judged by the certificates the edge keeps, so a restart of the agent decides the same. One entry for `*.<domain>` covers the control plane and every application under it; a custom domain needs its own.

| Scenario | The allowlist |
|---|---|
| Control plane's machine; more machines, Docker or systemd | Full: outsiders get no answer. Each machine has its own list |
| A CDN straight to 443 | List the CDN's ranges: only the CDN can connect. Which visitors pass is the CDN's setting |
| Behind your own proxy | Refused beside `proxy.behind`: outsiders connect to your proxy, so the rule belongs there |
| Kubernetes | Not offered: outsiders connect to the load balancer. `docs/kubernetes.md` shows `loadBalancerSourceRanges` on the controller's Service |
| This computer | Not needed: loopback only |

### Where requests are judged

Everything is inside the agent's signed release, so nobody installs anything apart.

- **The edge ends TLS and hands on; `telo-router` finds the application in its table**, as it does for sessions, judges the request and dials the application. On a machine the edge also chooses between this machine and a forward to another. An application told apart by its port is found by `X-Forwarded-Port`, every other by host. A family of hosts, `*.<name>`, is one route, found where no route has the exact host, for names one label longer, as the edge and certificates read it. Behind a proxy of your own the edge writes the public listener's port. In a cluster no table holds a port, so the header changes nothing there.
- **The agent pushes one table, on machines and in clusters**, over the control protocol. A route with `environmentId` is judged; one without, a session's or a share's, is passed on as today. Modes, `neverBan` and trusted proxies stand once beside the routes. So changing a mode, `neverBan` or an exception never loads the edge and ends no connection. The edge holds the allowlist and `proxy.trustedProxies` too, so changing one of those loads it once, as a new address does.
- **In a cluster a router also starts without the agent**, as applications do. Each time before it pushes, the agent writes the applications' routes to the Secret `router-table`. A router pod that has had no table from the agent for 10 seconds* starts from it; the wait keeps a pod that replaces another from answering a session's host `404`. On a machine applications start with the agent, so the router listens once the agent's table is applied and the edge holds requests until then, up to 30 seconds, as today.
- **A request waits for an application that accepts nothing, as today.** The router judges the URL and headers, then connects, with the body still unread. While the address accepts nothing it tries again every 100 ms, up to the route's `holdSeconds` (the environment's where its version writes alone, 30 otherwise), and only while nothing was sent; after that it answers `502 upstream_unreachable`. A route without `holdSeconds`, a session's or a share's, is tried once, as today. The edge holds only while the router itself does not listen, so a load of the edge ends no held request and waits for no application that holds.
- **Order:** the router has applied a new route before the edge or a route object leads to it, and a removed route leaves the edge first.
- **In a cluster `telo-router` is behind any Ingress or Gateway.** The route object of each application's `http` port is made in `<prefix>-edge`, as those of sessions are today, and leads to its pods. A table too large for a Secret, past about 3,000 applications, is taken out of it and the agent's log says so; a pod that starts then waits for the agent.
- **`https` and `grpc` ports in a cluster are not judged.** An Ingress leads to them directly, as today, and `protection status` lists them. An `http` port is listed there too until its route object has moved.
- **`telo-inspector`** is a small Go program around the pinned Coraza engine and the OWASP Core Rule Set, both Apache-2.0. Only `telo-router` can reach it, and it has memory and CPU limits of its own.
- **The control plane protects itself**, in its own process and alike in every scenario. It has a fair, paced queue for sign-ins, and no rule set and no bans, so that neither a false alarm nor a broken inspector can lock operators and agents out.
- **Sessions and shares are not judged.** They carry code and secrets by design, behind their own credentials. The connection limits and outbound rules cover them.

| Scenario | What runs | Opt out |
|---|---|---|
| Control plane's machine, and more machines with Docker | `telo-router` and `telo-inspector` as containers | `protection.enabled: false` |
| Machines with systemd | The same as two units, no Docker | `protection.enabled: false` |
| Behind your proxy, or a CDN | The same, by the client's address once the proxy is named. Connection limits are the proxy's | `protection.enabled: false` |
| Kubernetes | `telo-router` pods with the inspector beside them. Connection limits are the controller's | `protection.enabled: false` in the values |
| This computer | Nothing: loopback only | not needed |

**With protection off** the inspector does not run and nothing is judged or limited. On a machine the edge leads to the application directly and holds its requests, as before this release, and `telo-router` carries sessions and shares alone; switching loads the edge once. In a cluster the routes stay as they are and `telo-router` passes everything on.

**How a route object moves in a cluster**, once, at the first upgrade. The new one is made beside the old one. The old one goes only once the new one is programmed where the old one is, at one of its addresses or on its Gateway, and, where an issuer makes the certificate, its Secret holds one that covers each host and has not ended. So no host loses its route or its certificate, however long an issuer takes. ingress-nginx refuses a second Ingress of a host unless it carries `nginx.ingress.kubernetes.io/canary: "false"`, as the control plane's do. A move that is not complete after two minutes leaves the old object answering and holds back no other. The log names the host and why and, where the controller takes no second object, the `kubectl delete` that completes the move; the agent does not make the deleted object again. Until it has moved, `protection status` lists the port under `unprotectedPorts`. Moves begin only under a chart of this release, which admits the annotation.

**The upgrade.** The agent speaks only to routers of its own generation. On a machine the successor takes over the listener and the table; a route of generation 1 is a route of generation 2 that is not judged. In a cluster, pods of the earlier build keep their last table until the rollout removes them. Until every ready pod has applied a route it is `pending`, so a session started in that time waits, and an application's route object begins to move only then.

### What is stopped

"Network" is one IPv4 address or one IPv6 /64.

| Class | By default |
|---|---|
| `scanners` | Each attack probe and each known attack tool is refused. 5 different probes in 10 minutes* ban the network from every application of the machine for 10 minutes, doubling to 24 hours. 8 banned addresses in one /24 ban the /24 |
| `exploits` | SQL injection, XSS, remote code execution, traversal and SSRF in the URL, headers and file names are refused by the Core Rule Set at paranoia level 1; known exploits are refused by exact patterns of our own, in bodies too |
| `bodyExploits` | Only detected. What the Core Rule Set finds in a form, JSON, XML or GraphQL body is an incident and passes: rich text and pasted code or SQL look the same as an attack there. Set `block` for an application that takes neither |
| `passwordGuessing` | A `400`, `401`, `403` or `422` to a request with a password field is a failure. A network has 20 per application, one back every 30 s*; with none left its sign-ins there are answered `429` |
| `floods` | 1,000 requests of one application may wait for an answer to begin, and 1,000 more wait up to 10 s*, served by network in turn. A held request is one that waits for an answer; while the application accepts nothing, the 10 seconds do not run. The network with the most waiting is refused first, so a busy office is untouched while there is room. One network holds at most 1,000* requests, streams and WebSockets at once over all applications, and the last quarter of the router's 16,384* is kept for applications that hold few. On machines a network also has at most 2,000 open and 200 new connections a second* at the packet filter, and the edge waits less for headers |
| `outboundAbuse` | See below |

**What spans applications is set for the machine alone.** Bans and the limits of a network hold over every application, so `scanners` and `floods` have no mode per application.

**What is inspected:** the URL, headers, and bodies that are forms, JSON, XML, GraphQL or multipart fields and file names. The first 64 KiB* get every rule and the rest of such a body the exact patterns as it streams; its last piece is held until the verdict of the classes that block. File contents, binary bodies, gRPC messages and WebSocket frames stream uninspected.

**Encoded bodies.** A body with `Content-Encoding: gzip` or `deflate` is decoded for inspection, within the same bounds, and passed on as it came. One that decodes past 1 MiB* and to more than 100 times its size is refused `request_blocked`. A structured body in any other encoding, or in several, is refused `415 encoding_unsupported` with `Accept-Encoding: gzip, deflate`. Both pass only where neither `exploits` nor `bodyExploits` is `block`.

**No header exempts a request or lifts a ban.** `X-Forwarded-For`, `Via` and `CDN-Loop` change nothing unless the sender is in `trustedProxies`; `protection status` names a sender that looks like an unnamed proxy. A probe that another site's page made a browser send (`Sec-Fetch-Site: cross-site` or `same-site`) is refused and does not count toward a ban, so a page cannot have its visitors banned. A scanner that writes that header is refused at each probe and not banned.

**An address that stands for many is not counted as one.** Private addresses (RFC 1918, `100.64.0.0/10`, `fc00::/7`, link-local and loopback) are not banned and have no limit of their own, since in many clusters one is a node standing for everybody; they still share the queue of a full application, and each attack is still refused. The packet filter's limits leave out `trustedProxies` and forwarding machines too. In a cluster the client is the last entry of `X-Forwarded-For`, or the one before it where that is a trusted proxy or a forwarding machine. Pods of applications and sessions cannot reach the router to forge one; other workloads of the cluster, which are the operator's own, can. On Gateway API `gateway.dataPlaneNamespaces` closes that; on Ingress nothing of ours does, and `docs/kubernetes.md` says so.

**The inspector cannot be used against everybody.** It serves networks in turn, and when its line of 256* is full the network with the most waiting is answered `429`. While it is down a request waits up to 5 s for it and is then refused `503 inspection_unavailable`; it passes uninspected only where neither `exploits` nor `bodyExploits` is `block`.

**The control plane** hashes two passwords at a time, by network in turn. A sign-in waits up to 10 seconds* for a place and is then answered `overloaded`, as today. After 10 failures from one network within 10 minutes* its sign-ins get a place every 2 seconds*. While more than about five of them wait at once, the rest are answered `overloaded`, people who share the attacker's address among them; every other network signs in as before. A private address is not slowed. Each replica counts for itself, in memory. The wait per account stays as it is, and the page still runs no script. A common password of 12 characters or more, the least a password has, is refused when it is set.

**Whose network a sign-in counts for.** On a machine the edge tells the control plane the one client address it determined, as it tells applications, so a CDN in `proxy.trustedProxies` is named once. In a cluster nothing has to be set. Where a private address connects that is not in the chart's `trustedProxies`, the client is the last entry of `X-Forwarded-For`, or the one before it where that is a trusted proxy. The chart adds `agent.routing.trustedProxies` to the control plane's list. This decides a sign-in's turn and nothing else: the audit log believes `trustedProxies` alone, as today. Pods of applications and sessions cannot reach the control plane to forge an entry. Where the cluster hides clients' addresses, all sign-ins share one turn and are not slowed; `docs/kubernetes.md` names `externalTrafficPolicy: Local` on the controller's Service.

**In a cluster each pod counts alone**, so a limit is looser by at most the number of pods, and more pods make it looser. `protection status`, `incidents` and `unban` ask all of them.

**Failure and updates.** A `telo-router` that ends is started again within about a second, while the edge holds new requests; open WebSockets are lost. An updated one takes new requests at once, and the one before keeps its streams for up to 24 hours on a machine and 5 minutes* in a cluster. Bans are not kept over a restart.

**`telo-router` and `telo-inspector` are one build.** When either changes, both are replaced, so the two never speak to one of another release. The new inspector answers before the new router starts, and the new router takes the listener over as today. The router before asks its own inspector for what it still has in hand. One minute after the new pair accepts, the old inspector takes nothing new and ends with the last body it is reading; streams past inspection need none. Where the new pair does not come up, the one before goes on. In a cluster both are in one pod, and the pod is replaced. The inspector's executable is reproducible and carries no version or time, as the router's does.

**Privacy.** Nothing leaves the machine and ordinary requests are not recorded. An incident holds time, address, environment, path without query and rule id, never the matched text. The same network, application and rule within 10 minutes is one incident with a count. Each is one line of the program's log, and the last 5,000* are kept in memory for the command, until the program is replaced.

**These settings are the machine's and do not move with an application.** Before `telo deploy targets drain eu-1 --to eu-2`, its entries of `protection.environments` are copied to eu-2's file. They are accepted there before the application is, and `protection status` lists them as unknown environments until it arrives; afterwards eu-1 lists them, to be removed. Where the copy was forgotten the application is judged by the defaults, and each refusal names its rule and incident.

### Outbound abuse

The agent limits by where an application or an editor session connects and whether anybody answered; what is sent inside HTTPS cannot be seen.

| Abuse | On machines |
|---|---|
| Mail sent straight to mail servers, port 25 | Refused. Ports 587 and 465 are open |
| Scanning and flooding | Packets to public addresses on connections nobody has answered yet: at most 200 a second in total, with a burst of 1,000*, per application or session. What is over is dropped, so a TCP connection waits a second and tries again. DNS and private networks are left out, so metrics and logs sent one way to a collector of yours are not limited |

Nothing is cut off. An application or session held back is an incident, once in 10 minutes. `outboundAbuse: disabled` lifts both rows.

**A crawler is at most slowed.** Connections that are answered count once each, and 200 new ones a second is far above a crawler that keeps a delay per site, as Telo's `crawl` module does.

**In a cluster only port 25 is held**, by NetworkPolicies. It needs a network plugin that honours port ranges: the agent's network check tries one, and where it fails egress stays as today and `protection status` says that port 25 is not held. Scans and floods an application sends are not stopped there; `docs/kubernetes.md` says so and points to the network plugin's own tools. On this computer applications run as the user, and nothing is limited.

### Evidence that it is secure

The rule engine and its rules are established; what `telo-router` newly does and the inspector are not, and `telo-router` sees every request decrypted. So neither is trusted on our word.

- **An independent penetration test** of both, by a firm that wrote none of it: getting past the rules and bans, attacking both programs, and reaching the machine or another application from them. It is passed once no critical or high finding is open and the firm has tested the fixes. Its summary is published. It decides what we may claim and not whether exploits are blocked: until it is passed, the documentation says that neither has been tested independently. It is repeated before a change of the engine or of how the two programs speak.
- **The Core Rule Set's own test suite runs on every pull request that reaches the inspector and on every release.** Each release publishes its results, failures included, with `bodyExploits: block`. A test that fails and did not before holds the release.
- **Continuous fuzzing** of `telo-router`'s request handling, the protocol between the two on both sides, and the inspector's body readers: briefly on each pull request that reaches them, for hours every night. Every input that broke something is kept as a test.
- **A test for false alarms.** Ordinary traffic is replayed on every pull request that reaches the inspector and on every release: sign-ins, rich text, code and SQL pasted into forms, cookies, JSON APIs, GraphQL and uploads. SQL, HTML or code typed into an address, such as a search for a query, is not ordinary traffic here and is the documented reason for `excludedRules`. An ordinary request that is refused holds the release. Each false alarm reported later joins it.
- **A way to report a flaw, with times.** `SECURITY.md` names both programs and promises an acknowledgement within 3 working days, and a release within 7 days for a critical flaw of ours or an upstream fix of one in Coraza, the Core Rule Set or Caddy.

**The inspector can do little if it is taken over.** It has no secret, no writable directory and no capability, and runs as a user of its own. It answers on one local socket, which only the router's user can open. On a machine it has no network. In a cluster a container cannot be cut off from its pod's network, so what it could reach if taken over is what `telo-router`'s NetworkPolicy allows; the control token and the route table are not given to it.

**It can be switched off at once.** `exploits: disabled` in `config.yaml` takes effect within seconds, for the machine or for one environment, cuts no connection and needs neither the control plane nor a restart. In a cluster it is a `helm upgrade`, which restarts the agent alone.

**What we claim:** additional protection for applications that keep their own sign-in, input checks and updates. No page calls it certified or says that it makes an application secure. Who needs a certified product puts one in front with `--behind-proxy`. The allowlist depends on neither program.

### Order of delivery

Each step ships alone and is complete for what it covers.

1. The allowlist, with the configuration file on every Docker machine and its changes taken while running.
2. The control plane's sign-in queue, its rule for the client's network in a cluster, and its refusal of common passwords. What it is told of trusted proxies ships with each setting, in steps 4 and 6.
3. Connection limits, and outbound abuse on machines.
4. `telo-router` in front of applications on machines: scanners, floods, `proxy.trustedProxies`. Its total of connections, 4,096 today, and its memory limit are raised here, by measurement.
5. The inspector on machines: exploits and password guessing.
6. Clusters.
7. The independent test, its findings fixed and its summary published.

Fuzzing ships with the program it covers, in steps 4 and 5.

**Step 5 begins with a measurement.** On a machine of 2 vCPUs the inspector must take 200 requests a second with 10 KiB JSON bodies, adding at most 20 ms at the 95th percentile, and beside them 10 a second whose body is as large as the fully inspected part, adding at most 100 ms*; stay within 256 MiB; and pass the Core Rule Set's own test suite and the test for false alarms. Otherwise the step does not ship.

**Obligations:** READMEs of the agent, router, control plane and inspector, the client's address in the control plane's among them; `docs/self-hosting.md`, `docs/machines.md`, `docs/kubernetes.md`, `docs/scale-to-zero.md` (holding, and the controller's keep-alive) and `docs/environment-variables.md`; the three package guides, the control plane's rule on counting typed passwords among them; `config-schema.json` and both charts' value schemas; router vectors of generation 2; in the agent's chart, the `<release>-confinement` policy admits `nginx.ingress.kubernetes.io/canary` with the value `"false"` alone, and a NetworkPolicy in `<prefix>-edge` admits cert-manager's HTTP-01 solver pods, without which `certificates.http01Issuer` issues nothing there; licence notices of Coraza and the Core Rule Set; scans, updates and a licence copy for `apps/inspector`; `SECURITY.md`; a nightly fuzzing workflow; the rule set's results among a release's files; fragments on `apps/agent` and `apps/control-plane`.

### What remains

- `https` and `grpc` ports in a cluster, which nothing here judges: the application, or the ingress controller's own rules.
- Traffic that fills the machine's network link, and a flood from very many networks that each ask a little: the provider or a CDN.
- Signing in from an address somebody else is attacking from at that moment: try again, or an identity provider, whose sign-ins hash no password.
- A correct stolen password: an identity provider with a second factor.
- Password guessing against an application that answers a wrong one with `200` or a redirect, or spread over many networks: Telo's `rate-limit` module in the application.
- What an application sends over connections that are answered: the provider.
- Scans an application makes of the operator's own private networks: that network's firewall.
- SQL injection or XSS sent in a body while `bodyExploits` is `detect`: `bodyExploits: block` for that application, and the application's own input checks.
- Flaws in an application's own logic, and exploits nobody knows yet.

## Decisions

- **The allowlist covers a machine, not one application.** Applications share port 443 and name themselves only after connecting, so an allowlist per application could only drop a connection already accepted. A customer who needs one of their own gets a machine of their own.
- **A silent drop, not `403` or a reset.** Either answer confirms that something listens.
- **The list is explicit; neither agents nor forwarding machines are admitted by themselves.** An address learned from a machine can change or be shared, and would quietly widen a list the operator believes is exact.
- **No opening of port 80 for certificates.** Opening it for the length of a challenge would show the machine to everybody at every renewal.
- **The route is refused, not the configuration, where a certificate needs a visit.** Hosts arrive while the agent runs. A DNS provider is not assumed to cover every host either: a customer's zone is rarely in the operator's account, and it would fail only at issuance. A certificate in hand is served to its end: closing the machine must not take it from those on the list.
- **Our own router with a ready-made rule engine, not CrowdSec.** CrowdSec still needs something on the path to enforce it, asks for about 100 MB of memory and 1 GB of disk, and sends attackers' addresses out by default.
- **Coraza in Go, not `coraza-rs`.** The Rust engine is at v0.0.3 with no published results against the rule set. The user decided to keep Go.
- **The inspector is a process of its own, not a Caddy module.** A custom Caddy would be ours to patch, and the rules' memory and CPU would be shared with the process that ends TLS for every application.
- **One pushed table, not settings in the edge's configuration or a header per request.** Settings there would reload the edge at every change, which ends connections, and a router that dials what a header names can be told where to dial. Asking the router for a verdict alone would show it neither bodies nor answers.
- **Cluster route objects move to the edge namespace.** One Service per application filled with router addresses would be rewritten for every application at each change of a pod, and a router per namespace costs with every application. A Service in the application's namespace that leads to the router's Service is not possible either: Kubernetes forbids a Service's address as an endpoint.
- **`https` and `grpc` ports in a cluster keep their direct route.** `telo-router` would need TLS and HTTP/2 towards applications, which its transport does not have, and refusing the ports would break applications that work.
- **A router pod starts from a file, a machine's router does not.** In a cluster applications run without the agent, and waiting for it would leave them all unanswered; on a machine nothing runs before the agent does.
- **Router and inspector are one build.** Replacing the inspector alone would need a version between the two and a second way to replace, for machines only.
- **A fixed number of router pods, not autoscaling.** Every scale-down would end WebSockets, and it would need a metrics server.
- **The router keeps no connection to an application**, though ingress controllers do: an open connection counts as use and would keep an application from scaling to zero.
- **No report of machines missing from the allowlist.** Nothing keeps an agent's address, and the mistake shows at once as a machine that is not connected.
- **Pods share no counts.** A shared store would be on every request's path, and the gain is a factor of the pods.
- **No browser challenge.** It needs a page, a signed cookie and browser detection, and keeps out people without JavaScript, for a flood that a CDN stops better.
- **An unreachable inspector refuses.** Letting requests pass would hand a way through to whoever can crash it.
- **Exploits are blocked from the first day, before the independent test; in bodies only by exact patterns.** A generic rule there would refuse every rich-text editor, and excluding those rules everywhere would leave a class that promises more than it stops. Elsewhere an inspector that only detects reads the same hostile input and lets the attacks it recognises through. No application runs on Telo yet, so there is nothing to phase in.
- **Outbound traffic is limited, not judged.** Cutting an application off needs thresholds that some honest application meets; counting destinations would block every crawler. A limit per destination would catch honest clients of one API and add nothing to the total.
- **HTTPS an application sends is not opened.** Reading it would need an authority of ours in every application and would break those that pin certificates.
- **Clusters do not count outbound connections.** Nothing an unprivileged pod can read shows short connections or UDP, a source in one network plugin serves only its users, and a privileged program on every node is more than this is worth.
- **The allowlist has no install flag.** It nearly always needs a certificate entry in the same file, and the file can be written before the install.
- **On a machine, protection off takes the router off the path.** An application that breaks behind it needs a way out that does not run through it, and the edge needs only another upstream. In a cluster it would move every route object between namespaces at each switch, so there the router stays.
- **Nothing is reserved for Telo's own programs.** Their limits are ceilings, and taking them off would refuse deployments that fit a small machine today.
- **The file is the one place of settings, with no command that changes them.** A second store of modes would need its own precedence and backup, and an edit already takes effect in seconds.
- **Exceptions are by environment id, not host.** An application has several hosts, and an exception on one would leave the others.
- **Typed passwords are now counted per network.** The control plane's guide forbids it, to keep anybody from locking out those who share an address. The consequence here is a slower turn in the queue, and `overloaded` while an attack from that address lasts; nobody is locked out once it ends, and no other network is affected. A failed 256-bit secret is still never counted. A computation in the browser would need a script, lock out those without one and hardly slow an attacker.
- **Operators set exceptions per application, deployers do not, and in the machine's file.** A deployer's setting is a member of the deploy protocol, which is Telo's and would be planned there. Keeping them at the control plane would make what must work without it depend on it.

## Complete example after the change

### A machine closed to all but one customer

The list, the certificate entry and the file with the DNS token are written before the install, so the machine is closed from its first second:

```yaml
# /etc/telo-agent/config.yaml
allowedAddresses: [203.0.113.0/24, "2001:db8:12::/48", 198.51.100.20]
proxy:
  certificates:
    - hosts: ["apps.example.com", "*.apps.example.com"]
      dns: { provider: cloudflare, environment: { CF_DNS_API_TOKEN_FILE: /etc/telo-agent/cloudflare } }
```

```console
$ curl -fsSL https://telo.sh/control-plane.sh | sudo sh -s -- apps.example.com
Only the addresses in allowedAddresses can connect to this machine. Every other machine enrolled here must be on the list; `telo deploy targets list` shows them.
```

From the office `https://shop.apps.example.com` answers as before. From anywhere else:

```console
$ curl -m 10 https://shop.apps.example.com
curl: (28) Connection timed out after 10001 milliseconds
```

Without the certificate entry the install changes nothing:

```console
$ curl -fsSL https://telo.sh/control-plane.sh | sudo sh -s -- apps.example.com
control-plane.sh: with allowedAddresses Let's Encrypt cannot reach this machine. Add to /etc/telo-agent/config.yaml an entry of proxy.certificates for apps.example.com and *.apps.example.com with `dns` or `files`
Nothing was changed.
```

Beside a proxy of your own the list is refused:

```console
/etc/telo-agent/config.yaml: /allowedAddresses is refused beside /proxy/behind: visitors connect to your proxy, so limit them there
```

On a machine that runs already the list is added, changed or removed in the same file and taken within seconds. Without the member every address can connect.

An entry that does not read refuses the start, and while running leaves the list before in force:

```console
/etc/telo-agent/config.yaml: /allowedAddresses/1 is no address or CIDR: 203.0.113.0/240
```

A custom domain connected to this machine without a certificate entry of its own, and with no certificate in hand:

```console
$ telo deploy shop
error  Let's Encrypt cannot reach this machine, which admits listed addresses only. Add to its /etc/telo-agent/config.yaml an entry of proxy.certificates for shop.example.org with `dns` or `files`.  routing_unavailable
```

A certificate file the agent's container does not see:

```console
$ sudo docker logs --tail 1 telo-agent
/etc/telo-agent/config.yaml: /proxy/certificates/0/files/certificate names /etc/ssl/corp.pem, which cannot be read: the agent sees only files under /etc/telo-agent; move it there. The certificate read last stays in use.
```

A Docker machine whose agent was installed without a `config.yaml` does not see one written later, and says so:

```console
$ sudo docker exec telo-agent /telo-agent protection status
protection  on
  scanners          block
  exploits          block     inspector running
  bodyExploits      detect
  passwordGuessing  block
  floods            block
  outboundAbuse     block
allowed addresses: none, every address can connect
configuration error: This container does not see /etc/telo-agent, so config.yaml is not read. Run docker.sh again.
$ curl -fsSL https://apps.example.com/agent/docker.sh | sudo sh
$ sudo docker exec telo-agent /telo-agent protection status | grep "allowed addresses"
allowed addresses: 3 entries
```

The installer given a proxy that the file names too:

```console
$ curl -fsSL https://apps.example.com/agent/docker.sh | sudo sh -s -- --behind-proxy=10.0.0.5:8080 --trusted-proxies 10.0.0.4
docker.sh: /etc/telo-agent/config.yaml sets proxy.behind, and so does --behind-proxy: keep one
Nothing was changed.
```

### Settings of protection

Nothing is written for the defaults. Here a partner is never banned, one application has a rule excluded, and another, which takes neither rich text nor code, has the rule set block in bodies too:

```yaml
# /etc/telo-agent/config.yaml
protection:
  neverBan: [198.51.100.0/24]
  environments:
    env_5rT9yUe2Wq7Hs4Kd8Mf3Gj: { excludedRules: [941100], passwordGuessing: detect }
    env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty: { bodyExploits: block }
```

Every class with its default, and the whole turned off:

```yaml
protection: { enabled: true, scanners: block, exploits: block, bodyExploits: detect, passwordGuessing: block, floods: block, outboundAbuse: block }
```

```yaml
protection: { enabled: false }
```

Before `telo deploy targets drain eu-1 --to eu-2` the entries of the applications that move are written on eu-2, which lists them until they arrive:

```console
$ sudo telo-agent protection status | grep unknown
unknown environments in config.yaml: env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty
```

After an edit that does not read, the list and the modes before it stay in force:

```console
$ sudo telo-agent protection status | grep error
configuration error: /etc/telo-agent/config.yaml: /allowedAddresses/1 is no address or CIDR: 203.0.113.0/240
```

A mode that is none, and a class that has no mode per application:

```console
/etc/telo-agent/config.yaml: /protection/exploits is none of block, detect, disabled: warn
/etc/telo-agent/config.yaml: /protection/environments/env_5rT9yUe2Wq7Hs4Kd8Mf3Gj/scanners is not a member
```

In a cluster the same members are values:

```yaml
# values.yaml of telo-agent; below `agent:` for telo-control-plane
protection:
  exploits: detect
  environments:
    env_5rT9yUe2Wq7Hs4Kd8Mf3Gj: { excludedRules: [941100] }
routing: { mode: auto, trustedProxies: [192.0.2.0/24] }   # a CDN in front of the cluster
router: { replicas: 3 }
```

### Trusted proxies

Behind a proxy of your own nothing changes:

```yaml
proxy: { behind: { listen: "10.0.0.5:8080", trustedProxies: [10.0.0.4] } }
```

A CDN that connects to 443 itself, which could not be named before:

```yaml
proxy: { trustedProxies: [192.0.2.0/24, "2001:db8:cd::/48"] }
```

Both at once:

```console
/etc/telo-agent/config.yaml: /proxy/trustedProxies is refused beside /proxy/behind: only your proxy connects here, so name it in /proxy/behind/trustedProxies
```

### What a refused visitor sees

```console
$ curl -i "https://shop.apps.example.com/search?q=1'%20OR%20'1'='1"
HTTP/2 403
content-type: application/problem+json

{"type":"about:blank","title":"Forbidden","status":403,"code":"request_blocked","detail":"This request looks like an attack and was refused. If it is not, tell the site's operator the incident inc_7hq2xs9km4tz0c8wf3vbn5rj1e.","incidentId":"inc_7hq2xs9km4tz0c8wf3vbn5rj1e"}
```

```console
$ curl -i https://shop.apps.example.com/
HTTP/2 403
content-type: application/problem+json
retry-after: 540

{"type":"about:blank","title":"Forbidden","status":403,"code":"address_banned","detail":"Your network is banned until 2027-03-02T10:24:00Z for attack probes. The site's operator can lift it: incident inc_3vb8nk5rw1qy6dt2hj9xg4mz7p.","incidentId":"inc_3vb8nk5rw1qy6dt2hj9xg4mz7p"}
```

```console
$ curl -i -d 'email=ann@example.com&password=guess21' https://shop.apps.example.com/login
HTTP/2 429
content-type: application/problem+json
retry-after: 30

{"type":"about:blank","title":"Too Many Requests","status":429,"code":"rate_limited","detail":"Too many failed sign-ins from your network. Try again in 30 seconds."}
```

```console
$ curl -i https://shop.apps.example.com/
HTTP/2 503
content-type: application/problem+json
retry-after: 5

{"type":"about:blank","title":"Service Unavailable","status":503,"code":"inspection_unavailable","detail":"Requests cannot be checked at the moment. Try again shortly."}
```

A JSON body in an encoding that is not decoded:

```console
$ curl -i -H 'content-type: application/json' -H 'content-encoding: br' --data-binary @order.json.br https://shop.apps.example.com/orders
HTTP/2 415
content-type: application/problem+json
accept-encoding: gzip, deflate

{"type":"about:blank","title":"Unsupported Media Type","status":415,"code":"encoding_unsupported","detail":"A request body here may be encoded with gzip or deflate only. Send it unencoded."}
```

A full application:

```console
$ curl -i https://shop.apps.example.com/
HTTP/2 503
content-type: application/problem+json
retry-after: 10

{"type":"about:blank","title":"Service Unavailable","status":503,"code":"overloaded","detail":"This application has no room for the request at the moment. Try again shortly."}
```

A common password, where a person sets theirs on the page their set-password link opens:

> This password is among the most common ones and would be guessed. Choose another.

### What the agent tells the router

Before, a route is a host and an upstream, and the router knows nothing else:

```json
{"type":"table","revision":41,"routes":[{"host":"s-1a2b.apps.example.com","upstream":"10.0.3.4:7700"}]}
```

After, on a machine with a session, an application with a host and a setting of its own, one told apart by its port, and one with a family of hosts:

```json
{"type":"table","revision":41,"modes":{"bodyExploits":"block"},"neverBan":["198.51.100.0/24"],"trustedProxies":["192.0.2.0/24"],"routes":[{"host":"s-1a2b.apps.example.com","upstream":"10.0.3.4:7700"},{"host":"shop.apps.example.com","upstream":"10.214.3.254:20001","environmentId":"env_5rT9yUe2Wq7Hs4Kd8Mf3Gj","holdSeconds":30,"modes":{"passwordGuessing":"detect"},"excludedRules":[941100],"forwardedFrom":["198.51.100.20"]},{"port":31000,"upstream":"10.214.5.254:20001","environmentId":"env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty","holdSeconds":30},{"host":"*.tenants.apps.example.com","upstream":"10.214.6.254:20001","environmentId":"env_2Hc6Tn9Yb4Xk7Qs3Wd5Lr8M","holdSeconds":30}]}
```

```json
{"type":"applied","revision":41}
```

A change names a route by its host or its port:

```json
{"type":"change","revision":42,"set":[],"remove":["s-1a2b.apps.example.com",31000]}
```

A route with neither, or with both:

```json
{"type":"refused","revision":43,"code":"invalid","message":"a route has either a host or a port","pointer":"/routes/0"}
```

The three commands ask over the same connection, each message answered in its turn:

```json
{"type":"status"}
{"type":"status","inspector":"running","bans":[{"address":"203.0.113.9","until":"2027-03-02T10:24:00Z","incidentId":"inc_3vb8nk5rw1qy6dt2hj9xg4mz7p"}],"suspectedProxies":["192.0.2.14"]}
{"type":"incidents"}
{"type":"incidents","incidents":[{"id":"inc_7hq2xs9km4tz0c8wf3vbn5rj1e","at":"2027-03-02T10:12:31Z","action":"blocked","class":"exploits","message":"SQL injection","address":"203.0.113.50","environmentId":"env_5rT9yUe2Wq7Hs4Kd8Mf3Gj","method":"GET","path":"/search","ruleId":942100,"count":1}]}
{"type":"unban","address":"203.0.113.9"}
{"type":"unban","address":"203.0.113.9","unbanned":true}
```

What the edge hands on for the application at the machine's port 31000:

```http
GET /search?q=shoes HTTP/1.1
Host: 203.0.113.80:31000
X-Forwarded-For: 203.0.113.50
X-Forwarded-Port: 31000
```

### What changes in a cluster

An application's route object before, in its own namespace:

```console
NAMESPACE               HOST                   SERVICE
telo-app-shop-7hd2kp4x  shop.apps.example.com  app
```

After, beside those of sessions, leading to Service `router`:

```console
NAMESPACE  HOST                   SERVICE
telo-edge  shop.apps.example.com  router
```

Where the controller takes no second object for a host, the old one goes on answering and the agent's log says how to complete the move:

```console
$ kubectl logs -n telo-agent deploy/telo-agent --tail 1
shop.apps.example.com is still routed past protection: the ingress controller took no second Ingress for it. To complete the move, run: kubectl delete ingress app -n telo-app-shop-7hd2kp4x
```

A router pod runs `telo-router --listen :8080 --control :8081 --table /table/table.json --inspector /inspector/inspector.sock`, and beside it `telo-inspector --listen /inspector/inspector.sock`. The table file is the Secret `router-table`, which holds one message of the control protocol with the applications' routes:

```json
{"type":"table","revision":41,"modes":{"exploits":"detect"},"trustedProxies":["192.0.2.0/24"],"routes":[{"host":"shop.apps.example.com","upstream":"10.96.14.20:8080","environmentId":"env_5rT9yUe2Wq7Hs4Kd8Mf3Gj","holdSeconds":30,"excludedRules":[941100]}]}
```

### What the operator sees

With Docker each command goes after `docker exec telo-agent /telo-agent`, in a cluster after `kubectl exec`.

```console
$ sudo telo-agent protection status
protection  on
  scanners          block
  exploits          block     inspector running
  bodyExploits      detect
  passwordGuessing  block
  floods            block
  outboundAbuse     block
allowed addresses: 3 entries
certificates that cannot be renewed: shop.example.org until 2027-04-11T08:00:00Z, add it to proxy.certificates with `dns` or `files`
banned
  203.0.113.9        until 2027-03-02T10:24:00Z  inc_3vb8nk5rw1qy6dt2hj9xg4mz7p
  2001:db8:5:1::/64  until 2027-03-02T10:40:00Z  inc_5mn1rt8yb3cz7gk4fp2wd9hs6x
unknown environments in config.yaml: env_5rT9yUe2Wq7Hs4Kd8Mf3Gk
looks like a proxy, not in proxy.trustedProxies: 192.0.2.14

$ sudo telo-agent protection incidents
inc_7hq2xs9km4tz0c8wf3vbn5rj1e  2027-03-02T10:12:31Z  blocked  exploits  203.0.113.50  env_5rT9yUe2Wq7Hs4Kd8Mf3Gj  GET /search  rule 942100
  to exclude it here: protection: { environments: { env_5rT9yUe2Wq7Hs4Kd8Mf3Gj: { excludedRules: [941100, 942100] } } }
inc_9zc6jd2fp8gt4wk1sr7xn3qv5h  2027-03-02T10:31:00Z  limited  outboundAbuse  env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty  connections nobody answered, 3 times
inc_2wd7kq9ms4xb1vn6zt8gj3hr5c  2027-03-02T10:33:00Z  limited  outboundAbuse  ses_4Jm8Xc2Vb6Nq9Lw3Rt7Yp5  mail to port 25
inc_8fp3zn6vt1hk5rb9jc2xq7mw4d  2027-03-02T10:35:12Z  detected  bodyExploits  203.0.113.51  env_5rT9yUe2Wq7Hs4Kd8Mf3Gj  POST /articles  rule 941160

$ sudo telo-agent protection status --json
{"enabled":true,"modes":{"scanners":"block","exploits":"block","bodyExploits":"detect","passwordGuessing":"block","floods":"block","outboundAbuse":"block"},"inspector":"running","allowedAddresses":["203.0.113.0/24","2001:db8:12::/48","198.51.100.20"],"unrenewableCertificates":[{"host":"shop.example.org","until":"2027-04-11T08:00:00Z"}],"bans":[{"address":"203.0.113.9","until":"2027-03-02T10:24:00Z","incidentId":"inc_3vb8nk5rw1qy6dt2hj9xg4mz7p"},{"address":"2001:db8:5:1::/64","until":"2027-03-02T10:40:00Z","incidentId":"inc_5mn1rt8yb3cz7gk4fp2wd9hs6x"}],"unknownEnvironments":["env_5rT9yUe2Wq7Hs4Kd8Mf3Gk"],"suspectedProxies":["192.0.2.14"],"unprotectedPorts":[],"configurationError":null,"clientAddressesVisible":true,"port25Refused":true}

$ sudo telo-agent protection incidents --json
{"incidents":[{"id":"inc_7hq2xs9km4tz0c8wf3vbn5rj1e","at":"2027-03-02T10:12:31Z","action":"blocked","class":"exploits","message":"SQL injection","address":"203.0.113.50","environmentId":"env_5rT9yUe2Wq7Hs4Kd8Mf3Gj","sessionId":null,"method":"GET","path":"/search","ruleId":942100,"count":1},{"id":"inc_9zc6jd2fp8gt4wk1sr7xn3qv5h","at":"2027-03-02T10:31:00Z","action":"limited","class":"outboundAbuse","message":"connections nobody answered","address":null,"environmentId":"env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty","sessionId":null,"method":null,"path":null,"ruleId":null,"count":3},{"id":"inc_2wd7kq9ms4xb1vn6zt8gj3hr5c","at":"2027-03-02T10:33:00Z","action":"limited","class":"outboundAbuse","message":"mail to port 25","address":null,"environmentId":null,"sessionId":"ses_4Jm8Xc2Vb6Nq9Lw3Rt7Yp5","method":null,"path":null,"ruleId":null,"count":1},{"id":"inc_8fp3zn6vt1hk5rb9jc2xq7mw4d","at":"2027-03-02T10:35:12Z","action":"detected","class":"bodyExploits","message":"XSS","address":"203.0.113.51","environmentId":"env_5rT9yUe2Wq7Hs4Kd8Mf3Gj","sessionId":null,"method":"POST","path":"/articles","ruleId":941160,"count":1}]}

$ sudo telo-agent protection unban 203.0.113.9
203.0.113.9 is no longer banned

$ sudo telo-agent protection unban 2001:db8:5:1::/64
2001:db8:5:1::/64 is no longer banned

$ sudo telo-agent protection unban 203.0.113.10
telo-agent: 203.0.113.10 is not banned
```

In a cluster the status also says what is not covered there:

```console
$ kubectl exec -n telo-agent deploy/telo-agent -- /telo-agent protection status
protection  on
  scanners          block
  exploits          block     inspector running
  bodyExploits      detect
  passwordGuessing  block
  floods            block
  outboundAbuse     block     port 25: not held, the network plugin ignores port ranges
unprotected ports: env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty port api (grpc)
client addresses are not visible here: no network is banned or limited

$ kubectl exec -n telo-agent deploy/telo-agent -- /telo-agent protection status --json
{"enabled":true,"modes":{"scanners":"block","exploits":"block","bodyExploits":"detect","passwordGuessing":"block","floods":"block","outboundAbuse":"block"},"inspector":"running","allowedAddresses":[],"unrenewableCertificates":[],"bans":[],"unknownEnvironments":[],"suspectedProxies":[],"unprotectedPorts":[{"environmentId":"env_8Kd2Lm5Qx9Wc3Vb7Nz4Rty","port":"api","protocol":"grpc"}],"configurationError":null,"clientAddressesVisible":false,"port25Refused":false}
```

## Verify

- From an unlisted address, IPv4 and IPv6, a connection to 80, 443 and an application's machine port times out, on Docker and on systemd; from a listed one it is answered.
- Taking an address off the list in the file ends its open WebSocket within seconds. SSH, and a call from one application to another's public address, keep working.
- During a reboot, with the agent held back, an unlisted address is shown no certificate and no byte of an answer, and a listed one is shown the certificate, its request answered once the agent runs.
- On a Docker machine whose agent lacks `/etc/telo-agent`, with a file written, the status names the missing directory; after `docker.sh` is run again the list is in force, its applications running throughout.
- A certificate file the agent cannot see is named in its output, and the certificate before it stays in force.
- Each refusal of the examples is made with its text, and changes nothing. An edit that does not read while running leaves the list in force.
- With the allowlist in force a certificate is issued and renewed by DNS challenge, and a custom domain without an entry is `refused`.
- While an application moves from an open machine to a closed one, an unlisted visitor of the old address is not answered and a listed one is.
- Each class has a test attack that is stopped in every scenario its section covers, and passes with its mode `disabled`.
- One password tried on 100 accounts from one network takes over 2 minutes. 50 people of one office who sign in within five minutes, with 15 mistypes, all succeed. While one network floods sign-ins, another's is delayed by a few hashes at most.
- In a cluster installed with no `trustedProxies`, a spray from one address is slowed and another address signs in meanwhile, while the audit log names the routing layer as today. On a machine behind a named CDN, two visitors of one CDN node are two networks to the control plane.
- A flood from one network leaves another network's requests to the same application answered, and a flood of the inspector leaves other networks inspected and answered.
- On a machine a 2 GiB upload and a day-long WebSocket pass, the WebSocket over an update of `telo-router` too. A ban or its end cuts no connection.
- Killing the inspector refuses requests until it is back; killing `telo-router` is recovered from without a command; operators and agents reach the control plane through both.
- A forged `X-Forwarded-For`, `Via` or `CDN-Loop` passes no exploit, and a scanner sending one is still banned; with a forged `Sec-Fetch-Site` each probe is still refused. A page of another application under the same base domain gets nobody banned. A forged `X-Forwarded-Port` on a session's host reaches nothing unjudged.
- Changing a mode during a held request and beside an idle kept connection ends neither.
- An application that writes alone is deployed under load, and every request is answered. A route added meanwhile loads the edge and ends no request the router holds. With 2,000 requests held the router stays within its memory limit.
- A release that changes only the inspector, under constant load: no `503 inspection_unavailable`, an open WebSocket survives on a machine, and one inspector is left once the requests in hand have ended.
- A list added to a running machine with Let's Encrypt certificates and no entry: listed addresses are answered throughout, also after the agent restarts, and the status names each host. A new host without an entry is `refused`.
- In a pod the inspector listens on no TCP port and can read neither the control token nor the table.
- After a reboot of a machine whose agent starts within 30 seconds, requests to an application told apart by host and to one by port wait and are answered. A rollout of router pods never answers a live session's host `404`.
- A router of the release before, with an open WebSocket, hands over: the WebSocket survives and every session's host answers throughout.
- On a machine with `enabled: false` and `telo-router` stopped, applications answer. In a cluster with `enabled: false` they answer with no inspector running.
- On ingress-nginx with an issuer, and on Gateway API, a host asked every second while the cluster is upgraded is always answered under a valid certificate. With an issuer that does not answer, the old route goes on answering and the status lists the port.
- An application with a family of hosts is answered and judged at two of its names, on a machine and in a cluster. An exact host beside it leads to its own application, a name two labels deeper is answered `404`, and a session's host under the same base domain is unaffected.
- `?q=1' OR '1'='1` is refused. The same text in a form passes and is an incident; with `bodyExploits: block` it is refused.
- A known exploit in a gzip-encoded body is refused, a `br` body is answered `415`, and a small body that decodes to gigabytes is refused with the inspector inside its memory limit.
- From inside the inspector on a machine no address answers, no secret is readable and no file can be written.
- The false-alarm traffic passes whole with nothing configured, and a rule broken on purpose fails the pull request.
- On machines, 200 downloads at once from 200 sites finish.
- On machines a scan and a flood of unanswered connections to public addresses leave at the stated rate, and port 25 is refused; answered connections and neighbours are unaffected. 2,000 unanswered UDP packets a second to a private address all arrive. Neither driver lets one send from an address that is not its own.
- An entry for an environment that is not on the machine yet is accepted and listed, and is in force at its first request after the move.
- In a cluster, on Ingress and on Gateway API, every `http` port is answered through `telo-router`, also after all its pods restart with the agent held back; on Ingress `https` and `grpc` ports go on answering.
- Where a cluster hides clients' addresses, failed sign-ins of one visitor leave another's sign-in possible.
- Three addresses holding as many idle WebSockets as they can leave every other application answered.
- A busy application forwarded from another machine, or behind a named CDN, loses no connection to a limit.
- With a network plugin that ignores port ranges, applications keep their outbound connections and the status says that port 25 is not held.
