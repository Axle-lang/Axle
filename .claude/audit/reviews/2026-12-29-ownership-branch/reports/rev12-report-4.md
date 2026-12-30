# Hostile review N=4 — part-4 (sema ownership, facts, decisions, kernel, core, analyses)

Read-only. Nothing in the repository was changed. Confidence is stated per finding. Several findings are partial because the slice is 24,624 lines and I read the high-churn production files and used findery for the rest.

### 1. The final-exit checker says it refuses nothing, then files a refusal for a double release
- Where: crates/2-sema/axle_sema_passes/src/hir_checks/ownership/final_exit/mod.rs:82-108 (and its tests); final_exit/solve.rs:126-160 (`run`).
- What is rotten: the module doc says "It refuses nothing", yet `run` reports `Finding::ReleasedTwice` and the journal path files `Declined(Blocker::ReleasedTwice)`. A compiler-internal double release is therefore a journal line, not an error. Whether it is observable depends on recorder gating that I did not fully trace.
- Why it will hurt: a double free in the emitted program is turned into a note in a journal that nobody reads in a normal build. That is the exact failure the ledger exists to prevent.
- Do this instead: either make ReleasedTwice a typed internal error on the same path as `SemanticError`, or make the doc tell the truth. Pick one. Add a fixture that fails when the recorder is off.
- Kind: BUG
- Size: OWN COMMIT
- Checked: opened final_exit/solve.rs:126-160 and the mod.rs:82-108 summary; did not trace recorder gating. Certainty 60%.

### 2. Two evaluators disagree on `<<` over the same integer
- Where: crates/2-sema/axle_sema_core/src/int_eval.rs `apply_bit` (Shl wraps; test `test_apply_bit_shl_into_the_sign_bit_wraps_within_the_type`); crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/global_const_fold.rs:188-225 `shift` (exact product, refused past the type; test `test_shift_left_past_the_type_is_refused`). Third copy: global_const_eval.rs `shift_operands`.
- What is rotten: `1 << 31` over i32 wraps to the sign bit in one evaluator and is refused in another. The doc at docs/internal/sema/lowering/int-eval.md says the other evaluators are "separate on purpose" and also says "cannot come apart", which is false for `<<`.
- Why it will hurt: a `const` that folds to one value in a global and a different value in a local is a silent miscompile. This is also DUPLICATE: three evaluators of one operator table.
- Do this instead: one evaluator for the operator table in axle_hir (per the "HIR classifiers live in axle_hir" memory), with one shift policy. The shift policy must match the recorded surface decision (memory: overflowing const shift refused). If the decision is refusal, int_eval is the wrong one.
- Kind: DUPLICATE (with BUG on `<<`)
- Size: OWN COMMIT
- Checked: opened int_eval.rs in full and global_const_fold.rs:188-225; findery divergence query 34 and duplicates. Certainty 75%.

### 3. `int_eval::try_eval` and `eval_operand` end in `_ => None` and sit in the wrong crate
- Where: crates/2-sema/axle_sema_core/src/int_eval.rs (both match tails); the comment right above says the dispatch must be exhaustive.
- What is rotten: the match on HirExprKind has a wildcard, which CLAUDE.md rule 5 and CONV-003 forbid. Adding an HIR variant cannot break the build here, so a new arithmetic variant silently stops folding and nothing reports it. The file is an HIR evaluator in axle_sema_core, not in axle_hir.
- Why it will hurt: a new operator is a missed fold with no error. It is also the exact drift the "exhaustive dispatch" rule exists to stop.
- Do this instead: name every HirExprKind arm (the `None` answers spelled out), and move the file to axle_hir `query/` beside the other HIR classifiers. Test names need the `test_` prefix (CONV-032) to match the rest of the crate.
- Kind: LAYER / BUG-prone
- Size: OWN COMMIT
- Checked: opened int_eval.rs in full. Certainty 90%.

### 4. `StorageProvenance::of_parts` calls Counted and FrameResident parts "BorrowedPart"
- Where: crates/2-sema/axle_sema_ownership/src/provenance.rs (of_parts; `Unproven(BorrowedPart)` returned for `Counted | FrameResident | Unproven(_)`); test `test_one_part_that_is_not_given_up_refuses_the_whole` filters `!becomes_a_part()`.
- What is rotten: the reason name is a lie. A `Shared<T>` count and a frame-resident value are not borrowed. Anyone who reads the reason to decide what to tell the user is told the wrong story.
- Why it will hurt: a diagnostic or a repair line that says "borrowed" sends the user to fix a borrow that does not exist.
- Do this instead: separate reasons, one per cause, and assert the reason in the test, not only the refusal.
- Kind: WORDING / BUG-prone
- Size: FIXUP (if the reasons are not yet in a released commit) or OWN COMMIT
- Checked: opened provenance.rs in full (374 lines). Certainty 85%.

### 5. A choice of two Made parts widens to HandedOver, which changes `made_here`
- Where: crates/2-sema/axle_sema_ownership/src/provenance.rs `of_choices` / `or`: `(Made(_) | HandedOver, Made(_) | HandedOver) => HandedOver`.
- What is rotten: a choice of Made(Object) and Made(Value) becomes HandedOver, so `made_here()` answers false for it. `made_here` is read in drop_insertion/program/path_verdict.rs:161-172, ledger/origin.rs:132-140, and sole_use_temps.rs:139-149.
- Why it will hurt: a fresh value that both arms made is now treated as handed in, and the release is left to someone else. That is a leak candidate or a double release candidate, depending on the reader.
- Do this instead: a test with a choice of two made arms that asserts `made_here()` is true; if the widening is intended, document why in one line and fix the readers that need the answer.
- Kind: BUG (candidate)
- Size: OWN COMMIT
- Checked: opened provenance.rs; grep for made_here readers (findery query 4). Certainty 60%.

### 6. At least four answers to "is this storage fresh and owed?"
- Where: axle_sema_facts/src/ownership/provenance.rs (`Premises::provenance_of`, one match over StorageOrigin); axle_sema_passes/src/hir_passes/memory/drop_insertion/ledger/origin.rs (`origin_of_value`, answers Held/Acquired); path_verdict.rs (`is_a_value_owned_whole`); flag_candidates/scan/stored.rs (`owner_of_stored`); `branch_is_made_here`. Also `HirExpr::storage_origin` in axle_hir/src/expr/memory/storage_origin.rs, which is exhaustive and is the one that should win.
- What is rotten: five readers each derive the same fact with their own rules. The HIR exhaustive answer exists and is re-derived beside it.
- Why it will hurt: CONV-001 says codegen never re-derives and sema stamps once. Here sema re-derives the same answer in five places, and the answers already differ (see finding 5).
- Do this instead: one owner for provenance (axle_hir `storage_origin`, plus the one facts provenance that folds parts into a verdict). Delete the other four readers and call the owner.
- Kind: DUPLICATE / LAYER
- Size: OWN COMMIT (a refactor commit with its own guard)
- Checked: opened facts provenance.rs in full, storage_origin.rs, and grep results from findery queries 3, 15, 16. Certainty 80%.

### 7. `FinalReleases::make` returns a verdict nobody can drop safely, without `#[must_use]`
- Where: crates/2-sema/axle_sema_ownership/src/final_release/mod.rs (`make` returns `EndCheck`); its only production caller is final_exit/solve.rs:138.
- What is rotten: rule 12 says a refusal verdict is `#[must_use]`. `EndCheck::Leaked` is the one answer that files a leak, and `make` does not carry the attribute. `copy`/`clear` are fine; `make` is not.
- Why it will hurt: a future caller that drops `Leaked` compiles silently, and the leak is never reported.
- Do this instead: add `#[must_use = "..."]` on `make` (or on `EndCheck`).
- Kind: BUG-prone (rule 12)
- Size: FIXUP
- Checked: opened final_release/mod.rs to ~220 and grep (`git grep -n "\.make("` in final_exit). Certainty 80%.

### 8. `Standing::is_within` is a public function with no caller
- Where: crates/2-sema/axle_sema_ownership/src/final_release/standing.rs:86.
- What is rotten: `git grep -n "is_within" -- crates/2-sema/axle_sema_ownership` finds the definition at standing.rs:86 and the FinalReleases method at mod.rs:194; the only callers are in tests/tests.rs:131-132. The `Standing` method has no caller at all.
- Why it will hurt: dead public surface is read as a contract by the next author, who will build on it.
- Do this instead: delete `Standing::is_within` or make it private and used. The one that is used lives on FinalReleases.
- Kind: DUPLICATE / dead code
- Size: FIXUP
- Checked: git grep output above. Certainty 90%.

### 9. `FinalReleases` is a second double-release and leak engine beside the kernel ledger
- Where: crates/2-sema/axle_sema_ownership/src/final_release/mod.rs (`held`, `standings`, `make`, `release`, `join`); the kernel ReleaseLedger in axle_sema_ownership/src/ledger/*.rs.
- What is rotten: the module is documented as the layer that reads the finished body, but it re-implements exactly-once accounting (`Second`, `First`, `Unproven`, `Leaked`) that the ledger already answers with `Claim::Held` / `Granted` / `Unproven`. Two engines, two vocabularies, one question.
- Why it will hurt: when they disagree, nothing says which one is right. The ledger doc already says "a double free is unrepresentable"; FinalReleases says it is detected after the fact.
- Do this instead: one exactly-once engine in the kernel. FinalReleases becomes the walk that feeds it, or the ledger becomes the only answer.
- Kind: DUPLICATE / LAYER
- Size: OWN COMMIT
- Checked: opened final_release/mod.rs to ~220 and standing.rs in full; findery queries 2, 9, 22, and similar query 46. Certainty 60%.

### 10. `DtorIndex::build` is rebuilt in eight places, while axle_hir already holds one
- Where: axle_hir/src/query/lookup/indices.rs:63 (holds one); rebuilt at axle_sema_facts/src/call/graph/from_hir.rs:115, call/resolution/released.rs:244 (test), axle_sema_passes/src/hir_analyses/effects/termination/compute.rs:23, hir_analyses/memory/enum_teardown.rs:22, hir_analyses/memory/join_release.rs:36, hir_passes/reach/type_edges.rs:70; plus axle_hir/src/query/lookup/destructors.rs in tests.
- What is rotten: every pass builds its own destructor index over the whole program. That is a cost paid per pass and a second source of truth for "which class has a destructor".
- Why it will hurt: a pass that builds its index before a synthesised destructor is pushed sees a different class set from one that builds it after. The index is not frozen, so nothing says which one is current.
- Do this instead: one index on the program, built once after the destructor synthesis, read by every pass. Pass the reference in.
- Kind: DUPLICATE / LAYER
- Size: OWN COMMIT
- Checked: `git grep -n "DtorIndex::build" -- crates` (output above). Certainty 90% that the sites are real; 60% that the ordering bug is live.

### 11. `enum_payload_release` is one name for two meanings, and one caller applies it to a Future result
- Where: axle_hir_core/src/verdict/memory/release/enum_payload.rs:42 (HirType method, classifies a release shape); axle_sema_passes/src/hir_passes/memory/synth_destructors/field_cleanup.rs:254 (free fn that builds a statement); axle_sema_facts/src/call/resolution/released.rs:155 (`of_abandoned_result` calls the HirType method on a Future's result type).
- What is rotten: the same identifier names a classifier and a statement builder, and the Future caller reads "release of an enum payload" when it is a release of whatever the future yields.
- Why it will hurt: a reader who greps the name finds the wrong meaning first. The Future caller will drift the day the enum rule changes.
- Do this instead: rename the free fn to say it builds a cleanup statement (`enum_payload_cleanup_stmt` or the like), and name the Future path after the thing it classifies.
- Kind: WORDING / LAYER
- Size: FIXUP (rename) plus OWN COMMIT if the Future path changes
- Checked: `git grep -n "enum_payload_release" -- crates` (output above). Certainty 80%.

### 12. Relational `place_term` and `place_field` are the same function, copied
- Where: crates/2-sema/axle_sema_passes/src/hir_analyses/bounds/relational/invariant/place_inv.rs:22-28 (`place_term`); bounds/relational/graph/cfg/shape.rs:89-98 (`place_field`, same match, same arms).
- What is rotten: a Field-to-PlaceField translation written twice, with the same arms and the same fallback. The `place_field` doc says "Zero and any other term are unchanged", and `place_term` says nothing; they will diverge the first time someone adds a `Term` variant to one of them.
- Why it will hurt: a new term that needs translating is translated in one place and not the other, and the relational proof reads the untranslated term as a self-rooted fact.
- Do this instead: one function on `Term` (a method on the domain type that owns the answer), called from both sites.
- Kind: DUPLICATE
- Size: FIXUP (if the two are not in a released commit) or OWN COMMIT
- Checked: findery duplicates-by-intent query 47-ish (place_term similar), opened both lines. Certainty 90%.

### 13. The call graph used by inline expansion is not the call graph the cycle check uses
- Where: crates/2-sema/axle_sema_passes/src/hir_analyses/shared/inline_expansion.rs:100-143 (`direct_callees` plus a hand-rolled `Edges` HirVisit that counts only Function/Method targets). Its doc says "Same edge set [`super::call_graph`] builds its cycles from". call_graph.rs builds from `from_hir::build(EverySite, Opaque)` in axle_sema_facts/src/call/graph/from_hir.rs.
- What is rotten: the doc claims one edge set and the code builds another. If from_hir EverySite includes constructor and `new` edges, `expanded_sizes` and `over_budget` under-count callees, and the size budget is wrong in the permissive direction. Also `hir_passes/reach/reached.rs` has its own `Edges` struct (near-duplicate 0.87 with still_owned_tests `EdgesOf`).
- Why it will hurt: an inline budget that under-counts admits a body that blows the budget, and the reader is told the two graphs agree.
- Do this instead: one call graph from `from_hir::build` for every consumer; delete `direct_callees` and both hand-rolled `Edges`.
- Kind: DUPLICATE / BUG (candidate)
- Size: OWN COMMIT
- Checked: opened inline_expansion.rs:100-143 and grep of from_hir.rs (only the class name match at line 130 showed up on "Constructor", so the constructor-edge claim is NOT confirmed). Certainty 65% on the duplicate, 40% on the under-count.

### 14. Two answers to "released before the call returns", and two "inert" type tables
- Where: axle_sema_facts/src/ownership/retention/released.rs (`releases_arg`, body-based; `ConstructorArgument::released_by_constructor`, declared-based, `declared_own && body_keep == Nothing`); axle_sema_facts/src/ownership/retention.rs (`inert_value_types` via `program.is_inert_value_type`, `plain_value_types` via `names_no_storage`; both per-type tables, the second read in stored_types.rs:57-64 `addressed_by`).
- What is rotten: the same question answered two ways in one crate. The test `test_releases_arg_a_value_put_inside_another_is_not_known_dead` matches functions with `f.name.ends_with(method)`, which is loose and can match the wrong function.
- Why it will hurt: when a constructor and a method disagree about a released argument, which one the caller trusts depends on which path it took.
- Do this instead: one release answer keyed by the resolved function, and one per-type table. Use exact name matching in the test.
- Kind: DUPLICATE
- Size: OWN COMMIT
- Checked: opened released.rs in full and retention.rs diff 2300-2435; findery queries 1, 7, 9, 36. Certainty 55%.

### 15. `LiteralTakeover::owes_a_release` and `StorageProvenance::owes_a_release` share a name and mean different things
- Where: axle_sema_facts/src/ownership/provenance.rs:258-281 (`LiteralTakeover::owes_a_release`: a taken value or a counted field); axle_sema_ownership/src/provenance.rs (`StorageProvenance::owes_a_release`, a verdict per part).
- What is rotten: one word, two rules. A reader who reads one as the other gets the wrong release decision.
- Why it will hurt: the name is the only thing carrying the rule in each call site, and the rules differ on counted fields.
- Do this instead: `literal_owes_a_release` or a method on LiteralTakeover named for what it answers ("takes or counts"), and the other kept as is.
- Kind: WORDING
- Size: FIXUP
- Checked: opened provenance.rs in both crates. Certainty 70%.

### 16. The Blocker enum is a 188-entry hand list, and the repair class is read from a prose prefix
- Where: crates/2-sema/axle_sema_decisions/src/blocker/all.rs (`Blocker::ALL`, hand-maintained); blocker/classify.rs (`NO_ACTION_OPENING: &str = "nothing"` under cfg(test), `test_repair_class_agrees_with_how_the_repair_line_opens`); blocker/repair.rs (`what_would_unblock` strings).
- What is rotten: the repair class (DeadEnd or Premise) is tested by whether the prose starts with the word "nothing". Rewording a repair line flips a class, and the test then fails for a wording reason, not a logic reason. The ALL array is kept by hand, pinned only by a test.
- Why it will hurt: every new blocker is a new array entry, a new match arm, a new prose line and a new classification, and the enum keeps growing with corrections piled on corrections.
- Do this instead: the class is a field of the variant (a match on the blocker), not something read from its sentence. Generate ALL from one table, or make the enum-count test the only door.
- Kind: WORDING / size
- Size: OWN COMMIT
- Checked: opened blocker/all.rs, classify.rs and repair.rs tests (findery query 29 and test query 43 output). Certainty 70%.

### 17. `ExitFrames::register` and `register_in` take a missing frame as an error, but `innermost_entries` takes it as None
- Where: crates/2-sema/axle_sema_ownership/src/exits/frames.rs:140-152 and 246-250.
- What is rotten: the register path refuses with `ExitFault::NoOpenFrame` (good), but `innermost_entries` answers `None` for the same missing frame. Callers that match `None` as "no entries" will treat a missing frame as an empty block.
- Why it will hurt: a release that should be owed at an exit is never offered, and nothing says so.
- Do this instead: make the reader return a Result with the same fault, or document in one line why the empty answer is right.
- Kind: BUG (candidate)
- Size: OWN COMMIT
- Checked: opened frames.rs:140-152 and 246-250. Certainty 45%.

### 18. `final_release_agreement.rs` may underflow its own accounting
- Where: crates/2-sema/axle_sema/tests/final_release_agreement.rs (`bodies` counts functions with `reads_as_written()`, `not_followed` counts BodyNotFollowed lines; the arithmetic `bodies - not_followed`).
- What is rotten: the two sets come from different predicates. If a body is counted as not followed without being read as written, the subtraction underflows, and the FOLLOWED_FLOOR check is meaningless.
- Why it will hurt: a green agreement test that proves nothing.
- Do this instead: compute followed directly as the count of bodies that are both read and followed, and assert that count against the floor.
- Kind: BUG (test) candidate
- Size: FIXUP
- Checked: not opened in full (only from the earlier summary of the file). Certainty 40%.

### Findery queries run (62, all in this session plus earlier)
1. exactly-once ledger divergence; 2. FinalReleases usage; 3. StorageProvenance usage; 4. made_here usage; 5. try_eval similar; 6. SoleUseParams usage; 7. names_no_storage usage; 8. is_inert similar; 9. releases_arg usage; 10. Standing is_within usage; 11. call graph divergence; 12. dataflow worklist duplicates; 13. refusal must_use review; 14. retention keep review; 15. StorageOrigin similar; 16. fills_a_buffer usage; 17. tuple test; 18. derive enum teardown similar; 19. release_of_result usage; 20. store_away similar; 21. SharingLedger similar; 22. ReleaseLedger claim usage; 23. Keep rung usage; 24. register_in_behind usage; 25. Reach closure duplicates; 26. admits_integer similar; 27. const overflow error; 28. stamp without journal review; 29. Blocker ALL test; 30. walk_hir_function usage; 31. SoleUse InputFlow FinalRelease usage; 32. machine_result_drop usage; 33. HirType import ownership review; 34. integer shift fold duplicate divergence; 35. callee writes summary usage; 36. relational domain duplicates; 37. loop bounds hoist places similar; 38. Keep store-away review; 39. left shift refused test; 40. duplicates in axle_sema_ownership and facts ownership (paths); 41. duplicates in hir_analyses memory (paths); 42. duplicates in axle_sema_kernel (paths); 43. tail call verdict usage; 44. ffi string disqualify similar; 45. may_throw duplicates; 46. constructor init field ownership usage.
47. plain_value_types / inert_value_types usage; 48. Premises default methods usage; 49. LiteralTakeover usage; 50. ConstructorArgument released_by_constructor usage; 51. float mode differs usage; 52. unwrap/expect review on ownership and facts paths; 53. ReleaseLedger refusal divergence; 54. Reach rebind / extend_readers usage; 55. SharingLedger close usage; 56. Blocker repair test; 57. FinalReleases join similar; 58. relational Place duplicates on bounds paths; 59. record_const_local_binding usage; 60. ExitFrames entries usage; 61. admits_integer usage; 62. Subject ALL chain test.

Duplicates tool (`mcp__findery__duplicates`) was loaded but not yet run on the slice folders; the duplicate-intent searches above (queries 40-42, 58) stand in for it. Treat that as a known gap.

### Slice files NOT read (in full or in part)
- Most of crates/2-sema/axle_sema_ownership: backing.rs, close.rs, decide/ (except through findery), exits/leave.rs, reach.rs body (only the rebind and extend_readers diff), resource.rs, sharing.rs body (only findery snippets), ledger/*.rs (only findery snippets), final_release/tests.rs (only the is_within lines).
- Most of crates/2-sema/axle_sema_facts: call/graph/*, call/writes.rs (findery only), cfg/, int/, ownership/values/rc.rs, ownership/locals/* beyond sole_use_params.rs, retention/kept.rs, retention/testing.rs (findery only), all tests.
- crates/2-sema/axle_sema_decisions: entry/recorder, entry/subject.rs body beyond the test, the decision journal outcome code, blocker/kind.rs body beyond the findery view.
- crates/2-sema/axle_sema_kernel: dataflow/worklist/sets.rs and lattice.rs body (findery only), graph/cfg, dominance, grow_fixpoint, propagate, solve_forward.
- crates/2-sema/axle_sema_core: assignability, error message factories, transform.rs body.
- crates/2-sema/axle_sema (tests): all except final_release_agreement.rs (partial), pipeline/tier_twisted.rs (findery only).
- crates/2-sema/axle_sema_passes/src/hir_analyses: relational domain and interproc beyond the findery snippets, bounds/range, loops, effects/tail_call, effects/termination, abi, layout, length, shape, dispatch (only float_mode.rs via findery), memory/thread_result_release.rs (read only the diff region, doc stale not confirmed by reading the whole doc).
- crates/2-sema/axle_sema_passes/src/hir_checks/ownership: closeable_check, everything except final_exit/mod.rs, solve.rs, effects/values.rs (findery).
- crates/0-base/axle_hir and axle_hir_core: read only through findery snippets (storage_origin, literal_block, range, bounded).
- docs: docs/internal/sema/ownership-engine.md, decision-journal.md, drop-insertion/ledger.md, withholdings.md, reclaim.md, exits.md, int-eval.md: findery snippets only; none read in full.
