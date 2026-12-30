# Report 3b, part-3 re-read (reviewer N=3, branch fix/perf-and-leaks, base 068a26272b)

Read-only. No cargo, no build, no program run, no repo edit. Only the branch's
own hunks are reported as new; base faults are in the last section.

## Settlement of finding 1 (from report-3)

Claim: `carried_locals` in `crates/2-sema/axle_sema_facts/src/place/escape.rs`
(173-200) returns early when `facts.owns_nothing(ty)` holds. The production
predicate is `is_inert_value_ty` (`crates/0-base/axle_hir/src/program/model/value_types/owned_resource.rs:24-35`),
and `field_type_is_inert` (124-154) treats every non-owning scalar, `Ptr`
included, as inert. So a struct whose only field is a raw pointer is "owns
nothing", and the escape closure never sees the locals it carries.

Program that reaches the missing edge (reasoned from the parser, the cast
table in `crates/0-base/axle_hir_core/src/cast_between.rs:22-70` and the FFI
doc; NOT executed):

```axle
struct View { p : ptr<i64> }

fn make() : View {
    let a : i64[] = new i64[4];
    unsafe { return View { p: a as ptr<i64> }; }
}
```

Reading: `a as ptr<i64>` is `CastKind::Reinterpret` (dynamic array to ptr, the
seam under `unsafe`; `cast_between.rs` line ~52). The returned literal is
`StorageOrigin::Cast`, which `provenance_of` maps to `EXISTING`, so no
escape of `a` is recorded through the literal, and the early return drops the
`View` type from the carried-locals scan.

Verdict: the edge is real by reading. Whether it dangles depends on whether
`new i64[4]` is promoted to the frame (constant count under the stack
threshold; I did not verify the router). Finding 1 stays, with the program
above as the repro to run later under `--alloc-stats` and `--emit=hir`. Not run.

## New findings (branch-written or branch-changed)

Format: Where / What is rotten / Why it will hurt / Do this instead / Kind / Size / Checked.

### N1. Dangling-pointer edge: inert predicate admits raw pointers (settles report-3 #1)
- Where: `crates/2-sema/axle_sema_facts/src/place/escape.rs:173-200`; `crates/0-base/axle_hir/src/program/model/value_types/owned_resource.rs:124-154`.
- Rotten: a struct holding `ptr<T>` is "owns nothing"; the escape scan stops there. The doc on `FrameFacts` ("carries no pointer out") is false for this shape.
- Hurts: a frame buffer returned through a raw pointer field is freed or reused under the caller. Silent, no diagnostic.
- Instead: `carried_locals` must not consult an "owns nothing" answer; ask "can this type hold any address" (`names_no_storage`, which already sees `Ptr` as `Object`). Keep the inert predicate for release decisions only. Add the repro as a `compile_fail` or an alloc-balance sample.
- Kind: BUG. Size: S. Checked: read by hunk and by reasoning; program not run.

### N2. `DtorIndex::build` runs about ten times per compilation
- Where: `crates/0-base/axle_hir/src/query/lookup/indices.rs:63` (new field `destructors`); `crates/2-sema/axle_sema_facts/src/call/graph/from_hir.rs:115`; `crates/2-sema/axle_sema_passes/src/hir_analyses/effects/termination/compute.rs:23`; `.../hir_analyses/memory/enum_teardown.rs:22`; `.../memory/join_release.rs:36`; `crates/2-sema/axle_sema_passes/src/hir_passes/reach/type_edges.rs:70`; `crates/2-sema/axle_sema_facts/src/call/resolution/released.rs:244` (test).
- Rotten: one derivation, rebuilt per pass, with a `debug_assert` as the only check of its uniqueness. The branch added `TypeIndices.destructors` and the `released` walker, which each build it again.
- Hurts: compile time (the branch's own subject is perf) and a second writer of a fact that other readers want identical.
- Instead: one `DtorIndex` built once and carried in the program's frozen tables (or the `TypeIndices` the passes already read); passes take `&DtorIndex`.
- Kind: PERF / SSOT. Size: M. Checked: findery duplicates and grep of `DtorIndex::build`.

### N3. Wildcard arms on `HirExprKind`, waived by `allow`, in new code
- Where: `crates/0-base/axle_hir/src/expr/values/shifted_width.rs` (`is_constant_within`, `holds_a_shift`, `retype_integer_constant`, three `#[allow(clippy::wildcard_enum_match_arm)]`); `expr/places/field_leaves.rs` (`aggregate_literal_parts`); `expr/places/place_root.rs` (`HirExprKind::named_binding`, `_ => None`); `expr/places/projection_root.rs` (`as_index_mut`); `expr/places/handle_read_through.rs` (`read_from_mut`); `crates/2-sema/axle_sema_facts/src/ownership/param/store_away/unfollowed.rs` (`visit_expr`, `_ => match expr.allocation_ctor_fid()`, no waiver at all).
- Rotten: CONV-003 and rule 5 say no `_` arm on HIR dispatch; the `allow` attribute is the waiver, applied where the author wanted the answer "false" for twenty variants. Adding a variant now compiles silently and answers "not constant", "not a shift", "not a binding".
- Hurts: a new variant that reads a binding or a constant is treated as opaque; the bug appears as a missed bounds or ownership proof, far from the cause.
- Instead: name each variant, or, for a predicate over a closed set, derive it from one `match` with an explicit list (as `buffer_fill.rs` and `provenance_of` already do). Delete the `allow`s the branch added.
- Kind: CONV violation. Size: M. Checked: read by hunk.

### N4. Four vocabularies for "release of a value nobody consumes"
- Where: `crates/0-base/axle_hir_core/src/verdict/memory/release/value_release.rs` (`ValueRelease`, `UnconsumedArray`); `crates/0-base/axle_hir_core/src/verdict/control/launch.rs:122-141` (`DiscardedRelease`, plus `impl From<ValueRelease> for DiscardedRelease`); `HandedRelease` (in `verdict/memory/release/handed_release.rs`); `release/release_shape.rs` (`ReleaseShape`, which repeats `ArrayElementCleanup` and `SlotDropKind` cases).
- Rotten: the branch added `ValueRelease` beside `HandedRelease` and `DiscardedRelease`, then bridged them with a `From` shim instead of collapsing them. The doc of `DiscardedRelease` says "one of the two, so a value released both ways cannot be written down", while the same concept now has three enums.
- Hurts: a new release kind has to be added in three enums and the shim; they will drift, which is the exact failure the doc claims to prevent.
- Instead: one `ValueRelease` (or one `Release` enum) for the runtime-facing shape; `DiscardedRelease` and `HandedRelease` become views or go.
- Kind: REDUNDANCY / one owner. Size: M. Checked: findery usage (`HandedRelease DiscardedRelease ValueRelease`), read by hunk.

### N5. Blocker/Subject catalogues: hand-counted arrays and successor chains
- Where: `crates/2-sema/axle_sema_decisions/src/blocker/all.rs:6` (`pub const ALL: [Blocker; 187]`), `:275` (`Subject::ALL: [Subject; 39]`), plus `declared_after` (`all.rs:208-237`), and `blocker/repair.rs` (`Blocker::X => Some(Blocker::Y)` successor match, new arms e.g. `FloatModesDiffer => Some(EscapesFrame)`).
- Rotten: the declaration order lives in three places (the enum, the `ALL` array, the successor match); the branch inserted new variants in the middle of `ALL` and wrote the successor chain by hand. The length literal is kept right only by the compiler's array length check.
- Hurts: "in declaration order" is no longer a property anyone can read; `declared_after` and `ALL` can answer different successors.
- Instead: derive the order from one table (variant plus text in one row) or generate `ALL` from the enum with a macro; drop the successor chain and use `ALL` as the single order.
- Kind: SSOT. Size: M. Checked: findery usage (`Blocker ALL array successor`), grep of the new arms.

### N6. Place walks rebuilt in four crates, with a fresh `FieldChain` and `RootedField`
- Where: `crates/0-base/axle_hir/src/query/places/place.rs` (`Place::read_through`); `crates/0-base/axle_hir/src/query/places/field_chain.rs`; `crates/2-sema/axle_sema_facts/src/place/receiver.rs` (`FieldHolder`, `RootedField` — new in the branch); `crates/2-sema/axle_sema_passes/src/hir_checks/ownership/flow/field_chain.rs` (second `FieldChain`); `crates/0-base/axle_hir/src/expr/places/handle_read_through.rs` (`read_from_mut` re-derives `place_step`).
- Rotten: the branch's own doc in `receiver.rs` says a read and its store "must agree on what counts as a wrapper", which is exactly why one walk must exist; the branch added a third walk beside two others.
- Hurts: a wrapper added to one walk and not the other splits the verdicts silently (the author's own warning).
- Instead: `Place` in axle_hir is the one key; `RootedField` becomes `Place` with a field list; `read_from_mut` uses `place_step`.
- Kind: DUPLICATION. Size: L. Checked: findery similar/divergence, read by hunk.

### N7. Bare-binding readers: six doors for one question
- Where: `Binding::named_by` and `HirExprKind::named_binding` (`place_root.rs`); `HirExpr::reads_whole_binding` (`expr/values/pure_leaf.rs`); `reads_local_under_casts` (same file); `reads_binding_where` (`local_collect.rs`); `HirExpr::local_leaves` and `peel_to_local` (`field_leaves.rs`).
- Rotten: "which bare name does this read" is answered by six methods whose overlap (peel casts, peel transparent, through `Probe`) differs per door. A reader cannot tell which to call.
- Hurts: the next author adds a seventh.
- Instead: one `fn binding(&self) -> Option<Binding>` with the wrapper set named once; callers ask that.
- Kind: API proliferation. Size: M. Checked: read by hunk.

### N8. Three `any_*` walks copied, and two `locals_mentioned` copies
- Where: `crates/0-base/axle_hir/src/query/flow/search.rs` (`any_node`, `any_expr`, `any_stmt` in three impls, identical bodies); `crates/0-base/axle_hir/src/query/locals/local_mentions.rs` (`locals_mentioned` and `mentions_local` in `HirExpr` and `HirStmt`, identical bodies).
- Rotten: the same ten lines written three times, the same closure written twice.
- Instead: a trait `Walk` with the three methods as default methods; the mention collector takes a generic `FnMut` once.
- Kind: DUPLICATION (FIXUP). Size: S. Checked: findery duplicates (search.rs group 0.97-0.99).

### N9. `StorageProvenance` has four overlapping predicates that disagree on `ChosenBuffer`
- Where: `crates/2-sema/axle_sema_ownership/src/provenance.rs`: `made_here` (160-168) excludes `Made(ChosenBuffer)`; `owes_a_release` (~180) = `made_here || HandedOver`; `moves_in` (~200) = `owes || Nothing`; `becomes_a_part` (~210) = `is_given_up() || Static || Nothing`, and `is_given_up` includes every `Made`.
- Rotten: a chosen buffer is "not made here" and "becomes a part"; the doc on `becomes_a_part` says so, but the reader has to compare four matches by hand. `made_here` is `pub`, so a caller may use it as the release test.
- Instead: one `enum ReleaseReading` returned by one method, or rename `made_here` to say it excludes chosen buffers.
- Kind: NAMING / one answer. Size: S. Checked: findery usage, read by hunk.

### N10. Tuples as returned values
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/leaves/scoped_path.rs` (`payload_enum_variant` returns `(VariantIndex, i128, usize, String)`); `expr/mem/...` `bind_receiver` in `expr/dispatch/calls/method/safe_nav.rs` (`(LocalId, HirStmt, SafeNavRecv)`); `crates/0-base/axle_hir/src/expr/predicates.rs` (`stored_into_local -> Option<(LocalId, &HirExpr)>`).
- Rotten: CONV-014 says a group that travels together is a named struct. The branch added two of these.
- Instead: `VariantSite { index, discriminant, arity, enum_name }`, `SafeNavBinding`, `LocalStore { local, value }`.
- Kind: CONV. Size: S. Checked: read by hunk.

### N11. Ids minted by hand, in three places, with three constructors for `FieldIndex`
- Where: `MethodId::at(methods.len())` in `stdlib_class/instantiate/when_materialise.rs` (`append_instance_method`), `stdlib_class/synthesize.rs` (`MethodId::at(method_ids.len())`), `stdlib_class/register_methods.rs` (same); `FieldIndex::new`, `FieldIndex::at`, `FieldIndex::numbered` used side by side (`fuse_entries/mod.rs`, `expr/memory/owned_value`, tests).
- Rotten: the region's rule is "ids from allocators"; the branch mints method slots as `len()` in three functions, and mixes `new(n)` with `at(i)` for the same kind of value. `FieldIndex::new(0)` appears in test fixtures and production (`Half::field_index`).
- Hurts: two call sites that compute `len()` before a push can disagree if a fourth appears; a `FieldIndex::new` on a computed position bypasses the numbered walk.
- Instead: one `push_method(&mut Vec<FunctionId>) -> MethodId` door; one constructor for positions from a walk, `new` reserved for literal constants.
- Kind: CONV-016 / one door. Size: S. Checked: findery divergence, read by hunk.

### N12. Context threaded through six free functions
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/build.rs` (`owned_string_fields` into `Cut`), `element_reclaim.rs` (`insert_reclaim_and_mark_moves`, `resolve_slot_releases`, `ReclaimWalker`, `ResolveWalker`), `element_ownership.rs` and `slot_ownership.rs` (`classify(elem, receiver, owned_string_fields, trait_ids)`, `cleanup(...)`, `backs_owned_strings`).
- Rotten: `owned_string_fields: &HashSet<FieldIndex>` and `trait_ids` are passed unchanged through six layers; CONV-041 says threaded context is the receiver of a method.
- Instead: one `ElementContext { owned_string_fields, trait_ids }` owned by the instantiation, with `classify` a method on it.
- Kind: CONV-041. Size: M. Checked: read by hunk.

### N13. A returned value dropped for its side effect
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/build.rs` (`note_reuse`): `Rebinding::of_template(ctx, owner, &self.resolved_args, self.span);` with the result discarded; `Rebinding::of_template` instantiates abstract classes as a side effect.
- Rotten: a function whose value is thrown away, with its work relied on; nothing in the signature says so.
- Instead: a named method `instantiate_abstract_uses(ctx, owner, args, span)` returning `()`, or `#[must_use]` on `Rebinding::of_template` and a use of its value.
- Kind: CONV (side effect hidden). Size: S. Checked: read by hunk.

### N14. Literal-width `adopt_*` family: bool outcomes dropped, one policy split by hand
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/binary/mod.rs:62-69` (`adopt_shift_beside`: `match … { … };`, the bool from `adopt_shifted_width` is discarded, the function returns `()`); `:92-117` (`adopt_float_literal_width`, `adopt_shifted_literal_width` called twice in two siblings); `expr/leaves/literals.rs` (`adopt_literal_type`, `adopt_float_literal_width`, `adopt_exact_float_literal_width`); `crates/0-base/axle_hir/src/expr/values/float_width.rs:70`; `shifted_width.rs:27`.
- Rotten: the adoption result, the only thing saying whether a literal was retyped, is thrown away at `adopt_shift_beside`; four near-identical adopt functions cover two numeric worlds (the join-kind mapping was read, not run).
- Hurts: a shift beside a mismatched-signedness operand keeps its literal at the wrong width silently; `#[must_use]` would have caught the dropped bool.
- Instead: one `adopt_width(&mut self, target, reading: LiteralReading) -> Adoption` with `#[must_use]`, one call site per join.
- Kind: DUPLICATION + dropped refusal. Size: M. Checked: findery similar/divergence, read by hunk.

### N15. Predicates that emit diagnostics and clones made to dodge ownership
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method.rs`: `refuses_receiver` (emits `method_on_nullable_receiver` on one branch and answers `true` on two); `undeclared_method_call` (`user_args.clone()` passed to `fn_field_call`, then `user_args` used again on the fallback path).
- Rotten: a name that says "refuses" hides an error emission; a whole argument vector is cloned so one path can take it and the other can still use it.
- Instead: `receiver_refusal(...) -> Option<HirExpr>` (the error node itself); `fn_field_call` takes `&[HirExpr]` and clones only the one argument it keeps.
- Kind: NAMING / G-1. Size: S. Checked: read by hunk.

### N16. The `substitute` test passes whichever way it goes
- Where: `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/instantiate/subst.rs` (test `test_substitute_type_param_out_of_range_yields_error`, `panic::catch_unwind`, "Accept either").
- Rotten: a test that is green on the release path and on the debug path is green on broken code (doctrine, section 7).
- Instead: `cfg(debug_assertions)`-gated assertion for the panic, and an assertion that the release value is `HirType::Error`, each on its own build profile.
- Kind: TEST. Size: S. Checked: read by hunk.

### N17. Schema churn: versions 108 to 110 in one branch, each a shape change
- Where: `crates/0-base/axle_hir_exports/METADATA_VERSIONS.md` (entries 108, 109, 110 added), `crates/0-base/axle_hir_exports/src/schema/mod.rs:` `CURRENT_SCHEMA_VERSION = 110`.
- Rotten: three bumps for a branch that is one subject. These are the piled corrections the coordinator named: the blob shape moved three times for work that should be recommitted as one change.
- Instead: at recommit, collapse to one bump and one entry that lists the shape changes; the intermediate versions never shipped and need no entry.
- Kind: PROCESS (recommit). Size: S. Checked: read by hunk.

### N18. `int_eval.rs` narrates a past bug in its module doc, and the file moved
- Where: `crates/2-sema/axle_sema_core/src/int_eval.rs:1-18` (`let x : i8 = 100 + 100;` "is silently truncating even though sema can prove ..."); the file replaces `int_eval/mod.rs` (574 lines removed) and `int_eval/limits.rs` (124 removed).
- Rotten: CONV-031 bans narration of how the code evolved; the module doc is a bug report in the present tense. The move from `int_eval/mod.rs` to `int_eval.rs` also breaks the folder rule in CONV-018 (the sibling form is recorded only once).
- Instead: state the invariant ("a literal the slot cannot hold is refused by its width"); drop the example; keep the module at `int_eval/mod.rs` if the folder is kept.
- Kind: CONV-031, CONV-018. Size: S. Checked: read by hunk, `git show` of base.

### N19. Comment and doc damage from the branch's edits
- `crates/0-base/axle_common/src/abi/symbol.rs:377`: `// /\`axle_current_exception_class_id\` feed the catch dispatch;` (stray slash, sentence split across the wrong comment).
- `crates/0-base/axle_common/src/abi/mod.rs` (SLOT_DROP_ARRAY doc): "See [`SLOT_DROP_NONE`] — an owned dynamic `T[]`, in a frame slot or as a result. Its release is" then the sentence continues on a line that starts with "not one primitive", the paragraph is glued to the previous variant's doc.
- `crates/0-base/axle_hir/src/expr/places/projection_root.rs` (`names_a_stable_slot`): "the array is a bare local or parameter, or a" followed by an empty doc line; the second half of the sentence is missing.
- `crates/0-base/axle_hir/src/query/memory/...` and `crates/0-base/axle_hir/src/expr/memory/literal_block.rs`: `literal_block.rs` holds a buffer-fill and block-tail classifier (`fills_a_buffer_it_allocated`, `elements_of_a_new_buffer`, `stored_local`); the name says a literal, the content says a buffer.
- `crates/2-sema/axle_sema_facts/src/ownership/values/escape.rs` module doc and `ownership/mod.rs` list: "a bare local rebind stays scoped" written as a parenthetical inside a sentence that breaks mid-clause.
- Kind: DOC / NAMING. Size: S each. Checked: read by hunk.

### N20. Two conventions for "table indexed by position" in one folder
- Where: `crates/2-sema/axle_sema_facts/src/call/graph/param_index.rs` (`function_node` is "a position, not a FunctionId ... the two agree because ids are minted densely"); `crates/2-sema/axle_sema_facts/src/call/writes.rs` (indexed by position in `program.functions`, "never by FunctionId"); `crates/2-sema/axle_sema_facts/src/ownership/param/store_away.rs` (`index.of(fid, param)` takes a `FunctionId`).
- Rotten: two readers of one table use two keys, joined by an invariant (dense ids) that is only in a comment.
- Instead: `FunctionIndex` newtype with `from_id` and `position`, the only conversion.
- Kind: CONV-016. Size: S. Checked: read by hunk.

### N21. Asymmetric defaults for one question
- Where: `crates/2-sema/axle_sema_facts/src/ownership/retention/stored_types.rs`: `names_value_type` uses `.unwrap_or(true)` and `names_inert_value_type` uses `.unwrap_or(false)`, the doc says both lean the conservative way.
- Rotten: two defaults answer the same question in opposite directions; the doc's "conservative" holds for one of them only. The branch added `plain_value_types` next to them with no default at all.
- Instead: one doc line per default, stating which way it errs and why.
- Kind: DOC / correctness-direction. Size: S. Checked: read by hunk.

### N22. Two walks for one fact, gated by a third condition
- Where: `crates/2-sema/axle_sema_facts/src/ownership/param/store_away.rs` (`keeps_of` runs `walk_hir_block` then, only `if f.params.iter().any(owned)`, a second walk `UnfollowedUses`).
- Rotten: the unfollowed rung depends on whether any parameter is owned; the second walk is a separate mechanism reading what the first recorded.
- Instead: one walk that records both, or a documented reason the gate is an optimisation (then state it).
- Kind: MECHANISM. Size: M. Checked: read by hunk.

### N23. `T[N]` exemption applied twice, by hand
- Where: `crates/2-sema/axle_sema_facts/src/place/counts.rs` (the `is_static_array` removal loop on `rebound_params` and the same on `rebound` for locals).
- Instead: one function `without_static_arrays(ids, ty_of)` or the rule stated once in the type.
- Kind: DUPLICATION (FIXUP). Size: S. Checked: read by hunk.

### N24. `ReleasedBodies` built in two places
- Where: `crates/2-sema/axle_sema_facts/src/call/graph/from_hir.rs` (struct literal `ReleasedBodies { program, destructors: &dtors }`) and `call/suspending/site_wait.rs` (`fn released(&self, program)`).
- Instead: one constructor, used by both. Kind: DUPLICATION (FIXUP). Size: S. Checked: read by hunk.

### N25. `ReleaseShape::is_enum` documents a soundness condition the name does not carry
- Where: `crates/0-base/axle_hir_core/src/verdict/memory/release/release_shape.rs` (`is_enum`: "true for the shape whose release is only sound when the program proves the payload has no second holder"). Callers: `drop_insertion/fields/field_plan.rs:177,188`.
- Instead: the condition belongs to the caller's question; name the predicate for what it tests (`is_enum_teardown`) and state the proof obligation at the call.
- Kind: NAMING. Size: S. Checked: grep of callers, read by hunk.

### N26. Tests that check the same thing with a `_ =>`-free exhaustive table and a manual list
- Where: `crates/0-base/axle_hir/src/query/carried_float_mode.rs` — `computes_a_float` is a free function over `HirExpr` with a ~90-variant `=> false` list (the fourth exhaustive `HirExprKind` table on this path). Same family as N3.
- Instead: a `HirExprKind::is_float_producing` method beside the enum, or the `Probe` walk with explicit arms.
- Kind: CONV-041 / duplication. Size: M. Checked: read by hunk.

### N27. Smaller CONV items (one line each)
- `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/method.rs` (`ReceiverKind::of`): `.and_then(|id| Some((id, ctx.program.try_type_def(id)?)))`, use `.and_then(|id| ctx.program.try_type_def(id).map(|d| (id, d)))`.
- `method.rs`: `CalledMethod` destructured in four functions; pass the fields the function uses.
- `crates/2-sema/axle_sema_lowering/src/hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/convert.rs`: `use super::{make_vec_call, LowerCtx, SemanticError};` takes crate types through a sibling's private imports; import from `crate::hir_builder::ctx` and `crate::error`.
- `crates/2-sema/axle_sema_facts/src/ownership/param/store_away/...`: `is_a_slot` duplicates the `peel_transparent` match of `collect_slots`.
- `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/when_materialise.rs` doc still explains the `MethodId::new(0)` aliasing that the code no longer does; delete the stale part.
- `crates/2-sema/axle_sema_lowering/src/hir_builder/stdlib_class/register.rs` test uses `MethodId::new(0)` for a fixture, the exact value the production comment forbids.

## Files read

Read in full: none. I did not open any whole file. Reading was by hunk (the
production hunks of part-3.diff, filtered to the added or changed lines, with
test hunks skipped), plus targeted `git show` and `git grep` on base for the
claims above.

Read by hunk, every production hunk:
- `axle_sema_facts`: `call/**` (released.rs, resolve.rs, trait_rows.rs, site_wait.rs, from_hir.rs, sites.rs, edge.rs, param_index.rs, writes.rs, suspending/*, resolution/mod.rs), `ownership/**` (provenance.rs, retention/*, param/keep.rs, param/store_away*, param/capture/*, values/*, locals/*, huge_tier.rs, rc.rs, strings.rs, escape.rs), `place/**` (escape.rs, receiver.rs, counts.rs, addr_taken.rs, index.rs, induction.rs, result_sources.rs, storage_names.rs), `int/**`, `loops/**`, `cfg/unwind.rs`. Whole-file read: none.
- `axle_sema_ownership`: provenance.rs, final_release/mod.rs, final_release/standing.rs, reach.rs (all hunks).
- `axle_sema_decisions`: blocker/all.rs (list and successor chain); blocker/classify.rs, repair.rs, kind.rs, entry/subject.rs, recorder.rs only as grep excerpts. Not read: recorder internals, classify bodies beyond the grep.
- `axle_sema_core`: int_eval.rs (production part), assignability/rules.rs, error/code.rs, error/diag.rs, transform.rs; error/msg/* and assignability/mod.rs only by file list.
- `axle_hir/src/query/**`: every hunk; variant tables skipped.
- `axle_hir/src/expr/**`: every hunk; variant tables skipped.
- `axle_hir_core/src/verdict/**`: every hunk (release/*, control/launch.rs, access/len_source.rs, frame_drop.rs).
- `axle_hir_exports/**`: schema/mod.rs, function_export.rs, type_ref.rs, exports.rs, METADATA_VERSIONS.md (the new entries).
- `axle_common/**`: abi/mod.rs, symbol.rs, llvm_md.rs, runtime_env.rs, runtime_fn/catalogue.rs by hunk.
- `axle_sema_lowering`:
  - `stdlib_class/instantiate/**`: every production hunk (fuse_entries, when_materialise, subst, free_fn, rebinding, bounds, element_reclaim, rewrite, element_ownership, verify, mod, build, queries, method_clone, args, slot_ownership, respecialise, match_type_fold, body_subst, table_rebuild).
  - `expr/dispatch/**` and `expr/mem/**`: every hunk, changed lines only (method.rs, safe_nav.rs, enum_ctor.rs, struct_literal.rs, allocation.rs, array_repeat.rs, value_gestures/*, trait_dispatch.rs, trait_fallback.rs, trait_box/synth.rs, args/*, finish.rs, free_function.rs, ctor_check.rs, word_access.rs, vector_builtins, concurrency.rs, collections.rs).
  - `expr/access_grp`, `expr/ctrl`, `expr/binary`, `expr/leaves`, `stmt/*`, `bounds/*`, `ctx/generics.rs`: changed lines only.
  - `stdlib_class/register.rs`, `generic_template.rs`, `synthesize.rs`, `abstract_instances.rs`, `register_methods.rs`, `synthesize_struct.rs`, `type_ref.rs`: changed lines only.
  - `narrowing/null_scope.rs`, `type_scope.rs`, `null_propagate.rs`, `type_propagate.rs`: changed lines only.

Not opened (in the requested folders):
- `axle_sema_lowering`: `type_def/*` (layout, enum_, class, class_inherit), `pre_passes/*`, `coerce/*`, `assignment/*`, `scope.rs`, `ctx/scope_doors.rs`, `ctx/lower_ctx.rs`, `types/*`, `expr/leaves/identifier.rs` beyond the named-binding change, `expr/ctrl/match_expr/*` beyond the hunks, the `stdlib_class/instantiate/element_reclaim.rs` body beyond its hunks.
- `axle_sema_decisions`: classify.rs and recorder.rs bodies, entry/subject.rs body.
- `axle_sema_core`: error/msg/* bodies, int_eval test module.
- `axle_sema_kernel`: not in the requested slice for this pass; not opened.
- Every `#[cfg(test)]` module in the slice: skipped by design (a test hunk was read only where it asserted something new).

## Base faults (one line each; not introduced by this branch)

- `expr/memory`/`verdict`: `enum_payload_release` answers `None` for `Nullable(_)` without peeling; an enum payload `T | null` owing a release may leak (reads as base behaviour, `git show 068a26272b:crates/0-base/axle_hir_core/src/ty/classify/ownership.rs` line ~318 has the same arm; unverified by run).
- `crates/0-base/axle_hir/src/expr/values/evaluation.rs:268-287`: `can_trap` doc says `+ - *` only, body also returns for `Div`/`Mod`.
- `crates/0-base/axle_hir/src/program/facts/accessor.rs:69-80` (`HirAccessor::bound_field`): zero callers.
- `crates/0-base/axle_hir/src/program/model/value_types/object_address.rs:60-73`: `names_no_storage` doc names `HirType::is_primitive_or_void`, body is different.
- `crates/2-sema/axle_sema_lowering/src/hir_builder/bounds/mod.rs:126-185`: doc cites `expr::collections::index_access` and `expr::lvalue::convert`, which do not exist.
- Two enums named `ArenaRewind` (`hir_passes/memory/escape/frame_confinement.rs:102-111` and `axle_sema_ownership/.../release.rs:68-71`, the latter `ReclaimingTier`).
- `STRING_FREE` defined in `crates/0-base/axle_common/src/abi/fn_name.rs:224` and `abi/symbol.rs:291` (identical values).
- `PRINTF_F_SPEC` and `EPRINTF_F_SPEC` in `abi/printf_spec.rs:42-46` and `96-100` (98% textual copy).
- `crates/2-sema/axle_sema_core/src/error/msg/flow.rs:13-25`: `break_outside_loop` and `continue_outside_loop` differ by one word.
- `crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/range/place.rs:63-112` and `bounds/mod.rs:1-29` near-duplicate docs.
- `value_children` and `value_children_mut` (`expr/values/value_children.rs`), 1.00 alike: a mutable twin written by copy.
- `ownership`: `names_no_storage` exists on `HirProgram` and on `OwnershipFacts`, with two bodies (report-3 #11).

## Five worst new findings

1. N1: the inert predicate admits raw pointers, so a struct holding `ptr<T>` stops the escape scan; repro program given above, not run.
2. N2: `DtorIndex::build` runs about ten times per compilation, with a `debug_assert` as its only check.
3. N3: wildcard arms on `HirExprKind` hidden behind `#[allow(clippy::wildcard_enum_match_arm)]` in new expr and sema code, against CONV-003.
4. N4: four vocabularies for the release of an unconsumed value (`ValueRelease`, `HandedRelease`, `DiscardedRelease`, `ReleaseShape`), bridged by a `From` shim.
5. N5: `Blocker::ALL` is a hand-counted array of 187 plus a hand-written successor chain; declaration order lives in three places.
