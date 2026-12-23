//! Minting a task: the stack it runs on, the block around it, and the table —
//! this carrier's or a peer's — that will run it.

use core::cell::Cell;

use crate::carrier_registry::Lender;
use crate::handle_bind::{self, HandleOwner};
use crate::injector::{SendBlock, SendTask};
use crate::refusal::{Door, LaunchReclaim, Refusal};
use crate::stack::block::StackLayout;
use crate::stack::pool;
use crate::task::fault::arm_task_faults;
use crate::task::tcb::{ResultRelease, TaskBody, TaskControlBlock, TaskIdentity};
use crate::task_side::resume_into_task;
use crate::thread::with_tasks;

/// What every spawned task is called in a stack-exhaustion abort. The spawn
/// is handed an entry address, not a source name, so all tasks share this one
/// and the handle beside it in the report is what tells two of them apart.
const TASK_NAME: &str = "task";

thread_local! {
    /// Whether this thread's stack-fault path is armed — `None` until asked.
    /// Per thread because the alternate signal stack belongs to the thread
    /// that faults.
    static ARMED: Cell<Option<bool>> = const { Cell::new(None) };
}

/// Spawn a task whose result needs no release, and return its handle — or 0
/// when this thread could not host one. [`axle_task_spawn_releasing`] with a
/// result that owns nothing.
///
/// # Safety
///
/// As [`axle_task_spawn_releasing`].
#[no_mangle]
pub unsafe extern "C" fn axle_task_spawn(
    entry: extern "C" fn(*mut u8) -> i64,
    arg: *mut u8,
) -> i64 {
    spawn(
        TaskBody { entry, arg },
        ResultRelease::NONE,
        LaunchReclaim::NONE,
    )
}

/// Spawn a task and return its handle, or 0 when this thread could not host
/// one. `result_kind` / `result_dtor` are the release pair of the task's result
/// — an `axle_common::abi::ASYNC_DROP_*` discriminant and the class destructor
/// beside it, the shape `axle_coro_create` takes — run on a result nobody
/// consumes: a handle a `.timeout` gave up on, or one dropped unawaited.
///
/// The task's handle is minted here and its row is this thread's: this frame,
/// or the task that made the call, is what awaits it. Whether the body then
/// runs here or on a peer is
/// [`crate::carrier_registry::lend_target`]'s answer, taken before the handle
/// exists — a spawn from a thread with no peer files its block here, and one
/// with a peer hands it over.
///
/// 0 is the sentinel the caller reads as "there is nothing to await", and every
/// path that answers it raises first, so a program sees the reason rather than
/// an empty handle. `entry` never runs on those paths, and `arg` goes back to
/// `reclaim` — the caller's own function for freeing the block and releasing
/// what it handed over, null when it packed nothing.
///
/// # Safety
///
/// `entry` must be a function this program's codegen emitted, with the task ABI
/// — one pointer in, the task's widened result out — and `arg` must point to
/// storage that stays live and valid for as long as the task runs.
/// `result_dtor` and `reclaim`, when non-null, must each be a valid
/// `extern "C" fn(*mut u8)` for the process lifetime, and `reclaim` must accept
/// `arg`.
#[no_mangle]
pub unsafe extern "C" fn axle_task_spawn_releasing(
    entry: extern "C" fn(*mut u8) -> i64,
    arg: *mut u8,
    result_kind: i64,
    result_dtor: Option<extern "C" fn(*mut u8)>,
    reclaim: Option<extern "C" fn(*mut u8)>,
) -> i64 {
    let release = ResultRelease {
        kind: result_kind,
        dtor: result_dtor,
    };
    spawn(
        TaskBody { entry, arg },
        release,
        LaunchReclaim::new(reclaim),
    )
}

/// The spawn both entries share. Every refusal goes through `reclaim`, taken
/// before the block is built or filed, so `body.arg` is still the caller's.
fn spawn(body: TaskBody, release: ResultRelease, reclaim: LaunchReclaim) -> i64 {
    let arg = body.arg;
    // Armed here rather than at the first switch so the refusal lands where a
    // program can catch it: the block is never built, rather than one running on
    // a stack whose overflow cannot be told from a stray write.
    if !arm_once() {
        reclaim.refuse(arg, Door::Spawn, Refusal::StackFaultHandlerRefused);
        return 0;
    }
    let lent_owner = lent_as();
    let Some(stack) = pool::take_idle(StackLayout::DEFAULT) else {
        reclaim.refuse(arg, Door::Spawn, Refusal::StackRefused);
        return 0;
    };
    // Minted past the stack, so a refused spawn leaves the sequence untouched.
    let handle = handle_bind::mint_handle(lent_owner.unwrap_or_else(HandleOwner::current));
    let Some(mut block) = TaskControlBlock::prepare(
        TaskIdentity::new(TASK_NAME, handle),
        stack,
        body,
        resume_into_task,
    ) else {
        reclaim.refuse(arg, Door::Spawn, Refusal::StackTooSmall);
        return 0;
    };
    block.set_result_release(release);
    let filed = match lent_owner {
        Some(owner) => {
            // SAFETY: `prepare` built the block a moment ago and nothing has
            // switched into it.
            let block = unsafe { SendBlock::new(block) };
            crate::loan::lend(owner, SendTask::Block(block))
        }
        None => with_tasks(|t| t.insert_stackful(handle, block)),
    };
    // No table: this thread's locals are being destroyed, and the block went
    // with the closure that would have filed it.
    if filed.is_none() {
        reclaim.refuse(arg, Door::Spawn, Refusal::TaskTableDestroyed);
        return 0;
    }
    handle
}

/// The owner a launch from this thread is lent under, `None` when it is filed
/// here: this thread has no peer to run it. Taken before the handle is minted,
/// because a handle is bound to the owner whose table holds its row.
pub(super) fn lent_as() -> Option<HandleOwner> {
    crate::carrier_registry::lend_target(super::serve::serve).map(|lender| match lender {
        Lender::Carrier(id) => HandleOwner::Carrier(id),
        Lender::OutsideThePool => HandleOwner::Unbound,
    })
}

/// Arm the stack-fault path for this thread, once. `false` when the platform
/// refuses, which is remembered: the answer is a property of the platform and
/// asking again cannot change it.
///
/// Per thread, so a carrier the registry created asks it for itself — see
/// [`super::serve::serve`].
pub(crate) fn arm_once() -> bool {
    ARMED.with(|armed| match armed.get() {
        Some(ok) => ok,
        None => {
            let ok = arm_task_faults();
            armed.set(Some(ok));
            ok
        }
    })
}
