//! Methods of [`HirFunction`]: derived questions, the write doors of the facts
//! sema stamps, and the entry-point return-type promotion.

use std::collections::HashSet;

use axle_common::abi::{fn_name, runtime_fn};
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId};
use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;
use axle_hir_core::tables::atomics::AtomicLowering;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, FunctionAddress, HirFunctionKind,
    ParamPassing, Reach, SelfAbiKind, Wait,
};

use crate::program::model::binding::{self, HirParameter};
use crate::program::model::function::HirFunction;
use crate::program::HirAccessor;
use crate::stmt::HirBlock;

impl HirFunction {
    /// Raise [`Self::next_local_id`] to at least `floor`. The one door that
    /// writes the counter, so it never moves down past an id already handed out.
    pub fn raise_next_local_id(&mut self, floor: u32) {
        self.next_local_id = self.next_local_id.max(floor);
    }

    /// The member this function declares, without its class qualifier — `"write"`
    /// for a `HashMap.write`, the function's own name for a free one.
    ///
    /// A method's HIR name is qualified (`Class.member`, see [`axle_hir_core::naming`])
    /// uniformly, whether user-declared, an Axle-bodied stdlib method or the
    /// stub of an FFI one. A reader that means the *member* — a runtime hook
    /// lookup, a completion filter hiding `__release` — comes through here
    /// rather than testing a spelling the qualifier makes it miss.
    pub fn member_name(&self) -> &str {
        naming::short_method_name(&self.name)
    }

    /// The symbol the linker resolves this function by: the one its `@link`
    /// names when there is one, else its HIR name.
    pub fn linked_symbol(&self) -> &str {
        self.link_symbol.as_deref().unwrap_or(&self.name)
    }

    /// `true` when a call to this function never hands control back: a native
    /// binding to a runtime symbol on `axle_common::abi::runtime_fn::NEVER_RETURNS`.
    ///
    /// The identity is the bound symbol when the declaration names one
    /// (`@link(symbol = …)`, which is how `exit` and `panicMsg` reach the
    /// runtime), else the Axle name read through the catalogue row that binds it
    /// to a symbol. A function with a body, or a name no row declares, answers
    /// `false`: only the runtime's binding ends the path, never a function that
    /// merely shares its name.
    pub fn never_returns(&self) -> bool {
        if !self.is_native {
            return false;
        }
        match self.link_symbol.as_deref() {
            Some(symbol) => runtime_fn::never_returns(symbol),
            None => runtime_fn::never_returns_axle(&self.name),
        }
    }

    /// A placeholder function reserving a `FunctionId` slot before its real
    /// signature and body are known: `Free` kind, empty body, every analysis
    /// field defaulted. `push_function` assigns the real id at push time, so a
    /// pre-filled `id` would mislead — it is left at its `Default`.
    pub fn placeholder(name: String, span: Span) -> Self {
        Self {
            kind: HirFunctionKind::Free,
            name,
            body: HirBlock::empty(span),
            span,
            ..Default::default()
        }
    }

    /// The parameter that carries the implicit receiver, if this function has
    /// one.
    ///
    /// **The single point that answers "which parameter is `self`".** Both
    /// facts it reads are *declared* by the pass that gave the function its
    /// receiver, never recovered from a spelling: comparing `p.name` with
    /// `"self"` would turn every receiver into an ordinary parameter on a rename
    /// of that convention, which is how `nocapture` / `readonly` gets stamped on
    /// a receiver written through.
    ///
    /// Two facts because the producers stamp different ones:
    ///
    /// * [`HirFunctionKind::self_param`] — the AST→HIR builder names the
    ///   receiver's [`ParamId`] on every method, constructor and destructor.
    /// * [`Self::self_abi`] — stated instead by the two producers that leave the
    ///   kind `Free`: a stdlib method synthesised from metadata (call-site
    ///   dispatch reads `Free` to decide whether to inject a receiver) and a
    ///   trait-default or primitive impl-block body. Anything but
    ///   [`SelfAbiKind::None`] is a receiver, always `params[0]`.
    ///
    /// A free function or a `static fn` has none: its first parameter is an
    /// ordinary argument.
    pub fn receiver_param(&self) -> Option<ParamId> {
        if let Some(id) = self.kind.self_param() {
            return Some(id);
        }
        if self.self_abi == SelfAbiKind::None {
            return None;
        }
        self.params.first().map(|p| p.id)
    }

    /// The ids of the locals whose `stamp` reads `true`.
    ///
    /// The shape every `LocalId`-keyed verdict a pass is handed takes: read off
    /// each binding's own field, so the fact travels with the node rather than
    /// being looked up by id in a table a later re-materialisation would leave
    /// behind.
    pub fn locals_stamped(&self, stamp: impl Fn(&binding::HirLocal) -> bool) -> HashSet<LocalId> {
        self.locals
            .iter()
            .filter(|local| stamp(local))
            .map(|local| local.id)
            .collect()
    }

    /// `true` when the caller reads what the body evaluates to — its tail
    /// expression is the returned value, so a pass may not take it out of
    /// `result` and leave the function without one.
    pub fn body_yields_value(&self) -> bool {
        !matches!(self.return_type, HirType::Unit)
    }

    /// `true` when the stamped [`Self::visibility`] is [`Visibility::Private`] —
    /// see the field for why the privacy convention makes a private method's
    /// call sites enumerable. The `__`→`Private` derivation itself happens once,
    /// at build time ([`Visibility::of_member_name`]).
    pub fn is_private(&self) -> bool {
        matches!(self.visibility, Visibility::Private)
    }

    /// `true` when this function is a class's constructor — the one body that
    /// runs before the object is seen, which an analysis deriving a class
    /// invariant reads apart from the methods.
    pub fn is_constructor(&self) -> bool {
        matches!(self.kind, HirFunctionKind::Constructor { .. })
    }

    /// `true` when this build holds a body for the function: it is not a
    /// native, and no reachability verdict dropped it.
    pub fn holds_a_body(&self) -> bool {
        !self.is_native && self.reach == Reach::Reached
    }

    /// `true` when the body is still the synchronous one the author wrote — what
    /// a whole-program pass that rewrites bodies or stamps facts about them may
    /// touch.
    ///
    /// The three refusals share one failure shape: the pass would read control
    /// flow that is not the source's, or re-decide a placement already
    /// decided. A **native** fn has no body at all; an **async** body has been
    /// rewritten into a state machine by `async_lowering`; a **carried** body
    /// was rebuilt from a precompiled generic's template and already holds the
    /// drop / refcount / escape decisions the stdlib build made, so re-deciding
    /// them desyncs them (double free, unbalanced refcount, free of a stack
    /// pointer).
    ///
    /// A fourth has nothing to rewrite: a function no run can reach
    /// ([`Reach::Unreached`]) lost its body when it was stamped.
    ///
    /// A pass whose own question *is* about one of the three — the frame
    /// layout, the carried template — reads [`crate::program::HirProgram::functions`]
    /// directly.
    pub fn is_rewritable_body(&self) -> bool {
        !self.is_native && !self.is_async && !self.carried_body && self.reach == Reach::Reached
    }

    /// `true` when this function's `body` is the program's source-level control
    /// flow — what a pass that reads statement order may analyse.
    ///
    /// Three shapes answer `false`: a **native** shim has no body at all; an
    /// **async** body holds the `while(true)` dispatch machine `async_lowering`
    /// built, so its order is the machine's, not the source's; a **template**
    /// body ([`Self::is_template_body`]) is emitted by no one — its
    /// monomorphised instances carry the work, so a fact stamped here reaches
    /// no machine code.
    ///
    /// A fourth has no control flow left to read: a function no run can reach
    /// ([`Reach::Unreached`]) lost its body when it was stamped, so a fact
    /// derived from it would be a fact about an empty block.
    ///
    /// Neither door implies the other: [`Self::is_rewritable_body`] refuses a
    /// carried body that a reader may still analyse, and admits a template body
    /// this one refuses.
    pub fn is_source_body(&self) -> bool {
        !self.is_native && !self.is_async && !self.is_template_body && self.reach == Reach::Reached
    }

    /// `true` when this function's stores into bounded slots are judged by the
    /// window proof and the contract check: a body the program itself owns, async
    /// and template bodies included.
    ///
    /// Three exclusions: a native function (no body to read), a carried body
    /// (judged in the crate that wrote it), and a function no run can reach
    /// ([`Reach::Unreached`], whose body was emptied).
    pub fn is_window_judged_body(&self) -> bool {
        !self.is_native && !self.carried_body && self.reach == Reach::Reached
    }

    /// `true` when this kind of function may take a `mut` struct parameter by
    /// address ([`ParamPassing::ByAddress`]).
    ///
    /// Not an `extern "C"` function, whose record parameter the C convention
    /// classifies into registers; not an `async fn`, whose frame owns its
    /// arguments; not a function value's code, whose indirect callers know a
    /// signature without a passing; not a constructor or destructor, whose
    /// callers are the allocation sites.
    pub fn admits_by_address_params(&self) -> bool {
        let callers_know_the_address = !matches!(
            self.kind,
            HirFunctionKind::Constructor { .. } | HirFunctionKind::Destructor { .. }
        );
        callers_know_the_address
            && !self.is_native
            && !self.c_export
            && !self.is_async
            && self.async_frame.is_none()
            && self.closure_env.is_none()
    }

    /// `true` when some parameter is passed by address.
    pub fn has_by_address_param(&self) -> bool {
        self.params
            .iter()
            .any(|p| p.passing == ParamPassing::ByAddress)
    }

    /// Iterator over parameters declared `mut<T>`. Used by the
    /// E0281-emitting walker that flags `mut<T>` params declared
    /// but never assigned in the body.
    pub fn mut_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Mutable)
    }

    /// Stamp [`Self::escapes`] — the fact's one write door (CONV-040).
    /// `hir_analyses::may_throw` is the single pass that concludes it.
    pub fn set_escapes(&mut self, escapes: axle_hir_core::verdict::ErrorMask) {
        self.escapes = escapes;
    }

    /// Whether the body may let an exception out to its caller: some class
    /// can leave it ([`Self::escapes`] is not empty).
    ///
    /// A projection of the mask, not a second carrier, so it cannot disagree
    /// with what `call_effects` and `failure_record` read. An unanalysed
    /// function answers `false`, the direction that drops a poll; see
    /// [`crate::program::HirProgram::may_throw_for`] for why that window stays closed.
    pub fn may_throw(&self) -> bool {
        !self.escapes.is_empty()
    }

    /// Stamp [`Self::reach`] — the fact's one write door (CONV-040).
    /// `hir_passes::reach` is the single pass that concludes it.
    ///
    /// An unreached function loses its body and its locals here, in the same
    /// step, so no reader can meet a function stamped unreached that still
    /// carries code a later pass would analyse.
    pub fn set_reach(&mut self, reach: Reach) {
        self.reach = reach;
        if reach == Reach::Unreached {
            self.body = HirBlock::new(Vec::new(), self.body.span);
            self.locals.clear();
        }
    }

    /// Stamp [`Self::accessor`] — the fact's one write door (CONV-040).
    /// `hir_analyses::bounds::relational::interproc::accessor_stamp` is the
    /// single pass that concludes it; `None` records that the body is not one.
    pub fn set_accessor(&mut self, accessor: Option<HirAccessor>) {
        self.accessor = accessor;
    }

    /// Stamp [`Self::returns_fresh_alloc`] — the fact's one write door.
    ///
    /// Three passes conclude it: `hir_passes::drop_insertion` from the return
    /// paths, `hir_passes::async_lowering` when it replaces the declared return
    /// with a resume code, and the stdlib synthesis that re-states an extern's
    /// stamp. Several writers on one fact is the case CONV-040 names a door
    /// for, so `git grep set_returns_fresh_alloc` states who concluded it.
    pub fn set_returns_fresh_alloc(
        &mut self,
        returns_fresh_alloc: axle_hir_core::stamp::Stamped<bool>,
    ) {
        self.returns_fresh_alloc = returns_fresh_alloc;
    }

    /// Stamp [`Self::atomic_lowering`] — the fact's one write door.
    /// `hir_analyses::atomic_lowering` is the single pass that concludes it.
    pub fn set_atomic_lowering(&mut self, atomic_lowering: Option<AtomicLowering>) {
        self.atomic_lowering = atomic_lowering;
    }

    /// Stamp [`Self::async_frame_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the locals it hoists into
    /// the frame.
    pub fn set_async_frame_drops(&mut self, async_frame_drops: Vec<AsyncFrameDrop>) {
        self.async_frame_drops = async_frame_drops;
    }

    /// Stamp [`Self::async_array_drops`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the array releases it finds
    /// in the frame-rewritten body.
    pub fn set_async_array_drops(&mut self, async_array_drops: Vec<AsyncFrameArrayDrop>) {
        self.async_array_drops = async_array_drops;
    }

    /// Stamp [`Self::async_result_drop`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it from the logical return type
    /// it replaces with a resume code.
    pub fn set_async_result_drop(&mut self, async_result_drop: Option<AsyncDropKind>) {
        self.async_result_drop = async_result_drop;
    }

    /// Stamp [`Self::return_nullability`] — the fact's one write door.
    /// `hir_passes::local_nullability` is the single pass that concludes it.
    pub fn set_return_nullability(
        &mut self,
        return_nullability: axle_hir_core::verdict::PointerNullability,
    ) {
        self.return_nullability = return_nullability;
    }

    /// Stamp [`Self::async_frame`] — the fact's one write door.
    /// `hir_passes::async_lowering` concludes it when it replaces the body with
    /// the resume state machine over this frame type.
    pub fn set_async_frame(&mut self, async_frame: Option<axle_hir_core::ids::TypeId>) {
        self.async_frame = async_frame;
    }

    /// Stamp [`Self::effective_return_type`] outside the `main` promotion rule.
    /// `hir_passes::async_lowering` is the single caller: the resume function
    /// returns the `i64` resume code, not the logical `T`.
    pub fn set_effective_return_type(&mut self, effective_return_type: HirType) {
        self.effective_return_type = effective_return_type;
    }

    /// Stamp [`Self::wait`] after construction — the one write door once the
    /// function exists. A source function states it in its literal, read off
    /// its own `@wait`; an import synthesised from stdlib metadata states it
    /// here, from the export that carried it.
    pub fn set_wait(&mut self, wait: Wait) {
        self.wait = wait;
    }

    /// Stamp [`Self::writes_when_called`] — the fact's one write door
    /// (CONV-040). `hir_analyses::callee_writes` is the single pass that
    /// concludes it, once per window, overwriting every function.
    pub fn set_writes_when_called(&mut self, writes: axle_hir_core::verdict::CalleeWrites) {
        self.writes_when_called = writes;
    }

    /// Stamp [`Self::trait_release_body`] — the fact's one write door.
    /// `hir_passes::dispatch::shared_trait_destroy` is the single pass that concludes it.
    pub fn set_trait_release_body(
        &mut self,
        trait_release_body: axle_hir_core::verdict::TraitReleaseBody,
    ) {
        self.trait_release_body = trait_release_body;
    }

    /// Stamp [`Self::return_pointer_claim`] — the fact's one write door.
    /// `hir_analyses::return_pointer_claim` is the single pass that concludes it.
    pub fn set_return_pointer_claim(&mut self, claim: axle_hir_core::verdict::ReturnPointerClaim) {
        self.return_pointer_claim = claim;
    }

    /// Stamp `effective_return_type` from the source return type and the
    /// C-runtime `void main() → i32 main()` promotion rule.
    ///
    /// Sema runs this on every function through
    /// `hir_analyses::main_signature::run`; it lives on the HIR type so a fixture
    /// building a `HirFunction` directly applies the same rule without sema.
    ///
    /// An async resume function is the third case: `lower_async` already turned
    /// it into a coroutine state machine with the `i64 (ptr)` resume ABI, and this
    /// analysis runs *after* that transform, so it must keep the `I64`. Promoting
    /// back to the logical `T` would declare the function `T` while its body
    /// returns `i64`, a type mismatch that runs by accident at `-O0` (eax/rax
    /// overlap) and fails LLVM ISel under optimisation.
    pub fn promote_main_signature(&mut self) {
        self.effective_return_type = self.promoted_effective_return_type();
    }

    /// The effective return type [`Self::promote_main_signature`] would stamp,
    /// computed from `async_frame` / `name` / `return_type` alone, so a caller
    /// that bypassed `main_signature::run` gets it without cloning the function.
    /// `promote_main_signature` delegates here to keep the rule single-sourced.
    pub fn promoted_effective_return_type(&self) -> HirType {
        if self.async_frame.is_some() {
            HirType::I64
        } else if self.is_program_entry() && matches!(self.return_type, HirType::Unit) {
            HirType::I32
        } else {
            self.return_type.clone()
        }
    }

    /// `true` for the program's entry point.
    ///
    /// The single place the entry-point naming convention is read: the
    /// return-type promotion, the SIMD / class-registry / hash-seed prologues,
    /// the non-negative-parameter gate and the exit policy all ask it, so a
    /// change to the convention is made once and no site silently stops
    /// recognising the entry point.
    ///
    /// A method rather than a stamped field on purpose: a fixture that bypassed
    /// sema asks before any analysis has run, and a field would answer `false`
    /// there.
    pub fn is_program_entry(&self) -> bool {
        self.name == fn_name::MAIN
    }

    /// `true` when every call to the function is a direct call this program
    /// compiles: no foreign caller (native, C export, the program entry) and no
    /// call through a function value, given whether its address is taken.
    pub fn reachable_only_by_direct_calls(&self, address: FunctionAddress) -> bool {
        let reached_from_outside = self.is_native || self.c_export || self.is_program_entry();
        match address {
            FunctionAddress::Taken => false,
            FunctionAddress::NotTaken => !reached_from_outside,
        }
    }
}

#[cfg(test)]
mod promote_signature_tests {
    use axle_hir_core::ids::TypeId;

    use super::*;

    #[test]
    fn test_promote_main_signature_async_resume_stays_i64() {
        // The async-lowering transform set the i64 resume ABI; this
        // analysis runs after it and must not promote it back to the
        // logical `T` (the -O>=1 "Cannot emit physreg copy" regression).
        let mut f = HirFunction {
            name: "leaf".to_string(),
            return_type: HirType::I32,
            async_frame: Some(TypeId::new(15)),
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::I64);
    }

    #[test]
    fn test_promote_main_signature_void_main_becomes_i32() {
        let mut f = HirFunction {
            name: fn_name::MAIN.to_string(),
            return_type: HirType::Unit,
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::I32);
    }

    fn native_named(name: &str, link_symbol: Option<&str>) -> HirFunction {
        HirFunction {
            name: name.to_string(),
            link_symbol: link_symbol.map(str::to_string),
            is_native: true,
            ..Default::default()
        }
    }

    #[test]
    fn test_never_returns_follows_the_bound_symbol_not_the_spelling() {
        // `panicMsg` reaches the runtime through `@link(symbol = "axle_panic_msg")`;
        // its Axle name is on no catalogue row, its symbol is on the list.
        assert!(native_named("panicMsg", Some("axle_panic_msg")).never_returns());
        assert!(native_named("exit", Some("__axle_exit")).never_returns());
        // The same spelling bound to a symbol that returns is not on the list.
        assert!(!native_named("exit", Some("a_symbol_that_returns")).never_returns());
    }

    #[test]
    fn test_never_returns_unbound_native_reads_the_catalogue_row_of_its_name() {
        assert!(native_named("exit", None).never_returns());
        assert!(!native_named("panicMsg", None).never_returns());
    }

    #[test]
    fn test_never_returns_a_function_with_a_body_is_not_the_runtime_one() {
        let user_exit = HirFunction {
            name: "exit".to_string(),
            is_native: false,
            ..Default::default()
        };
        assert!(!user_exit.never_returns());
    }

    #[test]
    fn test_default_self_abi_is_a_free_function_that_strips_nothing() {
        // The conservative shape: a `HirFunction` built without a receiver has
        // none, so the LLVM signature drops no leading parameter. Defaulting to
        // the stripping variant would declare every unstamped function one
        // parameter short of its call sites.
        let f = HirFunction::default();
        assert_eq!(f.self_abi, SelfAbiKind::None);
        assert_eq!(f.self_abi.stripped_leading_params(), 0);
    }

    #[test]
    fn test_self_abi_survives_a_metadata_round_trip() {
        // The receiver shape is an ABI contract, not a re-derivable conclusion:
        // a carried stdlib method body monomorphised in a user compilation must
        // arrive with the same receiver it was declared with.
        let synthesized = SelfAbiKind::SynthesizedNotPassed;
        let f = HirFunction {
            name: "m".to_string(),
            self_abi: synthesized,
            ..Default::default()
        };
        let cfg = bincode::config::standard();
        let bytes = bincode::serde::encode_to_vec(&f, cfg).expect("encode");
        let (back, _): (HirFunction, usize) =
            bincode::serde::decode_from_slice(&bytes, cfg).expect("decode");
        assert_eq!(back.self_abi, synthesized);
        assert_eq!(back.self_abi.stripped_leading_params(), 1);
    }

    #[test]
    fn test_promote_main_signature_plain_fn_keeps_return_type() {
        let mut f = HirFunction {
            name: "compute".to_string(),
            return_type: HirType::F64,
            ..Default::default()
        };
        f.promote_main_signature();
        assert_eq!(f.effective_return_type, HirType::F64);
    }

    #[test]
    fn test_raise_next_local_id_never_moves_the_counter_down() {
        let mut f = HirFunction::default();
        f.raise_next_local_id(5);
        f.raise_next_local_id(3);
        assert_eq!(f.next_local_id, 5);
    }
}
