---
status: draft
priority: high
depends-on: []
packages: [apps/control-plane, apps/studio, docs]
refinement: not-ready
---

# Studio opens and commits to git repositories directly

## Problem

A person who keeps their Telo application in GitHub, GitLab or on any other git server cannot work on that repository in Studio.

- **In the browser**, the only way to a git repository is a Telo Cloud project: opening, committing, updating and switching branches all ask Telo Cloud's API. Where Telo Cloud is not served, which is every self-hosted control plane, Studio offers no repository at all.
- **On the desktop**, **Open folder…** opens a git checkout, but Studio only reads its commit and whether it is clean, to record them with a deployment. The user edits in Studio and commits in another program.

What Studio needs is mostly there: a working copy in the browser, change detection on bytes, a per-file merge, a commit dialog, and the rule that a sensitive env file is never committed. Only the way to the host is missing.

A page cannot reach the hosts alone. GitHub's token endpoint and archive downloads, and the git protocol of both hosts, answer no cross-origin request (measured 2026-12-28). Studio's page also runs downloaded language engines and renders agent content, so it must not hold a token that can change code.

## Constraints

None.

## Surface

**Added**

Control plane:

- Command `telo-control-plane github add`, with `--client-id`, `--client-secret-file` and `--app-slug`, all required, and `--url` for an Enterprise Server (github.com where left out).
- Command `telo-control-plane gitlab add`, with `--client-id` and `--client-secret-file`, both required, and `--url` for a self-managed server (gitlab.com where left out).
- Commands `update`, `list` and `remove` under each of `telo-control-plane github` and `telo-control-plane gitlab`, for that kind's hosts alone. `update` takes the host and `--client-secret-file`, and for GitHub `--app-slug`. Everywhere `--client-secret-file -` reads standard input.
- Command `telo-control-plane ssh-repositories add`, with a repository's SSH address and `--project` (repeatable), both required, and `--host-key` for the fingerprint its server must have.
- Commands `telo-control-plane ssh-repositories update`, with the address and `--project` or `--host-key`, `list` and `remove`.
- The routes below `/git/v1` and their members, as **The wire** lists them, and the id prefixes `gth_` of a host and `gtr_` of a repository reached by SSH.
- Route `/git/callback`, the redirect address registered at each host, and the fragment keys `git-state`, `git-code` and `git-error` it returns to Studio with.
- Audit actions `git_host.added`, `git_host.updated`, `git_host.removed`, `git_connection.created`, `git_connection.deleted`, `ssh_repository.added`, `ssh_repository.updated`, `ssh_repository.removed` and `git_commit.created`.
- Refusal codes of `/git/v1`: `git_connection_required`, `git_host_unreachable`, `deploy_key_rejected` and `git_host_key_changed`. Its others are ones Studio already reads from Telo Cloud, with the same meaning.

Studio, both builds:

- Workspace menu item **Open repository…**
- The repository bar above the tabs: the repository, its branch, the number of changed files, **Commit**, **Update** and **Switch branch**.
- **Commit to a new branch** in the commit dialog, and the link to the host's page for a pull or merge request.

Studio, web build:

- Workspace menu item **Remove from this browser…**
- The field **Branch** in the dialog of an empty repository's first commit, where the host names no default branch.
- **Discard changes** in the repository bar, and **Sign In** there and in the Open repository window while signed out.
- **Connect to `<host>`**, **Disconnect from `<host>`** and **Choose repositories on `<host>`** in the Open repository window, the first also in the repository bar and the last beside a disabled **Commit**.
- Workspace menu item **Copy to repository…**
- Workspace root `/repositories/<id>` and `localStorage` key `telo-studio:repositories:working-copies:v1`.

Studio, desktop build:

- **Commit and push** in the commit dialog, and **Push** where there is nothing to commit and commits to push.
- Refusal codes of the shell: `git_not_found`, `git_operation_in_progress` and `head_detached`.

Documentation: the page `docs/git-hosts.md`.

**Changed**

- **Open folder…** (desktop) on a git checkout shows the repository bar.
- **Edit only** (web): nothing runs, but opening, updating and committing a repository still asks the page's control plane.
- Signing out of the page's control plane removes that account's working copies of repositories from the browser, after a confirmation naming those with uncommitted changes or env files kept only there.
- `/git` becomes a path of the control plane's, no longer one of Studio's.

**Removed**

None. Telo Cloud's menus, sign-in and behaviour stay as they are.

## Vocabulary

None.

## Impact

- **Performance:** None on a hot path. An open repository's head is asked on opening, on focus and before a commit; the browser downloads its content only on open, **Update** and **Switch branch**, at most 100 MiB, and at most 4 such transfers or commits run at once in a control plane's process. A server that cannot leave out file contents, as a plain one does not by default, sends the control plane the whole tree at each commit, within the same 100 MiB. Over SSH, reading a head is a connection of its own.
- **Complexity:** High. The control plane gains a git client over HTTP on three fast-moving gitoxide crates, an SSH client (`russh`) with a second way to speak to a host, two OAuth clients, three command families, a sealed, refreshed token per connection and a sealed key per SSH repository. Studio gains a second flow of open, head check, update and commit beside Telo Cloud's, with its own bar and commit dialog, and the desktop shell a driver of the installed git on three operating systems.

## Solution

**One experience over two backends.** The repository bar and the commit dialog are written once. Behind them is a **working copy** in the web build and a **checkout** in the desktop build. Neither knows anything of Telo Cloud, and Telo Cloud's code knows nothing of them.

### Web: the control plane speaks to the host

There are two ways to a repository, and from **Open repository…** on they are the same to the person:

| | GitHub and GitLab | SSH |
|---|---|---|
| Reaches | what the person can reach at the host | the repositories the operator added |
| Credential | the person's own token | one key per repository |
| Who may read and push | the host decides, per person | the control plane's projects and roles decide |
| Commits are pushed as | the person | the repository's key, with the person as author |
| Set up by | the operator once per host, then each person connects | the operator once per repository |

#### GitHub and GitLab

**The operator registers one application per host**, for github.com and gitlab.com as for a self-managed server. Where there is no such host and no SSH repository the person may see, and where `GET /git/v1/hosts` answers 404 or something that is not its shape, as an earlier release does, **Open repository…** says "No git host is set up on `<name>`. Studio desktop opens any repository with your own git." and links to `docs/git-hosts.md`. Where the browser gets no answer, it says "Studio could not ask `<name>` for git repositories: it does not answer, or it is of an earlier release." Any other refusal is shown as what it is. A page with no control plane says "This page has no server. Studio desktop opens any repository with your own git." The studio server has no commands for hosts and so always says the first: a person at their own computer has git, and Studio desktop needs no registration.

On GitHub it is a GitHub App:

| Field | Value |
|---|---|
| Homepage URL | the control plane's address |
| Callback URL | `<address>/git/callback` |
| Expire user authorization tokens | on, where the form offers it |
| Request user authorization during installation, Device Flow, Webhook | off |
| Repository permissions | Contents: Read and write (Metadata comes with it) |
| Where it can be installed | "Any account", or "Only on this account" where every repository and every user belongs to the owning organization |

It gets a client secret and no private key, so it can do nothing except as a connected person.

On GitLab it is an application of a user, a group or the instance: redirect URI `<address>/git/callback`, Confidential on, scopes `read_api` and `write_repository`.

**A person connects once per host.** **Connect to `<host>`** opens the host's consent page (authorization code with PKCE) and returns to Studio. The request's state is good for 15 minutes, bound to the account and the host, and used up by the request that completes the connection; until then the callback forwards as often as it is opened. The callback only forwards the code to the admitted Studio origin the request began at, and Studio completes it with a signed-in request, only in the browser that holds the pending request; a link sent to somebody else connects nothing. A callback whose state is unknown, used or expired answers a plain page of the control plane's with 410, as the sign-in callback does, since nothing says which Studio to return to; a malformed one answers 400. On GitHub the App must also be installed on the repositories, which **Choose repositories on `<host>`** opens.

**Another application at the same host is `remove`, then `add`.** Refresh tokens belong to the application that issued them, so `update` takes no `--client-id`; working copies survive, being kept by the host's address.

**The token never leaves the control plane.** It is sealed as identity providers' secrets are, one connection per account and host, and is in no answer, log line, session or agent. Both hosts' refresh tokens are single-use, so a renewal runs under a store lease and is saved before it is used; one whose answer was lost ends the connection with `git_connection_required`. Disconnecting, removing the account and removing the host delete the connection and revoke it at the host where the host answers. The audit names the host, repository, branch and commit id, never the message, paths or content; removing a host or an account is one entry with the number of connections it ended.

**Any signed-in account may connect.** What it may do to a repository is the host's answer to that person; the control plane's roles do not come into it. Opening a repository asks the host the first step of a push, whose answer covers the person's role, an archived repository and an App not installed there, by one rule for both hosts: `canPush` is false where that step is refused for a repository the person can read, and a refusal that comes with the push itself is `push_rejected`. Where it is no, **Commit** is disabled with "You can read `<repository>` but not push to it.", on GitHub with **Choose repositories on `<host>`** beside it, and is asked again on focus.

#### SSH

**The operator adds a repository to one or more projects** with `ssh-repositories add`. The control plane makes an Ed25519 key pair for it, keeps the private half sealed as identity providers' secrets are, and prints the public half, which the operator pastes at the git server as a deploy key with write access. Nobody connects, nothing is renewed, and GitHub and GitLab can be reached this way too. Until the key is accepted, opening answers `deploy_key_rejected`.

**The project's roles decide who may do what.** An account sees a repository where it sees one of its projects; for others it does not exist. A `deployer` or `admin` of such a project may commit, a `viewer` only opens, and a deployer limited to stages counts as a viewer, as for everything that belongs to a whole project. Where deployers commit and production is to be held back, the operator protects that stage (`telo deploy stages update production --protected --project shop`). `canPush` is that role and the server's answer to the first step of a push together, so a key added without write access shows as read-only.

**A repository is its address, exactly as added.** `git@git.acme.example:shop/billing.git` and `ssh://git@git.acme.example/shop/billing.git` may be two repositories on a plain server, so neither is rewritten into the other. A working copy is kept by that address, so the way to another key is `remove`, then `add`: uncommitted changes survive it.

**The server's key is checked.** `add` connects, keeps the server's host key and prints its fingerprint; with `--host-key` it refuses a server with another. The key is kept per server. Where it is another later, nothing is sent and every request answers `git_host_key_changed`, until the operator gives the new fingerprint with `ssh-repositories update --host-key`.

**The author** is the account's display name, as the control plane shows it elsewhere, and its email; the committer is the same. An account has no name of its own, so the display name is the email where there is one, else `owner` or what the provider shows, as `cy-k (GitHub)`. An account with no email gets `<account id>@<the control plane's host>`. `<`, `>` and line breaks, which git allows in neither, are left out.

**The conversation** is the same objects, packs, limits, retry rule and conflicts over another transport: `russh`, with aws-lc for its ciphers and Ed25519 keys alone, runs `git-upload-pack` and `git-receive-pack`. It speaks git's protocol version 0, which every server answers with no setting, and which hands out only the commits branches end at. So a commit to a new branch from a base its branch has moved past answers `commit_not_found`, and Studio offers **Update** first. Branches and heads come from what the server advertises, there being no REST API. The link to open a pull or merge request is the first `https` address in what the server says to a push of a new branch, where it says one.

#### Both ways

**The Open repository window has one field.** It filters the repositories loaded so far, the most recently active first, and takes `owner/name` or a repository's address for one not among them. Every page is one request to the host; the App's installations are never walked. SSH repositories stand under their server's name, marked SSH, and are listed without asking the server.

**Where the host names no default branch**, as a plain server does for an empty repository or one whose `HEAD` names a missing branch, the person chooses. An empty one opens on `main`, and the dialog of its first commit has the field **Branch**, filled in with `main`. One with branches opens on the branch chosen from the list **Switch branch** uses.

**Repository content travels by the git protocol**, for GitHub and GitLab smart HTTP, with version 2 for reading; their REST APIs only list repositories and branches and say who the person is. `gix-pack` (0.75 or later), `gix-object` and `gix-packetline` read and write the objects; the conversation with the host is the control plane's own, over its existing HTTP transport or SSH. The person's token is the HTTP password, with the user name `x-access-token` on GitHub and `oauth2` on GitLab. A commit reads the parent's trees, without file contents where the host offers that, and the `.gitattributes` above the changed paths; it changes the named paths alone and pushes without force against the expected head. Executable modes, symbolic links and submodules it does not touch survive, and an empty repository takes a first commit.

- **A retry yields one commit.** A push against an expected head lands once. Before it answers `branch_moved`, `branch_exists` or `commit_not_found`, the control plane reads the branch's head with its parent and compares it with the request: where its only parent is the request's base and its tree is the tree the request makes, the answer is that commit. Studio may resend a request whose answer was lost, after a reload too, and stores nothing for it.
- **The author** of a commit to GitHub or GitLab is the connected person: GitHub's no-reply address, or the commit email GitLab gives. The control plane sets the time.
- **Git LFS** pointers are kept as they are; changing a path LFS tracks is refused with `validation_failed`, naming it.
- **Limits**, stated by the control plane and checked by Studio first: 25 MiB for a file, 25 MiB and 1,000 changes for a commit, 100 MiB and 10,000 files for a snapshot, which the browser holds whole. They are checked before the first byte is answered; a repository over them is told to be opened in Studio desktop. What a commit reads of the repository is held to the snapshot's limits too.
- **Load.** A process runs at most 4 snapshots and commits at once and answers the next with the existing `503 overloaded`, before reading its body. Studio sends the request again after `Retry-After`, for up to two minutes, and then says "`<name>` is busy. Try again in a moment." Packs and bodies are spooled in a directory of their own in the state directory, emptied at start, so the limits bound it at about 700 MiB. An operation ends after 10 minutes, or 60 seconds without a byte from the host.

**The working copy** is today's: files in the browser's private file system, changes decided on bytes, sensitive env files left out by the nearest `telo-workspace.yaml`. Its id is minted on the device. The index records the account, the host's address, the repository's id at the host (for SSH its address as added), the display path, the branch and the base commit, so a repository renamed at GitHub or GitLab stays the same one, and there is one copy per account, host and repository. The session's workspace name is the host's address with the repository id, or the SSH repository's address, so a session resumes on another device.

A working copy whose branch moved is offered **Update**; nothing is downloaded unasked. Update merges per file and asks **Keep mine** or **Take theirs** where both sides changed one. **Switch branch** is the same merge towards another branch's head, so uncommitted changes go along; cancelling it changes nothing. After **Commit to a new branch** the copy continues on that branch.

**A branch deleted at the host**, as most are once merged, is never read as an empty one: only a copy with no base commit takes an absent branch for "no commit yet". The bar says "`add-refunds` is no longer on `<host>`. Switch branch to go on; your changes go along.", and offers **Switch branch** and **Discard changes**; **Commit** and **Update** are off until the copy is on a branch again. After a `commit_not_found` Studio reads the head: where the branch is there it offers **Update**, where it is gone the bar says this.

**A head read that is refused** is shown in the bar in the refusal's own words, with **Connect to `<host>`** where it is `git_connection_required`. Editing and running go on, and **Commit**, **Update** and **Switch branch** stay as they are, since each asks the host again. Where the control plane itself does not answer, the bar says "`<name>` does not answer." This is what the last head read answered, never stored, so it ends by itself.

**A repository the person can no longer open** is the one exception. Be it deleted, closed to them or removed by the operator, its working copy stays. The bar says "You can no longer open `shop/billing` on `<host>`. Your files stay in this browser." **Commit**, **Update** and **Switch branch** are off; editing, running and **Discard changes** go on.

**Remove from this browser…** removes the open working copy alone, after a question that names the number of uncommitted files and the env files kept only here, as `.env.local`, and says that the repository on the host stays.

**Copy to repository…** writes the browser workspace into a clean working copy as uncommitted changes, under the rules the copy to a Telo Cloud project has today, and offers to remove the browser workspace once the commit lands.

**Only Remove from this browser… and an explicit Sign out remove working copies.** Sign out names each copy with uncommitted changes or env files kept only there, and which files those are. A copy whose changes cannot be read is named with the reason, and goes all the same once confirmed. The workspace menu lists the copies of the account that last signed in, signed in or not, so an expired sign-in stops committing and nothing else. When another account signs in, the former one's copies are hidden, and return with it.

### Desktop: the user's own git

**Nothing is registered and nothing is connected.** The shell runs the installed `git`, so the user's credentials, SSH agent, hooks, signing and Git LFS work as in a terminal, and any host git reaches works. Where git refuses, Studio shows git's own words and changes nothing.

**Open repository…** takes a repository address and a parent folder below the home directory, clones, and opens the result. **Open folder…** on an existing checkout shows the same bar.

- **Environment.** On macOS and Linux the shell reads the environment of the user's login shell once, so a Studio started from the desktop finds the git, LFS, signing and hook programs a terminal finds.
- **Prompts.** Terminal prompts are off, and the user's credential helper, askpass and agents are left alone. A failure links to `docs/studio.md`, which names credential helpers, `ssh-agent`, and connecting once in a terminal to accept a host key.
- **What is committed.** The dialog lists the changes below the opened folder, all ticked, and commits those paths alone: files staged elsewhere stay staged. A partly staged file is marked, since all of it is committed. A sensitive env file is never committed, tracked or staged though it be, and the dialog names it. The `telo-workspace.yaml` files that decide are read from the checkout's root down to each file, above the opened folder and unchanged ones included. Changed submodule pointers are named and left out.
- **A new branch chosen before committing** is made at the current head, and the commit goes there. The old branch is not touched.
- **Pushing.** **Commit and push** is the primary button and **Commit** the other; the dialog counts earlier unpushed commits that go along. With no upstream it pushes to `remote.pushDefault`, else `origin`, else the only remote, and sets the upstream; with several and none of those it asks. With no remote only **Commit** is offered. Studio never forces.
- **A failed push.** Studio fetches to tell which refusal it was: `branch_moved` where the upstream holds commits the checkout lacks, `push_rejected` where it does not, git's words alone where the fetch fails too.
- **Update** fetches, then merges the upstream; git fast-forwards where it can and keeps uncommitted edits to files the merge does not touch. Where one is in the way it changes nothing, and git's words are shown. A conflict is aborted, which puts the checkout back, and the files are named for the user's git client. Nothing is fetched in the background, since that could ask for a credential.
- **Switch branch** is git's own switch.
- **Refused, and said so:** git not installed (with where to get it); a merge, rebase or cherry-pick in progress, to be finished in the user's client. A detached HEAD offers only **Commit to a new branch**.

### Both

**Commit to a new branch** is a choice in the commit dialog, as in the hosts' own editors, and is preselected after `push_rejected`. That is one refusal, in the host's own words, whether a protected branch, a push rule, a hook, a required signature or a missing permission is the reason. In the web build nothing was committed yet. On the desktop, after a push refused as `push_rejected`, the commit exists: the new branch is made at it and pushed, and then the old branch goes back to its upstream where the upstream is an ancestor, uncommitted files staying as they are. The dialog says so: "`main` goes back to `origin/main`; your commits are on `add-refunds`." Afterwards the web build links to the host's page for a pull or merge request, and the desktop build to the links in git's output.

Editing pauses while an update, a branch switch or a conflict is open, and an update waits for a session's sync and an agent's turn, as a working copy's does today.

### The wire

Specified in a section **Git repositories API** of the control plane's README. It follows the deploy protocol's conventions: camelCase, an absent value is null, lists are `{ items, nextCursor }` under `cursor` and `limit`, refusals are `application/problem+json` read by `code`. Every route but the callback takes an account's access token as `/runner/v1` does, and refuses a deploy token. `{host}` is the id minted by `add`; `{repository}` is the host's own numeric id, or for SSH the id minted by `ssh-repositories add`. The routes are the same for both ways: a server with SSH repositories the caller may see is a host of kind `ssh`, whose connection routes answer `not_found`.

| Method and path below `/git/v1` | Request | Answer |
|---|---|---|
| `GET hosts` | none | 200 `{ items: [GitHost], limits }`, not paged |
| `POST hosts/{host}/connection-requests` | none; returns to the page's `Origin` | 201 `{ state, authorizationUrl, expiresAt }` |
| `PUT hosts/{host}/connection` | `{ state, code }` | 200 `GitHost` |
| `DELETE hosts/{host}/connection` | none | 204, also where there is none |
| `GET hosts/{host}/repositories` | `cursor`, `limit`, or `path` | 200 `{ items: [Repository], nextCursor }`; with `path`, one or none; over SSH `path` is the address as added |
| `GET hosts/{host}/repositories/{repository}` | none | 200 `Repository` |
| `GET hosts/{host}/repositories/{repository}/branches` | `cursor`, `limit`, or `name` | 200 `{ items: [{ name, commit }], nextCursor }`; with `name`, one or none, which is how a head is read |
| `GET hosts/{host}/repositories/{repository}/commits/{commit}/snapshot` | none | 200 `application/x-tar` |
| `POST hosts/{host}/repositories/{repository}/commits` | `{ branch, createBranch, baseCommit, message, changes }` | 201 `{ commit, branch, pullRequestUrl }` |

`GET /git/callback` takes the host's `state` with `code` or `error`, and redirects to `<Studio's origin>/#git-state=<state>&git-code=<code>`, or `&git-error=<error>`.

- `GitHost` is `{ id, kind, name, url, connection, repositoryAccessUrl }`: `kind` is `github`, `gitlab` or `ssh`, `name` the address without its scheme, `connection` `{ login, connectedAt }` or null, always null for `ssh`, which needs none, `repositoryAccessUrl` the App's installation page, null on GitLab.
- `Repository` is `{ id, path, url, defaultBranch, canPush }`; `url` is the address as added for SSH; `defaultBranch` and `canPush` are null in a list, which asks neither, and `defaultBranch` is null too where the host names none.
- `limits` is `{ maxFileBytes, maxCommitBytes, maxCommitChanges, maxSnapshotBytes, maxSnapshotFiles }`.
- A change is `{ op: "put", path, mode, encoding, content }`, `mode` being `file` or `executable` and `encoding` `utf8` or `base64`, or `{ op: "delete", path }`.
- `createBranch: true` starts a branch that must not exist at `baseCommit`. `baseCommit: null` says the repository was empty: the branch is started, and `createBranch` is not read.
- `pullRequestUrl` is the host's page for a pull or merge request, null on the default branch and for a first commit, and over SSH where the server names none.

| Code | Status | When |
|---|---|---|
| `git_connection_required` | 409 | the account has no connection to the host, or it ended |
| `git_host_unreachable` | 502 | the host does not answer |
| `deploy_key_rejected` | 502 | the server does not accept the repository's SSH key |
| `git_host_key_changed` | 502 | the server's host key is not the one kept |
| `branch_moved` | 409 | the head is not `baseCommit`, a null one with the branch there included; carries `headCommit`, null where the branch is gone |
| `branch_exists` | 409 | `createBranch` with a `baseCommit`, and the branch is there |
| `push_rejected` | 422 | the host refused the push; `detail` holds its words |
| `commit_not_found` | 404 | the host does not hand out the commit, or a commit's `baseCommit` |
| `commit_too_large` | 413 | a commit or a file of it is over a limit |
| `repository_too_large` | 422 | the snapshot, or what a commit reads of the repository, is over a limit |

The codes the control plane has keep their meaning here: `validation_failed` (a branch name, a `state` or `code`, a change, each by its pointer), `not_found` (a host, or a repository the person may not see), `insufficient_role` (a commit by SSH without the role for it), `rate_limited` (the host's own limit for that person), `overloaded` and `storage_full`.

### Where the code lives

- **Control plane:** a module of its own for git hosts, with the store tables in a new migration. `/git/v1` answers the admitted Studio origins and challenges with DPoP as `/runner/v1` does. Requests go out through the existing egress policy, which admits private networks and refuses loopback and link-local addresses, go to the listed address alone (for github.com also `api.github.com`), and follow no redirect off it. `SSL_CERT_FILE` covers a private authority. SSH connections are held to the same rule for addresses. `russh` is taken without its default features, so it brings no C, and of the crypto crates the native dependency check refuses only `ed25519-dalek`, which the control plane already carries.
- **Studio:** the neutral files (`working-copy.ts`, `three-way-merge.ts`, `byte-store.ts`, `opfs-byte-store.ts`, `snapshot-tar.ts`, `browser-workspace-files.ts`, the adapter class, and the change and limit types) move from `src/cloud/` to `src/working-copy/`, where Telo Cloud's code imports them. The update there gains the branch it moves to. The new feature's controller is its own, in `src/repositories/`, and imports nothing of `src/cloud/`. Both controllers use the conflict dialog, which becomes presentational in `src/components/working-copy/`, and the editor's host interface (open, close, reload, idle). Telo Cloud's behaviour, storage root and test assertions do not change.
- **Desktop shell:** checkout operations grow from `src-tauri/src/workspace_git.rs`, whose reading commands keep `core.fsmonitor` off.

### Documentation and releases

`docs/studio.md` gains a section on repositories for both builds, which also says that removing a copy and signing out delete the env files kept only in the browser, and a new `docs/git-hosts.md` holds the registration steps, a template of GitHub's prefilled registration link for a person and for an organization, adding a repository by SSH with where GitHub, GitLab and Gitea take a deploy key, who the author of an SSH commit is, that a plain server's first branch should be the one its `HEAD` names, protecting production where deployers commit, another key by `remove` and `add`, when to choose which way, the commands, and that Studio desktop is the way on a computer of one's own. The READMEs of the control plane and Studio, and the control plane's and Studio's package guides, change with them. `apps/control-plane` and `apps/studio` each ship an `Added` fragment.

### Verify

- Against a real GitHub App on github.com and a real application on gitlab.com, and against a self-managed GitLab and a GitHub Enterprise Server: connect, find a private repository in the list, open it, commit, update, switch branch, renew an expired token, disconnect.
- By SSH, against GitHub, GitLab, Gitea and a plain OpenSSH server with bare repositories: add, open, commit, commit to a new branch, update, switch branch. A key not yet pasted is `deploy_key_rejected`, one without write access gives `canPush: false`, and a changed host key sends nothing until `update --host-key`.
- By SSH, after `remove` and `add` of the same address and pasting the new key, the same working copy commits its open changes and its session resumes.
- By SSH, a commit to a new branch after a colleague's push offers **Update**, then lands; one whose answer was lost, sent again, is one commit.
- A project-wide deployer commits by SSH and is refused deploying to a protected stage.
- With the repository deleted, the account out of the project, or the host removed, the bar says so on focus, the files stay editable and **Remove from this browser…** leaves every other copy.
- With the connection revoked at the host, the bar shows **Connect to `<host>`** on focus, and after connecting the same copy commits its open changes. With the host down the bar says so, and **Commit**, pressed once it is back, goes through without leaving the tab.
- With only a secret set in the Variables tab, **Remove from this browser…** and **Sign out** both name `.env.local`; with a broken `telo-workspace.yaml` both still remove.
- A focused tab left alone makes no request below `/git/v1`.
- By SSH, a viewer and a deployer limited to stages open and cannot commit; an account outside the project gets `not_found` and does not see the server.
- No token or private key is in a response, log line, session or browser storage.
- A callback opened in a browser that did not begin the request connects nothing; one opened twice before Studio completes it makes one connection, and one opened afterwards or after 15 minutes answers the 410 page.
- After `github update` or `gitlab update` with a new secret, a connected person commits past a renewal without connecting again.
- Two commits against one head: one lands, the other is `branch_moved` and nothing is lost. A commit whose answer is lost, sent again after a reload, is one commit, on an existing branch and on a new one.
- An executable file, a link, a submodule and an `export-ignore` path survive a commit on both hosts; an empty repository takes a first commit, and where somebody added a README meanwhile it is `branch_moved` and lands after **Update**.
- A push by somebody else causes no download until **Update** is pressed. A repository over each limit is refused with its reason, six opened at once all open though at most 4 run together, and the spool is empty after a kill and a restart.
- A branch deleted at the host with changes open: no file is removed, the bar offers **Switch branch** and **Discard changes** alone, and **Switch branch** to `main` shows exactly those changes, after a squash merge too. A cancelled conflict leaves the old branch and its files.
- A public repository without the App: **Commit** is disabled with the link; once the App is installed and the tab is focused, it is enabled. A protected `main` keeps it enabled.
- `telo-studio-server` shows the sentence and the link under **Open repository…**; a separately hosted Studio against the previous control plane release shows that it could not ask; a 503 is shown as busy.
- By SSH, with one key not accepted yet, the list holds every repository and opens no connection. An empty repository on a plain server takes its first commit on the name in **Branch**, and one whose `HEAD` names a missing branch opens on a chosen one.
- By SSH, an account made by `users add` is the author by its email, one with no email by its display name.
- A listed address that redirects to another origin, or resolves to loopback, is refused.
- An expired sign-in leaves uncommitted changes editable; another account does not see them; they are there when the first returns.
- Desktop: files staged outside the selection are staged afterwards; a staged sensitive env file is not in the commit, one marked only above the opened folder included; signing, hooks and LFS run in a Studio started from Finder; a push with no credential ends with git's message and never waits. On Linux, macOS and Windows.
- Desktop update: diverged branches merge; an uncommitted edit elsewhere stays; one in the way and a conflict both leave the checkout as it was.
- Desktop, with one unpushed commit on `main` and a new branch chosen up front: `main` is where it was, and the new branch holds both commits.
- Desktop, a protected `main`: after **Commit to a new branch**, `main` equals `origin/main` and the new branch holds every commit.
- `pnpm run check:native-dependencies` passes. Nothing in `src/repositories/` or `src/working-copy/` imports `src/cloud/`. Telo Cloud's tests pass with nothing changed but import paths.

## Decisions

- **The control plane holds the token in the web build.** The page runs code it downloads, and GitHub answers no cross-origin token request. Rejected: a token in the page; a separate service, one more component for every operator.
- **Every installation registers its own applications.** The user's decision. Rejected: applications of Telo's own, shipped with releases.
- **`github` and `gitlab` are commands of their own.** The user's decision. Each takes different values, so each has only flags that apply to it, and an operator types the name they know. Rejected: one `git-hosts` command taking the kind.
- **SSH beside GitHub and GitLab.** The user's decision. SSH reaches any git server with nothing registered; the applications let people open their own repositories with no operator, under their own name and rights. Rejected: either alone.
- **An SSH key per repository.** GitHub takes a deploy key on one repository only, and a lost key opens one. Rejected: one key for the installation, which needs a user account at the host that is added to every repository, and opens all of them; a key per person, one more thing for everybody to set up, where the applications already serve people under their own rights.
- **The operator adds SSH repositories, and projects decide who sees them.** The server sees one key whoever commits, so the control plane must decide, by the roles it has. Rejected: an address typed by a person, which could make the control plane ask its own network.
- **SSH roles are the project's own.** A protected stage already holds production back from project-wide deployers. Rejected: a list of writers on each repository, a second list of permissions to keep; a stage-limited deployer committing, whose credential changes nothing of a whole project; a role for source, for which the deploy protocol would have to grow.
- **An SSH repository is kept by its address.** Rejected: keeping it by its minted id, which would orphan uncommitted changes when a key is replaced; a command for a new key, a second way to do what `remove` and `add` do.
- **Version 0 alone over SSH.** Rejected: version 2 where the server lets the client ask for it, which makes one click on **Update** depend on a server's `AcceptEnv`; fetching history until the base is found, which has no bound; requiring a server setting the operator may not control.
- **No timer reads the head.** Nothing follows it unasked. Rejected: every 30 seconds as for Telo Cloud, an SSH login per open tab each time to show a button sooner.
- **No feature in discovery.** Its words are the deploy protocol's, and git repositories are no part of deploying; the route itself answers whether it is there. Rejected: a word in Telo's protocol; a member of `/config.json`, which a separately hosted Studio writes without knowing the control plane.
- **No new branch from a deleted one's base.** After a squash merge it would propose the merged work again, and over SSH the base is not to be had. Its cost is that a branch deleted unmerged is restored at the host.
- **Ed25519 alone.** Every SSH crate for RSA or ECDSA is a second crypto library here. Its cost is that a server with neither an Ed25519 host key nor support for such a deploy key is not reached.
- **The web flow with a client secret.** The operator registers an application anyway, so one more value spares every person a typed code. Rejected: the device flow, whose codes can be phished.
- **A GitHub App, not an OAuth app.** It reaches contents alone, on chosen repositories; an OAuth app's `repo` scope reaches all of them. Its cost is an installation, which an organization's owner may have to approve.
- **Sign-in providers are not reused.** Signing in and granting write access are different consents, and somebody signed in with Google needs GitHub all the same.
- **The git protocol, not the hosts' commit APIs.** GitLab's commit API needs the scope `api`, full write access to everything the person can reach, and has no check of the expected branch head; GitHub's archives leave out `export-ignore` paths. Its cost is that the web build's commits are unsigned, so a repository requiring signatures declines them.
- **gitoxide's object crates.** Rejected: pack and delta code of our own, where the subtle errors are; libgit2, C code the native dependency check refuses; the `git` program, which the control plane's image and people's own computers may not have. Its cost is a project that releases breaking versions often.
- **Snapshots alone, and no unasked download.** Rejected: a second route answering what changed between two commits, to save megabytes on a click; a clean working copy following its branch, which fetches the repository at every push by anyone.
- **No host or repository commands on the studio server.** Rejected: an application registered at the host by every person, with a callback address that breaks when the port changes, to do what Studio desktop does with nothing.
- **No permission to change workflows.** The GitHub App asks for Contents alone, so GitHub declines a web commit below `.github/workflows`. Rejected: a wider grant for every user, for files Studio is not for.
- **Self-managed GitHub and GitLab hosts by the operator's list alone.** A person who could type an address could make the control plane ask its own network.
- **The installed git on the desktop.** A library or a bundled git would miss the user's configuration and so make different commits. Its cost is that git must be installed.
- **Git's own words on the desktop.** Rejected: a credentials window, a second askpass to keep working on three systems; Studio writing the user's git identity, which git's refusal already explains; a per-file conflict choice, a second merge engine over a checkout git merges; **Discard changes**, which could delete work Studio never edited; a question before git runs in a folder Studio did not clone, asked of nearly every checkout a person already has.
- **An address, not a list, on the desktop.** A list would need a registered application on every computer.
- **No pull or merge request by API.** The host's own page already knows its templates and reviewers.
- **No branch without a commit.** The hosts' editors ask at commit time too. Rejected: **New branch…**, a second way to name one, with a route of its own.
- **No history, stash or rebase.** Studio commits what was edited in it; the user's git client does the rest.
- **The neutral files move out of `src/cloud/`.** Otherwise the new feature depends on Telo Cloud's code, and neither could change or be removed alone.
- **A controller of its own beside Telo Cloud's.** Rejected: one controller for both, which would need a switch wherever they differ (following the branch, switching with changes, retries, creating branches, signing out, roles, publishing) and would move Telo Cloud's flow, which no test covers.
- **`push_rejected`, not `branch_protected`.** Hooks, rules and signatures decline a push too, and git and Studio already say "rejected".

## Complete example after the change

### The operator

A self-managed GitLab, github.com and a GitHub Enterprise Server, each registered at the host first:

```
$ telo-control-plane gitlab add --url https://gitlab.acme.example --client-id 4f1c9be27a60d3581e94 --client-secret-file /root/gitlab-secret
gitlab.acme.example is on. Callback URL to register there: https://telo.acme.example/git/callback

$ telo-control-plane github add --client-id Iv23liAcme7Qm2Xt9KpR --client-secret-file - --app-slug telo-acme < /root/github-secret
github.com is on. Callback URL to register there: https://telo.acme.example/git/callback

$ telo-control-plane github add --url https://github.acme.example --client-id Iv23liAcme1Zw8Rb4NcV --client-secret-file /root/ghes-secret
--app-slug is required: the last part of the App's address at the host, as telo-acme.

$ telo-control-plane github add --url https://github.acme.example --client-id Iv23liAcme1Zw8Rb4NcV --client-secret-file /root/ghes-secret --app-slug telo
github.acme.example is on. Callback URL to register there: https://telo.acme.example/git/callback

$ telo-control-plane github add --client-id Iv23liOther3Lm5Ty7Hs --client-secret-file /root/other-secret --app-slug telo-other
github.com is already set up. Change it with telo-control-plane github update github.com.

$ telo-control-plane github list
github.com           telo-acme  Iv23liAcme7Qm2Xt9KpR
github.acme.example  telo       Iv23liAcme1Zw8Rb4NcV

$ telo-control-plane github update github.com --app-slug telo-acme-studio
github.com is changed. People stay connected.

$ telo-control-plane github update github.com --client-secret-file /root/github-secret-2027
github.com is changed. People stay connected.

$ telo-control-plane gitlab add --url https://localhost:8443 --client-id 77e0b1c4d9a25f386012 --client-secret-file /root/gitlab-secret
https://localhost:8443 is at a loopback address, which the control plane does not reach. Nothing is added.

$ telo-control-plane gitlab list
gitlab.acme.example  4f1c9be27a60d3581e94

$ telo-control-plane gitlab update gitlab.acme.example --client-secret-file /root/gitlab-secret-2027
gitlab.acme.example is changed. People stay connected.

$ telo-control-plane gitlab remove github.com
There is no GitLab host github.com.

$ telo-control-plane github remove github.com
github.com is off. The connections of 3 accounts are deleted.
```

A repository on a Gitea of the company's own, reached by SSH:

```
$ telo-control-plane ssh-repositories add git@git.acme.example:shop/billing.git --project shop
git.acme.example has the host key SHA256:NpdN7KGGHPi453b4xkqstiXvYRHQSCfu1QLd0ZtGpl0. Compare it with the server's.
git@git.acme.example:shop/billing.git is added for shop. Add this deploy key there, with write access:
ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP9Wehe8ghNwO0/z/aO738iG9B9xsZSuiQpAPbVe7+S5 telo.acme.example

$ telo-control-plane ssh-repositories add git@git.acme.example:shop/billing.git --project shop
git@git.acme.example:shop/billing.git is already added. Change it with telo-control-plane ssh-repositories update.

$ telo-control-plane ssh-repositories add https://git.acme.example/shop/billing.git --project shop
https://git.acme.example/shop/billing.git is not an SSH address, as git@git.acme.example:shop/billing.git or ssh://git@git.acme.example:2222/shop/billing.git.

$ telo-control-plane ssh-repositories add ssh://git@git.partner.example:2222/libs/rates.git --project shop --host-key SHA256:uNiVztksCsDhcc0u9e8BgrJXVGDnKOLJgxQ9Yx1mV5k
git.partner.example:2222 has the host key SHA256:p2QAMXNIC1TJYWeIOttrVc98/R1BUFWu3/LiyKgUfQM, not SHA256:uNiVztksCsDhcc0u9e8BgrJXVGDnKOLJgxQ9Yx1mV5k. Nothing is added.

$ telo-control-plane ssh-repositories add git@git.old.example:shop/stock.git --project shop
git.old.example has no Ed25519 host key, the one kind supported. Nothing is added.

$ telo-control-plane ssh-repositories add git@git.down.example:shop/stock.git --project shop
git.down.example does not answer at port 22. Nothing is added.

$ telo-control-plane ssh-repositories add git@git.acme.example:shop/stock.git --project shpo
There is no project shpo.

$ telo-control-plane ssh-repositories update git@git.acme.example:shop/billing.git --project shop --project finance
git@git.acme.example:shop/billing.git is now for shop, finance.

$ telo-control-plane ssh-repositories list
git@git.acme.example:shop/billing.git  shop, finance  ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP9Wehe8ghNwO0/z/aO738iG9B9xsZSuiQpAPbVe7+S5 telo.acme.example
```

The server is rebuilt with a new host key, and later the repository is taken away:

```
$ telo-control-plane ssh-repositories update git@git.acme.example:shop/billing.git --host-key SHA256:mwMkQxDsgUsCN7rgSljEwHcp3P9+u3lqybvXMRyz2uo
git.acme.example is trusted with the host key SHA256:mwMkQxDsgUsCN7rgSljEwHcp3P9+u3lqybvXMRyz2uo, for every repository there.

$ telo-control-plane ssh-repositories remove git@git.acme.example:shop/billing.git
git@git.acme.example:shop/billing.git is removed and its key deleted. Remove the deploy key at git.acme.example too.
```

### In the browser

Ana chooses **Open repository…**, then **Connect to gitlab.acme.example**, and approves on GitLab. Back in Studio she picks `shop/orders`. The bar reads `shop/orders`, `main`, no changes. She edits `telo.yaml`; the bar counts 1 changed file. She presses **Commit**, writes a message, and the commit is on `main` in GitLab under her name.

Meanwhile Ben pushed to `main`, changing `telo.yaml` too. Her next **Commit** says the branch moved and offers **Update**, which asks **Keep mine** or **Take theirs** for that one file; then her commit lands.

`main` is then protected. Her next commit is refused with GitLab's words; **Commit to a new branch** is already chosen, she names it `add-refunds`, and follows the link to open the merge request. The bar now reads `add-refunds`, and she goes on editing.

The request is merged and GitLab deletes the branch. The bar says "`add-refunds` is no longer on gitlab.acme.example. Switch branch to go on; your changes go along." She switches to `main`, and her one unfinished file is still changed.

Cy, a deployer of the project `shop`, has no account at GitLab. **Open repository…** shows them `shop/billing` under `git.acme.example`, marked SSH, with nothing to connect. They edit, press **Commit**, and the commit is on `main` with `cy@acme.example <cy@acme.example>` as its author. Dana, a viewer of `shop`, opens the same repository and reads "You can read `shop/billing` but not push to it."

| | Before | After |
|---|---|---|
| **Edit only** | contacts no server | runs nothing; a repository still opens, updates and commits through the page's server |
| **Sign out** | ends the sign-in | names the repositories with uncommitted changes or env files kept only there, asks, then removes the working copies too |
| `https://telo.acme.example/git` | Studio's page | the control plane's path; `404 not_found` where it names nothing |

### On the wire

Every request but the callback also carries the `authorization` and `dpop` headers a `/runner/v1` request does.

**Connecting:**

```
GET /git/v1/hosts

200 OK
{ "items": [
    { "id": "gth_7Kq2mVx9RtB4nWc8LpZs3D", "kind": "gitlab", "name": "gitlab.acme.example",
      "url": "https://gitlab.acme.example", "connection": null, "repositoryAccessUrl": null },
    { "id": "gth_2Hd6yTn4QsF8kJb1XwPe5M", "kind": "github", "name": "github.com",
      "url": "https://github.com", "connection": { "login": "ana-k", "connectedAt": "2026-12-20T08:30:00Z" },
      "repositoryAccessUrl": "https://github.com/apps/telo-acme/installations/new" },
    { "id": "gth_9Vc3rLm6KzS1gNx7DtYq4B", "kind": "ssh", "name": "git.acme.example",
      "url": "ssh://git.acme.example", "connection": null, "repositoryAccessUrl": null } ],
  "limits": { "maxFileBytes": 26214400, "maxCommitBytes": 26214400, "maxCommitChanges": 1000,
              "maxSnapshotBytes": 104857600, "maxSnapshotFiles": 10000 } }

POST /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/connection-requests

201 Created
{ "state": "Zk3vQ8sLr1", "expiresAt": "2026-12-29T10:15:00Z",
  "authorizationUrl": "https://gitlab.acme.example/oauth/authorize?client_id=4f1c9be27a60d3581e94&redirect_uri=https%3A%2F%2Ftelo.acme.example%2Fgit%2Fcallback&response_type=code&scope=read_api+write_repository&state=Zk3vQ8sLr1&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256" }

GET /git/callback?code=a7d20c11&state=Zk3vQ8sLr1

302 Found
location: https://telo.acme.example/#git-state=Zk3vQ8sLr1&git-code=a7d20c11

PUT /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/connection
content-type: application/json

{ "state": "Zk3vQ8sLr1", "code": "a7d20c11" }

200 OK
{ "id": "gth_7Kq2mVx9RtB4nWc8LpZs3D", "kind": "gitlab", "name": "gitlab.acme.example",
  "url": "https://gitlab.acme.example", "repositoryAccessUrl": null,
  "connection": { "login": "ana", "connectedAt": "2026-12-29T10:01:12Z" } }

GET /git/callback?code=a7d20c11&state=Zk3vQ8sLr1

410 Gone
content-type: text/html
(a page titled "Connect to a git host": "This request to connect is over. Go back to Studio, and choose Connect again if you are not connected.")

GET /git/callback?error=access_denied&state=Wm8xT2nYc6

302 Found
location: https://telo.acme.example/#git-state=Wm8xT2nYc6&git-error=access_denied

DELETE /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/connection

204 No Content
```

**Opening a repository:** the list, the one she picked, its branches, the head of one, and the files.

```
GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories?limit=50

200 OK
{ "items": [ { "id": "4812", "path": "shop/orders", "url": "https://gitlab.acme.example/shop/orders",
               "defaultBranch": null, "canPush": null } ],
  "nextCursor": null }

GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories?path=shop%2Fno-such

200 OK
{ "items": [], "nextCursor": null }

GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812

200 OK
{ "id": "4812", "path": "shop/orders", "url": "https://gitlab.acme.example/shop/orders",
  "defaultBranch": "main", "canPush": true }

GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/branches

200 OK
{ "items": [ { "name": "main", "commit": "9c1e0f5b7a2d4c6e8f00112233445566778899aa" },
             { "name": "spike", "commit": "07aa51c2d3e4f5061728394a5b6c7d8e9f001122" } ],
  "nextCursor": null }

GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/branches?name=main

200 OK
{ "items": [ { "name": "main", "commit": "9c1e0f5b7a2d4c6e8f00112233445566778899aa" } ], "nextCursor": null }

GET /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits/9c1e0f5b7a2d4c6e8f00112233445566778899aa/snapshot

200 OK
content-type: application/x-tar
```

The one reached by SSH, found by its address, then read alone; its other routes differ in nothing but the two ids:

```
GET /git/v1/hosts/gth_9Vc3rLm6KzS1gNx7DtYq4B/repositories?path=git%40git.acme.example%3Ashop%2Fbilling.git

200 OK
{ "items": [ { "id": "gtr_5Wn8pHj2XvC6bQk9RsTf3A", "path": "shop/billing", "url": "git@git.acme.example:shop/billing.git",
               "defaultBranch": null, "canPush": null } ],
  "nextCursor": null }

GET /git/v1/hosts/gth_9Vc3rLm6KzS1gNx7DtYq4B/repositories/gtr_5Wn8pHj2XvC6bQk9RsTf3A

200 OK
{ "id": "gtr_5Wn8pHj2XvC6bQk9RsTf3A", "path": "shop/billing", "url": "git@git.acme.example:shop/billing.git",
  "defaultBranch": "main", "canPush": true }
```

**Committing:** to `main`, to a new branch, and the first commit of an empty repository.

```
POST /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits
content-type: application/json

{ "branch": "main", "createBranch": false,
  "baseCommit": "9c1e0f5b7a2d4c6e8f00112233445566778899aa",
  "message": "Add the refunds route",
  "changes": [
    { "op": "put", "path": "telo.yaml", "mode": "file", "encoding": "utf8", "content": "kind: Telo.Application\nmetadata: { name: orders, version: 1.1.0 }\n" },
    { "op": "put", "path": "logo.png", "mode": "file", "encoding": "base64", "content": "iVBORw0KGgo=" },
    { "op": "delete", "path": "routes/old.yaml" } ] }

201 Created
{ "commit": "51d7a3e8c94b0f6215ad7788990011aabbccddee", "branch": "main", "pullRequestUrl": null }

POST /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits
content-type: application/json

{ "branch": "add-refunds", "createBranch": true,
  "baseCommit": "51d7a3e8c94b0f6215ad7788990011aabbccddee",
  "message": "Check the refund's amount",
  "changes": [ { "op": "put", "path": "bin/check.sh", "mode": "executable", "encoding": "utf8", "content": "#!/bin/sh\nexit 0\n" } ] }

201 Created
{ "commit": "e4b90d17f6a8325c0011223344556677889900ab", "branch": "add-refunds",
  "pullRequestUrl": "https://gitlab.acme.example/shop/orders/-/merge_requests/new?merge_request%5Bsource_branch%5D=add-refunds" }

POST /git/v1/hosts/gth_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4977/commits
content-type: application/json

{ "branch": "main", "createBranch": false, "baseCommit": null, "message": "Start",
  "changes": [ { "op": "put", "path": "telo.yaml", "mode": "file", "encoding": "utf8", "content": "kind: Telo.Application\nmetadata: { name: billing, version: 1.0.0 }\n" } ] }

201 Created
{ "commit": "3fd2c1b0a99887766554433221100ffeeddccbba", "branch": "main", "pullRequestUrl": null }
```

**Refused**, each as `application/problem+json`. The first commit above, sent once each of these holds: Ben has pushed; `main` is protected; the host no longer hands out the base; `assets/intro.mp4` is among its changes; its `logo.png` is kept in Git LFS.

```
409 Conflict
{ "type": "about:blank", "title": "Conflict", "status": 409, "code": "branch_moved",
  "detail": "main has moved.", "headCommit": "b2f86c0d1e3a5947ffeeddccbbaa009988776655" }

422 Unprocessable Content
{ "type": "about:blank", "title": "Unprocessable Content", "status": 422, "code": "push_rejected",
  "detail": "GitLab: You are not allowed to push code to protected branches on this project." }

404 Not Found
{ "type": "about:blank", "title": "Not Found", "status": 404, "code": "commit_not_found",
  "detail": "gitlab.acme.example does not hand out the commit 9c1e0f5b7a2d." }

413 Content Too Large
{ "type": "about:blank", "title": "Content Too Large", "status": 413, "code": "commit_too_large",
  "detail": "assets/intro.mp4 is 41.0 MiB; a file may have 25 MiB." }

422 Unprocessable Content
{ "type": "about:blank", "title": "Unprocessable Content", "status": 422, "code": "validation_failed",
  "detail": "/body/changes/1/path: logo.png is kept in Git LFS, which this server does not write",
  "errors": [ { "pointer": "/body/changes/1/path", "code": "invalid", "message": "logo.png is kept in Git LFS, which this server does not write" } ] }
```

The commit to `add-refunds` where that branch is there with other content; the repository list with no connection, and with the host down; the snapshot of a repository over the limits; the SSH repository before its key is pasted, and once its server has another host key; and a commit to it by Dana, a viewer:

```
409 Conflict
{ "type": "about:blank", "title": "Conflict", "status": 409, "code": "branch_exists",
  "detail": "The branch add-refunds is already there." }

409 Conflict
{ "type": "about:blank", "title": "Conflict", "status": 409, "code": "git_connection_required",
  "detail": "Connect to gitlab.acme.example to go on." }

502 Bad Gateway
{ "type": "about:blank", "title": "Bad Gateway", "status": 502, "code": "git_host_unreachable",
  "detail": "gitlab.acme.example does not answer." }

422 Unprocessable Content
{ "type": "about:blank", "title": "Unprocessable Content", "status": 422, "code": "repository_too_large",
  "detail": "shop/orders has 23410 files; 10000 can be opened in the browser. Studio desktop opens it." }

502 Bad Gateway
{ "type": "about:blank", "title": "Bad Gateway", "status": 502, "code": "deploy_key_rejected",
  "detail": "git.acme.example does not accept the deploy key of shop/billing. Its operator adds it there." }

502 Bad Gateway
{ "type": "about:blank", "title": "Bad Gateway", "status": 502, "code": "git_host_key_changed",
  "detail": "git.acme.example has another host key than before. Nothing was sent; its operator confirms the new one." }

403 Forbidden
{ "type": "about:blank", "title": "Forbidden", "status": 403, "code": "insufficient_role",
  "detail": "A commit to shop/billing takes the role deployer or admin in one of its projects." }
```

### On the desktop

On a new computer Ben chooses **Open repository…**, enters `git@gitlab.acme.example:shop/orders.git` and the folder `~/work`, and Studio opens `~/work/orders`, cloned with his own SSH key. For an experiment he chooses **Commit to a new branch** before his first commit and names it `try-rounding`; `main` stays where it was.

Ben opens the checkout he already has with **Open folder…** and presses **Commit and push**. His own signing key signs the commit, and his own credentials push it.

A commit made while Ana pushed is refused as `branch_moved`; **Update** merges her work, and **Push** sends both.

Once `main` is protected, his push is refused after the commit was made. **Commit to a new branch** is chosen; he names it `fix-totals`. The dialog says "`main` goes back to `origin/main`; your commits are on `fix-totals`.", and the link in git's output opens the merge request.

What the shell refuses:

| Code | What Studio says |
|---|---|
| `git_not_found` | Git is not installed, or Studio cannot find it. Get it at https://git-scm.com/downloads. |
| `git_operation_in_progress` | A merge is in progress in this repository. Finish or abort it in your git client. |
| `head_detached` | No branch is checked out here. Commit to a new branch. |
| `branch_moved` | origin/main has commits you do not have. Update, then push. |
| `push_rejected` | The host's words, then: Commit to a new branch. |
