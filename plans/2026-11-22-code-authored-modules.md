---
status: draft
priority: medium
depends-on: []
packages: [apps/studio, apps/control-plane, apps/studio-server, apps/agent]
refinement: not-started
---

# Code-authored modules

## Problem

Every Telo module today is a `telo.yaml`. An author who wants to use Telo as a programming framework — declare kinds, resources and exports from ordinary code, handle inputs in code, and use YAML only where they choose — has no way to do it. The kernel's in-memory manifest source accepts document objects, but only for embedders: it serializes them back to YAML (losing `!cel` / `!ref` tags), every diagnostic then points at generated text nobody wrote, nothing can import such a module by path, and nothing publishes it.

What a working solution must not lose is what YAML gives today: `telo check` judges the module statically, the hub indexes it, an import pin hashes its `telo.yaml`, Studio can show it, and both kernels can load it.

## Constraints

- I need the whole module from gound up to be written in nodejs, so no manifest for that module.
- all languages that we support: node and rust, but Telo must still be open for other languages so no blockers here
- ts files should be handled normally via vscode via typescript extension not telo, studio should show code modules readonly

## Surface

**Added**

- `GET /v1/sessions/:id/workspace/synthesis?path=` — `200 { path, text, locations, inputs }` or `200 { path, refusal }`; `404 module_not_found` (new error code)
- `features.synthesis` — runner capability advertising the route

**Changed**

None.

**Removed**

None.

## Vocabulary

None.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-11-22-code-authored-modules.md` in telorun/telo), pinned in `telo/`.

**Where findings appear.** Studio shows a code module read-only, recognised by the read's `program` member.

**Editor and Studio reads.** Studio's desktop build runs its bundled telo's `telo synth --format json`; its browser build calls the runner's `GET /v1/sessions/:id/workspace/synthesis` when the session's runner advertises `features.synthesis` (the runner runs `telo synth` inside the session's workload) and otherwise shows the module unavailable with `MODULE_PROGRAM_UNSUPPORTED`. Runner images carry the toolchain of every runner they advertise. The route and the capability are specified in telo's `packages/runner-protocol`.

**Applications too.** Runners learn an application's `ports:` from the synthesized documents.

## Decisions

- **Browser Studio reads through a runner route, not `workspace/file`** — the cache is outside the workspace, and a flag switching one route between two answer shapes is two routes in one.

**Verify**

- Studio shows `quotes/` (the Node code library of the telo half's complete example) read-only, in the desktop build and in the browser build over a runner advertising `features.synthesis`.
