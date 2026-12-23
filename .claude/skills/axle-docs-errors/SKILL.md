---
name: axle-docs-errors
description: "The Axle diagnostic system — the five non-negotiable message rules, the ariadne wire format, `ErrorCode::stable_id`, and the full E0xxx catalogue (types, members, ownership, bounds, concurrency, closures, arrays, SIMD, internal/codegen, unimplemented). Load when minting, wording or looking up a diagnostic, when writing a `compile_fail` sample, or when deciding which code a new rejection deserves."
---

# Axle — errors and diagnostic codes

Codes are a **closed namespace**: `E0xxx` is checked by `axle_doccheck` and by a
`compile_fail` sample whenever one exists. A new code is allocated in the
catalogue, never invented at a site.

## Read first

- @docs/internal/errors/README.md — the five non-negotiable rules (no jargon, always a hint, always the source, one message = one problem, human language), the ariadne rendering, and where each phase's factories live.
- @docs/internal/errors/catalogue.md — every code with its condition, whether it is live, and where it is minted. The `error/code.rs` enum is authoritative; this page is the readable form.

## Codes by subject

- @docs/internal/errors/codes/types-and-members.md — type and shape mismatches, trait conformance, cross-crate visibility, import paths, class construction/member access, the inheritance graph, enum factories, top-level constants.
- @docs/internal/errors/codes/ownership-and-bounds.md — ownership declaration prefixes, index bounds, the consumption flow lattice, `own` / `Shared<T>` transitions, iteration protocol, aliasing.
- @docs/internal/errors/codes/concurrency.md — what may be spawned, which verb consumes which handle, handle portability, and the structural gates on an `async fn` body.
- @docs/internal/errors/codes/closures-and-arrays.md — lambda capture restrictions, array spread/concat element-ownership rules, the `Future::all` join surface.
- @docs/internal/errors/codes/simd.md — vector builtin dispatch errors and the `@vectorize` width gate.
- @docs/internal/errors/codes/internal-and-codegen.md — diagnostics that report a compiler bug rather than a user error, and the `CodegenError` surface.
- @docs/internal/errors/codes/unimplemented.md — surface the parser accepts and sema rejects (E0700–E0709), naming the reserved shape and the blocking gap.
- @docs/internal/errors/failure-transport.md — what carries an exception between two functions: the `ErrorMask`/`ErrorRanks` escaping set, the failure carried in a signature, and which parts of the model are built.

## Related

- @docs/internal/sema/checks/unsupported-features.md — the check that keeps unlowerable HIR shapes out of codegen with a real span.
- @docs/internal/language/unimplemented.md — the user-facing view of the same rejections.
- @docs/internal/lsp/lints.md — the diagnostics the *editor* adds, which sema itself never emits.
