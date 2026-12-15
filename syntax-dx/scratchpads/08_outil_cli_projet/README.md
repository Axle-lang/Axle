# taskr

A small task-list tool, written in the **target syntax** of `syntax-dx/SYNTHESE.md`. It does not
compile with today's compiler: `(proposé)` in the sources marks what does not exist yet (stdlib names,
`edition`, the `pub(crate) use` rule), the rest is the target syntax of the synthesis.

```text
taskr add "renew the passport" --priority urgent --due 2027-04-01
taskr list --min high
taskr done passport
taskr export tasks.json
```

## Layout

```text
axle.toml            package, edition = "2027" (proposé), fmt and profiles
src/
├── main.axle        the command line: dispatch, exit codes, help
├── lib.axle         what `tests/` (another crate) and dependents may import (`pub use`)
├── model/           Task, TaskId, TaskDraft, Priority — no I/O
├── store/           the `Store` trait, FileStore and MemoryStore
├── format/          table and JSON rendering, chosen by `Format`
└── commands/        one file per verb, plus the shared session and the parser
tests/
└── store_test.axle  the same contract run against both stores
```

## Rules the layout follows

1. A folder is entered through its `mod.axle`, a facade made of re-exports: `pub use` keeps the visibility
   written on the item and `pub(crate) use` cannot widen it (proposé). A file that is not re-exported there stays inside the folder.
2. Visibility is decided by the type: a member with no mark is private in a `class` and open in a `struct`
   or an `enum`; `pub(file)`, `pub(crate)` and `pub` widen it. `tests/` is another crate, which is why `lib.axle` exists.
3. A command talks to `Store` and `Output`, never to a file or the console, so every command is tested
   against memory.
4. Layers only point down: `commands` → `store`, `format`, `model`; `store` and `format` → `model`. `model` imports nothing of the project.
