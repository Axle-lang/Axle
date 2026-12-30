# Folding the stdlib and runtime bitcode — by need, in blob order

**What.** How a user module receives the prebuilt stdlib and runtime bodies it
calls, without parsing all of them every time.

**Why.** Each library blob is almost entirely unused by one program. Folding
only what the program reaches keeps every build's fixed cost low, and writing
the blobs in a fixed order keeps the output identical to a whole fold.

**How.** The fold runs in three steps, shown below.

```text
blobs (stdlib.bc, runtime.bc)
   │ 1. read lazily: symbol lists only, no bodies
   ▼
declare the kept names (keep set, incl. main)
   │ 2. link with LinkOnlyNeeded: parse a body only if something names it
   ▼
NeededFold::finish: sort created symbols back into blob rank
```

A user compile folds the pre-built blobs it is given into its module. The CLI gives it two: `axle_stdlib::STDLIB_BITCODE` (`stdlib.bc`) and `axle_runtime::RUNTIME_BITCODE` (`runtime.bc`). A compile given no extra bitcode folds no blob.

`Compiler::prepare_user_module` (`compiler/pipeline.rs`) calls `fold_foreign_code` (`compiler/fold.rs`), which calls `link_extra_bitcodes`.

The mechanism is the LLVM kernel's: `module::link_bitcodes_by_need` (`crates/3-codegen/axle_codegen_llvm_kernel/src/module/fold/link_needed.rs`) over the C++ entry points of `crates/3-codegen/axle_codegen_llvm_kernel/link_shim.cpp`.

## What a fold must leave

The module a fold leaves is fixed by what the **whole fold** leaves — parse every body, copy every definition — once `internalize_post_link` and `globaldce` have dropped what the program never reaches.

When stdlib bitcode is merged, those two passes run right after the fold at every optimisation level (`strip_dead_globals` is the standalone `globaldce`), so the contract is: the same surviving symbols, with the same bodies and attributes, **in the same order**.

The order is part of the result: it is the order the object file lays code and data out in.

## Why not the whole fold

A library blob is almost entirely unreached by any one program, so a whole fold
parses and copies nearly everything only for `globaldce` to delete it — a fixed
cost on every build, and on every codegen unit of a split build
([`../binary/codegen-units.md`](../binary/codegen-units.md), "The stdlib merge is paid per unit").

## The fold by need

`link_bitcodes_by_need(dest, blobs, keep)`:

1. reads each blob **lazily** (`getOwningLazyBitcodeModule`): the symbol lists
   are read, no body is;
2. declares in `dest` every `keep` name a blob defines, reached or not. The
   `keep` list is `link_visible_symbols`: the symbols the unit must keep
   visible whether or not anything calls them;
3. links with `Linker::LinkOnlyNeeded`: a body is parsed only when something in
   the module names it.

A blob holding a symbol a fold by need could keep differently from a whole fold
— an alias, a comdat, or a weak or `linkonce` definition — is declined before
anything is touched (`ffi::DECLINED`), and folded whole instead.

## Restoring the whole fold's order

A whole fold does not copy a blob in list order: it creates each symbol when
the depth-first chase of references first reaches it, starting from every
definition in list order. That order depends on the blob alone — every
definition is created afresh, whatever the destination already declares.

So the blobs are **written in that order** at build time: `Compiler::merge_bitcodes` (the merge step of both the stdlib and the runtime build) folds its result into an empty module once more (`module::bitcode_in_creation_order`). Re-folding a blob written that way changes nothing, which makes list position *the* creation rank.

A fold by need creates a subset, in the order the chase from the program reaches it; `NeededFold::finish` sorts what the fold created back into rank order.

`finish` runs after the native leaves are folded
([`../optimization/overview.md`](../optimization/overview.md), section "Inlining native
runtime hot leaves"), because a whole fold would have created, from the blob,
declarations a leaf then merely reuses:

- a declaration a later fold created under a name a blob **declares** is ranked
  with the blob, and takes the blob's declaration shape (attributes,
  `unnamed_addr`, calling convention, visibility) — the one it would have
  carried had the whole fold created it;
- a declaration anywhere in the module under a name a blob **defines** means
  the fold by need never read a body the whole fold would hold: `finish`
  refuses, and the compile fails with a link diagnostic rather than resolving
  the call elsewhere. The question is asked of the whole module, not only of
  what later folds created: a blob can name a definition of a blob folded
  before it that nothing had reached, and that declaration is created inside
  the fold, after the earlier blob was consumed;
- a *definition* a later fold created (a leaf replacing a blob declaration)
  stays after the blob symbols, where the whole fold leaves it too.

The positions are marked by sentinel declarations of their own, never by a
symbol the module already held: the fold erases every declaration a blob
defines.

## What does differ

Names, and only names the linker and the loader never read. A private or internal blob symbol that collides with one of the program's own gets a numeric suffix from LLVM's name uniquing, whose counter also counts collisions a whole fold has and a fold by need does not; a named struct type is uniqued the same way.

`--emit=llvm` text can therefore spell such a name differently; the code, the data and their layout are the whole fold's.

## Guards

- `crates/3-codegen/axle_codegen_llvm_kernel/src/tests/module/link_needed.rs`: blob order
  restored against a chase that reaches symbols in another order
  (`test_link_bitcodes_by_need_lays_the_reached_symbols_out_in_blob_order`); the
  kept set equals the whole fold's minus the unreached
  (`test_link_bitcodes_by_need_matches_the_whole_fold_on_what_it_keeps`); a
  kept symbol nothing reaches is still folded; a weak symbol is declined and
  leaves the module untouched; a later fold, or a later blob, naming an
  unreached definition is refused.

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| A blob symbol shaped as an alias, a comdat, or a weak or `linkonce` definition | Folded whole, never by need: the fold by need declines such a blob | `link_shim.cpp` (the decline path) and the shape test before the `Linker::LinkOnlyNeeded` link |

## See also

- [`overview.md`](overview.md) — where the fold sits in the user-module preparation
- [`../optimization/overview.md`](../optimization/overview.md) — the native-leaf fold that `NeededFold::finish` runs after
- [`../binary/codegen-units.md`](../binary/codegen-units.md) — the fold paid once per codegen unit
