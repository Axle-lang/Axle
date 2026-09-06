# `check_no_std_in_runtime_leaf` fixtures

The gate is a ratchet on the binary floor: one `std` OS entry point in the
runtime leaf pulls `std`'s whole codegen unit — panic hook, backtrace reader,
symbol demangler — into every compiled program, and no size check sees it,
because the floor is all-or-nothing.

| Fixture | Must be | Why |
|---|---|---|
| `bad_qualified` | rejected | the qualified call, `std::fs::read(..)`. |
| `bad_grouped` | rejected | `use std::{env, ptr};` — the grouped form a path-shaped pattern reads straight past. |
| `bad_grouped_across_lines` | rejected | the same group after rustfmt breaks it past the line width. The `use std::{` line carries no forbidden name and the name lines carry no `std::`, so a line-shaped rule passes the one form the formatter produces on its own. |
| `good` | accepted | `use std::{mem, ptr};` — core's, spelled through std — plus a seam header naming what it replaces, which is prose. |
| `good_grouped_across_lines` | accepted | the same legitimate group, broken across lines. Widening the read must not turn every multi-line import into a hit. |
