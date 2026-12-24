---
status: done
priority: high
depends-on: []
packages: [apps/control-plane, apps/studio, docs]
refinement: ready
---

# Self-registration through Google, GitHub and Microsoft

## Problem

A control plane cannot let people in by themselves with the accounts they already have. `cp.telo.run` ("Telo Playground") exists so anyone can try Telo, and an organization hosting its own control plane wants its members, and nobody else, to get an account by signing in.

- **One provider, and only standard OpenID Connect.** `identity-provider set` keeps a single issuer. GitHub's documented sign-in for OAuth apps gives no ID token, and Microsoft's any-account sign-in names an issuer per tenant, which the exact issuer check refuses.
- **A trust is the only way to admit someone, and it is the wrong tool for the public.** A trust with no claim admits every user of an issuer, but the same trust also exchanges any ID token of that issuer for a deploy token. A trust cannot express an email domain, a GitHub organization or Microsoft's many tenants.
- **An email match can hand over an account.** Any verified email signs in to the `users add` account of that address, an admin's included, even where the provider is not authoritative for the address.
- **Someone who leaves an organization keeps access.** Their sign-in is never checked at the provider again and lasts up to 90 days.
- **Nothing bounds a stranger.** `TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER` counts running sessions only, so one account keeps any number of suspended ones for 30 days, each with its storage. Lifetimes are constants, terms are never asked, `users remove` finds an account by email only and is no ban, and accounts are never cleaned up.
- **Sessions past the 500th are never tended.** The tend reads the first 500 sessions (and shares) by id and never the rest, which therefore never idle out and are never deleted. A public control plane gets there quickly.

## Constraints

it must take one click on the provider button to be able to start running Telo apps

## Surface

**Added**

- `telo-control-plane identity-providers add <google|github|microsoft|oidc> --client-id <id> --client-secret-file <file|->` — adds a provider people sign in through. Also takes:
  - `--name <name>` — its name and its button's label; `Google`, `GitHub`, `Microsoft`, or the issuer's host for `oidc`, where left out.
  - `--issuer <url>` — required for `oidc`, refused for the others.
  - `--registration open|closed` — whether people it signs in get an account by themselves; `closed` where left out.
  - `--hosted-domain <domain>` (`google`), `--email-domain <domain>` (`google`, `github`, `oidc`), `--tenant <tenant id or domain>` (`microsoft`), `--organization <login>` (`github`) — the restrictions, each repeatable.
  - `--role viewer|deployer`, `--project <id|slug>`, `--stage <id|slug>`, `--all-projects`, `--no-projects` — what a registered account may do; `viewer` with no project where left out.
- `telo-control-plane identity-providers update <name>` — every flag of `add` but the type and `--issuer`, `--name` renaming it, and `--no-hosted-domain`, `--no-email-domain`, `--no-tenant`, `--no-organization`.
- `telo-control-plane identity-providers list`, `identity-providers remove <name>`.
- `telo-control-plane users block <email|id>`, `users unblock <email|id>`.
- `TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER` (chart `sessions.maxKeptPerOwner`) — the most sessions one account keeps, running or not; no cap where unset; refuses the start below `TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER`.
- `TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS` (chart `sessions.maxRunningSeconds`) — 600 to 21600, default 21600.
- `TELO_CONTROL_PLANE_SESSION_RETENTION_SECONDS` (chart `sessions.retentionSeconds`) — how long a suspended or failed session is kept, 3600 to 3153600000, default 2592000.
- `TELO_CONTROL_PLANE_TERMS_FILE` (chart `terms.title`, `terms.body`) — a closed YAML file of `title` and `body`, accepted by signing in; once they change, nobody opens a session before accepting the new ones.
- Sign-in page: the title "Sign in to `<name>`", a **Continue with `<provider name>`** button per provider with the provider's icon, the fold **Other ways to sign in**, the sentence "By signing in you accept the Terms of `<name>`." with its fold **Terms of `<name>`**, the button **Use another account**, and the page "Your account on `<name>` is blocked."
- Audit actions `identity_provider.added`, `identity_provider.updated`, `identity_provider.removed`, `account.blocked`, `account.unblocked`, and `account.updated` (`users add` on an account made at a provider sign-in).

**Changed**

- `POST /runner/v1/sessions` and `POST /runner/v1/sessions/:id/resume` answer `428 terms_required`, with the terms, to an account that has not accepted the terms in force, and take `x-telo-accepted-terms: <version>` to accept them.
- Studio shows changed terms when it resumes a session, as it does when it creates one.
- An `oidc` provider links a verified email to a `users add` account only while its registration is closed or restricted; Google's only for an address Google is authoritative for.
- A sign-in of an account a trust or a restriction admits ends after 7 days instead of 90, those already begun included.
- An account that registered itself is deleted once unused for 90 days, and made again at its person's next sign-in.
- `users list` shows each account's id, provider and whether it is blocked; `users remove` takes an email or an id; `users reset` refuses an account made at a provider sign-in, naming `users add`.
- `users add` for the address of an account made at a provider sign-in makes it a `users add` account instead of refusing.
- A person nobody admits is told so without the name of a trust or of what would admit them.
- The audit entries of an editor session made or deleted name the account by its id, without its email.
- The audit action `account.created` names the `provider`, `account.removed` carries `reason: "unused"` and `session.deleted` `reason: "kept_limit"` where that is why.
- Every session and share is tended, however many there are.

**Removed**

- `telo-control-plane identity-provider set | show | unset`, replaced by `identity-providers`.
- Audit actions `identity_provider.set`, `identity_provider.unset`.

## Vocabulary

None.

## Impact

- **Performance:** opening a session compares one version kept on the account; a request of an account made at a provider also reads that provider and compares its restrictions with the claims kept; the tend's cost follows the sessions that run and those that are due, instead of a fixed 500.
- **Complexity:** in `apps/control-plane`, but for Studio accepting changed terms at a resume: three provider types beside `oidc` behind one interface, a registration policy with four restrictions, one more step and a 7-day bound in what an account may do, blocking, terms, the deletion of unused accounts and of sessions past the kept cap, a rewritten tend, three further settings, one table and one migration.

## Solution

### Providers

The control plane keeps up to 16 named providers, one per issuer, names unique whatever their case. Each has a type that says how a person is verified and what identifies them:

| Type | Verified by | Issuer an account and a trust name | Subject |
| --- | --- | --- | --- |
| `google` | ID token | `https://accounts.google.com` | `sub` |
| `microsoft` | ID token by the `common` keys; its issuer must be the one of the token's own tenant | `https://login.microsoftonline.com/<tenant id>/v2.0` | `oid` |
| `github` | the authorization code with PKCE, then `GET https://api.github.com/user` | `https://github.com/login/oauth`, the issuer GitHub's own OAuth metadata names | the numeric user id |
| `oidc` | ID token, as today | its issuer | `sub` |

- A trust matches a GitHub person by `sub` alone, the numeric user id: a login can be renamed and taken by somebody else, and a name is free text. Both are only shown. It matches a Google or Microsoft person by the claims of their ID token.
- GitHub is asked for no scope, `user:email` only with `--email-domain` and `read:org` only with `--organization`. Its access token is used for those reads and never stored; that one token is deleted at GitHub and the person's approval of the app is left, so GitHub asks for it once, and again only when an `update` adds a scope.
- Microsoft's email is dropped before anything is kept.
- Every provider uses the redirect URI `<address>/oauth/callback`. An answer is taken only from the provider the sign-in was sent to.
- `oidc` with Google's issuer is refused, naming `add google`.
- `add` asks the provider before anything is written, as `set` does today. A tenant's domain and an organization's login are resolved to ids, and the ids kept, since a name can be handed on; `update` asks the provider only for those it does not keep already, so any other change is made while the provider cannot be reached.

**The provider kept today** is moved into the table by `serve` at its first start: as `google` where its issuer is Google's, otherwise `oidc`, registration closed, its accounts and trusts working on. The old setting stays, unread, so an older replica works through a rolling upgrade; a later release deletes it.

**Removing a provider** ends the sign-ins of the accounts made through it. The accounts stay, and adding the provider again finds them. `users add` accounts keep their password sign-ins.

### Registration

With `--registration open`, whoever the provider signs in and every restriction admits gets an account. The restrictions narrow it: any value of one flag is enough, and every flag given must be met. Domains match exactly, never a subdomain.

| Restriction | What proves it |
| --- | --- |
| `--hosted-domain` | Google's `hd` claim: the account belongs to that Google Workspace |
| `--email-domain` | an address at the domain the provider says is verified: the person confirmed it once, not that they still belong |
| `--tenant` | the tenant that issued the sign-in, its guests included |
| `--organization` | the organization's id among the active memberships GitHub lists for the person |

- `--email-domain` for `google` prints that a verified address at a domain is not membership of its Workspace, and names `--hosted-domain`. For `microsoft` it is refused, naming `--tenant`.
- **Guests of a Microsoft tenant.** With exactly one `--tenant`, people are sent to that tenant's sign-in. With several they go through Microsoft's common sign-in, which signs a guest in at their own organization unless they choose **Sign-in options**, then **Sign in to an organization**, and name the tenant's domain; the command says so.
- **A GitHub organization may block apps it does not own.** `--organization` prints that the app is to be registered in the organization's own settings. A list without the organization, or a 401, 403 or 404, admits nobody; the log says what GitHub answered. A 429, a 5xx or no answer says GitHub cannot be reached now and changes nothing kept.
- After every change the command says who may register now. Open with no restriction, it also says that they may run code on every target that takes sessions, and names the guide's section on running a public control plane.

**What an account may do** is the first of these that applies, read at every request:

1. its own grant: the owner's and a `users add` account's;
2. the grant of a trust that matches it;
3. its provider's registration grant, where it registered (it signed in at least once while registration was open and admitted it) and still meets the restrictions;
4. nothing: it is refused, not deleted.

The registration grant is a viewer with no project unless the provider's flags say more: it runs sessions and shares and sees no deployment. More is refused without a restriction, and so is clearing the last restriction while more is granted. `admin` is never granted by registration, and `deployer` needs `--project` or `--all-projects`.

**When it is judged.** Restrictions are judged at every sign-in from what the provider says, and at every refresh and request from what it said last. Tightening one ends at once the sign-ins it no longer admits; a fact never asked for counts as not met until the person signs in again. Closing registration stops new accounts only, so a closed provider's restrictions and grant still hold for those who registered.

**Who leaves.** While a trust or a restriction is what admits an account, its sign-in lasts 7 days at most, so a person who left their organization keeps access no longer than that. Unrestricted registration and `users add` accounts keep today's 90 days: a person added with `users add` is removed with `users remove`.

**A refusal** is a 403 page with one wording for every reason. **Use another account** goes back to the provider asking which account to use. The reason is in the log, never on the page or in the audit log. The one other refusal is a blocked account's, which says that it is blocked: the person is known by then, and another account is not what helps them.

### Email and `users add` accounts

A sign-in links to a `users add` account by email only where the provider is authoritative for the address: Google's verified address with a Workspace or at `gmail.com`; an `oidc` provider's verified address unless its registration is open with no restriction; GitHub's and Microsoft's never. Only such an address is kept as the account's email; others are shown and never matched. Accounts linked before stay linked, since they are bound to the issuer and subject.

`users add` for an address such an account holds makes it a `users add` account: it keeps its id, sessions and provider sign-in, has the role given, and neither the provider's grant nor its restrictions apply to it any more.

Each provider's account is an account of its own: a person who signs in with Google and later with GitHub has two, with separate sessions.

### The sign-in page

The page is titled "Sign in to `<name>`". It shows a button per provider in the order they were added, then the email, password and sign-in code under **Other ways to sign in**, open where there was an error. With no provider it is as today. With exactly one and no terms set, a sign-in still goes straight to it under today's rule; with terms set the page is shown, since it is where they are accepted.

**Every provider button carries its provider's icon**, left of the text:

| Type | Icon |
| --- | --- |
| `google` | Google's "G" in its standard colours, never recoloured |
| `github` | GitHub's mark, black on the light page and white on the dark one |
| `microsoft` | Microsoft's four-colour logo, never altered |
| `oidc` | a neutral key, the same for every such provider |

The icon follows the type, so a renamed provider keeps it. The provider buttons are full width and alike in size and weight, none highlighted over another, with a light and a dark form as the page has. The icons are part of the page itself: nothing is fetched from a provider, and the page's content security policy stays as strict as it is. An icon is hidden from screen readers, since the button's text names the provider. A sign-in that goes straight to the one provider shows no page and so no icon.

**The click on the provider button is the last thing asked before running.** Studio's **Sign In** leads to the page, and the one click on its provider button accepts the terms, registers the person and signs them in: the control plane shows no page of its own afterwards (no profile form, no email confirmation, no terms prompt), and Studio returns with its session starting, so **Run** works. Only the provider's own pages can come between: choosing an account, and its consent the first time.

The same page serves Studio, Studio desktop, `telo auth login` and devices, so none of them changes.

### Limits

- **Kept sessions.** At the cap, a new session deletes the account's longest suspended or failed one, in the transaction that creates it, and records it as `session.deleted` with `reason: "kept_limit"`. Where all are running the answer is `429 too_many_sessions`, as defined. What is lost is the session's app data and agent conversation; the workspace's files are the editor's. The docs say so.
- **Running time.** The control plane suspends at the setting. The front's own 6 hours stays the ceiling, so nothing reaches the front and no protocol changes.
- **Terms.** The sign-in page states that signing in accepts them, above every way to sign in, and shows them in a fold. The version the page showed, a hash of the title and body, and the time are kept on the account when the sign-in completes, so a new person is never asked again. **They are checked where a session opens**, made new or resumed: for an account that has not accepted the version in force, because the terms changed or were set after it signed in, the answer is `428 terms_required` with the terms. Studio shows them in the dialog it has, and accepting opens the session with the version, which the control plane keeps on the account; declining opens nothing, so nothing runs. Nobody is signed out, and a session already running goes on, for `TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS` at most, before its next resume asks. `GET /runner/v1/capabilities` does not name the terms, since it is answered before anyone is known and Studio would ask every new visitor.
- **Unused accounts.** An account that registered itself, not used for 90 days and owning no session or share, is deleted. Use is a sign-in or a refresh, kept to the hour, and all of it is checked again in the transaction that deletes. The owner, a `users add` account, an account only a trust admitted and a blocked account are never deleted this way. The audit log is left as it is; the entries of editor sessions, the only ones a visitor makes that held an email, hold the account's id alone from now on.
- **Blocking** ends the account's sign-ins, deletes its shares and refuses it from then on, the running control plane suspending its sessions within seconds, with "Your account on `<name>` is blocked." `users remove` alone is no ban, since the person registers again.
- **The tend** reads, in pages to the end, every session that is starting or running, and of the others only those due: past their retention, or stopped and done with. Shares follow the same rule: those past their retention and those whose relay is gone. Its lease is renewed at each page. Suspending or failing a session drops its held open requests, as deleting it does.

### Documentation and release

- `docs/self-hosting.md`: registering the app at each provider (GitHub's in the organization's settings), the restrictions, what each proves and what a guest of one of several Microsoft tenants does, a trust for one GitHub person and where to read their id, kept apart from the GitHub trusts that admit a repository's workflows, how long a sign-in lasts and what to do when someone leaves, what happens when the terms change, and a section "Running a public control plane": a target that runs nothing else, a sandboxed RuntimeClass on Kubernetes, private ranges in `network.egressExcept`, a base domain registered separately and on the Public Suffix List, a storage quota, no session agent whose key has no spending limit, and that a flood of unfinished sign-ins answers `temporarily_unavailable` until it stops.
- `docs/kubernetes.md` (the chart's values and commands), `docs/environment-variables.md`, `docs/studio.md` (kept sessions, changed terms), Studio's `CLAUDE.md`, the control plane's README and `CLAUDE.md`.
- The host command and `compose.yaml` in `apps/control-plane/install/`, with the terms file mounted as the session agent's is; the chart and its `values.schema.json`.
- The runner protocol's README in `telorun/telo` says that a resume, as a new session, may be answered `428 terms_required` and carries the accepted version: a pull request of its own there. The code, its shape and the header exist in the pinned release, so nothing here waits for it.
- An `Added` fragment for `apps/studio`, and fragments for `apps/control-plane`, one per kind: `Added`, naming the replaced `identity-provider` commands and the 7-day sign-in of trusts; `Security`, for the email match; `Fixed`, for the sessions never tended.

### Verify

- With a fake provider of each type: a person registers, signs in again to the same account, and gets a viewer with no project; `getAccess` reaches no project and a session is created.
- A trust of a tenant's issuer admits a Microsoft user; an answer from another provider than the one asked is refused; a changed Microsoft client id keeps every account.
- A trust on a GitHub person's `sub` admits them, and still does after they rename; one on `preferred_username` admits nobody, and the log names the missing claim.
- With two tenants `add` and `update` print the guest line, with one they do not.
- A registration, an unused account's deletion, a session deleted at the kept cap and `users add` on a provider's account each write one audit entry, under the action and metadata named above.
- Each restriction admits and refuses, alone and with another flag; a subdomain is refused; a value given to `update` replaces the list.
- Under `--hosted-domain acme.com`, a consumer Google account with a verified address at `acme.com` neither registers nor reaches the admin added as that address.
- Tightening a restriction ends a sign-in at its next request; closing registration does not.
- A sign-in under a restriction or a trust ends after 7 days and one under unrestricted registration does not; adding a restriction ends one older than 7 days at its next request.
- An account a trust made under closed registration is refused once the trust is deleted; one that registered keeps registration's grant.
- After `users add`, the account keeps its id and sessions, has the new role, outlives a tightened restriction, and is never deleted as unused.
- Opening registration never lets the `id-token` exchange issue a deploy token.
- A role above viewer without a restriction is refused, and so is clearing the last restriction under one.
- GitHub answering a list without the organization, or 403, refuses the person; a 503 ends nobody's sign-in and changes nothing kept.
- Renaming a provider keeps every sign-in; a name differing only in case from another is refused.
- An answer reaching the callback twice, or from an earlier round, is told that the sign-in is over.
- A control plane upgraded with a provider set keeps its accounts, trusts and secret; one replica of each release serves meanwhile, and the older one gives a registered account nothing.
- With 501 sessions the last by id idles out, and 501 shares whose relay is gone do not hold back the retention of others. A round longer than the lease keeps it, and a round over suspended sessions that are not due writes none of them.
- At the kept cap the longest suspended session goes and no running one does; two creates at once never pass the cap.
- A session is suspended at the running setting and deleted at the retention setting; a suspended one holds no open request.
- In a browser, with terms set and with none: a person new to the control plane presses one provider button, meets no other page or dialog of the control plane or Studio, and **Run** starts their app. With one provider and with three.
- The sign-in page with a provider of each type, in light and dark and at phone width: each button shows its type's icon beside its text, all of one size; a renamed provider keeps its icon; the page asks no other host for anything, and each button's accessible name is its text alone.
- An account that accepted the terms at sign-in creates and resumes a session with no `x-telo-accepted-terms`. After the terms change it stays signed in and its running session goes on; its next new session and its next resume are each `428 terms_required` until it accepts. In Studio the dialog shows the new terms on opening the workspace and on a **Run** that resumes a suspended session; accepting opens the session, a waiting **Run** then starting its app, declining opens nothing, and no later opening asks again, from another browser either. An account signed in before any terms were set is asked the same way.
- An account refreshed daily is never deleted as unused. One that registered goes after 90 days, but not while it owns a session kept longer than that; one only a trust admitted stays. No editor-session or sign-in entry made since the upgrade holds its address.
- A blocked person is refused at every provider sign-in of that account until unblocked.
- The SQLite and the PostgreSQL suites both pass.
- By hand, once, against real Google, GitHub and Microsoft apps, before `cp.telo.run` opens registration; for `--organization`, with one app the organization owns and one it does not; for `--tenant`, a guest with one tenant, and with two through **Sign in to an organization**, reaching the same account.

## Decisions

- **Registration is a policy of the provider, not a trust.** A trust also admits the token exchange, and cannot express an organization, an email domain or many tenants. A trust stays the tool for claims and CI, and wins where both match.
- **Closed is the default**, so upgrading or adding a provider admits nobody new.
- **No account kind of its own for who registered.** The account keeps when it registered, and what it may do is derived at each request. A second kind would need its transitions written, and an older replica reads an unknown kind as its stored role.
- **Microsoft accounts are told by `oid`, not `sub`:** `sub` changes with the app registration, which would orphan every account.
- **`--hosted-domain`, not `--workspace`:** it is Google's own term, and a workspace is something else in Telo.
- **Restrictions are held continuously, "open" is not.** A restriction says who belongs; closing says nobody new joins.
- **A shorter sign-in, not the provider's refresh token,** bounds how long someone who left keeps access. Keeping refresh tokens would add a consent screen and a store of foreign credentials. The 7 days are fixed: a setting would be a value to choose for a need nobody has stated.
- **A GitHub person is read from GitHub's API, not an ID token.** GitHub's metadata advertises ID tokens, but its documentation for OAuth apps describes none, and the login, addresses and memberships come from the API in any case.
- **GitHub membership is proven by the list alone,** so nothing rests on what GitHub answers for an organization that blocks the app. A GitHub App loses: an owner would also have to install it.
- **Open registration is announced, not confirmed by a second flag,** which would repeat what `--registration open` says.
- **The oldest suspended session is deleted, not the new one refused:** Studio offers no list of sessions to delete from, so a refusal would strand a visitor who cleared their browser.
- **The tend reads what runs and what is due.** Reading every suspended session each round loses, since a round then takes minutes; so does rendering only on a changed key or origin, since a forgotten input leaves live sessions stale.
- **Audit entries are not rewritten when an account goes;** a visitor's email is not written into them in the first place.
- **Unfinished sign-ins stay rows under today's bound.** Only a deliberate flood reaches it. Sealing them into the page and `state` loses: it needs a second format and a stored marker to refuse a second use.
- **Only who registered is cleaned up, after a fixed 90 days.** A trust's people were chosen by an admin, and a setting would be a value to choose for a need nobody has stated.
- **People, organizations and tenants are matched by id, never by a name** that can be handed on. A trust on a GitHub login loses for that reason.
- **Several Microsoft tenants are one provider,** though their guests then take two more steps. A button per tenant would make every member pick theirs at each sign-in.
- **Providers have names, not types, as identity,** so two `oidc` providers can exist; `update` exists so a policy change needs no secret.
- **No provider buttons in Studio.** The one page serves every client; buttons in Studio would need Telo's discovery to list providers.
- **The icons are drawn in the page's own HTML.** `lucide-react` carries no brand logos and the page has no script, so the rule for Studio's icons does not reach it; loading them from the providers would tell each of them who opens the page. An `oidc` provider takes no icon of its own: that would be an upload to store and serve for a need nobody has stated.
- **Terms are accepted by signing in, and checked when a session opens.** A prompt for every new person after the sign-in would be a second click before running. No app runs without a session, so the check stands where the runner protocol and Studio already have it instead of at every run; a resume is checked too, or who keeps resuming one session would never be asked. Waiting for the next sign-in could take 90 days, and ending sign-ins would sign everyone out over a typo.
- **No playground mode, captcha or email verification of our own.** The providers verify people, and the limits are settings any control plane can use.
- **Apple is not offered:** its client secret expires and must be made again.
- **One plan:** open registration is not safe without the limits.

## Examples

### An organization on Google Workspace

Before, one provider, and a trust written by an admin from another machine:

```console
$ sudo telo-control-plane identity-provider set --issuer https://accounts.google.com --client-id 402917.apps.googleusercontent.com --client-secret-file /root/google-secret
Sign-in through https://accounts.google.com is on. Redirect URI to register there: https://telo.apps.acme.com/oauth/callback
Nobody from it has an account until a trust matches: telo deploy trusts add oidc --issuer https://accounts.google.com --claim <name>=<value> --role <role>
$ telo deploy trusts add oidc --issuer https://accounts.google.com --claim hd=acme.com --role deployer --project shop
```

After:

```console
$ sudo telo-control-plane identity-providers add google --client-id 402917.apps.googleusercontent.com --client-secret-file /root/google-secret --registration open --hosted-domain acme.com --role deployer --project shop
Google is on. Redirect URI to register there: https://telo.apps.acme.com/oauth/callback
Only accounts of acme.com may now register, as deployer of shop.
```

### The same organization, on Microsoft, GitHub and a provider of its own too

```console
$ sudo telo-control-plane identity-providers add microsoft --client-id 6f1b2c9e-0d53-4a7e-9a51-3f1f0c7d2b10 --client-secret-file /root/microsoft-secret --registration open --tenant acme.com --tenant 9b7f4d0a-52c1-4c1e-8f0b-6a2d1f3e4c55
Microsoft is on. Redirect URI to register there: https://telo.apps.acme.com/oauth/callback
Only accounts of the tenants acme.com, 9b7f4d0a-52c1-4c1e-8f0b-6a2d1f3e4c55 may now register, as viewer of no project.
A guest of one of them must choose "Sign-in options", then "Sign in to an organization" on Microsoft's page. With a single --tenant they need not.

$ sudo telo-control-plane identity-providers add github --client-id Ov23liAcmeTelo01 --client-secret-file /root/github-secret --registration open --organization acme --email-domain acme.com
GitHub is on. Redirect URI to register there: https://telo.apps.acme.com/oauth/callback
Register the app under the organization acme (its settings, Developer settings, OAuth Apps). An app registered elsewhere needs an owner's approval, or nobody of acme can register.
Only members of acme with a verified address at acme.com may now register, as viewer of no project.

$ sudo telo-control-plane identity-providers add oidc --name "Acme Login" --issuer https://login.acme.com --client-id telo --client-secret-file - --registration open --email-domain acme.com --role deployer --all-projects < /root/acme-secret
Acme Login is on. Redirect URI to register there: https://telo.apps.acme.com/oauth/callback
Only accounts with a verified address at acme.com may now register, as deployer of all projects.

$ sudo telo-control-plane identity-providers list
Google      google     open    hosted domain acme.com                                  deployer  projects: shop
Microsoft   microsoft  open    tenants acme.com, 9b7f4d0a-52c1-4c1e-8f0b-6a2d1f3e4c55  viewer    no project
GitHub      github     open    organization acme; email domain acme.com                viewer    no project
Acme Login  oidc       open    email domain acme.com                                   deployer  all projects

$ sudo telo-control-plane identity-providers update GitHub --no-email-domain --name "Acme on GitHub"
Only members of acme may now register, as viewer of no project.
$ sudo telo-control-plane identity-providers update "Acme Login" --registration closed
Nobody new may register through Acme Login; the accounts already registered keep working.
$ sudo telo-control-plane identity-providers update "Acme Login" --project shop --stage staging
Nobody new may register through Acme Login; the accounts already registered are deployer of shop in staging.
$ sudo telo-control-plane identity-providers update Microsoft --no-tenant
Anyone with a Microsoft account may now register and run code on every target that takes sessions. Before you share the address, read "Running a public control plane": https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane
$ sudo telo-control-plane identity-providers remove Microsoft
Microsoft is off. The accounts made through it stay, signed out, and work again once it is added again.
```

An email domain at Google is allowed, and said to be the weaker check:

```console
$ sudo telo-control-plane identity-providers update Google --no-hosted-domain --email-domain acme.com
Only accounts with a verified address at acme.com may now register, as deployer of shop.
A verified address at acme.com is not membership of its Google Workspace; --hosted-domain acme.com admits only that.
```

What is refused:

```console
$ sudo telo-control-plane identity-providers add github --client-id Ov23liAcmeTelo01 --client-secret-file /root/github-secret --registration open --role deployer --project shop
This would give anyone with a GitHub account the role deployer. Name who may register with --organization or --email-domain.
$ sudo telo-control-plane identity-providers update "Acme Login" --no-email-domain
This would give anyone Acme Login signs in the role deployer. Give --role viewer --no-projects with it, or keep an --email-domain.
$ sudo telo-control-plane identity-providers add microsoft --client-id 6f1b2c9e-0d53-4a7e-9a51-3f1f0c7d2b10 --client-secret-file /root/microsoft-secret --email-domain acme.com
Microsoft does not vouch for email addresses. Use --tenant.
$ sudo telo-control-plane identity-providers add oidc --issuer https://accounts.google.com --client-id 402917.apps.googleusercontent.com --client-secret-file /root/google-secret
https://accounts.google.com is Google: use identity-providers add google.
$ sudo telo-control-plane identity-providers add google --issuer https://login.acme.com --client-id 402917.apps.googleusercontent.com --client-secret-file /root/google-secret
--issuer is for oidc; google has its own.
$ sudo telo-control-plane identity-providers update Google --name "acme login"
There is a provider Acme Login already.
$ sudo telo-control-plane identity-providers add oidc --issuer https://login.partner.example --client-id telo --client-secret-file /root/partner-secret
https://login.partner.example cannot be used: https://login.partner.example/.well-known/openid-configuration answered 503
$ sudo telo-control-plane identity-providers update "Acme on GitHub" --no-organization --role deployer --project shop
This would give anyone with a GitHub account the role deployer. Name who may register with --organization or --email-domain.
```

A person outside the organization reads, with status 403:

```text
Sign in to Acme

Your Google account ana@gmail.com cannot register on Acme. Use another account, or ask whoever runs Acme.

[ Use another account ]
```

A blocked one:

```text
Sign in to Acme

Your account on Acme is blocked.
```

While GitHub answers with an error, and where a sign-in is answered a second time or too late:

```text
Sign in to Acme

GitHub cannot be reached now. Try again shortly.
```

```text
Sign in to Acme

This sign-in is over. Start it again from Studio or the CLI.
```

One person on GitHub given more than registration gives, by the `id` of `https://api.github.com/users/octocat`:

```console
$ telo deploy trusts add oidc --issuer https://github.com/login/oauth --claim sub=583231 --role deployer --project shop
```

### Accounts

Before:

```console
$ sudo telo-control-plane users list
owner         admin     all projects    sign-in code
ana@acme.com  deployer  projects: shop  https://accounts.google.com
$ sudo telo-control-plane users remove ana@acme.com
Removed ana@acme.com; their sessions are deleted and their tokens revoked.
```

After:

```console
$ sudo telo-control-plane users list
acc_5Tq1Zr8m  owner             admin     all projects    sign-in code
acc_7Hd2Kp4x  ana@acme.com      deployer  projects: shop  Google
acc_9Wn3Vb6c  octocat (GitHub)  viewer    no project      GitHub, blocked

$ sudo telo-control-plane users add ana@acme.com --role admin
ana@acme.com signs in through Google already; it now has the role admin.
Set-password link for ana@acme.com, single use, valid 15 minutes:
  https://telo.apps.acme.com/sign-in?invite=tin_eyJhZGRyZXNzIjoiaHR0cHM6Ly90ZWxvLmFwcHMuYWNtZS5jb20iLCJzZWNyZXQiOiJSazdXcTJadDlMYzRYbjFCdjhNc1FwM1R5NlVhMEllNU9qMktoN0dmNERkIn0

$ sudo telo-control-plane users block acc_9Wn3Vb6c
Blocked octocat (GitHub); their sign-ins ended and their shares are deleted. The running control plane suspends their sessions within seconds.
$ sudo telo-control-plane users block bo@acme.com
there is no account bo@acme.com
$ sudo telo-control-plane users unblock acc_9Wn3Vb6c
octocat (GitHub) may sign in again.
$ sudo telo-control-plane users reset acc_9Wn3Vb6c
octocat (GitHub) signs in through GitHub and has no password. users add gives an address an account with one.
$ sudo telo-control-plane users remove acc_9Wn3Vb6c
Removed octocat (GitHub); their sessions are deleted and their tokens revoked.
```

### The public playground

```console
$ telo-control-plane identity-providers add google --client-id 881204.apps.googleusercontent.com --client-secret-file /run/secrets/google --registration open
Google is on. Redirect URI to register there: https://cp.telo.run/oauth/callback
Anyone with a Google account may now register and run code on every target that takes sessions. Before you share the address, read "Running a public control plane": https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane
$ telo-control-plane identity-providers add github --client-id Ov23liTeloPlay01 --client-secret-file /run/secrets/github --registration open
GitHub is on. Redirect URI to register there: https://cp.telo.run/oauth/callback
Anyone with a GitHub account may now register and run code on every target that takes sessions. Before you share the address, read "Running a public control plane": https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane
$ telo-control-plane identity-providers add microsoft --client-id 0c9d7a42-6b1e-4f35-8d20-71e5b9a3c6f8 --client-secret-file /run/secrets/microsoft --registration open
Microsoft is on. Redirect URI to register there: https://cp.telo.run/oauth/callback
Anyone with a Microsoft account may now register and run code on every target that takes sessions. Before you share the address, read "Running a public control plane": https://github.com/telorun/platform/blob/main/docs/self-hosting.md#running-a-public-control-plane
```

```yaml
# values of its telo-control-plane release
name: Telo Playground
baseDomain: telo-playground.example
controlPlane: { host: cp.telo.run }
sessions: { maxPerOwner: 2, maxKeptPerOwner: 3, maxRunningSeconds: 3600, retentionSeconds: 604800 }
terms:
  title: Telo Playground terms
  body: Sessions are temporary. Do not host anything here, and store no secrets.
agent:
  routing: { ingressClassName: nginx, ingressTlsSecret: playground-wildcard }
  certificates: { external: true }
  instances: { runtimeClassName: gvisor }
  network: { egressExcept: [10.0.0.0/8, 172.16.0.0/12, 192.168.0.0/16] }
```

The same limits on a machine, in `/opt/telo-control-plane/.env`:

```sh
TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER='2'
TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER='3'
TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS='3600'
TELO_CONTROL_PLANE_SESSION_RETENTION_SECONDS='604800'
TELO_CONTROL_PLANE_TERMS_FILE='/etc/telo-control-plane/terms.yaml'
```

```yaml
# /etc/telo-control-plane/terms.yaml
title: Telo Playground terms
body: Sessions are temporary. Do not host anything here, and store no secrets.
```

Each of these refuses the start:

```text
TELO_CONTROL_PLANE_MAX_SESSION_RUNNING_SECONDS must be a whole number from 600 to 21600
TELO_CONTROL_PLANE_SESSION_RETENTION_SECONDS must be a whole number from 3600 to 3153600000
TELO_CONTROL_PLANE_TERMS_FILE (/etc/telo-control-plane/terms.yaml): `body` is required
TELO_CONTROL_PLANE_TERMS_FILE (/etc/telo-control-plane/terms.yaml): has the key `version`, which is none of title, body
TELO_CONTROL_PLANE_MAX_KEPT_SESSIONS_PER_OWNER (1) is below TELO_CONTROL_PLANE_MAX_SESSIONS_PER_OWNER (2): a running session is a kept one
```

A visitor presses **Sign In** in Studio and reads:

```text
Sign in to Telo Playground

By signing in you accept the Terms of Telo Playground.
> Terms of Telo Playground

[ (Google's G)        Continue with Google    ]
[ (GitHub's mark)     Continue with GitHub    ]
[ (Microsoft's logo)  Continue with Microsoft ]

> Other ways to sign in
```

They press **Continue with Google**, come back to Studio signed in, and press **Run**.

When they open a fourth workspace with three sessions kept, the one suspended longest is deleted, its app data and agent conversation with it, and the audit log says why:

```json
{ "action": "session.deleted", "target": { "type": "session", "id": "k3x9q2" }, "metadata": { "targetId": "tgt_4Rk8Wq1z", "reason": "kept_limit" } }
```

### Terms that changed

The operator changes the terms while a person is signed in and their session is suspended. They open the workspace, and Studio's request

```http
POST /runner/v1/sessions/k3x9q2/resume HTTP/1.1
Host: cp.telo.run
```

is answered

```http
HTTP/1.1 428 Precondition Required
Content-Type: application/problem+json

{ "type": "about:blank", "title": "Precondition Required", "status": 428, "code": "terms_required", "detail": "Accept the terms and retry with x-telo-accepted-terms.", "terms": { "version": "8d5e957f297893487bd98fa830fa6413", "title": "Telo Playground terms", "body": "Sessions last an hour. Do not host anything here, and store no secrets." } }
```

Studio shows them. Once accepted, it resumes the session, and **Run** works:

```http
POST /runner/v1/sessions/k3x9q2/resume HTTP/1.1
Host: cp.telo.run
x-telo-accepted-terms: 8d5e957f297893487bd98fa830fa6413
```

```http
HTTP/1.1 202 Accepted
Content-Type: application/json

{ "sessionId": "k3x9q2" }
```
