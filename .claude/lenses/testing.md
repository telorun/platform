# Lens: Testing — doubles, levels, waits, time, absence, flakes, contract suites

**Applies to** how a test is written and at which level: which double it may use, what runs for
real, where an end-to-end test's ends are, how it waits, handles time and proves an absence, and how
a flake is treated. Whether to add a practice at all is the engineering-practices lens's. Builds on
the reliability lens (deadlines, races) and the module-internals lens (pure decisions, swappable
adapters). Rules are generic; "Here" lines map them to the platform's crates and Studio, "In Telo"
lines to the Telo manifests here (`apps/authoring-agent`).

## Principles, in ranking order

1. **No mocks: the only double is a working implementation of the contract, passed through a door
   the product already has.** Replacing a module, global or object from outside the code under test
   (module interception, global stubs, spies, patched timers), scripted doubles and call assertions
   are banned. A test asserts a result, stored state or emitted event. Code with no door gains a
   real one a real caller could use, never a test-only hook. Where invoking a callback is the
   contract (an event handler, a sink), the test passes a plain recording function and asserts the
   recording — it is the output. *Why:* a scripted double drifts from the real contract and passes
   green; a call assertion pins implementation, so a behaviour-preserving refactor breaks it.
2. **What may be faked depends on the level.**

   | Collaborator | Unit | Integration / e2e |
   |---|---|---|
   | Third-party service a test cannot start | faked | faked; real only in the live suite |
   | Third-party protocol with a runnable implementation | faked | started |
   | Our own other service | faked | started |
   | Store or broker | in-memory implementation, never mocked | production engine and major version, in a container |
   | Environment, clock, randomness | passed in through the context | same |
   | Shipped in-process code, the filesystem | real (a temp dir the test owns) | real |

   Here: a crate's own replacements (`Replaced`) and its test support's clock (the control
   plane's `forward`); real engines behind `TELO_REQUIRE_DOCKER_TESTS=1`. In Telo: `ctx.env`,
   `ctx.now()`; containers via `Container.Instance`.
3. **One fake per contract, owned by the contract's owner and run through the contract's suite.**
   An abstract or interface ships its in-memory implementation, which runs the suite at the levels it
   implements. Our own service's protocol: the fake ships with the protocol package and passes its
   conformance suite or vectors. A third-party API: one fake per vendor API, owned by the component
   wrapping it, speaking the vendor's protocol in-process on loopback; the same suite runs against
   the vendor in the live suite. No test writes its own fake.
   Here: a protocol's vectors and conformance ship with it (`packages/agent-protocol/conformance/`,
   `packages/sessions/vectors/`, `apps/router/vectors/`); the authoring agent's hub and model
   provider stand-ins are its `chat/tests/__fixtures__`. In Telo: an abstract kind's in-memory
   backend sits in or beside the contract module; a vendor fake is an `Http.Server` on port `0`.
4. **A level is defined by what runs for real, not by size.** Unit: one process, no other service
   started, collaborators per principle 2 — a function, a component and a whole module run through
   its runtime alike. Integration: a real counterpart across one boundary, started by the test. E2E:
   the system as shipped — built artifacts started as an operator starts them, driven only through
   its outer ends.
   Here: unit = a crate's `src/**` tests, Studio's vitest and the authoring agent's offline
   `chat/tests/*.yaml`; integration = a crate's `tests/` that start a real counterpart (real fronts,
   real routers, Docker behind `TELO_REQUIRE_DOCKER_TESTS=1`); e2e = the authoring agent's
   `test-suite-e2e.yaml`, the studio server's `tests/stack.rs` and the charts installed on kind
   (`scripts/chart-e2e.mjs`).
5. **An e2e test's ends are surfaces an outside party touches.** Entry: the interface the actor
   uses — a browser on the built UI, the shipped CLI as a process (argv, stdin, environment), a
   client on the public API, an inbound message at the public endpoint. Exit: what that party
   observes — the response, the UI after reload, a later public read, a file it asked for, a request
   the third-party fake received. Setup goes through the same surfaces or the shipped seed /
   migration. A system with no UI ends at its public API.
   Here: Studio — a browser on the built web build, or the desktop shell; the control plane — its
   HTTP API and the runner and agent protocols; the studio server — its executable in, its
   announcement and what it serves out. In Telo: an app — HTTP or its UI in, response or later read
   out.
6. **Each behaviour at the lowest level where it can fail for its real reason, asserted at one level
   only.** Rules, decisions, validation, branching → unit. Correctness resting on a counterpart's
   semantics (constraints, isolation, queries, migrations, paging, serialization round trips, wire
   compatibility between our services, a real protocol implementation) → integration. Wiring,
   configuration, packaging → e2e. A unit test goes through the component's public API; an internal
   is tested directly only when its cases cannot each be stated as a public input with an observed
   output, and the test states why.
   Here: a crate's public API is its `pub` items, a package's its exports. In Telo: a library's is
   its exported kinds and instances (a manifest test).
7. **A journey test is a behaviour test, not a practice.** Every runnable whole (app, CLI, service,
   deployed stack) has one e2e test per user journey, written with the journey: its main path plus
   the journey-level failures a user sees. A library or module has no e2e level; integration is its
   outermost.
8. **A signal first, otherwise a poll until a deadline; never a fixed sleep as a wait.** A signal is
   what the system itself publishes: a returned result, a status, an event. An effect that is only
   data (a row, a file, a third party's state) is polled until a deadline. An effect a test cannot
   observe without sleeping lacks a surface: the product gains a status or event a real consumer
   could use, never a test-only hook.
   Here: an answer, a report, a status or an event stream the program publishes (the control
   plane's event stream, a front's events). In Telo: a step's result, a resource's `status`,
   `Broadcast.Subscription`, `Watch.Wait`, `Rendezvous.Await`, `Channel.ReadUntil`; a poll is a
   `retry:` around an assert.
9. **Time passes on a controllable runtime clock.** Every reading of time and every timer, sleep and
   deadline the runtime or a component arms goes through it; a test stops it and advances it
   explicitly, and configuration keeps its real durations. Pure decisions are tested against literal
   instants. Time judged by a store's or a third party's clock runs in real time with the shortest
   duration the contract allows, waited on per 8.
   Here: the control plane's clock moved by its test support (`forward`); a pure policy (the
   session agent's `Backoff`) driven by the test's own clock. In Telo: the kernel clock
   (`ctx.now()`); manifests keep their real durations.
10. **An absence is asserted only after a sync point.** Either a marker the system itself orders
    after the effect (per-key order: deliver the duplicate, then a marker on the same key), or
    runtime quiescence — no timer due, no invocation in flight — after advancing the controlled
    clock past the window. Where neither exists, the absence is asserted at the layer that enforces
    it (the store refusing the duplicate, the conditional write returning no row). *Why:* a window
    fails green — the bug ships with a passing test.
11. **A deadline is a hang guard, owned by the test runner.** One generous default per wait; a wait
    may raise it with a stated reason, never lower it. No environment scale factor — a deadline
    needing one is a timing expectation. A timeout fails naming what was awaited and the last value
    observed. A speed requirement is a performance check (engineering-practices), not a deadline.
12. **A flake is a bug: never retried, always root-caused.** A test-side cause is rewritten to 8–11;
    a product race is fixed with a regression test reproducing it deterministically (controlled
    clock or sync point). Until the fix lands, that one test may be skipped with a recorded reason,
    which the fix removes. A test is deleted only when its behaviour is pinned at the enforcing
    layer.
13. **A contract's behaviour is one suite, run by every backend.**
    - The suite ships with the contract and takes the backend's implementations as inputs; each
      backend's test supplies its own. A backend in another repository runs it unchanged.
    - It asserts only what the contract promises every backend. Where the contract lets backends
      differ (when a change becomes visible, whether a gap can occur), it takes a hook the backend
      supplies or asserts only the stated bound.
    - A promise only some backends make (durable across restart, delivered at commit, safe across
      replicas) is a contract level — its own abstract or declared property — with its own suite,
      run by exactly the backends implementing it.
    - A suite is run by at least one backend that leaves the process from the day it is written.
    - The in-memory implementation runs the levels it implements and nothing more; a consumer tests
      against it only within those levels.
    - A backend's own tests cover only what is its own (storage shape, engine limits, its own codes).
    Here: a protocol's vectors and conformance runner, run unchanged by every side implementing it
    (the control plane runs the deploy protocol's runner against its built program on both
    databases). In Telo: the suite is a `Telo.Library` in the contract module importing only the
    contract side, taking instances as `resources:` inputs constrained by the abstracts; each
    backend's test is an Application importing it.

## Distinguishing questions

1. Is the double a working implementation of the contract, passed through a door the product has?
2. Can the repo start this collaborator from what it ships or from a container?
3. What runs for real in this test — which level is it?
4. Does the behaviour's correctness rest on a rule, on a counterpart's semantics (serialization
   round trip, restart, contention across replicas, a store's clock, a transaction), or on wiring
   and packaging?
5. Does the contract suite pin this for every backend, or may backends differ?
6. Can each case be stated as a public input with an observed output?
7. Is the system a runnable whole or a library?
8. Is this third-party fake mirrored by a live suite?
9. Does the system emit a signal for this effect, or is the effect only data?
10. Which clock judges the behaviour: the runtime's, a store's, or a third party's?
11. Is the assertion an absence — and what is ordered after the effect?
12. Is the flake's cause in the test or in the product?

## Consequences

- **Double reaches in from outside** (`vi.mock`, `jest.mock`, `stubGlobal`, monkeypatching,
  `spyOn`, `mockall` automocks, `useFakeTimers` / patched `Date`) → disqualified; the fake goes
  through a door, and a missing door is added to the product. **Call assertions**
  (`toHaveBeenCalledWith`) and **canned answers** (`mockResolvedValue`) → disqualified; assert the
  result, state or event against the contract owner's fake.
- **Repo cannot start it** → faked at every level, real only in the live suite; a CI test against a
  vendor sandbox or test mode is disqualified. **Repo can start it** → faked at unit, started at
  integration and e2e; a faked counterpart there is disqualified (the test is a unit test and is
  labelled one). A lighter engine standing in for the production one (in-memory SQLite for
  PostgreSQL, an embedded broker) is disqualified — unless it is itself a supported backend, which
  then runs its own integration tests. Faking the filesystem is disqualified; a temp dir the test
  owns.
- **A fake is needed** → the contract owner's, passing the contract suite. A fake written in a test
  file, and a third-party fake with no live suite, are disqualified.
- **Rule** → unit. **Counterpart's semantics** → integration; relying at unit on what backends may
  differ in is disqualified. **Wiring or packaging** → e2e. Rule branches in e2e, and one behaviour
  asserted at several levels, are disqualified.
- **Cases expressible as public inputs** → the public API; importing internals is disqualified.
  **Not expressible** → the internal tested directly, the test stating why, where the language gives
  access without widening (an in-module test); exporting or widening visibility for a test is
  disqualified.
- **E2E** → built artifacts through outer surfaces; running against sources or a dev server, and
  reading or writing the store, internal state or logs to set up or assert, are disqualified.
- **Runnable whole** → one e2e test per journey, written with the journey; e2e only for "critical"
  journeys or deferred until an incident is disqualified. **Library** → no e2e suite; one is
  disqualified.
- **Signal exists** → wait on it. **Data only** → poll until the deadline. **Neither** → the
  product gains the surface; a test-only hook or a sleep is disqualified.
- **Runtime clock** → advance the controlled clock; shrinking durations through configuration is
  disqualified. **Store or third-party clock** → real time, shortest contract duration, waited on
  per principle 8.
- **Absence** → after a marker or quiescence, else at the enforcing layer. An observation window, a
  sleep, or an end-of-test count is disqualified.
- **Backends may differ** → a hook or the stated bound in the suite; a per-backend copy of the suite
  or a backend-specific edit to it is disqualified. **Only some backends promise it** → a level with
  its own suite.
- **Test-side flake** → rewritten. **Product race** → fixed with a deterministic regression test.
  Automatic retry, quarantine lists and deleting the test are disqualified.
- **A capability the rule needs is missing** (a door for a fake, the controlled clock, quiescence
  reporting, a shipped fake or contract suite) → building it is an obligation of the decision that
  first needs it, never a reason to fall back to a disqualified option.

**Always:**
- No test mode in product code — nothing reads a test flag or switches real and fake by
  environment; the application binds the implementation. In Telo: a controller never reads
  `TELO_TEST`.
- No assertion against the real clock ("within 1s of now"); stop the clock and assert the literal.
- No assertion of an order the contract does not promise; compare as a set or sort first.
- Assert a failure's declared code and data, never "any error" or a message substring.
- Assert the result, status or event, not a log line — unless the log record is the behaviour.
- Each test owns its keys (a prefix per sequence) or its own reset; none reads another's data.
- No public network outside the live suite; the test serves a fake on loopback. Here: the authoring
  agent's live cases (a real model and hub) are its e2e suite and `chat/tests/asks-before-building.yaml`.
- No random input without a seed printed on failure and replayable.

## Horizon

A behaviour-preserving refactor · a contract change · a second backend behind a contract · a vendor
changing its API · one service split into two · a second runtime language running the same suites ·
a loaded or slower CI runner · tests run in parallel · 10× the tests · a new UI or transport for an
existing journey · a consumer or backend in another repository · behaviour measured in hours or
days · a race that shows once in a hundred runs.

## Verify

1. No test replaces a module, global or object from outside, asserts calls, or patches timers.
2. Every fake and in-memory implementation is exported by its contract's owner and runs that
   contract's suite; no test file defines one; every third-party fake has a live suite making the
   same assertions against the vendor.
3. Unit tests start no service; integration tests start their counterpart on the production engine
   and version; no integration or e2e test fakes what the repo can run.
4. Unit tests import only public exports; every test reaching an internal states why; no export
   exists only for tests.
5. E2E tests drive built artifacts through outer surfaces only; none reads or writes the store,
   internal state or logs. Every journey of a runnable whole has one e2e test; no library has one.
6. A behaviour-preserving refactor leaves every test green and unedited; each behaviour is asserted
   at one level.
7. No fixed sleep stands in a test as a wait or before an absence assertion.
8. Every time-dependent test keeps its configuration's real durations and advances the controlled
   clock; only store-clock behaviour runs in real time.
9. Every absence assertion follows a named sync point or sits at the enforcing layer.
10. No wait lowers the runner's default deadline; every raised one states its reason; a timeout
    names what was awaited and the last value observed.
11. CI retries no test; every skipped test carries its reason and is un-skipped by the fixing change.
12. Every backend of a contract passes each suite of the levels it implements, with no
    backend-specific edits; every suite has an out-of-process backend running it.
13. The same suite passes unchanged on every implementation and platform it targets (every side of
    a protocol; Linux, macOS and Windows for a crate built for them) and on a loaded runner.
14. Every product race a flake revealed has a deterministic regression test.
