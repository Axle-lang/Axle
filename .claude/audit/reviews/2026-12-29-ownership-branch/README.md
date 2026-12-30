# Ownership branch — the evidence, 2026-12-29

A dated snapshot. The work is taken in [`roadmap/ownership.md`](../../../roadmap/ownership.md);
this folder holds what that file cannot carry.

| Here | What it is |
|---|---|
| `reports/rev11-*`, `reports/rev12-*` | two hostile reviews of the whole diff `068a26272b..HEAD`, by eight and six readers. Report 5 of the second one is lost: its verdicts are kept |
| `reports/rev11-VERDICTS.md`, `reports/rev12-VERDICTS.md` | each finding read again in the code: fixed, false, true, not verified. **Read them before a report**: several findings are false |
| [`leaks.md`](leaks.md), `leaks/` | every probe that still leaks, with its count and its source |
| `harness/` | the scripts that measured them |

## Read a verdict

`2#4` is finding 4 of report 2. `rev12: 2#4` names the review too.

| Review | Verdicts that changed after its file was written |
|---|---|
| rev12 | 1#8 and 1#19 are done; 6#3 is settled by `bd8d510f1b`; 4#5, 4#17 and 6#9 are false |
| rev12 | not verified: 1#1 1#4 1#5 1#9–1#11 1#14 1#16 1#17 1#20–1#24, 2#8, 3#8 3#12 3#14, 4#1 4#3 4#4 4#11 4#13 4#14 4#16 4#18, 5#2 5#11 5#15 5#16, 6#7 6#8 |
| rev11 | not verified: 3b N10 N12–N19 N27, 2b#5 2b#11 |

The lines and paths of a report are those of 2026-12-28: search for the name, not the line.

## Measured on that day

1653 distinct programs, each built at `-O 0` and `-O 2`: no double free, no read of freed
memory. 192 leak. Twelve stop the build, all of them `*p` on a `Shared` (#720). About three
hundred are written for the published 0.25.0 and do not parse on the branch.

## Measure again

From the root of the repository, with a compiler whose static libraries are built:

```bash
python .claude/audit/reviews/2026-12-29-ownership-branch/harness/measure.py <absolute path of axle.exe>
```

`measure.py` reads every `.axle` under `target/work`: copy `leaks/` there first. A text is
not counted by `--alloc-stats`: `peak.py` measures the memory instead.
