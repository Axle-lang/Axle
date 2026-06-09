# Install the Axle language server

The extension is a thin client; the smarts live in the **`axle-lsp`**
binary that ships with the Axle toolchain.

1. Build or install the toolchain so `axle` and `axle-lsp` are available.
2. Either put `axle-lsp` on your `PATH`, **or** set `axle.server.path`
   to its absolute location (the setting accepts `~` and
   `${workspaceFolder}`).

If the server can't start, the status-bar item turns red — click it to
open the log, or run **Axle: Show Language Server Log**.
