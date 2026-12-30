# Telo Studio

Desktop manifest editor for [Telo](https://github.com/telorun/telo). Opens a
workspace directory, parses its YAML manifests, checks them against the telo
version each module is edited against, and provides Graph, Outline, Run, and
Source views for editing resources.

Built as a React + Vite SPA wrapped in a [Tauri](https://tauri.app) shell.

## Installing it

```sh
curl -fsSL https://telo.sh/studio.sh | sh        # macOS, Linux
```

```powershell
irm https://telo.sh/studio.ps1 | iex              # Windows
```

The script downloads the desktop build of its release for this machine, holds it to the release's
`checksums.txt`, installs it for the current user and opens it. Run again, it downloads only a newer
release, then opens Studio; a running Studio is never replaced (`Telo Studio 0.51.0 is running; quit
it and run this again to install 0.52.0. Nothing was installed.`). It takes no arguments. It installs:

- **macOS** (arm64, amd64): `telo-studio.app` in `/Applications`, or in `~/Applications` when that is
  not writable.
- **Linux** (amd64, glibc): the unpacked AppImage in `$XDG_DATA_HOME/telo-studio` (else
  `~/.local/share/telo-studio`), so it needs no FUSE, and `applications/telo-studio.desktop` beside
  it. What Studio prints is in `output.log` there.
- **Windows** (amd64): the `-setup.exe`, run silently for the current user.

Any other machine, and a Linux with no graphical session, is refused with the command of
[`telo-studio-server`](../studio-server/README.md), which serves Studio to a browser.

## Running applications

Each workspace runs on a control plane of its own, chosen under **Run on** in
the workspace menu, with **Agent** beside it and **Edit only** for a workspace
that runs nothing. The desktop build ships a `telo-studio-server` beside itself
and runs workspaces on **This computer** by default, so a run needs nothing
installed and no Docker; its other choices are the control planes listed in
`control-planes.json` in its local data directory (a first launch lists
`cp.telo.run`), each shown by its name, added with **Add server…** and signed
in to through the system browser, each refresh token kept in the OS credential
store under `com.telo.studio`. The browser build runs workspaces on the control
plane that served it, or on the `controlPlaneUrl` of its `/config.json` (under
`vite dev`, `VITE_TELO_CONTROL_PLANE_URL`), and signs in to it with **Sign In**
in the top bar. Every session belongs to the account signed in there.

## Editing against a telo version

Every diagnostic studio shows — in the source view, on form fields, on graph
nodes and in the outline — and the source view's completion, hover,
go-to-definition, rename, quick fixes and import-upgrade lenses come from the
engine of one telo version: the `@telorun/language-server` published with that
telo, running in a Web Worker. What studio reports is what that version's
`telo check` reports.

The top bar shows which version the active module is edited against —
**Telo 0.102.0**, with **(pinned)** when the workspace pins it and **(unreleased
build)** when studio was built before that release (a deployment of the main
branch ships such an engine) — and hovering it says what chose it. Beside it, the workspace's telo version setting:

- **Auto** (the default) chooses per module from the `requires: telo:` ranges of
  the module and its imports, exactly as the VS Code extension does (see
  [Editing against a telo version](https://github.com/telorun/telo/blob/main/docs/guides/editor-telo-version.md)).
- **An exact version** pins every module of the workspace to it.

The list shows every available version newest first, marked as bundled, cached
or not, and accepted or refused by the active module's ranges. Studio ships one
engine; other versions are downloaded from the npm registry
(`registry.npmjs.org`), verified against their published `sha512` integrity and
kept in the browser's Cache Storage (`telo-engines`). When the chosen version
cannot run — offline and not cached, a pin studio does not offer, an engine that
failed verification, crashed or never started — or no available version satisfies the module's ranges,
the top bar says so with **Select version** and **Retry**; no other version is
used instead.

The setting is per workspace, and **Run** asks the workspace's control plane for
the same version the module is edited against.

## Architecture files

A module's `architecture.yaml` (what it is) and `architecture.desired.yaml` (what
it is to become) open from the file explorer in a tab with two views:

- **Architecture**, the default: the module's parts and what they use and react
  to, other modules and outside systems, and for each part its rules with their
  examples, what it deals with, what can be done and asked, what it stores, its
  screens, kinds and imports. Selecting a rule highlights what it applies to. A
  module of one part opens inside it, and another module's box opens that module.
- **Source**: the YAML. Both views show the same text, unsaved edits included. A
  save that is refused keeps the text and shows why; the next edit, **Approve** or
  **Discard** writes it again, unless the file was changed meanwhile: then it says
  so and writes nothing. That holds for an edit not yet saved too. Copy your edit
  and open the file again, or type on to save your text over the change.

A target shows what it adds, changes, renames and removes against the
`architecture.yaml` beside it, which in turn links to the target. **Missing**
marks a name that leads nowhere and a file that does not exist, **Not tested** a
rule with no test file, and **Not met** a rule the module does not keep now, with
why. In a target, a missing file or test is marked only for what the built module
holds too. Studio does not check
the format; it says where a file does not parse. Neither file is a Telo manifest.
The format is described in the
[authoring agent](../authoring-agent/README.md#the-architecture-of-a-module)'s guide.

The sidebar's **Architecture** section lists every application and shared library,
and a **Workspace map** where there is more than one. With an agent that keeps
architecture files, a proposal is a card in the chat and a target's tab holds
**Approve**, **Request changes** and **Discard**. What a user does with them is in
[Telo Studio](../../docs/studio.md#architecture-and-proposals).

A specialist the agent delegates to shows in the chat as one card: its name, its
task, how long it has been working and its answer. Where an empty workspace shows
the turn as it builds, a working specialist is named there with its task, and the
files specialists wrote are listed once the turn has ended.

## Development

Run the Vite dev server on its own (browser-only, no native shell):

```bash
pnpm dev
```

Run the full Tauri desktop shell against the dev server:

```bash
pnpm tauri dev
```

A desktop build carries a `telo-studio-server` sidecar, staged by `pnpm stage:runner` (pass
`--triple` to stage for another target, `--from <executable>` to stage a server built
elsewhere). The dev and build hooks run it when nothing is staged yet; it builds the server
with `cargo`, which embeds only what the `TELO_STUDIO_SERVER_*` variables name
(`apps/studio-server/README.md`, *Building it*), and a build that embeds none refuses to start
(`bundle_missing`). `pnpm stage:runner` stages it again after server changes — the hook reports
what is staged rather than deciding it is current. A shell started with no sidecar beside it
(`cargo run`) has no local control plane: a workspace on This computer fails to start, saying
so, until one is staged.

### Signing in to Telo Cloud in the web dev build

The web build reaches Telo Cloud through `/api` on its own origin, and its
session cookie belongs to that origin, so the page and `/api` must be served
together. The dev server alone has no `/api` and Studio hides every Cloud
control there. The Telo Cloud repository's local stack provides the origin:
with both compose stacks up — the platform's
(`PROXY_PORT=8060 docker compose up proxy studio`, the port the Cloud stack takes
the dev server from) and the Cloud one — open **`https://studio.telo.localhost:9050`** rather than port
8060. Its `/api` is the local Cloud API and everything else is the
platform's dev server, so "Sign in" goes to the local identity provider and
comes back signed in. Trusting that stack's certificate authority is described
in the Cloud repository's accounts runbook.

### Importing the checkout's modules in the web dev build

The dev server lets a browser workspace read the Telo checkout in `telo/`,
read-only. Import a standard library module by its absolute path in the
checkout — `/platform/telo/modules/console` with the compose stack, which mounts
the platform's checkout at `/platform` — and the canvas and diagnostics follow every edit saved to
that module. With a hub that indexes that checkout as Studio's **Hub** setting
(Telo's development stack runs one at `http://telo.localhost:8060`), **Add import** adds a hub hit for such a module
(`./modules/console`) by that path. Release builds read no checkout, and an app
importing one of its modules does not run in a session.

### The editor stack: a control plane and an agent of your own

`docker compose up proxy studio control-plane studio-origin agent runtime` builds a control plane and the
agent of this machine from this checkout (long the first time: it builds Rust, and
the control plane builds Studio too) and runs them behind the dev proxy. Linux with
Docker 26+, cgroup v2 and nf_tables; the agent runs on the host network, and its
state is the host path `/var/lib/telo-agent`. The Docker socket is mounted into
`agent` alone. Sessions run the telo in `telo/` (`X+unreleased`): the `runtime` service
builds its runtime image and pushes it to the stack's `registry`, and the control plane is built
with `unreleased-runtime` to run it. After `telo/` moves, `docker compose up runtime`.
The registry is published at `127.0.0.1:5070`.

| Address | What answers |
| --- | --- |
| `http://studio.telo.localhost:8070` | the studio dev server, told its control plane by a `/config.json` the proxy answers; its origin is admitted to sign in by the `studio-origin` service |
| `http://cp.telo.localhost:8070` | the control plane, which also serves its own built Studio at `/` |
| `http://<label>.apps.telo.localhost:8070` | an editor session or application, led by the agent's listener at `10.214.0.1:8071` |

The proxy is published at port 8070, or at `PROXY_PORT`. `10.214.0.0/24` is the
stack's network, fixed so that the agent's listener and the one address it trusts,
the proxy, are known. The control plane makes
the machine's target `local` with the base domain `apps.telo.localhost` at its first
start (`TELO_CONTROL_PLANE_LOCAL_TARGET`). It takes no session until you give it
room, once per state volume:

```bash
docker compose exec control-plane /telo-control-plane sign-in      # prints a tsc_… code
pnpm run telo auth login tsc_…
pnpm run telo deploy targets update local --max-sessions 4 --control-plane http://cp.telo.localhost:8070
```

The state is the volume `platform_control-plane-state`; `docker compose down --volumes`
forgets it. To remove what the agent started on the machine:
`docker exec telo-agent /telo-agent teardown --yes --purge`.

## Building

```bash
pnpm build          # Vite build → dist/
pnpm stage:runner   # Stage the telo-studio-server sidecar for this machine
pnpm tauri build    # Native desktop bundle
```

## Testing

```bash
pnpm test           # Vitest, one-shot
pnpm test:watch     # Vitest, watch mode
```

## Layout

- `src/` — React app (editor UI, workspace model, analysis adapter, run adapters)
- `src-tauri/` — Tauri Rust host (native shell, the local server sidecar, control plane sign-ins)
- `index.html` — Vite entry
- `vite.config.ts` — Vite configuration
