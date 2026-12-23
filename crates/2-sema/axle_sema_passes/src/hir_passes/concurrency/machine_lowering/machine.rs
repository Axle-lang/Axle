//! One function rewritten into its resumable machine: the awaits normalised, the
//! frame class built, every local redirected onto it, the frame's releases filed,
//! the body split at the awaits and the signature turned into
//! `i64 resume(frame*)`.
//!
//! Entry: the function as the blocking checks left it. Exit: its body is the
//! dispatch machine and its machine stamps describe the frame; its call sites
//! are still plain calls, rewritten afterwards by [`super::launch::call_sites`].

use std::collections::HashSet;
use std::mem;

use axle_diagnostics::Span;
use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::{MACHINE_FRAME_PARAM_ID, MACHINE_FRAME_PARAM_NAME};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{
    FrameArrayDrop, FrameFieldDrop, LaunchJoins, MachineForm, SlotDropKind,
};

use axle_hir::program::{HirFunction, HirParameter, HirProgram, NodeIdAllocator};
use axle_hir::stmt::HirBlock;

use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::result_may_borrow_arguments;

use super::frame::departure_hoist::DepartureFacts;
use super::frame::flag_classes::FlagClasses;
use super::frame::layout::FrameLayout;
use super::frame::release::{FieldRelease, FrameSlots};
use super::frame::release_nulling::{ReleasedFields, ThrownFields};
use super::frame::{layout, rebound_strings, release_nulling, rewrite};
use super::launch::backing::ResumeWaits;
use super::synth;
use super::waits::{normalize, segments, waiting_loops};

/// What the rewrite of one machine leaves its call sites to know.
pub(super) struct LoweredMachine {
    /// The synthesised frame class.
    pub(super) frame: TypeId,
    /// Where the machine waits.
    pub(super) waits: ResumeWaits,
}

/// Rewrite the function at `idx` into its machine.
pub(super) fn lower_one(
    program: &mut HirProgram,
    idx: usize,
    ids: &mut NodeIdAllocator,
    errors: &mut Vec<SemanticError>,
) -> LoweredMachine {
    let span = program.functions[idx].span;

    // Read once, before the body rewrite: the proof the value this fn resolves
    // to is its consumer's. It decides the result's own release AND whether the
    // frame takes its moved-in arguments over (step 3c).
    let result_hands_over = hands_result_over(&program.functions[idx]);

    // 1. Every loop that waits becomes a `while (true)`, then every await its
    //    own `let __awN = await fut;`.
    waiting_loops::run(&mut program.functions[idx], ids);
    normalize::run(&mut program.functions[idx], ids);

    // 1b. A string only the frame releases, bound again by a loop, gives back
    //     the turn before's, while the body still names its locals.
    rebound_strings::run(&mut program.functions[idx], ids);

    // 2. Frame class: __state + params + locals (+ pend slots later).
    let mut layout = layout::build_for(program, idx, span);

    // 3. Local/Param → frame field; `let` → field store; `return e`
    //    → DONE store + return. The rewrite also reaches the unwind-cleanup
    //    lists the raising nodes carry, so those statements — which hold the
    //    same `Local` reads — are redirected onto the frame in the same walk.
    let mut body = mem::take(&mut program.functions[idx].body);
    rewrite::RefRewriter {
        layout: &layout,
        ids,
        current_span: span,
    }
    .run(&mut body);

    // 3b. What the frame owns, each field nulled where the body releases it.
    let BodyReleases {
        released,
        handed_on,
    } = BodyReleases::file(&mut body, &layout, ids, &mut program.functions[idx]);

    // The layout's fields owe the teardown a release whatever the body does:
    // one a loop binds again is released there for the turns before the last.
    let mut frame_drops = mem::take(&mut layout.sole_owned_fields);
    frame_drops.extend(released.values);

    // 3c. An argument the result may alias (`return h.n;`) is the caller's to
    //     release, so the frame files nothing for it; the rest are filed with
    //     the creations they are owed under. `CallMoves::argument_holders`
    //     withholds the caller's release on the same two facts.
    if !result_may_borrow_arguments(&program.functions[idx].return_type, result_hands_over) {
        frame_drops.extend(layout.moved_in_param_drops(
            &program.functions[idx].params,
            &handed_on,
            &program.stdlib_handle_classes,
        ));
    }
    let frame_drops = FrameFieldDrop::one_per_field(frame_drops);
    let array_drops = FrameArrayDrop::one_per_field(released.arrays);

    // 4. Split at the awaits and assemble the dispatch machine.
    let machine = segments::build_machine(span, body.stmts, &mut layout, program, ids, errors);

    let waits = ResumeWaits::of(&machine, &layout);

    // 5. Signature and frame stamps.
    let f = &mut program.functions[idx];
    let result_drop = if result_hands_over {
        SlotDropKind::of_value(&f.return_type, &program.stdlib_handle_classes)
    } else {
        None
    };
    become_resume(f, machine, layout.type_id, span);
    f.set_frame_drops(frame_drops);
    f.set_frame_array_drops(array_drops);
    f.set_machine_result_drop(result_drop);
    LoweredMachine {
        frame: layout.type_id,
        waits,
    }
}

/// What the body itself decides about the frame fields it releases.
struct BodyReleases {
    /// The releases the frame's teardown may still perform.
    released: ReleasedFields,
    /// The fields whose payload the body hands on.
    handed_on: HashSet<u32>,
}

impl BodyReleases {
    /// Null each frame field of `body` where its payload is released or leaves,
    /// and file what is left for the teardown. A release and its null are still
    /// adjacent here (`release_nulling`'s `//!`).
    fn file(
        body: &mut HirBlock,
        layout: &FrameLayout,
        ids: &mut NodeIdAllocator,
        f: &mut HirFunction,
    ) -> Self {
        let slots = FrameSlots::of(layout.type_id);
        let mut released = release_nulling::run(body, slots, ids);

        // A `throw` hands the fields the descriptor frees unconditionally to its
        // exception. A field with a release statement is left off the descriptor
        // instead (`handed_on_fields`).
        let sole_owned: HashSet<u32> = layout.sole_owned_fields.iter().map(|d| d.field).collect();
        ThrownFields {
            owned: &sole_owned,
            slots,
        }
        .null_in(body, ids, f);
        // A release behind a departure flag stays filed when the flag's set
        // clears the slots the value leaves (`departure_hoist`'s `//!`).
        let flags = FlagClasses::of(body, slots, &f.locals, &layout.locals);
        let copies = slots.copies_in(body);
        let departures = DepartureFacts {
            slots,
            flags: &flags,
            copies: &copies,
        }
        .clear_in(body, ids, f);
        let handed_on =
            release_nulling::handed_on_fields(body, slots, &flags, &copies, &departures);
        // The teardown runs when the body raises or is abandoned, where a task
        // may still read what the body lent it: such a value is released by the
        // body's own exits or by nobody.
        let lent_to_tasks =
            layout.fields_of(&f.locals_stamped(|local| {
                local.launch_joins == LaunchJoins::AwaitedAtEveryNormalExit
            }));
        released
            .retain_fields(|field| !handed_on.contains(&field) && !lent_to_tasks.contains(&field));
        Self {
            released,
            handed_on,
        }
    }
}

/// Make `f` the `i64 resume(frame*)` of `machine`.
fn become_resume(f: &mut HirFunction, machine: HirBlock, frame: TypeId, span: Span) {
    f.body = machine;
    f.params = vec![HirParameter {
        id: MACHINE_FRAME_PARAM_ID,
        name: MACHINE_FRAME_PARAM_NAME.to_string(),
        ty: HirType::HeapOwned(Box::new(HirType::User(frame))),
        span: synth(span),
        ..HirParameter::default()
    }];
    f.set_effective_return_type(HirType::I64);
    // The freshness proof was about the declared return, and the machine emits a
    // resume code in its place: kept, it puts `noalias` on an `i64`, which LLVM
    // rejects. `drop_insertion` read it before this pass ran.
    f.withdraw_returns_fresh_alloc();
    f.set_machine(MachineForm::Resume { frame });
}

/// `true` when the value `f` resolves to is its awaiter's to release — the
/// proof a cancel's release of an unawaited result is kept under.
///
/// The rule a launch's consumer is held to (`hir_analyses::memory::launch_result`),
/// read off `f`'s own stamps: a `Shared<T>` hands over one strong count, a
/// `string` a buffer `returns_owned_string` proved fresh, an owned object one
/// `returns_fresh_alloc` proved fresh. Anything else may alias storage its
/// real owner releases (`return h.n;`), so the cancel leaks it rather than
/// freeing it a second time.
fn hands_result_over(f: &HirFunction) -> bool {
    let value = f.return_type.peel_nullable();
    value.is_strong_refcounted()
        || (matches!(value, HirType::String) && f.returns_owned_string)
        || *f.returns_fresh_alloc
}
