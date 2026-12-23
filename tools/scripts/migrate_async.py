"""Rewrite `.axle` sources from `async fn` to plain functions and `spawn`.

    python tools/scripts/migrate_async.py [--check] [--keep-machines] FILE...

A call to a function the file declares `async` becomes the plain call when it is
awaited on the spot, and a `spawn` when its handle is kept. `Async::sleep(ms)`
follows the same rule through `sleep(ms)`. Comments and strings are left alone.

`--keep-machines` writes `await spawn f(x)` where a plain function awaited an
`async fn`, so that a test of a suspended frame still builds one.

An `async fn` ran up to its first wait at the call, and a `spawn` does not: a
program that counts on that order is reread by hand.
"""

import re
import sys

# Comments and strings, matched first so that no rewrite looks inside them.
OPAQUE = re.compile(r'//[^\n]*|/\*.*?\*/|"(?:\\.|[^"\\])*"|\'(?:\\.|[^\'\\])*\'', re.S)
DECLARATION = re.compile(r"\basync\s+(?:static\s+)?fn\s+(\w+)")
ANY_BODY = re.compile(r"(\basync\s+)?(?:static\s+)?\b(?:fn\s+\w+|constructor|drop)\s*[(<]")
ASYNC_IMPORT_ALONE = re.compile(r"^use std::concurrent::(?:Async|\{\s*Async\s*\});\r?\n", re.M)
ASYNC_IMPORT_FIRST = re.compile(r"(use std::concurrent::\{\s*)Async,\s*")
ASYNC_IMPORT_LATER = re.compile(r"(use std::concurrent::\{[^}]*?),\s*Async\b")
SINGLE_NAME_GROUP = re.compile(r"(use std::concurrent::)\{\s*(\w+)\s*\};")
# What may stand between the start of a call and its method name: `self.f.` or `C::`.
RECEIVER = r"(?:(?:new\s+)?[\w\]\[]+(?:\([^()]*\))?(?:\.|::))*"


def blank(source):
    """The source with every comment and string replaced by same-length filler."""
    return OPAQUE.sub(lambda m: re.sub(r"[^\n]", " ", m.group()), source)


def closing_paren(text, opening):
    """The index just past the parenthesis that closes the one at `opening`."""
    depth = 0
    for index in range(opening, len(text)):
        depth += {"(": 1, ")": -1}.get(text[index], 0)
        if depth == 0:
            return index + 1
    raise ValueError("unbalanced parenthesis")


def in_plain_body(text, position):
    """Whether the function around `position` is declared without `async`."""
    bodies = list(ANY_BODY.finditer(text, 0, position))
    return bool(bodies) and not bodies[-1].group(1)


def rewrite_calls(source, names, keep_machines):
    """Turn each call of `names` into a plain call or a `spawn`."""
    call = re.compile(r"(?P<head>\bawait\s+|\bspawn\s+)?(?<![\w.:])(?P<target>%s(?:%s))\s*\("
                      % (RECEIVER, "|".join(sorted(names))))
    position = 0
    while found := call.search(blank(source), position):
        start, target = found.start(), found.group("target")
        end = closing_paren(blank(source), found.end() - 1)
        head = (found.group("head") or "").strip()
        declared = re.search(r"\bfn\s+$", source[:start])
        position = found.end()
        if declared or head == "spawn":
            continue
        callee = "sleep" if target == "Async::sleep" else target
        body = callee + source[found.end() - 1:end]
        if source.startswith(".timeout(", end):
            text = "await (spawn %s)" % body
        elif head == "await" and keep_machines and in_plain_body(blank(source), start):
            alone = re.match(r"\s*[;,)\]}]", source[end:])
            text = "await spawn " + body if alone else "(await spawn %s)" % body
        elif head == "await":
            text = body
        else:
            text = "spawn " + body
        source = source[:start] + text + source[end:]
        position = start + text.index(callee) + len(callee)
    return source


def drop_word(source):
    """Remove `async` from every declaration, outside comments and strings."""
    for word in reversed(list(re.finditer(r"\basync\s+(?=(?:static\s+)?fn\b)", blank(source)))):
        source = source[:word.start()] + source[word.end():]
    return source


def migrate(source, keep_machines):
    """The migrated text of one file."""
    names = set(DECLARATION.findall(blank(source)))
    if names:
        source = rewrite_calls(source, names, keep_machines)
    source = rewrite_calls(source, {"Async::sleep"}, False)
    source = drop_word(source)
    source = ASYNC_IMPORT_ALONE.sub("", source)
    source = ASYNC_IMPORT_FIRST.sub(r"\1", source)
    source = ASYNC_IMPORT_LATER.sub(r"\1", source)
    return SINGLE_NAME_GROUP.sub(r"\1\2;", source)


def main(arguments):
    """Migrate the files named, or with `--check` only say which would change."""
    options = {a for a in arguments if a.startswith("--")}
    for path in (a for a in arguments if a not in options):
        with open(path, encoding="utf8", newline="") as file:
            before = file.read()
        after = migrate(before, "--keep-machines" in options)
        if after == before:
            continue
        print(path)
        if "--check" not in options:
            with open(path, "w", encoding="utf8", newline="") as file:
                file.write(after)


if __name__ == "__main__":
    main(sys.argv[1:])
