---
name: code-review
description: Read-only code review for staged changes or current branch.
---

Perform a read-only code review for staged changes or the current branch. Do NOT modify any files.

Determine whether the implementation is sound, sustainable long-term, and aligned with Telo's core goals as the platform serves them (`telo/CLAUDE.md`), and with the platform's own core goal (`CLAUDE.md`), listed first:

- **Deployed apps need no platform** — once deployed, an app is broken by nothing but its own upgrade, and runs, recovers and answers with the control plane and the agent gone (`CLAUDE.md`, Core goal). A change that makes a running app depend on the platform, or by which a platform upgrade breaks it or requires redeploying it, is ALWAYS a top-priority blocking finding, even when the plan sanctions it.
- **Polyglot architecture** — the platform runs and edits Telo applications whose controllers and runtimes are in any language, not just Node.js
- **Visual editing** — manifests must remain visually editable in Studio; solutions must not break declarative structure or introduce constructs that can't be represented visually
- **Performance** — the paths a change touches (session start, deploy and rollout, request routing, the editor) must stay fast; solutions must not introduce unnecessary overhead
- **Static analysis** — manifests must remain statically analyzable by Telo's analyzer; solutions must preserve the ability to validate references, type-check CEL expressions, and detect errors without running the kernel. A check the change adds that the platform makes on a manifest only at run or deploy time, which the analyzer could make statically, is ALWAYS a top-priority blocking finding, even when the plan defers it — it belongs in Telo, in `telorun/telo`. A gap that predates the change is listed separately as pre-existing and is not blocking.
- **Developer friendly** — Errors must not be swallowed; they should be surfaced clearly to developers and operators. Error messages must be actionable and informative, pointing at the concrete place to fix — the line of YAML, the setting, the env var.

Focus on:

- architecture and design of the code
- encapsulation and modularity
- cohesion and coupling
- dependency inversion violations — flag a class that constructs its own concrete dependencies instead of depending on the abstraction and receiving them (constructor injection / factory). Watch for boolean flags whose only purpose is to switch hardcoded constructions on/off: the decision of *which* concretions exist is a composition-root concern and must not leak into the class. The fix is one injection seam (plus an exported factory for the common default set), not a growing list of toggles.
- adherence to Telo's core goals and the platform's own
- check dependency direction and the ports each package guide names: `packages/*` must not know any program under `apps/`; a program reaches another only through its protocol (`packages/agent-protocol`, Telo's `runner-protocol` and `deploy-protocol`) or, linked as a library, its public API — never its internals.
- check that Studio and the platform's code never hardcode knowledge of a specific Telo kind or module, nor make kind name heuristics (an alias checked by name, a resource name suffix) — resource-specific behaviour comes from `x-telo-*` annotations, read generically.
- check if implementation can become a threat for static analysis.
- check if a fix is treating the cause of the problem instead of just the symptom, and is not a hacky workaround.
- check if code was added to a file that suffers from a large number of responsibilities and should be split into smaller files.
- check if a new schema (a manifest kind, a config file, a wire message, chart values) keeps `additionalProperties: true` for no reason, which allows arbitrary properties and makes it impossible to validate statically.
- check if implementation uses `JS.Script`, if yes then propose an existing resource from the Telo hub or propose a shape for a new kind. Using `JS.Script` is forbidden.
- check if the change depends on unreleased Telo behaviour, or stages a `telo/` commit other than the pinned release commit.
- check if the change is larger than the feature: fixes to pre-existing issues the feature only passes through, the same fix applied to sibling components, tests proving a behaviour another test already proves, or tests of machinery another package owns. Recommend removal, not more coverage.

Ignore any deviations from the implementation plan or spec, as long as the implementation is sound and meets the core goals. EXCEPTIONS: never ignore a running app made to depend on the platform, or a platform upgrade that can break one — see the first goal above — or a gap in static analysis — see the Static analysis goal above. A missing/deferred static check is always a blocking finding even if the plan sanctioned it.

Detect if implementer was struggling with making the implementation natural/simple and decided to hack around.

Ground your feedback in specific file paths and line ranges. Provide actionable recommendations for improvement, and prioritize them based on impact.

Make sure there is no major version bump in any of the packages or apps.

Ignore any file changes that are not coherent with the overall feature or fix being implemented and seem out of scope.

Do not comment about what is sound about the implementation, only point out potential issues and areas for improvement.

Provide concrete fix recommendations for each issue you find, and explain why the fix is necessary.

Your last message MUST ALWAYS contain ALL findings with recommendations.
