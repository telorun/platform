# Need offerings

An application can declare a **need** for something it cannot make itself, such as a queue
and its login. Someone has to supply the values, for every application in every stage.
A **need offering** does that for them: an application you deploy, the **provisioner**, makes
what is asked for whenever an app is deployed, and nobody types a connection URL.

| Term | What it is |
| --- | --- |
| Provisioner | An ordinary application that serves Telo's [provisioner protocol](https://github.com/telorun/telo/blob/main/docs/extend/need-provisioners.md) on one port. Anyone who knows a product can publish one. |
| Offering | A host admin's registration of a provisioner, in the stage it runs in, under a name. It supplies one need type. |
| Claim | What one offering made for one need of one app in a stage, such as a database and its role. It outlives the versions of the app. |

Who does what:

- **The host's admin** registers offerings, says which projects may use each, and removes them.
- **A deployer** deploys an app as usual, or says which offering supplies a need.
- **A provisioner's publisher** writes the application and publishes it, as
  [Writing a need provisioner](https://github.com/telorun/telo/blob/main/docs/extend/need-provisioners.md)
  describes.

For PostgreSQL on Kubernetes there is
[`cnpg-provisioner`](../provisioners/cnpg/README.md). A new install has no offering until you
register one or [name one to be seeded](#seeding).

The examples below use an invented third-party provisioner,
`oci://ghcr.io/acme/provisioners/queue`, which supplies the need type `Acme.QueueAccess`.

## Registering an offering

Offerings are managed by an admin of the host, with `telo deploy offerings` or in
[Studio](studio.md#need-offerings).

1. **Deploy the provisioner,** like any application, into any project. It must declare exactly
   one port of protocol `telo.run/provisioner+http`. If more than one team uses the host, give
   it [a project of its own](#a-shared-host).

   ```sh
   telo deploy oci://ghcr.io/acme/provisioners/queue@<version> -s production --project platform
   ```

2. **Register** that app once its deployment is healthy. The first name is the
   offering's (a lowercase DNS label of at most 24 characters, unique on the host), the second
   the app's:

   ```console
   $ telo deploy offerings create queue queue -s production --project platform
   queue  queue · production  local  reading what it supplies
   ```

   Without `--allow-project` every project may use it. Repeat the flag, with a project's slug,
   for each one that may.

3. **Check** what it answered:

   ```console
   $ telo deploy offerings list
   queue  queue · production  local  queue/QueueAccess  3.1.0  open to all projects
   ```

   The host asks the provisioner for the need type it supplies, its version, its features and
   whether it is reachable from other machines. It asks again after each deployment of the
   provisioner. The need type is fixed at the first answer: a later version that answers
   another type makes the offering unavailable.

An app that declares the need now deploys with nothing set by hand:

```yaml
imports:
  Queue: oci://ghcr.io/acme/queue@<version>
needs:
  jobs: { kind: Queue.QueueAccess, version: ">=3.0.0" }
```

```sh
telo deploy ./shop -s production
telo deploy claims list shop -s production
```

The deployment waits until the claim is ready before it starts an instance.

**At a terminal, `telo deploy <path>` still asks for the values** of a required need that the
app has nothing saved for, even where an offering would supply it. What you type is
saved, and saved values win over every offering; an empty answer is saved as an empty value.
End the input with Ctrl-D at the question and the deploy goes on with nothing saved. Once an
offering is named for the need ([below](#naming-an-offering-or-values)), it is not asked again.

## Which offering a need gets

**By itself,** a deployment claims from an offering only for a need that would otherwise fail
it: one that is not optional, not required only under a condition, and has no saved value.
Adding an offering therefore changes no running app.

An offering fits when it:

- supplies the need's type;
- is open to the project;
- is available (its app is neither deleted nor suspended, it has answered, and the
  agent of its machine makes claims);
- is not the one the app itself provides: a provisioner is supplied by another offering;
- covers the need's `version:` range and every feature it asks for;
- reaches the machine the app runs on (see [Reaching an offering](#reaching-an-offering)).

A new claim also needs the agent of the app's own machine to make claims: on an older one
nothing is claimed until the agent is updated. An app that already holds a claim keeps it.

Among several, the **oldest offering on the app's own machine** wins, else the oldest
elsewhere. Health never counts: a provisioner that is failing for a while makes a claim wait,
and never sends it to another offering.

A need that already has a claim **keeps its offering**. A newer offering moves nothing.

A need type read from a local path (`./…`) has no published identity, so it is claimed only
from an offering you name. So is one from a module imported by an `https://` address, and any
need type of an app on a telo before 0.145.0: name the offering with
`telo deploy needs set … --offering <name>`.

### Naming an offering, or values

```sh
telo deploy needs set shop jobs --offering queue -s production --redeploy
telo deploy needs set shop jobs url -s production --redeploy    # your own value, asked for hidden
telo deploy needs unset shop jobs -s production --redeploy      # back to the rules above
```

- Name an offering to choose among several, or to supply a need that is optional or required
  only under a condition.
- Values you set win over every offering.
- Saving deploys nothing unless you pass `--redeploy` or confirm the question a terminal asks.
  A rollback or a restart never applies a newly named offering.
- **Naming another offering than the need had starts it empty.** What the earlier one holds is
  detached once the new deployment is healthy, and kept 30 days. No data moves between
  offerings (see [Moving data](#moving-data-between-offerings)).

[Studio](studio.md#needs) offers the same choice on each app in a stage.

## Claims

```console
$ telo deploy claims list shop -s production
shop · production
clm_c8f3k2m1x7qz4n6t0w5y9r3hb2  jobs  queue  ready
```

Without an app, `claims list` shows every claim of the project.

| State | Meaning |
| --- | --- |
| `pending` | The provisioner is making it. The message says what it waits for. |
| `ready` | Its values are with the control plane, and the app is given them. |
| `failing` | The provisioner refused it, or answered values that do not match the need. The message says why. |
| `deleting` | It is being removed. The message is what the provisioner last answered. |

- **Values** reach the app as the need's values, sealed on the way. No command shows them, and
  no deployment's history records them. When a provisioner answers other values, the running
  version is deployed again with them.
- **A claim is replaced** when another offering is named for its need: the new claim is made
  beside the old one, and they swap once the deployment is healthy. A deployment that fails
  leaves the old one in place.
- **A claim is detached** when a healthy deployment no longer uses it (the need is gone, values
  were set over it, or another offering was named), or when its app is deleted from the stage. It is
  kept **30 days** and then deleted with what it holds. A deployment that declares the need
  again in that time takes it back, and so does restoring the app.
- **Deleting a detached claim now** destroys its data and credentials, with no restore. It
  needs the project role `admin`:

  ```sh
  telo deploy claims delete shop clm_c8f3k2m1x7qz4n6t0w5y9r3hb2 -s production
  ```

  Purging an app, from one stage or altogether, deletes its claims at once.
- A provisioner that cannot delete leaves the claim `deleting`: repair it or deploy it again.
  A claim it does not know counts as deleted.

## Reaching an offering

The app is given an address that its machine admits it to. Only the apps that claim from an
offering reach it, and none reaches the provisioner's own port.

| The app's machine | How it connects |
| --- | --- |
| [Docker](self-hosting.md) | Through a relay container beside the offering, by a host name `offering-<16 hex digits>.internal` and the port the provisioner declares. **TCP only**: a UDP port is not forwarded. See [machines](machines.md#need-offerings). |
| [systemd](machines.md#need-offerings) | At the offering app's own address and a port number, both kept for its life. |
| [This computer](studio.md#this-computer) | At `127.0.0.1` and the port number. |

**This computer isolates nothing**: every program on it reaches the port. A provisioner from
someone else has to listen on loopback itself, or its port is open to your network. Register
one there only if it has a variable for the address it listens on, and set it to `127.0.0.1`.

**On Kubernetes** the app connects to the Service of the offering's app, and network
policies admit the apps that claim from it and no other: also where a stage's apps
[share a namespace](kubernetes.md#one-namespace-for-a-stage), its others stay out. Where the offering's app
[scales to zero](scale-to-zero.md#kubernetes), a connection of one of those apps starts it, as a
claim does. A provisioner that drives an
operator, as `cnpg-provisioner` does, asks for rights in its own namespace
(`Kubernetes.NamespaceAccess`), which keeps it out of its stage's, and which the target gives only to the projects listed in its
`namespaceAccess.allowedProjectIds` setting. See
[Kubernetes](kubernetes.md#need-offerings), its
[namespace access](kubernetes.md#namespace-access) and the
[provisioner's page](../provisioners/cnpg/README.md#deploying-it).

**From another machine.** An offering reaches apps on the machine it runs on. It reaches apps
elsewhere only if its provisioner gives an `external` address, such as a load balancer it
makes. Making and protecting that address is the provisioner's job: the machine admits nothing
for it. `cnpg-provisioner` has `CNPG_EXTERNAL_SOURCE_RANGES` for it.

## A shared host

Whoever may deploy a provisioner to its stage decides what it runs, and so what happens to
every app's data in it. Keep it in a project of its own, with a protected stage, where deploying
needs the role `admin`:

```sh
telo deploy projects create platform
telo deploy stages update production --protected --project platform
```

Protecting a project's default stage leaves it without a default, so name the stage with
`-s production` in that project.

## Changing and removing an offering

### Who may use it

```sh
telo deploy offerings update queue --allow-project shop --allow-project acme
telo deploy offerings update queue --all-projects
telo deploy offerings update queue --closed
```

`--allow-project` replaces the whole list. These change who may make **new** claims: claims
already made stay, keep working, and a detached one can still be taken back.

### Removing it

An offering is removed only once it holds no claim, detached ones included.

1. Close it: `telo deploy offerings update queue --closed`.
2. Move each app that uses it to another offering or to values of its own.
3. Delete the detached claims with `telo deploy claims delete`, or wait 30 days.
4. `telo deploy offerings delete queue`.

While an app holds an offering it cannot be removed from its stage or deleted, and its machine
cannot be drained. Delete the offering first.

## Updating a provisioner

The host never updates a provisioner by itself, since an update restarts the server apps are
using. Deploy the newer version yourself, naming the app:

```sh
telo deploy oci://ghcr.io/acme/provisioners/queue@<version> --name queue -s production --project platform --telo <telo version>
```

- **`--name`** is the app's name at the control plane. Without it, a project that holds a second
  server from the same source may have the wrong one updated.
- **`--telo`** moves the app to that Telo release. Left out, it stays on the one it ran
  before, and a newer provisioner may need a newer one.

After the deployment the host asks the provisioner what it supplies, and confirms each claim
again. Where an app's address or values change, the app is deployed again.

## Seeding

`TELO_CONTROL_PLANE_SEED_OFFERINGS` has the control plane deploy a provisioner and register it
by itself, in place of the steps under [Registering an offering](#registering-an-offering).
Nothing is seeded unless you set it. It is comma-separated `<name>=<source>` pairs, where
`<name>` is the offering's name and `<source>` is
`oci://<repository>@<version>#sha256-<digest>`, the digest being the pin of the published
`telo.yaml`.

On an install made by `control-plane.sh`, add the line to `.env` and run the install line
again:

```sh
# /opt/telo-control-plane/.env
TELO_CONTROL_PLANE_SEED_OFFERINGS=queue=oci://ghcr.io/acme/provisioners/queue@<version>#sha256-<digest>
```

The Kubernetes chart has no value for it, and `telo-studio-server` does not read it:
[register the offering](#registering-an-offering) there.

The control plane waits until a machine has enrolled, a final Telo release is known and the
source can be read, which it tries once a minute. Then:

- **The project** is the only one there is, in its default stage. A project that never had a
  stage gets one called `production`, and a control plane with no project gets the project
  `default` with that stage.
- **The app** is named after the last segment of the source's repository (`queue` here), and
  is deployed once, on the newest final Telo release the control plane knows. No variable is
  set for it, so a provisioner with a required variable fails that first deployment
  ([deploy it again](#deploying-a-seeded-provisioner-again)).
- **The offering** is registered once the app is healthy, open to that project alone. Open it
  to more with [`offerings update`](#who-may-use-it).

**Each name is seeded once.** Changing or removing the line changes nothing once its app is
made, and an offering or an app you delete does not come back.

**A source the registry refuses** (it has no such repository or version, or answers 401 or
403) is told once, in one warning:

```text
The offering <name> waits: <why>. Correct its source in TELO_CONTROL_PLANE_SEED_OFFERINGS
```

Correct the line and run the install line again: while nothing was made for the offering, its
new source is taken and asked. A registry that cannot be reached, or is busy, is asked again
with no warning.

**Air-gapped installs:** a bundle holds no provisioner. Name a source in a registry your
control plane can read, or [set the values by hand](#naming-an-offering-or-values).

**Restores:** `telo-control-plane restore` removes the line from `.env` before it restores,
since the restored store may never have asked for what it names. Claims come back from the machines that hold
them; an offering registered after the backup has to be registered again, and until then its
claims appear among the machine's checks as `orphaned_need_claim`, with nothing deleted. No
claim is deleted by its time before its app's machine has said what it runs since the
restore. Until then, a deleted app, or one deleted from a stage, past its 30 days stays where it has
claims, or where other apps' claims may be on the offering it ran; purging it removes it.

### By hand

Where there is no place for the provisioner, the control plane logs one warning and does not
try again:

```text
The offering <name> is not seeded: <reason>. To make it by hand: https://github.com/telorun/platform/blob/main/docs/need-offerings.md#by-hand
```

| Reason | What to do first |
| --- | --- |
| `this control plane has several projects` | Choose the project the provisioner goes into. |
| `the project <slug> has no default stage` | Choose a stage, or create one. |
| `the target <name> does not take the project <slug>`, `the target <name> takes no new project` | Admit the project on the target, or choose another target. |
| `no target takes the project <slug>`, `no target takes a new project` | Enroll or open a target. |
| `several targets take it and none is the default placement` | Choose the target. |
| `the project <slug> has an app <app>`, `the project <slug> has an app of <repository>` | If that app is your provisioner, register it. Else deploy under another `--name`. |
| `there is a need offering <name> already` | Choose another offering name. |
| `the app <app> declares no single telo.run/provisioner+http port` | Use a source that is a provisioner. |
| `the app <app> holds, in its stage, the need offering <name>` | Nothing: it is registered under that name. |

Fix the warning's reason, then run the commands, naming the stage with `-s`, and the target
with `--target` where several targets take the project:

```sh
telo deploy oci://ghcr.io/acme/provisioners/queue@<version> -s production --project platform --target local
telo deploy offerings create queue queue -s production --project platform --allow-project shop
```

### Deploying a seeded provisioner again

A seeded deployment that fails is not repeated. The control plane logs one warning:

```text
The offering <name> waits: deployment <id> of the app <app> failed. To deploy it again: https://github.com/telorun/platform/blob/main/docs/need-offerings.md#deploying-a-seeded-provisioner-again
```

See why with `telo deploy deployments show <app> <id>`, fix it, and deploy the same version
under the same app name:

```sh
telo deploy oci://ghcr.io/acme/provisioners/queue@<version> --name queue -s production --project default --telo <telo version>
```

Once the app is healthy the offering appears by itself.

## Moving data between offerings

No data moves by itself: an app that names another offering starts empty. To take it along,
use the product's own dump and restore, run by whoever administers the two servers, since no
command shows a claim's values:

1. Pick a time when the app takes no traffic, and dump what the earlier offering holds for it.
2. [Name the new offering](#naming-an-offering-or-values) and redeploy.
3. Restore the dump into what the new offering made.

The earlier claim stays for 30 days. Naming the earlier offering again in that time takes its
data back, as it was when the app left it.

## When something fails

A failed deployment shows a code and a detail. `telo deploy offerings list` shows why an
offering is `unavailable`.

### `inputs_missing`

No offering fits a required need, and nothing is saved for it. The detail names what is
missing, then says why each offering that could have supplied it does not:

```text
not set: jobs url; jobs: offering queue has not answered yet: connection refused
```

Fix what the offering's line says, or set the values by hand. A line reading `target <target>
does not allow <what> for project <project>` is not about an offering: add the project to that
setting of the target. `target <target>'s agent makes no need claims: update it` is about the
app's own machine, and `offering <name> is this app's own` says a provisioner is not
supplied by itself.

### `need_claim_unavailable`

An offering you named, or the claim the need already has, cannot be had as the need asks. The
detail starts with the need's name:

| Detail | What to do |
| --- | --- |
| `there is no offering <name> any more` | Name another, or unset the need. |
| `offering <name> is this app's own` | Name an offering another app provides. |
| `target <target>'s agent makes no need claims: update it` | Update the agent of the app's machine. |
| `offering <name> is closed to project <slug>` | The admin opens it, or name another. |
| `offering <name> is not available: its app is suspended in its stage` (or `its app is deleted from its stage`, or `its app's version declares no provisioner port`) | Resume or repair the provisioner. |
| `offering <name> is not available: its target has no agent` (or `its target's agent makes no need claims: update it`) | Enroll or update the agent of the provisioner's machine. |
| `offering <name> has not answered yet` | Read the provisioner's logs, then redeploy. |
| `offering <name> supplies … ; its app now answers …` | Deploy a provisioner version that supplies the first type. |
| `offering <name> supplies <module> <type>; this app takes <type> from <module>` | Name an offering of the app's need type. |
| `offering <name> is version <version>, and the need asks for <range>` | Update the provisioner's product, or name another offering. |
| `offering <name> carries no feature <feature>` | Enable the feature on the provisioner, or name another offering. |
| `offering <name> is reached from its own target alone` | Run the app on that machine, give the provisioner an external address, or name another offering. |
| `offering <name> did not make it within 15 minutes` | Read the claim's message. The claim goes on being made: redeploy once it is `ready`. |
| `the provisioner gave no <field>, which the need requires` (or `gave <field>, which is no field of the need`) | The provisioner does not match this need type: update it. |
| Any other text | The provisioner refused the claim, and this is its reason. |

A claim not ready is asked for again after 5 seconds, doubling to 60; a refused one every 10
minutes, and at the next deployment of the app or of the provisioner.

### `claim_need_renamed`

A version dropped a need whose claim holds data and declares a new one of the same type. It is
refused, so that the app does not start empty without you knowing. Keep the old name to keep
the data, or start empty by naming an offering for the new one, with the command the detail
prints.

### Refused commands

| Code | When |
| --- | --- |
| `validation_failed` | `offerings create`: the app `runs no healthy version yet`, does not declare exactly one `telo.run/provisioner+http` port, or is on a target being drained. `needs set --offering`: no such offering is open to the project, or it is the app's own; the message lists those that can be named. |
| `slug_taken` | There is an offering of that name. |
| `need_offering_exists` | The app already holds an offering, or you are removing an app, from a stage or altogether, that holds one, or draining its machine. |
| `need_claim_exists` | `offerings delete` while claims remain; the detail lists them, and why each one being deleted still is. |
| `need_claim_attached` | `claims delete` of a claim in use. Only detached claims are deleted. After a restore, also of one whose app's machine has not yet said what it runs. |

A public address that names a provisioner's port fails `routing_unavailable`: that port is
never public.
