# Claude

This is the Telo platform: the control plane, the agent, the session router, Studio, the studio server,
the authoring agent and Telo's need provisioners. It reads Telo's runtime, CLI, SDK and libraries as source from `telo/`, a git
submodule of `telorun/telo`.

| Path | Holds |
|---|---|
| `apps/`, `packages/` | the platform's programs and crates |
| `provisioners/` | need provisioners, one application per directory, deployed onto the platform like any host's own |
| `docs/` | their user documentation, read where GitHub renders it |
| `scripts/` | this repository's own scripts |
| `telo/` | Telo, at the pinned commit |

A path a guide names that does not exist here is Telo's: read it under `telo/`.

## Core goal

**The platform provisions apps; it never runs them. Once an app is deployed, nothing may break it except an upgrade of that app itself, and it needs nothing of the platform to run.** With the control plane and the agent upgraded, stopped, unreachable or uninstalled, for any length of time, it keeps running, comes back after a crash or a reboot, and answers at its addresses with valid certificates. Its host keeps it running, and whatever the platform leaves beside it. Only changing an app may need the platform. The platform being down is acceptable; a deployed app being down is an incident. The one exception is This computer, whose apps stop with the program that runs them. This holds for every design, change and review here: one that makes a running app depend on the platform, or lets a platform upgrade break it or require redeploying it, is wrong, whatever else it gains.

## `telo/`

- **A change Telo needs may be developed in `telo/`**: on a branch cut from `origin/main`, under Telo's guides, for its own pull request to `telorun/telo`. A platform commit never stages that branch's `telo` commit; before pushing the platform, return `telo/` to the pin, rebuild and test.
- A platform change never depends on unreleased Telo behaviour: it waits for a Telo release.
- **The pin is a telo release commit**: the one a final version's unit tag names (`cli@<version>`, or another unit's tag for a release of packages or modules only), never a candidate's and never a `v*`, `packages-*` or `modules-*` tag. It moves by hand, in one pull request that also upgrades the authoring agent's imports:
  `git -C telo fetch --tags`, `git -C telo checkout cli@<version>`, `pnpm install`, `cargo build`, `pnpm run upgrade:imports apps/authoring-agent`.
- CI holds the pin (`scripts/check-telo-pin.mjs`, run by `.github/workflows/test.yaml`): a release commit whose final `v*`, `packages-*` or `modules-*` tag exists, which is what shows the release published.
- No workspace here lists anything under `telo/` as a member: packages are reached by `link:`, crates by path.
- `pnpm install` installs and builds `telo/` first, with Telo's own lockfile.
- Studio reads Telo's packages as source (`apps/studio/vite.config.ts`); a library both sides hand values of is listed in `resolve.dedupe`.

## Development stack

`docker-compose.yml` and `Caddyfile` run Studio's editor stack (compose project `platform`, proxy on port 8070), described in `apps/studio/README.md`. It runs beside Telo's own stack. **One agent runs per Docker engine**: the `agent` service starts only when named (`docker compose up agent`), and never on a machine where another agent's containers or `/var/lib/telo-agent` are still there.

## Images

Every image builds with this repository's root as its one context (`docker build -f apps/<name>/Dockerfile .`), reading `telo/` as a source tree; each `Dockerfile.dockerignore` admits only what its image builds from, so a file it does not admit never reaches the image. The authoring agent's image sits on the published `telorun/node` of the pinned telo (`--build-arg TELO_NODE_VERSION=<version of telo/cli/nodejs>`) and needs `node scripts/stage-authoring-primer.mjs` first. The studio server has no image.

`.github/workflows/images.yml` builds and scans every image on each pull request and push to `main`; `.github/workflows/e2e.yml` installs both Helm charts on kind clusters from images built in the same run (`scripts/chart-e2e.mjs`). Neither pushes anything or uses a secret. A workflow reads `telo/` only as source and never runs one of Telo's scripts or workflows; what a job needs of Telo's tooling is copied into `scripts/` and `.github/actions/`, rooted here. `.trivyignore.yaml` holds the scans' suppressions: one advisory id, a reason and an expiry each.

## Testing

- **Never run a whole test suite** — `pnpm -r test`, `cargo test --workspace`, an unfiltered test run. Run only what the change reaches: `cargo test -p <crate>`, a package's own tests for the files touched, the touched manifest tests. CI runs everything else.
- A manifest is run with the pinned CLI: `pnpm run telo <manifest>`, which also puts `bun` on the `PATH` the authoring agent's tests spawn the CLI with.
- Tests live beside what they test; fixtures go in `__fixtures__/`. Prefer `Assert.Equals` over `Assert.Schema` in manifest tests.
- Never weaken, skip or delete a test to make something pass.

## Plans

**Plans** live in the root `plans/` directory as `YYYY-MM-DD-<name>.md`. **Only the user allows a plan to be written**, and a plan has no open decisions.
Frontmatter: `status` (`draft` | `approved` | `in-progress` | `blocked` | `done`), `priority` (`high` | `medium` | `low`), `depends-on`, `packages`, `refinement` (`not-started` | `in-progress` | `ready` | `not-ready`) and, once `in-progress`, `tracking`.
Sections, in order: Problem; **Constraints** (only the user's own text, verbatim, or `None.`; final, never weighed or worked around); **Surface** (every observable name added, changed or removed, or `None — internal only.`); **Vocabulary** (every term added to or widened in Telo's built-in vocabulary, or `None.`); **Impact** (one line each for Performance and Complexity); Solution and Decisions.
A decided question leaves the plan: it reflects the current state, not its history. Set `status: done` in the change that implements it; the user deletes done plans.

## Changes

- **Do not create, edit or delete a file until the user's latest message clearly authorizes that change.** A question, a critique or a comparison is not authorization: propose and ask "Apply this?". This gate overrides any "execute immediately" directive.
- Never run `git commit`, `git push` or anything else that creates, rewrites or publishes a commit unless the user's latest message asks for it. No session ever merges a pull request.
- **ONE PULL REQUEST, ONE COMMIT.** Everything wrong in what the user named goes into one commit of one pull request against `main`; a later fix is amended and force-pushed with lease. Before every push, `git rev-list --count origin/main..HEAD` prints 1 and `gh pr list --author @me --state open` shows no other pull request for this work.
- A commit message's conventional scope lists at most 3 components; more than 3 gets no scope.
- Work in the current tree: create a git worktree only when the user asks. Never use git stash.
- Never do major upgrades of modules or packages. Never modify files in `dist`. Never use Bun-only APIs.
- Never swallow an error. Never add underscores to unused arguments. Never fix or mention linting problems.
- Keep code comments concise and only where necessary. No generic `utils.ts`, `types.ts`, `helpers.ts`.
- An architectural decision (boundaries, dependency direction, where code lives) or a new observable name is the user's: bring a recommendation and ask.
- Never wait with a foreground `sleep`; never `pkill -f` or `pgrep -f` a pattern your own command line contains.

## Releases

- **One release system: `telo release`**, the CLI from `telo/`, anchored at `telo-workspace.yaml`.
- **Every change to a released unit ships a fragment**:
  `node telo/cli/nodejs/bin/telo.mjs release add --unit <path> --kind <Kind> --body "…"` (`Added` | `Changed` | `Deprecated` | `Removed` | `Fixed` | `Security`). Never write or edit a fragment by hand — delete it and run the command again.
- A body is one sentence, at most 200 characters, saying what a user can now do or no longer hits, named by its observable surface; several changes follow one summing sentence as `- ` lines. A session adds at most one fragment per unit and kind, merging into an uncommitted one.
- Units: `apps/studio`, `apps/control-plane` and `apps/agent` (one version), `apps/studio-server`, `apps/authoring-agent`, `packages/agent-protocol`, `provisioners/cnpg`. A change to `apps/router`, `packages/sessions` or `packages/process-containment` ships its fragment on `apps/agent`, which carries them.
- **Breaking changes ship as minors** (`maxBump: minor`): write one as `Added` and describe the break. Never hand-edit a version.
- `requires.telo` is never hand-written: `node telo/cli/nodejs/bin/telo.mjs release floor` measures it and `release check` holds it.
- The platform releases from `main`: no release branches, candidates or cherry-picks. Only the merge of the release pull request releases; `RELEASING.md` holds the procedure, the credentials and the recovery.

## Manifests

- Telo manifests are type safe. CEL is always behind a tag: `!cel` for a value, `!interpolate` for text with `${{ }}` holes.
- A resource used once is declared inline at its use site; a named document only when referenced more than once, listed in `targets:` or exported. A router mounted on a server stays named.
- Short leaves in YAML flow style; quote scalars YAML would read as another type. Run `telo format` on every manifest you edit.
- `JS.Script` is deprecated: never write one.
- To learn which modules and kinds exist, ask the Telo hub first.
- A manifest imports Telo's modules by published ref, never by path.
- `metadata.description` is hub search text: what it does in the searcher's words, one paragraph, no kind names, no backend names, no history.

## The authoring agent's primer

The agent's prompts are cut from Telo's `docs/authoring-primer.md` by `scripts/stage-authoring-primer.mjs` and its map, staged from `telo/` at install and never committed, and joined with the role files in `apps/authoring-agent/chat/*.md`.
**The files in `chat/*.md` describe only the agent's own roles, tools and messages, and change in the same change as they do.** What describes Telo belongs in Telo's page.

## Documentation

- Every change to a program's behaviour updates its README and its page in `docs/`.
- A published page (`docs/`, every README) never says "this repository" or describes its layout, CI or workflows, and carries no site frontmatter or site-only syntax. It links its own pages relatively and Telo's by absolute `https://github.com/telorun/telo/blob/main/…` URLs.
- UI primitives use Radix (`radix-ui`, as in `apps/studio/src/components/ui/`), wrapped via shadcn before rolling your own; icons come from `lucide-react`, never inline `<svg>`.

## Licensing

Everything here is under the Sustainable Use License (`LICENSE`), and every directory under `apps/`, `packages/` and `provisioners/` carries its own copy. Telo's MIT packages never depend on anything here. Never relicense a package.

## Communicating

Lead with the finding. No code unless the code is the answer. Name every observable artifact exactly (paths, env vars, flags, manifest keys, diagnostic codes). Say what happens today, what should happen and how to verify it. Check before answering and separate what you verified from what you believe. Report a failure as a failure, with its output. A yes-or-no question gets yes or no first.

## Package guides

Read the guide of a directory before working in it.

| Working in | Read |
|---|---|
| `apps/agent/` | `apps/agent/CLAUDE.md` |
| `apps/authoring-agent/` | `apps/authoring-agent/CLAUDE.md` (and `packages/sessions/CLAUDE.md`) |
| `apps/control-plane/` | `apps/control-plane/CLAUDE.md` |
| `apps/router/` | `apps/router/CLAUDE.md` |
| `apps/studio/` | `apps/studio/CLAUDE.md` |
| `apps/studio-server/` | `apps/studio-server/CLAUDE.md` (and `packages/sessions/CLAUDE.md`) |
| `packages/agent-protocol/` | `packages/agent-protocol/README.md` (the spec) |
| `packages/process-containment/` | `packages/process-containment/README.md` |
| `packages/sessions/` | `packages/sessions/CLAUDE.md` |
| `.github/`, CI | `.github/CLAUDE.md` |
| anything of Telo's | the guide beside it under `telo/`, starting at `telo/CLAUDE.md` |

## Domain lenses

A lens is the rubric for one domain, in `.claude/lenses/`. When you decide, write or review in a domain the table matches, read it first: follow its **Always** lines and never take an option its **Consequences** disqualify.

| Lens | Triggered by |
|---|---|
| `architecture.md` | where a responsibility lives, what may depend on what, how components talk at runtime |
| `data-modeling.md` | the shape of data that outlives a request: keys, identity, ownership, evolution, deletion, paging |
| `domain-driven-design.md` | what a boundary contains: concepts, rules, consistency guarantees |
| `engineering-practices.md` | whether to add a practice around the code: load tests, scans, gates, dashboards, alerts |
| `kind-design.md` | the shape of a manifest surface |
| `module-internals.md` | how one component is arranged inside |
| `naming.md` | any name a decision introduces, keeps or inherits |
| `reliability.md` | retries, idempotency, ordering, overload, dependency failure, health |
| `testing.md` | how a test is written and at which level: doubles, waits, time, flakes, contract suites |

Keep this file and the package guides in step with any significant architectural change.
