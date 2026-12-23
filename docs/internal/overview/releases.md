# Releases — tags and release names

**What it is.** The convention for a release tag and for the name each release carries.

**Why it matters.** A tag is read by tools and a name is read by people. Keeping them apart lets each be exact.

**How to use it.** Name the release in the changelog heading, then write the tag message from the template below.

**This page covers** what a release is called, in the order it is written:

| Step | Section |
|---|---|
| 1. The tag | The tag is a version and nothing else |
| 2. The name | A release name says what changed |
| 3. Where it is written | One name, three places |
| 4. The tag message | A message a person can read |
| 5. What is checked | The gate |

## The tag is a version and nothing else

A release tag is `vMAJOR.MINOR.PATCH`, annotated, on the default branch. The
release workflow starts on exactly that shape (`v[0-9]+.[0-9]+.[0-9]+`), so a
pre-release suffix or a name in the ref would not start it.

The name never goes into the ref: a tool parses the tag, a person reads the
name, and a name in the ref would be parsed as part of the version.

## A release name says what changed

Every release has a name that tells a reader what the release is about before
they open it.

| Release | Name | Example |
|---|---|---|
| Minor (`0.N.0`) | The headline changes, in as many words as it takes to understand them, on one line | ``IEEE-754 floats, stricter struct parameters and `drop`, and Windows builds without Visual Studio`` |
| Patch (`0.N.x`) | The one fix or addition that stands out | ``Field handoff refused, atomic `compareAndSet` and `swap`, and link-line fixes`` |
| Patch with nothing that stands out | `Minor fixes` | `Minor fixes` |

- A name is a noun phrase or a list of them, in sentence case, with no final
  period. Code is in backticks.
- It names the user-visible subject, not the mechanism or the crate: a reader
  who has never seen the compiler's source should understand it.
- It lists the two or three changes a user would most want to know, the
  breaking one first when there is one.
- A name is not a code name: it never has to be looked up.

## One name, three places

The name is written once, in the changelog heading, and the other two are
derived from it.

| Where | Form | Written by |
|---|---|---|
| `CHANGELOG.md` | `## [0.25.0] - 2026-12-14 — A new license, a JetBrains plugin and a round of security fixes` | the release author |
| The tag message, first line | `v0.25.0 — A new license, a JetBrains plugin and a round of security fixes` | the release author |
| The GitHub release title | `Axle v0.25.0 — A new license, a JetBrains plugin and a round of security fixes` | `.github/workflows/release.yml`, from the heading |
| The GitHub release text | the tag message after its first line, then the file list | `.github/workflows/release.yml`, from the tag |

## A message a person can read

The tag message is read on GitHub by a user, not by a build. It is written in
plain language, grouped by what a user does with it, and short enough to read in
a minute.

```text
v0.25.0 — <name>

<One or two sentences: what this release is.>

## <A headline change, if it needs a section of its own>

## What's new
- <one line per addition, the user's point of view>

## Breaking changes (please read)
- <what changed, then the migration in one sentence>

## Behaviour changes
- <what runs differently>

## Fixes
<grouped by theme, one short line each>

Full details are in CHANGELOG.md.
```

- Breaking changes always carry their migration.
- Internal refactors and test churn stay out, as in the changelog.
- A patch release keeps the same layout and drops the empty sections.

## The gate

`tools/scripts/check-release-tag.sh` refuses a release whose changelog heading
has no name, next to its other checks: the version in `Cargo.toml`, the section
being non-empty, the README badge and the commit being on the default branch. It
runs before the tag exists, so a refused release leaves nothing to delete.

The tag message itself is not checked: it is prose. It is what the release page
shows, so it is written for readers. A tag with no message body, such as the one
a manual run creates, falls back to the changelog section of the version.

## See also

- [`commits.md`](commits.md) — how the branch behind a release is cut into commits.
- [`test-suite.md`](test-suite.md) — what must be green before a tag.
