# TODO

- The dependency gap: dependencies aren't tracked when an external
  process runs (what `req.run` runs reads files makerfs doesn't see).
  A possible solution: run it with hstrace.
- `runner.log` (goes to the log) vs. `runner.say` (printed on stdout).
- Redirecting stdout in runners when run inside mpod.
- How come `products` is not just a checkout of the repo?
- Is flushing every second really needed?
- How come the store's git repository (`s/git`) doesn't have full history?
- mtop: show a summary computed from a production's command line (what
  `req.run(..., say=True)` runs). If one can't be computed obviously, have
  `say` take two arguments: a short description (for mtop) and more
  details (for the log).
- Scheduling: the more requests wait on a production, the higher its
  priority.
- Do we still need `src/prune.rs` (`--prune`), now that the store is in git?
- Consider a structured representation, with a schema, for some data
  files (thrift, JSON with a JSON Schema, ...).
- What's computed is of two kinds: for internal use (e.g. the path to the
  dropbox), and meant to be exported (e.g. run results). How can we tell
  them apart? Can what's exportable be published automatically, moved
  between machines, ...?
