"""Read and rewrite the fenced inventory blocks of `.claude/docs/sema/tree.md`.

A block is a fenced region whose first line is `src/`. The gate
(`check_sema_tree_is_current.sh`) generates one per inventoried crate and hands
them here as files, in page order; this module is the only thing that knows how
they sit in the page, so the shell side never parses Markdown.
"""

import io
import sys


def blocks_of(text):
    """Every fenced `src/` block's body, and its line span, in page order."""
    lines = text.split("\n")
    out, i = [], 0
    while i < len(lines):
        if lines[i].strip() == "```" and i + 1 < len(lines) and lines[i + 1].strip() == "src/":
            start = i + 1
            i += 1
            while i < len(lines) and lines[i].strip() != "```":
                i += 1
            out.append((start, i, [l.rstrip() for l in lines[start:i]]))
        i += 1
    return lines, out


def main():
    mode, page = sys.argv[1], sys.argv[2]
    wanted = [
        io.open(p, encoding="utf-8").read().rstrip("\n").split("\n")
        for p in sys.argv[3:]
    ]
    text = io.open(page, encoding="utf-8").read()
    lines, found = blocks_of(text)

    if len(found) != len(wanted):
        print(
            f"the page holds {len(found)} inventory block(s); "
            f"{len(wanted)} crate(s) are inventoried"
        )
        return 1

    if mode == "--write":
        for (start, end, _), want in reversed(list(zip(found, wanted))):
            lines[start:end] = want
        io.open(page, "w", encoding="utf-8").write("\n".join(lines))
        print(f"rewrote {len(wanted)} block(s) in {page}")
        return 0

    bad = []
    for k, ((_, _, have), want) in enumerate(zip(found, wanted), start=1):
        for a, b in zip(have, want):
            if a != b:
                bad.append(f"  block {k}: page has {a!r}, the tree says {b!r}")
        if len(have) != len(want):
            bad.append(f"  block {k}: page lists {len(have)} rows, the tree has {len(want)}")
    if bad:
        print("\n".join(bad[:12]))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
