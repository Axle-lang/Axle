//! CONV-001, read at the **call** - no codegen call to an `axle_hir` helper
//! that derives a fact from an `&HirExpr`.
//!
//! The sibling rules ask where a helper is *declared*: no visitor implemented
//! in codegen, no fact-returning signature written there. A helper hosted in
//! `axle_hir` passes both and is still codegen deriving a fact from HIR shape
//! at the moment codegen calls it. `PointerNullability::of_operand(inner)` was
//! exactly that - a `fn(&HirExpr) -> verdict` in L0, called from
//! `alloc/transitions.rs`, deciding whether a refcount decrement kept its null
//! guard. Two answers to one question, one of them taken at emission.
//!
//! The forbidden names are **derived, never carried**. A hand-kept list is the
//! same failure one level up: the day a new fact helper lands in `axle_hir`, a
//! list would not know, and the rule would report OK over the very drift it
//! exists to catch.
//!
//! A method with an `&self` receiver in an `impl HirExpr` block is collected
//! too: the receiver *is* the `&HirExpr` parameter, spelled so that a
//! signature scan reading only the typed arguments never sees it.
//! `HirExpr::reinterprets_bytes` was exactly that - a walk down the addressing
//! chain, called from codegen to decide whether an access carried an alias tag.
//!
//! A helper that **reaches** the node is the same helper. Membership spreads
//! along the calls a body makes, so a derivation handed out through a door the
//! receiver test does not spell - a method on `HirLValue`, a free function over
//! any other node - is caught at that door. Only a `pub` name is reportable,
//! which is what the private half of the closure is for: codegen cannot spell a
//! private helper, so it carries membership and never a finding.
//!
//! `axle_hir` is the whole perimeter: it is the one crate of the back end that
//! can name `HirExpr`, neither `axle_codegen_kernel` nor any other using the
//! type or depending on the crate that declares it. A helper has nowhere else
//! to live.
//!
//! # What has no name to follow is refused, not passed
//!
//! A body that **binds** a reached helper instead of calling it - stores it in a
//! local, returns it, puts it in a field - takes the derivation out of the call
//! graph, and codegen could then reach it through the binding, as a value the
//! call-site test has no name for. That is reported where it happens, in L0, so
//! the hole is a line to read rather than a silent pass. A gate that cannot
//! decide refuses.
//!
//! An **argument** is not that shape, and refusing it would be crying wolf over
//! idiomatic Rust. The callee is named, so the edge is followed by that name
//! when the callee is a declaration of the crate - which is how the closure
//! crosses a door the receiver test does not spell - and a foreign combinator
//! (`is_some_and`, `map`, `filter`) invokes its argument in the same expression.
//! `is_some_and(pred)` is not `pred` escaping the graph; it is `pred` called.
//!
//! Two shapes are followed: the call, and the macro body, a macro being raw
//! tokens rather than a call expression. Identifiers inside `debug_assert!` /
//! `matches!` / `vec!` are read as calls - a macro that hands a helper out
//! rather than calling it is written from a binding, and the binding is a path
//! expression the body holding it is refused on.
//!
//! What neither the refusal nor the call graph reaches is a helper a *named
//! callee* stores: the field it lands in is not a name this rule reads, and no
//! spelling of the test would make it one. The gate tests names; it says so
//! here rather than passing the shape in silence.
//!
//! A helper taking `&HirType` is deliberately not collected - a type is data
//! codegen must read to choose its LLVM types. That is the line CONV-001
//! draws, and it is drawn on the parameter.
//!
//! # Where the test stops, and why both obvious widenings are worse
//!
//! * **Every `&self` method of a HIR node type.** A node's accessors share
//!   their vocabulary with the containers codegen works in - `name`, `len`,
//!   `is_empty` are HIR methods *and* the methods of every `Vec` and `String`
//!   on the way. The ban is matched by bare name at every call site in codegen,
//!   so this test reports code that has nothing to do with the HIR at all.
//! * **The return type.** The accessors that read a stamped verdict
//!   (`div_facts`, `arg_range`, `unwind_cleanups`) return exactly the types the
//!   analyses write, and reading a stamp is what codegen is *for* - so this
//!   test bans CONV-001's own transcription.
//!
//! Neither the derivation nor the projection is therefore collected on its
//! shape, and a projection is not a fact: `HirLValue::access_bytes` returns the
//! `AccessBytes` sema stamped on a field or index access, and for the variants
//! the analysis leaves unstamped it returns the constant the variant fixes - an
//! answer no program can vary, which is why the analysis leaves it unstamped.
//! A test that could not tell that from a walk would report the read side of
//! the contract, and the fix it would demand - stamp the variant's own constant
//! on the node - buys nothing but a field.
//!
//! # What the tree sees that the text did not
//!
//! The scanner looked for the name followed by an opening parenthesis. That
//! matches the declaration of a same-named local helper, a method of the same
//! name on an unrelated type, the name inside a comment, and the name inside a
//! string. Here a finding is a *call expression* whose callee ends in the name.

mod declarations;
mod reach;
mod rule;

pub use rule::HirFactCallInCodegen;
