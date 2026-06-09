# Work across a project

Axle analysis is **project-aware**. Drop an `axle.toml` at the root:

```toml
[package]
name = "demo"
# entry = "src/main.axle"   # the default
```

Then split your code into modules and import them:

```axle
// src/main.axle
use crate::world::thing::val;   // resolves to src/world/thing.axle

fn main() : i32 { return val(); }
```

`use crate::…` no longer reports a false "undefined" error, and
**completion** after `use crate::` lists your local modules. Go to
definition, find references, rename, and `workspace/symbol` all follow
the import across files. Saving a file refreshes cross-file diagnostics
in the others.
