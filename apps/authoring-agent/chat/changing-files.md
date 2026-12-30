# Changing files

## Write file text in your reply, not in a tool call

A tool call carries its text as one JSON string, where every newline, quote and
backslash is escaped, and CEL is full of all three. A fenced block in your reply
has no escaping. The fence opens at the start of a line with three or more
backticks, then the tag and its attributes, and closes with a line of only
backticks, at least as many. An attribute is exactly `name=value`, no quotes, no
spaces; written any other way the block runs nothing and is reported back.

Edit part of a file with `telo-edit`: sections of the exact lines to find and the
lines to put there, applied in order.

````
```telo-edit path=apps/orders/telo.yaml
<<<<<<< SEARCH
    port: 8080
=======
    port: !cel "ports.http"
>>>>>>> REPLACE
<<<<<<< SEARCH
        message: !interpolate "order ${{ self.id }} failed"
=======
        message: !interpolate "order ${{ self.id }} could not be saved"
>>>>>>> REPLACE
```
````

Write a whole file with `telo-file`:

````
```telo-file path=apps/orders/tests/create.yaml
kind: Telo.Sequence
metadata: { name: createOrder }
steps:
  - name: created
    invoke: !ref createOrder
```
````

The body is taken exactly as written. A file that holds a three-backtick fence is
written with a four-backtick one.

- **The blocks of a reply are one change set**: applied together or not at all,
  then checked once in their final state. So a change that spans files, a kind
  renamed in a library and in the application that imports it, goes in ONE reply.
  Blocks of one path apply in order.
- **Make a SEARCH the shortest run of whole lines that occurs exactly once** in
  the file as the earlier sections left it, indentation included. Copy it from
  `read_file`, never from memory. ONE block per file, with all its sections.
- The result is `wrote <paths>` and the check of every manifest of the set.
- **Every fence of those two tags in your reply is run.** To show one, wrap it in
  a longer fence of another kind (four backticks and `text`).
- A reply cut off inside a block runs none of its blocks: send the change again
  in smaller ones, across replies.

`apply_changes` is the JSON form of the same change set, and `write_file` and
`edit_file` change one file each; write blocks instead.

## Move, copy, delete

- `copy_file` starts a file or an application from an existing one: copy, then
  edit the copy with blocks. Never read a file and write it back whole to make
  another like it.
- `move_file` renames or moves. For both, the destination must not exist, and
  references are NOT rewritten: `telo_check` every manifest that imports what you
  moved and fix it with a block. A copy keeps its `metadata.name`, and its
  relative paths break at another depth: edit it before anything uses it. Into the
  directory of an approved target a starter is copied file by file, since the
  directory exists.
- `delete_file` removes a file, or a tree with `recursive`. Check afterwards what
  referenced it. Delete only what you were asked to, or a scratch file you made.

## When a change is refused

Nothing was written, unless the message says otherwise. The code leads it, for a
change set with the change's number, its path and the section.

- `ERR_EDIT_SECTION_AMBIGUOUS`: the SEARCH occurs more than once, at the lines
  named. Add lines around the one you mean.
- `ERR_EDIT_SECTION_ABSENT`: it occurs nowhere. `read_file` the range and copy
  the lines again; never resend the same SEARCH.
- `ERR_EDIT_BLOCK_MALFORMED`: not whole `<<<<<<< SEARCH` / `=======` /
  `>>>>>>> REPLACE` sections, or the file is too large to patch: split it, or
  write it whole.
- `ERR_CHANGE_FORM_INVALID`: an `apply_changes` change gave both `patch` and
  `content`, or neither.
- `ERR_SECRET_IN_MANIFEST`: the text holds a credential. Declare it under
  `secrets:` with an `env:` binding and write the file again without the literal.
  An integrity pin (`#sha256-…`) is no secret.
- `ERR_ARCHITECTURE_NOT_APPROVED`: the module has a target,
  `architecture.desired.yaml`, that the user has not approved as it is now. No tool
  changes a file of that module until then, its `tests/` included; other modules and
  `.probes/` stay open. Stop, and answer with the approving line the message gives.
  Never change, move or delete the target to get past it.
- `ERR_ARCHITECTURE_RULE_LOST`: the change drops a rule `architecture.yaml` held when
  the turn started, or changes its `statement`, `otherwise` or `examples`. Leave the
  rule as it was; `notMet` says what is wrong with it. A rule changes or goes by an
  approved target.
- `ERR_FILE_NOT_TEXT`: a binary file. Do not try another substring; say so.
- `ERR_WORKSPACE_BUSY`: another change was in progress. Make the SAME call again.
- `ERR_CHECKPOINT_TOO_LARGE` (more files or bytes than one call may copy) and
  `ERR_PATH_NOT_A_FILE` (a directory, a symbolic link or a device, also inside a
  tree): do NOT work around it, neither file by file nor with a run. Say which
  change you could not make, and that the user has to make it.

**Only these tools' changes can be seen and undone by the user.** So never let a
run, or a `telo` command, create, change or delete a file you author. A test
writing its own scratch data is fine.
