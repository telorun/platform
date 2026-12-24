---
status: draft
priority: high
depends-on: [2026-12-23-scale-to-zero.md]
packages: [apps/agent, apps/control-plane, apps/studio-server, apps/studio, apps/postgres-provisioner, apps/cnpg-provisioner, packages/agent-protocol, docs]
refinement: not-started
---

# Need offerings: hosts supply module-declared needs through provisioner applications

## Problem

A deployed app declaring the postgres module's `DatabaseAccess` gets its `url` only from a person. Someone creates a database and a role by hand, builds the URL and runs `telo deploy needs set` for every environment. Until they do, the deployment fails `inputs_missing`. The control plane supplies only the kernel's own need types (`Telo.PublicUrl`, `Telo.DurableDirectory`, generated keys); every module-declared type is left to people.

Any module may declare a need type, so Telo cannot ship a supplier for each one. Whoever knows a product must be able to publish a provisioner for a need type — an application that makes a server, and a database on it per claimant — and a host's admin must be able to register it as a named offering, without an agent or control-plane release. Telo's own provisioners take the same path.

The setups to support with Telo's own provisioners:

- **Kubernetes:** one cluster runs several control planes (several agent installs, kept apart by `deploy.telo.run/install`); each control plane has its own CloudNativePG `Cluster` providing a database for every app it runs.
- **Local Docker Compose:** the local control plane (`apps/control-plane/install/compose.yaml`, agent driver `docker`) gives its apps a Postgres database the same way, with nothing set up by hand.
- **This computer:** `telo-studio-server` (the control plane and the agent's host driver in one process, Linux, macOS and Windows, no containers) gives its apps a Postgres database the same way.

## Constraints

- provisioners live in this repo

## Surface

**Added**

- Application `postgres-provisioner` (`apps/postgres-provisioner`, published as `oci://ghcr.io/telorun/postgres-provisioner`, `metadata.name: PostgresProvisioner`, `metadata.purpose: solution`): offers `Postgres.DatabaseAccess` at its build's PostgreSQL version, with no features and no `external`; variable `listenAddresses` (env `POSTGRES_LISTEN_ADDRESSES`, default `*`); needs `data` (`Telo.DurableDirectory`), `superuser` (`Telo.GeneratedPassword`), `claimSecret` (`Telo.GeneratedSecretKey`); ports `postgres` (env `PGPORT`, `protocol: postgresql`, `exposure: network`) and `provisioner` (env `PROVISIONER_PORT`, `protocol: telo.run/provisioner`, `exposure: network`); native directory `postgresql` for linux amd64 and arm64 (gnu and musl), darwin amd64 and arm64, windows amd64.
- Application `cnpg-provisioner` (`apps/cnpg-provisioner`, published as `oci://ghcr.io/telorun/cnpg-provisioner`, `metadata.name: CnpgProvisioner`, `metadata.purpose: solution`): offers `Postgres.DatabaseAccess` at `image`'s tag version, with `features`, and `external` when `externalSourceRanges` is not empty; variables `image` (required, env `CNPG_IMAGE`), `instances` (env `CNPG_INSTANCES`, minimum 1, default 1), `storageSize` (env `CNPG_STORAGE_SIZE`, default `10Gi`), `storageClass` (env `CNPG_STORAGE_CLASS`, empty for the cluster's default), `features` (env `CNPG_FEATURES`, `pgvector` | `postgis`), `externalSourceRanges` (env `CNPG_EXTERNAL_SOURCE_RANGES`, default empty), `operatorNamespace` (env `CNPG_OPERATOR_NAMESPACE`, default `cnpg-system`); needs `access` (`Kubernetes.NamespaceAccess`) and `claimSecret`; port `provisioner`; in its environment's namespace the `Cluster` `postgres`, the NetworkPolicy `postgres`, with `externalSourceRanges` the LoadBalancer Service `postgres-external`, and per claim a Secret, `DatabaseRole` and `Database` named for the claim.
- `TELO_CONTROL_PLANE_OFFERINGS` — control-plane setting: comma-separated `<name>=<source>` pairs, `<source>` being `oci://<repository>@<version>#sha256-<digest>`; each name is seeded once per store.
- Project `offerings` — made by the seeding, holding the seeded provisioners.
- Agent protocol: environment item members `needOfferingId` (the offering registered on the environment), `admittedEnvironments` (the claimant environments admitted to its ports other than the provisioner port) and `grants` (by need path, the granted parameters); desired item kind `needClaim` (`needClaimId`, `generation`, `offeringEnvironmentId`, `claim`, `need`); observed `needClaims` (`state`, `message`, sealed value sets `internal` / `external`) and `needOfferings` (per offering environment, `needOfferingId`, `type`, `version`, `features`, `external`, `message`); feature `needClaims`.
- Kubernetes, in an environment's namespace with a granted `Kubernetes.NamespaceAccess` need: the ServiceAccount, Role and RoleBinding `app`, its pods running under it; the NetworkPolicy `others`, selecting every pod not labelled `workload=app`.
- Studio: the need editor's choice **Values** / **Offering**; the environment panel's **Need claims** section; the host admin's **Need offerings** page (register an environment, delete, facts); an environment need's **Grant** (the parameters asked and granted, Grant and Revoke for admins).
- `docs/provisioners.md`.

**Changed**

- Compose install — the control plane it runs gets `TELO_CONTROL_PLANE_OFFERINGS=postgres=oci://ghcr.io/telorun/postgres-provisioner@<version>#sha256-<digest>`.
- `telo-studio-server` — seeds the same `postgres` offering, its environment's variable `listenAddresses` set to `localhost`.
- Agent network admission — a port declared `protocol: telo.run/provisioner` is reached only by the hosting agent, on every driver; an offering environment's other ports also admit its `admittedEnvironments`.
- An app namespace's NetworkPolicy `egress` — also admits the namespaces of the same target's offering environments it holds a claim on.
- Chart role `<release>-namespace` — gains `escalate` and `bind` on `roles`; `<release>-confinement` admits a Role or RoleBinding only as `app` in an app namespace, and refuses the ServiceAccount `app` any create, update or delete of an object labelled `deploy.telo.run/machine`; `cluster_rights` checks both.

**Removed**

None.

## Vocabulary

None.

## Impact

**Performance:** None on any hot path; a claim is one HTTP call to a provisioner that may be scaled to zero, so a first claim waits for its cold start, and only the first deployment of a need waits for its claim — up to 15 minutes, a first claim fetching a native build or image and making a server.
**Complexity:** a protocol client in the agent with per-claim reconcile and retry, per-environment admission of the provisioner port and claimants on every driver, a namespace grant path on Kubernetes (ServiceAccount, Role, confinement), offerings, claims and grants in the control plane twinning volumes, a seeding step, four Studio surfaces; two provisioner applications in release units of their own, their native PostgreSQL builds staged, scanned and published.

## Solution

**Waits on:** a telo release carrying the telo half (`plans/2026-12-14-need-provisioners.md` in telorun/telo — the provisioner protocol and its Rust crate, the deploy protocol's offerings, claims and grants with their rules and codes, the CLI, `native:` `entry: directory` with `!module-path { native, path? }`, and published releases of the `kubernetes`, `process`, `readiness`, `crypto`, `http-server` and `postgres` modules) and `metadata.purpose`, pinned in `telo/`; and scale to zero here. The rules of offerings, claims, grants and the protocol are the telo half's; this plan implements them and adds what only the platform knows.

### Offerings in the control plane

A provisioner is deployed like any app, into any project; a host admin registers its environment as an offering (`createNeedOffering`), which the control plane checks against the environment's current version as the deploy protocol says. The docs advise keeping provisioners in a project whose stage is protected, since its deployers decide what the provisioner runs.

- The control plane marks the environment's item with `needOfferingId`. After each rollout of such an environment the hosting agent calls `GET /v1/offering` on its provisioner port and reports the answer, or the failure, in `needOfferings`; the control plane records it as the offering's facts, fixing the type at the first answer.
- `available` and the offering's `message` follow the deploy protocol's rules; the agent never reports health.

### Seeding

`TELO_CONTROL_PLANE_OFFERINGS` lists offerings a fresh store should have. At start, and every 10 minutes until each is done, the control plane seeds every pair whose name it has not seeded in this store, once a target is enrolled and the default placement names one: the project `offerings` (made when missing), an app named after the source's repository with an OCI source, its environment in the default stage, `scaleToZeroAfterSeconds: 600`, a deployment of the pinned version, then the offering `<name>`. The pair is recorded as seeded when the offering exists, so deleting the offering or its app does not bring it back. A failure is logged naming the pair and its step, and tried again. `telo-studio-server` also sets the environment's variable `listenAddresses` to `localhost` before the deployment, since the host driver shares the machine's network.

### Calling the protocol (agent)

The agent of the target hosting an offering's environment is its only caller.

- **Claims:** for each `needClaim` item, the agent sends `PUT /v1/claims/{claimId}` with the claim, the need and `addresses` — for each other `exposure: network` port of the offering's environment, where claimants on this target reach it: the environment's service address on Docker and systemd, its Service on Kubernetes, its loopback port on the host driver. It sends it again when the item's generation or the addresses change and after each deployment of the offering's environment. An absent item is a `DELETE`.
- **Answers:** a value set is sealed to the control plane's key as it is read and reported in `needClaims`, never written in the clear to the ledger or a log. The retry, deadline, concurrency and bounds are the protocol's. A `pending` claim past 15 minutes since the first call for its current input — the claim wait, after which no deployment waits on it — is called every 10 minutes, its state and message those of its last call.
- **Restart:** the agent keeps, per claim, the digest of the input last answered and the instant of the first call for the current one; a restarted agent calls again every claim whose input differs, which the protocol's idempotency makes safe.
- **Scale to zero:** a call wakes a scaled-to-zero offering environment as any connection does; a cold start beyond the 30-second bound is an unknown outcome, sent again.

### Admission

The provisioner port's caller is authenticated by reach, so each driver admits it to the hosting agent alone and never routes it:

- **Docker and systemd:** the packet filter admits to a `telo.run/provisioner` port only connections from the host itself, where the agent runs; to the environment's other ports it admits, beside what it admits today, the environments in `admittedEnvironments`.
- **Kubernetes:** an environment's ingress policy admits to an app pod's `telo.run/provisioner` port only the agent pod of this install, by its install label, and to its other ports the namespaces of `admittedEnvironments`. Where the environment has a granted `Kubernetes.NamespaceAccess` need, the NetworkPolicy `others` selects every pod not labelled `workload=app` — those a provisioner makes, such as CloudNativePG's instances — and admits the namespace's own pods, the agent pod and the namespaces of `admittedEnvironments`; a provisioner's own NetworkPolicies widen it (`cnpg-provisioner`'s `postgres` admits its operator). An app namespace's `egress` admits the namespaces of the offering environments it claims from on this target, since `network.egressExcept` usually covers the cluster's own ranges. Session namespaces are never admitted: editor sessions receive no need values.
- **Host driver:** unisolated, as documented for that driver: any local program can call the port. The studio server's `postgres-provisioner` listens on loopback only.
- **`external`:** its address and its admission are the provisioner's own to make (`cnpg-provisioner`'s load balancer and NetworkPolicy admitting `externalSourceRanges`); the agent admits nothing for it.

### Grants and `Kubernetes.NamespaceAccess`

The Kubernetes driver supplies `Kubernetes.NamespaceAccess` in the environment's own namespace, with the grant the item carries: the ServiceAccount `app`, under which the environment's pods run with its token projected; the Role `app` holding exactly the rules the version asks, and the RoleBinding `app`. The need's fields are the in-cluster API server, the namespace, the cluster's CA certificate and the projected token's path. A version asking beyond its grant, or a rule naming a cluster-scoped resource (`<resource>[.<group>] is cluster-scoped; a namespace's access cannot grant it`), fails the deployment `need_grant_missing`. Revoking the grant takes the Role down at the next deployment. Off Kubernetes the need is unsupplied, as any need a host does not supply.

`<release>-namespace` gains `escalate` and `bind` on `roles`, so the agent can bind rules it does not hold itself only where `<release>-confinement` admits it: a Role or RoleBinding named `app` in an app namespace of this install. Confinement refuses the ServiceAccount `app` any create, update or delete of an object labelled `deploy.telo.run/machine`, so a provisioner cannot touch the agent's Services, NetworkPolicies, Secrets, Roles or RoleBindings; `cluster_rights` checks both, and that another install's agent can touch none of them.

### Claims (control plane)

The control plane implements the deploy protocol's claim rules. A claim's hosting target is its offering environment's. The control plane sends the `needClaim` item to that target's agent and adds the claimant to the offering environment's `admittedEnvironments` when both are on one target. A reported value set is checked against the claimant need's fields, sealed again for the claimant environment and recorded with its deployment as need values. Restores and adoption take claims as they take volumes. A claim on a target whose agent is revoked is deleted at once wherever it would wait for a `DELETE`; its absent item stays listed for the target, so an agent enrolled there again deletes it.

### Telo's provisioners

Both are `Telo.Application`s of this platform, `apps/postgres-provisioner` and `apps/cnpg-provisioner`, each a release unit of its own with its own version (from `0.1.0`), changelog and measured `requires.telo`, published to `oci://ghcr.io/telorun/<name>` and found on the hub like any application. They import Telo's modules by published ref and carry the Sustainable Use License. Each serves the protocol from an `Http.Api`; CI runs `telo-provisioner-conformance` against both.

- **`postgres-provisioner`** serves Docker, systemd and the host driver, as one application scaled to zero: its PostgreSQL server and its protocol port share the environment's seed, durable directory and network, so the superuser password is derived identically wherever it is read and nothing is copied between environments.
  - `targets:` start `server`, a `Process.Instance` supervising `postgres` from the build in its native directory `postgresql`, and `api`, the protocol's `Http.Server`. `initdb` is a `preStart` entry skipped once `PG_VERSION` exists, its superuser password from `superuser` written through `files`. `pg_hba.conf` ships as a module file and is written through `files` at every start, outside the data directory: the superuser with its password, every other role only to the database of its own name (`sameuser`) with a password, the rest rejected. The server listens on `listenAddresses`.
  - `PUT` creates the claim's role and the database it owns with `psql` from the same build at the local server, sets the role's password — the HKDF of `claimSecret` over the claim id, so nothing is stored — and revokes `CONNECT` from `PUBLIC`; a server still starting answers 202. `DELETE` drops the database `WITH (FORCE)`, then the role. `internal` is `postgresql://<role>:<password>@<host>:<port>/<database>` from `addresses.postgres`; there is no `external` set, since its build carries no certificate.
  - A release pins one PostgreSQL major. Data of another major stops the server with PostgreSQL's own refusal, shown in the environment's rollout; moving a major is a dump and restore into a new offering's claim, and minors move with a deployment.
- **`cnpg-provisioner`** serves Kubernetes. Its first boot target, run at every rollout and every activation, applies the `Cluster` `postgres` with `pg_hba` `hostssl sameuser all all scram-sha-256` followed by `host all all all reject`, the LoadBalancer `postgres-external` admitting only `externalSourceRanges` when they are set, and the NetworkPolicy `postgres` admitting `operatorNamespace` and those ranges. Then it serves the protocol.
  - `PUT` answers 202 with the Cluster's phase until it is `Ready`; then applies the claim's Secret, `DatabaseRole` and `Database` (reclaim `delete`, `vector` for `pgvector`, `postgis` for `postgis`), answering 202 with their status message until both are applied and, with an `external` set, the load balancer has an address. `DELETE` deletes the `Database`, the `DatabaseRole`, then the Secret, answering 202 until they are gone.
  - Everything it makes lives in its environment's namespace, the only place it has rights, so a `purge` of the environment removes it all.
  - `GET /v1/offering`'s `version` is the tag of `image`'s last path segment up to its first `-`. `internal` is `postgresql://<role>:<password>@postgres-rw.<namespace>.svc:5432/<database>?sslmode=require`; `external` names the load balancer's `ip`, or its `hostname`. `DatabaseRole` needs CloudNativePG 1.30 or later.

### Studio

- The need editor offers **Values** or **Offering**: the offerings the environment reaches, each with its version and features, and "Default" where one is preferred.
- The environment panel gets a **Need claims** section: offering, state, message, `deletesAt`, and Delete for admins.
- The host admin's **Need offerings** page lists offerings with their environment, target, type, version, features, availability and message; registers an environment and deletes an offering.
- An environment need of a granted kind shows the parameters its version asks and those granted, with Grant and Revoke for admins; Studio reads them from the protocol and names no need type.
- The project's deletion view lists `listProjectNeedClaims`.

### Documentation and release

- `docs/provisioners.md`: offerings, seeding and `TELO_CONTROL_PLANE_OFFERINGS`, grants, admission on each driver, protecting a provisioner's project, the claim wait, removing an offering and moving a database (dump and restore), the CloudNativePG floor; `docs/kubernetes.md`, `docs/machines.md`, `docs/self-hosting.md` and `docs/studio.md` link to it and gain what is theirs (the ServiceAccount `app` and confinement; the packet filter; the Compose and studio server's `postgres` offering; the Studio surfaces); `docs/environment-variables.md` lists `TELO_CONTROL_PLANE_OFFERINGS`.
- Each provisioner's README, its hub page: what it offers, every variable with its env and default, the objects it makes, `listenAddresses`, moving a major, the CloudNativePG floor.
- The agent protocol README; the agent's, control plane's and Studio's `CLAUDE.md`; the root `CLAUDE.md`'s units line lists both provisioner units.
- A fragment via `telo release add` for every released unit touched; both provisioners ship fragments on their own units.
- The Compose install's and studio server's default `source` name one published `postgres-provisioner` release, moved by hand once that release is published, and only to one of the same PostgreSQL major. A test resolves the default with the pinned CLI and holds that both name the same `source`, that its pin verifies, and that its offered version's major is the one the test states. A release that moves the major ships as a breaking change (`Added`) naming the dump-and-restore procedure.

### Verify

- **Product neutrality:** the agent's and control plane's code and data name no product and no module, except the Kubernetes driver supplying `Kubernetes.NamespaceAccess` and the install defaults.
- **A third-party provisioner:** an invented provisioner offering `Acme.QueueAccess`, deployed by reference and registered as an offering, makes and deletes claims on Docker, systemd, the host driver and the fake cluster with no agent or control-plane change.
- **Conformance:** `telo-provisioner-conformance` passes against both provisioners.
- **Seeding:** a fresh Compose install and a fresh studio server list offering `postgres` with nothing typed; deleting it does not bring it back at the next start; a pair with a wrong pin is logged naming it and seeds nothing.
- **Nothing runs at rest:** after the idle time, the seeded `postgres-provisioner` runs no instance; a claim call and a claimant's connection each wake it.
- **Admission:**
  - On Docker, systemd and the fake cluster, a claimant cannot connect to the provisioner port and can connect to `postgres`; a non-claimant environment can connect to neither; the agent reaches the provisioner port.
  - `createNeedOffering` on an environment routing its provisioner port is refused; a later deployment routing it fails `need_offering_port_routed`.
  - On the fake cluster with `network.egressExcept: [10.0.0.0/8, 169.254.169.254/32]`, a claimant namespace connects to the offering's CloudNativePG pods; another install's namespace, a session namespace and a non-claimant are refused.
- **Grants:** `cnpg-provisioner` without a grant fails `need_grant_missing` naming its rules; with one it deploys, and its pods' token reads and writes only what it asks, in its namespace only; a rule naming `nodes` fails with the cluster-scoped message; revoking the grant removes the Role at the next deployment; the ServiceAccount `app` is refused writes to objects labelled `deploy.telo.run/machine`; `cluster_rights` passes.
- **Calls:**
  - Killing the agent in the middle of a `PUT` leaves one database, and the claim becomes `ready`.
  - Two calls for one claim never overlap; at most 4 per offering run at once.
  - A provisioner answering 202 ends `ready` with no manual step; one answering 422 `need_unsupported` leaves the claim `failing` with its `detail`; one never answering gives at most 6 calls an hour once 15 minutes have passed.
  - A provisioner answering a value set missing a required field leaves the claim `failing` naming the field.
  - No ledger entry, journal, engine log or pod log holds a value set in the clear.
- **Kubernetes (fake cluster):** on a cluster without CloudNativePG, the provisioner's boot target fails with `ERR_KUBERNETES_KIND_NOT_SERVED`'s message and the offering never becomes available; installing it and redeploying makes it available. Raising `instances` and deploying reaches the Cluster; a claim stays `pending` with the `Database`'s status message until it is applied; deleting a claim deletes its `Database` before its `DatabaseRole`; a later app version asking `pgvector` adds `vector` to the existing `Database`; a load balancer reporting only a `hostname` gives an `external` URL with it; an `image` behind a registry port with a digest offers its tag's version. Purging the environment leaves no CloudNativePG object.
- **Kubernetes (live):** on kind with CloudNativePG at its floor, two installs each get their own `Cluster`; two claims' roles cannot connect to each other's databases; a role without TLS is refused; with `externalSourceRanges` set, an environment on a machine target claims through `external` and connects.
- **`postgres-provisioner`:** `initdb` runs once on an empty data directory, and a second boot and a supervised restart skip it; no file or log line holds the superuser password once the server runs; data of another major fails the rollout with PostgreSQL's refusal.
- **End to end:** an app declaring `DatabaseAccess` with no values deploys on the Compose install, on `telo-studio-server` and on a systemd machine, and connects; two environments cannot connect to each other's databases; on the host driver the offering is unreachable on a non-loopback address.
- **Lifecycle:** adding a second offering of the same type leaves every claimed environment redeploying unchanged; deleting an environment keeps its database until `deletesAt`, then it is dropped; `unsetNeed` before then reattaches the same data; a `purge` leaves no database; deleting an offering with claims, the environment holding an offering and draining its target are each refused; on a target whose agent is revoked, a detached claim deletes at once.
- **Codes:** each outcome and refusal code the deploy protocol defines for offerings, claims and grants is produced by its scenario against the control plane.
- **Studio:** the need editor chooses an offering; Need claims lists and deletes a detached claim; Need offerings registers and deletes one; an admin grants and revokes a need's rules.
- **Version skew:** a control plane with `needClaims` beside an agent without it lists no offering on that target and places no claim there; an agent reporting `needOfferings` to a control plane without the feature runs nothing for them.
- **Release:** the default-source test fails on an unpublished version, a wrong pin, another PostgreSQL major, or two defaults that differ; `telo release status` lists both provisioner units with their own versions.

## Decisions

- **Telo's provisioners are platform applications in release units of their own.** A provisioner changes with its product, so it releases alone, and the defaults pin it by digest as any host would. `packages/` loses: nothing links a provisioner.
- **`postgres-provisioner` is one application, scaled to zero,** not a server application and a protocol application. Separate environments have separate seeds, so the superuser password would be copied by hand at install and every rotation, and one environment has no private path to another. Scale to zero keeps it from running at rest.
- **Setup is a boot target, teardown is the environment's deletion.** `cnpg-provisioner` applies its Cluster at every rollout and activation, idempotently, and everything it makes lives in the one namespace its rights reach.
- **Every driver admits the provisioner port to the hosting agent only,** by the means it already isolates environments with, so no token is needed; claimants reach the other ports through `admittedEnvironments`, derived from claims.
- **The Kubernetes grant is one ServiceAccount and Role named `app` per environment,** since `Kubernetes.NamespaceAccess` is one per application, and confinement keeps it off the agent's own objects. `escalate` and `bind` are bounded by confinement to that one name in app namespaces.
- **Seeding happens once per store**, recorded when done, so an admin's deletion stands; seeding on every start loses: a deleted offering would come back.
- **Values always travel sealed through the control plane**, even on the hosting target: one path for rollouts, restores, adoption and drains.
- **A claim gets 15 minutes before its deployment's rollout deadline starts**, because a first claim fetches a build or an image and makes a server, which takes longer than an instance's start.
- **Revoking an agent is the statement that a target will never answer,** so a claim on a target with no agent is deleted without waiting for a `DELETE`.
- **Delete at `deletesAt`, and at once on `purge`.** The 30 days are the safety window, as for volumes; only an explicit deletion is audited (`need_claim.deleted`).
- **Isolation is by construction:** one role and database per claim, named from its random id; `pg_hba` written by the provisioner (`sameuser`, and on CloudNativePG a closing `reject`, since it appends a catch-all after custom lines); network admission per claim on every driver; the agent's own objects out of a provisioner's reach.
- **`listenAddresses` defaults to `*`, and the studio server sets `localhost`.** Docker, systemd and Kubernetes give an environment its own network; the host driver shares the machine's.
- **Claim passwords are derived, not stored.** HKDF of the provisioner's generated key over the claim id keeps `PUT` repeatable with no state, and on CloudNativePG it requires `DatabaseRole`, so the floor is 1.30.
- **No per-role connection limit:** a default cap breaks any app running two replicas of the module's pool of 20, and a cap reserves nothing of the server's `max_connections`.

## Examples

### Local Compose install and the studio server

Before, the Compose install's control plane has no offering. After, it runs with:

```sh
TELO_CONTROL_PLANE_OFFERINGS=postgres=oci://ghcr.io/telorun/postgres-provisioner@0.1.0#sha256-CExePjcX_0ZW9DICDcoMe-zy3v1SUh5qCc3s1HZRI6k
```

and an app needing a database deploys with nothing set by hand:

```console
$ telo deploy offerings list
OFFERING  ENVIRONMENT                             TARGET  TYPE                     VERSION  FEATURES  AVAILABLE
postgres  offerings/postgres-provisioner/default  local   postgres/DatabaseAccess  17.2.0   -         yes

$ telo deploy shop --env local
local: claim for db on offering postgres is pending (the database system is starting up)
local: deployed 1.0.0 (db supplied by offering postgres)
```

### `postgres-provisioner`

`pg_hba.conf`, `sql/create-claim.sql` and `sql/drop-claim.sql` ship beside the manifest. The create script reads the role and password with `\getenv`, creates the role `WHERE NOT EXISTS`, sets its password, creates its database `WHERE NOT EXISTS` and revokes `CONNECT` from `PUBLIC`, each through `format('%I' / '%L')` and `\gexec`. The drop script drops the database `WITH (FORCE)` and then the role, both `IF EXISTS`.

```yaml
kind: Telo.Application
metadata:
  name: PostgresProvisioner
  version: 0.1.0
  purpose: solution
  description: >-
    Gives a host's applications their own PostgreSQL databases on a server the host runs
    itself, with nothing set up by hand: one database and one login role per claim,
    reachable only from the claim's environment and dropped when the claim is removed.
imports:
  Http: oci://ghcr.io/telorun/http-server@0.49.0
  Process: oci://ghcr.io/telorun/process@0.1.0
  Shell: oci://ghcr.io/telorun/shell@0.13.4
  Crypto: oci://ghcr.io/telorun/crypto@0.2.3
  Postgres: oci://ghcr.io/telorun/postgres@0.15.0
variables:
  listenAddresses: { env: POSTGRES_LISTEN_ADDRESSES, type: string, default: "*" }
needs:
  data: { kind: Telo.DurableDirectory, parameters: { size: 10Gi } }
  superuser:
    kind: Telo.GeneratedPassword
    parameters:
      length: 32
      characterSets: [{ characters: ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 }]
  claimSecret: { kind: Telo.GeneratedSecretKey, parameters: { bytes: 32, encoding: base64url } }
ports:
  postgres: { env: PGPORT, protocol: postgresql, exposure: network }
  provisioner: { env: PROVISIONER_PORT, protocol: telo.run/provisioner, transport: tcp, exposure: network }
native:
  - { name: postgresql, entry: directory, format: program, os: linux, arch: amd64, libc: gnu, path: ./native/linux-amd64-gnu }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: amd64, libc: musl, path: ./native/linux-amd64-musl }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: arm64, libc: gnu, path: ./native/linux-arm64-gnu }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: arm64, libc: musl, path: ./native/linux-arm64-musl }
  - { name: postgresql, entry: directory, format: program, os: darwin, arch: amd64, path: ./native/darwin-amd64 }
  - { name: postgresql, entry: directory, format: program, os: darwin, arch: arm64, path: ./native/darwin-arm64 }
  - { name: postgresql, entry: directory, format: program, os: windows, arch: amd64, path: ./native/windows-amd64 }
targets:
  - !ref server
  - !ref api
---
kind: Process.Instance
metadata: { name: server }
program: !module-path { native: postgresql, path: bin/postgres }
env:
  PGDATA: !cel "string(resources.data.path.joinPath('pgdata'))"
files:
  password: { content: !cel "resources.superuser.password" }
  hba: { content: !include-text pg_hba.conf }
preStart:
  - name: initialize
    program: !module-path { native: postgresql, path: bin/initdb }
    args:
      - --username=postgres
      - --auth=scram-sha-256
      - !interpolate "--pwfile=${{ files.password }}"
    creates: !cel "resources.data.path.joinPath('pgdata/PG_VERSION')"
args:
  - -c
  - !interpolate "listen_addresses=${{ variables.listenAddresses }}"
  - -c
  - !interpolate "port=${{ ports.postgres }}"
  - -c
  - !interpolate "hba_file=${{ files.hba }}"
ports:
  postgres: !cel "ports.postgres"
restart: { policy: always }
stop: { signal: INT, grace: 30s }
---
kind: Http.Server
metadata: { name: api }
listen:
  port: !cel "ports.provisioner"
mounts:
  - path: /v1
    mount: !ref protocol
---
kind: Http.Api
metadata: { name: protocol }
routes:
  - request: { path: /offering, method: GET }
    handler:
      kind: Telo.Value
      value:
        type: { module: oci://ghcr.io/telorun/postgres, name: DatabaseAccess }
        version: 17.2.0
        features: []
        external: false
    returns:
      - status: 200
        content: { application/json: { body: !cel "result" } }
  - request: { path: "/claims/{claimId}", method: PUT }
    handler:
      kind: Telo.Sequence
      steps:
        - name: password
          invoke: { kind: Crypto.DeriveKey }
          inputs:
            secret: !cel "resources.claimSecret.key"
            info: !cel "request.params.claimId"
            length: 24
            encoding: base64url
        - name: create
          invoke: { kind: Shell.Command, host: !ref local }
          inputs:
            command: !module-path { native: postgresql, path: bin/psql }
            args: [--set=ON_ERROR_STOP=1, --no-align, --tuples-only, --file=-]
            env:
              PGHOST: localhost
              PGPORT: !cel "string(ports.postgres)"
              PGUSER: postgres
              PGPASSWORD: !cel "resources.superuser.password"
              CLAIM_ROLE: !cel "request.body.claim.name"
              CLAIM_PASSWORD: !cel "steps.password.result.key"
            stdin: !include-text sql/create-claim.sql
      outputs:
        exitCode: !cel "steps.create.result.exitCode"
        stderr: !cel "steps.create.result.stderr"
        values:
          internal:
            url: !interpolate "postgresql://${{ request.body.claim.name }}:${{ steps.password.result.key }}@${{ request.body.addresses.postgres.host }}:${{ request.body.addresses.postgres.port }}/${{ request.body.claim.name }}"
          external: null
    returns:
      - when: !cel "result.exitCode != 0"
        status: 202
        headers: { Retry-After: "5" }
        content: { application/json: { body: { message: !cel "result.stderr" } } }
      - status: 200
        content: { application/json: { body: !cel "result.values" } }
  - request: { path: "/claims/{claimId}", method: DELETE }
    handler:
      kind: Shell.Command
      host: !ref local
    inputs:
      command: !module-path { native: postgresql, path: bin/psql }
      args: [--set=ON_ERROR_STOP=1, --no-align, --tuples-only, --file=-]
      env:
        PGHOST: localhost
        PGPORT: !cel "string(ports.postgres)"
        PGUSER: postgres
        PGPASSWORD: !cel "resources.superuser.password"
        CLAIM_ROLE: !cel "'c' + request.params.claimId.substring(4)"
      stdin: !include-text sql/drop-claim.sql
    returns:
      - when: !cel "result.exitCode != 0"
        status: 202
        headers: { Retry-After: "5" }
        content: { application/json: { body: { message: !cel "result.stderr" } } }
      - status: 204
---
kind: Shell.LocalHost
metadata: { name: local }
```

### `cnpg-provisioner` on Kubernetes

The admin deploys it into a protected project, grants its rules and registers it (`telo deploy needs grant cnpg-provisioner access --env production`, then `telo deploy offerings create postgres --app cnpg-provisioner --env production`). A second control plane in the same cluster does the same with its own install; its Cluster lives in its own environment's namespace.

```yaml
kind: Telo.Application
metadata:
  name: CnpgProvisioner
  version: 0.1.0
  purpose: solution
  description: >-
    Gives the applications of a Kubernetes host their own PostgreSQL databases on a
    CloudNativePG cluster it makes and keeps: one database and one login role per claim,
    TLS required, reachable from claim environments and optionally from listed addresses.
imports:
  Http: oci://ghcr.io/telorun/http-server@0.49.0
  Kubernetes: oci://ghcr.io/telorun/kubernetes@0.1.0
  Crypto: oci://ghcr.io/telorun/crypto@0.2.3
  Postgres: oci://ghcr.io/telorun/postgres@0.15.0
variables:
  image:
    env: CNPG_IMAGE
    type: string
    pattern: "^([^/@]+/)*[^/:@]+:[0-9]+(\\.[0-9]+)*(-[A-Za-z0-9._-]+)?(@sha256:[0-9a-f]{64})?$"
  instances: { env: CNPG_INSTANCES, type: integer, minimum: 1, default: 1 }
  storageSize: { env: CNPG_STORAGE_SIZE, type: string, default: 10Gi }
  storageClass: { env: CNPG_STORAGE_CLASS, type: string, default: "" }
  features: { env: CNPG_FEATURES, type: array, items: { enum: [pgvector, postgis] }, default: [] }
  externalSourceRanges: { env: CNPG_EXTERNAL_SOURCE_RANGES, type: array, items: { type: string }, default: [] }
  operatorNamespace: { env: CNPG_OPERATOR_NAMESPACE, type: string, default: cnpg-system }
needs:
  access:
    kind: Kubernetes.NamespaceAccess
    parameters:
      rules:
        - { apiGroups: [postgresql.cnpg.io], resources: [clusters, databases, databaseroles], verbs: [get, create, patch, delete] }
        - { apiGroups: [""], resources: [secrets, services], verbs: [get, create, patch, delete] }
        - { apiGroups: [networking.k8s.io], resources: [networkpolicies], verbs: [get, create, patch, delete] }
  claimSecret: { kind: Telo.GeneratedSecretKey, parameters: { bytes: 32, encoding: base64url } }
ports:
  provisioner: { env: PROVISIONER_PORT, protocol: telo.run/provisioner, transport: tcp, exposure: network }
targets:
  - kind: Telo.Sequence
    steps:
      - name: cluster
        invoke: { kind: Kubernetes.Apply, cluster: !ref kube }
        inputs:
          object:
            apiVersion: postgresql.cnpg.io/v1
            kind: Cluster
            metadata: { name: postgres }
            spec:
              instances: !cel "variables.instances"
              imageName: !cel "variables.image"
              storage: !cel >-
                {'size': variables.storageSize, ?'storageClass': variables.storageClass == '' ? optional.none() : optional.of(variables.storageClass)}
              postgresql:
                pg_hba: [hostssl sameuser all all scram-sha-256, host all all all reject]
              managed: !cel >-
                size(variables.externalSourceRanges) == 0 ? {} : {'services': {'additional': [{
                  'selectorType': 'rw',
                  'serviceTemplate': {
                    'metadata': {'name': 'postgres-external'},
                    'spec': {'type': 'LoadBalancer', 'loadBalancerSourceRanges': variables.externalSourceRanges}}}]}}
      - name: admission
        invoke: { kind: Kubernetes.Apply, cluster: !ref kube }
        inputs:
          object:
            apiVersion: networking.k8s.io/v1
            kind: NetworkPolicy
            metadata: { name: postgres }
            spec:
              podSelector: { matchLabels: { cnpg.io/cluster: postgres } }
              policyTypes: [Ingress]
              ingress: !cel >-
                [{'from': [{'namespaceSelector': {'matchLabels': {'kubernetes.io/metadata.name': variables.operatorNamespace}}}]}]
                + (size(variables.externalSourceRanges) == 0 ? [] : [{
                    'from': variables.externalSourceRanges.map(r, {'ipBlock': {'cidr': r}}),
                    'ports': [{'port': 5432}]}])
  - !ref api
---
kind: Kubernetes.Cluster
metadata: { name: kube }
access: !ref access
---
kind: Http.Server
metadata: { name: api }
listen:
  port: !cel "ports.provisioner"
mounts:
  - path: /v1
    mount: !ref protocol
---
kind: Http.Api
metadata: { name: protocol }
routes:
  - request: { path: /offering, method: GET }
    handler:
      kind: Telo.Value
      value:
        type: { module: oci://ghcr.io/telorun/postgres, name: DatabaseAccess }
        version: !cel >-
          cel.bind(segments, variables.image.split('@')[0].split('/'),
            segments[size(segments) - 1].split(':')[1].split('-')[0])
        features: !cel "variables.features"
        external: !cel "size(variables.externalSourceRanges) > 0"
    returns:
      - status: 200
        content: { application/json: { body: !cel "result" } }
  - request: { path: "/claims/{claimId}", method: PUT }
    handler:
      kind: Telo.Sequence
      steps:
        - name: cluster
          invoke: { kind: Kubernetes.Get, cluster: !ref kube }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: Cluster, name: postgres }
        - name: password
          invoke: { kind: Crypto.DeriveKey }
          inputs:
            secret: !cel "resources.claimSecret.key"
            info: !cel "request.params.claimId"
            length: 24
            encoding: base64url
        - name: credentials
          invoke: { kind: Kubernetes.Apply, cluster: !ref kube }
          inputs:
            object:
              apiVersion: v1
              kind: Secret
              metadata: { name: !interpolate "${{ request.body.claim.name }}-credentials" }
              type: kubernetes.io/basic-auth
              stringData:
                username: !cel "request.body.claim.name"
                password: !cel "steps.password.result.key"
        - name: role
          invoke: { kind: Kubernetes.Apply, cluster: !ref kube }
          inputs:
            object:
              apiVersion: postgresql.cnpg.io/v1
              kind: DatabaseRole
              metadata: { name: !cel "request.body.claim.name" }
              spec:
                cluster: { name: postgres }
                name: !cel "request.body.claim.name"
                login: true
                passwordSecret: { name: !interpolate "${{ request.body.claim.name }}-credentials" }
                databaseRoleReclaimPolicy: delete
        - name: database
          invoke: { kind: Kubernetes.Apply, cluster: !ref kube }
          inputs:
            object:
              apiVersion: postgresql.cnpg.io/v1
              kind: Database
              metadata: { name: !cel "request.body.claim.name" }
              spec:
                cluster: { name: postgres }
                name: !cel "request.body.claim.name"
                owner: !cel "request.body.claim.name"
                databaseReclaimPolicy: delete
                extensions: !cel "request.body.need.features.map(f, {'name': f == 'pgvector' ? 'vector' : f, 'ensure': 'present'})"
        - name: externalService
          invoke: { kind: Kubernetes.Get, cluster: !ref kube }
          inputs: { apiVersion: v1, kind: Service, name: postgres-external }
      outputs:
        pending: !cel >-
          !steps.cluster.result.object.?status.?conditions.orValue([]).exists(c, c.type == 'Ready' && c.status == 'True')
          || !(steps.role.result.object.?status.?applied.orValue(false) && steps.database.result.object.?status.?applied.orValue(false))
          || (size(variables.externalSourceRanges) > 0
            && !steps.externalService.result.object.?status.?loadBalancer.?ingress[?0].hasValue())
        message: !cel >-
          steps.cluster.result.object.?status.?phase.orValue(
            steps.database.result.object.?status.?message.orValue('the database is being made'))
        values:
          internal:
            url: !interpolate "postgresql://${{ request.body.claim.name }}:${{ steps.password.result.key }}@postgres-rw.${{ resources.access.namespace }}.svc:5432/${{ request.body.claim.name }}?sslmode=require"
          external: !cel >-
            size(variables.externalSourceRanges) == 0 ? null : cel.bind(i,
              steps.externalService.result.object.?status.?loadBalancer.?ingress[?0].orValue({}),
              {'url': 'postgresql://' + request.body.claim.name + ':' + steps.password.result.key + '@'
                + (has(i.ip) ? i.ip : i.hostname) + ':5432/' + request.body.claim.name + '?sslmode=require'})
    returns:
      - when: !cel "result.pending"
        status: 202
        headers: { Retry-After: "10" }
        content: { application/json: { body: { message: !cel "result.message" } } }
      - status: 200
        content: { application/json: { body: !cel "result.values" } }
  - request: { path: "/claims/{claimId}", method: DELETE }
    handler:
      kind: Telo.Sequence
      steps:
        - name: database
          invoke: { kind: Kubernetes.Delete, cluster: !ref kube }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: Database, name: !cel "'c' + request.params.claimId.substring(4)" }
        - name: role
          invoke: { kind: Kubernetes.Delete, cluster: !ref kube }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: DatabaseRole, name: !cel "'c' + request.params.claimId.substring(4)" }
        - name: credentials
          invoke: { kind: Kubernetes.Delete, cluster: !ref kube }
          inputs: { apiVersion: v1, kind: Secret, name: !interpolate "c${{ request.params.claimId.substring(4) }}-credentials" }
    returns:
      - status: 204
```

### Between control plane and agent

The offering environment's item, and the facts its agent reports after a rollout:

```json
{ "environmentId": "env_cnpg_prod", "needOfferingId": "nof_7c2m1", "admittedEnvironments": ["env_prod", "env_staging"],
  "grants": { "access": { "rules": [
    { "apiGroups": ["postgresql.cnpg.io"], "resources": ["clusters", "databases", "databaseroles"], "verbs": ["get", "create", "patch", "delete"] },
    { "apiGroups": [""], "resources": ["secrets", "services"], "verbs": ["get", "create", "patch", "delete"] },
    { "apiGroups": ["networking.k8s.io"], "resources": ["networkpolicies"], "verbs": ["get", "create", "patch", "delete"] } ] } } }
```

```json
{ "needOfferings": [ { "needOfferingId": "nof_7c2m1", "type": { "module": "oci://ghcr.io/telorun/postgres", "name": "DatabaseAccess" }, "version": "17.2.0", "features": ["pgvector"], "external": true, "message": null } ] }
```

The desired item for one claim, and the agent's reports once bound and while pending:

```json
{ "state": "present", "kind": "needClaim", "needClaimId": "clm_8f3k2", "generation": 3, "offeringEnvironmentId": "env_cnpg_prod",
  "claim": { "id": "clm_8f3k2", "name": "c8f3k2" }, "need": { "path": "db", "version": ">=16.0.0", "features": ["pgvector"], "parameters": {} } }
```

```json
{ "needClaimId": "clm_8f3k2", "generation": 3, "state": "ready", "message": null, "internal": "AQx3m0Zk1Rr8vYb2qLc9TfWnGs4hEoPd7uJa6KiXy5NtB", "external": "AQp7Lw2Nc5Xe9Hr1sDk4VmQa8YtGz3BuJo6FiRn0TbW" }
```

```json
{ "needClaimId": "clm_4d7q1", "generation": 1, "state": "pending", "message": "Setting up primary", "internal": null, "external": null }
```
