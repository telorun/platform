---
status: draft
priority: high
depends-on: []
packages: [apps/console, apps/control-plane, apps/studio, apps/studio-server, packages/control-plane-client, packages/ui, docs]
refinement: not-ready
---

# Telo Console administers a control plane in the browser, and people manage their projects in Studio

## Problem

A control plane is run almost entirely from terminals.

- **The host's admin has no page.** Targets, base domains, tokens, trusts and the audit log are reachable only by `telo deploy …`. Giving apps a PostgreSQL takes about five commands across target settings, deployments, variables and offerings.
- **Sign-in is set up on the machine.** Identity providers, registration and accounts exist only as `telo-control-plane identity-providers …` and `users …`, run with `sudo` or `kubectl exec`.
- **The owner has no ordinary sign-in.** Each browser sign-in takes a new single-use code from the machine.
- **People cannot run their own projects.** An account has one role for a list of projects; only the host's admin creates a project or lets somebody into one. Studio creates a project or a stage only as part of a deploy, and manages neither.
- **Studio holds too much.** A host admin signed in to Studio gives its page their whole authority, and that page runs downloaded language engines and renders agent-written content.

The split people know from GitLab is missing: an area where admins run the installation, and projects their members run themselves.

This plan waits for the Telo release that ships `telo/plans/2027-01-01-project-members.md` (planned in telorun/telo): the deploy protocol's feature `members`. The pin moves to that release first. That release also has to say four things its plan does not say yet:

- A credential a host caps keeps its role in projects as its `Access.role`; the cap refuses requests of the host alone.
- `Placement.isolated?`: whether the target isolates what runs there, as `Target.isolated` says it, so a client that may not read targets can still warn.
- `Stage.role?`, in place of that plan's `Project.stages`: the role the caller's requests in that stage are judged by, protection included, so a deployer reads `viewer` in a protected stage that no grant of theirs names. `Project.role` is then the role for what belongs to the project as a whole, `Access.role` is null once a project gives the caller more than their own role, and a refusal names the stage where a role would do outside it.
- A project nobody was added to has no admin. `project_admin_required` refuses only the change that takes the last one.

## Constraints

None.

## Surface

**Added**

Pages:

- **Telo Console**, at `<address>/console`, with `/console/config.json` (`{ controlPlaneUrl, studioUrl }`) and `/console/assets/…`.
- `<address>/console#sign-in-code=tsc_…`: opens the console signed in by that code.
- `#invitation=tpi_…` at Studio's address: opens an invitation to a project.
- Studio: the **Projects** view of a control plane; **Telo Console** in the account menu of a host admin; the account menu for **This computer**.

Administration API, below `<address>/admin/v1`, for whoever administers the host: a sign-in whose client may, or an `admin` deploy token with no limit:

- `GET accounts` `listAccounts` (`cursor`, `limit`, `q`); `POST accounts` `createAccount` (`{ email, role?, memberships?, createsProjects? }` → 201 `{ account, passwordLink }`, or 200 where it takes over the account a provider's sign-in made).
- `GET accounts/{account}` `getAccount`; `PATCH` `updateAccount` (`{ email?, role?, createsProjects? }`, `If-Match`); `DELETE` `deleteAccount`.
- `POST accounts/{account}/password-links` `createPasswordLink` → 201 `{ url, expiresAt }`, told once.
- `POST accounts/{account}/block` `blockAccount`, `POST accounts/{account}/unblock` `unblockAccount`.
- `GET identity-providers` `listIdentityProviders` → `{ items, redirectUri }`; `POST` `createIdentityProvider`.
- `GET`, `PATCH` (`If-Match`) and `DELETE identity-providers/{identityProvider}`: `getIdentityProvider`, `updateIdentityProvider`, `deleteIdentityProvider`.
- `POST identity-providers/{identityProvider}/test` `testIdentityProvider` → `{ checks: [{ code, status, message }], trialSignInUrl }`, `status` being `pass` or `fail` and `code` being `provider_reachable` or `client_credentials`.
- `GET settings` `getSettings`, `PATCH` `updateSettings` (`If-Match`): `{ everyoneCreatesProjects, version }`.
- Shape `Account`: `id`, `name`, `email`, `isOwner`, `role` (null | `viewer` | `deployer` | `admin`), `createsProjects`, `passwordSetAt`, `identity` (`{ providerId, providerName }` | null), `blockedAt`, `createdAt`, `lastUsedAt`, `version`; `getAccount` adds `memberships`, each `{ projectId, projectName, role, stages }`. One is given as `{ projectId, role, stages? }`; `stages` is a list of ids, or null for no limit.
- Shape `IdentityProvider`: `id`, `name`, `type`, `issuer`, `clientId`, `clientSecretSetAt`, `registration`, `restrictions`, `role`, `projects`, `stages`, `createdAt`, `updatedAt`, `version`; `clientSecret` is taken and never answered. Its members are described under *Identity providers*.
- Problem codes: `identity_provider_unreachable` (422); and at 409 `account_exists`, `account_is_owner`, `account_is_self`, `password_not_allowed`, `identity_provider_exists`, `too_many_identity_providers`.

Sign-in:

- OAuth clients `telo-cli` and `console` beside `studio`.
- `/sign-in?trial=…`: the trial sign-in of a provider.

Deploy API: the feature `members`, and the optional members `Access.canCreateProjects`, `Access.administersHost`, `Stage.role`, `Placement.isolated` and `Discovery.console`, as the Telo release specifies them.

Other:

- Audit actions `identity_provider.tested`, `settings.updated`, and the protocol's `member.*` and `invitation.*`.
- Build-time variable `TELO_CONTROL_PLANE_CONSOLE`: the directory of the console's build, as `TELO_CONTROL_PLANE_STUDIO` is Studio's.
- `consoleUrl` in what `telo-studio-server sign-in -o json` prints.
- Documentation: the page `docs/console.md`.

**Changed**

- `/` where Studio is off: a 302 to `/console`. Studio's other paths keep today's page.
- `/console` and `/admin` become paths of the control plane's, no longer Studio's.
- A Studio sign-in never administers the host: such a request is 403 `insufficient_role`, naming the console and `telo auth login <address>`. A CLI signed in through the browser by a release before `telo-cli` was listed holds a Studio sign-in: it goes on deploying, and its first request of the host asks for that one command.
- `telo run --share` and `telo shares` ask a CLI signed in through the browser by an earlier release to sign in once more.
- An account's role holds for every project; its project and stage limits become memberships.
- `telo-control-plane users add --project` / `--stage` writes memberships; `users list` prints them.
- Maintenance keeps an account that registered itself and went unused for 90 days where it is a member of a project, has an own role or may create projects.
- `telo-control-plane users add` and `users reset` for the owner's address are refused, naming `telo-control-plane sign-in`.
- `createProject` and `listProjectPlacements`: open to whoever may create projects.
- `/sign-in?code=`: leads to the console where Studio is not served at the address.
- `telo-control-plane sign-in`, `control-plane.sh`, the chart's `NOTES.txt` and `telo-studio-server sign-in` also give the console's address.
- The owner can have an email and a password, and a provider that vouches for that email signs the owner in, as it does any account of `users add`. The sign-in page offers a password whenever any account has one, the owner's included.
- Studio calls Telo Cloud's own site "Telo Cloud's console", never "the console".

**Removed**

- Studio: the **Need offerings** button and dialog. Choosing an offering for a need, and an environment's claims, stay.

## Vocabulary

None.

## Impact

- **Performance:** A request of an account reads its memberships beside its account: one indexed read.
- **Complexity:** High. A second web app and two packages it shares with Studio, an administration API with its own schema, authority by client in the authorization server, and a store migration that turns limits into memberships.

## Solution

### Who does what where

| | Telo Console | Studio |
| --- | --- | --- |
| For | host admins | everyone, host admins included |
| Manages | targets and what runs there, base domains, default placement, need offerings, accounts, identity providers and registration, who creates projects, tokens, trusts, audit log | projects: stages, members, deployments; for a host admin, every project |

The commands on the machine stay, for the first start and for recovery.

### Roles and members

A request in a project is allowed if one of these alone allows it: the account's own role, which holds over every project; the live grant of the trust or provider registration that admits it; and its membership there. Two limited ones never add up. Being admitted at all — not blocked, its provider still there, its trust or restrictions still met — is asked first, and no membership answers it. Whoever one source alone makes `admin` with no limit of project or stage administers the host: an own role, a trust's live grant, or a deploy token's role. A provider's registration never gives `admin`, and a membership is of one project, so neither does.

- **Creating a project** makes the account that creates it, the owner's included, its `admin` in the same transaction. A project made by a deploy token or by a seeded offering has no member, and host admins govern it by their own role.
- **Deleting an account** deletes its memberships.
- **The clean-up of unused accounts** leaves alone an account that is a member of a project, has an own role or has `createsProjects` set. Nothing somebody gave is taken back by time.
- **Blocking** keeps memberships and makes them give nothing. The console then lists the deploy tokens that account made, since those go on working.
- **Tokens and trusts** are unchanged and stay the host admin's to make.

Access by an own role, a trust or a provider's registration is no membership, and the members list says in one sentence that it exists.

**The upgrade takes nobody's access and adds none.** An account limited to projects becomes a member of each with its role. Stage limits are split by project; a listed project none of the stages is in becomes `viewer`. An account limited to stages alone becomes `viewer` over every project and a member where its stages are. "No project" becomes no role. The role kept on an account a provider's sign-in made only records what it was first given, and nothing reads it today; the migration drops it, so what such an account may do stays its trust's or its provider's.

### Who creates projects

Host admins always. Others where `createsProjects` is set on their account, or `everyoneCreatesProjects` is set for the host. Both start unset. The console shows each as a switch of its own: **Everyone may create projects**, and one on each account, which reads as on and is disabled, saying why, while the first is on. Where a provider's registration is open with no restriction, the first says that anyone it signs in can then deploy here.

A person who may create a project sees the targets open to every project, neither drained nor deleted. Without a choice the placement is found as today: the default one, else the only one, else `placement_required`.

### Studio's authority and the console's

The control plane caps what a sign-in may do by the client it was made for:

| Client | Redirects to | Administers the host | In discovery |
| --- | --- | --- | --- |
| `telo-cli` | loopback, or a device code | as its account does | first |
| `studio` | as today | never | second |
| `console` | `<address>/console` alone | as its account does | no |

The cap refuses requests of the host and all of `/admin/v1`, and nothing else: an own role holds in every project from Studio too. Creating a project is judged by the account, so it works from Studio, and so does deploying on **This computer**. Studio reads `Placement.isolated` for the notice it shows today where a target does not isolate what runs there.

A refresh token works for its own client only. A `telo-cli` request at the token endpoint that carries an `Origin` is 403 `origin_not_allowed`, so no page can pass for the CLI. A sign-in for the console always shows a page that names Telo Console and never passes straight on to a provider.

`/admin/v1` refuses every `Origin` but the address's own and never answers a CORS header.

**By default Studio and the console share an origin, which is no boundary against a hostile script in Studio's own page.** The console keeps its refresh token in its tab, its access tokens in memory and one proof key no script can export in the browser; it cannot be framed and is cut off from a page that opened it. Studio's engines and its other tabs can reach the key but not the token, so they cannot use the sign-in. Studio opened in the console's own tab could, so links between the two, in both directions, open a new tab without an opener. A script inside Studio's page could still imitate a sign-in page there. Serving Studio at a host of its own (`TELO_CONTROL_PLANE_STUDIO_URL`, `studio.host`) ends that, and the docs recommend it wherever others than the host's admins use Studio. They also say what the cap leaves: such a script in a host admin's Studio can still change every project, so who wants less uses Studio with an account of a lesser role.

### Signing in to the console

**The first time**, the operator opens the link the install printed. The console then offers the owner an email with a password, set on the existing set-password page. It may be skipped, and the offer says what that costs: without one, every new tab of Telo Console takes a new code. The code remains the way back in.

**Afterwards** it is the ordinary sign-in page. A console sign-in ends 12 hours after it was made, however often it is refreshed; it outlives a reload, not its tab. Who is no host admin reads what the console is for, a link to Studio and how Studio desktop connects.

**From Studio desktop**, **Telo Console** in the account menu of **This computer** has the desktop shell run its own `telo-studio-server sign-in` and open the browser at the console, signed in. The shell tells Studio's page only whether that worked: the code never reaches the page.

### What the console holds

- **Overview**: what needs attention — targets not answering or failing a check, offerings unavailable, an owner with no password.
- **Targets**: add one with its enrollment command; settings from the form its driver describes; test, drain, undrain, revoke, delete; what runs there, by project, app and stage. Base domains and the default placement.
- **Need offerings**: register, choose projects, close, delete.
- **Install a provisioner**: below.
- **Sign-in**: providers in order, each with the redirect URI to register, registration, restrictions and what a registered account gets; who creates projects.
- **Accounts**: search, add with a set-password link, role, memberships (written with the protocol's `addMember`, `updateMember` and `removeMember`), block, delete.
- **Tokens, Trusts, Audit log**: with the audit log's filters.

Projects are managed in Studio, at the address or on the desktop, and with `telo deploy`. What comes from the environment or the chart is neither shown nor edited.

### Accounts

What each request does by whose account it names, judged from the left:

| | The owner | One's own | One of `users add` | One a provider's sign-in made |
| --- | --- | --- | --- | --- |
| `updateAccount`, `email` | by the owner alone, else `account_is_owner` | as its kind | taken | `password_not_allowed` |
| `updateAccount`, another `role` | `account_is_owner` | `account_is_self` | taken | taken |
| `updateAccount`, `createsProjects` | taken | taken | taken | taken |
| `createPasswordLink` | by the owner alone, else `account_is_owner`; `password_not_allowed` before an email is set | as its kind | taken | `password_not_allowed` |
| `blockAccount`, `deleteAccount` | `account_is_owner` | `account_is_self` | taken | taken |
| `unblockAccount` | taken | taken | taken | taken |

A deploy token is nobody's account: it is never "the owner" nor "one's own", whoever made it. So it is answered `account_is_owner` where only the owner may act, and never `account_is_self`. Every change is audited as its caller's, a token's included.

An address another account has is `account_exists`. An own role on a provider's account stands beside what the provider gives, and the provider must still admit the person.

`createAccount` is `users add`. For an address a provider vouches for, it takes over the account that provider's sign-in made, as today: the account keeps its id, sessions and provider sign-in, has the own role given, gains the memberships given, and the provider's grant and restrictions no longer apply. The console says so before it sends. `users add` and `users reset` for the owner's address are refused, naming `telo-control-plane sign-in`.

### Identity providers

The requests and the shape say what `identity-providers add` takes today. Both are unions on `type`, each branch holding its own lists alone:

| `type` | `restrictions` holds | `issuer` in `createIdentityProvider` |
| --- | --- | --- |
| `google` | `hostedDomains`, `emailDomains` | not taken |
| `github` | `organizations`, `emailDomains` | not taken |
| `microsoft` | `tenants` | not taken |
| `oidc` | `emailDomains` | required |

- `restrictions`: lists of strings. Any value of one list is enough, and every list that is not empty must be met.
- `registration`: `open` or `closed`, the default.
- `role`: `viewer`, the default, or `deployer`, never `admin`; `projects`: ids, or null for every project, `[]` by default; `stages`: ids, or null for no limit. Anything above a viewer of no project needs a restriction.
- An answer always has `issuer` and every list of its type, `[]` where none is set.
- `updateIdentityProvider` takes neither `type` nor `issuer`. A list it gives replaces the kept one, and one left out stays.
- Another type's list is `validation_failed` at its place: 400 when creating, 422 when updating.

**Testing a provider** checks that it answers and, as far as it says, that the client's credentials are right. It also gives a trial sign-in that ends on a page telling who the person is, whether they would be admitted and why not, and makes no account.

**Requests to an address an admin typed** keep today's policy: `https` only, no redirect followed, 5 seconds, 1 MiB, and no loopback, link-local, unspecified or multicast address. Private networks are allowed, since company providers live there. Endpoints a discovery document names are held to the same. A failure names the host and the kind of failure, never what was answered.

### Installing a provisioner

A guided flow for any published application: enter its `oci://` reference, choose or create a project and stage, and deploy. The **Telo version** field, which every deployment of the flow names, offers what `listTeloVersions` answers and takes any other as well; it starts as the telo of the environment's latest deployment, otherwise as the newest final release listed, and empty where none is. What an application declares is known once it is prepared, so the flow always deploys first. Where that fails `inputs_missing`, the console draws the form from the deployment's `spec.inputs` and `spec.needsReport`, keeps the values and deploys again. Where the target supplies one of the needs by a list of projects (`facts.suppliedNeeds`), the same screen says what is granted and adds the project. Once healthy, name the offering and choose who may use it.

It keeps no state: left half-way, there is an ordinary app in an ordinary project, choosing that project and app in the flow again shows the same form, and **Register** continues from there. It knows no provisioner by name; the docs give the reference of `cnpg`.

### What Studio gains

**Projects**, for each control plane with the feature, opens from the account menu and the Deployments tab, with no application open. It lists the projects the person has a role in, with **New project** where they may and **Accept an invitation**. A project has:

- **Overview**: each app and what each stage runs, leading to its deployments;
- **Stages**: add, rename, protect, order, default, placement, delete;
- **Members**: roles, stage limits, invitation links, leave;
- **Settings**: name, slug, delete.

What a role does not allow is shown disabled, with the reason. Telo Cloud's projects stay under Cloud.

### Where the code lives

- `apps/console`: the app, on Studio's stack. It is no release unit: the control plane embeds and carries it, and `telo-studio-server` with it, which stops with `bundle_missing` without.
- `packages/control-plane-client`: discovery, sign-in with proofs, and the deploy client, moved out of Studio. It stores nothing itself: each app gives it its store.
- `packages/ui`: the primitives and theme, moved out of Studio.
- The administration API is specified in the control plane's README, with one JSON Schema beside it. The server holds every request to it with the deploy protocol's validator, and its tests hold every answer to it, as those of `/runner/v1` do. The console's types are written by hand and its tests hold what it sends, and the answers they use, to the same schema.
- The units that ship any of these list them in `telo-workspace.yaml`.

No setting turns the console off, and there is no host of its own to configure.

### Work, in order

Two parts, each of which may be released when it is done.

**Projects and their people:**

1. The pin moves to the Telo release with `members`.
2. Store and roles: memberships, invitations, the one function that answers a role, the migration, the commands.
3. The deploy API's `members`. Only host admins create projects, as today.
4. The client `telo-cli`, listed before `studio`; neither is capped yet.
5. Studio: **Projects**, invitations and the account menu of This computer.

**The console**, which is released whole, since any of it alone leaves host admins without a place for something:

6. Who creates projects, and `/admin/v1`.
7. The client `console`, the cap of `studio`, the owner's email and password.
8. The two packages, moved out of Studio with no change of behaviour.
9. The console and its serving, in the image, the chart's notes, the install script and `telo-studio-server`.
10. Studio: **Telo Console** in the menu and from the desktop shell, offerings out.

Each part brings its documentation — self-hosting, Kubernetes, need offerings and Studio pages, the READMEs, and with the console `docs/console.md`, guides for `apps/console` and both packages, and the root guide's tables — and its release fragments for `apps/control-plane`, `apps/studio` and `apps/studio-server`.

### How it is verified

- For every pair of own role, live grant and membership, a test holds the answer: an own `deployer` who is `deployer` of a protected `production` deploys there and everywhere else, and one who is `admin` of `staging` is `deployer` outside it and cannot add a stage. Before and after the migration every account may do the same in every project, and a host admin demoted after it reaches nothing.
- After the first part alone, a host admin's Studio and CLI do everything they did before.
- A host admin's Studio sign-in deploys to a project they are no member of, and is refused every request of the host and all of `/admin/v1`; the same account's console sign-in is not.
- A CLI signed in by an earlier release as `studio` still deploys; `telo deploy targets list` names `telo auth login <address>`, and works after it.
- A console sign-in ends at 12 hours however often it is refreshed. In Chromium, Firefox and WebKit it outlives the round trip and a reload, and a worker of the origin, a second Studio tab and Studio opened from the console find no token.
- An account an unlimited `admin` trust admits opens the console before and after the migration, and neither once a `viewer` trust replaces it. An unlimited `admin` token makes and blocks an account and is `account_is_owner` for the owner's; a limited one is `insufficient_role`.
- After 91 days unused, of registered accounts only one with no membership, own role or `createsProjects` is gone.
- On a host whose newest listed telo is a candidate, the provisioner flow starts with the newest final release, and its first deployment is not refused.
- Removing a member from the administration API's schema, an answer or the console's type alone fails a test.
- One test per cell of the table under *Accounts*. Taking over a provider's account through `users add` and through `createAccount` leaves the same rows.
- A released CLI with a `studio` sign-in is asked once by `telo run --share`, and not again.
- A seeded project has no members and no warning, and a host admin adds its first from Studio, and from Studio desktop where Studio is off.
- Turning **Everyone may create projects** off leaves exactly the accounts switched on one by one able to create.
- An owner whose email a provider vouches for signs in through it as the same account, and a code still works afterwards.
- On desktop, **Telo Console** opens the browser signed in as the owner, and nothing sent to the page holds `tsc_`.
- No answer, log line or audit entry holds a client secret. A provider whose discovery names a loopback endpoint is refused.
- `/`, `/console` and Studio's paths answer as described with Studio at the address, at its own host and off, and below an address with a path.
- No path serves script somebody else wrote at or above `/console`.
- In a browser: a fresh install reaches a password sign-in with no second command; a provider is added, tested and signed in through; an invented provisioner with a required variable and a supplied need, from a test registry, is installed and registered, and leaving after the first failure and choosing its app again shows the same form.
- Studio shows a viewer, a deployer, an admin limited to a stage and a host admin exactly what each may do.

## Decisions

- **Accounts and providers are the control plane's own API, not the deploy protocol.** Other hosts implement that protocol, and how this one keeps its people is not theirs to copy; a provider type would also wait for a Telo release each time. Members are the protocol's, since Studio and the CLI manage them on any host.
- **`/admin/v1`, not `/console/v1`.** Programs use it too, with an `admin` deploy token: one can make tokens and trusts already, so refusing it here would protect nothing.
- **"Console".** It is what AWS, Google Cloud and MinIO call this, and what Telo Cloud's own is called. "Admin" is a role here, and "dashboard" reads as something to look at.
- **A separate app, not a part of Studio.** Studio edits; its page is the wrong place for the host's authority; and the console has to be there when Studio is off.
- **A path, not a host of its own.** It needs no DNS name or certificate and works by IP address and on loopback. Moving Studio away gives the isolation a second host would.
- **Capped by client, not by scope, resource or origin.** A page can ask for any of those; it cannot change which client its redirect address belongs to.
- **The cap is the host's requests alone.** Were an own `admin` role to give nothing in Studio's projects, one made by a deploy token or a seeded offering would be missing there, and a host admin would be worth less than a deployer.
- **Allowed by one source alone, not by the highest role.** With stage limits no role is the highest: one deployer reaches every open stage, another the protected one.
- **No projects section in the console.** Studio lists and manages every project for a host admin; a second one would have to be kept the same at every change.
- **Earlier CLI sign-ins are not moved to `telo-cli`.** A kept sign-in does not say whether a CLI or Studio desktop made it, and ending them all would sign Studio out too.
- **A limit on an account becomes a membership.** Kept on the account and shown as a member, it would survive the member's removal.
- **Two facts for who creates projects, not one setting of three values.** A chosen account would silently mean nothing while the setting said "host admins only".
- **No limit on projects per account.** Nothing bounds what runs inside one project, so a stranger would fill the host from the first.
- **A second way to sign in is offered, not demanded.** One person on one computer never needs it.
- **The console's token is kept in its tab, not in memory alone.** An owner without a password would need the machine at every reload.
- **Only the owner changes the owner's email and password.** Another admin who could would become the one account nobody can block or delete.
- **The owner gets a password, not a linked provider or a second account.** An email a provider vouches for already finds its account, and a second account would lose sight of the sessions and shares the owner has.
- **No fresh sign-in before a sensitive change.** Most people sign in through a provider, whose live session answers at once, so it would prove nothing about who sits there.
- **Settings from the environment are not edited here, nor shown.** A stored override would make the chart lie at the next upgrade, and each new variable would need a decision whether it gives away a secret.
- **No list of known provisioners.** It would put knowledge of single applications into the console and make everyone else's second class.

Two open drafts touch the same code; neither has to ship first. The password rules of `2027-01-01-attack-protection.md` hold for the owner's password too. `2026-12-29-git-repositories-in-studio.md` judges roles by the one function of this plan, and deleting an account deletes its memberships with its connections.

## Complete example after the change

### Installing

The operator installs the chart. Its notes say, before:

```text
Studio: https://telo.apps.example.com/

Sign in the first time with a single-use code, which makes the owner account:
  kubectl -n telo exec deploy/telo-control-plane -c control-plane -- /telo-control-plane sign-in
```

and after:

```text
Studio: https://telo.apps.example.com/
Telo Console: https://telo.apps.example.com/console

Sign in the first time with a single-use code, which makes the owner account:
  kubectl -n telo exec deploy/telo-control-plane -c control-plane -- /telo-control-plane sign-in
```

The command prints, before:

```console
$ kubectl -n telo exec deploy/telo-control-plane -c control-plane -- /telo-control-plane sign-in
telo auth login tsc_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJKYjRSdDlXcTJMeDdOYzVWbThLZDNIejZQczFGeTBHYTRUZTlVbzJYaTdjIn0
Good once, until 2027-02-01T10:15:00Z.
```

and after:

```console
$ kubectl -n telo exec deploy/telo-control-plane -c control-plane -- /telo-control-plane sign-in
telo auth login tsc_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJKYjRSdDlXcTJMeDdOYzVWbThLZDNIejZQczFGeTBHYTRUZTlVbzJYaTdjIn0
Or open https://telo.apps.example.com/console#sign-in-code=tsc_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJKYjRSdDlXcTJMeDdOYzVWbThLZDNIejZQczFGeTBHYTRUZTlVbzJYaTdjIn0
Good once, until 2027-02-01T10:15:00Z.
```

They open the link, set an email and a password, and need no terminal again.

On one computer, `telo-studio-server sign-in -o json` prints, before and after:

```json
{"signIn":"tsc_eyJhZGRyZXNzIjoiaHR0cDovLzEyNy4wLjAuMTo3NjAwIiwic2VjcmV0IjoiSmI0UnQ5V3EyTHg3TmM1Vm04S2QzSHo2UHMxRnkwR2E0VGU5VW8yWGk3YyJ9","url":"http://127.0.0.1:7600/sign-in?code=tsc_eyJhZGRyZXNzIjoiaHR0cDovLzEyNy4wLjAuMTo3NjAwIiwic2VjcmV0IjoiSmI0UnQ5V3EyTHg3TmM1Vm04S2QzSHo2UHMxRnkwR2E0VGU5VW8yWGk3YyJ9"}
```

```json
{"signIn":"tsc_eyJhZGRyZXNzIjoiaHR0cDovLzEyNy4wLjAuMTo3NjAwIiwic2VjcmV0IjoiSmI0UnQ5V3EyTHg3TmM1Vm04S2QzSHo2UHMxRnkwR2E0VGU5VW8yWGk3YyJ9","url":"http://127.0.0.1:7600/sign-in?code=tsc_eyJhZGRyZXNzIjoiaHR0cDovLzEyNy4wLjAuMTo3NjAwIiwic2VjcmV0IjoiSmI0UnQ5V3EyTHg3TmM1Vm04S2QzSHo2UHMxRnkwR2E0VGU5VW8yWGk3YyJ9","consoleUrl":"http://127.0.0.1:7600/console#sign-in-code=tsc_eyJhZGRyZXNzIjoiaHR0cDovLzEyNy4wLjAuMTo3NjAwIiwic2VjcmV0IjoiSmI0UnQ5V3EyTHg3TmM1Vm04S2QzSHo2UHMxRnkwR2E0VGU5VW8yWGk3YyJ9"}
```

The console reads where it is from `/console/config.json`; `studioUrl` is null where Studio is off:

```json
{ "controlPlaneUrl": "https://telo.apps.example.com", "studioUrl": "https://telo.apps.example.com/" }
```

Where Studio is off, the address itself leads there:

```http
GET /
```

```http
HTTP/1.1 302 Found
Location: https://telo.apps.example.com/console
```

Discovery lists the clients and the console; the members it had are as before:

```json
{
  "authorization": [
    { "type": "oauth", "issuer": "https://telo.apps.example.com", "clientId": "telo-cli", "resource": "https://telo.apps.example.com", "scopes": [] },
    { "type": "oauth", "issuer": "https://telo.apps.example.com", "clientId": "studio", "resource": "https://telo.apps.example.com", "scopes": [] },
    { "type": "sign-in-code", "url": "https://telo.apps.example.com/deploy/sign-in" },
    { "type": "token" },
    { "type": "id-token", "url": "https://telo.apps.example.com/deploy/id-token" }
  ],
  "console": "https://telo.apps.example.com/console"
}
```

To the operator's Studio, `getAccess` says that they administer the host and that this sign-in does not:

```json
{
  "principal": { "type": "user", "id": "acc_5Tq1Zr8mVn3Kx7Lb2Wd9Jc", "name": "owner" },
  "role": "admin",
  "projects": null,
  "stages": null,
  "expiresAt": "2027-05-02T10:15:00Z",
  "canCreateProjects": true,
  "administersHost": true
}
```

### Sign-in for the team

Under **Sign-in** they add Google: the console shows the redirect URI to register; they paste the client id and secret, limit it to the Workspace `acme.com` and open registration.

```http
POST /admin/v1/identity-providers
Authorization: Bearer tdt_invented
Content-Type: application/json

{
  "type": "google",
  "name": "Google",
  "clientId": "4711.apps.googleusercontent.com",
  "clientSecret": "GOCSPX-invented",
  "registration": "open",
  "restrictions": { "hostedDomains": ["acme.com"] },
  "role": "viewer",
  "projects": []
}
```

```http
HTTP/1.1 201 Created
ETag: "1"
Content-Type: application/json

{
  "id": "idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY",
  "name": "Google",
  "type": "google",
  "issuer": "https://accounts.google.com",
  "clientId": "4711.apps.googleusercontent.com",
  "clientSecretSetAt": "2027-02-01T10:20:00Z",
  "registration": "open",
  "restrictions": { "hostedDomains": ["acme.com"], "emailDomains": [] },
  "role": "viewer",
  "projects": [],
  "stages": null,
  "createdAt": "2027-02-01T10:20:00Z",
  "updatedAt": "2027-02-01T10:20:00Z",
  "version": 1
}
```

`getIdentityProvider` answers the same, and `listIdentityProviders` puts it in `items` beside `"redirectUri": "https://telo.apps.example.com/oauth/callback"`. They test it and run the trial sign-in (a program sends its `admin` token as above; the console sends its own):

```http
POST /admin/v1/identity-providers/idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY/test
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "checks": [
    { "code": "provider_reachable", "status": "pass", "message": "accounts.google.com answers." },
    { "code": "client_credentials", "status": "pass", "message": "The client id and secret are accepted." }
  ],
  "trialSignInUrl": "https://telo.apps.example.com/sign-in?trial=Vb8Nq3Kx6Ld1Zt9Wc4Hm7R"
}
```

The trial sign-in ends on a page:

```text
Google says you are Ana Nowak, ana@acme.com.
You would be admitted: your account belongs to acme.com.
No account was made. Close this tab.
```

Later they narrow it, and take it away; each change names the version it was read at:

```http
PATCH /admin/v1/identity-providers/idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY
If-Match: "1"
Content-Type: application/json

{ "registration": "closed" }
```

```http
HTTP/1.1 200 OK
ETag: "2"
Content-Type: application/json

{
  "id": "idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY",
  "name": "Google",
  "type": "google",
  "issuer": "https://accounts.google.com",
  "clientId": "4711.apps.googleusercontent.com",
  "clientSecretSetAt": "2027-02-01T10:20:00Z",
  "registration": "closed",
  "restrictions": { "hostedDomains": ["acme.com"], "emailDomains": [] },
  "role": "viewer",
  "projects": [],
  "stages": null,
  "createdAt": "2027-02-01T10:20:00Z",
  "updatedAt": "2027-02-02T09:00:00Z",
  "version": 2
}
```

```http
DELETE /admin/v1/identity-providers/idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY
```

```http
HTTP/1.1 204 No Content
```

A provider that does not answer is kept out:

```http
HTTP/1.1 422 Unprocessable Content
Content-Type: application/problem+json

{
  "type": "about:blank",
  "title": "identity provider unreachable",
  "status": 422,
  "code": "identity_provider_unreachable",
  "detail": "login.acme.com did not answer within 5 seconds."
}
```

Then they switch **Everyone may create projects** on:

```http
GET /admin/v1/settings
```

```http
HTTP/1.1 200 OK
ETag: "1"
Content-Type: application/json

{ "everyoneCreatesProjects": false, "version": 1 }
```

```http
PATCH /admin/v1/settings
If-Match: "1"
Content-Type: application/json

{ "everyoneCreatesProjects": true }
```

```http
HTTP/1.1 200 OK
ETag: "2"
Content-Type: application/json

{ "everyoneCreatesProjects": true, "version": 2 }
```

### An account for somebody outside

A contractor has no Google account at `acme.com`, so the admin makes one, in one project and one stage:

```http
POST /admin/v1/accounts
Content-Type: application/json

{
  "email": "cleo@example.net",
  "memberships": [
    { "projectId": "prj_3kLm8NbV0x2Qa7Rt5Yw1Ze", "role": "deployer", "stages": ["stg_8Yp4Hs1Dn6Vk3Jc9Tf2BxM"] }
  ]
}
```

```http
HTTP/1.1 201 Created
ETag: "1"
Content-Type: application/json

{
  "account": {
    "id": "acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH",
    "name": "cleo@example.net",
    "email": "cleo@example.net",
    "isOwner": false,
    "role": null,
    "createsProjects": false,
    "passwordSetAt": null,
    "identity": null,
    "blockedAt": null,
    "createdAt": "2027-02-01T11:00:00Z",
    "lastUsedAt": null,
    "version": 1
  },
  "passwordLink": {
    "url": "https://telo.apps.example.com/sign-in?invite=tin_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJSazdXcTJadDlMYzRYbjFCdjhNc1FwM1R5NlVhMEllNU9qMktoN0dmNERkIn0",
    "expiresAt": "2027-02-01T11:15:00Z"
  }
}
```

`GET /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH` adds to that account:

```json
{
  "memberships": [
    { "projectId": "prj_3kLm8NbV0x2Qa7Rt5Yw1Ze", "projectName": "shop", "role": "deployer", "stages": ["stg_8Yp4Hs1Dn6Vk3Jc9Tf2BxM"] }
  ]
}
```

The contractor is found again, here with the link unused and expired, gets another, and may later start projects of their own:

```http
GET /admin/v1/accounts?q=cleo&limit=50
```

```http
HTTP/1.1 200 OK
Content-Type: application/json

{
  "items": [
    {
      "id": "acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH",
      "name": "cleo@example.net",
      "email": "cleo@example.net",
      "isOwner": false,
      "role": null,
      "createsProjects": false,
      "passwordSetAt": null,
      "identity": null,
      "blockedAt": null,
      "createdAt": "2027-02-01T11:00:00Z",
      "lastUsedAt": null,
      "version": 1
    }
  ],
  "nextCursor": null
}
```

```http
POST /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH/password-links
```

```http
HTTP/1.1 201 Created
Content-Type: application/json

{
  "url": "https://telo.apps.example.com/sign-in?invite=tin_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJSazdXcTJadDlMYzRYbjFCdjhNc1FwM1R5NlVhMEllNU9qMktoN0dmNERkIn0",
  "expiresAt": "2027-02-02T09:15:00Z"
}
```

```http
PATCH /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH
If-Match: "1"
Content-Type: application/json

{ "createsProjects": true }
```

```http
HTTP/1.1 200 OK
ETag: "2"
Content-Type: application/json

{
  "id": "acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH",
  "name": "cleo@example.net",
  "email": "cleo@example.net",
  "isOwner": false,
  "role": null,
  "createsProjects": true,
  "passwordSetAt": "2027-02-02T09:05:00Z",
  "identity": null,
  "blockedAt": null,
  "createdAt": "2027-02-01T11:00:00Z",
  "lastUsedAt": "2027-02-02T09:06:00Z",
  "version": 2
}
```

A change of `email` or `role` is sent the same way: `{ "email": "cleo@example.org" }`, `{ "role": "viewer" }`. When the contract ends they are blocked, which `POST /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH/unblock` undoes with the same answer and `"blockedAt": null`:

```http
POST /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH/block
```

```http
HTTP/1.1 200 OK
ETag: "3"
Content-Type: application/json

{
  "id": "acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH",
  "name": "cleo@example.net",
  "email": "cleo@example.net",
  "isOwner": false,
  "role": null,
  "createsProjects": true,
  "passwordSetAt": "2027-02-02T09:05:00Z",
  "identity": null,
  "blockedAt": "2027-04-30T16:00:00Z",
  "createdAt": "2027-02-01T11:00:00Z",
  "lastUsedAt": "2027-04-29T12:00:00Z",
  "version": 3
}
```

```http
DELETE /admin/v1/accounts/acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH
```

```http
HTTP/1.1 204 No Content
```

`createAccount` with `{ "email": "ana@acme.com", "role": "admin" }`, an address Google vouched for when Ana signed in, takes that account over and answers 200 with it: the same `id`, `"role": "admin"` and `"identity": { "providerId": "idp_6Gt2Wm9Xc4Rb7Ln1Qz5KdY", "providerName": "Google" }`, beside a `passwordLink`.

Nobody blocks the owner:

```http
POST /admin/v1/accounts/acc_5Tq1Zr8mVn3Kx7Lb2Wd9Jc/block
```

```http
HTTP/1.1 409 Conflict
Content-Type: application/problem+json

{
  "type": "about:blank",
  "title": "account is owner",
  "status": 409,
  "code": "account_is_owner",
  "detail": "The owner cannot be blocked or deleted."
}
```

The other refusals have the same form:

| Request | Answer |
| --- | --- |
| `createAccount` for an address in use | 409 `account_exists`: "ana@acme.com belongs to another account." |
| `deleteAccount` of one's own | 409 `account_is_self`: "You cannot block or delete your own account, or change its role." |
| `createPasswordLink` for an account made through GitHub | 409 `password_not_allowed`: "octocat signs in through GitHub and has no password here." |
| `createPasswordLink` for the owner before an email is set | 409 `password_not_allowed`: "Set the owner's email first." |
| `createIdentityProvider` of an issuer or name that is there | 409 `identity_provider_exists`: "Google is already set up for https://accounts.google.com." |
| `createIdentityProvider` past 16 | 409 `too_many_identity_providers`: "There are 16 identity providers, the most there can be." |
| `createIdentityProvider`, `github` with `hostedDomains` | 400 `validation_failed` at `/body/restrictions/hostedDomains`: "is not a member" |
| `telo-cli` at `/oauth/token` with an `Origin` | 403 `origin_not_allowed`: "A page cannot sign in as telo-cli." |

The same account made on the machine, and the list, before:

```console
$ sudo telo-control-plane users add cleo@example.net --role deployer --project shop --stage staging
Set-password link for cleo@example.net, single use, valid 15 minutes:
  https://telo.apps.example.com/sign-in?invite=tin_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJSazdXcTJadDlMYzRYbjFCdjhNc1FwM1R5NlVhMEllNU9qMktoN0dmNERkIn0
$ sudo telo-control-plane users list
acc_5Tq1Zr8mVn3Kx7Lb2Wd9Jc  owner             admin     all projects                     sign-in code
acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH  cleo@example.net  deployer  projects: shop, stages: staging  invited
```

After, `users add` is written the same and the list reads:

```console
$ sudo telo-control-plane users list
acc_5Tq1Zr8mVn3Kx7Lb2Wd9Jc  owner             admin  every project                   password set
acc_2Bn7Xk4Wq9Zs5Mv1Lc8RtH  cleo@example.net  -      shop: deployer (staging)        invited
```

### A CLI signed in before the upgrade

```console
$ telo deploy targets list
error  This sign-in does not administer the host. Run `telo auth login https://telo.apps.example.com`, or open https://telo.apps.example.com/console.  insufficient_role
```

After that one command it works. The refusal, which a Studio sign-in is answered as well:

```http
HTTP/1.1 403 Forbidden
Content-Type: application/problem+json

{
  "type": "about:blank",
  "title": "insufficient role",
  "status": 403,
  "code": "insufficient_role",
  "detail": "This sign-in does not administer the host. Run `telo auth login https://telo.apps.example.com`, or open https://telo.apps.example.com/console.",
  "requiredRole": "admin",
  "stageId": null
}
```

### Databases for the apps

Under **Need offerings** they choose **Install a provisioner**, enter `oci://ghcr.io/telorun/provisioners/cnpg@0.2.0`, create the project `platform` with the protected stage `production`, leave **Telo version** at the newest release, and deploy. It fails `inputs_missing`; the console asks for `CNPG_IMAGE` and says that `platform` needs namespace access on the target `local`. They fill in the one, confirm the other, and deploy again. Once it is healthy they register it as `postgres`, open to every project.

### A user

Ana opens Studio, signs in with Google, and creates the project `shop` with the stages `staging` and `production`, the second protected. Under **Members** she makes a link for a deployer of `staging` and sends it to Bo: `https://telo.apps.example.com/#invitation=tpi_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuZXhhbXBsZS5jb20iLCJzZWNyZXQiOiJNbjZCdjNDeDlabDJLajVIZzhGZDFTYTRQbzdJdTBZdDNSZTZXcTlMazIifQ`. Bo opens it, signs in with Google, accepts, and deploys to `staging`; `production` is there to see, with its button disabled and the reason beside it: `listStages` answers Bo `"role": "deployer"` for `staging` and `"role": "viewer"` for `production`, each stage's `placement` with `"isolated": true`. Neither of them can open the console.
