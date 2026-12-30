# Ports — one module path, one implementation per target

**What.** How one module path resolves to a different file per target, and the two narrower tools beside it
(`@target`, `target::os`).

**Why.** A portable caller must read the same on every target.

**How to read.** [The nine rules](#the-nine-rules-and-where-each-is-held) and
[Where it is decided](#where-it-is-decided) answer most questions; the failures have their own section.

Axle has no `cfg` **expression language**. A crate's compilation unit is
the closure of its `use` edges from its entry file, so "which files
compile" is decided by what the source imports and nothing else. That is
the whole language model, and a boolean attribute grammar over arbitrary
code would be a second one beside it.

What a library that sits on an OS needs is narrower than `cfg`, and it is
answered inside the model that already exists: **a module path resolves
to one file, and which file that is may depend on the target.** Two
narrower tools stand beside it — [`@target(…)`](#the-same-rule-at-a-declaration)
on a declaration, and [`target::os`](#the-same-facts-as-a-value) as a
value — each carrying the same predicate and the same closed axes.

```
crate::platform::sys_clock
    → src/platform/sys_clock.axle          one implementation, every target
    → src/platform/<dir>/sys_clock.axle    the active port's implementation
```

The *importing* file is identical either way:

```axle
// core/timer.axle — portable, and reads as portable
use crate::platform::sys_clock::SysClock;
```

That invariance is the point. If the path carried the backend, every
portable caller of a seam would name one, and "is this file portable"
would stop being answerable by reading it — it would become a property of
the whole import graph.

## A port is declared, named, and checkable

`<dir>` is not a magic name. A crate declares its own backends in
`axle.toml`, and **nothing is reserved**:

```toml
[package]
name = "gfx"
targets = ["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"]

[features]
wayland = false

[port.win32]
when = { os = "windows" }
dirs = ["win32"]

[port.x11]
when = { os = "linux" }
dirs = ["x11", "posix", "alsa"]
```

Three things follow from that shape, each paid for:

* **The port is named**, so a diagnostic says *"`platform::sys_audio` is
  not implemented for port `x11`"* rather than pointing at a directory
  and leaving the reader to work out what it belongs to.
* **One condition, several directories** — a real port is not one folder:
  the window sits with the window code, the clock with the POSIX code,
  the audio with ALSA. One entry per directory would repeat
  `os = "linux"` three times, which is noise and an opportunity to
  disagree.
* **Nothing is reserved**, so a program *about* Linux can keep a
  `probes/linux/` without being ambushed. A crate with no `[port]` table
  has no port directories at all, and every path resolves to its portable
  file.

`when` is a [`TargetPredicate`](/crates/0-base/axle_common/src/target/predicate.rs):
a value set per axis (`os`, `arch`) plus a set of required `feature`s.
**No negation, no `any` / `all`, no nesting** — every predicate is a
rectangle in the axis product space, so "does A cover B" and "is A
narrower than B" are decided by set containment. That is what lets the
compiler answer *does this project have a hole*, which free boolean
algebra cannot.

## The invariant

> For any target, **exactly one** port is active.

Everything downstream is simple because of it: a module resolves to its
portable file, or to a file in one of the active port's directories —
never "for each port that matches, try…". A feature-gated port
*specialises* a plain one (`{ os = "linux", feature = "wayland" }` is
narrower than `{ os = "linux" }`, so it wins when the feature is on); two
that overlap with neither narrower is refused, never broken by
declaration order.

## The nine rules, and where each is held

| | Rule | Held by |
|---|---|---|
| R1 | Every value a `when` names is a real axis value, an axis it writes lists at least one, every feature it requires is declared, and a port has at least one directory | [`ports::table`](/crates/6-tools/axle_project/src/ports/table.rs), when the manifest becomes a crate node |
| R2 | A target the build asks for — or the manifest promises — has a port | [`ports::select`](/crates/6-tools/axle_project/src/ports/select.rs) |
| R3 | Two ports never apply with neither narrower | same |
| R4 | A path is not answered by both a portable file and the active port | [`ports::resolve`](/crates/6-tools/axle_project/src/ports/resolve.rs) |
| R5 | Two directories of one port do not answer the same path | same |
| R6 | The active port answers a path another port answers | same |
| R7 | Every declared directory exists somewhere under `src/` | [`ports::audit`](/crates/6-tools/axle_project/src/ports/audit.rs) |
| R8 | Every port implements every seam | same |
| R9 | Two ports implement one seam with the same **surface** | [`ports::surface`](/crates/6-tools/axle_project/src/ports/surface.rs) |

R1 checks the *values* a `[port.<name>]` and its `when` carry; a
misspelled **key** (`whe` for `when`, `dir` for `dirs`) never reaches it —
`PortSection` and `WhenSection` deny an unknown field, so that manifest
fails to parse before a crate node exists to check.

R8 asks whether a port has the *file*; R9 asks whether it has what the file's
callers use.

Two ports can each carry `sys_clock.axle`, one declaring `frequency()` and the
other `freqHz()`, and without R9 nothing says so until somebody compiles for the
second target and reads `Method 'frequency' not found` at a call site in a
portable file that never mentions a port.

The refusal names both halves, because the disagreement is symmetric — shown one
port at a time it reads as the wrong port's fault:

```
error: `platform::sys_clock` is implemented with different surfaces:
  port `win32` does not declare `SysClock.freqHz()` — x11 does
      in src/platform/win32/sys_clock.axle
  port `x11` does not declare `SysClock.frequency()` — win32 does
      in src/platform/x11/sys_clock.axle
```

The comparison is on the **call site's** spelling — `SysClock.counter()`,
`SysClock.blit(_, _)` — receiver excluded, since the receiver is not one
of the arguments a caller writes. Arity is part of the shape; parameter
*types* deliberately are not, because a type mismatch fails at the call
site when that target is built, with both types named, which is a better
message than this comparison could produce.

What is compared is what a caller reads off the seam — the types the
file declares, their method shapes, an enum's variants, a free function's
arity — and, of the two kinds a port can keep to itself, the ones it
marks `pub`:

- **A field and a value are gated on `pub`.** Two ports answer one seam by
  holding different things: each keeps the handle its own OS hands out, and a
  `const` a file names for its own use is spelled nowhere else. Marked `pub`,
  either is published and every port owes one; unmarked, it is that port's own
  business.

  Requiring two ports to hold the same unpublished state would require them to
  be the same implementation, which is the opposite of what a port is.
- **A type and its methods never are.** A method carries no visibility of
  its own, and a seam class is routinely declared without `pub`, so
  gating those would compare nothing at all for such a seam and report
  success for it. It is also where the comparison earns the most: a
  method arrives with its type and is never spelled at an import, so
  nothing else catches a port that renamed one.

One design rule follows, and it is worth stating because R9 enforces it:
**a port's helper does not belong on a seam's class.** Nothing outside a
port imports a port-private module, so a helper put in one is not a seam
and owes nothing to anybody; a method put on the seam's class is part of
the shape every other port must then declare.

A **seam** is a path that code *outside* every port directory imports and
that resolves *into* one — collected by the resolver
([`use_paths::note_seam`](/crates/6-tools/axle_project/src/use_paths.rs)),
because that is the only place that knows both halves. A port's private
helper fails the second half, which is what keeps it out of R8: nothing
above the seam names it, so no other port owes one.

## Where it is decided

One function,
[`resolve::module_file`](/crates/6-tools/axle_project/src/ports/resolve.rs),
called from the single point where a `use` path becomes a file. Everything
above it — the merge, the LSP's per-file unit, the workspace resolver —
is unchanged, because they ask that function and not the filesystem.

The target reaches it from the build:

| Driver | Target used | Why |
|---|---|---|
| `axle build` / `run` | `PipelineOptions::target_facts()` — `--target`'s, else the host | The unit compiled must be the unit the object is for |
| `axle check` | the same, and `--target` is worth passing on its own: no code is generated (unless `--deep` asks for a lowering), so a cross check needs the other target's *sources* and nothing else | Whether the other port still compiles is a question sema answers |
| `axle_lsp` | `TargetFacts::host()`, read through the project model that `axle_project::unit::compilation_unit` consumes | An editor analyses the build this machine makes |
| `axle_mcp` | `TargetFacts::host()` | Same |

Features are **per crate**, folded in beside the target's axes: a
feature is declared in one manifest, and it is that crate's port table
the name means something to. What varies is who may turn one on.

| Who asks | How | Reaches |
|---|---|---|
| the crate itself | `[features] wayland = false` — the default | itself |
| a dependent | `gfx = { path = "…", features = ["wayland"] }` | that dependency |
| the build | `--features wayland` on `build` / `run` / `check` / `ports` | the **root** crate |

Three properties hold this together, and each is a refusal of something
easier:

* **A request only ever enables.** No edge and no flag can turn a feature *off*,
  so the requests addressed to one crate are a set and their union is
  order-independent: two dependents asking for different features of one library
  both get theirs, whichever order the walk reached them in.

  A dependent that could disable would be changing what the dependency means for
  everyone else in the build.
* **A flag reaches the root and stops.** Two crates may each declare a
  feature spelled the same and mean unrelated things by it; a build-wide
  flag would turn on both. A dependency's features are asked for by the
  edge that names it, which is the only place that knows which crate is
  meant.
* **The fold happens after the whole graph is walked**
  ([`Builder::settle_features`](/crates/6-tools/axle_project/src/workspace/builder.rs)).
  A crate two dependents reach is loaded once, so the second edge's
  request arrives when its node already exists — folding at load time
  would hand that crate whichever set the *first* dependent asked for,
  making the answer depend on the order the graph happened to be walked.

A requested name the crate does not declare enables nothing: the fold is
over what the manifest declares, and R1 is what catches a `when` naming
a feature that exists nowhere. The editor paths (`axle_lsp`, `axle_mcp`)
read the defaults only — an editor has no flags and no build to take
them from.

[`Platform`], [`Arch`] and the triple table live in `axle_common` (L0) rather
than in `axle_codegen`, because `axle_project` may not depend on codegen
(R-01…R-09) and the two must not answer "which OS" differently: codegen picks a
triple, resolution picks a source tree.

Two tables would be a drift channel with no diagnostic — both halves internally
consistent, disagreeing only in the produced binary. It is also why a diagnostic
never carries a target *label* passed alongside the facts:
`TargetFacts::triple()` renders it, so no caller can name the wrong one.

The gate, end to end, for one `use` path:

```
axle.toml [port.*]
   │  R1  every value real, every feature declared            ports::table
   ▼
target facts (--target, else host) + the crate's own features
   │  R2  some port applies     R3  never two without a narrower  ports::select
   ▼
ActivePorts: exactly one port, or refused
   │
use crate::platform::sys_clock       ports::resolve::module_file
   ├─ a portable file AND the port's file ────────▶ R4 refused
   ├─ two directories of the port answer ─────────▶ R5 refused
   ├─ the port lacks it, another port has it ─────▶ R6 refused, names the fix
   ├─ exactly one file answers ───────────────────▶ that file
   └─ nothing answers anywhere ───────────────────▶ None (non-local path)
```

## What a promise buys

`[package] targets` is the list of triples a crate says it serves. It is
what R8 and the per-target coverage check are enforcing:

* Declaring **nothing** promises nothing — a half-written port is how
  every port starts, and refusing one would leave no way to write one.
* Declaring a triple means every seam must have an implementation for
  that port, and some port must apply to that target.

Neither check needs a machine of that kind: they compare the files each
port provides on disk and the predicates in the manifest, so `axle check`
on a Windows box says what the Linux port is missing.

Both answer a question about *presence*, though, and presence is not agreement:
two ports can each carry `sys_clock.axle` and disagree about what is in it. That
question belongs to sema, and sema needs no backend — so
`axle check --target <triple>` analyses the port that target selects, on
whatever machine is running it.

A port that drifted out of its seam's shape is found there, before the first
machine of that kind tries to build. It is the difference between "the file is
there" and "the file still compiles", and it costs no toolchain for the other
target.

## The failures, and why none of them is a fallback

A rule that quietly preferred the port's file when the portable one is
absent would also quietly resolve to *nothing* when both are absent, and
a missing backend would surface as an unknown type far from its cause.
Every hole is closed with a diagnostic that names the *fix*:

```
error: `src/main.axle` imports `platform::sys_audio`, which port `x11` does not implement
  implemented by: win32
note: port `x11` could carry it at:
        src/platform/x11/sys_audio.axle
        src/platform/alsa/sys_audio.axle
```

A path that resolves to no file **and** no port anywhere is not an error
here — it is an ordinary non-local `use` (stdlib, cross-crate), and
resolution answers `None` so the caller classifies it. That distinction is
why the scan across other ports runs only after both direct lookups miss.

## What the rule does not do

It does not exclude a directory from a crate. A path that explicitly
names `crate::platform::win32::win_proc` still resolves, because a port
directory is an ordinary directory holding ordinary modules. The rule is
purely additive; a library that wants "no portable file may name a port"
enforces that on itself, where the invariant belongs.

The one place the rule is *subtractive* is a dependency: the LSP and the
merge enumerate a dependency's files rather than walking them from an
entry, so a file in a port this build does not compile is dropped there
([`ActivePorts::excludes`](/crates/6-tools/axle_project/src/ports/select.rs)).
Folding two ports into one namespace declares the same class twice.

## The same rule, at a declaration

A port chooses a file. When what differs is one declaration — a method
the other platform has no API for, a constant, a small function — a whole
seam module is ceremony, and a seam that exists only to be a no-op
somewhere is an API that lies. `@target(…)` carries the same predicate on
the declaration itself:

```axle
@target(os = windows)
pub fn setDarkTitleBar(mut self, on : bool) : void { … }
```

On any other target the method **does not exist**; calling it is an
ordinary undefined-name error. The axes, the spellings (`os = linux`,
`os = "linux"`, `os = [windows, macos]`) and the intersection rule are
`when`'s, because they are the same type —
[`TargetPredicate`](/crates/0-base/axle_common/src/target/predicate.rs).

Three properties come from *where* the filter runs
([`pre_passes::target_filter`](/crates/2-sema/axle_sema_lowering/src/hir_builder/pre_passes/target_filter.rs)),
which is before a single name is registered:

* a declaration this target does not select **never typechecks**, so it
  may call an API this target does not have — the reason a `cfg`-style
  boolean *expression* cannot do this job;
* two declarations of one name do not collide, because only one survives;
* a name no surviving declaration provides is an ordinary undefined-name
  error, found by compiling for that target — which `axle check --target`
  does without a backend. R2 and R3 hold at this granularity with no new
  machinery.

What is refused is as deliberate as what is offered.

| Refused | Why |
|---|---|
| `not`, `any` / `all`, nesting | Every predicate stays a rectangle, so coverage stays decidable. |
| An axis the compiler does not know | **E0757**, not a declaration that silently applies nowhere. |
| `feature = …` | **E0757**. A feature is declared in `axle.toml`, and sema cannot check that the name exists. A feature-gated file goes through a `[port]` whose `when` names it instead. |

## The same facts, as a value

`@target(…)` decides whether a declaration *exists*. When what differs is
a **value** — a path separator, a default font name, a size — the
declaration exists everywhere and only its answer changes:

```axle
fn separator() : string {
    return match target::os {
        TargetOs::WINDOWS => "\\",
        TargetOs::MACOS => "/",
        TargetOs::LINUX => "/",
    };
}
```

`target::os` and `target::arch` lower to a variant of
[`TargetOs` / `TargetArch`](/crates/5-stdlib/axle_stdlib/axle/sys/target.axle),
so the scrutinee is a literal by the time any pass sees it and the backend keeps
one arm.

The variants are the axes' whole value set — the same closed lists
`@target(os = …)` accepts — so the match is exhaustive with no `_` arm, and a
spelling no target has is an unknown-variant error rather than an arm quietly
never taken. An axis `target` does not have is **E0757**, the same refusal the
annotation gives.

The two are not interchangeable, and the difference is the whole reason
this one is not a `cfg` expression: every arm here typechecks on every
target. An arm that compiled only somewhere would make "does this project
have a target it fails to serve" a question you could answer only by
building for all of them.

Both read one value —
[`AnalyzeOptions::target_facts`](/crates/2-sema/axle_sema/src/api.rs),
where the host fallback is applied — so a build cannot keep one
platform's declarations and tell them they run on another.

## Reading a project's ports

`axle ports [dir]` prints, per crate that declares any: the promises, the
ports with their predicate and directories, which one is active for the
target, and a matrix of seam × port with the file to write for each hole.
`--target` switches which port is marked active and which sources are
resolved.

It exists because the mechanism's own strength hides the seams: an import
that never names a backend cannot be told from an ordinary one by reading
the file. The listing and R8's refusal read the same
[`PortTable::seam_coverage`](/crates/6-tools/axle_project/src/ports/audit.rs),
so a port shown complete is a port the build agrees is complete — a
second probe of the disk could have disagreed with the first.

## Guards

| What | Where |
|---|---|
| R1, R2, R3 and the coverage of a promise | `axle_project::ports::{table,select}` unit tests |
| R4, R5, R6 — all five resolution cases | `axle_project::ports::resolve` unit tests |
| R7, R8 — including the seam that is *not* one | `axle_project::ports::audit` unit tests |
| One port of a **dependency** reaches the unit | `axle_project::model` — two ports on disk, one in the file set |
| The target asked for is the one whose code reaches codegen | `axle_cli` integration `ports.rs` — asserts the target's marker **and** the absence of the other's, so a merge that folded in both passes neither |
| A promise is refused when a port cannot keep it | same file — R7 / R8 / R9 / coverage / unknown triple |
| The listing and the refusal read the same coverage | `ports::audit` — `seam_coverage` asserted beside the `missing_seam_files` derived from it |
| `@target` selects, refuses, and runs before name resolution | `pre_passes::target_filter` unit tests; `ports.rs` end to end — a declaration the target does not select calls a function that exists nowhere, and the build for the *other* target is green |
| A dependency edge enables a feature, and two edges union | `axle_project::workspace` — one library, two dependents asking for different features, both present afterwards |
| `--features` reaches the root and no further | same file — the root and its dependency each declare a feature of the same name, and only the root's is on |
| `target::os` follows the target, and an unknown axis is refused | `axle_cli` integration `ports.rs` — the same source emitted for two targets carries two different constants; `compile_pass/target_os_match_selects_a_value.axle` and `compile_fail/target_unknown_axis_value.axle` |

The integration tests are the ones that matter: the unit tests cannot see
a CLI that resolves the rule perfectly and then hands it the host target
on every build.

## See also

- [`../sema/pipeline/overview.md`](../sema/pipeline/overview.md) — `@target`
  selection runs before name resolution, which is where a port the target does
  not select stops being a name at all
- [`crate-layout.md`](crate-layout.md) — `axle_project`'s place, and the
  feature / dependency edges the workspace rules read
- [`crates/6-tools/axle_project/README.md`](/crates/6-tools/axle_project/README.md)
  — the crate's own module map

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `feature = …` as a predicate on `@target` | Refused with E0757. Sema has no view of the manifest's declared features. | Sema's `target_filter`, once the manifest feature set is passed to it. |
| Negation, `any` / `all` and nesting in `when` and `@target` | Not supported by design: every predicate must stay a rectangle so that coverage is decidable. | Would need a new coverage algorithm before any extension. |
| An error when a portable file names a port-private module | Not enforced by the compiler. A library that wants this rule enforces it on itself. | A `check_*` gate in the library, not in `axle_project`. |
