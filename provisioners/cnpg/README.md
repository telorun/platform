# cnpg-provisioner

Gives the applications of a Kubernetes host their own PostgreSQL databases on a
[CloudNativePG](https://cloudnative-pg.io/) cluster it makes and keeps. An application that declares
the need `Postgres.DatabaseAccess` gets one database and one login role of its own, and nobody types
a connection URL.

It is an application like any other, published as `oci://ghcr.io/telorun/provisioners/cnpg`, that
serves Telo's
[provisioner protocol](https://github.com/telorun/telo/blob/main/docs/extend/need-provisioners.md). A
host's admin registers the environment it runs in as an **offering**: see
[Need offerings](../../docs/need-offerings.md).

## Requirements

- A Kubernetes target.
- **telo 0.153.0 or later** to run it. Updating one that runs on an older telo takes `--telo <version>`:
  left out, the app stays on the telo it ran.
- **CloudNativePG 1.30 or later** on that cluster: the claims are made with its `DatabaseRole` kind.
  Without the operator the deployment fails, saying which kind the cluster does not serve.
- The project it is deployed into must be allowed namespace access on the target.

## Deploying it

Keep it in a project whose stage is protected: whoever may deploy to it decides what every database
of the offering runs.

```console
$ telo deploy targets update shop-k8s --set 'namespaceAccess.allowedProjectIds=["prj_3kLm8NbV0x2Qa7Rt5Yw1Ze"]'

$ telo deploy oci://ghcr.io/telorun/provisioners/cnpg@<version> -s production --project platform

$ telo deploy variables set cnpg CNPG_IMAGE=ghcr.io/cloudnative-pg/postgresql:18.7-standard-trixie CNPG_FEATURES='["pgvector"]' -s production --project platform

$ telo deploy oci://ghcr.io/telorun/provisioners/cnpg@<version> -s production --project platform

$ telo deploy offerings create postgres cnpg -s production --project platform
```

The first deployment makes the app `cnpg` and fails with `inputs_missing`, since `CNPG_IMAGE` is not set
yet; the second runs with it.

The offering is open to every project unless `--allow-project` names some.

## What it offers

The offering supplies `Postgres.DatabaseAccess` of the module `oci://ghcr.io/telorun/postgres`:

| Member | Value |
|---|---|
| `version` | the version in `CNPG_IMAGE`'s tag, in three segments: `18.7-standard-trixie` is `18.7.0`, `18-standard-trixie` is `18.0.0`, so name the minor in the tag |
| `features` | `CNPG_FEATURES` |
| `external` | `true` when `CNPG_EXTERNAL_SOURCE_RANGES` is not empty |

A claimant is given `url`:
`postgresql://<claim id>:<password>@postgres-rw.<namespace>.svc:5432/<claim id>?sslmode=require`.
A claimant on another target is given the same with the load balancer's address. A connection without
TLS is refused, and each role connects to its own database alone.

A claim stays pending, with the reason as its message, while the cluster is being made, when the image
lacks an extension a claim asks for, and, with external access, until the load balancer has an
address.

## Variables

Every variable applies at the next deployment.

| Variable | Default | Meaning |
|---|---|---|
| `CNPG_IMAGE` | required | The PostgreSQL image of the cluster, a tag starting with the version, with an optional `@sha256:` digest. It must carry the extensions of `CNPG_FEATURES`. |
| `CNPG_INSTANCES` | `1` | PostgreSQL instances; more than one adds replicas. At least 1. |
| `CNPG_MAX_CONNECTIONS` | `200` | The server's `max_connections`, at least 20. |
| `CNPG_MEMORY` | `1Gi` | Each instance's memory, both requested and the limit, in `Mi` or `Gi`. |
| `CNPG_STORAGE_SIZE` | `10Gi` | Each instance's volume. It can be raised, not lowered. |
| `CNPG_STORAGE_CLASS` | empty | The volumes' storage class; empty takes the cluster's default. |
| `CNPG_FEATURES` | `[]` | The features it offers, a JSON list of `pgvector` and `postgis`. |
| `CNPG_EXTERNAL_SOURCE_RANGES` | `[]` | A JSON list of address ranges, in CIDR notation, admitted from outside the cluster. Empty: no access from outside. |
| `CNPG_OPERATOR_NAMESPACE` | `cnpg-system` | The namespace the CloudNativePG operator runs in, which the NetworkPolicy admits. |
| `PROVISIONER_PORT` | `8099` | The port of the provisioner protocol, set by the host. |

## What it makes

Everything is in the namespace of its environment, the only place it has rights: `get`, `create` and
`patch` on CloudNativePG's `clusters`; `get`, `create`, `patch` and `delete` on its `databases` and
`databaseroles` and on `secrets`; `get` on `services`; and `create` and `patch` on `networkpolicies`.

| Object | When |
|---|---|
| `Cluster` `postgres` | at every start |
| NetworkPolicy `postgres`: admits the operator, and on port 5432 the external ranges | at every start |
| Service `postgres-external`, of type `LoadBalancer`, made by CloudNativePG | with external ranges |
| Secret `<claim id>-credentials` | per claim |
| `DatabaseRole` `<claim id>` | per claim |
| `Database` `<claim id>` | per claim |

Removing a claim removes its `Database`, which drops the database, then its `DatabaseRole`, which
drops the role, then its Secret. Purging the environment removes all of it, data included.

**No backups are made.** The databases live in the cluster's volumes alone.

## Sizing

One database server holds every claimant's database, so its connections are shared. A connection past
`max_connections` is refused with the SQLSTATE `53300` while the others keep working.

Raise `CNPG_MEMORY` with `CNPG_MAX_CONNECTIONS`: allow about 4 MiB for each connection above 200. 400
connections take `2Gi`.

## Access from outside the cluster

With `CNPG_EXTERNAL_SOURCE_RANGES` set, claimants on other targets reach the cluster through the
Service `postgres-external`. The cluster it runs on must be able to make a load balancer.

The Service has `externalTrafficPolicy: Local`, so the NetworkPolicy sees the client's own address.
**Behind a load balancer that replaces client addresses, add the balancer's own addresses to
`CNPG_EXTERNAL_SOURCE_RANGES`.** The ranges then admit whatever the balancer passes on, so restrict
the clients at the balancer.

## Moving to a new PostgreSQL major

Set `CNPG_IMAGE` to an image of the higher major and deploy. CloudNativePG stops the cluster, upgrades
the data in place with `pg_upgrade` and starts it again, so every database of the offering is
unavailable meanwhile. Before it:

- dump the databases, since no backup is made;
- keep the operating system of the image (a `trixie` image follows a `trixie` image);
- check that the new image carries the same extensions;
- check the `version:` ranges of the claimants, which the offering's new version is held to.

A failed upgrade leaves the data as it was: set the previous image and deploy.

To move without stopping the others, deploy a second provisioner under another name, register it as an
offering, and move each database by dump and restore into its claim there.

## License

[Sustainable Use License](LICENSE).
