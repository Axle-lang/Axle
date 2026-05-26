# Changelog

All notable changes to the Axle VS Code extension.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/);
the extension follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.1.0] — unreleased

### Added

- Initial release.
- Language registration for `*.axle` files.
- TextMate grammar with keywords, primitives, SIMD lane types,
  declarations (`fn` / `class` / `interface` / `enum`), control
  flow, exceptions, ownership keywords, annotations, doc comments.
- LSP client wiring to `axle-lsp` (stdio).
- Snippets for the common shapes (`fn main`, `class`,
  `try / catch`, `defer`, `spawn`/`await`, `synchronized`,
  `@vectorize`, `@unroll`, `native fn`, …).
- `axle.server.path` / `extraArgs` / `env` / `trace.server`
  settings.
- `Axle: Restart Language Server` and `Axle: Show Language Server
  Log` commands.
