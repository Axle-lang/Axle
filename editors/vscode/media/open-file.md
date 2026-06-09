# Open an Axle file

Open any `.axle` file. The server analyses it and provides:

- **Semantic highlighting** — precise colours for types, methods,
  parameters, and properties (on top of the TextMate grammar).
- **Diagnostics** — lex, parse, and semantic errors inline, debounced as
  you type.
- **Hover** — the expression's type (spelled exactly as the compiler's
  diagnostics) plus its doc comment.
- **Inlay hints** — inferred `let` types and call-site parameter names
  (toggle via the `axle.inlayHints.*` settings).
