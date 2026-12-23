---
status: draft
priority: high
depends-on: []
packages: [apps/studio, apps/agent, apps/studio-server]
refinement: not-started
---

# Template expansion — configurations in Studio and the runners

## Problem

Before: a template body declares a fixed list of literal entries, and every
entry is created when the instance initializes. A manifest likewise creates
every resource it declares and requires every input that has no `default:`.
None of these can be expressed:

- **Presence and choice decided by configuration.** A kind with `port` and
  `adminPort` cannot run one server with two mounts when they are equal and two
  servers when they differ; a field cannot be present only when an input is.
- **One application, several backends, chosen by the environment.** An app
  cannot start on SQLite or PostgreSQL, or on OpenAI or Anthropic, depending on
  what its environment supplies: declaring both connections creates both, and
  declaring both API keys requires both.

**The governing requirement:** `telo check` checks every path, the analyzer
knows the topology of every way the application can start, and no manifest
defect surfaces after boot. Every rule below follows from it: whatever cannot
be enumerated before boot is refused.

## Constraints

None.

## Surface

None — internal only.

## Vocabulary

None.

## Impact

- **Performance:** None.
- **Complexity:** A configuration picker in Studio's module graph, and Studio's
  and the runners' input requests reading `requiredWhen`.

## Solution

**Waits on:** a telo release carrying the telo half of this plan
(`plans/2026-10-15-template-expansion.md` in telorun/telo), pinned in `telo/`.
That half adds the `!for-each`, `!if` and `!switch` tags, the `...` splice, the
indexed `!ref` form, configurations, the per-configuration `requiredWhen` in
`telo module manifest --json`, and the module graph's view model over choices,
repeats and families.

### Inputs required per configuration

- `telo module manifest --json` gives each `application` input a
  `requiredWhen` list of assignments keyed by path
  (`[{ "secrets.openaiApiKey": "absent" }]`), absent when the input is
  unconditional. Runners and studio read it to ask for what the chosen
  configuration needs.
- **Ports under a runner.** Runners expose and assign every declared `ports:`
  entry in every configuration, and `Kernel.PortsResolved` lists every port. A
  port's per-configuration requiredness governs only `telo run`'s own input
  validation: a port no configuration of this start reads is not demanded.
  `requiredWhen` is still reported for ports; runners do not use it to choose
  which ports to assign.

### Editor

- Studio's module graph gets a configuration picker — for a library module
  including its `resources.<input>` presence dimensions — defaulting to each
  dimension's `default:` (a presence dimension to `absent`) and otherwise the
  first value of its domain, and draws the selected configuration.
- Studio's reference picker reads the parsed reference form, as every consumer
  of the three `!ref` forms does (`<name>`, `<Alias>.<name>`, and `<family>`
  followed by one or more `[<binding>.key]` / `[<binding>.index]`).
- Studio's YAML round-trip preserves all three tags, their mappings and `...`
  keys where written, writing a declaration-position tag's `metadata` first.

## Verify

- A runner session assigns every declared port in every configuration,
  including an admin port whose server is not chosen.
- A splice round-trips unchanged through studio's save.
- The module graph shows one `db` box in every configuration, whose row
  identity survives switching the picker and adding a case.
