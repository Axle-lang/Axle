# rev11: verdicts, checked in the code

FIXUP (branch-written, script r601): 1#1 (line 109 part) + 1#7 -> 3eea78f577; 1b#3 -> 090b5a5060; 4b#4 -> 83c3b1a341;
4b#6 -> b3c9f43e1a; 4b#8 -> 1534d594e9; 2b#7 (arm comment; names must stay, the match is exhaustive) -> f099b1fed4;
4b#5 = ledger row 958 in perf.md -> f63de206b5.

TRUE, older than the branch, own commit: 3#5 is_value_type twin of is_bare_value_type; 2b#9 two class facts written bare
(CONV-040); 3#13 dead HirAccessor::bound_field; 3#18 bounds/mod.rs names modules that do not exist; 2#4 escape/mod.rs
"shared OwnershipFacts"; 1b#9 emptied_slot twice; 1#8, 1#9, 1b#8, 4#8, 4#9.

TRUE, bigger, Lot 7/8: 2b#6 = rev9 8#2 (is_a_release -> HirStmtKind); 2b#3 = 2#5 one deferral table; 2b#2 final_exit two
refusals; 2b#8 facts rebuilt; 2b#1 ROOT fallback; 1b#1, 1b#2, 1b#5, 1b#7; 3b N2, N4, N5, N8; 4b#1 table engine of the two maps; 2#1.

FALSE: 1#3 (withdrawn, closure bodies never walked); 3#1 = 3b N1 (probe rev11/p/ptr1: value right, block leaks, no dangling);
4b#9, 4b#10 (no finding); 4#6.

LOW VALUE: 4b#7 (three-kind unpacker, a test holds both versions equal).

NOT VERIFIED YET: the rest.

## Second pass (report 1 #2-#19, report 4 #3-#13)
- 1#12 FALSE as a bug: esc12/ (enum, enumret, tuple, pack, arr, coal) never frees twice; the field walk also covers returns, binds, views, constructors, enum payloads.
- 1#19 FALSE: `Displaced` is the ledger's value, not the site decision.
- 1#17, 1#18 TRUE, older than the branch: r606 (walker.rs path, own_params.rs history + exit code).
- 1#16 the conventions file belongs to the user: tell, do not edit.
- 1#5, 1#6, 1#13, 1#2, 1#15 TRUE, own commits (Lot 8). 1#4, 1#10, 1#11, 1#14 wording: Lot 8 with the file they touch.
- 4#3 ledger 552; 4#4 Lot 8 (older); 4#5 documented choice; 4#7 own commit, schema bump; 4#11 deliberate; 4#13 = rev10 3b#10.
- 4#8, 4#9, 4#10, 4#6 TRUE, older: r606 (4#9 method on HirProgram: three readers in three crates spell the same membership).
- 4#12 test-only, low value.
