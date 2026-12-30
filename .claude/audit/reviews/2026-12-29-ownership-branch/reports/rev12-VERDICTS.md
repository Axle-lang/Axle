# rev12: verdicts (6 haiku, raw combined diff)

## Fixed (r617)
| Finding | Commit |
|---|---|
| 1#18 doc block above the wrong function (`walk/rewrite.rs`) | fixup 5685537f7a |
| 2#6 `Door::operand_mut` changes what it finds -> `operand_to_replace` | fixup 68e92576ff |
| 2#1 `transferred` arm says `ParamRead`; 2#9 `unwind::stmt_unwinds` | fixup b5b2b2af82 |
| 5#14 two destructors: `assert!` in release too | fixup afbb9cf585 |
| 3#9 argument temporaries recognised by a naming constant | own commit |
| 4#12 `place_term` = `place_field` -> `Term::rooted_at` | own commit |
| 6#2 `Shared` enum payload tested against null twice | own commit |
| 3#1 doc of `ProgramRun::run` | own commit |

## False
- 1#2: only the seed is filtered on purpose; releasing `s` can free what lies behind a handle it holds.
- 1#6: `rebound_locals` is extended by `own_params` afterwards; not a copy.
- 2#1 as a bug: the `_` arm asks `release_by_name`, an exhaustive match.
- 2#2, 2#3 as double frees: nine task programs (`rev12/mach`), none frees twice.
- 4#7 `EndCheck` is `#[must_use]`; 4#8 `Standing::is_within` is read by `FinalReleases::is_within`.
- 5#1: the walk costs no more than the size of the value it describes.
- 5#8: the `//` line is the reason of the `#[allow]`, the house form.
- 4#2: decided earlier (const refused, run-time wraps).

## True, bigger (own commits, only what pays; the rest becomes issues)
1#8, 1#12, 1#13, 1#15; 2#4, 2#5, 2#7; 3#2, 3#3 (= string_array_release journal), 3#4 (closeable blames
every resource of the function), 3#5, 3#6, 3#7, 3#10, 3#11, 3#13; 4#6, 4#9, 4#10, 4#15;
5#3, 5#4, 5#5, 5#6, 5#7, 5#9, 5#10, 5#12, 5#13; 6#1, 6#3 (wildcard decoder), 6#4, 6#5 (lint blind to slices), 6#6.

## Leads from the task programs
- `cancel_sh`: a task dropped while parked after `let b = a; a = new …` leaves both objects (2/0).
- `cancel_part` 3/1, `share_part` 6/3.

## Not verified
1#1, 1#4, 1#5, 1#9-#11, 1#14, 1#16, 1#17, 1#19-#23; 2#8; 3#8, 3#12, 3#14; 4#1, 4#3-#5, 4#11, 4#13, 4#14, 4#16-#18;
5#2, 5#11, 5#15, 5#16; 6#7-#9.
