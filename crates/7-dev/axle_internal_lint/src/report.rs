//! What a pass produces, and how it reaches a reader.
//!
//! A finding is a claim about a specific construct in a specific file, and it
//! carries the thing the reader needs next: not "this is wrong" but what shape
//! it has and what to write instead. A rule whose message stops at the first
//! half is a rule people learn to skim.
//!
//! Findings are sorted by `(rule, file, line)` so two runs over the same tree
//! print the same report — a diffable output lets CI show *what changed*
//! rather than *that something is wrong*.

use std::fmt::Write as _;
use std::path::PathBuf;

/// The pass that produced a finding.
///
/// Stable strings: the key is what a report is grepped for and what a future
/// exception file would be written against, so renaming one is a behaviour
/// change and the tests pin the spelling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// CONV-021 — a `.unwrap()` call in production code.
    NoUnwrap,
    /// CONV-022 / CONV-023 — a panic-family macro, or a hollow `.expect("")`.
    NoPanicFamily,
    /// CONV-002 - a `match` on `.kind` outside the declared dispatchers.
    KindMatchOutsideDispatcher,
    /// CONV-001 / CONV-028 - a HIR visitor imported or implemented in codegen.
    HirVisitInCodegen,
    /// CONV-001 - a codegen signature deriving a fact from an HIR node.
    HirWalkerInCodegen,
    /// CONV-001 - a codegen call to an `axle_hir` fact-from-`&HirExpr` helper.
    HirFactCallInCodegen,
    /// CONV-005 / CONV-006 - an ABI symbol or an LLVM label spelled inline.
    InlineSymbolLiteral,
    /// A codegen `int_to_ptr` outside the sites where the `i64` is a real
    /// frontier — a pointer address rebuilt from an integer, with no provenance.
    IntToPtrSites,
    /// CONV-024 - a `Span::dummy()` in production.
    NoDummySpan,
    /// CONV-025 - a fabricated `TypeId(0)`.
    NoTypeIdZero,
    /// An `alloca` emitted outside the entry-block door.
    AllocaOutsideEntry,
    /// CONV-007 - a shared routing threshold declared outside `limits`.
    InlineThreshold,
    /// A stdlib handle class with the field and no operation on it.
    VestigialHandle,
    /// A foreign symbol bound by a second Axle declaration.
    SingleLibcBinding,
    /// The count of codegen `Unsupported` sites, against its baseline.
    UnsupportedRatchet,
    /// LLVM's object write, reached outside the kernel's verifying door.
    ObjectEmitOutsideDoor,
    /// The visibility ladder resolved outside its one resolver.
    VisibilityResolvedTwice,
    /// The LLD shim's symbol, named outside the kernel's linking door.
    LldReachedOutsideDoor,
    /// A linker binary handed to `Command::new`.
    LinkerSpawnedAsSubprocess,
    /// A bulk memory write that drops no value cache.
    BulkWriteOutsideFacade,
    /// The HIR, or a table derived from it, read outside `read/`.
    HirReadOutsideReadingSurface,
    /// A proof table keyed by `HirNodeId` read by codegen.
    NodeKeyedProofTableInCodegen,
    /// A decision axis no pass ever files a verdict on.
    SubjectHasNoProducer,
    /// A refusal (a `Blocker`) no pass ever produces.
    BlockerHasNoProducer,
    /// An environment read outside the caches `spawn` primes.
    EnvReadIsNotPrimed,
    /// An OS-facing `std` module named in the runtime leaf.
    StdInRuntimeLeaf,
    /// CONV-031 — a temporal or process marker in a production comment.
    TemporalMarker,
    /// CONV-031 — a comment pointing at the process documents.
    ProcessDocumentPointer,
    /// CONV-017 — a production file past the line cap.
    FileTooLong,
    /// CONV-016 - an id or a position carried as a bare integer.
    BareId,
    /// CONV-012 - a synthetic `self` prepended to a static call.
    StaticFnSelfArg,
    /// CONV-008 / CONV-009 - a message written at the site, or a `{:?}` type.
    DiagMessageInline,
    /// CONV-026 - an analysis-phase field written into a `HirFunction` literal.
    HandwrittenHirFunction,
    /// CONV-004 - a codegen-carrier field mirroring a fact a HIR node declares.
    EmitStateMirror,
    /// CONV-040 - a stamped HIR fact assigned bare, outside its named setter.
    FactWriteOutsideSetter,
    /// A panicking inkwell downcast outside the guarded door.
    PanickingDowncast,
    /// A production item written below the inline test module.
    TestModuleIsLast,
    /// A two-way branch emitted by hand instead of through a kernel region.
    RawCondBrOutsideRegion,
    /// An address space named in codegen instead of asked of the kernel.
    AddressSpaceOutsideKernel,
    /// A raw LLVM handle or `llvm_sys` call reached from codegen.
    RawLlvmHandleInCodegen,
    /// A synthesised helper function declared outside the kernel region.
    SynthFnOutsideRegion,
    /// A codegen folder names inkwell more times than its ceiling allows.
    InkwellDoesNotGrow,
    /// An IR op emitted on inkwell's builder instead of the kernel's.
    RawBuilderInCodegen,
    /// CONV-005 / CONV-006 / CONV-008 — a `pub` entry of a codegen SSOT table
    /// (`labels/` or `error/msg/`) that no call site reads.
    DeadSsotEntry,
    /// A `willreturn` or `memory(none)` row of the runtime-attribute table
    /// whose runtime body denies it.
    RuntimeAttrClaim,
    /// Two `axle_runtime` modules that name each other, outside the listed pairs.
    RuntimeModuleCycle,
    /// A top-level module of `axle_hir_core` or of `axle_hir` reading one in a
    /// layer above its own.
    HirModuleDirection,
    /// CONV-041 - a free function of sema that reads only an HIR shape.
    HirShapeFreeFnInSema,
    /// A function's `name` compared as an identity, off the program's function
    /// table. The HIR name is a display name — a stdlib method's stub and a user
    /// function can spell the same one — so a comparison against it decides
    /// about a spelling, not about a function.
    FunctionNameAsIdentity,
    /// A release statement spelled anywhere but in the one writer of them.
    ReleaseWrittenOutsideDoor,
    /// A `HirType` variant the classifier names and the handle-slot contract
    /// tests never sweep (or the reverse).
    HandleSlotListArity,
}

impl Rule {
    /// The name used in the report and on the command line.
    pub fn key(self) -> &'static str {
        match self {
            Rule::NoUnwrap => "no-unwrap",
            Rule::NoPanicFamily => "no-panic-family",
            Rule::KindMatchOutsideDispatcher => "kind-match-outside-dispatcher",
            Rule::HirVisitInCodegen => "hir-visit-in-codegen",
            Rule::HirWalkerInCodegen => "hir-walker-in-codegen",
            Rule::HirFactCallInCodegen => "hir-fact-call-in-codegen",
            Rule::InlineSymbolLiteral => "inline-symbol-literal",
            Rule::IntToPtrSites => "int-to-ptr-sites",
            Rule::NoDummySpan => "no-dummy-span",
            Rule::NoTypeIdZero => "no-typeid-zero",
            Rule::AllocaOutsideEntry => "alloca-outside-entry",
            Rule::InlineThreshold => "inline-threshold",
            Rule::VestigialHandle => "vestigial-handle",
            Rule::SingleLibcBinding => "single-libc-binding",
            Rule::UnsupportedRatchet => "unsupported-ratchet",
            Rule::ObjectEmitOutsideDoor => "object-emit-outside-door",
            Rule::VisibilityResolvedTwice => "visibility-resolved-twice",
            Rule::LldReachedOutsideDoor => "lld-reached-outside-door",
            Rule::LinkerSpawnedAsSubprocess => "linker-spawned-as-subprocess",
            Rule::BulkWriteOutsideFacade => "bulk-write-outside-facade",
            Rule::HirReadOutsideReadingSurface => "hir-read-outside-reading-surface",
            Rule::NodeKeyedProofTableInCodegen => "node-keyed-proof-table-in-codegen",
            Rule::SubjectHasNoProducer => "subject-has-no-producer",
            Rule::BlockerHasNoProducer => "blocker-has-no-producer",
            Rule::EnvReadIsNotPrimed => "env-read-is-not-primed",
            Rule::StdInRuntimeLeaf => "std-in-runtime-leaf",
            Rule::TemporalMarker => "temporal-marker",
            Rule::ProcessDocumentPointer => "process-document-pointer",
            Rule::FileTooLong => "file-too-long",
            Rule::BareId => "bare-id",
            Rule::StaticFnSelfArg => "static-fn-self-arg",
            Rule::DiagMessageInline => "diag-message-inline",
            Rule::HandwrittenHirFunction => "handwritten-hir-function",
            Rule::EmitStateMirror => "emit-state-mirror",
            Rule::FactWriteOutsideSetter => "fact-write-outside-setter",
            Rule::PanickingDowncast => "panicking-downcast",
            Rule::TestModuleIsLast => "test-module-is-last",
            Rule::RawCondBrOutsideRegion => "raw-cond-br-outside-region",
            Rule::AddressSpaceOutsideKernel => "address-space-outside-kernel",
            Rule::RawLlvmHandleInCodegen => "raw-llvm-handle-in-codegen",
            Rule::SynthFnOutsideRegion => "synth-fn-outside-region",
            Rule::InkwellDoesNotGrow => "inkwell-does-not-grow",
            Rule::RawBuilderInCodegen => "raw-builder-in-codegen",
            Rule::DeadSsotEntry => "dead-ssot-entry",
            Rule::RuntimeAttrClaim => "runtime-attr-claim",
            Rule::RuntimeModuleCycle => "runtime-module-cycle",
            Rule::HirModuleDirection => "hir-module-direction",
            Rule::HirShapeFreeFnInSema => "hir-shape-free-fn-in-sema",
            Rule::FunctionNameAsIdentity => "function-name-as-identity",
            Rule::ReleaseWrittenOutsideDoor => "release-written-outside-door",
            Rule::HandleSlotListArity => "handle-slot-list-arity",
        }
    }

    /// The convention the rule enforces, printed beside every finding so the
    /// reader can go read the rule rather than guess it from the message.
    ///
    /// A rule that holds no single CONV names its discipline instead — the
    /// reader still needs somewhere to go, and a `CONV-XXX` chosen for the
    /// shape of the field would send them to a rule that does not say this.
    pub fn conv(self) -> &'static str {
        match self {
            Rule::NoUnwrap => "CONV-021",
            Rule::NoPanicFamily => "CONV-022 / CONV-023",
            Rule::KindMatchOutsideDispatcher => "CONV-002",
            Rule::HirVisitInCodegen => "CONV-001 / CONV-028",
            Rule::HirWalkerInCodegen => "CONV-001",
            Rule::HirFactCallInCodegen => "CONV-001",
            Rule::InlineSymbolLiteral => "CONV-005 / CONV-006",
            Rule::IntToPtrSites => "a pointer keeps its provenance",
            Rule::NoDummySpan => "CONV-024",
            Rule::NoTypeIdZero => "CONV-025",
            Rule::AllocaOutsideEntry => "entry-block allocas",
            Rule::InlineThreshold => "CONV-007",
            Rule::VestigialHandle => "stdlib handle surface",
            Rule::SingleLibcBinding => "one binding per foreign symbol",
            Rule::UnsupportedRatchet => "codegen Unsupported debt",
            Rule::ObjectEmitOutsideDoor => "one verifying emit door",
            Rule::VisibilityResolvedTwice => "one visibility resolver",
            Rule::LldReachedOutsideDoor => "one linking door",
            Rule::LinkerSpawnedAsSubprocess => "the linker is linked in, not spawned",
            Rule::BulkWriteOutsideFacade => "a bulk write invalidates",
            Rule::HirReadOutsideReadingSurface => "CONV-001",
            Rule::NodeKeyedProofTableInCodegen => "CONV-001",
            Rule::SubjectHasNoProducer => "every axis is answered",
            Rule::BlockerHasNoProducer => "every refusal is answered",
            Rule::EnvReadIsNotPrimed => "the environment is read once",
            Rule::StdInRuntimeLeaf => "the runtime leaf carries no panic floor",
            Rule::TemporalMarker => "CONV-031",
            Rule::ProcessDocumentPointer => "CONV-031",
            Rule::FileTooLong => "CONV-017",
            Rule::BareId => "CONV-016",
            Rule::StaticFnSelfArg => "CONV-012",
            Rule::DiagMessageInline => "CONV-008 / CONV-009",
            Rule::HandwrittenHirFunction => "CONV-026",
            Rule::EmitStateMirror => "CONV-004",
            Rule::FactWriteOutsideSetter => "CONV-040",
            Rule::PanickingDowncast => "CONV-023",
            Rule::TestModuleIsLast => "CONV-017",
            Rule::RawCondBrOutsideRegion => "kernel regions",
            Rule::AddressSpaceOutsideKernel => "kernel doors",
            Rule::RawLlvmHandleInCodegen => "kernel doors",
            Rule::SynthFnOutsideRegion => "kernel regions",
            Rule::InkwellDoesNotGrow => "kernel doors",
            Rule::RawBuilderInCodegen => "kernel doors",
            Rule::DeadSsotEntry => "CONV-005 / CONV-006 / CONV-008",
            Rule::RuntimeAttrClaim => "a row is a claim about a body; the body has the last word",
            Rule::RuntimeModuleCycle => "the runtime's modules import one way",
            Rule::HirModuleDirection => "the HIR's modules read downward",
            Rule::HirShapeFreeFnInSema => "CONV-041",
            Rule::FunctionNameAsIdentity => "a display name is not an identity",
            Rule::ReleaseWrittenOutsideDoor => "a release is spelled in one place",
            Rule::HandleSlotListArity => "every classified variant is swept",
        }
    }

    /// Every rule, so the CLI enumerates rather than carries a hand-kept copy
    /// that can fall behind the enum.
    pub const ALL: &'static [Rule] = &[
        Rule::NoUnwrap,
        Rule::NoPanicFamily,
        Rule::KindMatchOutsideDispatcher,
        Rule::HirVisitInCodegen,
        Rule::HirWalkerInCodegen,
        Rule::HirFactCallInCodegen,
        Rule::InlineSymbolLiteral,
        Rule::IntToPtrSites,
        Rule::NoDummySpan,
        Rule::NoTypeIdZero,
        Rule::AllocaOutsideEntry,
        Rule::InlineThreshold,
        Rule::VestigialHandle,
        Rule::SingleLibcBinding,
        Rule::UnsupportedRatchet,
        Rule::ObjectEmitOutsideDoor,
        Rule::VisibilityResolvedTwice,
        Rule::LldReachedOutsideDoor,
        Rule::LinkerSpawnedAsSubprocess,
        Rule::BulkWriteOutsideFacade,
        Rule::HirReadOutsideReadingSurface,
        Rule::NodeKeyedProofTableInCodegen,
        Rule::SubjectHasNoProducer,
        Rule::BlockerHasNoProducer,
        Rule::EnvReadIsNotPrimed,
        Rule::StdInRuntimeLeaf,
        Rule::TemporalMarker,
        Rule::ProcessDocumentPointer,
        Rule::FileTooLong,
        Rule::BareId,
        Rule::StaticFnSelfArg,
        Rule::DiagMessageInline,
        Rule::HandwrittenHirFunction,
        Rule::EmitStateMirror,
        Rule::FactWriteOutsideSetter,
        Rule::PanickingDowncast,
        Rule::TestModuleIsLast,
        Rule::RawCondBrOutsideRegion,
        Rule::AddressSpaceOutsideKernel,
        Rule::RawLlvmHandleInCodegen,
        Rule::SynthFnOutsideRegion,
        Rule::InkwellDoesNotGrow,
        Rule::RawBuilderInCodegen,
        Rule::DeadSsotEntry,
        Rule::FunctionNameAsIdentity,
        Rule::ReleaseWrittenOutsideDoor,
        Rule::RuntimeAttrClaim,
        Rule::RuntimeModuleCycle,
        Rule::HirModuleDirection,
        Rule::HirShapeFreeFnInSema,
        Rule::HandleSlotListArity,
    ];
}

/// One violation: where it sits, what shape it has, and what to write instead.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub rule: Rule,
    /// Repository-relative, so a report is the same on every machine.
    pub file: PathBuf,
    pub line: usize,
    /// The construct as the pass reads it — an AST shape rendered back rather
    /// than the raw line, because the shape is what the rule is about and the
    /// line is only where it happens to sit.
    pub found: String,
    /// What makes it right. The half a reader acts on.
    pub remedy: String,
}

/// Every finding of one run.
#[derive(Debug, Default)]
pub struct Report {
    findings: Vec<Finding>,
}

impl Report {
    pub fn push(&mut self, finding: Finding) {
        self.findings.push(finding);
    }

    pub fn is_empty(&self) -> bool {
        self.findings.is_empty()
    }

    pub fn len(&self) -> usize {
        self.findings.len()
    }

    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }

    /// Every finding of one rule — how a test asks whether the pass under it
    /// fired, without depending on what the other passes did.
    pub fn of(&self, rule: Rule) -> Vec<&Finding> {
        self.findings.iter().filter(|f| f.rule == rule).collect()
    }

    /// Order the findings so two runs over one tree print the same text.
    pub fn sort(&mut self) {
        self.findings.sort();
    }

    /// The report a human reads, grouped by rule.
    pub fn render(&self) -> String {
        let mut out = String::new();
        let mut current: Option<Rule> = None;
        for f in &self.findings {
            if current != Some(f.rule) {
                if current.is_some() {
                    out.push('\n');
                }
                let _ = writeln!(out, "{} ({})", f.rule.key(), f.rule.conv());
                current = Some(f.rule);
            }
            let _ = writeln!(
                out,
                "  {}:{}: {}\n      {}",
                f.file.display(),
                f.line,
                f.found,
                f.remedy
            );
        }
        out
    }
}
