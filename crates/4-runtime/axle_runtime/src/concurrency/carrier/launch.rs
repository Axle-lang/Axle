//! Launching a `spawn` whose body is a state machine: a frame and no stack.
//!
//! Entry: codegen built the frame of a machine sema found free of any wait that
//! would drive the loop from inside a resume. Exit: a handle whose row is this
//! thread's, and the machine queued, here or for a peer; none of its body has
//! run when the launch returns, as with a task that has a stack.
//!
//! Beside [`super::spawn`], which mints the task that needs a stack: the choice
//! of who runs it is the same one ([`super::spawn::lent_as`]), and the result
//! comes home the same way ([`crate::loan`]).

use crate::coro::types::{CoroFrame, CoroOrigin, HandedArguments, ResultDrop, STATE_WORD_BYTES};
use crate::coro::CoroTask;
use crate::handle_bind::{mint_handle, HandleOwner, RunOrigin};
use crate::injector::{SendFrame, SendTask};
use crate::refusal::{self, Door, LaunchReclaim, Refusal};
use crate::thread::with_tasks;

use super::spawn::lent_as;

/// Launch the state machine `resume` over `frame` as a task, and return its
/// handle, or 0 after raising when nothing could be filed. The parameters are
/// `axle_coro_create`'s; `result_kind` / `result_dtor` release a result nobody
/// consumes. `reclaim` is called on `handed_block` once the machine is over, or
/// when the launch is refused; both are null when no argument is owed a release.
///
/// The machine is not run here. It is lent to a peer carrier when there is one,
/// and otherwise waits in this thread's table for its loop.
///
/// # Safety
///
/// As `axle_coro_create`: `resume` is a valid state-machine function for the
/// process lifetime, `frame` an `axle_spawn_args_alloc` block of `frame_size`
/// bytes whose word 0 is the state field, and `frame_drops` its descriptor.
/// Ownership of the frame transfers here, refusals included. `result_dtor`,
/// when non-null, is a valid `extern "C" fn(*mut u8)`, and `reclaim`, when
/// non-null, one that frees `handed_block`.
#[no_mangle]
pub unsafe extern "C" fn axle_coro_launch(
    resume: extern "C" fn(*mut u8) -> i64,
    frame: *mut u8,
    frame_size: i64,
    frame_drops: *const u8,
    frame_drop_count: i64,
    result_kind: i64,
    result_dtor: Option<extern "C" fn(*mut u8)>,
    handed_block: *mut u8,
    reclaim: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    let frame = CoroFrame {
        resume,
        base: frame,
        size: frame_size,
        drops: frame_drops,
        drop_count: frame_drop_count,
        handed: HandedArguments {
            block: handed_block,
            reclaim: LaunchReclaim::new(reclaim),
        },
    };
    if frame.base.is_null() || frame.size < STATE_WORD_BYTES {
        // SAFETY: ownership transferred at the call and nothing has resumed the
        // frame; a null or short one releases no slot.
        unsafe { frame.teardown() };
        refusal::raise(Door::Spawn, Refusal::FrameTooSmall);
        return 0;
    }
    let result_drop = ResultDrop::from_abi(result_kind, result_dtor);
    let lent_owner = lent_as();
    let handle = mint_handle(lent_owner.unwrap_or_else(HandleOwner::current));
    let filed = match lent_owner {
        Some(owner) => {
            // SAFETY: codegen built the frame for this launch and nothing has
            // resumed it; the copy kept here is used only if the lend filed
            // nothing.
            let work = unsafe { SendFrame::new(handle, frame, result_drop) };
            crate::loan::lend(owner, SendTask::Frame(work))
        }
        None => {
            let origin = CoroOrigin::Spawned(RunOrigin::Owned);
            with_tasks(|t| {
                t.insert_coro(handle, CoroTask::unstarted(frame, origin, result_drop));
            })
        }
    };
    if filed.is_none() {
        // SAFETY: no table and no queue took the frame, so this is its only
        // holder. Before the raise, so a destructor finds the slot empty.
        unsafe { frame.teardown() };
        refusal::raise(Door::Spawn, Refusal::TaskTableDestroyed);
        return 0;
    }
    handle
}
