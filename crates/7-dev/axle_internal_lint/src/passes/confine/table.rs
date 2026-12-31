//! The confinement rows, and what a [`Shape`] is.
//!
//! Every shape is asked of the syntax tree, which is what a text scan cannot
//! do: `write_to_file` in a doc comment explaining the rule is not a call,
//! `Visibility::Derived` in a string is not a match arm, and a receiver rustfmt
//! broke onto its own line is still the same call.

use crate::passes::scope::{
    Scope, CODEGEN, CODEGEN_AND_KERNEL, LINKING, NAME_TABLE_READERS, SEMA, SEMA_AND_HIR,
};
use crate::report::Rule;

pub enum Shape {
    /// A method call by one of these names, whatever the receiver —
    /// `x.write_to_file(…)`, and the same call with the receiver on the line
    /// above.
    ///
    /// The name is the whole test, which is what makes the facades free: a
    /// `memset_buffer` is not a `memset`, exactly as an `alloca_in_entry` is not
    /// an `alloca`, so nothing has to be excluded.
    MethodCall(&'static [&'static str]),
    /// A field read by one of these names, whatever the receiver — `cg.hir`,
    /// `cg.indices`, and the same read with the chain broken above or below it.
    ///
    /// Written as a field rather than as text: a line scanner needs one pattern
    /// per formatting rustfmt might choose, and reports OK over every call it
    /// failed to spell.
    ///
    /// A **write** is not a read. `self.indices = TypeIndices::compute(hir)` is
    /// the line that builds the table, and populating it is not consuming it —
    /// the difference between an assignment's two sides.
    FieldRead(&'static [&'static str]),
    /// A read of a field the HIR node structs (`HirLocal`, `HirParameter`,
    /// `HirFunction`) declare, reached through one of the addressing accessors
    /// that hand the node out — `current_local` / `current_param` /
    /// `current_fn` — whatever the receiver, however the binding is written.
    ///
    /// The field list is that of the structs in `axle_hir`, read at run time
    /// rather than written here, so a stamp added there is covered at once. The
    /// accessor is the anchor because a field name alone (`ty`, `kind`, `name`)
    /// is far too common in codegen to be a subject: what makes the read one of
    /// these rules is that the value came from the HIR, not the spelling of the
    /// field.
    HirNodeFieldRead,
    /// An **assignment** whose target is a field the HIR node structs declare,
    /// reached through one of the addressing accessors — `f.uses_arena = true`,
    /// on an `f` a parameter or `current_fn` handed out.
    ///
    /// The write counterpart of [`Shape::HirNodeFieldRead`], anchored the same
    /// way and for the same reason: a field name alone is too common to be a
    /// subject, and a fact reaches the HIR through a node, not a spelling. The
    /// anchor also keeps the two apart where a field and a table share a name —
    /// a program-wide table is written by the analysis that fills it, and
    /// `program` is no node.
    HirNodeFieldWrite,
    /// A path ending in these segments, called or named: `TargetMachine::
    /// write_to_file`, `AddressSpace::default`. Matched right to left, so a
    /// row states only the segments that identify it.
    PathSuffix(&'static [&'static str]),
    /// A **construction** of one of these enum variants: `Kind::V { … }` or `Kind::V(…)`
    /// as a value. A pattern spells the same path and reads the variant, which is how
    /// every consumer works and is no finding.
    Constructs {
        of: &'static str,
        variants: &'static [&'static str],
    },
    /// A type or value named anywhere — the shape for "this crate has no
    /// business naming it at all".
    Ident(&'static str),
    /// Any identifier starting with this prefix — a family of symbols named as
    /// one, where writing each out would be a list to keep in step with the
    /// thing it names.
    IdentPrefix(&'static str),
    /// A call to `path` whose arguments hold a string literal containing one of
    /// `any_of`.
    ///
    /// The shape for "this process must not be spawned": the subject is the
    /// program named, and it is named as data, so no signature carries it.
    CallArgLiteral {
        path: &'static [&'static str],
        any_of: &'static [&'static str],
    },
    /// One `match` giving each of these path suffixes its **own arm** — a
    /// ladder resolved in full.
    ///
    /// Separate arms, because that is what a resolution is. A *projection*
    /// onto a coarser ladder collapses several rungs into one arm
    /// (`Public | File | Crate => Public`) and decides nothing new; it is the
    /// carve-out the rule has always had, and reading it as a violation is
    /// what a line scanner does when the rungs happen to be spelled apart.
    DistinctMatchArms(&'static [&'static [&'static str]]),
    /// A comparison (`==` / `!=`) on the `name` of a function the program's
    /// function table handed out — a `for f in …functions`, a
    /// `…functions.iter().find(|f| …)`, a closure applied to one of those.
    ///
    /// Anchored on the **table**, not on the field name: a `.name` comparison is
    /// not by itself about a function — an AST node's name, a class's, a trait's
    /// and an annotation's are compared the same way, and there the name *is*
    /// the subject. What makes one of these a finding is that the value came
    /// from the function table, where a synthesised stdlib stub and a user
    /// function can answer to the same display name.
    FunctionNameAsIdentity,
}

/// One confinement invariant.
pub struct Confinement {
    pub rule: Rule,
    /// The crates the rule is about.
    pub scope: Scope,
    /// The shape that may be written only at the door.
    pub shape: Shape,
    /// Path fragments that own the shape. A file whose repository-relative path
    /// contains one of these is the door.
    pub doors: &'static [&'static str],
    /// What the reader should do instead.
    pub remedy: &'static str,
}

/// The one folder that may read the HIR — the reading surface every CONV-001
/// rule concedes, where a function named after a fact *is* its single reader.
///
/// Named once so the confinement rows and `hir_walker_in_codegen` cannot
/// disagree on what "inside the reading surface" means: a fact-shaped
/// signature there is the reader being declared, not a lowerer deriving a fact,
/// and the sibling rule that bans the signature shape has to concede the same
/// door this table already does.
pub(crate) const READING_SURFACE_DOOR: &str = "axle_codegen_lowering/src/read/";

/// Where a release statement may be spelled.
const RELEASE_WRITERS: &[&str] = &[
    "axle_hir/src/build/release.rs",
    // What the program itself writes, before any pass has shaped it: `drop x`, and the
    // count intrinsic of an `unsafe` block.
    "axle_sema_lowering/src/hir_builder/stmt/drop_statement.rs",
    "axle_sema_lowering/src/hir_builder/expr/access_grp/pointer_ops.rs",
];

/// The confinement table — one row per invariant of this family.
pub const TABLE: &[Confinement] = &[
    Confinement {
        rule: Rule::ObjectEmitOutsideDoor,
        scope: CODEGEN_AND_KERNEL,
        shape: Shape::MethodCall(&["write_to_file"]),
        doors: &["axle_codegen_llvm_kernel/src/machine/emit.rs"],
        remedy: "emit through `axle_codegen_llvm_kernel::machine::verify_and_write`, or — \
                 from axle_codegen — through `binary::write_module`. A module written \
                 without that verification produces an object the linker accepts and \
                 the program does not survive, with no diagnostic naming either",
    },
    Confinement {
        rule: Rule::VisibilityResolvedTwice,
        scope: SEMA,
        shape: Shape::DistinctMatchArms(&[
            &["Visibility", "Derived"],
            &["Visibility", "File"],
            &["Visibility", "Crate"],
        ]),
        doors: &[
            // The resolver itself, which is the point.
            "hir_builder/visibility/",
            // The refusal's wording: it names each rung to say who *is*
            // admitted, which is prose about a verdict already reached.
            "error/msg/access.rs",
        ],
        remedy: "route the question through `hir_builder::visibility::is_visible_here`, \
                 which answers it once for a field and a method alike. Two readings of \
                 the ladder make a member reachable through one kind of access and \
                 refused through the other, with nothing red to say so",
    },
    Confinement {
        rule: Rule::LldReachedOutsideDoor,
        scope: LINKING,
        shape: Shape::IdentPrefix("axle_lld_link_"),
        doors: &["axle_codegen_llvm_kernel/src/machine/lld.rs"],
        remedy: "link through `axle_codegen_llvm_kernel::machine::lld_link`. Reaching the \
                 shim directly skips the poison flag that stops a second link running \
                 on state LLD has already declared spent — an image nothing reports as \
                 suspect",
    },
    Confinement {
        rule: Rule::LinkerSpawnedAsSubprocess,
        scope: LINKING,
        shape: Shape::CallArgLiteral {
            path: &["Command", "new"],
            // `cc` / `gcc` / `clang` are deliberately absent: that driver is not
            // a linker, it is what supplies `crt1.o`, the dynamic loader and the
            // sysroot search paths, none of which this compiler synthesises.
            any_of: &["lld-link", "ld.lld"],
        },
        doors: &["axle_codegen_llvm_kernel/src/machine/lld.rs"],
        remedy: "LLD is linked into this compiler; call it through \
                 `axle_codegen_llvm_kernel::machine::lld_link`. Spawning it puts `lld-link` \
                 back on the user's PATH as a requirement, which is the whole thing the \
                 in-process link removes",
    },
    Confinement {
        rule: Rule::BulkWriteOutsideFacade,
        scope: CODEGEN,
        shape: Shape::MethodCall(&["memset", "memcpy", "memmove"]),
        doors: &["axle_codegen_lowering/src/ctx/llvm_helpers.rs"],
        remedy: "emit it through `ProgramCodegen::memset_buffer` / `memcpy_buffer` / \
                 `memmove_buffer`, which drop the value caches the write invalidates. \
                 A load cached before the write otherwise answers from memory the write \
                 has already moved — a wrong value, with nothing red",
    },
    Confinement {
        rule: Rule::NodeKeyedProofTableInCodegen,
        scope: CODEGEN,
        // The intervals `range` recorded per node, and the guard operands per
        // `while`. A proof read by node id is lost by any pass that rebuilds the
        // node, and a missed lookup reads exactly like a fact never proven, so a
        // guard is dropped or kept with nothing red to say which.
        shape: Shape::FieldRead(&["nonneg_values", "loop_guard_ranges"]),
        doors: &[],
        remedy: "stamp the proof on the node that consumes it, from the sema pass that \
                 reads the table (`array_count_check_downgrade` is the model), and read \
                 that field. A table keyed by node id is a second, unguarded copy of \
                 what the node should carry",
    },
    Confinement {
        rule: Rule::HirReadOutsideReadingSurface,
        scope: CODEGEN,
        // `.indices` is the HIR pre-indexed: `TypeIndices` is computed from the
        // same program and holds the class member registry, so a lowerer opening
        // one of its maps is deciding exactly what the rule forbids.
        shape: Shape::FieldRead(&["hir", "indices"]),
        doors: &[
            // The reading surface itself; this IS the home.
            READING_SURFACE_DOOR,
            // The addressing layer `read/` is built on: `current_fn` / `type_def`
            // answer *which node*, `read/` answers *what it says*. A
            // bounds-checked lookup is not a decision.
            "axle_codegen_lowering/src/ctx/resolve.rs",
            // The three passes of the lowering walk the program's tables to
            // declare and emit: they iterate what a stamp describes, and
            // decide nothing from it.
            "axle_codegen_lowering/src/ctx/compile_passes.rs",
        ],
        remedy: "every fact codegen consumes was stamped by an `axle_sema` pass \
                 (CONV-001). Add a reader to `axle_codegen_lowering/src/read/` named after the fact \
                 and call it from the lowerer, so the fact has one reader. A read that \
                 would have to COMPUTE something is a decision, and belongs in sema",
    },
    Confinement {
        rule: Rule::HirReadOutsideReadingSurface,
        scope: CODEGEN,
        // The same invariant reached through the node itself: a value of one of
        // the node structs — handed out by an accessor, or arriving as a
        // parameter of that type — carries a fact without ever naming `cg.hir`.
        shape: Shape::HirNodeFieldRead,
        doors: &[
            // The reading surface itself.
            READING_SURFACE_DOOR,
            // The addressing layer that hands the node out: reading one of its
            // own fields where it is resolved is addressing, not a decision.
            "axle_codegen_lowering/src/ctx/resolve.rs",
            "axle_codegen_lowering/src/ctx/local_index.rs",
            // The unit partitioner sits outside the surface: its two questions
            // are what it decides *with*, before any codegen unit exists to
            // read a HIR fact for.
            "axle_codegen_lowering/src/units.rs",
        ],
        remedy: "the stamp is a fact: read it through a named reader in \
                 `axle_codegen_lowering/src/read/` (CONV-001) rather than off the node you hold. A \
                 `match` on the field is a decision codegen is taking, and it belongs \
                 in sema. The node's own `id` is the one exception — it addresses the \
                 node rather than saying anything about it",
    },
    Confinement {
        rule: Rule::FactWriteOutsideSetter,
        scope: SEMA_AND_HIR,
        shape: Shape::HirNodeFieldWrite,
        doors: &[
            // The declaring folder: where a stamp's field and its setter are
            // written together. A setter is the door because it can hold the
            // invariant the fact rests on; a bare assignment elsewhere cannot.
            "axle_hir/src/program/model/",
        ],
        remedy: "write the fact through the setter declared beside its field \
                 (`set_uses_arena`, `set_escapes`, …). A bare assignment gives the \
                 fact a second writer, and two writers of one fact diverge with no \
                 diagnostic — the drift CONV-001 forbids for readers, one level down",
    },
    Confinement {
        rule: Rule::ReleaseWrittenOutsideDoor,
        scope: SEMA_AND_HIR,
        shape: Shape::Constructs {
            of: "HirStmtKind",
            variants: &[
                "Free",
                "FreeArray",
                "DropArray",
                "DropOwnedObject",
                "DropTraitObject",
                "DropEnumPayload",
                "DropClosureEnv",
                "StackDtor",
                "StringFree",
                "ReclaimSlot",
                "CancelFutureHandle",
                "CloseStdlibHandle",
            ],
        },
        doors: RELEASE_WRITERS,
        remedy: "name the release (`axle_hir::build::Release`) and let `Release::statement_over` \
                 spell the statement. A second place that maps a value to its release \
                 statement forgets the null guard, the class or the slots the first one \
                 knows, and the two diverge as a leak or a double free",
    },
    Confinement {
        rule: Rule::ReleaseWrittenOutsideDoor,
        scope: SEMA_AND_HIR,
        shape: Shape::Constructs {
            of: "HirExprKind",
            variants: &["RefcountDec", "WeakDec"],
        },
        doors: RELEASE_WRITERS,
        remedy: "a count given back is a release: name it \
                 (`Release::Owned(ReleaseShape::Shared(..))`, `ReleaseShape::Weak`) and let \
                 `Release::statement_over` spell it",
    },
    Confinement {
        rule: Rule::FunctionNameAsIdentity,
        scope: NAME_TABLE_READERS,
        shape: Shape::FunctionNameAsIdentity,
        doors: &[
            // The name resolvers: they key on a qualified name (`Class::__ctor`,
            // `Class.member`) that no two functions share, and that is the door
            // the qualified convention exists to give them.
            "axle_hir/src/program/query/",
            // The stdlib metadata's own tables: a lookup there names an
            // *exported* symbol, which is what those tables are keyed by.
            "axle_hir_exports/src/",
            // The synthesis of a stub from an export: it scans the metadata's
            // export table, whose `functions` are keyed by the exported name.
            "axle_sema_lowering/src/hir_builder/stdlib_class/",
            // The editor and the introspection tools: the name is the request.
            "axle_lsp/",
            "axle_mcp/",
        ],
        remedy: "take the identity from the function itself — its `FunctionId`, or the \
                 member through `HirFunction::member_name` / `naming::short_method_name`. \
                 The HIR name is a display name: a stdlib method's synthesised stub \
                 carries its qualified key and a user function can spell the same \
                 member, so a comparison against a bare name decides about a spelling \
                 and a whole-table scan reads whichever was pushed first",
    },
];
