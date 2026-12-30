# rev11 report 3 (reviewer N=3), slice: crates/0-base, crates/1-*, sema facts / ownership / lowering / core / decisions / kernel

Read-only. Nothing in the repository was edited, built, run or committed.

Honest scope note: part-3.diff is 35,581 lines over 454 files. I did not read it end to end. I read the hunt targets in full (the predicates, the leaf walks, the place readers, the owned-class trio, the literal-width adoption family, the ownership engine's decide module, the lowering bounds module and the copy/contract shape files) and used the diff's list of added functions (added-fns-3.txt) to find single-caller and zero-caller functions. The findings below are the ones I could prove from lines I opened.

---

### 1. A predicate whose contract says "holds no pointer" admits raw pointers, and the escape walk trusts it.
- Where: crates/2-sema/axle_sema_facts/src/place/escape.rs:182-190 (`carried_locals`, the `owns_nothing` early return); production binding at crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/element_reclaim.rs:162 -> crates/2-sema/axle_sema_facts/src/ownership/retention/stored_types.rs:68-71 (`is_inert_value`) -> crates/0-base/axle_hir/src/program/model/value_types/owned_resource.rs:124-154 (`field_type_is_inert`: "everything else is a scalar").
- What is rotten: the escape walk says "a value that owns no resource carries nothing, following the call would pin the receiver over a struct that holds no pointer". But `field_type_is_inert` answers true for `HirType::Ptr` (it falls through to "everything else"). The test at crates/0-base/axle_hir/src/program/model/value_types/object_address.rs:281-284 asserts exactly that a struct `View { p: Ptr }` is inert and `names_no_storage` is false. So the early return drops the dependence edge of a `View` value that does carry an address. The `FrameFacts.owns_nothing` doc (escape.rs:65-67) repeats the false claim "carries no pointer out with it".
- Why it will hurt: `let v = View { p: <address of a frame-resident local> }; return v;`. `depend(v, init)` records nothing, `v` seeds nothing about `a`, `a` never escapes, and the frame reclaims what `v` points at. Caveat I could not close: the FFI doc (docs/public/interop/ffi.md:467-491) says Axle arrays do not decay to pointers, so it may be impossible to make a `Ptr` to a frame local at all. If it is impossible, this is a lying comment, not a dangling pointer. Needs a probe by someone who may run one.
- Do this instead: `carried_locals` must stop on "names no storage" (`names_no_storage`, the addressed walk), not on "owns nothing". Either change the premise to `names_no_storage` in `FrameFacts`, or rename the premise to what it is. The escape doc must say which one.
- Kind: BUG (if a `Ptr` can name a frame local) / DOC (the comment is false in any case)
- Size: OWN COMMIT (behaviour)
- Checked: escape.rs 121-200 and 248-279 (tests), owned_resource.rs 24-154, object_address.rs 58-80 and 276-291, element_reclaim.rs 137-170, ffi.md 467-491. Certainty the comment is false: 95%. Certainty of a live dangling pointer: 30%.

### 2. Four predicates called "owns nothing" answer four different questions, and the escape comment names the wrong one.
- Where: stored_types.rs:68-71 (`is_inert_value`, `HirType::User` only, no `Nullable` peel); owned_resource.rs:24-35 (`is_inert_value_ty`, peels `Nullable`); stored_types.rs:77-79 (`store_holds_nothing`, the "plain" rung of `Keep`); provenance.rs:55-63 (`Premises::owns_nothing`, doc says "plain data") with the wrappers at drop_insertion/bindings/sole_use_temps.rs:94-96 and 121-123, program/path_verdict.rs:110-112, program/callee_returns.rs:159-161, and outlining/scan.rs:43-45 (`owns_nothing(program, ty) = is_value_primitive || is_inert_value_ty`).
- What is rotten: the Nullable divergence is already recorded (rev10 verdict 3#2, precision only). What is new: the same name `owns_nothing` is spelled over three different predicates (inert, inert-with-peel, plain), and `escape.rs:65` says "carrying it out carries no pointer out" about the inert one. `Premises::owns_nothing` documents the plain one. Five wrappers exist only to forward one of them.
- Why it will hurt: the next author picks the wrong one by name, and the next fix patches one wrapper. This is the fourth copy of a fact already in `OwnershipFacts`.
- Do this instead: one name per answer. Keep `names_no_storage` (plain) for the escape and premise readers, keep `is_inert_value_ty` for the release readers, delete the wrappers and have the readers call the predicate directly. Rename `is_inert_value` (facts) out of existence: it is `is_inert_value_ty` with a missing peel.
- Kind: DUPLICATE / WORDING
- Size: OWN COMMIT
- Checked: grep `owns_nothing`/`is_inert_value` across crates (list in the report body above); findery duplicates: stored_types.rs:66-70 vs owned_resource.rs:24-35 at 0.91. Certainty 90%.

### 3. Lowering copies the "holds a resource" recursion that axle_hir already owns.
- Where: crates/2-sema/axle_sema_lowering/src/hir_builder/expr/mem/value_gestures/contract.rs:183-250 (`holds_a_resource`, `user_type_holds_a_resource`), used at contract.rs:175 and crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/bounds.rs:229. Second place: crates/0-base/axle_hir/src/program/model/value_types/owned_resource.rs:124-154 (`field_type_is_inert`) and 115-122 (`inline_value_owns_a_resource`).
- What is rotten: a shape predicate over the program's type table lives in lowering. It walks Nullable, Tuple, static arrays, structs and enums, the same walk as `field_type_is_inert`, with `all` turned into `any`. Two recursions over one type table, one of them in the wrong crate, and the only thing keeping them apart is a comment.
- Why it will hurt: a new `HirType` variant gets classified in one walk and not the other. The lowering version's `_ => true` on a `Ptr` and `Dynamic` arrays differs from the axle_hir fold by construction and nothing says so.
- Do this instead: `impl HirProgram { pub fn holds_a_resource(&self, ty: &HirType) -> bool }` beside `inline_value_owns_a_resource` in owned_resource.rs. Lowering calls `ctx.program.holds_a_resource(ty)` and the free fn `holds_a_resource`/`user_type_holds_a_resource` disappear. Note CONV-041: this is a method on the type that owns the answer, not a free fn over a program.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT (a method moves crates)
- Checked: contract.rs 183-250; owned_resource.rs 100-160; findery duplicates (contract.rs:231-250 vs owned_resource.rs:124-154 flagged as copies). Certainty 80%.

### 4. `trivial_struct_types` is a HirProgram shape query sitting in sema facts, and four callers spell its closure again.
- Where: crates/2-sema/axle_sema_facts/src/place/escape.rs:94-109 (the fn), 265-270 (the closure `facts`), used also by crates/2-sema/axle_sema_facts/src/ownership/param/store_away.rs:200, crates/2-sema/axle_sema_passes/src/hir_analyses/memory/ffi_string_ownership/facts.rs:45, crates/2-sema/axle_sema_passes/src/hir_passes/memory/drop_insertion/elements/element_reclaim.rs:137-160 (the closure again, inline), and `is_trivial_struct_value` at store_away/target.rs:61-69.
- What is rotten: "a struct value type with no destructor" is a question about the program's type definitions and the destructor index, and `program.destructor_classes()` is already in axle_hir. The fact is computed in one place and re-spelled as a closure in two. Three predicates now answer "is trivial" in three styles (a `HashSet`, a closure, a method on the scan).
- Why it will hurt: the next change to what "trivial" means (say, a struct with a `Shared` field) is made in `trivial_struct_types`, and the inline closure in element_reclaim keeps answering the old question.
- Do this instead: `impl HirProgram { pub fn trivial_struct_types(&self) -> HashSet<TypeId> }` in axle_hir next to `destructor_classes()`. Delete the closures and let each reader ask `trivial.contains(id)`.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT
- Checked: escape.rs 94-118, 262-275; store_away.rs 181-200; element_reclaim.rs 137-165; findery usage hits. Certainty 85%.

### 5. A free `is_value_type(ty, ctx)` in lowering re-implements `HirProgram::is_bare_value_type`.
- Where: crates/2-sema/axle_sema_lowering/src/hir_builder/stmt/synchronized.rs:97-103; the method is crates/0-base/axle_hir/src/program/model/value_types/value_type.rs:42-55.
- What is rotten: the free fn peels `Nullable` once with a `match`, the method peels every layer with a `while let`, and both end in `User(id) && is_value_type(id)`. The name is the same and the verb is the same. CONV-041 and the receiver rule both say this is a method on the program.
- Why it will hurt: the lowering copy peels one layer. A `T | null | null` in a `synchronized` would be answered differently from every other reader, and nobody would see it.
- Do this instead: `if ctx.program.is_bare_value_type(ty)` in synchronized.rs, and delete the free fn. A FIXUP.
- Kind: DUPLICATE
- Size: FIXUP
- Checked: synchronized.rs 88-104; value_type.rs 36-56. Certainty 95%.

### 6. The literal-width "adopt" family is four rules in three places, and comparisons and arithmetic ask different questions for one constant.
- Where: crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/mod.rs:57-127 (`adopt_shifted_literal_width`, `adopt_shift_beside`, `adopt_float_literal_width` (pair), `adopt_comparison_literal_types`, `adopt_literal_widths`); crates/2-sema/axle_sema_lowering/src/hir_builder/expr/leaves/literals.rs:91-170 (`adopt_literal_type` (IntLiteral only), `adopt_float_literal_width` (single, FloatLiteral only), `adopt_exact_float_literal_width`); crates/0-base/axle_hir/src/expr/values/float_width.rs:70 (`adopt_float_width`, constant trees via `is_float_constant`); crates/0-base/axle_hir/src/expr/values/shifted_width.rs:27 (`adopt_shifted_width`, constant trees).
- What is rotten: `adopt_float_literal_width` is spelled twice in the same crate with two different signatures and two different meanings (a pair in binary/mod.rs, a single expression in literals.rs). The comparison path (`adopt_comparison_literal_types`) calls the literal-only `adopt_literal_type` and `adopt_exact_float_literal_width`. The arithmetic path calls the HIR constant-tree `adopt_shifted_width` and `adopt_float_width`. So `x < 0.5 * 2.0` on an `f32` and `x * (0.5 * 2.0)` on an `f32` are answered by two different adopters. The doc of `adopt_literal_widths` (binary/mod.rs:126-129) says every door lets "a bare constant take the typed side's width the same way". It does not.
- Why it will hurt: the next "corrections piled on corrections" is a fifth adopter. Each one is written against the case in front of it. The name collision means a reader grepping `adopt_float_literal_width` finds the wrong one first.
- Do this instead: one module, `expr/binary/literal_width.rs` (or the `HirExpr` method family in axle_hir), with one function `adopt_constant_width(lhs, rhs, mode)` where `mode` is a two-variant enum (`Arithmetic` / `Comparison`) and the constant-tree recognition lives once in axle_hir. Delete `literals::adopt_float_literal_width` or rename it. The two `adopt_*_width` methods in axle_hir should be one method with the shape test as a named predicate.
- Kind: DUPLICATE / UNREADABLE / WORDING
- Size: OWN COMMIT (the comparison path may change on constant trees; that is a behaviour decision, check with the language owner before merging the two)
- Checked: binary/mod.rs 40-135; literals.rs 86-170; float_width.rs 60-82; shifted_width.rs 20-40; findery duplicates (float_width.rs:68-80 vs shifted_width.rs:24-37 at 0.85). Certainty 75%.

### 7. "The class an own slot owns" has three answers, and `sole_owned_class_id` names a trait as a class.
- Where: crates/0-base/axle_hir_core/src/ty/memory/ownership.rs:26-40 (`directly_owned_user`, doc: "None for an owned trait object"); ownership.rs:42-94 (`sole_owned_class_id`, arm `HirType::User(id) | HirType::TraitObject { trait_id: id, .. } => Some(*id)`, doc: "`T` for `T` and for `own T`"); crates/0-base/axle_hir_core/src/ty/wrappers/peel.rs:86-100 (`owned_object_class`, doc "non-nullable HeapOwned<class>").
- What is rotten: the same sentence "which class does this owned slot own" has three bodies, and two of them disagree on a trait object: `sole_owned_class_id` returns the trait's `TypeId` as if it were a class, and its own doc says it only answers for classes. There are nine production callers of `sole_owned_class_id` in sema (launch/proofs.rs:170, lent_launch.rs:85, call_moves.rs:145, ledger/origin.rs:188, handover/fate.rs:111 and 223, last_use.rs:208, keep.rs:203, store_away/launch.rs:41).
- Why it will hurt: the live effect today looks harmless: `handle_teardowns` is keyed by class ids, and a trait's id is never one of them (checked in fate.rs:111 and origin.rs:188), so the wrong answer finds nothing. The next reader that keys a table by "class of the slot" (a destructor table, a sharing witness) inherits a trait id as a class.
- Do this instead: one door on `HirType`: `fn owned_class(&self) -> OwnedClass` with a three-variant enum `Class(TypeId)`, `TraitObject(TypeId)`, `Refused(Reason)`. Callers that want only classes match on it. Delete the other two.
- Kind: WORDING / DUPLICATE (the trait case is a contradiction between two docs in the same file)
- Size: OWN COMMIT
- Checked: ownership.rs 26-100 and tests 101-165; the nine callers listed above (grep). Certainty 90% on the contradiction, 0% on a live wrong release.

### 8. The place walk is folded by hand at nine sites and named `FieldChain` in two crates with different meanings.
- Where: crates/0-base/axle_hir/src/query/places/field_chain.rs:13-48 (`FieldChain { root, holders }`, `HirExpr::field_chain`); crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/field_chain.rs:37-90 (`FieldChain` struct, `FieldChain::of(receiver, owner, index)`); crates/0-base/axle_hir/src/query/places/place.rs:58-89 (`Place::read_by`, `read_through`). Hand folds of `place_steps()`: read_back.rs:170, arg_mem.rs:136, place_root.rs:211 and 408, projection_root.rs:20, field_chain.rs:33, place.rs:68, ctor_field_init/facts.rs:154, flow/field_chain.rs:56, callee_returns.rs:346.
- What is rotten: place_root.rs:1-17 says "Every question about a place's root rides this one walk" and then nine sites ride their own copy. `FieldChain` names two different things: a root plus holders in axle_hir, a fixed array of steps keyed for the lattice in sema. `Place` is a third chain of field reads, with the receiver root allowed in one and refused in the others.
- Why it will hurt: a new `PlaceStep` variant is classified nine times, and the exhaustive match only catches the copies that match with no wildcard. A reader who imports `FieldChain` gets the one the lattice uses, not the one the HIR offers.
- Do this instead: keep one walk in place_root.rs that yields `(root, fields, holders)` and let `Place`, `FieldChain` (HIR) and the lattice key read it. Rename the sema struct to `KeyedFieldPath` or similar. Fold the nine sites into the walk.
- Kind: DUPLICATE / WORDING
- Size: OWN COMMIT
- Checked: field_chain.rs (both), place.rs 1-100, place_root.rs 1-17 and 187-215, grep `place_steps()` (list above). Certainty 85%.

### 9. Thirty call sites pick one of seven leaf walks, and `local_leaves` walks a different tree than `value_leaves`.
- Where: crates/0-base/axle_hir/src/expr/values/value_children.rs:169-179 (`value_leaves`), 181-201 (`value_leaves_through_carriers`); crates/0-base/axle_hir/src/expr/places/field_leaves.rs:44-61 (`value_leaves_through_casts`, stops at `fills_a_buffer_it_allocated`), 72-79 (`values_put_in_place`), 103-108 (`field_leaf_keys`), 115-126 (`local_leaves`, gated by `is_branching_value`), 128-134 (`locals_chosen`); crates/0-base/axle_hir/src/expr/values/branching.rs (`choice_operands`).
- What is rotten: `local_leaves` recurses only when `is_branching_value()` is true, so it walks a `Block` tail on one path and not on another. `value_leaves_through_casts` stops at an array literal's buffer block, `value_leaves` does not. The module headers of `value_children.rs` and `field_leaves.rs` both say "one place, so each pass peels the same shapes". They do not. Callers in drop_insertion alone use `value_leaves_through_casts` (accessor_views.rs:153,168,247,274; literal_views.rs:54; local_views.rs:86; ledger/origin.rs:150; closure_env.rs:136,255; callee_returns.rs:252-257; exit_value.rs:240; flag_candidates/scan/stored.rs:41,58; release_by_name.rs:110; slot_departures/scan.rs:138,170; one_tier.rs:100) and the rest use `value_leaves` (disqualify.rs:92, launches.rs:238, string_acquire/views.rs:68, path_verdict.rs:152).
- Why it will hurt: a pass that switches walk silently changes which leaves it sees. The findery duplicate hit at 1.00 alike (value_children.rs:65-92 vs runs_apart.rs:72-90, below) is the same problem one level down.
- Do this instead: one walk, `leaves(&self, through: LeafPath)` with `LeafPath` a two-variant enum (`Values`, `ValuesThroughCasts`) and the carriers and the buffer stop as named predicates. Delete `local_leaves` in favour of `leaves(...).filter_map(peel_to_local)`. Every caller names the variant it wants.
- Kind: DUPLICATE / UNREADABLE
- Size: OWN COMMIT
- Checked: the three files above in full; grep counts above. Certainty 80% that the walks diverge in the cases named; 60% that any caller is wrong today.

### 10. The exhaustive `HirExprKind` table is written three times in one file family, and a fourth has a `_` default.
- Where: crates/0-base/axle_hir/src/expr/values/value_children.rs:18-69 (`value_children`), 94-144 (`value_children_mut`); crates/0-base/axle_hir/src/expr/values/runs_apart.rs:72-90 (`runs_apart_from_its_statement`, same variant list, findery 1.00 alike); crates/0-base/axle_hir/src/expr/values/trivial_leaf.rs:13-59 and 113-162 (`trivial_leaf_children` and `_mut`); crates/0-base/axle_hir/src/expr/places/writes.rs:178-236 (`write`).
- What is rotten: the same list of variants that forward or do not forward a sub-value is written out by hand in four or five matches, each one exhaustive, so a new variant breaks five places in five different ways. `value_children` and `value_children_mut` differ by nothing but `&`.
- Why it will hurt: an exhaustive match is good; five of them with the same classification are five chances for the next author to file the new variant in the wrong one, and the compiler accepts each.
- Do this instead: classify once with a `ValueShape` enum (`Leaf`, `Forwards(children)`, `Branch(...)`) on each variant, and derive `_mut` by a macro or by reading one table. At least delete `value_children_mut` and make `value_children` the single list.
- Kind: DUPLICATE
- Size: OWN COMMIT
- Checked: value_children.rs (whole file), runs_apart.rs 60-92, trivial_leaf.rs headers, findery duplicates group 1 (0.97-1.00). Certainty 85%.

### 11. Doc of `HirProgram::names_no_storage` names a function it does not call.
- Where: crates/0-base/axle_hir/src/program/model/value_types/object_address.rs:60-66 (the doc says "[`HirType::is_primitive_or_void`] with the program at hand"), body at 71-73 (`addressed_by`, `addressed_under`).
- What is rotten: the doc describes an implementation that the body does not have. The real body walks `HirType::addressed` through `addressed_by_value_type`, which fold-walks struct and enum fields with a visited set. `is_primitive_or_void` is not called from here at all.
- Why it will hurt: a reader who trusts the doc will think `names_no_storage` = `is_primitive_or_void` plus "the program sees through fields", and will not notice the `visiting` set, the cycle answer `Object`, or the class/exception/trait arm that answers `Object` by definition.
- Do this instead: "The addressed walk over the type (see `addressed_by_value_type`): a number, a payload-free enum, a struct or tuple of those. A class, a trait, a pointer and an unresolved id answer `false`." Delete the `is_primitive_or_void` sentence.
- Kind: DOC
- Size: FIXUP
- Checked: object_address.rs 56-110. Certainty 95%.

### 12. `HirExpr::can_trap` documents Add/Sub/Mul and returns for Div/Mod too; its policy wording is inverted from the constant.
- Where: crates/0-base/axle_hir/src/expr/values/evaluation.rs:268-286 (doc "`+ - *` whose overflow check is, under a policy that traps", body `Add|Sub|Mul => ...`, `Div|Mod => !self.division_cannot_trap()`); crates/0-base/axle_hir_core/src/verdict/arithmetic/arith.rs:49-57 (`PLAIN_OPERATOR = PlainOverflow::Wraps`, doc "the language's policy ... Wrapping is the policy").
- What is rotten: the doc says the method is about `+ - *` and then returns a Div/Mod answer. The doc also says "under a policy that traps" for a language whose constant is `Wraps`. A reader has to find `PLAIN_OPERATOR` to learn that the plain operator never traps.
- Do this instead: "Whether evaluating the operation can abort: `+ - *` only under a trapping plain operator, and `/` `%` when no division guard proves them safe." Add one clause that says the plain operator wraps today.
- Kind: DOC
- Size: FIXUP
- Checked: evaluation.rs 266-286; arith.rs 45-66. Certainty 90%.

### 13. `HirAccessor::bound_field()` has no caller.
- Where: crates/0-base/axle_hir/src/program/query/calls/accessor.rs:69-80 (`impl HirAccessor`, `bound_field`); the struct fields are read directly at crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/accessor_coalesce/shape.rs:69 and .../relational/fault/fault_lower/recognise.rs:94.
- What is rotten: a method added for one fix and left behind. Grep for `\.bound_field\(\)` across the tree returns nothing; the only occurrence of `bound_field()` is its own definition.
- Do this instead: delete it. CONV: no dead code "in case".
- Kind: WORDING (dead code)
- Size: FIXUP
- Checked: git grep `\.bound_field\(` and `bound_field\(` (no call sites), accessor.rs 25-80. Certainty 95%.

### 14. Six `_under(policy: PlainOverflow)` twins exist only for tests; the production code always passes the constant.
- Where: `can_trap_under` and `can_trap` in crates/0-base/axle_hir_core/src/verdict/arithmetic/arith.rs:176-195 and crates/0-base/axle_hir/src/expr/values/evaluation.rs:276-287; `can_trap_on_overflow_under` in crates/0-base/axle_hir/src/expr/payloads/operators.rs:84-98; `can_be_discarded_under` in predicates.rs:231-250; `is_repeatable_operand_under` in evaluation.rs:56-120; `permits_modular_rewrite_under` in arith.rs:204-215.
- What is rotten: every `X()` forwards `X_under(ArithOverflow::PLAIN_OPERATOR)`, and no production caller passes anything else. The policy is threaded through five functions so that the tests can ask both answers. The same method name `can_trap` now exists in two crates with different receivers (the verdict and the HIR node).
- Why it will hurt: the `_under` family looks like a configurable policy to the next reader. It is not configurable: `PLAIN_OPERATOR` is a `const`. Anyone who tries to pass a different policy from a pass gets a second, untested answer path.
- Do this instead: keep one answer per type, the one that reads `PLAIN_OPERATOR`. Let the tests set a policy through one test-only door (`#[cfg(test)] fn with_policy`) or assert both answers against the enum variants directly. Delete the five `_under` public methods.
- Kind: UNREADABLE / DUPLICATE
- Size: OWN COMMIT
- Checked: grep `_under(` (list above), grep `PLAIN_OPERATOR` (29 production hits), arith.rs and evaluation.rs. Certainty 80%.

### 15. `axle_sema_ownership::decide` says "nothing here names an Axle type" and then names Axle's classes, tiers and tasks.
- Where: crates/2-sema/axle_sema_ownership/src/decide/mod.rs:35-37 (the claim); crates/2-sema/axle_sema_ownership/src/decide/release.rs:5-72 (`ReleaseOwner::Task`, `Field` ("The owning class's destructor"), `Counted`, `Dropped` ("the drop the program writes"), `TierReclaims`, `ReclaimingTier::ArenaRewind`); the imports at decide/rules.rs:7, release.rs:3, retention.rs:18 from `axle_hir_core::verdict` (`DepartureKind`, `LeakReason`, `Retention`, `UnwindOwner`).
- What is rotten: the engine is generic in its keys, which is good, but its verdict vocabulary is the language's: a task, a class destructor, a counted object, an arena. Its own doc names the audit in `.claude/audit/decisions/2026-11-17-ownership-decision-centre.md:1024` which says "No Axle type", and that sentence is no longer true. `decide` depends on `axle_hir_core::verdict`, which is not forbidden by the layering, but the claim in its `//!` is false.
- Why it will hurt: a second language that reuses the kernel inherits `ArenaRewind` and `Field` as variants it cannot ignore. And the next reader trusts the `//!` and never checks.
- Do this instead: either make the verdict vocabulary generic (a `Tag` parameter per release shape, supplied by the caller, as `ReleaseOwner<L, T>` already does for flags and joins) or stop claiming R-09 for this module and say it is the ownership verdict of Axle. `ArenaRewind` belongs in `axle_hir_core::verdict` next to `ReclaimingTier`'s other users, if it stays.
- Kind: LAYER / DOC
- Size: OWN COMMIT
- Checked: decide/mod.rs 30-40; release.rs 1-72; rules.rs 95-100; imports via grep. Certainty 75%.

### 16. Two enums named `ArenaRewind` mean different things, one per crate.
- Where: crates/2-sema/axle_sema_passes/src/hir_passes/memory/escape/frame_confinement.rs:102-111 (`enum ArenaRewind { Covers, Missing }`, "whether a rewind reclaims an arena bump"); crates/2-sema/axle_sema_ownership/src/decide/release.rs:68-71 (`ReclaimingTier::ArenaRewind`, "the arena, rewound when its scope ends"); used at drop_insertion/decision/sites.rs:96 and 304.
- What is rotten: the same word is the name of a tier in one crate and the answer to "does a rewind cover this bump" in another. A grep for `ArenaRewind` gives both, and `ArenaRewind::Covers` vs `ReclaimingTier::ArenaRewind` read like two halves of one fact but are not.
- Do this instead: rename the passes enum to `RewindCoverage { Covered, Uncovered }` (it is an answer, not a rewind), keep the tier name.
- Kind: WORDING
- Size: FIXUP (local rename)
- Checked: grep `ArenaRewind` (5 hits in passes, 4 in sema ownership). Certainty 95%.

### 17. Lowering decides bounds-check elision from an interval scope, and a pass decides it again.
- Where: crates/2-sema/axle_sema_lowering/src/hir_builder/bounds/mod.rs:116-185 (`check_index_access`, stamps `BoundsCheckPolicy::Elided` with `Reason::StaticRangeBelowLength` or `Reason::SymbolicLengthGuard`); bounds/infer.rs:46 (`infer_range`), bounds/propagate.rs:32-91 (range propagation from `if` and negated conditions). Second decider: crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/place.rs:63-112 (`maybe_elide`, also stamps `Elided`); bounds/mod.rs of the analyses lists four systems (range, bounds_dom, bounds_redundancy, relational).
- What is rotten: the doc of `check_index_access` (bounds/mod.rs:116-121) admits that "this is the only point the BoundsScope range info is live, so the policy is finalised here at lowering rather than in a later analysis pass". The analysis folder then runs its own range interpreter (`range/eval.rs`, `sealed_tables`) to elide the same guards. So the same stamp has two deciders, and one of them (the lowering one) computes a value-range fact that the analysis folder's `range` system is supposed to own (docs/internal/sema/typing/bounds-analysis.md:68-94 states "it runs ahead of every analysis, so no proof has been seeded").
- Why it will hurt: a fact about an index interval now has two derivations, one from the scope at lowering and one from the sealed tables. They are kept apart only by pass order.
- Do this instead: lowering stamps the facts it sees (`Checked` or nothing) and the `range` system in hir_analyses/bounds decides `Elided` from the same interval kernel. The interval-to-window judgement is already the kernel's (`window_standing`); moving the scope walk is the larger change and needs the owner's decision.
- Kind: LAYER / DUPLICATE
- Size: OWN COMMIT (needs a design call, not a fixup)
- Checked: bounds/mod.rs 1-30 and 105-185; propagate.rs 1-25; analyses bounds/mod.rs 1-29; range/place.rs 60-112; bounds-analysis.md 68-122 (doc). Certainty 65%.

### 18. Lowering bounds docs cite modules that do not exist.
- Where: crates/2-sema/axle_sema_lowering/src/hir_builder/bounds/mod.rs (module `//!` lines 14-22, and the doc of `check_index_access` at ~line 105): "`crate::hir_builder::expr::collections::index_access`" and "`expr::lvalue::convert`".
- What is rotten: `hir_builder/expr/` has no `collections/` and no `lvalue.rs`. The index access lowering is in `expr/access_grp/access.rs` and `access_grp/lvalue.rs`. The doc points at a folder that was renamed.
- Do this instead: `crate::hir_builder::expr::access_grp::access` and `...::lvalue`. The doc gate (`axle_doccheck`) resolves closed names, so either the gate does not cover these or the names are in a comment it skips. Check.
- Kind: DOC
- Size: FIXUP
- Checked: `ls crates/2-sema/axle_sema_lowering/src/hir_builder/expr/`; bounds/mod.rs 1-25 and 105-110. Certainty 95%.

### 19. A wildcard default on the store kinds of the HIR, behind an `allow`, is what CONV-003 forbids.
- Where: crates/0-base/axle_hir/src/expr/places/store_shape.rs:60-82 (`#[allow(clippy::wildcard_enum_match_arm)]` on `HirExprKind::store_shape`, `_ => StoreShape::Unbounded`), and `HirExprKind::named_binding` at crates/0-base/axle_hir/src/expr/places/place_root.rs:76-87 (same allow, `_ => None`).
- What is rotten: the doc of `store_shape` says the exhaustive list is `write()`; the match then picks the three cases and sends every other store kind to `Unbounded`. A store kind that `write()` reports and this match does not list gets the widest answer with no compile error. The `allow` is one of 62 in the workspace.
- Why it will hurt: the answer is the conservative one, so no unsoundness today. But the next store kind is silently "unbounded" forever, and the analysis that should have narrowed it never says why.
- Do this instead: list the store kinds that `write()` can report, with `StoreShape::Unbounded` explicit for each one, and no `_`. `named_binding` lists the non-binding variants or moves to a `ValuePlace` classifier that is exhaustive.
- Kind: UNREADABLE (silent refusal)
- Size: FIXUP for the list, OWN COMMIT if the classification moves
- Checked: store_shape.rs 56-82; place_root.rs 74-88; grep `wildcard_enum_match_arm` (62 sites). Certainty 70% that the match is missing a store kind that `write()` reports (not checked by reading `write()` in full).

### 20. `store_holds_nothing` and `names_*` documents need three readings; the `names_` verb has about thirty meanings.
- Where: crates/2-sema/axle_sema_facts/src/ownership/retention/stored_types.rs:74-78 ("the lowest rung of `Keep::of_stored_type`, asked for the reader that must tell such a value from a struct holding a buffer, which the type alone spells the same way"); the `names_*` family in the workspace (`names_in` x4, `names_of` x3, `names_value_type` x3, `names_inert_value_type` x3, `names_no_storage` x2, `names_an_object`, `names_heap_storage`, `names_class_object`, `names_arena_storage`, `names_sharing`, `names_it`, `names_left`, `names_one_node`, ...).
- What is rotten: "names" means "refers to storage" in `names_heap_storage`, "is a type with a definition" in `names_value_type`, "is this a name at all" in `names_one_node`, and "answers for" in `names_no_storage`. The store_holds_nothing doc is a sentence built to be read three times.
- Do this instead: one verb per meaning. Storage-referring predicates use `holds_` or `reaches_`, definition questions use `is_`, and the rest say what they answer. The store_holds_nothing doc: "A copy of such a value carries no storage: a number, a payload-free enum, a struct of plain data."
- Kind: WORDING
- Size: FIXUP for the one doc; OWN COMMIT for the rename family
- Checked: grep `fn names_` (30 names listed above). Certainty 85%.

### 21. Three per-type bool tables built side by side in the ownership facts, and a second walk of the same answer.
- Where: crates/2-sema/axle_sema_facts/src/ownership/retention.rs:81-86 (fields `value_types`, `inert_value_types`, `plain_value_types`) and :173-197 (three `program.types.iter().map(...)` builds); stored_types.rs:58-62 (`addressed_by` over `plain_value_types`) against crates/0-base/axle_hir/src/program/model/value_types/object_address.rs:76-95 (`addressed_by`/`addressed_under`/`addressed_by_value_type`, the program's own walk).
- What is rotten: three parallel `Vec<bool>` indexed by `TypeId`, each one a projection of the program that the program can already answer, plus a second `addressed` walk in the facts that duplicates the first. Three bools per type is a flag beside a flag: the fact is one enum per type (value / inert / plain / other), and the impossible combinations (`plain` but not `inert`, say) are not ruled out by the type.
- Why it will hurt: a future change to one table without the others is accepted by the compiler and answered by the facts.
- Do this instead: `enum TypeNature { Object, Value, InertValue, PlainValue }` as one `Vec<TypeNature>`, built once by a single `program.type_nature(id)`. The facts read the nature, not three tables. Delete the facts' copy of the addressed walk.
- Kind: DUPLICATE / UNREADABLE (CONV-015 in spirit: a flag beside a flag)
- Size: OWN COMMIT
- Checked: retention.rs 60-100 and 165-200; stored_types.rs 40-95; object_address.rs 58-110. Certainty 70%.

### 22. `int_eval.rs` opens with a bug narration, not a rule.
- Where: crates/2-sema/axle_sema_core/src/int_eval.rs:1-22 (the `//!`): "Used by `var_decl` to detect overflow at assignment sites: `let x : i8 = 100 + 100;` is silently truncating even though sema can prove the right-hand value (200) doesn't fit `i8`'s `[-128, 127]` range."
- What is rotten: the module doc narrates a past bug with a live-sounding present tense ("is silently truncating") and names its caller by a file. The first paragraph is "Beside `hir_builder` and `hir_passes` and inside neither, because both read it", which is the placement rationale and is good. The bug paragraph is history.
- Do this instead: keep the placement paragraph and the contract paragraph (`try_eval`, `HirType::admits_integer`). Delete the example and the `var_decl` sentence, or move the example to the test that pins it.
- Kind: WORDING / DOC
- Size: FIXUP
- Checked: int_eval.rs 1-30. Certainty 90%.

### 23. A "policy" doc that describes a rule the code does not hold: `OverflowSafety::can_trap` vs its own Exact arm.
- Where: crates/0-base/axle_hir_core/src/verdict/arithmetic/arith.rs:170-179 (`can_trap` doc: "Whether evaluating the operation can abort the program: under a policy that traps, a plain operation no analysis proved to stay inside its window"); body at 180-182.
- What is rotten: the doc says the answer depends on a policy that traps. The language's policy is `Wraps`. So the doc describes a branch the language does not take, and the reader must check `PLAIN_OPERATOR` to learn that `can_trap()` is `false` for every plain operation. The `ArithOverflow::PLAIN_OPERATOR` doc says so, but two lines away from the `can_trap` doc nothing says it.
- Do this instead: add "Under the language's plain-operator policy (`ArithOverflow::PLAIN_OPERATOR`) this is `false` for a plain operation: the answer matters only to a caller that asks under another policy, which is the test door." If item 14 is done, this doc goes with the `_under` family.
- Kind: DOC
- Size: FIXUP
- Checked: arith.rs 45-66, 170-216. Certainty 85%.

### 24. A helper with one caller and a name that does not say what it returns: `arguments_whose_text_is_in`, `admits_by_address_arrays`, `aggregate_literal_parts`.
- Where: crates/2-sema/axle_sema_facts/src/ownership/retention/aliases.rs:123 (`arguments_whose_text_is_in`, one caller at crates/2-sema/axle_sema_passes/src/hir_analyses/memory/ffi_string_ownership/disqualify.rs:116); crates/0-base/axle_hir/src/program/model/functions/function_methods.rs:299 (`admits_by_address_arrays`, one caller at crates/2-sema/axle_sema_passes/src/hir_passes/dispatch/param_passing/stamp.rs:102); crates/0-base/axle_hir/src/expr/places/field_leaves.rs (`aggregate_literal_parts`, one caller, inside `values_put_in_place`).
- What is rotten: three functions were each added for one fix, and each keeps a name that describes its mechanism, not the question it answers. `arguments_whose_text_is_in` asks "which call arguments carry the value's text", and the word "text" means nothing to a reader who does not know the FFI string disqualifier. `admits_by_address_arrays` is "may this function take a `mut T[N]` by address", and the doc (function_methods.rs:296-299) is the only place that says so.
- Do this instead: `carried_argument_values(value)` in the aliases impl (the aliases walk owns it), `takes_fixed_arrays_by_address` on the function (renamed to the language's words). Fold `aggregate_literal_parts` into its single caller, which is a FIXUP.
- Kind: WORDING / UNREADABLE (helper with a single caller)
- Size: FIXUP for the fold, OWN COMMIT for the renames
- Checked: the three definitions and their callers (grep above); function_methods.rs 286-302. Certainty 80%.

### 25. Dead branch on the trait arm: `directly_owned_user`'s doc contradicts the trait arm of `sole_owned_class_id` in the same file.
- See finding 7; kept separate only because it is the place a reviewer will look. Where: ownership.rs:26-40 vs ownership.rs:58-66. Size: part of the finding 7 commit.

---

### Searches run

findery (about 22 queries, intents similar/divergence/usage/review/symbol and duplicates on axle_hir values, places, query/places): "names no storage addressed walk"; "inert value type pointer field"; "owned class of an own slot trait object"; "leaves through branching constructs"; "FieldChain holders root local"; "bounds check elision lowering interval"; "copy shape bitwise field by field"; "is_value_type bare nullable peel"; "trivial struct types destructor"; "PLAIN_OPERATOR policy under"; "ReleaseOwner variants ownership engine"; "holds a resource Ptr"; "store_shape wildcard Unbounded"; "ArenaRewind"; "Premises owns_nothing literal takeover"; "escape carried locals"; "place_steps fold"; "hand-rolled field chain walk"; "bounds policy at lowering duplicate"; "HirAccessor bound_field"; duplicates over axle_hir values/places/query/places.

git grep (about 40): `fn` definitions and callers of every name in findings 1-25; `place_steps()`, `value_leaves*`, `local_leaves`, `locals_chosen`, `owns_nothing`, `is_inert_value*`, `names_no_storage`, `store_holds_nothing`, `sole_owned_class_id`, `directly_owned_user`, `owned_object_class`, `_under(`, `PLAIN_OPERATOR`, `PlainOverflow::Traps|Wraps`, `adopt_*`, `ArenaRewind`, `wildcard_enum_match_arm` (62), `fn names_`, panic-family sites (checked each hit against the `#[cfg(test)]` line: all in tests), long lines (only comments and box diagrams), `.bound_field(`, `is_value_type`, `trivial_struct_types`, `holds_a_resource`, and `axle_hir` imports from `axle_sema_ownership` (none), HIR names in `axle_sema_kernel` (none; `vectorize` is language-agnostic, checked by its `//!`).

### Files of the slice I did NOT read in full

- All 454 files of part-3.diff except the ones named in the findings; I did not read the diff hunk by hunk.
- Not opened at all: axle_hir_exports (schema/mod.rs, function_export.rs), axle_common (abi/*, limits.rs), axle_diagnostics (source.rs), axle_interval, axle_ast (const_int.rs, the parser-side pieces of crates/1-frontend: axle_lexer, axle_parser, operator.rs), axle_sema_core error/msg/*.rs and assignability/*.rs, axle_sema_decisions (blocker/all.rs, blocker/repair.rs, blocker/classify.rs, entry/subject.rs), axle_sema_kernel (dataflow/worklist/sets.rs, dataflow/mod.rs, graph/structured.rs, induction/*, relational/*), axle_sema_facts (call/*, loops/canon.rs, place/addr_taken.rs, place/counts.rs, place/induction.rs, int/bounded_slots.rs, ownership/huge_tier.rs, ownership/values/*), axle_sema_ownership (final_release/*, exits/frames.rs, reach.rs, sharing.rs), axle_sema_lowering (most of hir_builder/*: type_def, stdlib_class/instantiate/*, narrowing/*, pre_passes/*, expr/ctrl/*, expr/dispatch/*), and every test module.
- Not opened: query/flow/*, query/locals/*, expr/memory/* (beyond names), stmt/effects/*, program/query/*, pretty/*.
- The uncommitted files named in the brief (own_arg_temps, returned_choice, arm_ends, control.rs, binders.rs) were out of my slice or not read.

### Verdict overlap check

Checked against R8/R9/R10 names: finding 2's Nullable part is rev10 3#2 (already known; I add only the escape doc contradiction and the four-way spelling). Finding 17 touches rev8 6#2 only by name; it is about deciders, not constant folders. Finding 22 is not in any verdict. The rest were not listed in any of the three verdict files as far as I can read them.
