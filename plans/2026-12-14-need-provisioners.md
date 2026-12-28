---
status: in-progress
priority: high
depends-on: []
packages: [apps/agent, apps/control-plane, apps/studio-server, apps/studio, provisioners/postgres, provisioners/cnpg, packages/agent-protocol, docs]
refinement: ready
tracking: feat/need-offerings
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

- Application `postgres-provisioner` (`provisioners/postgres`, published as `oci://ghcr.io/telorun/provisioners/postgres`, `metadata.name: PostgresProvisioner`): offers `Postgres.DatabaseAccess` at its build's PostgreSQL version, with no features and no `external`; variables `listenAddress` (env `LISTEN_ADDRESS`, default `0.0.0.0`, where both its ports listen) and `maxConnections` (env `POSTGRES_MAX_CONNECTIONS`, minimum 20, default 40); needs `data` (`Telo.DurableDirectory`), `superuser` (`Telo.GeneratedPassword`), `claimSecret` (`Telo.GeneratedSecretKey`); ports `postgres` (env `PGPORT`) and `provisioner` (env `PROVISIONER_PORT`); native directory `postgresql` for linux amd64 and arm64 (gnu and musl), darwin amd64 and arm64, windows amd64 and arm64.
- Application `cnpg-provisioner` (`provisioners/cnpg`, published as `oci://ghcr.io/telorun/provisioners/cnpg`, `metadata.name: CnpgProvisioner`): offers `Postgres.DatabaseAccess` at `image`'s tag version in three segments, with `features`, and `external` when `externalSourceRanges` is not empty; variables `image` (required, env `CNPG_IMAGE`), `instances` (env `CNPG_INSTANCES`, minimum 1, default 1), `maxConnections` (env `CNPG_MAX_CONNECTIONS`, minimum 20, default 200), `memory` (env `CNPG_MEMORY`, default `1Gi`, both requested and the limit), `storageSize` (env `CNPG_STORAGE_SIZE`, default `10Gi`), `storageClass` (env `CNPG_STORAGE_CLASS`, empty for the cluster's default), `features` (env `CNPG_FEATURES`, `pgvector` | `postgis`), `externalSourceRanges` (env `CNPG_EXTERNAL_SOURCE_RANGES`, default empty), `operatorNamespace` (env `CNPG_OPERATOR_NAMESPACE`, default `cnpg-system`); needs `access` (`Kubernetes.NamespaceAccess`) and `claimSecret`; port `provisioner`; in its environment's namespace the `Cluster` `postgres`, the NetworkPolicy `postgres`, with `externalSourceRanges` the LoadBalancer Service `postgres-external`, and per claim a `Database`, a `DatabaseRole` (both named by the claim id) and the Secret `<claim id>-credentials`.
- `TELO_CONTROL_PLANE_SEED_OFFERINGS` — control-plane setting: comma-separated `<name>=<source>` pairs, `<source>` being `oci://<repository>@<version>#sha256-<digest>`; each name is seeded once per store. A new install writes it; an upgrade does not.
- Project `default` with stage `production` — made by the seeding in a store that has no project.
- Target setting `namespaceAccess.allowedProjectIds` of the `kubernetes` driver — the projects whose environments are given `Kubernetes.NamespaceAccess`; left out, none.
- Agent protocol: environment item members `projectId`, `needOfferingId` (the offering registered on the environment) and, on its deployment, `needClaimIds` (need path to claim id); desired item kind `needClaim` (`needClaimId`, `generation`, `attempt`, `offeringEnvironmentId`, `claimantEnvironmentId`, `need`); observed `needClaims` (`state` being `pending`, `ready`, `failing`, `deleting` or `absent`, `message`, sealed value sets `internal` / `external`, and `relation` and `held` as other items have) and `needOfferings` (per offering environment, `needOfferingId`, `type`, `version`, `features`, `external`, `message`); `facts.suppliedNeeds` (`type`, `label`, `projectsSetting`); feature `needClaims`.
- Docker: one container per offering environment, its name ending in `claim-relay`, and the host name `offering-<16 hex>.internal` it answers to in claimants' networks.
- Kubernetes, in an environment's namespace: with namespace access, the ServiceAccount, Role and RoleBinding `app`, its pods running under it, and the NetworkPolicy `provisioned`; with an offering, the NetworkPolicy `offering`.
- Studio: the need editor's choice **Values** / **Offering**; the environment panel's **Need claims** section; the host admin's **Need offerings** dialog, opened in the Deployments tab.
- `docs/need-offerings.md`.

**Changed**

- Compose install — `control-plane.sh` writes `TELO_CONTROL_PLANE_SEED_OFFERINGS=postgres=oci://ghcr.io/telorun/provisioners/postgres@<version>#sha256-<digest>` to `/opt/telo-control-plane/.env` when neither that file nor a store (`/var/lib/telo-control-plane/db/control-plane.sqlite`) exists, and leaves it out with `--bundle`; `telo-control-plane restore` removes the line; `compose.yaml` passes it to the control plane.
- `telo-studio-server` — a new root seeds the same `postgres` offering, its environment's variable `LISTEN_ADDRESS` set to `127.0.0.1`.
- `facts.driver.settingsSchema` of the `kubernetes` driver — its own: the shared settings and `namespaceAccess`.
- Service addresses — in an environment holding an offering, also given to its unrouted `exposure: network` ports, the provisioner port excepted.
- Host driver — an environment that writes alone (one with a durable directory) keeps its port numbers from one version to the next, by port name.
- Docker and systemd — every instance has a generated `/etc/passwd` and `/etc/group` naming its user `telo`.
- An app namespace's NetworkPolicy `egress` — also admits the namespaces of the offerings on the same target it holds a claim on and, with namespace access, the API server's ports.
- Chart role `<release>-namespace` — gains `serviceaccounts`, `roles` and `rolebindings`, with `escalate` and `bind` on `roles`; the agent also reads the EndpointSlices of the Service `kubernetes`; `<release>-confinement` admits those kinds only named `app` in an app namespace of this install, and holds the account `app` of those namespaces to what it holds the agent to beyond its namespace; `cluster_rights` checks each.
- Kubernetes, in the release namespace: a NetworkPolicy `<release>-offering-<16 hex>` per offering, admitting its claimants to the agent's pod at its ports, so that a sleeping offering is woken; the agent's right to write them (`networkpolicies` in the chart's Role `<release>`), bounded by `<release>-confinement`; `kubernetes.claimantPortRange` in the agent's configuration, `10000-19999`, rendered by the chart with no value of its own.

**Removed**

None.

## Vocabulary

None. Net count 0.

## Impact

**Performance:** on Docker, the Compose install included, every byte between an app and its database passes a relay process; on Kubernetes and systemd nothing is added to a path in use; only the first deployment of a need waits for its claim, up to 15 minutes, a first claim fetching an image and making a server; a new Compose or studio server install keeps one idle PostgreSQL and one Telo process running, claiming the default 512 MiB.
**Complexity:** a protocol client in the agent with per-claim reconcile and retry; claimant addresses on every driver, with a relay container on Docker and a second kind of admission on systemd; ServiceAccounts, Roles and two more policies on Kubernetes; offerings and claims in the control plane twinning volumes; a seeding step; one release check; three Studio surfaces; two provisioner applications in release units of their own, one with eight PostgreSQL builds re-pinned by hand about four times a year.

## Solution

**Built:** the first of the *Two changes*, without `postgres-provisioner`. **Open:** `postgres-provisioner` with what its README and `docs/need-offerings.md` say of it, once a telo release holds the `.exe` rule below; then the second change.

**Waits on** the telo release carrying the telo half (`plans/2026-12-14-need-provisioners.md` in telorun/telo: the provisioner protocol and its Rust crate, the deploy protocol's offerings and claims, the CLI, `native:` `entry: directory`, `!native-path`, and the `kubernetes` and `process` modules), pinned in `telo/`. That release must also hold one rule telorun/telo does not have yet: for an `os: windows` directory entry, a `!native-path` naming no file finds the same name with `.exe`; without it `postgres-provisioner` never starts on Windows, and no manifest can name the file for every system. Setting the default `source` (the second change below) also waits on a later telo release in which `telo deploy <path>` neither asks for nor warns about a required need that an entry of `Environment.needOfferings` covers or an attached claim supplies, and saves no empty need value; today it asks, and what is typed beats the offering. The rules of offerings, claims and the provisioner protocol are the telo half's; this plan implements them and adds what only the platform knows.

### Offerings in the control plane

A provisioner is deployed like any app, into any project; a host admin registers its environment as an offering (`createNeedOffering`). The docs advise keeping provisioners in a project whose stage is protected, since its deployers decide what the provisioner runs.

The control plane marks the environment's item with `needOfferingId`. The hosting agent reads `GET /v1/offering` when the member appears and after each rollout, and reports the answer, or the failure, in `needOfferings`; the control plane records it as the offering's facts.

### Seeding

**Only a new install asks for it**, since a store cannot tell that it is new: `control-plane.sh` through `TELO_CONTROL_PLANE_SEED_OFFERINGS`, written when there is neither an `.env` nor a store, so not at a reinstall over a kept store, and `telo-studio-server` in the transaction that makes its local target. Each writes a record per name: the name, the source, variables, the environment and whether it is done. The setting has no variables; the studio server's record has `LISTEN_ADDRESS: 127.0.0.1`, since the host driver shares the machine's network. A restore removes the line, since the restored store may never have asked. An operator of an upgraded install who wants it adds the line.

A step of the control plane's 15-second maintenance round, under a lease, takes each record not done once a target is enrolled, a final telo release is known and the source's manifest can be read, asked once a minute, so a first start without network waits for it. In one transaction it makes an app named after the last segment of the source's repository, as `telo deploy oci://…` names it (`postgres`), its environment and **one** deployment of the pinned version on the newest final telo release the control plane knows, never a candidate, since later deployments keep it; and records the environment. Once the environment's current version is healthy, a second transaction makes the offering and marks the record done. So a kill leaves all or nothing, and nothing is looked up by name.

- **The project** is the store's only one, in its default stage; one that never had a stage, as when it was made before any machine enrolled, is given `production` in the same transaction, as creating a project does; with none, `default` is made with it. Where a stage is made, it runs on the default placement, else on the only target that takes the project. The offering is open to that project alone, since whoever may deploy to it decides what the provisioner runs. A project of its own loses: the CLI and Studio use the only project there is, so a first app would land in it or be refused until one is named.
- **A refusal ends it:** several projects, no default stage in a project that has or had stages, no target to choose, a target that does not take the project, an app of that source or name, a taken offering name. What only a person can change is never waited for. The record is marked done, and one warning gives the reason and the address of the docs section on doing it by hand.
- **A failed deployment is not repeated.** One warning names the deployment and the docs section on deploying it again; the offering then appears by itself when the environment is healthy.
- A deleted app or environment marks the record done, so neither it nor a deleted offering comes back.
- An install from a bundle seeds nothing, its bundle holding no provisioner. The docs give the ways on: a source in one's own registry, or values set by hand.
- The control plane never updates a seeded provisioner. A newer one, PostgreSQL security minors included, is the admin's ordinary `telo deploy`, which restarts the server; the docs and the provisioner's README give the command, with `--name`, since a project may hold a second server from the same source, and `--telo`, since without it the environment stays on the telo of its first day and a newer provisioner may need a newer one.

### Calling the protocol (agent)

The agent of the target hosting an offering's environment is its only caller, and calls the provisioner port on the instance itself.

- **Claims:** a `needClaim` item is a `PUT /v1/claims/{claimId}`, `claimId` being `needClaimId` without `clm_`, with the item's `need` and the offering's `addresses`, the same for every claim, a detached one included; an absent item is a `DELETE`. When a call is made, its retry, deadline and bounds are the protocol's.
- **Values** are sealed to the control plane's key as they are read and reported in `needClaims`, never written in the clear to the ledger or a log.
- **Restart:** the agent keeps per claim the digest of the request last answered 200 and the offering deployment it was made after, recorded only once the control plane has answered the report carrying the values. A kill before that repeats the call, which the protocol's idempotency makes safe; after it, a restart calls no ready claim. A full report the control plane asks for (`resendAll`) forgets these records, so every present claim is called once more and answers the same values.

### Reaching an offering

In an environment holding an offering, every `exposure: network` port but the provisioner port gets an address that stays the same for the life of the environment, with the host driver's exception below. It is what `addresses` carries, and only claimants reach it: the environments on this target that the offering's present `needClaim` items name in `claimantEnvironmentId`. The provisioner port gets none: reach is its only authentication, so the agent alone calls it, on the instance.

| Driver | Where claimants connect | What admits them |
|---|---|---|
| systemd | the environment's service address, a service port kept by port name | the packet filter translates and accepts exactly those claimant ranges and ports |
| Docker | the name `offering-<16 hex>.internal`, derived from the offering's environment, and the declared port | the relay answers to the name in each claimant's network; it joins the offering's network and each claimant's, and forwards the claimant ports only |
| Kubernetes | the Service `app`, an entry per port | the NetworkPolicies below |
| host | `127.0.0.1` and the port's number | nothing: the driver isolates nothing, as documented |

- **Docker's relay** is one container per offering environment, running a hidden command of the agent's image, pinned in the run record. Its forwarding table is a file the agent writes, so it outlives an agent restart. It joins a claimant's network before the first instance using the claim starts, at an instance address the claimant's run record reserves, and leaves before the network is removed. A name, not an address per claimant: a claim is made before its claimant's first network exists. The relay exists because Docker drops traffic between networks whatever another table accepts, and joining claimants to the offering's network would let them reach the provisioner port.
- **Host driver:** an environment that writes alone keeps its port numbers across versions, since its old instance ends before the new one starts. A number another program took meanwhile is replaced, and claims bind again. A provisioner with no durable directory overlaps two instances and so gets new numbers at each deployment; its claims bind again and its claimants are redeployed.
- **Third-party provisioners on the host driver** must listen on loopback themselves, as the provisioner protocol requires; the docs tell the admin to register only one that has a variable for it.
- **`external`** is the provisioner's own to make and admit; the agent admits nothing for it.
- **Scale to zero** (`plans/2026-12-23-scale-to-zero.md`): whichever of the two plans is implemented second makes the activator hold every port given an address here and wake on the agent's calls and on a claimant's connection.

### Kubernetes

**Policies.** The agent admits what the platform knows; a provisioner's own NetworkPolicy adds its product's peers.

| Policy | Exists | Selects | Admits |
|---|---|---|---|
| `offering` | with an offering | the app's pods | in: the agent's pod to the provisioner port, claimants' namespaces to the other network ports |
| `provisioned` | with namespace access | every pod without the label `deploy.telo.run/machine`, those a provisioner makes | in: the own namespace and claimants' namespaces; out: DNS, the own namespace, the API server |
| `egress` | always | the app's pods | gains the claimed offerings' namespaces on this target, the agent's pod for a claimant and, with namespace access, the API server |

The API server is admitted by port with no peer (the Service `kubernetes`'s port and its endpoints' port), since network plugins disagree on whether an address range matches it. Those pods therefore reach any address on those ports, `network.egressExcept` included; the docs say so. Session namespaces are never admitted: editor sessions receive no need values.

**Namespace access.** The driver supplies `Kubernetes.NamespaceAccess` to environments of the projects listed in the target's `namespaceAccess.allowedProjectIds`, in the environment's own namespace: the ServiceAccount `app` with its token projected, the Role `app` holding exactly the rules the version asks, the RoleBinding `app`, and the need's fields.

- The agent reports `facts.suppliedNeeds`: the need type, a label for messages and the path of the setting listing the projects. The control plane reads the setting there, so it names no need type itself. An unlisted project's deployment fails `inputs_missing` with `target <target> does not allow <label> for project <project>`. The agent judges the same setting by the item's `projectId`.
- Withdrawing a project removes the Role and RoleBinding at once. Pods keep running and their API calls answer 403; `provisioned` stays until the running version no longer asks for the need or the environment is deleted, so databases already made keep serving. New claims stay pending until the project is listed again.
- The agent holds `escalate` and `bind` because it does not hold the rules it grants; confinement bounds them to objects named `app` in its install's app namespaces, and the account `app` itself to its namespace: no `externalIPs`, no claim naming a volume or another namespace's data, no foreign Ingress annotations.
- An app allowed to read Secrets also reads those the agent copies into its namespace: the image pull secrets and, with `routing.ingressTlsSecret`, the edge's certificate and private key. `docs/kubernetes.md` says so beside the setting.

### Instance users on Docker and systemd

Instances there run as a number no user database names, which `initdb` and many other programs refuse. Both drivers give every instance a generated read-only `/etc/passwd` and `/etc/group` with `root`, `nobody` and the instance's own ids as user `telo`, home `/tmp`, as they already generate its `hosts`.

### Claims (control plane)

The control plane implements the deploy protocol's claim rules. It sends the `needClaim` item to the agent of the target hosting the offering's environment, naming the claimant wherever it runs. A reported value set is checked against the claimant need's fields and sealed again for the claimant environment, as the environment's own and never recorded with a deployment.

**Need types** are compared only as read through `module_location` of the agent protocol, in the control plane and the agent alike, since a telo from 0.145.0 on writes a registry module in `closure.json` as its path in the closure's cache. Contracts are stored, held and compared with each other as written; `deployments.entry` places the paths of a deployment's needs report.

**After a restore** the agents hold what the store has lost:

- `resendAll` brings the values back, as above.
- A claim the store does not know is reported with `held` and taken back under its own id: attached when the claimant's adopted version declares the need, else detached for 30 days. While its environment or offering is unknown it is a check of the target, and nothing is deleted; an offering made after the backup is registered again by the admin.
- `needClaimIds` tells which needs of an adopted environment came from claims, so their values are never taken for ones set by hand, which would detach the claim and delete its data 30 days later.

### Telo's provisioners

Both are `Telo.Application`s of this platform in a top-level `provisioners/` directory, one directory each, and each is a release unit of its own with its own version (`0.1.0` in the tree, `0.2.0` its first release), changelog and measured `requires.telo`, found on the hub like any application. Each carries the provisioner test manifest of Telo's guide, filled with its own needs and ports; CI runs `cnpg-provisioner`'s on the kind cluster with CloudNativePG.

- **`postgres-provisioner`** serves Docker, systemd and the host driver as one application: its server and its protocol port share the environment's directory, network and generated password, so nothing is copied between environments.
  - `targets:` run `setup` (`initdb`, in UTF-8 with the builtin `C.UTF-8` locale whatever the machine's, into a new directory renamed into place, then `pg_hba.conf`), the supervised server, then the protocol. `pg_hba.conf` admits the superuser from loopback only and every other role only to the database of its own name.
  - A claim is a role and a database it owns, both named by the claim id, the password derived from `claimSecret` and the claim id.
  - Its builds are the `theseus-rs/postgresql-binaries` release archives, pinned by URL and digest. They need glibc 2.36, Alpine 3.19 or macOS 15. On an older machine the studio server's seeded provisioner fails its rollout and an app needing a database fails `inputs_missing`; the docs give the ways on: a newer system, values set by hand, or the Compose install, whose image brings its own glibc.
  - Data of another PostgreSQL major stops the server with PostgreSQL's own refusal, shown in the rollout. Moving a major is a dump and restore into a new offering's claim.
- **`cnpg-provisioner`** serves Kubernetes. At every start it applies its Cluster and NetworkPolicy, then serves the protocol. `postgres-external` has `externalTrafficPolicy: Local`, so the policy sees the client's address; behind a load balancer that replaces it, the admin adds the balancer's own addresses to `externalSourceRanges`, as the README says. Everything it makes lives in its environment's namespace, the only place it has rights, so a `purge` of the environment removes it all. `DatabaseRole` needs CloudNativePG 1.30 or later.

### Studio

- The need editor offers **Values** or **Offering**: the offerings of `Environment.needOfferings`, each with its version and features.
- The environment panel gets a **Need claims** section: offering, state, message, `deletesAt`, and Delete for admins.
- The host admin's **Need offerings** dialog, opened by a button of the Deployments tab, lists offerings with their environment, target, type, version, features, projects, availability and message; registers, changes the projects of and deletes an offering.

### Documentation and release

- `docs/need-offerings.md`: offerings, seeding and its setting, deploying it again after a failure (one command, the offering then appearing by itself), making it by hand and turning it on for an existing install (the line in `.env`; on the studio server four commands, in the project whose apps need databases, the port being open to the network from the first deployment to the second, as the page says), the memory it claims (a machine with 1 to 1.5 GB has room for it or for one app), a second server on Docker and systemd when 40 connections are too few, opened to the first one's projects before the first is closed to new claims, updating a seeded provisioner, reaching an offering on each driver, opening the seeded offering to a second project, keeping a shared install's provisioner in a protected project of its own, removing an offering, moving a database (dump and restore), the three floors and the ways on.
- `docs/kubernetes.md` (namespace access, the Secrets it exposes, the policies, the API server's ports, the CloudNativePG floor), `docs/machines.md` (the glibc 2.36 floor, the relay, the instance user), `docs/self-hosting.md` (seeding, bundles, claims after a restore), `docs/studio.md`; `docs/environment-variables.md` lists `TELO_CONTROL_PLANE_SEED_OFFERINGS`.
- The studio server's README: its own glibc floor stays 2.35; the seeded `postgres` needs 2.36 or macOS 15; it cannot run as root or elevated.
- Each provisioner's README, its hub page: what it offers, every variable, the objects it makes, sizing: for `postgres-provisioner`, that an app instance holds 1 connection when idle and up to 10 under load, that one past the limit is refused with `53300` while the others keep working, and that on Docker and systemd more capacity is a second server, open to the first one's projects, the first then closed to new claims, while on the studio server, where nothing limits memory, raising `maxConnections` is enough; for `cnpg-provisioner`, `CNPG_MEMORY` raised with `CNPG_MAX_CONNECTIONS`, about 4 MiB for each connection above 200, moving a major.
- The agent protocol README and vectors; the agent's, control plane's and Studio's `CLAUDE.md`; the root `CLAUDE.md`'s directory table, licensing section and units line gain `provisioners/` and both provisioner units.
- `provisioners/` is held to what `apps/` is: the license check requires the root's `LICENSE` in each of its directories, and `pnpm run upgrade:imports` walks it by default.
- A fragment via `telo release add` for every released unit touched; both provisioners ship fragments on their own units.
- **Publishing:** the release workflow's module job runs for every moved unit with a module, runs `telo release stage` first, and `release-checks.yml` makes the same dry run. `RELEASING.md` gains both units and their public packages `ghcr.io/telorun/provisioners/postgres` and `ghcr.io/telorun/provisioners/cnpg`; `.github/CLAUDE.md` follows. Both unit entries set `registry: oci://ghcr.io/telorun/provisioners`: a module is published under its directory's name, and `ghcr.io/telorun/postgres` is the postgres module's.
- **The default `source`** is one line in one file of the control plane's install directory, rendered into `control-plane.sh` and embedded in `telo-studio-server`, whose release payload lists it. CI resolves it with the pinned CLI and holds that its pin verifies and that the pinned `telo/` release meets its `requires.telo`. `release-checks.yml` fails when the release pull request moves `apps/control-plane` or `apps/studio-server` while the file is behind the newest published `postgres-provisioner`, printing the line to write, or while the file is missing; `RELEASING.md` gains the step.
- **Two changes:** the first ships everything but the default file, what renders and embeds it, the studio server's record and the two checks on it, so a release between the changes seeds nothing and passes; once `postgres-provisioner` is published and `telo/` is pinned to the release with the CLI change above, the second adds those.

### Verify

- **A third-party provisioner:** an invented provisioner offering `Acme.QueueAccess`, registered as an offering, makes and deletes claims on Docker, systemd, the host driver and Kubernetes with no agent or control-plane change.
- **Provisioners:** both test manifests pass.
- **Builds:** from the staged tree, `initdb` runs, `postgres` starts and `psql` makes a role and a database: in Debian 12 and Alpine 3.19 containers on amd64 and arm64, and on the studio server's macOS and Windows runners, where the manifest itself runs, on Windows under an account without administrator rights, which PostgreSQL requires; `server_encoding` is `UTF8` on each.
- **Seeding:** on a fresh Compose install and studio server whose agent enrolls 5 minutes late, the offering exists within 30 seconds of the provisioner being healthy, and a first deployment from the CLI and from Studio asks for no project and no need. A kill at any point, or two replicas, leaves one app, one deployment and one offering; a deleted offering or app does not come back; a provisioner that cannot start is deployed once, whatever the restarts and replicas; a first start without network has the offering minutes after it returns; with two projects, or an app of that name, one warning appears and nothing is retried; an upgraded install, a reinstall over a kept store, a restored store that never asked and an install from a bundle seed nothing and log nothing; with a candidate and an older final known, the deployment runs the final.
- **Memory:** on Docker at the default 512 MiB, 37 connections open for 10 minutes, 10 of them running sorting queries, cause no kill; one more is refused with `53300` while the 37 go on, and the provisioner still makes a claim. On a machine reporting 1600 MiB a seeded install and a first app of the default size are healthy. The default CloudNativePG Cluster holds 197 connections, 20 of them sorting, with no kill. With a second server registered and the first closed, a new environment claims from the second and every attached claim stays where it is.
- **Reaching:** on Docker, systemd and Kubernetes a claimant connects to `postgres` and not to the provisioner port, and a non-claimant to neither; restarting the agent cuts no claimant's connection; a first deployment on an empty Docker machine becomes healthy; a non-claimant cannot resolve the relay's name; redeploying the provisioner changes no `addresses`, answers 200 for a detached claim and redeploys no claimant, on every driver; on the host driver, updating a provisioner with no durable directory ends with every claimant healthy on the new number.
- **Routing:** a public address need naming the provisioner port fails `routing_unavailable`.
- **Instance user:** on Docker and systemd `id -un` in an instance prints `telo`, and `initdb` succeeds.
- **Calls:** an agent killed between a provisioner's 200 and the report's answer ends with one database and the claim `ready`; a restart with 100 ready claims makes no call; a provisioner answering 202 ends `ready` with no manual step; one answering 422 leaves the claim `failing` with its `detail`; a value set missing a required field leaves it `failing` naming the field; no ledger entry, journal or log holds a value in the clear.
- **Kubernetes (kind with an enforcing network plugin, and once with Cilium):** with `network.egressExcept: [10.0.0.0/8]` the Cluster becomes ready and a claimant connects; a non-claimant, another install's app and a session do not. Two installs each get their own `Cluster`; a role without TLS is refused; with `externalSourceRanges`, an environment on a machine target connects through `external` (MetalLB), and a client outside the ranges connects neither there nor through the node port; deleting a claim removes its `Database`, then its `DatabaseRole`, then its Secret. A claim of a feature the image lacks, or waiting for a load balancer the cluster has none of, stays pending with that as its message. Without CloudNativePG the rollout fails with `ERR_KUBERNETES_KIND_NOT_SERVED`'s message.
- **Namespace access:** an unlisted project fails with the message above; listed, it deploys, and its token acts only by its rules and in its namespace; withdrawing removes the Role and RoleBinding while claimants keep their connections; `cluster_rights` passes.
- **End to end:** an app declaring `DatabaseAccess` with no values deploys on the Compose install, `telo-studio-server` and a systemd machine, and connects; no role connects to another's database; on the host driver neither the server nor the provisioner port answers on a non-loopback address.
- **Restore:** from a backup older than a claim becoming ready, the claim is `ready` with the same URL; from one older than the claim, the same claim id is back and attached with `deletesAt` null; a need set by hand stays.
- **Lifecycle:** each rule of the deploy protocol's section on need offerings and claims, by its scenario and code, against the control plane.
- **Version skew:** beside an agent without `needClaims`, the control plane sends it no claim and its environments make no offering available; an agent beside a control plane without it withholds `facts.suppliedNeeds`.

## Decisions

- **Telo's provisioners are platform applications in release units of their own.** A provisioner changes with its product, so it releases alone, and the defaults pin it by digest as any host would. They live in `provisioners/`: `apps/` holds the programs that make up the platform, while a provisioner is deployed onto it like any host's own. `packages/` loses: nothing links a provisioner.
- **`postgres-provisioner` is one application,** not a server application and a protocol application. Separate environments have separate generated passwords, so the superuser's would be copied by hand at install and every rotation, and one environment has no private path to another.
- **It runs always.** Scaled to zero loses: claimants' pools hold connections open, so it would rarely sleep.
- **Pinned upstream builds, not our own.** Building eight trees in CI is a matrix of ICU, OpenSSL and three systems repaired at every minor. Other upstreams lose: they ship no `psql`, or cannot be staged as one archive. The cost is Ubuntu 22.04 (glibc 2.35) under the studio server. Not seeding on such a machine loses: the reason would be hidden and the floor would go stale in code.
- **Setup is a boot target, teardown is the environment's deletion.** `cnpg-provisioner` applies its Cluster at every start, idempotently, and everything it makes lives in the one namespace its rights reach.
- **The provisioner port is reached by the hosting agent only,** so no token is needed; claimants reach the other ports, admitted by the agent from the claims themselves; a list beside them loses: two records of one fact. An address for the network ports of every environment loses: a surface nobody asked for. A listener on the Docker host loses: a host firewall drops it silently.
- **Namespace access is allowed per target and project,** as the telo half decides. Project ids, not slugs: a reused slug would inherit cluster rights.
- **Seeding happens once per store**, recorded in the transaction that makes the app, so an admin's deletion stands; seeding on every start loses: a deleted offering would come back. Seeding whatever store has no record loses: an upgrade would start a server nobody asked for, or collide with one made by hand. Judging by `.env` alone loses: an uninstall removes it and keeps the store. Repeating a failed deployment at each start loses: replicas and crash loops multiply it. Updating a seeded provisioner by itself loses: it restarts a database people use.
- **Values always travel sealed through the control plane**, even on the hosting target: one path for rollouts, restores, adoption and drains.
- **Isolation is by construction:** one role and database per claim, named by its random id; `pg_hba` written by the provisioner (`sameuser`, and on CloudNativePG a closing `reject`, since it appends a catch-all after custom lines); network admission per claim.
- **One `listenAddress` for both ports,** `127.0.0.1` on the studio server. The provisioner port has no credential, so two variables lose: setting only the database's leaves it open to the network. Nothing tells an application that it shares its machine's network.
- **Claim passwords are derived, not stored.** HKDF of the provisioner's generated key over the claim id keeps `PUT` repeatable with no state, and on CloudNativePG it requires `DatabaseRole`, so the floor is 1.30.
- **`maxConnections` is a variable, with no per-role limit;** a cap per role would break an app running several replicas and reserves nothing. `postgres-provisioner` defaults to 40, which the 512 MiB every environment starts with holds, so a server made by hand is as sound as a seeded one: a refused connection hits one app and says why, a kill for memory cuts every app off. PostgreSQL's 100 loses: idle connections alone do not fit. More memory for seeded servers alone loses: one made by hand would not have it, and neither the CLI nor Studio sets memory.

## Examples

### Local Compose install and the studio server

Before, the Compose install's control plane has no offering. After, a new install's `/opt/telo-control-plane/.env` holds:

```sh
TELO_CONTROL_PLANE_SEED_OFFERINGS=postgres=oci://ghcr.io/telorun/provisioners/postgres@0.2.0#sha256-CExePjcX_0ZW9DICDcoMe-zy3v1SUh5qCc3s1HZRI6k
```

An app that needs a database:

```yaml
kind: Telo.Application
metadata: { name: Shop, version: 1.0.0 }
imports:
  Http: oci://ghcr.io/telorun/http-server@0.51.0
  Postgres: oci://ghcr.io/telorun/postgres@0.17.1
needs:
  db: { kind: Postgres.DatabaseAccess, version: ">=16.0.0" }
ports:
  http: { env: PORT, protocol: http, default: 8080 }
targets:
  - !ref server
---
kind: Http.Server
metadata: { name: server }
listen:
  port: !cel "ports.http"
mounts:
  - path: /v1
    mount: !ref clock
---
kind: Http.Api
metadata: { name: clock }
routes:
  - request: { path: /now, method: GET }
    handler:
      kind: Postgres.Query
      connection: { kind: Postgres.Connection, access: !ref db }
    inputs:
      sql: "SELECT now()::text AS now"
    returns:
      - status: 200
        content: { application/json: { body: !cel "result.rows" } }
```

Before:

```console
$ telo deploy ./shop -s production
failed  dpl_4Tq8ZsW1nK
  The app needs values its environment does not set.  inputs_missing
  db (Postgres.DatabaseAccess)
```

After, with nothing set by hand:

```console
$ telo deploy offerings list
postgres  postgres · production  local  postgres/DatabaseAccess  18.7.0  open to default

$ telo deploy ./shop -s production
healthy  dpl_9Hc2RfX6mB

$ telo deploy claims list shop -s production
shop · production
clm_c8f3k2m1x7qz4n6t0w5y9r3hb2  db  postgres  ready
```

With two projects before the first agent enrolls, the control plane logs once:

```text
The offering postgres is not seeded: this control plane has several projects. To make it by hand: https://github.com/telorun/platform/blob/main/docs/need-offerings.md#by-hand
```

And when its one deployment failed:

```text
The offering postgres waits: deployment dpl_4Tq8ZsW1nK of the app postgres failed. To deploy it again: https://github.com/telorun/platform/blob/main/docs/need-offerings.md#deploying-a-seeded-provisioner-again
```

One healthy deployment is all it waits for:

```console
$ telo deploy oci://ghcr.io/telorun/provisioners/postgres@0.2.0 --name postgres -s production --project default
healthy  dpl_6Tn4XcK8wP

$ telo deploy offerings list
postgres  postgres · production  local  postgres/DatabaseAccess  18.7.0  open to default
```

By hand on an existing studio server, in the project `shop` whose apps need databases; elsewhere the first and the last command are enough:

```console
$ telo deploy oci://ghcr.io/telorun/provisioners/postgres@0.2.0 -s production --project shop
healthy  dpl_3Wn6KtF9rS

$ telo deploy variables set postgres LISTEN_ADDRESS=127.0.0.1 -s production --project shop

$ telo deploy oci://ghcr.io/telorun/provisioners/postgres@0.2.0 -s production --project shop
healthy  dpl_5Rb2MvJ7xQ

$ telo deploy offerings create postgres postgres -s production --project shop --allow-project shop
postgres  postgres · production  local  reading what it supplies
```

A second project is given databases by opening the offering to it; the list replaces the one before:

```console
$ telo deploy offerings update postgres --allow-project default --allow-project acme
postgres  postgres · production  local  open to default, acme
```

A server holds 40 connections. On Docker and systemd, more apps than that serves get a second one, open to the same projects. The first is then closed to new claims, since the oldest open offering is taken; the apps it serves stay on it with their data:

```console
$ telo deploy oci://ghcr.io/telorun/provisioners/postgres@0.2.0 --name postgres-2 -s production --project default
healthy  dpl_2Kd7HsN5vZ

$ telo deploy offerings create postgres-2 postgres-2 -s production --project default --allow-project default --allow-project acme
postgres-2  postgres-2 · production  local  reading what it supplies

$ telo deploy offerings update postgres --closed
postgres  postgres · production  local  closed to new claims
```

On the studio server, where nothing limits memory, the one server takes more:

```console
$ telo deploy variables set postgres POSTGRES_MAX_CONNECTIONS=200 -s production --project default --redeploy
healthy  dpl_7Vx3QmB9rT
```

Updating the seeded provisioner to a newer release:

```console
$ telo deploy oci://ghcr.io/telorun/provisioners/postgres@0.3.0 --name postgres -s production --project default --telo 0.152.0
healthy  dpl_6Yk3GwP8sD
```

### `postgres-provisioner`

The digests under `sources:` are written by `telo release stage --pin`.

```yaml
kind: Telo.Application
metadata:
  name: PostgresProvisioner
  version: 0.1.0
  description: >-
    Gives a host's applications their own PostgreSQL databases on a server the host runs
    itself: one database and one login role per claim, dropped when the claim is removed.
imports:
  Http: oci://ghcr.io/telorun/http-server@0.51.0
  Process: oci://ghcr.io/telorun/process@0.1.0
  Shell: oci://ghcr.io/telorun/shell@0.15.0
  Fs: oci://ghcr.io/telorun/fs@0.17.0
  Crypto: oci://ghcr.io/telorun/crypto@0.3.0
variables:
  listenAddress: { env: LISTEN_ADDRESS, type: string, default: 0.0.0.0 }
  maxConnections: { env: POSTGRES_MAX_CONNECTIONS, type: integer, minimum: 20, default: 40 }
needs:
  data: { kind: Telo.DurableDirectory, parameters: { size: 10Gi } }
  superuser:
    kind: Telo.GeneratedPassword
    parameters:
      length: 32
      characterSets: [{ characters: ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789 }]
  claimSecret: { kind: Telo.GeneratedSecretKey, parameters: { bytes: 32, encoding: base64url } }
ports:
  postgres: { env: PGPORT, protocol: postgresql, transport: tcp, exposure: network, default: 5432 }
  provisioner: { env: PROVISIONER_PORT, protocol: telo.run/provisioner+http, transport: tcp, exposure: network, default: 8099 }
native:
  - { name: postgresql, entry: directory, format: program, os: linux, arch: amd64, libc: gnu, path: ./native/linux-amd64-gnu }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: amd64, libc: musl, path: ./native/linux-amd64-musl }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: arm64, libc: gnu, path: ./native/linux-arm64-gnu }
  - { name: postgresql, entry: directory, format: program, os: linux, arch: arm64, libc: musl, path: ./native/linux-arm64-musl }
  - { name: postgresql, entry: directory, format: program, os: darwin, arch: amd64, path: ./native/darwin-amd64 }
  - { name: postgresql, entry: directory, format: program, os: darwin, arch: arm64, path: ./native/darwin-arm64 }
  - { name: postgresql, entry: directory, format: program, os: windows, arch: amd64, path: ./native/windows-amd64 }
  - { name: postgresql, entry: directory, format: program, os: windows, arch: arm64, path: ./native/windows-arm64 }
sources:
  postgresql:
    version: 18.7.0
    purl: pkg:generic/postgresql
    url: https://github.com/theseus-rs/postgresql-binaries/releases/download/{version}/postgresql-{version}-{upstream}.tar.gz
    archive: tar.gz
    notices: [./notices/postgresql.COPYRIGHT]
    entries:
      ./native/linux-amd64-gnu:
        upstream: x86_64-unknown-linux-gnu
        member: postgresql-18.7.0-x86_64-unknown-linux-gnu
        sha256: 915e89c9e7b2bc34c2c288b94766fca904492fb2466a61796df4790b34ebb188
      ./native/linux-amd64-musl:
        upstream: x86_64-unknown-linux-musl
        member: postgresql-18.7.0-x86_64-unknown-linux-musl
        sha256: f179e69d36f1b8fc49dbd31e9940edf2df6946db99b807bc6d747e08bffd6a55
      ./native/linux-arm64-gnu:
        upstream: aarch64-unknown-linux-gnu
        member: postgresql-18.7.0-aarch64-unknown-linux-gnu
        sha256: bd58044317f226721c9dbac2a599181e1e5f87b1368a3f3908dcf2e3a2a456c2
      ./native/linux-arm64-musl:
        upstream: aarch64-unknown-linux-musl
        member: postgresql-18.7.0-aarch64-unknown-linux-musl
        sha256: 1c008867b724161a03f2bee2346a7df2a3a1511e1da6fef4ce7e027d5f50f0fb
      ./native/darwin-amd64:
        upstream: x86_64-apple-darwin
        member: postgresql-18.7.0-x86_64-apple-darwin
        sha256: 6e72e105107dc7d929a0f6eb6a987a64baeae5d7a946e74b90aa92e02d09beac
      ./native/darwin-arm64:
        upstream: aarch64-apple-darwin
        member: postgresql-18.7.0-aarch64-apple-darwin
        sha256: 982a9081e141a744fcdb30f6da5e973e0c4663ccf796e1159795fb496a0f3916
      ./native/windows-amd64:
        upstream: x86_64-pc-windows-msvc
        member: postgresql-18.7.0-x86_64-pc-windows-msvc
        sha256: aadc51088fb5cbe653cf795614f2bcc730e3b59f2d019d3589a206f57f852eed
      ./native/windows-arm64:
        upstream: aarch64-pc-windows-msvc
        member: postgresql-18.7.0-aarch64-pc-windows-msvc
        sha256: e4eb5426f867197ac9baa766d647df184b886a7fd3959ee467f323bed90cb3da
targets:
  - !ref setup
  - !ref server
  - !ref api
---
kind: Telo.Sequence
metadata: { name: setup }
steps:
  - name: listing
    invoke: { kind: Fs.DirectoryListing, cwd: !cel "resources.data.path" }
  - name: initialize
    if: !cel "!steps.listing.result.entries.exists(e, e.name == 'pgdata')"
    then:
      - name: prepare
        invoke: !ref dataFiles
        inputs:
          write: [{ path: superuser.password, content: !cel "resources.superuser.password" }]
          delete: [pgdata.new]
      - name: build
        try:
          - name: initdb
            invoke: { kind: Shell.Command, host: !ref local }
            inputs:
              args:
                - !native-path postgresql/bin/initdb
                - --username=postgres
                - --auth=scram-sha-256
                - --encoding=UTF8
                - --locale=C
                - --locale-provider=builtin
                - --builtin-locale=C.UTF-8
                - !interpolate "--pwfile=${{ string(resources.data.path.joinPath('superuser.password')) }}"
                - !interpolate "--pgdata=${{ string(resources.data.path.joinPath('pgdata.new')) }}"
          - name: initdbFailed
            when: !cel "steps.initdb.result.exitCode != 0"
            throw: { code: INITDB_FAILED, message: !cel "steps.initdb.result.stderr" }
        finally:
          - name: forgetPassword
            invoke: !ref dataFiles
            inputs: { delete: [superuser.password] }
      - name: keep
        invoke: { kind: Fs.Move, cwd: !cel "resources.data.path" }
        inputs: { path: pgdata.new, destination: pgdata }
  - name: admission
    invoke: !ref dataFiles
    inputs:
      write: [{ path: pgdata/pg_hba.conf, content: !include-text pg_hba.conf }]
---
kind: Fs.TreeSync
metadata: { name: dataFiles }
cwd: !cel "resources.data.path"
---
kind: Process.Instance
metadata: { name: server }
program: !native-path postgresql/bin/postgres
args:
  - -c
  - !interpolate "listen_addresses=${{ variables.listenAddress }}"
  - -c
  - !interpolate "max_connections=${{ variables.maxConnections }}"
  - -c
  - !interpolate "port=${{ ports.postgres }}"
env:
  PGDATA: !cel "string(resources.data.path.joinPath('pgdata'))"
cwd: !cel "resources.data.path"
ports:
  postgres: !cel "ports.postgres"
restart: { initialDelay: 1s, maxDelay: 1m }
stop: { signal: INT, grace: 30s }
---
kind: Shell.LocalHost
metadata: { name: local }
env:
  PGHOST: 127.0.0.1
  PGPORT: !cel "string(ports.postgres)"
  PGUSER: postgres
  PGPASSWORD: !cel "resources.superuser.password"
---
kind: Http.Server
metadata: { name: api }
listen:
  address: !cel "variables.listenAddress"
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
        version: 18.7.0
        features: []
        external: false
    returns:
      - status: 200
        content: { application/json: { body: !cel "result" } }
  - request:
      path: /claims/{claimId}
      method: PUT
      schema:
        params: { type: object, required: [claimId], properties: { claimId: { type: string } } }
        body:
          type: object
          required: [addresses]
          properties:
            addresses:
              type: object
              required: [postgres]
              properties:
                postgres:
                  type: object
                  required: [host, port]
                  properties: { host: { type: string }, port: { type: integer } }
    handler:
      kind: Telo.Sequence
      inputType:
        kind: Telo.JsonSchema
        schema:
          type: object
          required: [claimId, host, port]
          properties: { claimId: { type: string }, host: { type: string }, port: { type: integer } }
      outputType:
        kind: Telo.JsonSchema
        schema:
          type: object
          required: [made, message, url]
          properties: { made: { type: boolean }, message: { type: string }, url: { type: string, x-telo-sensitive: true } }
      steps:
        - name: password
          invoke: { kind: Crypto.DeriveKey }
          inputs:
            secret: !cel "resources.claimSecret.key"
            info: !cel "inputs.claimId"
            length: 24
        - name: create
          invoke: { kind: Shell.Command, host: !ref local }
          inputs:
            args:
              - !native-path postgresql/bin/psql
              - --set=ON_ERROR_STOP=1
              - --file=-
            env:
              CLAIM: !cel "inputs.claimId"
              CLAIM_PASSWORD: !cel "steps.password.result.key"
            stdin: !include-text sql/create-claim.sql
      outputs:
        made: !cel "steps.create.result.exitCode == 0"
        message: !cel "steps.create.result.stderr"
        url: !interpolate "postgresql://${{ inputs.claimId }}:${{ steps.password.result.key }}@${{ inputs.host }}:${{ inputs.port }}/${{ inputs.claimId }}"
    inputs:
      claimId: !cel "request.params.claimId"
      host: !cel "request.body.addresses.postgres.host"
      port: !cel "request.body.addresses.postgres.port"
    returns:
      - when: !cel "!result.made"
        status: 202
        headers: { Retry-After: "5" }
        content: { application/json: { body: { message: !cel "result.message" } } }
      - status: 200
        content: { application/json: { body: { internal: { url: !cel "result.url" }, external: null } } }
  - request:
      path: /claims/{claimId}
      method: DELETE
      schema:
        params: { type: object, required: [claimId], properties: { claimId: { type: string } } }
    handler: { kind: Shell.Command, host: !ref local }
    inputs:
      args:
        - !native-path postgresql/bin/psql
        - --set=ON_ERROR_STOP=1
        - --file=-
      env:
        CLAIM: !cel "request.params.claimId"
      stdin: !include-text sql/drop-claim.sql
    returns:
      - when: !cel "result.exitCode != 0"
        status: 202
        headers: { Retry-After: "5" }
        content: { application/json: { body: { message: !cel "result.stderr" } } }
      - status: 204
```

`pg_hba.conf`:

```text
host  all       postgres  127.0.0.1/32  scram-sha-256
host  all       postgres  ::1/128       scram-sha-256
host  all       postgres  all           reject
host  sameuser  all       all           scram-sha-256
```

`sql/create-claim.sql` and `sql/drop-claim.sql`:

```sql
\getenv claim CLAIM
\getenv password CLAIM_PASSWORD
SELECT format('CREATE ROLE %I LOGIN', :'claim') WHERE NOT EXISTS (SELECT FROM pg_roles WHERE rolname = :'claim') \gexec
ALTER ROLE :"claim" PASSWORD :'password';
SELECT format('CREATE DATABASE %I OWNER %I', :'claim', :'claim') WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = :'claim') \gexec
REVOKE CONNECT ON DATABASE :"claim" FROM PUBLIC;
```

```sql
\getenv claim CLAIM
DROP DATABASE IF EXISTS :"claim" WITH (FORCE);
DROP ROLE IF EXISTS :"claim";
```

### `cnpg-provisioner` on Kubernetes

```yaml
kind: Telo.Application
metadata:
  name: CnpgProvisioner
  version: 0.1.0
  description: >-
    Gives the applications of a Kubernetes host their own PostgreSQL databases on a
    CloudNativePG cluster it makes and keeps: one database and one login role per claim.
imports:
  Http: oci://ghcr.io/telorun/http-server@0.51.0
  Kubernetes: oci://ghcr.io/telorun/kubernetes@0.1.0
  Crypto: oci://ghcr.io/telorun/crypto@0.3.0
variables:
  image:
    env: CNPG_IMAGE
    type: string
    pattern: "^([^/@]+/)*[^/:@]+:[0-9]+(\\.[0-9]+)*(-[A-Za-z0-9._-]+)?(@sha256:[0-9a-f]{64})?$"
  instances: { env: CNPG_INSTANCES, type: integer, minimum: 1, default: 1 }
  maxConnections: { env: CNPG_MAX_CONNECTIONS, type: integer, minimum: 20, default: 200 }
  memory: { env: CNPG_MEMORY, type: string, pattern: "^[1-9][0-9]*(Mi|Gi)$", default: 1Gi }
  storageSize: { env: CNPG_STORAGE_SIZE, type: string, default: 10Gi }
  storageClass: { env: CNPG_STORAGE_CLASS, type: string, default: "" }
  features: { env: CNPG_FEATURES, type: array, items: { type: string, enum: [pgvector, postgis] }, default: [] }
  externalSourceRanges: { env: CNPG_EXTERNAL_SOURCE_RANGES, type: array, items: { type: string }, default: [] }
  operatorNamespace: { env: CNPG_OPERATOR_NAMESPACE, type: string, default: cnpg-system }
needs:
  access:
    kind: Kubernetes.NamespaceAccess
    parameters:
      rules:
        - { apiGroups: [postgresql.cnpg.io], resources: [clusters], verbs: [get, create, patch] }
        - { apiGroups: [postgresql.cnpg.io], resources: [databases, databaseroles], verbs: [get, create, patch, delete] }
        - { apiGroups: [""], resources: [secrets], verbs: [get, create, patch, delete] }
        - { apiGroups: [""], resources: [services], verbs: [get] }
        - { apiGroups: [networking.k8s.io], resources: [networkpolicies], verbs: [create, patch] }
  claimSecret: { kind: Telo.GeneratedSecretKey, parameters: { bytes: 32, encoding: base64url } }
ports:
  provisioner: { env: PROVISIONER_PORT, protocol: telo.run/provisioner+http, transport: tcp, exposure: network, default: 8099 }
targets:
  - name: cluster
    invoke: { kind: Kubernetes.Apply, connection: !ref ownNamespace }
    inputs:
      object:
        apiVersion: postgresql.cnpg.io/v1
        kind: Cluster
        metadata: { name: postgres }
        spec:
          instances: !cel "variables.instances"
          imageName: !cel "variables.image"
          resources: { requests: { memory: !cel "variables.memory" }, limits: { memory: !cel "variables.memory" } }
          storage: !cel >-
            {'size': variables.storageSize, ?'storageClass': variables.storageClass == '' ? optional.none() : optional.of(variables.storageClass)}
          postgresql:
            parameters: { max_connections: !cel "string(variables.maxConnections)" }
            pg_hba: [hostssl sameuser all all scram-sha-256, host all all all reject]
          managed: !cel >-
            size(variables.externalSourceRanges) == 0 ? {} : {'services': {'additional': [{
              'selectorType': 'rw',
              'serviceTemplate': {
                'metadata': {'name': 'postgres-external'},
                'spec': {'type': 'LoadBalancer', 'externalTrafficPolicy': 'Local', 'loadBalancerSourceRanges': variables.externalSourceRanges}}}]}}
  - name: admission
    invoke: { kind: Kubernetes.Apply, connection: !ref ownNamespace }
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
kind: Kubernetes.Connection
metadata: { name: ownNamespace }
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
            cel.bind(numbers, segments[size(segments) - 1].split(':')[1].split('-')[0].split('.') + ['0', '0'],
              numbers[0] + '.' + numbers[1] + '.' + numbers[2]))
        features: !cel "variables.features"
        external: !cel "size(variables.externalSourceRanges) > 0"
    returns:
      - status: 200
        content: { application/json: { body: !cel "result" } }
  - request:
      path: /claims/{claimId}
      method: PUT
      schema:
        params: { type: object, required: [claimId], properties: { claimId: { type: string } } }
        body:
          type: object
          required: [need]
          properties:
            need:
              type: object
              required: [features]
              properties: { features: { type: array, items: { type: string } } }
    handler:
      kind: Telo.Sequence
      inputType:
        kind: Telo.JsonSchema
        schema:
          type: object
          required: [claimId, features]
          properties: { claimId: { type: string }, features: { type: array, items: { type: string } } }
      outputType:
        kind: Telo.JsonSchema
        schema:
          type: object
          required: [ready, message, url, external]
          properties:
            ready: { type: boolean }
            message: { type: string }
            url: { type: string, x-telo-sensitive: true }
            external:
              type: [object, "null"]
              required: [url]
              properties: { url: { type: string, x-telo-sensitive: true } }
      steps:
        - name: password
          invoke: { kind: Crypto.DeriveKey }
          inputs:
            secret: !cel "resources.claimSecret.key"
            info: !cel "inputs.claimId"
            length: 24
        - name: credentials
          invoke: { kind: Kubernetes.Apply, connection: !ref ownNamespace }
          inputs:
            object:
              apiVersion: v1
              kind: Secret
              metadata: { name: !interpolate "${{ inputs.claimId }}-credentials" }
              type: kubernetes.io/basic-auth
              stringData:
                username: !cel "inputs.claimId"
                password: !cel "steps.password.result.key"
        - name: role
          invoke: { kind: Kubernetes.Apply, connection: !ref ownNamespace }
          inputs:
            object:
              apiVersion: postgresql.cnpg.io/v1
              kind: DatabaseRole
              metadata: { name: !cel "inputs.claimId" }
              spec:
                cluster: { name: postgres }
                name: !cel "inputs.claimId"
                login: true
                passwordSecret: { name: !interpolate "${{ inputs.claimId }}-credentials" }
                databaseRoleReclaimPolicy: delete
        - name: database
          invoke: { kind: Kubernetes.Apply, connection: !ref ownNamespace }
          inputs:
            object:
              apiVersion: postgresql.cnpg.io/v1
              kind: Database
              metadata: { name: !cel "inputs.claimId" }
              spec:
                cluster: { name: postgres }
                name: !cel "inputs.claimId"
                owner: !cel "inputs.claimId"
                databaseReclaimPolicy: delete
                extensions: !cel "inputs.features.map(f, {'name': f == 'pgvector' ? 'vector' : f, 'ensure': 'present'})"
        - name: cluster
          invoke: { kind: Kubernetes.Get, connection: !ref ownNamespace }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: Cluster, name: postgres }
        - name: externalService
          invoke: { kind: Kubernetes.Get, connection: !ref ownNamespace }
          inputs: { apiVersion: v1, kind: Service, name: postgres-external }
        - name: externalHost
          value: !cel >-
            steps.externalService.result.object == null ? ''
            : cel.bind(ingress, steps.externalService.result.object.?status.?loadBalancer.?ingress[?0],
                cel.bind(ip, ingress.?ip.orValue(''),
                  ip == '' ? ingress.?hostname.orValue('')
                  : ip.contains(':') ? '[' + ip + ']' : ip))
      outputs:
        ready: !cel >-
          steps.role.result.object.?status.?applied.orValue(false)
          && steps.role.result.object.?status.?observedGeneration.orValue(0) == steps.role.result.object.metadata.generation
          && steps.database.result.object.?status.?applied.orValue(false)
          && steps.database.result.object.?status.?observedGeneration.orValue(0) == steps.database.result.object.metadata.generation
          && (size(variables.externalSourceRanges) == 0 || steps.externalHost.result != '')
        message: !cel >-
          steps.cluster.result.object == null ? 'the cluster postgres does not exist'
          : !steps.cluster.result.object.?status.?conditions.orValue([]).exists(c, c.type == 'Ready' && c.status == 'True')
          ? steps.cluster.result.object.?status.?phase.orValue('the cluster is being made')
          : !(steps.role.result.object.?status.?applied.orValue(false)
              && steps.role.result.object.?status.?observedGeneration.orValue(0) == steps.role.result.object.metadata.generation)
          ? (steps.role.result.object.?status.?applied.orValue(false)
              ? 'the role is being changed'
              : steps.role.result.object.?status.?message.orValue('the role is being made'))
          : !(steps.database.result.object.?status.?applied.orValue(false)
              && steps.database.result.object.?status.?observedGeneration.orValue(0) == steps.database.result.object.metadata.generation)
          ? (steps.database.result.object.?status.?applied.orValue(false)
              ? 'the database is being changed'
              : steps.database.result.object.?status.?message.orValue('the database is being made'))
          : 'the service postgres-external has no address yet'
        url: !interpolate "postgresql://${{ inputs.claimId }}:${{ steps.password.result.key }}@postgres-rw.${{ resources.access.namespace }}.svc:5432/${{ inputs.claimId }}?sslmode=require"
        external: !cel >-
          size(variables.externalSourceRanges) == 0 ? null
          : {'url': 'postgresql://' + inputs.claimId + ':' + steps.password.result.key + '@' + steps.externalHost.result + ':5432/' + inputs.claimId + '?sslmode=require'}
    inputs:
      claimId: !cel "request.params.claimId"
      features: !cel "request.body.need.features"
    returns:
      - when: !cel "!result.ready"
        status: 202
        headers: { Retry-After: "10" }
        content: { application/json: { body: { message: !cel "result.message" } } }
      - status: 200
        content: { application/json: { body: { internal: { url: !cel "result.url" }, external: !cel "result.external" } } }
    catches:
      - status: 503
        headers: { Retry-After: "10" }
        content: { application/problem+json: {} }
  - request:
      path: /claims/{claimId}
      method: DELETE
      schema:
        params: { type: object, required: [claimId], properties: { claimId: { type: string } } }
    handler:
      kind: Telo.Sequence
      inputType:
        kind: Telo.JsonSchema
        schema: { type: object, required: [claimId], properties: { claimId: { type: string } } }
      steps:
        - name: database
          invoke: { kind: Kubernetes.Delete, connection: !ref ownNamespace }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: Database, name: !cel "inputs.claimId" }
        - name: role
          when: !cel "steps.database.result.deleted"
          invoke: { kind: Kubernetes.Delete, connection: !ref ownNamespace }
          inputs: { apiVersion: postgresql.cnpg.io/v1, kind: DatabaseRole, name: !cel "inputs.claimId" }
        - name: credentials
          when: !cel "steps.database.result.deleted && steps.role.result.deleted"
          invoke: { kind: Kubernetes.Delete, connection: !ref ownNamespace }
          inputs: { apiVersion: v1, kind: Secret, name: !interpolate "${{ inputs.claimId }}-credentials" }
      outputs:
        gone: !cel "steps.database.result.deleted && steps.role.result.deleted && steps.credentials.result.deleted"
    inputs:
      claimId: !cel "request.params.claimId"
    returns:
      - when: !cel "!result.gone"
        status: 202
        headers: { Retry-After: "10" }
        content: { application/json: { body: { message: the database is being removed } } }
      - status: 204
    catches:
      - status: 503
        headers: { Retry-After: "10" }
        content: { application/problem+json: {} }
```

A host admin allows it, a deployer deploys it into a protected project, and the admin registers it. A second control plane in the same cluster does the same with its own install. Before the project is allowed:

```console
$ telo deploy oci://ghcr.io/telorun/provisioners/cnpg@0.2.0 -s production --project platform
failed  dpl_2Vb7NdQ5tL
  The app needs values its environment does not set.  inputs_missing
  CNPG_IMAGE
  access (Kubernetes.NamespaceAccess): target shop-k8s does not allow namespace access for project platform
```

After:

```console
$ telo deploy targets update shop-k8s --set 'namespaceAccess.allowedProjectIds=["prj_3kLm8NbV0x2Qa7Rt5Yw1Ze"]'

$ telo deploy variables set cnpg CNPG_IMAGE=ghcr.io/cloudnative-pg/postgresql:18.7-standard-trixie CNPG_FEATURES='["pgvector"]' -s production --project platform

$ telo deploy oci://ghcr.io/telorun/provisioners/cnpg@0.2.0 -s production --project platform
healthy  dpl_7Mf1ZxC4vJ

$ telo deploy offerings create postgres cnpg -s production --project platform
postgres  cnpg · production  shop-k8s  reading what it supplies
```

What the agent makes in that environment's namespace for the need, and for the pods CloudNativePG makes there, with one claimant:

```yaml
apiVersion: rbac.authorization.k8s.io/v1
kind: Role
metadata: { name: app, namespace: telo-app-cnpg }
rules:
  - { apiGroups: [postgresql.cnpg.io], resources: [clusters], verbs: [get, create, patch] }
  - { apiGroups: [postgresql.cnpg.io], resources: [databases, databaseroles], verbs: [get, create, patch, delete] }
  - { apiGroups: [""], resources: [secrets], verbs: [get, create, patch, delete] }
  - { apiGroups: [""], resources: [services], verbs: [get] }
  - { apiGroups: [networking.k8s.io], resources: [networkpolicies], verbs: [create, patch] }
---
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: provisioned, namespace: telo-app-cnpg }
spec:
  podSelector: { matchExpressions: [{ key: deploy.telo.run/machine, operator: DoesNotExist }] }
  policyTypes: [Ingress, Egress]
  ingress:
    - from:
        - podSelector: {}
        - namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: telo-app-shop } }
  egress:
    - to: [{ podSelector: {} }]
    - to: [{ namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: kube-system } } }]
      ports: [{ port: 53, protocol: UDP }, { port: 53, protocol: TCP }]
    - ports: [{ port: 443, protocol: TCP }, { port: 6443, protocol: TCP }]
```

For the claims, the agent admits the claimant to the app's own network ports, of which this provisioner has none, and itself to the provisioner port:

```yaml
apiVersion: networking.k8s.io/v1
kind: NetworkPolicy
metadata: { name: offering, namespace: telo-app-cnpg }
spec:
  podSelector: { matchLabels: { workload: app } }
  policyTypes: [Ingress]
  ingress:
    - from:
        - namespaceSelector: { matchLabels: { kubernetes.io/metadata.name: telo-agent } }
          podSelector: { matchLabels: { deploy.telo.run/install: telo-agent } }
      ports: [{ port: 8099, protocol: TCP }]
```

An app on a machine target reaches the same Cluster through a load balancer. The deployer sets every remaining variable; a deployment applies them:

```console
$ telo deploy variables set cnpg CNPG_INSTANCES=3 CNPG_MAX_CONNECTIONS=400 CNPG_MEMORY=2Gi CNPG_STORAGE_SIZE=50Gi CNPG_STORAGE_CLASS=fast-ssd CNPG_OPERATOR_NAMESPACE=cnpg CNPG_EXTERNAL_SOURCE_RANGES='["198.51.100.0/24"]' -s production --project platform

$ telo deploy oci://ghcr.io/telorun/provisioners/cnpg@0.2.0 -s production --project platform
healthy  dpl_8Lp5BtR2qH
```

The provisioner then answers a claim, once the load balancer has an address:

```json
{ "internal": { "url": "postgresql://c9a1c7p4w2hd5s8j3v6g1k0xe7:Zk1Rr8vYb2qLc9TfWnGs4hEoPd7uJa6K@postgres-rw.telo-app-cnpg.svc:5432/c9a1c7p4w2hd5s8j3v6g1k0xe7?sslmode=require" },
  "external": { "url": "postgresql://c9a1c7p4w2hd5s8j3v6g1k0xe7:Zk1Rr8vYb2qLc9TfWnGs4hEoPd7uJa6K@203.0.113.7:5432/c9a1c7p4w2hd5s8j3v6g1k0xe7?sslmode=require" } }
```

### Between control plane and agent

What the Kubernetes driver supplies, in the agent's facts:

```json
{ "suppliedNeeds": [ { "type": { "module": "oci://ghcr.io/telorun/kubernetes", "name": "NamespaceAccess" }, "label": "namespace access", "projectsSetting": "namespaceAccess.allowedProjectIds" } ] }
```

The members of an offering environment's item, and the facts its agent reports after a rollout:

```json
{ "projectId": "prj_3kLm8NbV0x2Qa7Rt5Yw1Ze", "needOfferingId": "nof_7c2m1Qx8Zt4Lp9Vb3Nd6Ks" }
```

```json
{ "needOfferings": [ { "needOfferingId": "nof_7c2m1Qx8Zt4Lp9Vb3Nd6Ks", "type": { "module": "oci://ghcr.io/telorun/postgres", "name": "DatabaseAccess" }, "version": "18.7.0", "features": ["pgvector"], "external": false, "message": null } ] }
```

The member of the claimant's deployment naming the claims it uses:

```json
{ "needClaimIds": { "db": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2" } }
```

The desired item for one claim, and the agent's reports of it while pending, once ready, once ready and its values answered, refused, and while its database is removed:

```json
{ "state": "present", "needClaimId": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2", "generation": 3, "attempt": 0, "offeringEnvironmentId": "env_5rT9yUe2Wq7Hs4Kd8Mf3Gj", "claimantEnvironmentId": "env_8pLk2JhG4f6Tr1Wq9Xc5Vb",
  "need": { "path": "db", "version": ">=16.0.0", "features": ["pgvector"], "parameters": {} } }
```

```json
{ "needClaims": [ { "needClaimId": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2", "generation": 3, "relation": "current", "state": "pending", "message": "Setting up primary", "internal": null, "external": null, "held": null } ] }
```

```json
{ "needClaims": [ { "needClaimId": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2", "generation": 3, "relation": "current", "state": "ready", "message": null, "internal": { "enc": "…", "ciphertext": "…" }, "external": null, "held": null } ] }
```

```json
{ "needClaims": [ { "needClaimId": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2", "generation": 3, "relation": "current", "state": "ready", "message": null, "internal": null, "external": null, "held": null } ] }
```

```json
{ "needClaims": [ { "needClaimId": "clm_c5t0b8n2y6mr1x9d4k7w3qh0zf", "generation": 1, "relation": "current", "state": "failing", "message": "partitions: at most 100 can be given, 500 are asked", "internal": null, "external": null, "held": null } ] }
```

```json
{ "needClaims": [ { "needClaimId": "clm_c8f3k2m1x7qz4n6t0w5y9r3hb2", "generation": 4, "relation": "current", "state": "deleting", "message": "the database is being removed", "internal": null, "external": null, "held": null } ] }
```
