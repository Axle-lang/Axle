//! The kernel channel: the channel a task waits on without blocking the thread
//! it shares with every other task of its carrier.
//!
//! It is the primitive every user-facing channel is built on: the waiting, the
//! queue, the capacity and the end of stream are what the stdlib's channels
//! wrap. Blocking the thread on an empty queue would stop every task sharing
//! it, the sender included. So a receive that has nothing to take suspends the
//! calling task and returns control to its carrier, and a send that finds no
//! room does the same until a receive makes some; a plain frame — `main`, an OS
//! thread's body — drives its thread's loop instead.
//!
//! A channel is open until [`Channel::close`], which is end of stream: no send
//! is taken from then on, and a receive answers closed once the queue is
//! drained. The waits themselves are [`crate::wait`]'s, so a task parks and a
//! plain frame drives its loop, exactly as every other primitive of the
//! runtime waits.
//!
//! # The waiter queues are non-consuming
//!
//! A wake makes a waiter **ready**; it never hands it a value or a slot. The
//! waiter goes back onto its carrier's runnable queue and re-tests the channel
//! when it resumes, so the value a receive takes is the one it finds at the head
//! then — never one reserved for it at the wake, which a task that re-parks for
//! another reason would take from whoever it was meant for.
//!
//! One release, one wake: a value sent wakes the longest-parked receive, a
//! slot freed wakes the longest-parked send, and a waiter takes itself off its
//! list once its wait is over, so the one wake always lands on a task that is
//! still waiting. A woken task that finds the value or the slot taken by a
//! caller that never parked registers again; the count of releases and wakes
//! stays balanced without a hand-off. The sending side follows the same rule in the same
//! direction: a task parked with a full queue holds its own value in its frame
//! and queues it when it re-tests and finds room, so a wake carries nothing
//! there either.
//!
//! # The value is transferred at the return of `recv`, never at the wake
//!
//! `recv` takes the value under the channel lock on the resume path, re-testing
//! each trip and parking again on nothing: a spurious or duplicated wake costs a
//! check, never a lost value.
//!
//! # A wake carries to the thread holding the task
//!
//! A channel is shareable, so a sender on one carrier and a receiver parked on
//! another is ordinary use: the waiter travels inside the channel's own waiter
//! queue, never across a `spawn` boundary, and the waker's table holds no row
//! for it. The waiter names the inbox of the thread that parked it, so
//! [`crate::thread::wake_task_homed`] posts the wake there when its own table
//! declines it, and that thread is the one that makes the task runnable. Both waiter
//! queues inherit it for the same reason: a parked send is woken by a `recv` on
//! its own carrier, and by `close`.

mod recv;
mod send;
mod state;

#[cfg(test)]
#[allow(unsafe_code)]
mod tests;

pub use recv::{Received, TryReceived};
pub use send::{SendAttempt, SendOutcome};
pub use state::Channel;
