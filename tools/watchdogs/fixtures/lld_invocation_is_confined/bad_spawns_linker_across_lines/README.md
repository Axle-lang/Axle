# `bad_spawns_linker_across_lines`

The same spawn as `bad_spawns_linker`, after rustfmt breaks the call past the
line width:

```rust
let mut cmd = Command::new(
    "lld-link",
);
```

Neither line carries both halves, so a line-scanning rule sees nothing — and
this is the shape the formatter produces on its own, not one a contributor
would have to choose. The gate reads a joined window for exactly this reason;
the rule must be written against what the file looks like after `cargo fmt`.
