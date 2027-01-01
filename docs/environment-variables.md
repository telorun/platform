# Environment variables

The variables the control plane and the agent read from their own environment. What a Telo
application reads, and how its inputs are resolved, is in the
[environment variables reference](https://github.com/telorun/telo/blob/main/docs/reference/environment-variables.md).

## A control plane

The server that deploys applications to machines of your own reads these, all optional
and none of them an application's; the install keeps them in
`/opt/telo-control-plane/.env`. See [Self-hosting](self-hosting.md).

| Variable | Default | Effect |
| --- | --- | --- |
| `TELO_CONTROL_PLANE_PUBLIC_URL` | `http://localhost:8080` | The one address clients and agents know it by; its path, if any, is part of it. |
| `TELO_CONTROL_PLANE_STATE_DIR` | `/var/lib/telo-control-plane` | Where its store, blobs, keys, certificate authority and sockets live. |
| `TELO_CONTROL_PLANE_DATABASE_URL` | none | A PostgreSQL (`postgres://…`), for several replicas; an empty one is filled from the state directory's SQLite store at the next start. A server speaking TLS always has its certificate verified. One that does not answer yet is waited for, 5 minutes at most. |
| `TELO_CONTROL_PLANE_DATABASE_CA_FILE` | none | The absolute path of a PEM file: the authorities the PostgreSQL's certificate is verified by, and the only ones, for a server behind a private one. TLS is then required; `sslmode=disable` beside it is refused. Read again for every connection, so a renewed authority needs no restart. On Kubernetes the chart sets it, for a [database](kubernetes.md#its-database) it makes or from `database.existingCaSecret`. |
| `TELO_CONTROL_PLANE_BLOB_URL` | `file://<state>/blobs` | `file:///…`, or `s3://bucket[/prefix][?endpoint=<url>&region=<region>]` with the usual `AWS_*` credentials, which are for the blobs alone. Replicas on several machines need a bucket. |
| `TELO_CONTROL_PLANE_BACKUP_URL` | `file://<state>/backups` | Where the daily backups, and the one before a schema change, go; the same forms. A bucket takes credentials of its own: the `AWS_*` variables behind `TELO_CONTROL_PLANE_BACKUP_`, as `TELO_CONTROL_PLANE_BACKUP_AWS_ACCESS_KEY_ID` and `TELO_CONTROL_PLANE_BACKUP_AWS_SECRET_ACCESS_KEY`. |
| `TELO_CONTROL_PLANE_ENCRYPTION_KEY`, `TELO_CONTROL_PLANE_ENCRYPTION_KEY_FILE` | generated, on SQLite | One key or several, newest first, separated by whitespace, each 32 bytes of unpadded base64url. Required with PostgreSQL; on Kubernetes the chart [keeps one](kubernetes.md#the-encryption-key) where you name none. |
| `TELO_CONTROL_PLANE_CACHE_MAX_BYTES` | 20 GiB | What its registry mirror keeps. |
| `TELO_CONTROL_PLANE_TRUSTED_PROXIES` | none | Addresses and CIDRs, separated by commas or whitespace, of the proxies whose `X-Forwarded-For` its audit log believes. |
| `TELO_CONTROL_PLANE_SESSION_AGENT_FILE` | none | A file describing the agent every editor session is offered (`name`, `title`, `description`, `port`, `portEnv`, `tokenEnv`, `source`, `env`, `secrets`); a key it does not know is refused at start. The agent is given `WORKSPACE_DIR` as `.`, unless the file names it. See [The session agent](self-hosting.md#the-session-agent). |
| `TELO_CONTROL_PLANE_SESSION_AGENT_SECRET_<NAME>` | none | The value of each secret the session agent's file lists under `secrets`; one unset is refused at start. |
| `TELO_CONTROL_PLANE_SEED_OFFERINGS` | none | Comma-separated `<name>=oci://<repository>@<version>#sha256-<digest>` pairs: provisioners the control plane deploys and registers as need offerings, each name once. Anything else refuses the start. See [Seeding](need-offerings.md#seeding). |
| `TELO_CONTROL_PLANE_PACKAGE_UPSTREAM` | none | An `http(s)` base URL with no credential, query or fragment: a package of npm's default registry (`https://registry.npmjs.org/…`) that a source deployment's lockfile fixes is fetched from this base at the same path instead, as npm's `replace-registry-host` does; every other URL from its own origin. See [Packages a source build fetches](self-hosting.md#packages-a-source-build-fetches). |
| `TELO_CONTROL_PLANE_DEPLOYMENTS_ENABLED` | `true` | `false` takes no deployments: discovery's `versionTypes` is empty and its `features` leave out `archives`, `promote`, `rollback` and `redeploy`, whose requests are `404 feature_unsupported`; creating a deployment is `422 version_type_unsupported`, and Studio offers none. Editor sessions, sign-in and shares are served as ever, and what already runs keeps running and can be restarted, scaled, suspended, resumed and deleted. Offerings of `TELO_CONTROL_PLANE_SEED_OFFERINGS` are still deployed. |
| `TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER` | no cap | The most editor sessions one account runs at once across every target, a whole number above 0; past it a new or resumed session is refused `too_many_sessions`. |
| `TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER` | no cap | The most editor sessions one account keeps, running or not, a whole number above 0 and not below `…_MAX_SESSIONS_PER_OWNER`. At it a new session deletes the account's longest suspended or failed one; where all run it is refused `too_many_sessions`. |
| `TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS` | 21600 | Seconds a session runs before it is suspended, from 600 to 21600. |
| `TELO_CONTROL_PLANE_SESSION_RETENTION_SECONDS` | 2592000 | Seconds a suspended or failed session is kept, from 3600 to 3153600000 (100 years). |
| `TELO_CONTROL_PLANE_TERMS_FILE` | none | A file of a `title` and a `body`, and no other key: signing in accepts them, and a session opens only for an account that accepted the version in force. See [Terms](self-hosting.md#terms). |
| `SSL_CERT_FILE` | none | Authorities trusted beside the public ones for connections it makes, the one to the database only where `TELO_CONTROL_PLANE_DATABASE_CA_FILE` is unset. |

## An agent

The program that runs applications on such a machine reads these, all optional.

| Variable | Effect |
| --- | --- |
| `TELO_AGENT_DRIVER` | The driver the agent runs instances with. Required where the machine has no identity yet (`driver_required`); where it has one, another driver than the one enrolled is `driver_mismatch`. `telo-agent enroll` writes it to `/etc/telo-agent/agent.env`. |
| `TELO_AGENT_TOKEN` | The enrollment token `telo deploy targets enroll` prints. Used once; left in place it changes nothing. |
| `TELO_AGENT_TOKEN_FILE` | A file holding it, read again while it holds none that was taken. |
| `TELO_AGENT_CONFIG` | The configuration's path, or the configuration itself; `/etc/telo-agent/config.yaml` without it. |
| `SSL_CERT_FILE` | Authorities trusted beside the public ones, where the control plane's token pins none. |

An agent installed before it was called the agent keeps running under the names it was installed with: each of these is also read as `TELO_DEPLOY_AGENT_<NAME>` where the new name is not set, and its configuration is read from `/etc/telo-deploy-agent/config.yaml` and its state kept in `/var/lib/telo-deploy-agent` where those are what is there.
