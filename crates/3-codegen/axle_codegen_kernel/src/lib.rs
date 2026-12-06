#![deny(unsafe_code)]
#![deny(unreachable_pub)]
//! Layer: L0 — Kernel — language-agnostic mechanism.
//! Depends on: axle_common (L1).
//!
//! LLVM IR construction kernel — the HIR-agnostic **mechanism** `axle_codegen`
//! builds its lowerers on. It owns the LLVM plumbing a back end would otherwise
//! repeat, and it names no Axle type: deciding *what* to emit stays with the
//! caller that reads the HIR, and this crate assembles what it is told to
//! (R-09).
//!
//! # The surface
//!
//! The root publishes namespaces, not names. Every item below reaches a caller
//! through exactly one of them — the implementation modules are private, so a
//! namespace is the only way in, and `deny(unreachable_pub)` makes an item no
//! namespace publishes a compile error rather than a door somebody meant to
//! open. Each namespace below documents what it answers.
//!
//! The namespaces exist so a call site can answer *where does this come from*.
//! A free function keeps its namespace the way `mem::take` does —
//! `downcast::expect_int(v)`, `types::array_type_of(elem, n)`,
//! `module::get_or_declare_fn(m, name, ty)` — while a type carries its own
//! domain and is written bare. A namespace groups by **job**, not by
//! source file: a file is one responsibility under a line cap, which makes
//! `builder/` two dozen of them — a distinction no caller has a use for. A
//! caller asks *how do I name a type*, not *which file holds the type family*,
//! so [`types`] is one namespace over several modules and [`ir`] one over
//! several more. The surface and the reasoning behind it are in the kernel
//! overview page.

mod alloc;
mod attr_plan;
mod attr_plan_validation;
mod attributes;
mod builder;
mod builtins;
mod cond_branch;
mod context;
mod counted_loop;
mod dense_map;
mod diamond;
mod emit;
mod fast_path;
mod globals;
mod identity;
mod intrinsics;
mod ir_module;
mod layout;
mod link;
mod link_needed;
mod lld;
mod loop_skeleton;
mod metadata;
mod native_ir;
mod passes;
mod redirect;
mod scoped_cache;
mod synth_fn;
mod tag_switch;
mod target;
mod units;
mod unwind;

#[cfg(test)]
mod tests;

/// The root, the carrier, and what they answer with.
///
/// [`Context`](ir::Context) is what a back end holds instead of LLVM's: it
/// opens a module, opens a [`Builder`](ir::Builder), and answers the type
/// family. A builder's `ir()` is the only way to a
/// [`FnBuilder`](ir::FnBuilder), which is the one type a lowerer then holds.
///
/// Everything the carrier hands back is a value carrying what a caller would
/// otherwise have to remember — a [`Block`](ir::Block) it can only emit into,
/// an [`Addr`](ir::Addr) that knows its pointee, a [`Cond`](ir::Cond) that is
/// an `i1`, a [`PhiSeal`](ir::PhiSeal) that must be closed.
///
/// The values themselves are here too, each naming what it is rather than the
/// enum LLVM sorts it into: a [`Value`](ir::Value) of a kind not yet narrowed,
/// the six kinds it narrows to, the [`Function`](ir::Function) and
/// [`Global`](ir::Global) a module defines, and — for what an attribute or a
/// metadata node attaches to — an [`Instruction`](ir::Instruction) or a
/// [`CallSite`](ir::CallSite).
pub mod ir {
    pub use crate::builder::{
        Addr, Array, Block, CallSite, Cond, ElemGep, Float, FloatOperand, FnBuilder, FromValue,
        Function, Global, Instruction, Int, IntOperand, IrError, IrResult, PhiSeal, Pointer,
        Struct, Value, Vector,
    };
    pub use crate::context::{Builder, Context};
}

/// Control flow, as regions rather than blocks.
///
/// Each is a shape a back end would otherwise assemble from `append` and
/// `cond_br`: open it, fill the arms, close it. All are `#[must_use]`, so a
/// region left open is a compile error and not a block without a terminator.
pub mod regions {
    pub use crate::cond_branch::{
        CondBranch, CondBranchElse, CondBranchLabels, CondGuard, CondGuardLabels, GuardChain,
        GuardChainLabels, GuardedEdge, NullGuard, NullGuardLabels,
    };
    pub use crate::counted_loop::{CountedLoop, CountedLoopLabels};
    pub use crate::fast_path::{FastPath, FastPathLabels};
    pub use crate::loop_skeleton::{LoopSkeleton, LoopSkeletonLabels};
    pub use crate::synth_fn::{SynthFn, SynthFnPlan};
    pub use crate::tag_switch::{TagSwitch, TagSwitchLabels};
}

/// Releasing what an abrupt exit owes, down to a floor.
///
/// A [`Floor`](unwinding::Floor) is a depth snapshot of a LIFO stack;
/// [`Pending`](unwinding::Pending) lifts the entries above it off the stack and
/// releases them newest first, either as copies or detached so an exit emitted
/// from inside one sees only what lies below. [`Termination`](unwinding::Termination)
/// says whether the walk ends once the block does.
pub mod unwinding {
    pub use crate::unwind::{Floor, Pending, Termination};
}

/// The guard skeleton, and the proof it mints.
///
/// A compare, a cold block that calls and never returns, and an ok block
/// execution resumes in. [`InBounds`](bounds::InBounds) is the claim minted by
/// one guard and spent by one address computation, so an `inbounds` cannot rest
/// on a compare about another index.
pub mod bounds {
    pub use crate::builder::{
        GuardAbort, GuardEmission, GuardLabels, GuardSplit, InBounds, IndexProof, IntBounds,
        ProofOrigin, RangeAssumeLabels, SplitLabels, WindowGuard, WindowGuardLabels,
    };
}

/// Calls, and the signatures they imply.
///
/// [`CallArgs`](calls::CallArgs) holds a call's operands and derives the
/// parameter types from them, so the two cannot be stated apart;
/// [`FnParams`](calls::FnParams) is the same builder where there are no values
/// yet.
///
/// [`Callee`](calls::Callee) is the resolved function value a call goes
/// through — a variant per shape, the fat one carrying its environment, so the
/// call and the signature derived from it cannot disagree.
pub mod calls {
    pub use crate::builder::{
        abi_fn_type, code_fn_type, nth_param, AbiParam, AbiReturn, ArgMismatch, CallArgs,
        CallShape, Callee, FnParams, ShapedReturn,
    };
}

/// Reading a value, or an instruction, back — fallibly.
///
/// The [`IrResult`](ir::IrResult) alternative to inkwell's panicking
/// `into_*_value()`: the caller states the operand-kind invariant it holds, and
/// a mismatch surfaces as a named refusal instead of a panic.
pub mod downcast {
    pub use crate::builder::{
        call_site_basic, expect_array_type, expect_float, expect_float_type, expect_int,
        expect_int_type, expect_ptr, expect_ptr_type, expect_struct, expect_struct_type,
        expect_vector, expect_vector_type, instruction_of,
    };
}

/// The LLVM types a back end names.
///
/// [`Types`](types::Types) is the family, reached from a
/// [`Context`](ir::Context) or from the carrier, and a width comes out of it as
/// an [`IntBits`](axle_common::IntBits) rather than a spelling — that is the
/// difference between the two that can be checked.
///
/// The free doors beside it settle a decision the site would otherwise re-make:
/// a fat pointer's field order, the refusal on a count past LLVM's `u32`, and
/// the constant an enum's tag-only case is.
pub mod types {
    pub use crate::builder::{
        array_type_of, fat_pointer_type, tag_first_constant, ArrayRepr, FloatBits, FloatRepr,
        FnRepr, IntRepr, Packing, PointerRepr, Repr, StructRepr, TypedAs, Types, VectorRepr,
    };
}

/// The relation, and how the operands are read.
///
/// A comparison names what it means in the language rather than LLVM's token,
/// and [`Signedness`](compare::Signedness) is what decides the answer where the
/// bits alone cannot.
pub mod compare {
    pub use crate::builder::{FloatCmp, IntCmp, OrderRel, Signedness};
}

/// Reconciling two widths that have to meet, and the flags that ride along.
///
/// Both halves of a widening are invisible once wrong: a site that moves the
/// wrong operand still type-checks and computes at the narrow width, and a `u32`
/// sign-extended sets thirty-two high bits an `and` then keeps.
pub mod widths {
    pub use crate::builder::{Abi64Encoding, FlaggedOp, IntWindow, IntWrapFlags, SignFill};
}

/// How far an operation synchronises.
///
/// A narrowing of LLVM's vocabulary to the scopes a back end has a use for.
pub mod atomics {
    pub use crate::builder::{CmpxchgOutcome, Ordering, RmwOp, SyncScope};
}

/// The fast-math bundle, and its stamping.
///
/// The layout, the opcode guard, and the refusal that guard licenses discarding.
/// *Which* bundle a source-level floating-point mode has earned stays with the
/// back end, because that names a type only the language has.
pub mod fp {
    pub use crate::builder::FastMath;
}

/// Word accesses into a byte buffer: the span guard, the unaligned load and
/// store, and the byte swap an order other than the target's needs.
pub mod word {
    pub use crate::builder::{ByteSwap, WordLoad, WordShape, WordSpan};
}

/// The prefetch hint, spelled as three independent axes.
///
/// Read or write, which cache, how local — three positional integers in LLVM's
/// intrinsic, and three named values here.
pub mod prefetch {
    pub use crate::builder::{PrefetchCache, PrefetchLocality, PrefetchRw, PrefetchSpec};
}

/// Heap allocation as one unit: the call, its attributes, and the refusal check.
pub mod heap {
    pub use crate::alloc::{emit_checked_alloc, AllocLabels, AllocRequest};
}

/// Annotating what was emitted: attributes, and metadata nodes.
///
/// What the IR already says, plus what the back end knows and LLVM cannot
/// re-derive. [`FnAttrPlan`](annotate::FnAttrPlan) is one function's attribute
/// set as comparable data, so a derivation is testable by equality with no LLVM
/// context in reach; [`apply_fn_plan`](annotate::apply_fn_plan) is the single
/// site that attaches one, and the one that screens a whole plan before
/// touching LLVM — an operand LLVM would reject, or two parameter entries
/// claiming one slot.
///
/// A metadata stamp needs no builder — it annotates an instruction that
/// already exists — so [`MdBuilder`](annotate::MdBuilder) holds the context
/// alone.
pub mod annotate {
    pub use crate::attr_plan::{
        allocator_plan, apply_allocator_attrs, apply_fn_plan, AllocSizePlan, FnAttrPlan,
        ParamAttrPlan, ReturnAttrPlan,
    };
    pub use crate::attributes::{
        apply_call_param_align, name_vector_variants, remove_fn_attr, set_call_site_conv, Access,
        AllocFnKind, AttrKind, MemoryEffectSpec, ProvenAlignment, ValueRange, VectorVariant,
        MAX_CLAIMABLE_ALIGN,
    };
    pub use crate::metadata::{MdBuilder, MdNode, MdOperand};
}

/// The translation unit, and defining or folding at its level.
///
/// [`Module`](module::Module) is the unit itself — the functions and globals it
/// declares, the linkage each carries, and the IR or bitcode it renders to.
/// Beside it: intrinsic declarations, a bitcode blob merged verbatim or by
/// need, a named Rust leaf folded into the IR as `available_externally` or
/// `linkonce_odr`, an allocator call redirected to its instrumented twin. Each
/// is keyed by symbol name, which is what makes a second request idempotent
/// instead of a second definition.
pub mod module {
    pub use crate::globals::{define_content_addressed, get_or_define_tls_global, GlobalScope};
    pub use crate::intrinsics::{
        get_or_create_global, get_or_declare_fn, int_intrinsic_symbol, vector_intrinsic_symbol,
    };
    pub use crate::ir_module::{Linkage, Module, TlsModel};
    pub use crate::link::{
        link_bitcode_module, ModuleLinkError, LL_ATTR_PROBE_STACK, LL_ATTR_TARGET_CPU,
        LL_ATTR_TARGET_FEATURES, LL_PROBE_STACK_INLINE_ASM,
    };
    pub use crate::link_needed::{bitcode_in_creation_order, link_bitcodes_by_need, NeededFold};
    pub use crate::native_ir::{NativeIrFoldError, NativeIrLeaf, NativeIrRegistry};
    pub use crate::redirect::redirect_symbols;
}

/// Target, optimisation, emission — from a module to a file.
///
/// The vocabulary of machine construction, in this crate's words rather than
/// LLVM's: [`Reloc`](machine::Reloc) names the two relocation models with a
/// linker half. Beside it the passes, the format, and the linker, driven in this
/// process so it cannot be a version other than the one the compiler was built
/// against.
pub mod machine {
    pub use crate::cleanup_function_passes;
    pub use crate::emit::{verify_and_write, BackendError, EmitFormat, EmitTimings};
    pub use crate::layout::AbiLayout;
    pub use crate::lld::{link as lld_link, Flavor as LldFlavor, LldError};
    pub use crate::passes::{run_pipeline, MergeFunctions, PassPipeline};
    pub use crate::target::{
        baseline_cpu, build_machine, build_machine_for_key, ensure_backends_for, host_cpu,
        host_triple, pin_reloc_flags, pin_to_triple, records_pic, Machine, MachineCache,
        MachineKey, OptLevel, Reloc, TargetMachineError, DEFAULT_RELOC, X86_64_BASELINE_FEATURES,
    };
    pub use crate::units::{emit_units, UnitEmitError};
}

/// Remembering a value, and the keys that find it again.
///
/// The identities are here rather than beside the types they name, because
/// that is what they are for: an [`SsaId`](caches::SsaId) exists so a cache can
/// key on a value LLVM gives no name to, and holding it apart from the caches
/// would be holding a key apart from its lock.
///
/// The scope is a property of the cache, not of a `clear()` somebody remembers
/// to call: a group invalidates by the scope each of its members declares.
pub mod caches {
    pub use crate::dense_map::DenseMap;
    pub use crate::identity::{LlvmTypeId, LlvmTypeIdentity, SsaId, SsaIdentity};
    pub use crate::scoped_cache::{
        BlockScoped, CacheScope, Clearable, FnScoped, ScopedCache, ScopedCacheSet,
    };
}

/// Routing a builtin id to the lowering registered for it.
///
/// Generic over carrier, argument, value and error, so it names no Axle type: a
/// back end registers each builtin with an arity contract and dispatches, and
/// the kernel validates the count and routes or hands back a shaped error.
pub mod dispatch {
    pub use crate::builtins::{Arity, BuiltinDispatcher, LowerFn};
}
