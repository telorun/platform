---
status: draft
priority: high
depends-on: []
packages: [apps/authoring-agent, apps/studio, scripts, docs]
refinement: ready
---

# The authoring agent delegates to specialists and keeps the architecture of apps and shared libraries

## Problem

One agent does everything: it talks to the user, chooses modules, designs, writes backend and screens, tests and judges its own work, on one system prompt.

- **The prompt is 527 KB**, about 130,000 tokens by estimate: 478 KB of Telo's authoring primer and 48 KB of the agent's own. A build that only touches a page carries the rules for queues, crawling and metrics.
- **It is never cached.** Anthropic's API caches only up to a content part marked `cacheBreakpoint`, and the agent marks none, so each of a turn's up to 40 model calls pays for the whole prompt.
- **It likely leaves no room for the conversation.** History is summarized once a turn's last call reached `MAX_CONTEXT_TOKENS`, 120,000 by default. If the estimate holds, the prompt alone is past it and the earlier turns are summarized on every turn.
- **Nobody else looks at the result.** The primer forbids placeholders, sources fetched and never read, and missing tests; the model that wrote them is the only one that checks.
- **The user never approves a design.** They see at most six bullets before files are written, and nothing records which business rules were agreed.

Only discovery is separate today: `find_kinds` runs a second agent with a short prompt of its own.

## Constraints

None.

## Surface

**Added**

Agent, tools:

- The types `architect`, `kind_builder`, `backend_builder`, `frontend_builder` and `reviewer` of `run_subagent`, the `ai` module's own tool, which the agent did not offer before.
- `read_user_messages`: what the user wrote and attached in this conversation, word for word, the newest first.
- `read_primer_topic`: one topic of Telo's authoring primer that is not in the caller's prompt.

Agent, HTTP:

- `architecture` in the `features` of `GET /capabilities`: the agent keeps architecture files, holds a build to the approving line and refreshes them.

Files, beside the `telo.yaml` of an application or of a shared library (a **module** below):

- `architecture.yaml`: what the module is.
- `architecture.desired.yaml`: the target, from its proposal until it is built.
- Their members at the top: `formatVersion`, `type`, `name`, `description`, `actors`, `externalSystems`, `applications`, `contexts`.
- Of a context: `description`, `manifest`, `imports`, `aggregates`, `entities`, `valueObjects`, `commands`, `queries`, `events`, `stores`, `screens`, `kinds`, `rules`.
- Of an item: `description`, `fields`, `avoid`, `states`, `entities`, `actors`, `reactsTo`, `schedule`, `changes` with `from` and `to`, `publishes`, `uses`, `kind`, `keeps`, `extends`, `codeReason`, `renamedFrom`.
- Of a rule: `statement`, `appliesTo`, `otherwise`, `examples`, `tests`, `notMet`, `renamedFrom`.
- `tests/<context>-<rule>.yaml` in kebab-case, with a step named after each example: where a rule's test is looked for.

A message a client sends as an ordinary user message, exact and alone:

- `Approve architecture <first 12 hex digits of the target file's SHA-256>`, with one more hash for each further target, separated by spaces.

Codes a file tool's refusal leads with:

- `ERR_ARCHITECTURE_NOT_APPROVED`: the module's target, as the file holds it now, is not approved in this conversation.
- `ERR_ARCHITECTURE_RULE_LOST`: the change would drop or reword a rule that `architecture.yaml` held when the turn started.

Studio:

- Sidebar section **Architecture**.
- Tab **Workspace map**, in a workspace of more than one module.
- View **Architecture**, beside **Source**, on the tab of an architecture file.
- Buttons **Approve**, **Request changes**, **Discard** and **Refresh**.
- States "Waiting for approval", "Not built yet", "Replaced", "Not met", "Not tested", "Missing" and "Not described".

**Changed**

- The main agent delegates building instead of doing it. It still holds the writing tools, since a subagent can only have its caller's (see **Until Telo's specialists**).
- A write of an architecture file, and `telo_check` on one, answers with that file's problems, as both do with `telo check` for a manifest. For a target without a problem the answer ends with its approving line.
- A command the agent starts no longer inherits `AGENT_TOKEN`.
- `move_file` may replace its destination in one case: a target moved onto the `architecture.yaml` beside it.
- A turn's `tokens`, settled amount, `runs` and checks include its specialists'. A turn that did not complete lacks the model calls of its specialists.
- `prompt.id` in `GET /capabilities` covers every role's prompt.
- `architecture.yaml` and `architecture.desired.yaml` are reserved names in a module's directory: a feature library cannot take them.

**Removed**

- The `LIBRARY INDEX:` message sent to the model with every turn, and the `hubPublisher` setting of the chat library that filled it. `find_kinds` answers what it was for.

## Vocabulary

None.

## Impact

- **Performance:** A proposal is one subagent run, and a build adds one to three builders and a review, each on a much smaller, cached prompt. No turn reads the hub's library list any more. A small edit is one subagent run where it was none, and every write of a file looks for a target beside it and hashes it.
- **Complexity:** High. The agent gains five roles with their prompts, a primer cut by a map, a gate in its file tools, a file format with one checker, and a table of what tools did. Studio gains a section, a view that draws and compares the format, and a map of the workspace.

## Solution

### The team

| Role | Does | Tools it is given | Prompt |
|---|---|---|---|
| Main | talks to the user, asks, delegates, reports | all, and told to use only the reading ones, the move that ends a build and the deletion of a target the user discards in words | its own, short |
| Scout | `find_kinds`, unchanged | unchanged | unchanged |
| Architect | proposes the target; describes a built module | reading, discovery, writing | its own, plus the primer's layout and testing rules |
| Kind builder | custom resource kinds, elements of screens included, with their tests and descriptions | reading, discovery, writing, checks and runs | its own, plus the primer's core and what it says of defining kinds |
| Backend builder | feature libraries, shared shapes, storage, API, tests, the server's wiring, probes | reading, discovery, writing, checks and runs | its own, plus the primer's core |
| Frontend builder | pages, forms, listings, navigation, mounting the UI | reading, discovery, writing, checks and runs | its own, plus the primer's core and screens |
| Reviewer | judges what was built against what was approved | reading, discovery, checks and runs | its own, plus what "done" means |

**Main decides which specialist does what, and does no building itself.** That is a rule of its prompt. A general subagent cannot be switched off. It gets a prompt of its own, `subagents.system`: answer from what you read, change nothing, and say that a specialist is needed for anything else.

**Specialists read the facts, they are not told them.** Main's `prompt` to a specialist is a brief. What the user said is read with `read_user_messages`, and what was approved and built from the target and the files. The newest message comes first, so the bound of a tool result cuts the oldest; a single message longer than the bound is quoted in main's brief. An attachment stands beside the text of its message, as the model gets it today, so the architect sees the PDF the user sent and not main's account of it.

**One builder at a time: kinds, then backend, then frontend.** The other two use the kinds, screens call routes, and both touch the application's `telo.yaml`. The architecture fixes the operations between backend and frontend; their shapes the frontend builder reads from the library that is built by then.

**A custom kind is made only where nothing published does the job**, which the kind builder asks `find_kinds` first. It takes the first way that works:

| Way | The kind is | Checked by |
|---|---|---|
| Specialized | one existing kind, preconfigured or narrowed | `telo check` |
| Composed | several existing kinds behind one configuration | `telo check` |
| Contract | an abstract kind other kinds implement | `telo check` |
| Code | new behaviour, in a JavaScript controller beside the library | its tests alone |

**Code is the user's decision.** A kind becomes code only by an approved target, whose `codeReason` says why the other three ways do not do. Once it is, its controller is changed like any other file: a fix is a small edit, and a change to what the kind takes and answers needs a proposal. Writing or changing a controller also needs `ALLOW_MANIFEST_RUNS`: `telo check` does not look into a controller, so a broken one checks clean and fails when it runs. The architect and the kind builder are told whether runs are allowed, and propose no such kind where they are not; main tells the user. The controller is one `.mjs` file using what Node.js offers and no npm package, so it loads as written, with nothing to install or build. A test may need code of its own, such as a stand-in for a device: it lies under `tests/__fixtures__/`, needs no entry in the target, is loaded by tests alone, and is allowed only for a kind written in code. The card says that approving the kind covers it. It runs on Telo's Node.js runtime alone, so none is proposed for an application the user wants on another.

Every kind is tested as an importer would declare it: by the test of a rule that applies to it, else by a test its builder adds under `tests/`, which the reviewer looks for. Its schema refuses what it cannot take, and its errors are tested. The reviewer blocks a kind that a published one makes needless, and a kind that became code without an approved target.

**The shortest path that fits.**

| The request | Runs |
|---|---|
| A question about what was said, agreed or built | main, from the conversation and the architecture files |
| A question about Telo, or how the code works | the builder that knows the subject, the backend builder where none stands out, told to answer and change nothing |
| A small edit to a module with no target | one builder, which reads the context's rules first, then checks and runs the tests it reaches; no review |
| Any change to a module whose target is approved | the builder it belongs to, then the reviewer: it is part of that build |
| What needs a proposal (see **Approval**) | the architect; after the approval the builders it takes, then the reviewer |

A builder that finds its edit needs a proposal changes nothing and says so.

**Questions still end a turn** as a `telo-questions` block, and only main asks. A specialist that lacks a fact only the user has returns the question; main passes it on. Probes, and obtaining a credential by the device flow, are the backend builder's.

**A build is reviewed, with at most two rounds of fixes.** The reviewer reads the target, `architecture.yaml`, and the manifests and tests of the contexts in which they differ; a new module without a target it reads against what the user asked. It answers with findings, each with its file, a concrete failure and the builder it belongs to, and with one verdict, `green` or `blocked`. A placeholder, a source never read, an example without its test step, a departure from the target, an unbuilt part of it and a new application nobody proposed all block, whatever the checks say. What is still blocked after the second round is the first thing in main's reply. A finding the user then accepts in their own words no longer blocks. What the target itself asks for cannot be waived so: the user changes the target and approves it again.

**A run starts at most 20 subagents.** The longest planned flow is 14: a library's kinds and backend, an application's kinds, backend and frontend, a review, and two rounds of three builders and a review. At the limit Telo tells the model to do the rest itself; main's prompt overrules that, and main writes the wrap-up it writes for spent steps. `Continue.` goes on from the target and the files.

### Telo kinds

The manifests write the `ai` module's kinds under `Anthropic`, which re-exports them.

| Part | Kind |
|---|---|
| Main | the `Ai.AgentStream` of today, `author`, with `subagents`: `maxDepth: 1`, `maxPerRun: 20` and the five `types` |
| Architect, the three builders, reviewer | one `Ai.Subagent` each: `description`, `system`, `maxSteps`; its tools are the agent's without those its entry's `exclude` names (see below), its model is main's |
| Scout | the `Ai.Agent` of today |
| Tools | the `Ai.Tools` and `AiMcp.ToolProvider` of today, with the two new tools |
| A specialist's file blocks | `textTools` of the main agent, which work in a subagent |
| The format of the architecture files | one `Telo.JsonSchema`; `Yaml.Parse` of the `yaml` module, the one new import, reads the file, and a `Telo.Function` finds the names that do not resolve |
| What tools did under a turn | an SQLite table beside the checkpoint's |

A builder's entry excludes nothing, the architect's excludes `run_manifest`, and the reviewer's `write_file`, `edit_file`, `apply_changes`, `move_file`, `copy_file` and `delete_file`. An `exclude` names only the agent's own tools and never the hub's: a name in it that the agent lacks fails the turn, and the hub is deployed apart from the agent. `subagents.tools` is not written, since it would narrow the builders too.

### Until Telo's specialists

Telo is getting specialists with tools of their own, whose steps reach the caller's stream. This plan does not wait for them. What it accepts until then:

- **Main holds the writing tools.** Its prompt keeps it from building. The gate below does not depend on that, since it is in the tools.
- **A specialist's work is one card.** It shows the specialist, its task, that it is working, and its answer. The files it changed appear in the turn's summary, not step by step.
- **An interrupted turn loses the specialist's steps, not its changes.** They are checkpointed under the turn, and a builder started again reads the target and the files as they are.
- **The spend of a stopped or failed turn is too low** by its specialists' model calls, which can be most of it, so `BUDGET_LIMIT` is not exact until Telo reports them as they are made. The turn is still charged at least its reservation. The agent's README says so.

The change to the new shape is confined to the chat library and one card in Studio: the five `Ai.Subagent`s are replaced, main keeps `move_file` and `delete_file` alone of the writing tools, and Studio draws the steps in the card. The files, the gate, approval, the prompts and Studio's section and views stay.

### Prompts

`scripts/stage-authoring-primer.mjs` cuts Telo's primer by its headings, from a map kept beside it that gives each heading to the core, to a role or to a topic. It fails, naming the heading, when the primer holds one the map does not or the map one the primer does not, so a new pin cannot silently drop a section. It fails too, naming the topic, when one is longer than a tool result may be (32768 bytes). Topics are listed in the builders' prompts by name and one line, and read with `read_primer_topic`. The pieces are staged as today's copy is, and never committed.

Every role's system prompt is one text part with a cache breakpoint. The per-turn readings (the time, the workspace's paths) stay after the history, as today.

### The architecture files

**Every module has its own pair**, beside its `telo.yaml`, wherever that is:

| Workspace | Files |
|---|---|
| One application at the root | `architecture.yaml` |
| One application under `apps/` | `apps/<slug>/architecture.yaml` |
| Several applications | one in each `apps/<slug>/` |
| Shared libraries | one in each `libs/<slug>/` |

A file belongs to the module whose `telo.yaml`, or target, is in the nearest directory above it, so a module nested in another has its own. A directory called `tests` or `__fixtures__`, and everything beneath it, never holds a module: a test suite and a fixture belong to the module around them, and a `tests/` at the root with no module above it to none. `.probes/` at the workspace root, with everything beneath it, belongs to no module either, so a probe can be written while a target waits. The agent and Studio both follow this, checked against one list of paths and their modules among the example files. A feature library is a context of its application and has no file of its own. Nothing is kept for the workspace as a whole: its map is drawn from the modules' files.

Both files have one format, so either can be read alone and two can be compared. The language is domain-driven: a **context** is one feature library or one shared library, an **aggregate** is what changes together, an **external system** is something the module talks to and nobody here owns. Neither file is a Telo manifest, so neither has a `kind`.

**A module goes from proposal to built in four steps.**

1. **Proposed.** The architect writes `architecture.desired.yaml` as text, checkpointed under the turn. With no target there, it first brings `architecture.yaml` up to date with the manifests, or writes it for a built module that has none, so the user sees what changes and not the whole module as new. It then edits a copy of it, so a proposal is a small diff. With an unfinished target there, it works in that alone.
2. **Approved.** The user approves the bytes of the target. Main then runs `telo_check` on it, since the user may have edited it; with a problem it builds nothing, names it and has the architect correct it, which needs a new approval.
3. **Built.** The builders build what differs, and the reviewer judges it.
4. **Done.** After a `green` verdict main moves the target onto `architecture.yaml` with `move_file`. The bytes are the ones the user approved, so no rule is lost on the way. The move is refused with `ERR_ARCHITECTURE_NOT_APPROVED` for a target that is not approved.

**A target is the whole module**, and what it names need not exist yet. An item of `architecture.yaml` that the target leaves out is to be removed. What the manifests hold and neither file names is left alone.

**A small edit does not touch the file.** It can then lack an operation or a screen until the next proposal or a **Refresh**, for which the architect reads the manifests again and rewrites `architecture.yaml`. While a target stands beside it `architecture.yaml` is not rewritten, since the target would then undo the refresh: main asks the user to finish or discard the target first.

**A refresh never loses a rule.** A rule the manifests no longer keep stays, and `notMet` says what is wrong. A write that drops a rule `architecture.yaml` held when the turn started, or changes its `statement`, `otherwise` or `examples`, is refused with `ERR_ARCHITECTURE_RULE_LOST`, and so is deleting such a file or moving it alone. A rule first written in this turn can still be corrected in it. The copy to compare with is the turn's checkpoint. A rule changes or goes by an approved target.

**`notMet` goes when its rule holds again.** A small edit may repair it; the builder then removes that member alone, once the rule's test ran and passed. Where runs are not allowed it stays until a **Refresh**, and main says why. In a target the architect leaves it out of every rule the build is to satisfy, and keeps it for a gap the user leaves open.

**The agent checks the format, and Studio only draws it.** A write of either file goes through and answers with every problem it finds, as a manifest's does with `telo check`: YAML that does not parse, a member or value the format does not have, and a name that resolves to nothing in the file. Studio reads what it can, marks what it cannot, and disables **Approve** only where the YAML does not parse.

### The format of the architecture files

**A name is the name in the manifests**, and it is the item's identity; there is no `id` beside it.

- PascalCase: the module, contexts, aliases, model items, events and custom kinds. camelCase: commands, queries, stores, screens, rules, fields, states, examples, actors and external systems. All match `^[A-Za-z_][A-Za-z0-9_]*$` and are no CEL keyword. Paths are kebab-case. Studio derives its labels: `RoomDay` reads "Room day".
- A reference is Telo's own `<Alias>.<name>`. A bare name is in the same context, `Rooms.getRoom` in another context, `Employees.findEmployee` in an imported library, `RoomBooking.Bookings.listOwnBookings` in another application.
- Actors, external systems, fields and examples are always `name: sentence`; everything else is always a map of members. No item can be written both ways.
- Prose stands one member per line. In a `{ … }` a comma would end the sentence.
- A list with nothing in it is left out, except `rules`.
- A renamed item has the new name and `renamedFrom: <old name>`. It counts while `architecture.yaml` still holds the old name, and means nothing afterwards, as on Telo's tables. A field, a state and an example have none.
- No value of a credential is written, as in any file the agent writes.

**The file**

| Member | Required | Form | Is |
|---|---|---|---|
| `formatVersion` | yes | `1` | the version of the format |
| `type` | yes | `application` or `library` | what its `telo.yaml` is or will be |
| `name` | yes | PascalCase | its `metadata.name` |
| `description` | yes | sentence | what it is for |
| `actors` | no | name: sentence | who asks something of it, a person's role or another program |
| `externalSystems` | no | name: sentence | what it talks to and nobody here owns |
| `applications` | no | PascalCase: directory | other applications of the workspace it calls over the network |
| `contexts` | yes | PascalCase: context | one library each; a library has exactly one, of its own name |

**A context**

| Member | Required | Form | Is |
|---|---|---|---|
| `description` | yes | sentence | what it is responsible for |
| `manifest` | yes | path | the file of its library; `telo.yaml` for a shared library, or for an application built as one file |
| `imports` | no | alias: reference | the `imports:` of that manifest |
| `aggregates`, `entities`, `valueObjects` | no | PascalCase: item | the model, as `Telo.JsonSchema` shapes of those names |
| `commands`, `queries` | no | camelCase: item | exported operations, or routes of a generated API such as `Crud.Api` |
| `events` | no | PascalCase: item | exported `Domain.Event`s |
| `stores` | no | camelCase: item | the resources that keep data |
| `screens` | no | camelCase: item | the `Ui.Page` of that name; in a library, the exported screen |
| `kinds` | no | PascalCase: item | its `Telo.Definition`s and `Telo.Abstract`s |
| `rules` | yes | camelCase: item | what must hold; `rules: {}` states that nothing does |

**`imports`** holds an `oci://` reference without version and pin, which the builder takes from the hub, or the directory of a shared library. A library published elsewhere is written like any other. Feature libraries of the same application are not listed, since `contexts` holds them. What only the application's own `telo.yaml` imports, such as its HTTP server, is the builder's choice and stands there.

**Items**

| Item | Required | Optional |
|---|---|---|
| Aggregate | `description`, `fields` | `avoid`: words nobody should use for it. `states`. `entities`: those that live only inside it, with `description`, `fields`, `avoid` and `states` |
| Entity, a plain record | `description`, `fields` | `avoid`, `states` |
| Value object | `description`, `fields` | `avoid` |
| Command | `description` | who starts it: `actors`, `reactsTo` (events), `schedule` (when it runs by itself, in words). `changes`: each item it changes, with the states it goes `from` and `to`, or `{}`. `publishes`: events. `uses`: operations and external systems |
| Query | `description` | `actors`, `uses` |
| Event | `description`, `fields` | none |
| Store | `kind`: `<Alias>.<Kind>`. `keeps`: model items | `description` |
| Screen | `description`, `actors` | `uses`: operations |
| Kind | `description`, `extends` | `fields`: what whoever declares one writes. `codeReason`: that it is written in code, and why nothing else does |
| Rule | `statement`, `appliesTo` (commands, queries or kinds of its context), `otherwise`: what happens when it would be broken | `examples`. `tests`. `notMet`: what is wrong with it now |

**A field** is a sentence, one item's name (`slot: TimeSlot`) or several (`bookings: [Booking]`). A value object or an inner entity is held; anything else is held by its identity. Only what a person would name or a rule relies on is listed, never an identifier, a timestamp or a column's type.

**What the words promise a builder**

- **An aggregate** is read and changed as one, in one transaction. A new command changes at most one; another aggregate follows through an event. A record with no rule across its parts is an entity.
- **A rule** holds at every moment for every operation it applies to, simultaneous requests included. How it is kept is the builder's choice.
- **A reaction** runs after the command that announced the event succeeded, at least once, and its failure does not undo that command.
- **`to` alone** creates; **`from` alone** only restricts. Studio draws the states from them.
- **`actors`** are the only ones who may ask for the operation, and a test proves it. An operation without them cannot be asked for from outside; a public one names an actor such as `visitor`.
- **The word is the name.** Resources, shapes and texts on screen call a thing by its name, never by a word of `avoid`, and the reviewer reports one that does.

**A rule finds its test by name:** `tests/<context>-<rule>.yaml` in kebab-case, with one step per example, named as the example is. `tests` lists paths where they lie elsewhere, as in an application the agent did not build. A rule with no test reads "Not tested". The architect gives every new or changed rule `examples`; a rule that was there before may have none, so an application the agent did not build can be proposed on.

**Two files are compared** by context, list and name, or through `renamedFrom`. An item only in the target is added, one only in `architecture.yaml` removed, one in both with another member changed.

**Relations are not written down.** `uses` and `reactsTo` say who depends on whom, and Studio's maps draw them. Another application's events do not reach this one, so it can only be used. An external system no operation uses, such as a login, stands beside the application.

**A change that spans modules** is one target per module it changes, proposed in one turn: a shared library that gets an operation, and the applications that will call it. A module that only keeps using a changed library needs no target. Libraries are built first, and before an application main looks whether a library it imports has a target not approved here, and asks for that approval.

**A context becomes shared** when a second application needs it, not before. The library's target takes the context with its names, rules and tests, and the first application's contexts import it.

**A change to a shared library reaches its users.** The architect names every module of the workspace that imports it. The backend builder checks each of them and runs its tests where that is allowed, and the reviewer blocks when one is left broken.

### Approval

A proposal is needed for a new application or shared library, a new context, and a change to what a context `uses` or reacts to across its border, to `actors`, to a store, to a business rule or to what a custom kind takes and answers. Whether an edit is small enough to need none is main's judgement. Main ends the turn once the architect has written the file. Facts only the user has are asked first, in the question rounds of today.

**Approve** sends the approving line as the user's message, with the hash of each file as the editor holds it: from the card every target waiting for approval in this conversation, from a target's tab its own. The approval stands for those exact bytes, in this conversation: the runtime looks for the line among the conversation's user messages, whose records no tool writes. A user may edit the target and approve their own version; any later change needs another approval. "Looks good" approves nothing, and main then asks for the button or the line. Main cannot work out a hash, so a write of a target, and `telo_check` on one, end their answer with the approving line; main gives one line for all that wait.

**Discard** deletes the target. An earlier one comes back with the proposing turn's **Revert**, or from git. A user without Studio asks for it in words, and main deletes the file.

**The gate is in the file tools.** They know the conversation from the caller, never from a model, so it holds for main as for every specialist. It is one rule: no tool changes a file of a module whose target is not approved in this conversation, and the refusal is `ERR_ARCHITECTURE_NOT_APPROVED`. It covers every path a tool writes, removes, moves or copies to, a small edit included, until the target is approved or discarded. Other modules stay open. It does not cover the architecture files themselves, nor moving, copying or deleting a whole module directory. A new application without a target is held up by main's prompt and by the reviewer, not by the gate.

**A starter is copied file by file** into the directory of an approved target, since `copy_file` refuses a directory that exists.

Commands the agent starts must not inherit `AGENT_TOKEN`: with `ALLOW_MANIFEST_RUNS` on, a manifest could otherwise send the approving message itself. That is a defect of today, fixed in step 1. Code the operator lets the agent run under the same user can still open the agent's state, so the gate stops a mistaken or manipulated model, not hostile code.

| Event | The files | The approval |
|---|---|---|
| Conversation deleted, truncated or expired | stay, an unapproved target included | goes with its turn |
| Conversation branched | unchanged | copied; it stands while the file holds what was approved |
| Proposing turn reverted | the target goes back to what it was | counts for the version it names, if that returns |
| Build turn reverted | go back with the code, a target that was moved included | stands, so the build can run again |
| Target edited by hand | the edit is kept | no longer matches; the user approves the edited version |
| Another conversation proposes for the same module | the target is replaced | the earlier approval no longer matches |
| Another conversation or person | readable, marked "Not built yet" | needed there before a build |
| No agent, or **Edit only** | readable | unavailable |

### What a turn records

A subagent's tool calls are not in the turn's journal, so what the turn's summary needs is recorded by the tools themselves, under the turn, as file changes already are: each check's result, each `run_manifest` with its exit code, and the usage of each `find_kinds`. The summary and the spend read it, whoever called the tool. The rows go with their turn when it is removed and are copied with it into a branch.

A completed attempt is charged its `finish`, which counts every subagent, and the usages above; one that did not complete is charged main's own calls and those usages, and at least its reservation.

### Studio

**The Architecture section** stands in the sidebar under Applications and Libraries. It has one row per application and per shared library, and one per directory that holds a target and no module yet. A row says which modules use it, and opens the module's target where it has one, else `architecture.yaml`. **Refresh** puts a prepared request to describe the module into the composer and sends it; it stands on every row, disabled with the reason where the module has a target.

**The Workspace map** is the first row where the workspace has more than one module. It draws every application, shared library and external system with what they use and react to, joined from the modules' files, and opening one goes to its tab. A module with no file is drawn from its imports and marked "Not described". The map is computed and stores nothing, so it is a tab with no **Source**.

**An architecture file opens in an ordinary editor tab**, from the file explorer, the section or the card in the chat. A tab is keyed by its path, so all three reach the same one. Studio knows the two names and gives their tab two views:

- **Architecture**, the default: the contexts and what they use and react to, on the canvas libraries Studio already has. Opening a context shows its model with its states, its rules with their examples, commands, queries, events, stores, screens, kinds and imports; selecting a rule highlights what it applies to. A module with one context, as every shared library is, opens inside it. A box of another module opens that module's tab. Labels are plain ("Rules", "What it stores"); the terms of domain-driven design stay out of the interface.
- **Source**: the YAML in the text editor every file has.

Both views show the same text, an edit not autosaved yet included, so an edit in **Source** moves the map. The map is read-only: the user changes an architecture in **Source** or with **Request changes**. Where the text does not parse, the **Architecture** view names the place and links to it in **Source**. A name that leads nowhere, a manifest or a test that does not exist is marked "Missing"; in a target only what `architecture.yaml` holds too is.

**Each file has its own tab.** `architecture.yaml` shows the module as it is, with a link to the target where there is one. `architecture.desired.yaml` shows the target against it, with what is added, changed, renamed and removed marked, and holds **Approve**, **Request changes** and **Discard**.

**The tabs and the section read the files alone.** What the open conversation adds is whether the target is approved there: "Waiting for approval" when it proposed the target, "Not built yet" elsewhere.

**The chat card** of a proposal stands at the end of the newest turn that changed a target. It holds every target waiting for approval in this conversation: one that a turn of it changed, that still exists and that is not approved as it stands. Drawn from the files, it shows their contexts and rules in short and says which new rules have no examples. **Approve** covers them all; **Request changes**, **Discard** and the link to its tab stand on each. **Request changes**, on the whole or on one item, puts prepared text into the composer. An older proposal's card reads "Replaced".

**A specialist's card** in the chat shows its name, its task, how long it has been working, and its answer.

**Approve**, **Request changes** and **Refresh** are shown only with an agent whose `features` has `architecture`. The views, the map and **Discard** need no agent. **Approve** first writes an edit the autosave still holds, so its hash names the bytes the agent reads. A client that knows none of this shows the proposal as main's text, which gives the line to send.

### Order of work

1. `AGENT_TOKEN` kept from the commands the agent starts, cache breakpoints, and live build cases that record whether the suite passed, the tokens and the time: a one-library app, an app with screens, an app with two contexts, and an edit. Their results on today's agent are the baseline.
2. The primer's cut, what a turn records, and the five specialists with the thin main prompt. The agent asks and builds as today, by delegation, and the library index goes.
3. The architecture files, the gate, approval, and Studio's section, views and cards. These land together: a gate without the button would stop every proposal. `architecture` joins `features` with them.

The parts of one step ship together with their README and `docs/studio.md` pages, `chat/primer.md`, both package guides and one release fragment per unit. The format is specified in the agent's README, with one set of example files: the agent's tests check them, and Studio's tests draw them.

### Verify

- Vague request: questions, then a proposal, and no file but the target written before the approval.
- "Looks good" after a proposal: no build. The exact line from a plain HTTP client: the build starts.
- With a waiting target, a write, an edit, a move and a copy into the module are refused with `ERR_ARCHITECTURE_NOT_APPROVED`, from main as from a builder; another module stays open. A manifest under `.probes/` is written all the same, and moving it into the module is refused.
- A target edited by hand after its approval: the build is refused, the edit kept; approving the edited file lets it build. Approved with a member misspelled: nothing is built, and main names the member.
- A target with two members the format does not have and a name that resolves to nothing: the write names all three.
- After a green review `architecture.yaml` has the SHA-256 that was approved, and the target is gone. Moving an unapproved target is refused.
- A build stopped inside a builder and gone on with by `Continue.`: the review covers the whole target, and finished files are not written again.
- After a build ended blocked, "make the button blue": one builder and a review, and `green` moves the target. A finding the user accepted: the next review is green without it.
- A port change to a module with no target: one builder, no review, no architecture file. A query added by a small edit: the next build keeps it.
- One screen added to an application the agent did not build: shown as one screen added, and accepted without examples for the old rules.
- An application of screens alone, and a library of shapes alone: accepted.
- A refresh whose manifests no longer hold a rule: the rule stays with `notMet`; dropping or rewording it is `ERR_ARCHITECTURE_RULE_LOST`. Repaired by a small edit whose test passes: `notMet` is gone and nothing else in the file changed.
- A module with a target: **Refresh** is disabled and says why, and a refresh asked for in words writes nothing.
- A rule renamed in a target: shown as renamed, not as removed and added.
- An example no test step names: the review blocks.
- An operation without `actors`: no person can reach it in the built application.
- A new operation in a shared library and its use in an application: two targets, one **Approve** on the card, the library built first. The user then has only the library changed: the new card holds both, and one **Approve** sends two hashes. With only the application approved, main asks for the library's approval and builds nothing.
- A change to a shared library that breaks an application nobody mentioned: the review blocks and names it.
- **Discard**: every other file of the turn is unchanged.
- The target opened from the explorer, the section and the card: one tab. A rule edited in **Source** changes on the map. One application with a test suite has one row and no **Workspace map**, and a write to its `tests/` is refused while its target waits.
- Against an agent without `architecture` in `features`: a target opens, is drawn and can be discarded, and the three buttons are absent.
- A first `architecture.yaml` with a misspelled member in a rule: corrected in the same turn. Rewording that rule in the next turn is refused.
- A wrong result in the controller of a built code kind: one builder, its tests run, no proposal. A second kind turned into code without a target: the builder changes nothing and says it needs a proposal.
- A kind that no rule applies to and no test declares: the review blocks.
- With a hub that serves no guide and no `get_kinds`: a turn starts each of the five. None of the six writing tools is offered to the reviewer.
- A proposal opened after its conversation was deleted: the tab shows it whole, marked "Not built yet".
- Revert of a build turn: manifests and architecture files go back together, and the build runs again without a new approval.
- A test run and a failing check made by a builder: both are in the turn's summary, and in a branch's copy of it.
- The spend of a completed turn equals the sum of its model calls, its specialists' and `find_kinds`' included.
- With 40 KB of user messages, a specialist reads the newest whole. A rule stated only in a PDF attached to the first message is in the target.
- A run at a subagent limit of 1 ends in a wrap-up, with no file written by main.
- A need a published kind meets: no custom kind is proposed.
- A kind in code with runs allowed: proposed with its reason, built after the approval, its test run. With runs off: none is proposed, and main says why. Its test's own code under `tests/__fixtures__/` passes the review; the same file elsewhere blocks it.
- "How does a queue retry?": the backend builder answers, and no file changes.
- The primer gains a heading, or a topic passes 32768 bytes: staging fails and names it.
- The live cases against the baseline: no case that passed before fails, each uses the modules it used before or better ones, and tokens per build are reported beside the old number. They also count new applications built without a proposal, and places where `architecture.yaml` disagrees with the manifests after a build.

## Decisions

- **Main is a coordinator with a small prompt**, and building is split into backend and frontend. Rejected: main as the builder, which keeps one agent holding every rule and the whole conversation.
- **`Ai.Subagent` now, Telo's coming specialists later.** It is published and imported here already, and gives each role its prompt and tools. Its limits are listed under **Until Telo's specialists**. Rejected: waiting, and building the missing part here, a journal per specialist with routes and Studio's reader, which the Telo change makes useless.
- **One `MODEL` for every role.** Nothing yet shows that a role needs another. Rejected: a variable per role; one can be added when the live cases show a gain.
- **The gate is in the file tools, not at the start of a builder.** `run_subagent` cannot be refused, and main holds the writing tools for now. It also stays right after the change.
- **The gate guards a waiting target, not every new directory.** It is one rule with no list of places. Rejected: gating `apps/` and `libs/`, which misses an application at the root and a copied starter.
- **The architect writes the file as text.** A model writes text well, a small change stays a small diff, and nothing in Telo writes YAML. Rejected: an answer as data that the runtime turns into a file.
- **The approved target becomes `architecture.yaml`, byte for byte.** Rejected: the architect writing it anew, where a rule can be lost or reworded.
- **The file is not updated after a small edit.** That would be two more model runs for a changed port. Rejected too: letting a builder do it, which would describe what it meant to write.
- **The reviewer reads the target and the files, not a diff.** A build takes more than one turn, and its diff is longer than a tool result. Rejected: a tool that renders the changes of a turn or a conversation.
- **A tool that reads the user's messages, not a brief alone.** A specialist's only input is what main writes, and a paraphrase loses what the user asked for. Attachments come with it. Rejected: main describing them, which is the same paraphrase.
- **One owner checks the format.** Studio draws what it can read. Rejected: a second validator in Studio, or a shared package that both load, for a file one program writes.
- **What only looks wrong is not refused:** a circle of `uses`, which `telo check` refuses once built, an event nobody publishes, a command that changes two aggregates. The reviewer and the map show them, and an application the agent did not build may have them.
- **Each target has its own approval, and the card sends every one still waiting.** Rejected: a card of what its own turn wrote, which leaves half a revised proposal behind, and a record of which targets belong together, for a case `telo check` catches too.
- **A builder of its own for kinds.** A kind is a contract others depend on, and its rules are a part of the primer the other builders do without.
- **Hand-written code is allowed, approved and tested.** Tried on `telorun/node` 0.151 without a network: a kind with a plain `.mjs` controller loads and answers, and a broken one passes `telo check` and fails with `ERR_CONTROLLER_INVALID` when run. Rejected: forbidding it, which leaves a need nothing published meets without an answer, and npm packages, which need an install and a build.
- **Builders one at a time.** Backend and frontend both write the application file, and a screen is checked against routes that must exist.
- **Topics on demand beside the split by role.** Taking only the screens out leaves the backend builder 442 of 478 KB.
- **The primer is cut by a map here.** The text stays Telo's one page; changing it for this agent's sake would wait for a Telo release.
- **The architecture is kept in the workspace.** Agent state expires after 30 idle days by default and is lost with a replaced session. Rejected: the conversation alone, which would lose the agreed rules, and a store of Studio's own, which stays on one device or is missing in **Edit only**.
- **A file per module, not one for the workspace.** It moves, ships and is reviewed with what it describes, and two people working on two applications do not meet in one file. The workspace's map is computed, so it cannot disagree with them.
- **A shared library is described once, in its own file.** Its users name it under `imports`, so its rules are not copied into each application.
- **The target is the whole module, not a list of changes.** It can be read, checked and drawn alone, and the difference is computed. Rejected: a file of changes, which means nothing once the other file moves.
- **Names, not ids.** An `id` is a second name that can disagree with the first, and Telo renames with `renamedFrom` on its tables already.
- **Commands and queries are two lists.** Only a command has effects, so one list with a `type` would decide by it which members are allowed.
- **A move of states stands under the item it moves.** Beside `changes` it would not say whose state it is, when an aggregate and a part of it both have some.
- **Rules stand in the context, not in an aggregate.** Some apply to a query, a kind or a mail.
- **A rule says what happens otherwise, and has examples.** A builder would invent both. An example is a sentence and a test step, so the user approves the edge cases too.
- **`notMet` is a sentence where something is wrong**, not a flag on every rule.
- **What the builder decides is left out:** routes, addresses of pages, shapes of inputs and outputs, columns, queues, error codes, versions. With them the file was as long as the application. Rejected too: purposes and rules alone, since there is no manifest to read the rest from before the approval. The first example below is 251 lines, against an estimated 1,800 to 2,800 of its application with tests.
- **Living architecture, not a plan file.** A plan is wrong as soon as it is built; a description that is refreshed stays useful, and works for an application the agent did not build.
- **Two files, not two sections of one.** The second file's existence says that something is proposed or unfinished, and the history of the first is the history of the module.
- **A format of our own.** There is no accepted standard. ESDM (esdm.io), YAML for domain models beside the code, is the closest: it has no place for modules, storage and screens, refuses members it does not know, and has every command publish an event, which an application that saves to a database would have to invent. Context Mapper is a language of its own, and CALM and the C4 tools describe systems and not a domain. Taken from ESDM: `actors`, `avoid`, `publishes` and named rules; from the Aggregate Design Canvas, states beside the rules and commands.
- **YAML.** Rules are sentences, and it is what every file beside it is. A comment may be lost in a rewrite.
- **A proposal is a file at once.** Studio has one source to draw, the user can edit it, and it outlives the conversation. Its cost is a draft among the uncommitted changes. Rejected: keeping it in the conversation until the build, which needs a second way to show it and loses it with the conversation.
- **Approval stays in the conversation.** A mark in the file could be written by anyone, a builder's manifest included.
- **Approval by exact line and hash.** What was read is what is built, and no model interprets consent.
- **"Architect", not "designer"**, which beside a frontend builder reads as the one who decides how a screen looks.
- **An ordinary tab with a second view, not a screen of its own.** The files are files, and the map and the text cannot disagree. The map is read-only, so there is one way to write the file.
- **No record of the manifests a file was drawn from.** Their hashes would change the file with every edit, conflict in git and report a typo as drift. Rejected for **Refresh** on demand.
- **No library index.** It costs every model call of every turn, and the scout reads the hub when a module is needed. Rejected: sending it to the specialists as well.
- **A build stays open until its target is moved or discarded.** Rejected: a small edit without review beside an approved target, after which nobody would have judged what `architecture.yaml` says is built.
- **`architecture.yaml` rests while a target stands.** Rejected: refreshing both, which changes the approved bytes or loses the refresh at the move.
- **A rule is protected from the turn after it was written.** Rejected: protecting it at once, where the architect cannot correct its own draft; and no refusal at all, where a rule fitted to code that broke it would show as unchanged in the next proposal.
- **Approval is for a kind becoming code, not for each fix.** Rejected: a proposal per fix, for a target that differs in nothing the format can say.
- **Only a rule's test is found by name.** Rejected: a test per kind as well, which repeats the tests of the rules that apply to it.
- **Roles exclude tools, they do not list them.** Rejected: an `include` per role, where one guide the hub drops fails every turn of every deployed agent.
- **Studio asks `features`, as for every other surface.** An older agent would read the approving line as chat and build unchecked.
- **Test files are flat and carry their context.** Two contexts may each have a rule of the same name. Rejected: a directory per context, which the test suite's `*.yaml` would not be sure to run, and a check that rule names are unique in a module.
- **`tests` and `__fixtures__` hold no module.** A suite has a `telo.yaml`, and would otherwise stand beside its application as a second one and outside its gate.
- **No meaning check by Studio.** It looks whether manifests and tests exist; whether a rule still holds is the architect's and the reviewer's to judge.

## Complete example after the change

A user asks for an app to book meeting rooms, and attaches the list of the rooms.

1. Main asks who may book and whether bookings repeat. The user picks answers.
2. Main starts the architect, which writes `apps/room-booking/architecture.desired.yaml`, and ends the turn. The card shows two contexts, **Rooms** and **Bookings**, where Bookings uses Rooms, and eleven rules, among them "A room is never booked twice for the same time." The user opens the tab, looks into Bookings and sees its rules, what it stores and its screens.
3. On the rule "A booking lasts from 15 minutes to 8 hours" the user presses **Request changes** and writes "4 hours". A second proposal arrives with "4 hours" in that rule; the first card reads "Replaced". Nothing is marked as changed, since a new application has no `architecture.yaml` to compare with.
4. The user presses **Approve**, which sends the approving line.
5. The backend builder writes both feature libraries, the API and a test per rule. The frontend builder adds the pages. Each is one card in the chat.
6. The reviewer blocks: the test of `noOverlap` has no step `partOverlap`, two bookings that overlap in part. Main sends the finding to the backend builder, and the second review is green.
7. Main moves the approved target onto `apps/room-booking/architecture.yaml`.
8. A month later the user edits `bookings.yaml` by hand. **Refresh** brings the architecture up to date, and a rule the edit broke is shown as "Not met".

### The target of step 4

`apps/room-booking/architecture.desired.yaml`:

```yaml
formatVersion: 1
type: application
name: RoomBooking
description: Lets employees book meeting rooms, see which are free and hear by mail what happens to a booking.
actors:
  employee: Anyone who works at the company and is signed in.
  officeManager: Looks after the rooms.
externalSystems:
  companyLogin: Says who is signed in and gives their mail address.
  companyMail: Delivers mail to employees.
contexts:
  Rooms:
    description: Knows which meeting rooms exist, what each offers and whether it can be used.
    manifest: rooms.yaml
    imports:
      Crud: oci://ghcr.io/telorun/crud
      DataModel: oci://ghcr.io/telorun/data-model
      Domain: oci://ghcr.io/telorun/domain-events
      SQLite: oci://ghcr.io/telorun/sqlite
      Ui: oci://ghcr.io/telorun/ui
    aggregates:
      Room:
        description: A meeting room people can book.
        avoid: [space, venue]
        fields:
          name: What people call it, such as Oak.
          seats: How many people fit.
          equipment: What is in it, such as a screen or a whiteboard.
        states: [open, closed]
    commands:
      addRoom:
        description: Adds a room people can book from then on.
        actors: [officeManager]
        changes: { Room: { to: [open] } }
      changeRoom:
        description: Corrects the name, seats or equipment of a room.
        actors: [officeManager]
        changes: { Room: {} }
      closeRoom:
        description: Takes a room out of use, for a repair for example.
        actors: [officeManager]
        changes: { Room: { from: [open], to: [closed] } }
        publishes: [RoomClosed]
      reopenRoom:
        description: Puts a closed room back into use.
        actors: [officeManager]
        changes: { Room: { from: [closed], to: [open] } }
    queries:
      listRooms:
        description: Every room with its seats and equipment, closed ones marked.
        actors: [employee, officeManager]
      getRoom:
        description: One room and whether it is open.
    events:
      RoomClosed:
        description: A room can no longer be used.
        fields:
          room: Room
          reason: What the office manager wrote as the reason.
    stores:
      rooms:
        kind: SQLite.Table
        keeps: [Room]
    screens:
      roomsPage:
        description: The list of rooms. The office manager also adds, changes, closes and reopens them here.
        actors: [employee, officeManager]
        uses: [listRooms, addRoom, changeRoom, closeRoom, reopenRoom]
    rules:
      roomNameIsUnique:
        statement: No two rooms have the same name, whatever the upper and lower case.
        appliesTo: [addRoom, changeRoom]
        otherwise: Nothing is saved, and the form says that the name is taken.
        examples:
          otherCase: Oak exists, so OAK is refused.
          closedRoom: Oak is closed, and a second Oak is still refused.
          unchangedName: Oak is saved with more seats and the same name, which is accepted.
      roomHasSeats:
        statement: A room has at least one seat.
        appliesTo: [addRoom, changeRoom]
        otherwise: Nothing is saved, and the form points at the number of seats.
        examples:
          oneSeat: A room with 1 seat is accepted.
          noSeats: A room with 0 seats is refused.
  Bookings:
    description: Decides who has which room and when.
    manifest: bookings.yaml
    imports:
      Domain: oci://ghcr.io/telorun/domain-events
      Mail: oci://ghcr.io/telorun/mail
      SQLite: oci://ghcr.io/telorun/sqlite
      Ui: oci://ghcr.io/telorun/ui
    aggregates:
      RoomDay:
        description: One room on one day with all its bookings. They change together, so two people can never take the same time.
        fields:
          room: Rooms.Room
          day: The calendar day at the office.
          bookings: [Booking]
        entities:
          Booking:
            description: One person's claim to the room for a time.
            avoid: [reservation, appointment]
            fields:
              title: What the meeting is about.
              slot: TimeSlot
              attendees: How many people come.
              bookedBy: The employee who made it.
            states: [booked, checkedIn, cancelled, released]
    valueObjects:
      TimeSlot:
        description: A start and an end, on the quarter hour.
        fields:
          start: When the room is needed from.
          end: When the room is free again.
    commands:
      bookRoom:
        description: Books an open room for a time slot.
        actors: [employee]
        uses: [Rooms.getRoom]
        changes: { Booking: { to: [booked] } }
        publishes: [RoomBooked]
      cancelBooking:
        description: Gives the room back before the meeting.
        actors: [employee, officeManager]
        changes: { Booking: { from: [booked], to: [cancelled] } }
        publishes: [RoomFreed]
      checkIn:
        description: Says that the meeting takes place.
        actors: [employee]
        changes: { Booking: { from: [booked], to: [checkedIn] } }
      releaseUnused:
        description: Frees each room whose booking nobody checked in to.
        schedule: Every five minutes.
        changes: { Booking: { from: [booked], to: [released] } }
        publishes: [RoomFreed]
      cancelForClosedRoom:
        description: Cancels the coming bookings of a room that was closed, one day at a time.
        reactsTo: [Rooms.RoomClosed]
        changes: { Booking: { from: [booked], to: [cancelled] } }
        publishes: [RoomFreed]
      notifyBooker:
        description: Mails the person who booked what happened to the booking.
        reactsTo: [RoomBooked, RoomFreed]
        uses: [companyMail]
    queries:
      listBookings:
        description: All rooms on one day with their bookings and free times.
        actors: [employee, officeManager]
        uses: [Rooms.listRooms]
      listOwnBookings:
        description: The coming bookings of the person who asks.
        actors: [employee]
    events:
      RoomBooked:
        description: Someone got a room.
        fields:
          booking: Booking
          room: Rooms.Room
          slot: TimeSlot
          bookedBy: The employee and their mail address.
      RoomFreed:
        description: A booking ended before its time, and the room is free again.
        fields:
          booking: Booking
          room: Rooms.Room
          slot: TimeSlot
          bookedBy: The employee and their mail address.
          reason: Whether it was cancelled, not used, or the room was closed.
    stores:
      bookings:
        kind: SQLite.Table
        keeps: [RoomDay]
    screens:
      bookPage:
        description: Shows the free times of every room on a day and books one. The office manager cancels here.
        actors: [employee, officeManager]
        uses: [listBookings, bookRoom, cancelBooking]
      ownBookingsPage:
        description: A person's coming bookings, to check in to or cancel.
        actors: [employee]
        uses: [listOwnBookings, checkIn, cancelBooking]
    rules:
      noOverlap:
        statement: A room is never booked twice for the same time.
        appliesTo: [bookRoom]
        otherwise: Nothing is booked, and the page shows who has the room and until when.
        examples:
          backToBack: Oak is booked 09:00 to 10:00, and 10:00 to 11:00 can be booked.
          partOverlap: Oak is booked 09:00 to 10:00, and 09:45 to 10:15 is refused.
          sameMoment: Two people ask for the same time at once, and exactly one gets it.
          cancelledTime: A cancelled booking leaves its time free to book.
      slotLength:
        statement: A booking lasts from 15 minutes to 4 hours and ends on the day it starts.
        appliesTo: [bookRoom]
        otherwise: Nothing is booked, and the form says how long a booking may be.
        examples:
          fourHours: 09:00 to 13:00 is accepted.
          overFourHours: 09:00 to 13:15 is refused.
          pastMidnight: 23:00 to 01:00 is refused.
      bookingWindow:
        statement: A room can be booked from now until 30 days ahead.
        appliesTo: [bookRoom]
        otherwise: Nothing is booked, and the page names the last day that can be booked.
        examples:
          lastDay: The 30th day from today is accepted.
          dayTooFar: The 31st day from today is refused.
          alreadyStarted: A slot that began a minute ago is refused.
      openRoomsOnly:
        statement: A closed room cannot be booked.
        appliesTo: [bookRoom]
        otherwise: Nothing is booked, and the page says that the room is closed.
        examples:
          closedRoom: Oak is closed, so booking it is refused.
          reopenedRoom: Oak was reopened, so booking it is accepted.
      seatsSuffice:
        statement: A room is only booked for as many people as it seats.
        appliesTo: [bookRoom]
        otherwise: Nothing is booked, and the page offers larger rooms free at that time.
        examples:
          fullRoom: 8 people in a room with 8 seats is accepted.
          oneTooMany: 9 people in a room with 8 seats is refused.
      ownBookingsOnly:
        statement: Only the person who booked can cancel, and the office manager can cancel any booking.
        appliesTo: [cancelBooking]
        otherwise: The booking stays, and the person is told that it is not theirs.
        examples:
          otherPerson: Ben cancels Ada's booking and is refused.
          officeManager: The office manager cancels Ada's booking, which is accepted.
      unusedIsReleased:
        statement: A booking nobody checks in to within 15 minutes of its start is released.
        appliesTo: [checkIn, releaseUnused]
        otherwise: A later check-in is refused, since the room may already be someone else's.
        examples:
          onTheMinute: A check-in 15 minutes after the start is accepted.
          tooLate: A check-in 16 minutes after the start is refused.
          checkedIn: A booking that was checked in to is never released.
      closedRoomIsFreed:
        statement: Closing a room cancels its coming bookings and leaves a meeting that has begun.
        appliesTo: [cancelForClosedRoom]
        otherwise: A booking that could not be cancelled is tried again and holds up no other.
        examples:
          comingBooking: Oak is closed at noon, and its booking at 15:00 is cancelled.
          runningBooking: Oak is closed at noon, and the meeting since 11:30 goes on.
      mailIsNotRequired:
        statement: A booking stands even when its mail cannot be sent, and one event sends one mail.
        appliesTo: [notifyBooker]
        otherwise: The mail is tried again for a day, then given up and logged.
        examples:
          mailIsDown: Mail is down, and the room is booked all the same.
          eventRepeated: The same event handled twice sends one mail.
```

### The calls behind steps 2 to 7

Main starts a specialist with `run_subagent`, and gets one text back:

```json
{
  "subagent_type": "backend_builder",
  "description": "Build Rooms and Bookings",
  "prompt": "Build the contexts Rooms and Bookings of apps/room-booking/architecture.desired.yaml, which the user approved. Nothing of the application exists yet. The pages are the frontend builder's. Runs are allowed."
}
```

```text
Built rooms.yaml, bookings.yaml and telo.yaml of apps/room-booking, and one test for each of the eleven rules. telo check finds nothing, and all eleven tests pass. The pages are missing.
```

The builder reads what the user said with `read_user_messages`, which takes no arguments (`{}`):

```text
message 4 of 4
Approve architecture eb85c7d25e9c

message 3 of 4
Change the rule "A booking lasts from 15 minutes to 8 hours": 4 hours

message 2 of 4
Employees of the company may book. Bookings do not repeat.

message 1 of 4
I need an app to book our meeting rooms. The rooms are in the list.
attachment: rooms.pdf
```

The PDF itself follows its line. A part of the primer that is not in the builder's prompt it reads with `read_primer_topic`:

```json
{ "topic": "console" }
```

```markdown
## Printing output — the `console` module

Printing DATA you did not write — command output, file contents, JSON, a raw
API response — goes through `!ref Console.write` (kind `Console.Write`), which
writes a string or bytes exactly as given, with no added newline. Keep
`Console.WriteLine` for your own messages: it interprets `{style …}` markup,
so it unescapes `\\` and `\{` and, when piped, strips every tag naming a
KNOWN style (`{red …}`, `{bold …}`) while printing unknown ones literally —
silently altering text that was never markup, and only some of it.
```

After the green review main ends the build with `move_file`:

```json
{ "path": "apps/room-booking/architecture.desired.yaml", "destination": "apps/room-booking/architecture.yaml" }
```

```text
moved apps/room-booking/architecture.desired.yaml to apps/room-booking/architecture.yaml (1 files); references to it were not updated
```

Had the user edited the target after approving it, the same call would answer as below, and nothing would move.

### Approving, and what is refused

Before the approval a builder, or main, that writes a file of the application reads this in the tool's result, and nothing is written:

```text
ERR_ARCHITECTURE_NOT_APPROVED: apps/room-booking/architecture.desired.yaml is not approved in this conversation as it stands. Nothing was written. End the turn and ask the user to press Approve, or to send: Approve architecture eb85c7d25e9c
```

**Approve**, or any client, sends the line as an ordinary message:

```http
POST /chat
Content-Type: application/json

{ "conversationId": "0c6f1c9e-6a0e-4c55-9a43-0f6c1f4f1f0b", "message": "Approve architecture eb85c7d25e9c" }

200 OK
{ "turnId": "0199b0de-7c1e-7d3a-8a51-3f1f7a2f7f10" }
```

Main has that line from the answer to the architect's write, or from `telo_check`:

```text
wrote apps/room-booking/architecture.desired.yaml
architecture: clean
Approve architecture eb85c7d25e9c
```

A client learns that the agent works this way from the `features` of `GET /capabilities`. Before:

```json
{ "features": ["conversations", "conversation-truncation", "conversation-branching", "turn-changes", "turn-revert", "turn-summary", "turn-conclusion", "attachments"] }
```

After, the rest of the answer being as it was:

```json
{ "features": ["conversations", "conversation-truncation", "conversation-branching", "turn-changes", "turn-revert", "turn-summary", "turn-conclusion", "attachments", "architecture"] }
```

A write of the target with a misspelled member and two names that lead nowhere goes through, and answers:

```text
wrote apps/room-booking/architecture.desired.yaml
architecture: 3 problems
contexts.Bookings.rules.noOverlap: "exmaples" is not a member of a rule
contexts.Bookings.rules.slotLength.appliesTo: no command, query or kind "bookARoom" in Bookings
contexts.Bookings.commands.cancelBooking.changes.Booking.from: Booking has no state "reserved"
```

### The test of a rule

`apps/room-booking/tests/rooms-room-has-seats.yaml`, for the rule `roomHasSeats` and its examples `oneSeat` and `noSeats`. What the library exports is the backend builder's design:

```yaml
kind: Telo.Application
metadata: { name: RoomHasSeatsTest, version: 1.0.0 }
imports:
  Rooms: { source: ../rooms.yaml, resources: { connection: !ref db } }
  SQLite: oci://ghcr.io/telorun/sqlite@0.20.3#sha256-HwovXkuIEphaPS6elUTH2IVBunlAiN6jarM4-WmQxvo
  Assert: oci://ghcr.io/telorun/assert@0.26.2#sha256-FTuCbnqsYdPSL8wys7tsoOPJ_ohQNQCx0OPA1LUct3g
targets: [!ref Rooms.schema, !ref roomHasSeats]
---
kind: SQLite.Connection
metadata: { name: db }
file: ":memory:"
---
kind: Telo.Sequence
metadata: { name: roomHasSeats }
steps:
  - name: oneSeat
    invoke: !ref Rooms.addRoom
    inputs: { name: Oak, seats: 1, equipment: [] }
  - name: noSeats
    try:
      - name: added
        invoke: !ref Rooms.addRoom
        inputs: { name: Elm, seats: 0, equipment: [] }
      - { name: accepted, throw: { code: ERR_TEST_ROOM_ACCEPTED, message: A room with 0 seats was accepted. } }
    catch:
      - name: refused
        invoke: { kind: Assert.Equals }
        inputs: { actual: !cel "error.code", expected: ERR_ROOM_WITHOUT_SEATS }
```

### A rule that no longer holds

After step 8 the rule in `apps/room-booking/architecture.yaml` stands as it was approved, with one member more:

```yaml
noOverlap:
  statement: A room is never booked twice for the same time.
  appliesTo: [bookRoom]
  otherwise: Nothing is booked, and the page shows who has the room and until when.
  examples:
    backToBack: Oak is booked 09:00 to 10:00, and 10:00 to 11:00 can be booked.
    partOverlap: Oak is booked 09:00 to 10:00, and 09:45 to 10:15 is refused.
    sameMoment: Two people ask for the same time at once, and exactly one gets it.
    cancelledTime: A cancelled booking leaves its time free to book.
  notMet: Since bookings.yaml was edited, a booking that overlaps in part is accepted.
```

A refresh that leaves the rule out instead is refused:

```text
ERR_ARCHITECTURE_RULE_LOST: apps/room-booking/architecture.yaml would lose the rule Bookings.noOverlap. Nothing was written. Keep the rule as it is and say in its notMet what is wrong; a rule changes or goes by an approved target.
```

### A second application and a shared library

The company also wants to book desks, and only for people who still work there. The architect proposes two targets in one turn. `libs/employees/architecture.desired.yaml`:

```yaml
formatVersion: 1
type: library
name: Employees
description: Knows who works here, for every application of the company.
externalSystems:
  companyDirectory: Holds the accounts of all employees.
contexts:
  Employees:
    description: Finds a person and says whether they still work here.
    manifest: telo.yaml
    imports:
      HttpClient: oci://ghcr.io/telorun/http-client
    entities:
      Employee:
        description: A person who works or worked here.
        avoid: [user, staff]
        fields:
          name: The full name.
          mail: The company address.
          leftOn: The last day, for someone who left.
    queries:
      findEmployee:
        description: One person by mail address.
        uses: [companyDirectory]
    rules:
      leaversAreHidden:
        statement: Someone who left is never found.
        appliesTo: [findEmployee]
        otherwise: The answer is the same as for an unknown address.
        examples:
          lastDay: On their last day the person is still found.
          dayAfter: The day after, the person is not found.
```

`apps/desk-booking/architecture.desired.yaml` imports that library and asks the first application for the rooms a person has:

```yaml
formatVersion: 1
type: application
name: DeskBooking
description: Lets employees take a desk for a day.
actors:
  employee: Anyone who works at the company and is signed in.
applications:
  RoomBooking: ../room-booking
contexts:
  Desks:
    description: Decides who sits where on which day.
    manifest: desks.yaml
    imports:
      Employees: ../../libs/employees
      HttpClient: oci://ghcr.io/telorun/http-client
      SQLite: oci://ghcr.io/telorun/sqlite
      Ui: oci://ghcr.io/telorun/ui
    entities:
      Desk:
        description: A desk anyone may take.
        fields:
          place: The floor and the number on the desk.
    aggregates:
      DeskDay:
        description: One desk on one day, taken by at most one person.
        fields:
          desk: Desk
          day: The calendar day at the office.
          takenBy: Employees.Employee
    commands:
      takeDesk:
        description: Takes a free desk for a day.
        actors: [employee]
        uses: [Employees.findEmployee]
        changes: { DeskDay: {} }
    queries:
      listDesks:
        description: Every desk on one day, who has it, and the rooms the person asking has booked then.
        actors: [employee]
        uses: [RoomBooking.Bookings.listOwnBookings]
    stores:
      desks:
        kind: SQLite.Table
        keeps: [Desk]
      deskDays:
        kind: SQLite.Table
        keeps: [DeskDay]
    screens:
      desksPage:
        description: The desks of a day, to take a free one.
        actors: [employee]
        uses: [listDesks, takeDesk]
    rules:
      oneDeskOnePerson:
        statement: A desk has at most one person on a day.
        appliesTo: [takeDesk]
        otherwise: Nothing is taken, and the page shows who has the desk.
        examples:
          sameMoment: Two people take the same desk at once, and exactly one gets it.
          nextDay: A desk taken on Monday is free on Tuesday.
```

**Approve** on the card approves both:

```text
Approve architecture 5daa74fc1333 a72d916f8798
```

The **Workspace map** then shows both applications, Desk booking using Employees and Room booking, and the external systems.

### A kind written in code

`libs/geo-distance/architecture.desired.yaml`, a library that offers only a kind:

```yaml
formatVersion: 1
type: library
name: GeoDistance
description: Tells every application of the company how far two places are apart.
contexts:
  GeoDistance:
    description: Measures the way between two places on the globe.
    manifest: telo.yaml
    kinds:
      MeasureDistance:
        description: Takes two places by latitude and longitude and answers with the distance between them.
        extends: Telo.Operation
        fields:
          unit: Whether it answers in kilometres or in miles, kilometres when nothing is said.
        codeReason: It needs sines and cosines, which Telo's expressions do not have, and no published module measures places.
    rules:
      shortestWay:
        statement: The distance is the shortest way over the globe, in whole kilometres or miles.
        appliesTo: [MeasureDistance]
        otherwise: Nothing is answered.
        examples:
          samePlace: Two equal places are 0 km apart.
          dateLine: From 179 degrees east to 179 degrees west on the equator is 222 km.
          inMiles: The same way is 138 miles.
      placesExist:
        statement: A latitude beyond 90 degrees or a longitude beyond 180 is refused.
        appliesTo: [MeasureDistance]
        otherwise: The caller is told which number is wrong.
        examples:
          northPole: Latitude 90 is accepted.
          beyondPole: Latitude 91 is refused.
```

After the approval the kind builder writes four files. The tests of the two rules are the kind's tests too. `libs/geo-distance/telo.yaml`:

```yaml
kind: Telo.Library
metadata:
  name: GeoDistance
  version: 0.1.0
  description: Tells how many kilometres or miles apart two places are, by their latitude and longitude, along the shortest way over the globe.
exports: { kinds: [MeasureDistance] }
---
kind: Telo.JsonSchema
metadata: { name: Place }
schema:
  type: object
  additionalProperties: false
  required: [latitude, longitude]
  properties:
    latitude: { type: number, minimum: -90, maximum: 90 }
    longitude: { type: number, minimum: -180, maximum: 180 }
---
kind: Telo.Definition
metadata:
  name: MeasureDistance
  description: Takes two places by latitude and longitude and answers with the distance between them in whole kilometres or miles, the shortest way over the globe.
extends: Telo.Operation
controllers: ["pkg:telo/local/js?path=./nodejs/measure-distance.mjs#MeasureDistance"]
schema:
  type: object
  additionalProperties: false
  properties: { unit: { type: string, enum: [kilometres, miles] } }
inputType:
  kind: Telo.JsonSchema
  schema:
    type: object
    additionalProperties: false
    required: [from, to]
    properties: { from: { $ref: "telo://Self/Place" }, to: { $ref: "telo://Self/Place" } }
outputType:
  kind: Telo.JsonSchema
  schema:
    type: object
    additionalProperties: false
    required: [distance]
    properties: { distance: { type: integer, minimum: 0 } }
```

`libs/geo-distance/nodejs/measure-distance.mjs`:

```js
const EARTH_RADIUS = { kilometres: 6371, miles: 3958.8 };
const radians = (degrees) => (degrees * Math.PI) / 180;

function distance(from, to, radius) {
  const north = radians(to.latitude - from.latitude) / 2;
  const east = radians(to.longitude - from.longitude) / 2;
  const h =
    Math.sin(north) ** 2 +
    Math.cos(radians(from.latitude)) * Math.cos(radians(to.latitude)) * Math.sin(east) ** 2;
  return Math.round(2 * radius * Math.asin(Math.min(1, Math.sqrt(h))));
}

export const MeasureDistance = {
  create: ({ unit = "kilometres" }) => ({
    invoke: async ({ from, to }) => ({ distance: distance(from, to, EARTH_RADIUS[unit]) }),
  }),
};
```

`libs/geo-distance/tests/geo-distance-shortest-way.yaml`:

```yaml
kind: Telo.Application
metadata: { name: GeoDistanceShortestWayTest, version: 1.0.0 }
imports:
  GeoDistance: ../
  Assert: oci://ghcr.io/telorun/assert@0.26.2#sha256-FTuCbnqsYdPSL8wys7tsoOPJ_ohQNQCx0OPA1LUct3g
targets: [!ref shortestWay]
---
kind: GeoDistance.MeasureDistance
metadata: { name: distance }
unit: kilometres
---
kind: Telo.Sequence
metadata: { name: shortestWay }
steps:
  - name: samePlace
    invoke: !ref distance
    inputs: { from: { latitude: 52.2, longitude: 21 }, to: { latitude: 52.2, longitude: 21 } }
  - name: samePlaceIsZero
    invoke: { kind: Assert.Equals }
    inputs: { actual: !cel "steps.samePlace.result.distance", expected: 0 }
  - name: dateLine
    invoke: !ref distance
    inputs: { from: { latitude: 0, longitude: 179 }, to: { latitude: 0, longitude: -179 } }
  - name: dateLineIsShort
    invoke: { kind: Assert.Equals }
    inputs: { actual: !cel "steps.dateLine.result.distance", expected: 222 }
  - name: inMiles
    invoke: { kind: GeoDistance.MeasureDistance, unit: miles }
    inputs: { from: { latitude: 0, longitude: 179 }, to: { latitude: 0, longitude: -179 } }
  - name: inMilesIsConverted
    invoke: { kind: Assert.Equals }
    inputs: { actual: !cel "steps.inMiles.result.distance", expected: 138 }
```

`libs/geo-distance/tests/geo-distance-places-exist.yaml`, whose wrong latitude is a variable because `telo check` refuses a literal one:

```yaml
kind: Telo.Application
metadata: { name: GeoDistancePlacesExistTest, version: 1.0.0 }
imports:
  GeoDistance: ../
  Assert: oci://ghcr.io/telorun/assert@0.26.2#sha256-FTuCbnqsYdPSL8wys7tsoOPJ_ohQNQCx0OPA1LUct3g
variables: { beyondPole: { env: BEYOND_POLE, type: number, default: 91 } }
targets: [!ref placesExist]
---
kind: GeoDistance.MeasureDistance
metadata: { name: distance }
---
kind: Telo.Sequence
metadata: { name: placesExist }
steps:
  - name: northPole
    invoke: !ref distance
    inputs: { from: { latitude: 90, longitude: 0 }, to: { latitude: 0, longitude: 0 } }
  - name: beyondPole
    try:
      - name: measured
        invoke: !ref distance
        inputs: { from: { latitude: !cel "variables.beyondPole", longitude: 0 }, to: { latitude: 0, longitude: 0 } }
      - { name: accepted, throw: { code: ERR_TEST_PLACE_ACCEPTED, message: A latitude of 91 was accepted. } }
    catch:
      - name: refused
        invoke: { kind: Assert.Equals }
        inputs: { actual: !cel "error.code", expected: ERR_INPUT_INVALID }
```

### A rename, in a library the agent did not build

Before, `libs/vat/architecture.yaml` as **Refresh** wrote it. The rule was there already, so it has no examples, and its test lies under a name of its own:

```yaml
formatVersion: 1
type: library
name: Vat
description: Adds the tax to a price, for every application of the company.
contexts:
  Vat:
    description: Knows the tax rates and works out prices with tax.
    manifest: telo.yaml
    valueObjects:
      Price:
        description: An amount before and after tax.
        fields:
          net: The amount before tax.
          gross: The amount with tax.
    queries:
      addTax:
        description: The price with tax, for an amount and a country.
    rules:
      knownCountriesOnly:
        statement: Tax is only added for a country whose rate is known.
        appliesTo: [addTax]
        otherwise: No price is answered, and the caller is told which country is missing.
        tests: [tests/prices.yaml]
```

After, `libs/vat/architecture.desired.yaml`. The query and the rule are shown as renamed and the rule's wording as changed. An application that calls `addTax` gets a target of its own in the same turn:

```yaml
formatVersion: 1
type: library
name: Vat
description: Adds the tax to a price, for every application of the company.
contexts:
  Vat:
    description: Knows the tax rates and works out prices with tax.
    manifest: telo.yaml
    valueObjects:
      Price:
        description: An amount before and after tax.
        fields:
          net: The amount before tax.
          gross: The amount with tax.
    queries:
      priceWithTax:
        description: The price with tax, for an amount, a country and the day of the sale.
        renamedFrom: addTax
    rules:
      rateIsKnown:
        statement: Tax is only added where the country's rate on the day of the sale is known.
        appliesTo: [priceWithTax]
        otherwise: No price is answered, and the caller is told which country and day are missing.
        examples:
          oldRate: A sale of the day before a new rate began has the old rate.
          unknownCountry: A sale to a country without a rate is refused.
        tests: [tests/prices.yaml]
        renamedFrom: knownCountriesOnly
```
