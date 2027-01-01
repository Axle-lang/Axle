# Axle for JetBrains IDEs

Language support for [Axle](../../README.md) in every IDE of the IntelliJ platform, built on
[LSP4IJ](https://github.com/redhat-developer/lsp4ij) and the `axle-lsp` language server.

```bash
./gradlew test buildPlugin     # build/distributions/axle-lang-jetbrains.zip
./gradlew runIde               # a sandbox IDE with the plugin loaded
```

The colours are written from `editors/palette.json` by `node tools/scripts/editor-colors.mjs`, never by
hand.

Needs JDK 21. The design page is `docs/internal/lsp/jetbrains-extension.md`.
