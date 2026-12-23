//! One `async fn` rewritten into its machine: the awaits normalised, the frame
//! class built, every local redirected onto it, the frame's releases filed, the
//! body split at the awaits and the signature turned into `i64 resume(frame*)`.
//!
//! Entry: the function as the blocking checks left it. Exit: its body is the
//! dispatch machine and its `async_*` stamps describe the frame; its call sites
//! are still plain calls, rewritten afterwards by [`super::call_sites`].

use std::collections::HashSet;
use std::mem;

use axle_hir_core::ids::TypeId;
use axle_hir_core::naming::{ASYNC_FRAME_PARAM_ID, ASYNC_FRAME_PARAM_NAME};
use axle_hir_core::ty::HirType;
use axle_hir_core::verdict::{AsyncDropKind, AsyncFrameArrayDrop, AsyncFrameDrop, LaunchJoins};

use axle_hir::program::{HirFunction, HirParameter, HirProgram, NodeIdAllocator};

use crate::error::SemanticError;
use crate::hir_analyses::memory::launch_result::result_may_borrow_arguments;

use super::departure_hoist::Departures;
use super::flag_classes::{CopyComponents, FlagClasses};
use super::frame_release::{FieldRelease, FrameSlots};
use super::launch_backing::ResumeWaits;
use super::release_nulling::ThrownFields;
use super::{frame, normalize, release_nulling, rewrite, segments, synth};

/// What the rewrite of one async fn leaves its call sites to know.
pub(super) struct LoweredMachine {
    /// The synthesised frame class.
    pub(super) frame: TypeId,
    /// Where the machine waits.
    pub(super) waits: ResumeWaits,
}

/// Rewrite one async fn into its machine.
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

    // 1. Every await becomes its own `let __awN = await fut;`.
    normalize::run(&mut program.functions[idx], ids);

    // 2. Frame class: __state + params + locals (+ pend slots later).
    let mut layout = frame::build_for(program, idx, span);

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

    // 3b. Record what the frame owns and null each field at its releases — in
    //     the body and in the raising nodes' unwind-cleanup lists — while a
    //     release and its null are still adjacent (`release_nulling`'s `//!`).
    let slots = FrameSlots::of(layout.type_id);
    let mut released = release_nulling::run(&mut body, slots, ids);

    // The fields the descriptor frees unconditionally — the `owns_ffi_string`
    // locals — are the ones a `throw` must clear from the frame as it hands them
    // to its exception, or the teardown frees the buffer under the caught
    // exception. A field with a release statement keeps the omission path
    // (`handed_on_fields`), so only these are cleared here.
    let sole_owned: HashSet<u32> = layout.sole_owned_fields.iter().map(|d| d.field).collect();
    ThrownFields {
        owned: &sole_owned,
        slots,
    }
    .null_in(&mut body, ids, &mut program.functions[idx]);
    // A release behind a departure flag stays filed when the flag's set clears
    // the slots the value leaves (`departure_hoist`'s `//!`).
    let flags = FlagClasses::of(&body, slots, &program.functions[idx].locals, &layout.locals);
    let copies = CopyComponents::of(&body, slots);
    let departures = Departures {
        slots,
        flags: &flags,
        copies: &copies,
    }
    .clear_in(&mut body, ids, &mut program.functions[idx]);
    let handed_on = release_nulling::handed_on_fields(&body, slots, &flags, &copies, &departures);
    // The teardown runs when the body raises or is abandoned, where a task may
    // still read what the body lent it: such a value is released by the body's
    // own exits or by nobody.
    let lent_to_tasks = layout.fields_of(
        &program.functions[idx]
            .locals_stamped(|local| local.launch_joins == LaunchJoins::AwaitedAtEveryNormalExit),
    );
    released.retain_fields(|field| !handed_on.contains(&field) && !lent_to_tasks.contains(&field));

    // The layout's fields have no release in the body to find.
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
    let frame_drops = AsyncFrameDrop::one_per_field(frame_drops);
    let array_drops = AsyncFrameArrayDrop::one_per_field(released.arrays);

    // 4. Split at the awaits and assemble the dispatch machine.
    let machine = segments::build_machine(span, body.stmts, &mut layout, program, ids, errors);

    let waits = ResumeWaits::of(&machine, &layout);

    // 5. Signature: `i64 resume(frame*)`.
    let f = &mut program.functions[idx];
    f.body = machine;
    f.params = vec![HirParameter {
        id: ASYNC_FRAME_PARAM_ID,
        name: ASYNC_FRAME_PARAM_NAME.to_string(),
        ty: HirType::HeapOwned(Box::new(HirType::User(layout.type_id))),
        span: synth(span),
        ..HirParameter::default()
    }];
    f.set_effective_return_type(HirType::I64);

    // Read before the freshness stamp below is erased.
    let result_drop = if result_hands_over {
        AsyncDropKind::of_value(&f.return_type, &program.stdlib_handle_classes)
    } else {
        None
    };

    // The freshness proof was about the declared return, and the machine
    // emits a resume code in its place: kept, it puts `noalias` on an `i64`,
    // which LLVM rejects. `drop_insertion` read it before this pass ran, so
    // the caller loses nothing.
    f.withdraw_returns_fresh_alloc();
    f.set_async_frame(Some(layout.type_id));
    f.set_async_frame_drops(frame_drops);
    f.set_async_array_drops(array_drops);
    f.set_async_result_drop(result_drop);
    LoweredMachine {
        frame: layout.type_id,
        waits,
    }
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
