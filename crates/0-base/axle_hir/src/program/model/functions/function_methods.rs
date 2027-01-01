//! Methods of [`HirFunction`]: derived questions and the entry-point
//! return-type promotion.

use std::collections::{HashMap, HashSet};

use axle_common::abi::{fn_name, runtime_fn};
use axle_common::OwnershipKind;
use axle_diagnostics::Span;
use axle_hir_core::ids::{LocalId, ParamId, TypeId};
use axle_hir_core::naming;
use axle_hir_core::naming::Visibility;
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    CallerElements, FunctionAddress, HirFunctionKind, LaunchJoins, LocalRole, ParamPassing, Reach,
    SelfAbiKind, Wait,
};

use crate::program::model::binding::{self, HirLocal, HirParameter};
use crate::program::model::function::HirFunction;
use crate::stmt::HirBlock;

impl HirFunction {
    /// The local `id` names, when the function declares one: a `for … of`
    /// induction holds an id and no local.
    pub fn local(&self, id: LocalId) -> Option<&HirLocal> {
        self.locals.iter().find(|local| local.id == id)
    }

    /// Whether `binder`, which a pattern declares, names something inside the value it was
    /// matched out of. A number is a copy, and a payload the binder took away is its own
    /// ([`HirLocal::binder_owns_payload`]).
    pub fn binds_inside_what_it_matches(&self, binder: LocalId) -> bool {
        self.local(binder)
            .is_none_or(|local| !local.binder_owns_payload && !local.ty.is_primitive_or_void())
    }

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

    /// The parameters the caller hands over for good (`own`).
    pub fn own_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|param| param.ownership == OwnershipKind::Owned)
    }

    /// The array parameters every caller hands over with the objects in their slots.
    pub fn params_owning_their_elements(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|param| param.caller_elements == CallerElements::SolelyOwned)
    }

    /// The name as its declaration writes it: a method is registered under its
    /// class, and a static function is reached with `::`.
    pub fn written_name(&self) -> String {
        let name = self.name.rsplit("::").next().unwrap_or(&self.name);
        match self.kind.is_static_method() {
            true => name.replacen('.', "::", 1),
            false => name.to_owned(),
        }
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

    /// The ids of the locals the compiler minted for `role`.
    pub fn locals_in_role(&self, role: LocalRole) -> HashSet<LocalId> {
        self.locals_stamped(|local| local.role == role)
    }

    /// The ids of the locals lent to a task that every normal exit waits for.
    pub fn locals_lent_to_joined_tasks(&self) -> HashSet<LocalId> {
        self.locals_stamped(|local| local.launch_joins == LaunchJoins::AwaitedAtEveryNormalExit)
    }

    /// The locals a task may still read where the body raises, each with what is known of
    /// its launches.
    pub fn locals_lent_to_tasks(&self) -> HashMap<LocalId, LaunchJoins> {
        let lent = self
            .locals
            .iter()
            .filter(|local| local.launch_joins != LaunchJoins::Unproven);
        lent.map(|local| (local.id, local.launch_joins)).collect()
    }

    /// The ids of the `match` binders that took the payload over from the scrutinee.
    pub fn binders_owning_their_payload(&self) -> HashSet<LocalId> {
        self.locals_stamped(|local| local.binder_owns_payload)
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

    /// Whether every parameter states what the body keeps of it
    /// ([`HirParameter::body_keep`](crate::program::HirParameter::body_keep)), so that nobody
    /// has to read the body to know.
    pub fn states_what_it_keeps(&self) -> bool {
        self.params.iter().all(|param| param.body_keep.is_some())
    }

    /// Whether a call of this function may run a body this build does not hold.
    ///
    /// A native shim that returns cannot reach an Axle field. One that parks the task
    /// lets another task store into it meanwhile.
    pub fn may_run_an_unseen_body(&self) -> bool {
        match (self.holds_a_body(), self.is_native, self.wait) {
            (true, _, _) => false,
            (false, false, _) => true,
            (false, true, Wait::Parks) => true,
            (false, true, Wait::Returns) => false,
        }
    }

    /// `true` when the body is compiled as a state machine, lowered or not.
    pub fn is_machine(&self) -> bool {
        self.machine.is_machine()
    }

    /// The class of the machine's frame, once the body is a resume function.
    pub fn machine_frame(&self) -> Option<TypeId> {
        self.machine.frame()
    }

    /// `true` when the body is still the synchronous one the author wrote, so a
    /// whole-program pass may rewrite it or stamp facts about it.
    ///
    /// Four bodies refuse. A **native** fn has no body. A **machine** body was rewritten
    /// by `machine_lowering`. A **carried** body already holds the drop, refcount and
    /// escape decisions of the stdlib build, and deciding them again desyncs them (a
    /// double free or an unbalanced count). An **unreached** body was emptied when it was
    /// stamped. A pass whose question is about one of these reads
    /// [`crate::program::HirProgram::functions`] directly.
    pub fn is_rewritable_body(&self) -> bool {
        !self.is_native && !self.is_machine() && !self.carried_body && self.reach == Reach::Reached
    }

    /// `true` when the body still reads as the source wrote it and this build
    /// decided what it releases: [`Self::is_rewritable_body`], with a machine
    /// nothing has cut yet.
    ///
    /// For a proof about what a body returns or stores. A machine hands its
    /// caller what the function it was copied from does, so a proof that skips
    /// it leaks in a launched function what it releases in a called one.
    pub fn reads_as_written(&self) -> bool {
        self.holds_a_body() && !self.carried_body && self.machine_frame().is_none()
    }

    /// `true` when the `body` is the program's source-level control flow, which a pass that
    /// reads statement order may analyse.
    ///
    /// Four shapes answer `false`. A **native** fn has no body. A **machine** runs the
    /// dispatch loop `machine_lowering` built, so its order is not the source's. A
    /// **template** is emitted by no one: its instances carry the work. An **unreached**
    /// body was emptied.
    ///
    /// Neither this door nor [`Self::is_rewritable_body`] implies the other: a carried body
    /// may be read and not rewritten, a template body rewritten and not read.
    pub fn is_source_body(&self) -> bool {
        !self.is_native
            && !self.is_machine()
            && !self.is_template_body
            && self.reach == Reach::Reached
    }

    /// `true` when this function's stores into bounded slots are judged by the
    /// window proof and the contract check: a body the program itself owns, machine
    /// and template bodies included.
    ///
    /// Three exclusions: a native function (no body to read), a carried body
    /// (judged in the crate that wrote it), and a function no run can reach
    /// ([`Reach::Unreached`], whose body was emptied).
    pub fn is_window_judged_body(&self) -> bool {
        !self.is_native && !self.carried_body && self.reach == Reach::Reached
    }

    /// `true` when this kind of function may take a `mut` struct or tuple by
    /// address ([`ParamPassing::ByAddress`]), where it would otherwise cross as an
    /// aggregate.
    ///
    /// Not an `extern "C"` function, whose record parameter the C convention
    /// classifies into registers; not a machine, whose frame owns its
    /// arguments; not a function value's code, whose indirect callers know a
    /// signature without a passing; not a constructor or destructor, whose
    /// callers are the allocation sites.
    pub fn admits_by_address_params(&self) -> bool {
        !self.kind.runs_without_a_call()
            && !self.is_native
            && !self.c_export
            && !self.is_machine()
            && self.closure_env.is_none()
    }

    /// `true` when this kind of function may take a `mut T[N]` by address.
    ///
    /// A fixed array crosses as a pointer under every convention, so a constructor
    /// and an `extern "C"` function take the caller's storage with no change to
    /// their signature. A machine still owns its arguments, and a function value's
    /// callers still know no passing.
    pub fn admits_by_address_arrays(&self) -> bool {
        !self.is_machine() && self.closure_env.is_none()
    }

    /// `true` when some parameter is passed by address.
    pub fn has_by_address_param(&self) -> bool {
        self.params
            .iter()
            .any(|p| p.passing == ParamPassing::ByAddress)
    }

    /// `true` when some parameter is passed by a read-only address.
    pub fn has_read_only_address_param(&self) -> bool {
        self.read_only_address_params().next().is_some()
    }

    /// `true` when the parameter `id` is declared here and passed by a
    /// read-only address: the storage a call may hand on without copying it.
    ///
    /// The one definition of a function's read-only parameters: the forwarding
    /// analysis, the tail-call walk and codegen all ask it.
    pub fn takes_read_only_address(&self, id: ParamId) -> bool {
        self.read_only_address_params().any(|p| p.id == id)
    }

    fn read_only_address_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|p| p.passing == ParamPassing::ByReadOnlyAddress)
    }

    /// Iterator over parameters declared `mut<T>`. Used by the
    /// E0281-emitting walker that flags `mut<T>` params declared
    /// but never assigned in the body.
    pub fn mut_params(&self) -> impl Iterator<Item = &HirParameter> {
        self.params
            .iter()
            .filter(|p| p.ownership == OwnershipKind::Mutable)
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

    /// Stamp `effective_return_type` from the source return type and the
    /// C-runtime `void main() → i32 main()` promotion rule.
    ///
    /// Sema runs this through `hir_analyses::main_signature::run`. It lives on the HIR type
    /// so a fixture that builds a `HirFunction` directly gets the same rule.
    ///
    /// A machine resume function keeps `I64`: its body already returns the `i64 (ptr)`
    /// resume ABI. Promoting it back to the logical type declares a signature that
    /// disagrees with the body, which runs at `-O0` and fails instruction selection under
    /// optimisation.
    pub fn promote_main_signature(&mut self) {
        self.effective_return_type = self.promoted_effective_return_type();
    }

    /// The effective return type [`Self::promote_main_signature`] would stamp,
    /// computed from `machine` / `name` / `return_type` alone, so a caller
    /// that bypassed `main_signature::run` gets it without cloning the function.
    /// `promote_main_signature` delegates here to keep the rule single-sourced.
    pub fn promoted_effective_return_type(&self) -> HirType {
        if self.machine_frame().is_some() {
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
    use axle_hir_core::verdict::MachineForm;

    use super::*;

    #[test]
    fn test_promote_main_signature_resume_function_stays_i64() {
        // The machine-lowering transform set the i64 resume ABI; this
        // analysis runs after it and must not promote it back to the
        // logical `T` (the -O>=1 "Cannot emit physreg copy" regression).
        let mut f = HirFunction {
            name: "leaf".to_string(),
            return_type: HirType::I32,
            machine: MachineForm::Resume {
                frame: TypeId::new(15),
            },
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

    /// A copy nothing has cut yet is read by a proof and rewritten by no pass; a
    /// resume function is neither.
    #[test]
    fn test_reads_as_written_admits_a_machine_until_it_is_cut() {
        const FRAME: TypeId = TypeId::new(3);
        let form = |machine| HirFunction {
            machine,
            ..Default::default()
        };
        let copy = form(MachineForm::Unlowered);
        assert!(copy.reads_as_written());
        assert!(!copy.is_rewritable_body());
        assert!(form(MachineForm::Plain).reads_as_written());
        assert!(!form(MachineForm::Resume { frame: FRAME }).reads_as_written());
    }

    #[test]
    fn test_reads_as_written_refuses_a_native_and_a_carried_body() {
        let native = HirFunction {
            is_native: true,
            ..Default::default()
        };
        let carried = HirFunction {
            carried_body: true,
            ..Default::default()
        };
        assert!(!native.reads_as_written());
        assert!(!carried.reads_as_written());
    }

    #[test]
    fn test_raise_next_local_id_never_moves_the_counter_down() {
        let mut f = HirFunction::default();
        f.raise_next_local_id(5);
        f.raise_next_local_id(3);
        assert_eq!(f.next_local_id, 5);
    }
}
