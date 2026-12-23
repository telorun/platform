---
status: draft
priority: high
depends-on: []
packages: [apps/studio, apps/authoring-agent]
refinement: not-started
---

# Module purpose: Studio and the authoring agent

## Problem

The Telo hub cannot tell a user or an AI agent what a published application is for. Its `entry` filter says what a hit is — a kind to declare, an instance to reference, an application to run — and `metadata.categories` are domain labels (`AI`, `Storage`). An example, a starter, a ready-made product and a product's helper app are all applications, so `entry: [application]` returns them together and nothing narrows the search to one of them.

- Someone looking for a ready-made solution to deploy gets every runnable app: teaching examples, starter apps and the seeders and companions of other products.
- Someone, or Studio's gallery, looking for starters or examples cannot ask the hub for them; they are curated only in this repository's `starters.json` and `examples.json`.
- The kinds of starter libraries appear in kind search, though nobody imports a starter.

## Constraints

None.

## Surface

**Added**

None.

**Changed**

- Studio's "Start from a starter" — the copied root document has no `metadata.purpose`.

**Removed**

None.

## Vocabulary

None.

## Impact

**Performance:** None.
**Complexity:** None.

## Solution

**Waits on:** a telo release carrying the telo half of this plan (`plans/2026-12-14-module-purpose.md` in telorun/telo), pinned in `telo/`. That half adds `metadata.purpose` (`solution`, `example`, `starter`, or any other string) and the hub's `purpose` filter, under which examples and starters are opt-in.

### Studio and the authoring agent

Studio's "Start from a starter" and its other copy paths remove `metadata.purpose` from the copied root document, because the copy is the user's own module. The authoring agent's primer looks up patterns with `purpose: [example]` and starters with `purpose: [starter]`, and declares a purpose only on a module the user publishes as a solution, example or starter.

### Documentation and release

- `apps/authoring-agent/chat/primer.md`, as above.
- A fragment via `telo release add` for every released unit touched.

### Verify

- A starter copied through Studio has no `metadata.purpose`.

## Decisions

- **Copies drop the key**, because a copied starter is the user's own module, not a starter.
