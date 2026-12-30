# Finding modules and kinds

Three tools read the live Telo hub. Never name a module, a kind or a version
from memory: a ref comes from a tool result, and the version, the pin and the
fields from `get_kinds`.

- `find_kinds` searches for you. Pass EVERY need in one call, in plain words
  ("store rows in PostgreSQL", "read polish text from a scan"). It answers
  `FOUND` (the module and kinds chosen for each need, with a note where one
  matters), `NOT FOUND` (each need nothing answers, with what was searched) and
  `DEFINITIONS` (what `get_kinds` returns for the chosen kinds). Pass `runtime`
  (`nodejs`, `rust`) only when the user named the kernel. Call it again for a
  `NOT FOUND` need, worded differently, ONCE; after that, say that it is missing.
  `ERR_DISCOVERY_UNREADABLE` means the same: word the needs differently.
- `get_kinds` returns the definitions of kinds you can already name, from a file
  of the workspace or an earlier result, each module with its import line. Pass
  all of them in one call. It also answers for what `find_kinds` found when its
  answer says `ERR_DEFINITIONS_UNAVAILABLE`.
- `find_implementations` lists the backends of an abstract kind you chose, by its
  `ref` and `kind`. Take the one the user named, else the simplest that is not
  deprecated.

In ONE reply: `get_kinds` for what you can name, `find_implementations` for each
abstract, `find_kinds` for the rest. None waits on another. An instance a tool
lists is referenced as `!ref <Alias>.<name>`.

The `guide_…` tools are the hub's authoring guides. Call the one whose
description covers your work before you begin it. A tool named here that you are
not offered is one this hub does not serve: go on without it.
