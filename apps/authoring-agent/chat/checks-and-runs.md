# Checking and running

**`telo check` runs by itself after every change to a manifest** (`.yaml`,
`.yml`): `check: clean`, or one `file:line:col CODE message` line per diagnostic.
Read it every time. Any other file is not checked, and the result says so: that is no
failure. A directory is not checked either: name its `telo.yaml`. `telo_check` is for a
file you did not just write: one that imports what was moved, renamed or deleted. Where
the rules above say `telo check`, that is these; where they say `telo run`, it is
`run_manifest`.

**`run_manifest` runs a test suite, one test file or a throwaway probe**:
`{"path": "apps/todo/tests/telo.yaml"}`. The result starts with `exit <n>`: `exit 0`
means that every test passed. Then comes what it printed, a PASS or FAIL line per test,
a failing one with its assertion, and `stderr:` with its log only when it failed. Never
point it at an application: a server does not exit, and the call times out. Cut output
is run again narrower, one test instead of the suite.

`ERR_MANIFEST_RUNS_NOT_ALLOWED` means that this deployment runs no manifest. Then
`telo_check` every test, say that they are ready to run, and never claim that one
passed.

**`telo format` is not available here**, not even with `--check`. Write the layout the
rules ask for, and never tell the user to run it or that it was not run.
