---
status: draft
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio-server, apps/studio, packages/agent-protocol]
refinement: in-progress
---

# Need offerings: hosts supply module-declared needs through published provisioners

## Problem

A deployed app declaring the postgres module's `DatabaseAccess` gets its `url` only from a person. Someone creates a database and a role by hand, builds the URL and runs `telo deploy needs set` for every environment. Until they do, the deployment fails `inputs_missing`. The control plane supplies only the kernel's own need types (`Telo.PublicUrl`, `Telo.DurableDirectory`, generated keys); every module-declared type is left to people.

Any module may declare a need type, so Telo cannot ship a supplier for each one. Whoever knows a product must be able to publish a provisioner for a need type — what makes a server, and a database on it per app — and an operator must be able to install it into a host, as a named offering, without an agent release. Telo's own provisioners take the same path.

The setups to support with Telo's own provisioners:

- **Kubernetes:** one cluster runs several control planes (several agent installs, kept apart by `deploy.telo.run/install`); each control plane has its own CloudNativePG `Cluster` providing a database for every app it runs.
- **Local Docker Compose:** the local control plane (`apps/control-plane/install/compose.yaml`, agent driver `docker`) gives its apps a Postgres database the same way, with nothing set up by hand.
- **This computer:** `telo-studio-server` (the control plane and the agent's host driver in one process, Linux, macOS and Windows, no containers) gives its apps a Postgres database the same way.

## Constraints

- provisioners live in this repo

## Surface

**Added**

- `needOfferings` — agent configuration key (`config.yaml`, `TELO_AGENT_CONFIG`, `config-schema.json`): a list of `{ name, source, variables?, secrets?, needs? }`; `name` unique per target, a lowercase DNS label of at most 24 characters; `source` names a provisioner, and `source`, `variables` and `needs` mean what they mean on an import's object form; a `secrets.<key>` value is `{ file: <absolute path> }` only; a `needs.<path>.<field>` value is a literal or `{ file: <absolute path> }`.
- `needOfferings` — `telo-agent` chart value of the same shape, except that wherever agent configuration takes `{ file }` — `secrets.<key>` and any `needs.<path>.<field>` — the chart takes `{ secretKeyRef: { name, key } }`, naming a key of a Secret in the release namespace, mounted read-only at `/etc/telo-agent/secrets/<name>/<key>` and rendered as `{ file }`; `values.schema.json` refuses `{ file }` and a literal at `secrets.<key>`.
- Agent state on a machine: `<state>/need-offerings/<name>/secret-seed` (the offering's seed), `<state>/need-offerings/<name>/volume` (its workload's durable directory) and `<state>/need-offerings/<name>/provisioner` (the provisioner's repository and need type, `{ repository, type }`, fixed at the offering's first run); kept by a teardown without `purge`, removed by one with it.
- Kubernetes namespace `<prefix>-offering-<name>`, labelled `deploy.telo.run/role: offering`, annotated `deploy.telo.run/provisioner` (`{ repository, type }`, fixed at the offering's first run) and enforcing Pod Security `restricted`, holding the NetworkPolicy `claimants` (ingress to every pod, from its own pods and this install's claim-holding app namespaces), the Secret `secret-seed` beside the values Secrets, the ServiceAccount, Role and RoleBinding `provisioner`, the Jobs `operation-<run>`, and, when the provisioner has a workload, the Service `workload`.
- Docker objects: network `telo-<machine>-offering-<name>`, containers `telo-<machine>-offering-<name>-workload` and `telo-<machine>-operation-<run>`.
- systemd units: `telo-offering-<name>.service` in `telo-offerings.slice`, writing to the journal namespace `telo-offering-<name>`; `telo-operation-<run>.service`; `telo-net@offering-<name>.service`.
- Agent protocol: facts `needOfferings` (`name`, `type`, `version`, `features`, `external`, `available` — whether it takes new claims —, `message`, `grants` — each `{ need, type, parameters }`); desired item kind `needClaim`; observed `needClaims` (`state`, `message`, sealed value sets `internal` / `external`); feature `needClaims`.
- Studio: the need editor's choice **Values** / **Offering** (each offering shown with its target, and "Default"), the environment panel's **Claims** section, and the **Need offerings** list on a target's page.
- Offering messages: `/needOfferings/<i>/<path>: <refusal>`; `/needOfferings/<i>/needs/<path>: this host does not supply <type>`; `/needOfferings/<i>/secrets/<key>/file: <path> cannot be read (<reason>)`, and the same at `/needOfferings/<i>/needs/<path>/<field>/file`; `/needOfferings/<i>/source: <source> cannot be fetched (<reason>)`; `/needOfferings/<i>/needs/<path>/<field>: is sensitive; give it as a file`; `/needOfferings/<i>/source: offering <name> is provisioned by <repository> for <type>; give this entry another name`; `offering <name> is not in needOfferings`; `offering <name> asks for cluster-scoped <resource>[.<group>]` (`nodes` for the core group); `provision reports version <v>, the offering states <w>`; `<operation> ended without an answer`; otherwise an operation's own `displayMessage`.

**Changed**

- Compose install — the agent configuration it writes gains `needOfferings: [{ name: postgres, source: oci://ghcr.io/telorun/postgres-provisioner@<v> }]`.
- `telo-studio-server` — its agent's default configuration gains `needOfferings: [{ name: postgres, source: oci://ghcr.io/telorun/postgres-provisioner@<v>, variables: { listenAddresses: localhost } }]`, and its release carries that provisioner's prepared closure without its native layers.
- Chart role `<release>-namespace` — gains `escalate` and `bind` on `roles`; `<release>-confinement` admits a Role or RoleBinding only in an offering namespace and refuses the ServiceAccount `provisioner` any create, update or delete of an object labelled `deploy.telo.run/machine`; the chart's relay NetworkPolicy admits the operation Jobs of this install's offering namespaces; `cluster_rights` checks all three.
- An app namespace's NetworkPolicy `egress` — also admits this install's offering namespaces.
- An agent teardown without `purge` — also keeps `<state>/need-offerings`.

**Removed**

None.

## Vocabulary

None.

## Impact

**Performance:** None on any hot path; each operation is one telo process start (a Job start on Kubernetes), claims reconcile at the cadence volumes do, and only the first deployment of a need waits for its claim — up to 15 minutes, a first claim fetching a native build or image and making a server.
**Complexity:** an operation-run path per driver beside preparations, a provisioner workload path, per-offering network admission on every driver (an offering namespace with its policies, seed Secret and the chart's RBAC and confinement additions on Kubernetes), a file- and mounted-Secret path for configured secrets, a claim lifecycle in the control plane twinning volumes, and three Studio surfaces.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-12-14-need-provisioners.md` in telorun/telo — the `provisioner` key, the `telo deploy provisioner` command and `provisioner` member of the deploy contract, the deploy-protocol shapes, endpoints and codes for offerings and claims, the CLI, and the provisioner modules), pinned in `telo/`. Telo's plan carries only those; the agent's, the control plane's, the chart's and Studio's behaviour is this plan's, and where Telo's plan describes it otherwise — unique offering names per control plane, a refused entry stopping the agent, a removed entry's claims `failing`, a differing `provision` version making the offering unavailable, operations mounting the offering's volume — this plan holds. That release must also carry:

- offerings identified by target and name: `SetNeedValues` is `{ values }` or `{ offering, targetId? }`, `need.set`'s metadata carries `targetId`, `telo deploy needs set … --offering <name> --target <target>`, and `need_offering_ambiguous` names the targets;
- an operation's `Telo.DurableDirectory` need supplied by `telo deploy provisioner` as an empty directory of the run's own, with `telo check` refusing an operation that reaches one (`PROVISIONER_DIRECTORY_UNSUPPLIED`, the command's twin `ERR_PROVISIONER_DIRECTORY_UNSUPPLIED`);
- one sentence in the deploy-protocol README: a claim whose hosting target has no agent is deleted at once.

The control plane implements, and this plan reuses unchanged, the names that release defines: `NeedOffering`, `NeedClaim`, `listNeedClaims`, `deleteNeedClaim`, `listProjectNeedClaims`, `SetNeedValues.offering`, the audit action `need_claim.deleted`, the codes `need_offering_ambiguous`, `need_offering_incompatible`, `need_offering_unreachable`, `need_claim_unavailable`, `need_claim_attached` and `need_claim_exists`, `ERR_PROVISIONER_NOT_READY`, and the CLI's `telo deploy offerings list`, `telo deploy claims list|delete` and `needs set --offering`.

### Provisioners and offerings

A **provisioner** is a published `Telo.Application` with a `provisioner` key: it states which need type it supplies and holds the operations that make and remove what supplies it. It is published, signed and found like any module. An **offering** is a host's named, configured installation of a provisioner — the entry a claim picks, as a volume picks a `StorageOffering`. One provisioner can back several offerings, and the same entry may stand on every target.

An agent's configuration lists `needOfferings`. An entry names a provisioner by `source`, a pinned OCI reference, with the `variables`, `secrets` and `needs` it takes. Naming its pinned `source` is the operator's consent to what the provisioner declares, its Kubernetes rights included, so new rights arrive only when the operator moves the version.

- **What refuses the agent's start:** only a configuration the schema refuses — two entries of one `name`, a name that is not a label, a `secrets` value that is not `{ file }` — printed as the agent's every configuration refusal is, `<config file or TELO_AGENT_CONFIG>: <pointer> <predicate>`.
- **What an offering's `message` says,** with the agent running on: the latest entry's refusal, naming the key's pointer — a value the provisioner refuses (`/needOfferings/<i>/variables/<key>: <refusal>`), an unreadable secret or need file, a literal at a need field the provisioner's needs report marks sensitive, a `source` that cannot be fetched, a changed provisioner (below), an unsupplied need, a cluster-scoped rule — or, above all of them, `offering <name> is not in needOfferings`; otherwise null. A refused entry leaves the last good preparation serving every claim, new ones included.
- **`available`** is true exactly when the entry is in `needOfferings` and a preparation serves it: it says whether the offering takes new claims, and no health moves it. An entry that never prepared, or a removed one, is unavailable.

At its start and at every change of an entry, the agent fetches the `source` through the control plane's mirror (manifest and controller layers only) and prepares it with the entry's values, as it prepares an application. Secret and need files are read at each reconcile, bounded in size, and their contents count in the entry's values: a changed content is a changed entry, prepared again, so a rotation reaches the workload and every operation with no agent restart. A preparation is kept by its `source` and values, so a restart with an unchanged entry fetches nothing; a fetch that fails is tried again at each reconcile. Nothing runs yet.

- **The last good preparation serves the offering's claims.** The latest preparation the provisioner accepted and the host can supply is kept with its resolved values — a ledger document sealed to the agent's own key on a machine, the immutable `values-<16 hex>` Secret on Kubernetes — and every run, workload and operations alike, takes its values from it, never from the operator's files. A refused value, an unreadable file or an unfetchable `source` leaves it serving: `bind` on a changed input, `unbind` at deletion, the workload restarted if it ends.
- **Facts** come from the preparation, with nothing running. The `provisioner` member carries `supplies`, compile-evaluated over the variables, and `workload`, whether the application names `targets:`. Grants come from its needs report, and availability from what the host supplies. `type`, `version`, `features` and `external` are the serving preparation's, null where none ever served. A version is read with missing parts zero (`17` is 17.0.0).
- **The telo release** an offering's provisioner runs with — workload and operations alike — is the one the control plane offers by default at its first preparation, among those its `requires.telo` admits. It is recorded per offering and moves only when the entry's `source` moves, so an agent's self-update moves no offering and restarts no server.
- **Every run of an offering gets the same supplies,** its workload and every operation alike:
  - `TELO_HOST_SECRET_SEED`, from the offering's one seed, kept with its data and passed by reference, never written into a run's spec: the Secret `secret-seed` in `<prefix>-offering-<name>` on Kubernetes, `<state>/need-offerings/<name>/secret-seed` on a machine. Its `Telo.GeneratedPassword` and `Telo.GeneratedSecretKey` needs derive identical values in every run, and a kept offering keeps its seed;
  - `Kubernetes.NamespaceAccess`, on Kubernetes;
  - the entry's `variables`, `secrets` and `needs` (field by field or by name, as at an import), from the serving preparation's record.
  A preparation with an unsupplied required need does not serve (`/needOfferings/<i>/needs/<path>: this host does not supply <type>`).
- **The offering's durable storage is its workload's alone:** the workload's `Telo.DurableDirectory` is the offering's volume on Kubernetes and `<state>/need-offerings/<name>/volume` on a machine. An operation run gets each `Telo.DurableDirectory` need as an empty directory of its own that ends with the run, and Telo refuses statically any operation that reaches one.
- **The workload.** A provisioner naming `targets:` has a workload: the agent runs the same closure as an ordinary workload outside any project, from the offering's first claim until the entry is gone and no claim on it is left, restarted if it ends. Its native layer is fetched at its first start, and its telo release's runtime is kept as an instance's is, named by the offering's record for as long as the offering exists. Its address is stable for the offering's life: its slot's address on the offering's network on Docker and systemd, the Service `workload` on Kubernetes, and on the host driver the loopback port kept in its record, given up only when another program has taken it. A provisioner naming no `targets:` runs nothing between operations.
- **The operations.** Each operation is one run of `telo deploy provisioner`, which exits when the operation is done. The agent runs it on its driver: as the Job `operation-<run>` in `<prefix>-offering-<name>` under the ServiceAccount `provisioner`, its document returned through the relay's `PUT /result` as a preparation's is; as the container `telo-<machine>-operation-<run>` on the offering's network on Docker; as the transient unit `telo-operation-<run>.service` on systemd, as a preparation is; as a contained child on the host driver. A run's document is read as a preparation's is, sealed to the control plane's key as it is read, and never written in the clear to the ledger or a log. A run sees the provisioner's closure read-only and nothing of the agent's.
- **Lifecycle:** `provision`, when declared, runs once the workload, when there is one, reports ready. `bind` runs for each claim once `provision` has answered ready for the serving preparation, so after a rotation or a moved `source` no `bind` runs before `provision` of the same input. While `provision` is pending or failing, its message is the message of every claim waiting on it; a `provision` reporting another version than the offering states is failing, with `provision reports version <v>, the offering states <w>`. `unbind` runs when a claim is deleted. Once the entry is gone and every `unbind` is ready, `deprovision` runs from the kept record; then the workload stops and the offering's namespace, or its network and `<state>/need-offerings/<name>/`, and the record are deleted.
- **A removed entry drains.** Its offering stays in the facts, unavailable with `offering <name> is not in needOfferings`, takes no new claim and keeps serving the claims it has, which keep their own state. Once none is left, `deprovision` runs. An entry added back under the same name is the same offering, with its seed, data and claims, prepared with the new entry. A rename is a removal plus a new offering.
- **An offering's provisioner is fixed for its life.** Its repository (`source` without `@<version>` and `#<pin>`) and need type are recorded with its seed at its first run — `<state>/need-offerings/<name>/provisioner` on a machine, the annotation `deploy.telo.run/provisioner` on its namespace, which the ServiceAccount `provisioner` cannot write — and go with it. A preparation of another repository or type is refused with `/needOfferings/<i>/source: offering <name> is provisioned by <repository> for <type>; give this entry another name`, the last good preparation serving on. Before the first run a changed `source` is simply a new preparation.
- Every driver runs provisioners: Docker, systemd, the host driver and Kubernetes. Off Kubernetes, a provisioner needing `Kubernetes.NamespaceAccess` never serves, through the unsupplied-need message.

### Operations (deploy contract)

- **Input.** An operation's input is its claim's generation, the workload's `addresses`, and the serving preparation's `source` and values, secret and need file contents included; the run record keeps the digest of its last answered input. `<run>` is 16 hex of the subject (the claim, or the offering for `provision` and `deprovision`), the operation and that digest.
- **State:**
  - `ERR_PROVISIONER_NOT_READY` → `pending`, with the operation's message.
  - A run that ends with no document (killed, out of memory, its node lost) or outlives its bound → `pending`, with `<operation> ended without an answer`.
  - A declared throw or `ok: false` → `failing`.
- **Retry:**
  - A `pending` operation runs again with exponential backoff from 5 seconds, doubling with jitter, capped at 60 seconds; once 15 minutes have passed since the first run of its current input — the claim wait, after which no deployment waits on it — it runs every 10 minutes, its state and message those of its last run. The run record keeps that first run's instant.
  - A `failing` one runs again when its input changes, and otherwise every 10 minutes.
  - A ready answer or a changed input starts the rule over.
  - Any operation runs again when its input differs from its last answered run's, so a changed address binds again and the changed value fingerprint rolls the claimants.
  - A run is bounded at 10 minutes. Operations return `ERR_PROVISIONER_NOT_READY` rather than wait.
- **Concurrency and order:**
  - At most one run per offering and claim at a time, so `bind` and `unbind` of one claim are serialized; at most 4 runs per offering at once.
  - A run is recorded before it starts, and is named `<run>` on every driver, so a restarted agent adopts a running run of the same input rather than starting a second. Only a running run is adopted: a run's Job, container or unit is removed once its document is read or its end recorded, before the name is used again.

### Isolation

- **Kubernetes:** an offering runs in `<prefix>-offering-<name>`, a namespace labelled with the install and `deploy.telo.run/role: offering`, enforcing Pod Security `restricted`. It outlives `helm uninstall`, is kept by a teardown without `purge` and while any claim on it exists, and goes with `purge`.
  - The ServiceAccount `provisioner`, which every operation Job and the workload run under, is bound by the Role and RoleBinding `provisioner` to exactly the rules of the provisioner's `Kubernetes.NamespaceAccess` need, in that namespace only. A preparation whose rules name a cluster-scoped resource does not serve (`offering <name> asks for cluster-scoped <resource>[.<group>]`).
  - The namespace always holds the agent's NetworkPolicy `claimants`, an ingress policy selecting every pod and admitting, on every port, the namespace's own pods and this install's app namespaces holding a claim on the offering; being selected, every pod refuses all other ingress. Egress is not restricted: a provisioner's pods reach the API server, the relay and their own workload as the cluster routes them. Session namespaces are never admitted: editor sessions receive no need values. With a workload, the Service `workload` selects its pod for each of its `exposure: network` ports.
  - Policies only add, so a provisioner's own NetworkPolicies widen and never narrow (`cnpg-provisioner`'s admits its operator's namespace). Role `offering` counts among the agent's roles, so an app namespace's `routed` policy never admits an offering's pods. `<release>-confinement` refuses the ServiceAccount `provisioner` any create, update or delete of an object labelled `deploy.telo.run/machine`, so a provisioner cannot touch the agent's Services, NetworkPolicies, Secrets, Roles or RoleBindings.
  - An app namespace's `egress` also admits this install's offering namespaces, since `network.egressExcept` usually covers the cluster's own ranges; which apps reach an offering is `claimants`' to say.
  - The chart's `<release>-namespace` gains `escalate` and `bind` on `roles`; `<release>-confinement` admits a Role or RoleBinding only in an offering namespace; the relay NetworkPolicy admits the offering namespaces' operation Jobs; `cluster_rights` checks all three and checks that another control plane's agent can touch none of them.
- **Docker and systemd:** the offering's workload and operation runs share the network `telo-<machine>-offering-<name>` (on systemd held by `telo-net@offering-<name>.service`), with a range and service address of the offering's own; the packet filter admits to the workload's ports the environments holding a claim on it and the offering's operation runs.
- **The host driver:** the workload and every operation run are contained children; the studio server's offering listens on loopback only.
- **An `external` value set is the provisioner's to reach:** its address and its admission are what the provisioner itself makes (on Kubernetes, `cnpg-provisioner`'s load balancer and its own NetworkPolicy admitting `externalSourceRanges`, widening `claimants`); the agent admits nothing for it.

### Claims (control plane)

A `NeedClaim` is one database: environment, need path, offering, hosting target, state, `deletesAt`. It twins a volume, and is shown detached as a volume is (`need` null, `detachedAt`, `detachedFrom`).

- **Which offering:** a need with an attached claim keeps it. Every deployment checks that the claim's offering still covers the need's version and features (`need_offering_incompatible`) and still reaches the environment (`need_offering_unreachable`), and never re-resolves it. Resolution reads which offerings exist, are available, are of the type and reach the environment — never their health — so a briefly failing own-target offering makes the claim wait on it, never fall through to another target or offering.
  - A need of a module-declared type with no values and no claim gets one at the deployment that first needs it. It comes from the offering `setNeed` named — with its `targetId` when given, else the environment's own target's offering of that name, else the single reachable target offering one — else from the single offering reaching the environment: on its own target through `internal`, or another target's through `external`, the own target's preferred.
  - Two candidates in the preferred group fail the deployment `need_offering_ambiguous`, naming their targets. A version or feature not covered fails it `need_offering_incompatible`. A named offering that is unknown, unavailable or cannot reach the environment fails it `need_offering_unreachable`, with its `message` in `detail`. With no offering at all, the need is left as today.
  - Values set by `setNeed` always win. Naming another offering for a need with a claim detaches that claim and makes a new, empty one.
- **Values:** the hosting agent reports each value set sealed to the control plane's key. The control plane seals it again for the environment and records it with the deployment as need values, so the instance reads `TELO_NEED_<PATH>__URL` as it would from `setNeed`.
  - A deployment waits for its claim up to 15 minutes before its rollout deadline starts. Past that, it fails `need_claim_unavailable` with the claim's message in `detail`, and the claim keeps reconciling so that a redeploy takes it.
  - A changed value fingerprint is a rollout. Restores and adoption take claims as they take volumes.
- **Detach and delete:** a version no longer declaring the need, values set over it, another offering named, or a deleted environment detaches the claim, with `deletesAt` 30 days later. A deployment declaring the need again, or `unsetNeed`, before then takes it back.
  - At `deletesAt` the agent runs `unbind`.
  - `deleteNeedClaim` (admin, audited `need_claim.deleted`) deletes a detached claim now; an attached one is refused `need_claim_attached`.
  - A `purge` of the environment or its app deletes its claims at once.
  - A claim whose hosting target has no agent (never enrolled, or revoked by `revokeAgent`) is deleted from the control plane at once wherever it would wait for `unbind` — `deleteNeedClaim`, `deletesAt`, `purge`. Its absent item stays listed for the target, so an agent enrolled there again unbinds it.
- **Drains and targets:** a drain moves only the environment. Its claims stay on their hosting target, and the destination gets the value set it reaches, or is refused `need_offering_unreachable` where there is none. `deleteTarget` is refused `need_claim_exists` while the target hosts any claim, naming them. Telo never moves a database between offerings: retiring a target that hosts claims is the operator's documented dump from the old server and restore into the new claim; retiring a lost one is `revokeAgent`, detaching and deleting its claims, then `deleteTarget`.

### Studio

- **Studio:**
  - The need editor offers **Values** or **Offering**: the offerings the environment's placement reaches, each with its target, version and features, and "Default" where one is preferred.
  - The environment panel gets a **Claims** section: offering, hosting target, state, message, `deletesAt`, and Delete for admins.
  - A target's page lists its **Need offerings** with their provisioner, version, features, whether they take new claims, their message and the grants.
  - The project's deletion view lists `listProjectNeedClaims`.
  - The Application form edits `provisioner` from the Telo release's schema for it, as it edits every built-in key, with `supplies.kind` completed by the annotation that release gives it; Studio names neither the key nor a need type.

### Documentation and release

**Pages and specs:**
- `docs/kubernetes.md`: offerings and provisioners, the namespace and its policies, an app namespace's `egress` to offering namespaces, Pod Security, Jobs, rights, the `secret-seed` Secret, consent by version, the chart's `secretKeyRef` form and rotation, the CNPG floor, what `available` and an offering's message mean, renaming, removing (draining) and replacing the provisioner of an offering (a new name plus dump and restore).
- `docs/machines.md` (offerings on systemd): the units, network and journal namespace, `<state>/need-offerings/<name>/` kept by a teardown without `purge`, the `{ file }` form and rotation, `<state>/need-offerings/<name>/provisioner`, removing (draining) an offering and replacing its provisioner, the `postgres-provisioner` default, `listenAddresses`, moving a major.
- `docs/self-hosting.md`: the Compose install's and studio server's `postgres` offering, `listenAddresses`, moving a major.
- `docs/studio.md` and Studio's README: the need editor's **Offering** choice, the **Claims** panel and a target's offerings.
- The agent's, the control plane's and the studio server's READMEs: `needOfferings` and its `{ file }` secrets form, the `postgres-provisioner` default, `listenAddresses`, moving a major.

**Protocol docs and agent guides:**
- The agent protocol README, including what `available`, `version` and `features` mean for a draining or refused offering.
- The agent's, control plane's and Studio's `CLAUDE.md`.
- `apps/authoring-agent/chat/primer.md` is unchanged: the authoring agent's tools and messages do not change, and what an author writes for a need or a provisioner is in Telo's `docs/authoring-primer.md`, from the Telo release.

**Release:**
- A fragment via `telo release add` for every released unit touched.
- The Compose install's and studio server's default entry moves with each platform release only to a `postgres-provisioner` release supplying the same PostgreSQL major; a test holds the default's `supplies.version` major. A release that moves the major ships as a breaking change (`Added`) naming the dump-and-restore procedure.

### Verify

- **Product neutrality:** the agent's and control plane's code and data name no product and no module, except the Kubernetes driver supplying `Kubernetes.NamespaceAccess`.
- **A third-party provisioner:** an invented provisioner supplying `Acme.QueueAccess`, published to a test registry and installed as an offering by `source` with a `{ file }` secret, is provisioned, bound, unbound and deprovisioned on Docker, systemd, the host driver and the fake cluster with no agent change.
- **Configuration:**
  - The schema refuses a string at `/needOfferings/<i>/secrets/<key>` and two entries of one `name`, refusing the agent's start.
  - An entry whose `instances` fails the provisioner's schema leaves the agent running and the offering available with the message `/needOfferings/<i>/variables/instances: …`, its running workload untouched; an existing claim's `bind` still runs on a changed address, and a new environment's claim binds from the last good preparation.
  - Restarting the agent with the control plane down fetches nothing for an unchanged entry.
  - The chart renders a `secretKeyRef` at `secrets.<key>` and at a `needs` field as a mounted key and `{ file }`.
  - Replacing a secret file's content, or the Secret behind it, runs `provision` and every `bind` again and restarts the workload within one reconcile, with no agent restart; replacing it with identical bytes runs nothing.
  - Two targets each offering `postgres` are both available; an environment reaching two non-own ones is `need_offering_ambiguous` until `--target` is given.
- **Nothing runs at rest:**
  - A studio server with no claims has fetched no native layer and run nothing.
  - After a claim is `ready` on the fake cluster, `<prefix>-offering-<name>` holds no running pod.
  - On Docker, the only offering container left running is the `postgres-provisioner` workload.
  - An agent's self-update leaves every offering's workload process and release unchanged.
- **Operations:**
  - Killing the agent in the middle of a `bind` leaves one database.
  - Two runs for one claim never overlap.
  - A run held past 10 minutes is reported `pending` and runs again; killing three runs in a row leaves the claim `pending`, `ready` within 60 seconds of the provisioner answering.
  - A Cluster that never schedules gives at most 6 runs an hour once 15 minutes have passed since its input's first run.
  - A provisioner whose `provision` reports another version leaves `provision` failing with `provision reports version <v>, the offering states <w>`, and new claims pending with it.
  - An operation run's `Telo.DurableDirectory` is empty and gone after the run; no operation Job mounts a PVC or carries affinity.
  - Taking an offering's loopback port before a studio server restart binds again, and the claimants roll; a Docker workload made again keeps its address.
- **Credentials:**
  - No Job or pod spec in an offering namespace holds `TELO_HOST_SECRET_SEED` or a secret by value.
  - No journal, engine log or pod log holds a `bind` URL.
  - A teardown without `purge`, a new enrollment and a claim succeed against the old data; with `purge`, the seed and the data are gone.
- **Process:**
  - The workload's superuser password is the one `bind` connects with: an end-to-end claim succeeds on Docker, systemd and the host driver.
- **Kubernetes (fake cluster):**
  - Two installs each get their own `Cluster` in `<prefix>-offering-<name>`; install A is refused every read and write in B's.
  - With `network.egressExcept: [10.0.0.0/8, 169.254.169.254/32]`: a claimant app namespace connects to the offering; another install's app namespace, a session namespace and a non-claimant are refused; an operation Job reaches its workload, the relay and the API server.
  - A privileged pod in an offering namespace is refused admission.
  - The ServiceAccount `provisioner` is refused writes to objects labelled `deploy.telo.run/machine`, and a rule naming a cluster-scoped resource is refused with `offering <name> asks for cluster-scoped <resource>[.<group>]`.
  - On a cluster without CNPG, a first claim waits with `provision`'s `ERR_KUBERNETES_KIND_NOT_SERVED` message and the deployment fails `need_claim_unavailable` with it in `detail`; installing CNPG makes the claim ready within 10 minutes, with no agent restart.
  - A restarted agent adopts a running operation Job rather than starting a second.
- **Kubernetes (live):** a CNPG offering with `instances: 3` in its `restricted` namespace replicates, and the operator manages it; with `externalSourceRanges` set, an environment on a machine target claims it through `external` and connects.
- **End to end:**
  - An app declaring `DatabaseAccess` with no values deploys on the Compose install, on `telo-studio-server` and on a systemd machine, and connects.
  - On each driver, a `bind` URL's host and port connect from a claimant environment.
  - Two environments cannot connect to each other's databases.
  - On the host driver, the studio server's offering is unreachable on a non-loopback address.
  - A first claim on a fresh Compose install succeeds.
- **Lifecycle:**
  - Adding a second offering of the same type leaves every claimed environment redeploying unchanged.
  - Deleting an environment keeps its database until `deletesAt`, then it is dropped; `unsetNeed` before then reattaches the same data; a `purge` leaves no database.
  - Removing an entry while claims exist keeps them `ready`, on the chart with its Secret gone too; deleting each then runs `unbind`, and the last one `deprovision`, which stops the workload and deletes the offering's namespace, or its network and state.
  - Adding a removed entry back under its name keeps its seed, data and claims.
  - Replacing a `source` with another repository, or with a version supplying another type, under a name that has run gives the changed-provisioner message: no `bind` runs and no rollout follows; renaming the new entry drains the old one, and new environments take the new name with no ambiguity. Changing `source` of an offering that never ran is accepted. A machine reconfigured after a teardown without `purge` with another provisioner under the same name gets the same message, and its workload never starts on the kept volume.
  - With the own target's offering refused or its `provision` failing and a sibling target's `external` offering of the type, a first deploy makes its claim on the own target and fails `need_claim_unavailable` at 15 minutes; no claim exists on the sibling. With two own-target offerings of a type, one failing, a first deploy is `need_offering_ambiguous`. `needs set --offering` naming a draining offering fails `need_offering_unreachable`.
  - On a target whose agent is revoked, a detached claim deletes at once and `deleteTarget` then succeeds; with the agent present, it waits for `unbind`.
- **Release:** the default-entry test fails when the default pin changes PostgreSQL major.
- **Codes:** each outcome and refusal code the Telo release defines for offerings and claims is produced by its scenario: two offerings in the preferred group, a need asking `postgis` of an offering without it, an unknown `--offering` name, a drain to a target with no reachable set, a claim that cannot be made within 15 minutes, `deleteNeedClaim` of an attached claim, `deleteTarget` hosting a detached claim, `setNeed` with both `values` and `offering`, an offering with an unsupplied need, a run killed before it answers.
- **Studio:** Studio's need editor chooses an offering and shows its target, its Claims section lists and deletes a detached claim, and a target's Need offerings show grants.
- **Version skew:** a control plane with the `needClaims` feature beside an agent without it lists no offerings for that target and places no claim there; an agent reporting `needOfferings` to a control plane without the feature runs nothing for them and its deployments proceed as today.
- **Restore:** a control plane restored from a backup older than a claim adopts it with its values, and no rollout follows.
- **Naming:** every "offering" in the surface names something a host lists or a claim picks; every "provisioner" names the published application, its key, its command, its hub entry or its run-time identity.

## Decisions

- **A provisioner and an offering are two things with two words**, as Kubernetes separates a `StorageClass` from its provisioner. The published code with the operations is a provisioner, the word Kubernetes and Score give the component that turns a claim into a resource and its values. The host's named, configured choice a claim picks is an offering, the word Telo already gives that relation in `StorageOffering`.
  - "Offering" everywhere loses: on the application it names a listing, not the thing, and on a hub every entry is offered.
  - "Provisioner" everywhere loses: it renames the host-side choice away from `StorageOffering`'s word and hides that one provisioner backs several offerings.
  - "Need provisioner" as the spelled name loses: the key already names its need type under `supplies`; the qualifier stays in prose and the doc path.
  - "Broker" describes a standing service this plan does not run; "provider" reads as the `Telo.Provider` capability; "driver" collides with the agent's drivers.
- **Product knowledge lives in published provisioners that the agent runs, one run per operation.** This is the exec-per-operation pattern of CNI plugins, credential helpers and Ansible modules: a provisioner acts only when a claim changes, so it has nothing to serve between operations.
  - A preset language in the agent loses: published or not, it is a second language beside Telo with its own checker, or it puts product knowledge in the agent.
  - Rust provisioners in the agent lose: third parties could never supply a need type.
  - A broker service (Open Service Broker, Crossplane functions) loses: an idle process per offering, a second wire protocol in two languages and a bearer secret, to answer calls a process start answers.
- **One secret seed per offering, kept with its data and passed by reference,** so the workload and each operation derive identical generated values with nothing stored. Kept in the agent's ledger it would be lost while a kept namespace or state directory holds the data, and every `bind` would then fail; as an env literal it is readable by anyone who can read Jobs.
- **Operations are idempotent ensures, and a repeated run is the retry.** Not ready and no answer are `pending` and run again, as a controller's workqueue retries: with capped backoff while a deployment may wait on the claim, every 10 minutes after, reporting the reason and never giving up. OSB's `last_operation` polling loses: there is no service to poll. Counting dead runs toward `failing` loses: a node drain killing three runs would slow a claim a deployment waits on.
- **An operation runs again whenever its input changes** — generation, addresses, the serving preparation's source and values, secret contents included — rather than at a listed set of triggers, which misses the next input added, as Helm's `checksum/config` rolls a workload on a changed Secret. Excluding secret contents loses: a revoked credential would stay in use until an unrelated change.
- **A claim's operations run from the last good preparation, never from the operator's current files,** as a PersistentVolume keeps the parameters it was made with after its StorageClass is gone. A removed entry drains; a refused value leaves the last good preparation serving. Keeping file paths instead loses: the chart unmounts the Secret with the entry, so every `unbind` would fail; a draining marker loses: an extra concept and edit per retirement.
- **The settings are the application's own `variables`, `secrets` and `needs`,** typed and checked before anything runs, with the meaning they have on an import.
- **A secret in the configuration is a file, never a literal** (`{ file }`; on the chart `{ secretKeyRef: { name, key } }`, Kubernetes' own term, wherever agent configuration takes `{ file }`), as Docker images' `_FILE` variables and charts' Secret references do. A literal would sit in a ConfigMap or an environment; an env var name leaks into the agent's children and has no uniform form on Windows.
- **A provisioner's verdict never stops the agent.** An offering is an optional dependency: a refused value or an unreachable mirror becomes the offering's message, naming the key's pointer, while the last good preparation serves on. Refusing the start crash-loops the agent that runs every deployment and session; a pre-flight check cannot judge a value without fetching the provisioner.
- **Naming a pinned `source` is consent**, as installing a chart is. New rights arrive only with a version the operator chooses, and restating the rules in the entry would add a step without adding consent.
- **The control plane is product-neutral:** it matches need types by identity and moves sealed values.
- **Values always travel sealed through the control plane**, even on the hosting target: one path for rollouts, restores, adoption and drains.
- **An attached claim sticks**, as a bound claim keeps its volume. Resolution runs only for a need without one, so adding an offering changes no running app.
- **Placement never reads health,** as a PVC's class is chosen by which classes exist and a sick provisioner leaves it Pending, and as zonal disks never fail over: a claim sticks for good, so a moment's failure must not place it on another target or offering. `available` therefore means only "takes new claims" — configured and served — and every failure is a message. Locality failover loses: it fits stateless, retryable requests, not data placed for good.
- **A failing `provision` is the waiting claims' message,** and never touches availability: `bind` already waits for it, and an operation's transient state must not move placement. An API-discovery check in the Kubernetes driver loses: a second, one-driver judgement of what `provision` already reports, stale once a CRD is installed.
- **An offering's provisioner is fixed for its life,** as a StorageClass's `provisioner` is immutable: Telo never moves a database between offerings, and replacing the provisioner under a kept name would roll every claimant onto an empty server. The record lives with the data, so a teardown without `purge` keeps it beside the seed and volume it guards. Treating the change as destroy-then-create loses: it destroys databases.
- **An offering is identified by its target and name**, as a `StorageClass` name is local to its cluster, so one entry can stand on every target. An offering reaches other targets only through `external`; the own target's is preferred, and `--target` is needed only where two other targets' offerings reach an environment. Global names lose: every target but the first of a uniform fleet would be unavailable, and which one works would change when a target is deleted.
- **A workload starts at the first claim**, and operations run per change: nothing is set up by hand, nothing sits idle before use, and a studio server whose apps need no database fetches no native layer.
- **An offering's release moves only with its entry's `source`**, workload and operations alike, never with an agent's self-update, so a server holding data restarts only for a change somebody chose. Running operations on the current default release loses: two releases per offering, and a regression breaks operations while the workload runs. The Compose and studio server defaults move with each platform release, within one PostgreSQL major, so their users get fixes without editing configuration.
- **An offering's durable storage is its workload's alone**, as a StatefulSet owns its claim. Operations talk to the workload through `addresses`; mounting the volume into them would break the `single-writer` promise and pin every Job to the workload's node.
- **Every driver runs provisioners, systemd included:** a provisioner is an app with operations, and every driver runs both.
- **Isolation is by construction:** one role and database per claim, named from its random id; `pg_hba` written by the provisioner (`sameuser`, and on CNPG a closing `reject`, since CNPG appends a catch-all after custom lines); an offering namespace admitting only its own pods and its claimants, under Pod Security `restricted`, with no product named by the agent (apps reach every offering namespace of their install, and `claimants` decides who gets in); network admission per offering on machines; the agent's own objects out of a provisioner's reach.
- **An offering namespace restricts ingress, not egress.** One ingress policy selecting every pod closes it to all but its own pods and its claimants, and an app namespace's `egress` admits this install's offering namespaces by label, since `network.egressExcept` usually covers the cluster's own ranges. Restricting an offering's egress too would guard only against a hostile provisioner, which the operator consented to by its pinned `source`, and would need the agent to track the API server's addresses for every operation Job.
- **Telo never moves a database between offerings.** Retiring a target that hosts claims, or moving a major, is a documented dump and restore.
- **A claim gets 15 minutes before its deployment's rollout deadline starts**, because a first claim fetches a build or an image and makes a server, which takes longer than an instance's start.
- **`need_claim_exists` on `deleteTarget`:** a detached claim keeps its 30-day window after its environment is gone.
- **Revoking an agent is the statement that a target will never answer,** so a claim on a target with no agent is deleted without waiting for `unbind`. An abandon action after a timeout, or a flag on `deleteTarget`, loses: a new concept for what `revokeAgent` already says.
- **Delete at `deletesAt`, and at once on `purge`.** The 30 days are the safety window, as for volumes; a purge destroys data now, as it does everything else.
- **Only an explicit deletion is audited** (`need_claim.deleted`), as for volumes: making and detaching a claim follow from a deployment, a `need.set` or an environment's deletion, which are audited already.

## Examples

### An app that needs a database

Before and after, the app is the same; only who supplies `db` changes.

```yaml
kind: Telo.Application
metadata: { name: Shop, version: 1.0.0 }
imports:
  Http: oci://ghcr.io/telorun/http-server@0.49.0
  Postgres: oci://ghcr.io/telorun/postgres@0.15.0
needs:
  db: { kind: Postgres.DatabaseAccess, version: ">=16.0.0", features: [pgvector] }
targets:
  - !ref migrate
  - !ref server
ports:
  http: { env: PORT, protocol: http, default: 8080 }
---
kind: Postgres.Connection
metadata: { name: database }
access: !ref db
---
kind: Postgres.Schema
metadata: { name: migrate }
connection: !ref database
tables:
  - kind: Postgres.Table
    table: orders
    columns:
      id: { type: integer, primaryKey: true, identity: always }
      total: { type: integer, nullable: false }
---
kind: Http.Server
metadata: { name: server }
listen:
  port: !cel "ports.http"
mounts:
  - path: /v1
    mount: !ref ordersApi
---
kind: Http.Api
metadata: { name: ordersApi }
routes:
  - request: { path: /orders, method: GET }
    handler: { kind: Postgres.Query, connection: !ref database }
    inputs:
      sql: "SELECT id, total FROM orders ORDER BY id"
    returns:
      - status: 200
        content:
          application/json:
            body: !cel "result.rows"
```

Before, on any host:

```console
$ telo deploy shop --env production
error: inputs_missing — db (Postgres.DatabaseAccess) has no value: telo deploy needs set shop db url --env production
```

After, on a host with one reachable offering:

```console
$ telo deploy shop --env production
production: deployed 1.0.0 (db supplied by offering postgres on shop-k8s)
```

Where two other targets each offer `postgres` to an environment, the operator names the target once:

```console
$ telo deploy shop --env edge
error: need_offering_ambiguous — db: postgres on shop-k8s, postgres on blog-k8s; choose one with telo deploy needs set shop db --env edge --offering <name> --target <target>

$ telo deploy needs set shop db --env edge --offering postgres --target shop-k8s
edge: db is supplied by offering postgres on shop-k8s
```

A target lost for good is retired by revoking its agent, after which its claims delete without waiting for an `unbind` nobody can run:

```console
$ telo deploy targets delete edge-1
error: need_claim_exists — The target hosts databases of need claims; delete them first. (clm_9a1c7)

$ telo deploy targets revoke edge-1
edge-1: agent revoked

$ telo deploy needs set shop db url --env edge
edge: db is set by values; claim clm_9a1c7 is detached

$ telo deploy claims delete shop clm_9a1c7 --env edge
clm_9a1c7: deleted (its target has no agent; nothing was unbound)

$ telo deploy targets delete edge-1
edge-1: deleted
```

### Kubernetes: the `telo-agent` chart values of one control plane

```yaml
kubernetes: { install: shop-cp }
namespacePrefix: shop
needOfferings:
  - name: postgres
    source: oci://ghcr.io/telorun/cnpg-provisioner@1.0.0
    variables:
      image: ghcr.io/cloudnative-pg/postgresql:17.2-standard-trixie
      instances: 3
      storageSize: 50Gi
      storageClass: fast-ssd
      features: [pgvector]
```

A second control plane in the same cluster installs the chart again with `kubernetes: { install: blog-cp }`, `namespacePrefix: blog` and the same entry; its offering runs in `blog-offering-postgres`. An upgrade with a value the provisioner refuses leaves the agent running and the message naming the key; the last good preparation goes on serving every claim, new ones included:

```console
$ helm upgrade telo-agent oci://ghcr.io/telorun/charts/telo-agent --namespace telo-agent --reuse-values --set needOfferings[0].variables.instances=0
$ telo deploy offerings list --target shop-k8s
TARGET    OFFERING  PROVISIONER                                   TYPE                     VERSION  FEATURES  AVAILABLE
shop-k8s  postgres  oci://ghcr.io/telorun/cnpg-provisioner@1.0.0  postgres/DatabaseAccess  17.2.0   pgvector  yes: /needOfferings/0/variables/instances: must be at least 1
```

Removing the entry while claims exist drains the offering: its claims stay `ready`, and deleting the last one deprovisions it:

```console
$ telo deploy offerings list --target shop-k8s
TARGET    OFFERING  PROVISIONER                                   TYPE                     VERSION  FEATURES  AVAILABLE
shop-k8s  postgres  oci://ghcr.io/telorun/cnpg-provisioner@1.0.0  postgres/DatabaseAccess  17.2.0   pgvector  no: offering postgres is not in needOfferings

$ telo deploy claims list shop
ENVIRONMENT  NEED  OFFERING  TARGET    STATE  MESSAGE  DELETES AT
production   db    postgres  shop-k8s  ready  -        -
```

Replacing the provisioner under a kept name is refused, the old one serving on; the new one takes another name, and the old entry, removed, drains:

```console
$ telo deploy offerings list --target shop-k8s
TARGET    OFFERING  PROVISIONER                                   TYPE                     VERSION  FEATURES  AVAILABLE
shop-k8s  postgres  oci://ghcr.io/telorun/cnpg-provisioner@1.0.0  postgres/DatabaseAccess  17.2.0   pgvector  yes: /needOfferings/0/source: offering postgres is provisioned by oci://ghcr.io/telorun/cnpg-provisioner for postgres/DatabaseAccess; give this entry another name
```

A provisioner asking for a cluster-scoped right never serves:

```console
$ telo deploy offerings list --target shop-k8s
TARGET    OFFERING  PROVISIONER                                     TYPE                     VERSION  FEATURES  AVAILABLE
shop-k8s  analytics oci://registry.acme.dev/olap-provisioner@2.1.0  -                        -        -         no: offering analytics asks for cluster-scoped nodes
```

### A systemd machine whose offerings the host cannot serve

```console
$ telo deploy offerings list --target edge-1
TARGET  OFFERING  PROVISIONER                                          TYPE                     VERSION  FEATURES  AVAILABLE
edge-1  postgres  oci://ghcr.io/telorun/cnpg-provisioner@1.0.0         -                        -        -         no: /needOfferings/0/needs/access: this host does not supply kubernetes/NamespaceAccess
edge-1  queues    oci://registry.acme.dev/rabbitmq-provisioner@1.0.0   -                        -        -         no: /needOfferings/1/secrets/licenseKey/file: /etc/telo-agent/secrets/rabbitmq-license cannot be read (permission denied)
edge-1  cache     oci://registry.acme.dev/redis-provisioner@3.0.0      -                        -        -         no: /needOfferings/2/source: oci://registry.acme.dev/redis-provisioner@3.0.0 cannot be fetched (not found)
```

### Local Compose install and the studio server

Before, the Compose install writes `TELO_AGENT_CONFIG='{controlPlane: {upstream: /var/lib/telo-control-plane/run/control-plane.sock}, update: manual}'`. After:

```sh
TELO_AGENT_CONFIG='{controlPlane: {upstream: /var/lib/telo-control-plane/run/control-plane.sock}, update: manual, needOfferings: [{name: postgres, source: "oci://ghcr.io/telorun/postgres-provisioner@1.0.0"}]}'
```

`telo-studio-server` holds the entry in its own agent's default configuration and ships the prepared provisioner; nothing is written by the user. Before, that configuration has no `needOfferings`; after, it holds:

```yaml
needOfferings:
  - name: postgres
    source: oci://ghcr.io/telorun/postgres-provisioner@1.0.0
    variables: { listenAddresses: localhost }
```

Its first claim fetches the PostgreSQL build for the machine's platform:

```console
$ telo deploy shop --env local
local: claim for db on offering postgres is pending (fetching postgres-provisioner for linux-amd64-gnu)
local: deployed 1.0.0 (db supplied by offering postgres on this computer)
```

### A third-party provisioner

An operator finds a third party's provisioner supplying `Acme.QueueAccess` (here `rabbitmq-provisioner`, published like any module) through the hub's `find_provisioners` (need type `oci://registry.acme.dev/queue` / `QueueAccess`) and installs it as an offering with one entry, `edge-1`'s second after `postgres`; no agent release is involved. Its license key is a secret and its `backups` need takes an object store's URL, whose sensitive `url` field is a file:

```yaml
needOfferings:
  - name: queues
    source: oci://registry.acme.dev/rabbitmq-provisioner@1.0.0
    variables: { vhostLimit: 100 }
    secrets:
      licenseKey: { file: /etc/telo-agent/secrets/rabbitmq-license }
    needs:
      backups:
        bucket: queue-backups
        url: { file: /etc/telo-agent/secrets/backups-url }
```

On the chart, the secret and the need's sensitive field each name a key of a Secret in the release namespace; the chart mounts them under `/etc/telo-agent/secrets/` and renders the `{ file }` form above:

```yaml
needOfferings:
  - name: queues
    source: oci://registry.acme.dev/rabbitmq-provisioner@1.0.0
    variables: { vhostLimit: 100 }
    secrets:
      licenseKey: { secretKeyRef: { name: rabbitmq-license, key: license } }
    needs:
      backups:
        bucket: queue-backups
        url: { secretKeyRef: { name: queue-backups, key: url } }
```

Rotating the license is replacing the Secret: the next reconcile prepares the offering again, `provision` and every `bind` run again and the workload restarts, with no agent restart.

A literal secret, a second entry of one name and a name that is not a label are refused at the agent's start, as every configuration refusal is:

```console
$ telo-agent run
/etc/telo-agent/config.yaml: /needOfferings/1/secrets/licenseKey is not an object
$ telo-agent run
/etc/telo-agent/config.yaml: /needOfferings/1/name postgres is the name of /needOfferings/0
$ telo-agent run
/etc/telo-agent/config.yaml: /needOfferings/1/name Queues is not a lowercase DNS label of at most 24 characters
```

The chart refuses a `{ file }` or a literal where it takes `{ secretKeyRef }`, before anything is installed:

```console
$ helm upgrade telo-agent oci://ghcr.io/telorun/charts/telo-agent --namespace telo-agent --reuse-values --set needOfferings[0].secrets.licenseKey=hunter2
Error: UPGRADE FAILED: values don't meet the specifications of the schema(s) in the following chart(s):
telo-agent:
- needOfferings.0.secrets.licenseKey: Invalid type. Expected: object, given: string
```

A literal at the need's sensitive field is refused before the offering ever serves:

```console
$ telo deploy offerings list --target edge-1
TARGET  OFFERING  PROVISIONER                                         TYPE  VERSION  FEATURES  AVAILABLE
edge-1  queues    oci://registry.acme.dev/rabbitmq-provisioner@1.0.0  -     -        -         no: /needOfferings/1/needs/backups/url: is sensitive; give it as a file
```

### Between control plane and agent

The agent's facts on a Kubernetes target, with the grants an operator consents to:

```json
{ "needOfferings": [ { "name": "postgres", "type": { "module": "oci://ghcr.io/telorun/postgres", "name": "DatabaseAccess" }, "version": "17.2.0", "features": ["pgvector"], "external": true, "available": true, "message": null,
  "grants": [ { "need": "access", "type": { "module": "oci://ghcr.io/telorun/kubernetes", "name": "NamespaceAccess" }, "parameters": { "rules": [
    { "apiGroups": ["postgresql.cnpg.io"], "resources": ["clusters", "databases", "databaseroles"], "verbs": ["get", "create", "patch", "delete"] },
    { "apiGroups": [""], "resources": ["secrets", "services"], "verbs": ["get", "create", "patch", "delete"] },
    { "apiGroups": ["networking.k8s.io"], "resources": ["networkpolicies"], "verbs": ["get", "create", "patch", "delete"] } ] } } ] } ] }
```

The desired item for one claim:

```json
{ "state": "present", "needClaimId": "clm_8f3k2", "generation": 3, "offering": "postgres", "need": { "path": "db", "version": ">=16.0.0", "features": ["pgvector"], "parameters": {} } }
```

The agent's report once bound, with an `external` set for environments on other targets, and for a claim that cannot be bound:

```json
{ "needClaimId": "clm_8f3k2", "generation": 3, "state": "ready", "message": null, "internal": "AQx3m0Zk1Rr8vYb2qLc9TfWnGs4hEoPd7uJa6KiXy5NtB", "external": "AQp7Lw2Nc5Xe9Hr1sDk4VmQa8YtGz3BuJo6FiRn0TbW" }
```

```json
{ "needClaimId": "clm_4d7q1", "generation": 1, "state": "pending", "message": "bind ended without an answer", "internal": null, "external": null }
```
