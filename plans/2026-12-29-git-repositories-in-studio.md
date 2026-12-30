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

- Command `telo-control-plane github add`, with `--client-id`, `--client-secret-file` (`-` reads standard input) and `--app-slug`, all required, and `--url` for an Enterprise Server (github.com where left out).
- Command `telo-control-plane gitlab add`, with `--client-id` and `--client-secret-file`, both required, and `--url` for a self-managed server (gitlab.com where left out).
- Commands `update`, `list` and `remove` under each of `telo-control-plane github` and `telo-control-plane gitlab`, for that kind's hosts alone. `update` takes the host and `--client-secret-file`, and for GitHub `--app-slug`.
- Command `telo-control-plane git-repositories add`, with a repository's SSH address and `--project` (repeatable), both required, and `--host-key` for the fingerprint its server must have.
- Commands `telo-control-plane git-repositories update`, with the address and `--project` or `--host-key`, `list` and `remove`.
- The routes below `/git/v1` and their members, as **The wire** lists them, and the id prefixes `ght_` of a host and `gtr_` of a repository reached by SSH.
- Route `/git/callback`, the redirect address registered at each host, and the fragment keys `git-state`, `git-code` and `git-error` it returns to Studio with.
- Discovery feature `gitRepositories`.
- Audit actions `git_host.added`, `git_host.updated`, `git_host.removed`, `git_connection.created`, `git_connection.deleted`, `git_repository.added`, `git_repository.updated`, `git_repository.removed` and `git_commit.created`.
- Refusal codes of `/git/v1`: `git_connection_required`, `git_host_unreachable`, `git_key_rejected`, `git_host_key_changed`, `branch_moved`, `branch_exists`, `push_rejected`, `commit_not_found`, `commit_too_large`, `repository_too_large`.

Studio, both builds:

- Workspace menu item **Open repository…**
- The repository bar above the tabs: the repository, its branch, the number of changed files, **Commit**, **Update** and **Switch branch**.
- **Commit to a new branch** in the commit dialog, and the link to the host's page for a pull or merge request.

Studio, web build:

- **Discard changes** in the repository bar, and **Sign In** there and in the Open repository window while signed out.
- **Connect to `<host>`**, **Disconnect from `<host>`** and **Choose repositories on `<host>`** in the Open repository window, the last also beside a disabled **Commit**.
- Workspace menu item **Copy to repository…**
- Workspace root `/repositories/<id>` and `localStorage` key `telo-studio:repositories:working-copies:v1`.

Studio, desktop build:

- **Commit and push** in the commit dialog, and **Push** where there is nothing to commit and commits to push.
- Refusal codes of the shell: `git_not_found`, `git_operation_in_progress`, `head_detached`, `branch_moved`, `push_rejected`.

Documentation: the page `docs/git-hosts.md`.

**Changed**

- **Open folder…** (desktop) on a git checkout shows the repository bar.
- **Edit only** (web): nothing runs, but opening, updating and committing a repository still asks the page's control plane.
- Signing out of the page's control plane removes that account's working copies of repositories from the browser, after a confirmation naming those with uncommitted changes.
- `/git` becomes a path of the control plane's, no longer one of Studio's.

**Removed**

None. Telo Cloud's menus, sign-in and behaviour stay as they are.

## Vocabulary

None.

## Impact

- **Performance:** None on a hot path. An open repository's head is asked on focus, every 30 seconds and before a commit; its content is downloaded only on open, **Update** and **Switch branch**, at most 100 MiB, and at most 4 such transfers or commits run at once in a control plane's process. Over SSH, reading a head is a connection of its own.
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

**The operator registers one application per host**, for github.com and gitlab.com as for a self-managed server. Where there is no such host and no SSH repository the person may see, and where the control plane lacks the feature `gitRepositories`, **Open repository…** says "No git host is set up on `<name>`. Studio desktop opens any repository with your own git." and links to `docs/git-hosts.md`. A page with no control plane says "This page has no server. Studio desktop opens any repository with your own git." The studio server has no commands for hosts and so always says the first: a person at their own computer has git, and Studio desktop needs no registration.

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

**A person connects once per host.** **Connect to `<host>`** opens the host's consent page (authorization code with PKCE) and returns to Studio. The request's state is single-use, good for 15 minutes and bound to the account. The callback only forwards the code to the admitted Studio origin the request began at, and Studio completes it with a signed-in request, only in the browser that holds the pending request; a link sent to somebody else connects nothing. A callback whose state is unknown, used or expired answers a plain page of the control plane's with 410, as the sign-in callback does, since nothing says which Studio to return to; a malformed one answers 400. On GitHub the App must also be installed on the repositories, which **Choose repositories on `<host>`** opens.

**Another application at the same host is `remove`, then `add`.** Refresh tokens belong to the application that issued them, so `update` takes no `--client-id`; working copies survive, being kept by the host's address.

**The token never leaves the control plane.** It is sealed as identity providers' secrets are, one connection per account and host, and is in no answer, log line, session or agent. Both hosts' refresh tokens are single-use, so a renewal runs under a store lease and is saved before it is used; one whose answer was lost ends the connection with `git_connection_required`. Disconnecting, removing the account and removing the host delete the connection and revoke it at the host where the host answers. The audit names the host, repository, branch and commit id, never the message, paths or content; removing a host or an account is one entry with the number of connections it ended.

**Any signed-in account may connect.** What it may do to a repository is the host's answer to that person; the control plane's roles do not come into it. Opening a repository asks the host the first step of a push, whose answer covers the person's role, an archived repository and an App not installed there, by one rule for both hosts. Where it is no, **Commit** is disabled with "You can read `<repository>` but not push to it.", on GitHub with **Choose repositories on `<host>`** beside it, and is asked again on focus.

#### SSH

**The operator adds a repository to one or more projects** with `git-repositories add`. The control plane makes an Ed25519 key pair for it, keeps the private half sealed as identity providers' secrets are, and prints the public half, which the operator pastes at the git server as a deploy key with write access. Nobody connects, nothing is renewed, and GitHub and GitLab can be reached this way too. Until the key is accepted, opening answers `git_key_rejected`.

**The project's roles decide who may do what.** An account sees a repository where it sees one of its projects; for others it does not exist. A `deployer` or `admin` of such a project may commit, a `viewer` only opens, and a deployer limited to stages counts as a viewer, as for everything that belongs to a whole project. `canPush` is that role and the server's answer to the first step of a push together, so a key added without write access shows as read-only.

**The server's key is checked.** `add` connects, keeps the server's host key and prints its fingerprint; with `--host-key` it refuses a server with another. The key is kept per server. Where it is another later, nothing is sent and every request answers `git_host_key_changed`, until the operator gives the new fingerprint with `git-repositories update --host-key`.

**The author** is the account's name and email, and the committer the same. An account with no email gets `<account id>@<the control plane's host>`.

**The conversation** is the same objects, packs, limits, retry rule and conflicts over another transport: `russh`, with aws-lc for its cryptography and Ed25519 keys alone, runs `git-upload-pack` and `git-receive-pack`. It speaks git's protocol version 0, which every server answers with no setting. Branches and heads come from what the server advertises, there being no REST API. The link to open a pull or merge request is the first `https` address in what the server says to a push of a new branch, where it says one.

#### Both ways

**The Open repository window has one field.** It filters the repositories loaded so far, the most recently active first, and takes `owner/name` or a repository's address for one not among them. Every page is one request to the host; the App's installations are never walked. SSH repositories stand under their server's name, marked SSH.

**Repository content travels by the git protocol**, for GitHub and GitLab smart HTTP, with version 2 for reading; their REST APIs only list repositories and branches and say who the person is. `gix-pack` (0.75 or later), `gix-object` and `gix-packetline` read and write the objects; the conversation with the host is the control plane's own, over its existing HTTP transport or SSH. The person's token is the HTTP password, with the user name `x-access-token` on GitHub and `oauth2` on GitLab. A commit reads the parent's trees, without file contents where the host offers that, and the `.gitattributes` above the changed paths; it changes the named paths alone and pushes without force against the expected head. Executable modes, symbolic links and submodules it does not touch survive, and an empty repository takes a first commit.

- **A retry yields one commit.** A push against an expected head lands once. Before it answers `branch_moved` or `branch_exists`, the control plane compares the branch's head with the request: where its only parent is the request's base and its tree is the tree the request makes, the answer is that commit. Studio may resend a request whose answer was lost, after a reload too, and stores nothing for it.
- **The author** of a commit to GitHub or GitLab is the connected person: GitHub's no-reply address, or the commit email GitLab gives. The control plane sets the time.
- **Git LFS** pointers are kept as they are; changing a path LFS tracks is refused with `validation_failed`, naming it.
- **Limits**, stated by the control plane and checked by Studio first: 25 MiB for a file, 25 MiB and 1,000 changes for a commit, 100 MiB and 10,000 files for a snapshot, which the browser holds whole. They are checked before the first byte is answered; a repository over them is told to be opened in Studio desktop.
- **Load.** A process runs at most 4 snapshots and commits at once and answers the next with the existing `503 overloaded`, before reading its body. Packs and bodies are spooled in a directory of their own in the state directory, emptied at start, so the limits bound it at about 700 MiB. An operation ends after 10 minutes, or 60 seconds without a byte from the host.

**The working copy** is today's: files in the browser's private file system, changes decided on bytes, sensitive env files left out by the nearest `telo-workspace.yaml`. Its id is minted on the device. The index records the account, the host's address, the repository's id (the host's own, or the control plane's for SSH), the display path, the branch and the base commit, so a renamed repository stays the same one, and there is one copy per account, host and repository. The session's workspace name is the host's address with the repository id, so a session resumes on another device.

A working copy whose branch moved is offered **Update**; nothing is downloaded unasked. Update merges per file and asks **Keep mine** or **Take theirs** where both sides changed one. **Switch branch** is the same merge towards another branch's head, so uncommitted changes go along; cancelling it changes nothing. After **Commit to a new branch** the copy continues on that branch.

**A branch deleted at the host**, as most are once merged, is never read as an empty one: only a copy with no base commit takes an absent branch for "no commit yet". The bar says "`add-refunds` is no longer on `<host>`. Switch branch to go on; your changes go along.", and offers **Switch branch**, **Commit to a new branch** and **Discard changes**. Where the host no longer has the base commit either, a commit is `commit_not_found` with the same sentence.

**Copy to repository…** writes the browser workspace into a clean working copy as uncommitted changes, under the rules the copy to a Telo Cloud project has today, and offers to remove the browser workspace once the commit lands.

**Only an explicit Sign out removes working copies.** The workspace menu lists the copies of the account that last signed in, signed in or not, so an expired sign-in stops committing and nothing else. When another account signs in, the former one's copies are hidden, and return with it.

### Desktop: the user's own git

**Nothing is registered and nothing is connected.** The shell runs the installed `git`, so the user's credentials, SSH agent, hooks, signing and Git LFS work as in a terminal, and any host git reaches works. Where git refuses, Studio shows git's own words and changes nothing.

**Open repository…** takes a repository address and a parent folder below the home directory, clones, and opens the result. **Open folder…** on an existing checkout shows the same bar.

- **Environment.** On macOS and Linux the shell reads the environment of the user's login shell once, so a Studio started from the desktop finds the git, LFS, signing and hook programs a terminal finds.
- **Prompts.** Terminal prompts are off, and the user's credential helper, askpass and agents are left alone. A failure links to `docs/studio.md`, which names credential helpers, `ssh-agent`, and connecting once in a terminal to accept a host key.
- **What is committed.** The dialog lists the changes below the opened folder, all ticked, and commits those paths alone: files staged elsewhere stay staged. A partly staged file is marked, since all of it is committed. A sensitive env file is never committed, tracked or staged though it be, and the dialog names it. The `telo-workspace.yaml` files that decide are read from the checkout's root down to each file, above the opened folder and unchanged ones included. Changed submodule pointers are named and left out.
- **Pushing.** **Commit and push** is the primary button and **Commit** the other; the dialog counts earlier unpushed commits that go along. With no upstream it pushes to `remote.pushDefault`, else `origin`, else the only remote, and sets the upstream; with several and none of those it asks. With no remote only **Commit** is offered. Studio never forces.
- **A failed push.** Studio fetches to tell which refusal it was: `branch_moved` where the upstream holds commits the checkout lacks, `push_rejected` where it does not, git's words alone where the fetch fails too.
- **Update** fetches, then merges the upstream; git fast-forwards where it can and keeps uncommitted edits to files the merge does not touch. Where one is in the way it changes nothing, and git's words are shown. A conflict is aborted, which puts the checkout back, and the files are named for the user's git client. Nothing is fetched in the background, since that could ask for a credential.
- **Switch branch** is git's own switch.
- **Refused, and said so:** git not installed (with where to get it); a merge, rebase or cherry-pick in progress, to be finished in the user's client. A detached HEAD offers only **Commit to a new branch**.

### Both

**Commit to a new branch** is a choice in the commit dialog, as in the hosts' own editors, and is preselected after `push_rejected`. That is one refusal, in the host's own words, whether a protected branch, a push rule, a hook, a required signature or a missing permission is the reason. In the web build nothing was committed yet. On the desktop the commit exists: the new branch is made at it and pushed, and then the old branch goes back to its upstream where the upstream is an ancestor, uncommitted files staying as they are. The dialog says so: "`main` goes back to `origin/main`; your commits are on `add-refunds`." Afterwards the web build links to the host's page for a pull or merge request, and the desktop build to the links in git's output.

Editing pauses while an update, a branch switch or a conflict is open, and an update waits for a session's sync and an agent's turn, as a working copy's does today.

### The wire

Specified in a section **Git repositories API** of the control plane's README. It follows the deploy protocol's conventions: camelCase, an absent value is null, lists are `{ items, nextCursor }` under `cursor` and `limit`, refusals are `application/problem+json` read by `code`. Every route but the callback takes an account's access token as `/runner/v1` does, and refuses a deploy token. `{host}` is the id minted by `add`; `{repository}` is the host's own numeric id, or for SSH the id minted by `git-repositories add`. The routes are the same for both ways: a server with SSH repositories the caller may see is a host of kind `ssh`, whose connection routes answer `not_found`.

| Method and path below `/git/v1` | Request | Answer |
|---|---|---|
| `GET hosts` | none | 200 `{ items: [GitHost], limits }`, not paged, at most 16 |
| `POST hosts/{host}/connection-requests` | none; returns to the page's `Origin` | 201 `{ state, authorizationUrl, expiresAt }` |
| `PUT hosts/{host}/connection` | `{ state, code }` | 200 `GitHost` |
| `DELETE hosts/{host}/connection` | none | 204, also where there is none |
| `GET hosts/{host}/repositories` | `cursor`, `limit`, or `path` | 200 `{ items: [Repository], nextCursor }`; with `path`, one or none |
| `GET hosts/{host}/repositories/{repository}` | none | 200 `Repository` |
| `GET hosts/{host}/repositories/{repository}/branches` | `cursor`, `limit`, or `name` | 200 `{ items: [{ name, commit }], nextCursor }`; with `name`, one or none, which is how a head is read |
| `GET hosts/{host}/repositories/{repository}/commits/{commit}/snapshot` | none | 200 `application/x-tar` |
| `POST hosts/{host}/repositories/{repository}/commits` | `{ branch, createBranch, baseCommit, message, changes }` | 201 `{ commit, branch, pullRequestUrl }` |

`GET /git/callback` takes the host's `state` with `code` or `error`, and redirects to `<Studio's origin>/#git-state=<state>&git-code=<code>`, or `&git-error=<error>`.

- `GitHost` is `{ id, kind, name, url, connection, repositoryAccessUrl }`: `kind` is `github`, `gitlab` or `ssh`, `name` the address without its scheme, `connection` `{ login, connectedAt }` or null, always null for `ssh`, which needs none, `repositoryAccessUrl` the App's installation page, null on GitLab.
- `Repository` is `{ id, path, url, defaultBranch, canPush }`; `canPush` is null in a list, which does not ask it.
- `limits` is `{ maxFileBytes, maxCommitBytes, maxCommitChanges, maxSnapshotBytes, maxSnapshotFiles }`.
- A change is `{ op: "put", path, mode, encoding, content }`, `mode` being `file` or `executable` and `encoding` `utf8` or `base64`, or `{ op: "delete", path }`.
- `createBranch: true` starts a branch that must not exist at `baseCommit`. `baseCommit: null` says the repository was empty: the branch is started, and `createBranch` is not read.
- `pullRequestUrl` is the host's page for a pull or merge request, null on the default branch, and over SSH where the server names none.

| Code | Status | When |
|---|---|---|
| `git_connection_required` | 409 | the account has no connection to the host, or it ended |
| `git_host_unreachable` | 502 | the host does not answer |
| `git_key_rejected` | 502 | the server does not accept the repository's SSH key |
| `git_host_key_changed` | 502 | the server's host key is not the one kept |
| `branch_moved` | 409 | the head is not `baseCommit`, a null one with the branch there included; carries `head`, null where the branch is gone |
| `branch_exists` | 409 | `createBranch` with a `baseCommit`, and the branch is there |
| `push_rejected` | 422 | the host refused the push; `detail` holds its words |
| `commit_not_found` | 404 | the host no longer has the commit, or a commit's `baseCommit` |
| `commit_too_large` | 413 | a commit or a file of it is over a limit |
| `repository_too_large` | 422 | the snapshot is over a limit |

The codes the control plane has keep their meaning here: `validation_failed` (a branch name, a `state` or `code`, a change, each by its pointer), `not_found` (a host, or a repository the person may not see), `rate_limited` (the host's own limit for that person), `overloaded` and `storage_full`.

### Where the code lives

- **Control plane:** a module of its own for git hosts, with the store tables in a new migration. Requests go out through the existing egress policy, which admits private networks and refuses loopback and link-local addresses, go to the listed address alone (for github.com also `api.github.com`), and follow no redirect off it. `SSL_CERT_FILE` covers a private authority. SSH connections are held to the same rule for addresses. `russh` is taken without its default features, so it brings neither C nor a crypto crate the native dependency check refuses.
- **Studio:** the neutral files (`working-copy.ts`, `three-way-merge.ts`, `byte-store.ts`, `opfs-byte-store.ts`, `snapshot-tar.ts`, `browser-workspace-files.ts`, the adapter class, and the change and limit types) move from `src/cloud/` to `src/working-copy/`, where Telo Cloud's code imports them. The update there gains the branch it moves to. The new feature's controller is its own, in `src/repositories/`, and imports nothing of `src/cloud/`. Both controllers use the conflict dialog, which becomes presentational in `src/components/working-copy/`, and the editor's host interface (open, close, reload, idle). Telo Cloud's behaviour, storage root and test assertions do not change.
- **Desktop shell:** checkout operations grow from `src-tauri/src/workspace_git.rs`, whose reading commands keep `core.fsmonitor` off.

### Documentation and releases

`docs/studio.md` gains a section on repositories for both builds, and a new `docs/git-hosts.md` holds the registration steps, a template of GitHub's prefilled registration link for a person and for an organization, adding a repository by SSH with where GitHub, GitLab and Gitea take a deploy key, when to choose which way, the commands, and that Studio desktop is the way on a computer of one's own. The READMEs of the control plane and Studio, and the control plane's and Studio's package guides, change with them. `apps/control-plane` and `apps/studio` each ship an `Added` fragment.

### Verify

- First, with a registered GitHub App, before the GitHub part is built. The rest waits for none of it, and a fallback is built only where its check fails:

  | Check | If it fails |
  |---|---|
  | A push with a person's token | GitHub commits go through its git data API, which has the same expected-head rule; nothing on the wire changes |
  | `GET /user/repos` holds a private repository the App is installed on | GitHub's list answers no items, and the field takes `owner/name` or an address |
  | A push's first step answers 403 on a public repository without the App | `canPush` is GitHub's `permissions.push`, and **Choose repositories on `<host>`** stands beside every `push_rejected` too |

- Against a real GitHub App on github.com and a real application on gitlab.com, and against a self-managed GitLab and a GitHub Enterprise Server: connect, open a private repository, commit, update, switch branch, renew an expired token, disconnect.
- By SSH, against GitHub, GitLab, Gitea and a plain OpenSSH server with bare repositories: add, open, commit, commit to a new branch, update, switch branch. A key not yet pasted is `git_key_rejected`, one without write access gives `canPush: false`, and a changed host key sends nothing until `update --host-key`.
- By SSH, a viewer and a deployer limited to stages open and cannot commit; an account outside the project gets `not_found` and does not see the server.
- No token or private key is in a response, log line, session or browser storage.
- A callback opened in a browser that did not begin the request connects nothing; one opened twice answers the 410 page.
- After `github update` or `gitlab update` with a new secret, a connected person commits past a renewal without connecting again.
- Two commits against one head: one lands, the other is `branch_moved` and nothing is lost. A commit whose answer is lost, sent again after a reload, is one commit, on an existing branch and on a new one.
- An executable file, a link, a submodule and an `export-ignore` path survive a commit on both hosts; an empty repository takes a first commit, and where somebody added a README meanwhile it is `branch_moved` and lands after **Update**.
- A push by somebody else causes no download until **Update** is pressed. A repository over each limit is refused with its reason, a fifth transfer is `overloaded`, and the spool is empty after a kill and a restart.
- A branch deleted at the host with changes open: no file is removed, and **Switch branch** to `main` shows exactly those changes, after a squash merge too. A cancelled conflict leaves the old branch and its files.
- A public repository without the App: **Commit** is disabled with the link; once the App is installed and the tab is focused, it is enabled. A protected `main` keeps it enabled.
- `telo-studio-server` shows the sentence and the link under **Open repository…**.
- A listed address that redirects to another origin, or resolves to loopback, is refused.
- An expired sign-in leaves uncommitted changes editable; another account does not see them; they are there when the first returns.
- Desktop: files staged outside the selection are staged afterwards; a staged sensitive env file is not in the commit, one marked only above the opened folder included; signing, hooks and LFS run in a Studio started from Finder; a push with no credential ends with git's message and never waits. On Linux, macOS and Windows.
- Desktop update: diverged branches merge; an uncommitted edit elsewhere stays; one in the way and a conflict both leave the checkout as it was.
- Desktop, a protected `main`: after **Commit to a new branch**, `main` equals `origin/main` and the new branch holds every commit.
- `pnpm run check:native-dependencies` passes. Nothing in `src/repositories/` or `src/working-copy/` imports `src/cloud/`. Telo Cloud's tests pass with nothing changed but import paths.

## Decisions

- **The control plane holds the token in the web build.** The page runs code it downloads, and GitHub answers no cross-origin token request. Rejected: a token in the page; a separate service, one more component for every operator.
- **Every installation registers its own applications.** The user's decision. Rejected: applications of Telo's own, shipped with releases.
- **`github` and `gitlab` are commands of their own.** The user's decision. Each takes different values, so each has only flags that apply to it, and an operator types the name they know. Rejected: one `git-hosts` command taking the kind.
- **SSH beside GitHub and GitLab.** The user's decision. SSH reaches any git server with nothing registered; the applications let people open their own repositories with no operator, under their own name and rights. Rejected: either alone.
- **An SSH key per repository.** GitHub takes a deploy key on one repository only, and a lost key opens one. Rejected: one key for the installation, which needs a user account at the host that is added to every repository, and opens all of them; a key per person, one more thing for everybody to set up, where the applications already serve people under their own rights.
- **The operator adds SSH repositories, and projects decide who sees them.** The server sees one key whoever commits, so the control plane must decide, by the roles it has. Rejected: an address typed by a person, which could make the control plane ask its own network.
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

$ telo-control-plane github update github.com --client-id Iv23liOther3Lm5Ty7Hs
--client-id names another application. Remove github.com and add it again; people then connect again.

$ telo-control-plane gitlab list
gitlab.acme.example  4f1c9be27a60d3581e94

$ telo-control-plane gitlab update gitlab.acme.example --client-secret-file /root/gitlab-secret-2027
gitlab.acme.example is changed. People stay connected.

$ telo-control-plane gitlab remove github.com
There is no GitLab host github.com.

$ telo-control-plane github remove github.com
github.com is off. The connections of 3 accounts are deleted.

$ telo-control-plane gitlab add --url https://git17.acme.example --client-id 77e0b1c4d9a25f386012 --client-secret-file /root/git17-secret
16 git hosts are set up, which is the most there may be. Remove one first.
```

A repository on a Gitea of the company's own, reached by SSH:

```
$ telo-control-plane git-repositories add git@git.acme.example:shop/billing.git --project shop
git.acme.example has the host key SHA256:NpdN7KGGHPi453b4xkqstiXvYRHQSCfu1QLd0ZtGpl0. Compare it with the server's.
git@git.acme.example:shop/billing.git is added for shop. Add this deploy key there, with write access:
ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP9Wehe8ghNwO0/z/aO738iG9B9xsZSuiQpAPbVe7+S5 telo.acme.example

$ telo-control-plane git-repositories add git@git.acme.example:shop/billing.git --project shop
git@git.acme.example:shop/billing.git is already added. Change it with telo-control-plane git-repositories update.

$ telo-control-plane git-repositories add https://git.acme.example/shop/billing.git --project shop
https://git.acme.example/shop/billing.git is not an SSH address, as git@git.acme.example:shop/billing.git or ssh://git@git.acme.example:2222/shop/billing.git.

$ telo-control-plane git-repositories update git@git.acme.example:shop/billing.git --project shop --project finance
git@git.acme.example:shop/billing.git is now for shop, finance.

$ telo-control-plane git-repositories list
git@git.acme.example:shop/billing.git  shop, finance  ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIP9Wehe8ghNwO0/z/aO738iG9B9xsZSuiQpAPbVe7+S5 telo.acme.example
```

The server is rebuilt with a new host key, and later the repository is taken away:

```
$ telo-control-plane git-repositories update git@git.acme.example:shop/billing.git --host-key SHA256:mwMkQxDsgUsCN7rgSljEwHcp3P9+u3lqybvXMRyz2uo
git.acme.example is trusted with the host key SHA256:mwMkQxDsgUsCN7rgSljEwHcp3P9+u3lqybvXMRyz2uo, for every repository there.

$ telo-control-plane git-repositories remove git@git.acme.example:shop/billing.git
git@git.acme.example:shop/billing.git is removed and its key deleted. Remove the deploy key at git.acme.example too.
```

### In the browser

Ana chooses **Open repository…**, then **Connect to gitlab.acme.example**, and approves on GitLab. Back in Studio she picks `shop/orders`. The bar reads `shop/orders`, `main`, no changes. She edits `telo.yaml`; the bar counts 1 changed file. She presses **Commit**, writes a message, and the commit is on `main` in GitLab under her name.

Meanwhile Ben pushed to `main`, changing `telo.yaml` too. Her next **Commit** says the branch moved and offers **Update**, which asks **Keep mine** or **Take theirs** for that one file; then her commit lands.

`main` is then protected. Her next commit is refused with GitLab's words; **Commit to a new branch** is already chosen, she names it `add-refunds`, and follows the link to open the merge request. The bar now reads `add-refunds`, and she goes on editing.

The request is merged and GitLab deletes the branch. The bar says "`add-refunds` is no longer on gitlab.acme.example. Switch branch to go on; your changes go along." She switches to `main`, and her one unfinished file is still changed.

Cy, a deployer of the project `shop`, has no account at GitLab. **Open repository…** shows them `shop/billing` under `git.acme.example`, marked SSH, with nothing to connect. They edit, press **Commit**, and the commit is on `main` with their name as its author. Dana, a viewer of `shop`, opens the same repository and reads "You can read `shop/billing` but not push to it."

| | Before | After |
|---|---|---|
| **Edit only** | contacts no server | runs nothing; a repository still opens, updates and commits through the page's server |
| **Sign out** | ends the sign-in | names the repositories with uncommitted changes, asks, then removes the working copies too |
| `https://telo.acme.example/git` | Studio's page | the control plane's path; `404 not_found` where it names nothing |

### On the wire

Every request but the callback also carries the `authorization` and `dpop` headers a `/runner/v1` request does. The control plane says it serves this in `GET /.well-known/telo-deploy`, where `features` holds `"gitRepositories"`.

**Connecting:**

```
GET /git/v1/hosts

200 OK
{ "items": [
    { "id": "ght_7Kq2mVx9RtB4nWc8LpZs3D", "kind": "gitlab", "name": "gitlab.acme.example",
      "url": "https://gitlab.acme.example", "connection": null, "repositoryAccessUrl": null },
    { "id": "ght_2Hd6yTn4QsF8kJb1XwPe5M", "kind": "github", "name": "github.com",
      "url": "https://github.com", "connection": { "login": "ana-k", "connectedAt": "2026-12-20T08:30:00Z" },
      "repositoryAccessUrl": "https://github.com/apps/telo-acme/installations/new" },
    { "id": "ght_9Vc3rLm6KzS1gNx7DtYq4B", "kind": "ssh", "name": "git.acme.example",
      "url": "ssh://git.acme.example", "connection": null, "repositoryAccessUrl": null } ],
  "limits": { "maxFileBytes": 26214400, "maxCommitBytes": 26214400, "maxCommitChanges": 1000,
              "maxSnapshotBytes": 104857600, "maxSnapshotFiles": 10000 } }

POST /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/connection-requests

201 Created
{ "state": "Zk3vQ8sLr1", "expiresAt": "2026-12-29T10:15:00Z",
  "authorizationUrl": "https://gitlab.acme.example/oauth/authorize?client_id=4f1c9be27a60d3581e94&redirect_uri=https%3A%2F%2Ftelo.acme.example%2Fgit%2Fcallback&response_type=code&scope=read_api+write_repository&state=Zk3vQ8sLr1&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256" }

GET /git/callback?code=a7d20c11&state=Zk3vQ8sLr1

302 Found
location: https://telo.acme.example/#git-state=Zk3vQ8sLr1&git-code=a7d20c11

GET /git/callback?error=access_denied&state=Zk3vQ8sLr1

302 Found
location: https://telo.acme.example/#git-state=Zk3vQ8sLr1&git-error=access_denied

GET /git/callback?code=a7d20c11&state=Zk3vQ8sLr1

410 Gone
content-type: text/html
(a page titled "Connect to a git host": "This request to connect is over. Go back to Studio and choose Connect again.")

PUT /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/connection
content-type: application/json

{ "state": "Zk3vQ8sLr1", "code": "a7d20c11" }

200 OK
{ "id": "ght_7Kq2mVx9RtB4nWc8LpZs3D", "kind": "gitlab", "name": "gitlab.acme.example",
  "url": "https://gitlab.acme.example", "repositoryAccessUrl": null,
  "connection": { "login": "ana", "connectedAt": "2026-12-29T10:01:12Z" } }

DELETE /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/connection

204 No Content
```

**Opening a repository:** the list, the one she picked, its branches, the head of one, and the files.

```
GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories?limit=50

200 OK
{ "items": [ { "id": "4812", "path": "shop/orders", "url": "https://gitlab.acme.example/shop/orders",
               "defaultBranch": "main", "canPush": null } ],
  "nextCursor": null }

GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories?path=shop%2Fno-such

200 OK
{ "items": [], "nextCursor": null }

GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812

200 OK
{ "id": "4812", "path": "shop/orders", "url": "https://gitlab.acme.example/shop/orders",
  "defaultBranch": "main", "canPush": true }

GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/branches

200 OK
{ "items": [ { "name": "main", "commit": "9c1e0f5b7a2d4c6e8f00112233445566778899aa" },
             { "name": "spike", "commit": "07aa51c2d3e4f5061728394a5b6c7d8e9f001122" } ],
  "nextCursor": null }

GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/branches?name=main

200 OK
{ "items": [ { "name": "main", "commit": "9c1e0f5b7a2d4c6e8f00112233445566778899aa" } ], "nextCursor": null }

GET /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits/9c1e0f5b7a2d4c6e8f00112233445566778899aa/snapshot

200 OK
content-type: application/x-tar
```

The one reached by SSH, whose other routes differ in nothing but the two ids:

```
GET /git/v1/hosts/ght_9Vc3rLm6KzS1gNx7DtYq4B/repositories/gtr_5Wn8pHj2XvC6bQk9RsTf3A

200 OK
{ "id": "gtr_5Wn8pHj2XvC6bQk9RsTf3A", "path": "shop/billing", "url": "ssh://git@git.acme.example/shop/billing.git",
  "defaultBranch": "main", "canPush": true }
```

**Committing:** to `main`, to a new branch, and the first commit of an empty repository.

```
POST /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits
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

POST /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4812/commits
content-type: application/json

{ "branch": "add-refunds", "createBranch": true,
  "baseCommit": "51d7a3e8c94b0f6215ad7788990011aabbccddee",
  "message": "Check the refund's amount",
  "changes": [ { "op": "put", "path": "bin/check.sh", "mode": "executable", "encoding": "utf8", "content": "#!/bin/sh\nexit 0\n" } ] }

201 Created
{ "commit": "e4b90d17f6a8325c0011223344556677889900ab", "branch": "add-refunds",
  "pullRequestUrl": "https://gitlab.acme.example/shop/orders/-/merge_requests/new?merge_request%5Bsource_branch%5D=add-refunds" }

POST /git/v1/hosts/ght_7Kq2mVx9RtB4nWc8LpZs3D/repositories/4977/commits
content-type: application/json

{ "branch": "main", "createBranch": false, "baseCommit": null, "message": "Start",
  "changes": [ { "op": "put", "path": "telo.yaml", "mode": "file", "encoding": "utf8", "content": "kind: Telo.Application\nmetadata: { name: billing, version: 1.0.0 }\n" } ] }

201 Created
{ "commit": "3fd2c1b0a99887766554433221100ffeeddccbba", "branch": "main", "pullRequestUrl": null }
```

**Refused**, each as `application/problem+json`. The first commit above, sent once each of these holds: Ben has pushed; `main` is protected; the host no longer has the base; `assets/intro.mp4` is among its changes; its `logo.png` is kept in Git LFS.

```
409 Conflict
{ "type": "about:blank", "title": "Conflict", "status": 409, "code": "branch_moved",
  "detail": "main has moved.", "head": "b2f86c0d1e3a5947ffeeddccbbaa009988776655" }

422 Unprocessable Content
{ "type": "about:blank", "title": "Unprocessable Content", "status": 422, "code": "push_rejected",
  "detail": "GitLab: You are not allowed to push code to protected branches on this project." }

404 Not Found
{ "type": "about:blank", "title": "Not Found", "status": 404, "code": "commit_not_found",
  "detail": "gitlab.acme.example no longer has the commit 9c1e0f5b7a2d." }

413 Content Too Large
{ "type": "about:blank", "title": "Content Too Large", "status": 413, "code": "commit_too_large",
  "detail": "assets/intro.mp4 is 41.0 MiB; a file may have 25 MiB." }

422 Unprocessable Content
{ "type": "about:blank", "title": "Unprocessable Content", "status": 422, "code": "validation_failed",
  "detail": "/body/changes/1/path: logo.png is kept in Git LFS, which this server does not write",
  "errors": [ { "pointer": "/body/changes/1/path", "code": "invalid", "message": "logo.png is kept in Git LFS, which this server does not write" } ] }
```

The commit to `add-refunds` where that branch is there with other content; the repository list with no connection, and with the host down; the snapshot of a repository over the limits; and the SSH repository before its key is pasted, and once its server has another host key:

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
{ "type": "about:blank", "title": "Bad Gateway", "status": 502, "code": "git_key_rejected",
  "detail": "git.acme.example does not accept the key of shop/billing. Its operator adds it there as a deploy key." }

502 Bad Gateway
{ "type": "about:blank", "title": "Bad Gateway", "status": 502, "code": "git_host_key_changed",
  "detail": "git.acme.example has another host key than before. Nothing was sent; its operator confirms the new one." }
```

### On the desktop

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
