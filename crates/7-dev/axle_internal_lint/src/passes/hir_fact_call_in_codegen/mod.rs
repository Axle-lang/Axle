//! The rule, read at the **call**: no codegen call to an `axle_hir` helper
//! that derives a fact from an `&HirExpr`. The sibling rules ask where a helper
//! is *declared*; a helper hosted in `axle_hir` passes both and is still codegen
//! deriving a fact at the moment it is called. `PointerNullability::of_operand`
//! and `HirExpr::reinterprets_bytes` were both that — a `fn(&HirExpr)` in L0
//! called from codegen to decide an emission detail.
//!
//! The forbidden names are **derived, never carried**: a hand-kept list would
//! not know the day a new fact helper lands in `axle_hir`, and would report OK
//! over the very drift it exists to catch.
//!
//! A method with an `&self` receiver in an `impl HirExpr` block is collected
//! too: the receiver *is* the `&HirExpr` parameter, spelled so a signature scan
//! reading only the typed arguments never sees it.
//!
//! A helper that **reaches** the node is the same helper: membership spreads
//! along the calls a body makes, so a derivation handed out through a door the
//! receiver test does not spell is caught at that door. Only a `pub` name is
//! reportable — codegen cannot spell a private helper, so it carries membership
//! and never a finding.
//!
//! `axle_hir` is the whole perimeter: it is the one back-end crate that can name
//! `HirExpr`, neither `axle_codegen_llvm_kernel` nor any other using the type or
//! depending on the crate that declares it. A helper has nowhere else to live.
//!
//! # What has no name to follow is refused, not passed
//!
//! A body that **binds** a reached helper instead of calling it — stores it in
//! a local, returns it, puts it in a field — takes the derivation out of the
//! call graph, and codegen could reach it through the binding as a value the
//! call-site test has no name for. That is reported where it happens, in L0, so
//! the hole is a line to read. A gate that cannot decide refuses.
//!
//! An **argument** is not that shape, and refusing it would be crying wolf over
//! idiomatic Rust: the callee is named, so the edge is followed by that name when
//! the callee is a declaration of the crate, and a foreign combinator
//! (`is_some_and`, `map`) invokes its argument in the same expression — `pred`
//! called, not `pred` escaping the graph.
//!
//! Two shapes are followed: the call, and the macro body, a macro being raw
//! tokens rather than a call expression. A macro that hands a helper out rather
//! than calling it is written from a binding, and the binding is the path
//! expression the body holding it is refused on.
//!
//! What neither the refusal nor the call graph reaches is a helper a *named
//! callee* stores: the field it lands in is not a name this rule reads. The gate
//! tests names; it says so here rather than passing the shape in silence.
//!
//! A helper taking `&HirType` is deliberately not collected — a type is data
//! codegen must read to choose its LLVM types, and that line is drawn on the
//! parameter.
//!
//! # Where the test stops, and why both obvious widenings are worse
//!
//! * **Every `&self` method of a HIR node type.** A node's accessors share
//!   their vocabulary with the containers codegen works in — `name`, `len`,
//!   `is_empty` are HIR methods *and* the methods of every `Vec` and `String`
//!   on the way — and the ban is matched by bare name at every codegen call
//!   site, so this test would report code with nothing to do with the HIR.
//! * **The return type.** The accessors that read a stamped verdict
//!   (`div_facts`, `arg_range`, `unwind_cleanups`) return exactly the types the
//!   analyses write, and reading a stamp is what codegen is *for* — so this
//!   test would ban the transcription itself.
//!
//! A projection is not a fact: `HirLValue::access_bytes` returns the
//! `AccessBytes` sema stamped, and for the variants the analysis leaves
//! unstamped, the constant the variant fixes — an answer no program can vary,
//! which is why it is left unstamped. A test that could not tell that from a
//! walk would report the read side of the contract.
//!
//! # What the tree sees that the text did not
//!
//! A finding is a *call expression* whose callee ends in the name — not the name
//! followed by an opening parenthesis, which also matches a same-named local
//! helper, a method of the same name on an unrelated type, and the name inside a
//! comment or a string.

mod declarations;
mod reach;
mod rule;

pub use rule::HirFactCallInCodegen;
