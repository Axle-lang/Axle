//! The jumps out of the loops a walk is inside: a stack of frames, one per
//! enclosing loop, each collecting the lattice state at every `break` and
//! `continue` written in it.
//!
//! A `break` is a way to the loop's exit and a `continue` a way to its latch, so
//! a flow walk records the state where the jump is written and joins it where
//! the loop does, instead of letting it flow into the statements after the jump.
//! Three walks over three lattices do this; writing the stack, the target rule
//! and the suspension once keeps them from disagreeing on which loop a jump
//! leaves.
//!
//! - A jump goes to the **innermost** frame; the language has no labels, so
//!   there is no other target.
//! - A jump with no frame reaches nothing: [`LoopJumps::record`] answers
//!   [`Recorded::OutsideEveryLoop`] as a value and changes nothing.
//! - A jump written in a loop's test or update leaves the *enclosing* loop, so
//!   a walk that keeps the frame open across the whole cycle
//!   [suspends](LoopJumps::suspend) it around those parts; a walk that opens
//!   the frame around the body alone needs no suspension.
//!
//! The state type `S` and the per-frame payload `T` are the caller's; nothing
//! here names an Axle type.

use crate::error::KernelError;

/// How control leaves a loop body early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Jump {
    /// Leaves the loop: the state reaches its exit.
    Break,
    /// Starts the next turn: the state reaches its latch.
    Continue,
}

/// Whether a recorded jump found a loop to leave.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recorded {
    /// The innermost loop's frame holds the state.
    InLoop,
    /// No loop encloses the jump: nothing was recorded.
    OutsideEveryLoop,
}

/// One enclosing loop: what the caller attached to it and the states its early
/// exits carry.
#[derive(Debug, Clone)]
pub struct LoopFrame<S, T = ()> {
    /// What the caller needs to know about the loop beyond its jumps.
    pub payload: T,
    /// One state per `break`: each is a way out of the loop.
    pub breaks: Vec<S>,
    /// One state per `continue`: each is a way into the latch.
    pub continues: Vec<S>,
}

impl<S, T: Default> Default for LoopFrame<S, T> {
    fn default() -> Self {
        Self {
            payload: T::default(),
            breaks: Vec::new(),
            continues: Vec::new(),
        }
    }
}

/// The frame a suspension took off the stack, to be handed back to
/// [`LoopJumps::resume`]; dropping it would lose the loop's jumps.
#[must_use]
#[derive(Debug)]
pub struct Suspended<S, T = ()> {
    frame: Option<LoopFrame<S, T>>,
    /// How many frames the stack held once the suspended one was taken off — the
    /// depth [`LoopJumps::resume`] must find again.
    depth: usize,
}

/// The stack of loops a walk is inside, innermost last.
#[derive(Debug, Clone)]
pub struct LoopJumps<S, T = ()> {
    frames: Vec<LoopFrame<S, T>>,
}

impl<S, T> Default for LoopJumps<S, T> {
    fn default() -> Self {
        Self { frames: Vec::new() }
    }
}

impl<S, T> LoopJumps<S, T> {
    /// Enter a loop.
    pub fn open(&mut self, payload: T) {
        self.frames.push(LoopFrame {
            payload,
            breaks: Vec::new(),
            continues: Vec::new(),
        });
    }

    /// Leave the innermost loop, handing back what its jumps collected.
    #[must_use = "the jumps a loop collected are its exits; dropping them loses edges"]
    pub fn close(&mut self) -> Option<LoopFrame<S, T>> {
        self.frames.pop()
    }

    /// The innermost loop, if the walk is inside one.
    pub fn innermost(&self) -> Option<&LoopFrame<S, T>> {
        self.frames.last()
    }

    /// Record `state` as a `jump` out of the innermost loop.
    pub fn record(&mut self, jump: Jump, state: S) -> Recorded {
        let Some(frame) = self.frames.last_mut() else {
            return Recorded::OutsideEveryLoop;
        };
        match jump {
            Jump::Break => frame.breaks.push(state),
            Jump::Continue => frame.continues.push(state),
        }
        Recorded::InLoop
    }

    /// Step out of the innermost loop for a part its own jumps are not written
    /// in; a jump recorded meanwhile reaches the enclosing loop.
    pub fn suspend(&mut self) -> Suspended<S, T> {
        let frame = self.frames.pop();
        Suspended {
            frame,
            depth: self.frames.len(),
        }
    }

    /// Step back into the loop a [`suspend`](Self::suspend) left.
    ///
    /// # Errors
    /// [`KernelError::LoopFrameMismatch`] when the stack is not as deep as the
    /// suspension left it — a part walked meanwhile opened a loop it did not
    /// close, or closed one it did not open, so the frame would land under the
    /// wrong loop. The stack is left as found and the suspended frame is
    /// dropped with the refusal: a walk whose frames no longer balance bails.
    pub fn resume(&mut self, suspended: Suspended<S, T>) -> Result<(), KernelError> {
        let actual_depth = self.frames.len();
        if actual_depth != suspended.depth {
            return Err(KernelError::LoopFrameMismatch {
                expected_depth: suspended.depth,
                actual_depth,
            });
        }
        if let Some(frame) = suspended.frame {
            self.frames.push(frame);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: u32 = 1;
    const SECOND: u32 = 2;

    #[test]
    fn test_record_outside_every_loop_is_refused_and_changes_nothing() {
        let mut jumps: LoopJumps<u32> = LoopJumps::default();
        assert_eq!(jumps.record(Jump::Break, FIRST), Recorded::OutsideEveryLoop);
        assert!(jumps.innermost().is_none());
    }

    #[test]
    fn test_record_goes_to_the_innermost_frame_only() {
        let mut jumps: LoopJumps<u32> = LoopJumps::default();
        jumps.open(());
        jumps.open(());
        assert_eq!(jumps.record(Jump::Break, FIRST), Recorded::InLoop);
        assert_eq!(jumps.record(Jump::Continue, SECOND), Recorded::InLoop);
        let inner = jumps.close().expect("inner frame");
        assert_eq!(inner.breaks, vec![FIRST]);
        assert_eq!(inner.continues, vec![SECOND]);
        let outer = jumps.close().expect("outer frame");
        assert!(outer.breaks.is_empty() && outer.continues.is_empty());
    }

    #[test]
    fn test_suspended_frame_sends_a_jump_to_the_enclosing_loop() {
        let mut jumps: LoopJumps<u32> = LoopJumps::default();
        jumps.open(());
        jumps.open(());
        let suspended = jumps.suspend();
        assert_eq!(jumps.record(Jump::Break, FIRST), Recorded::InLoop);
        assert_eq!(jumps.resume(suspended), Ok(()));
        assert_eq!(jumps.record(Jump::Break, SECOND), Recorded::InLoop);
        assert_eq!(jumps.close().expect("inner").breaks, vec![SECOND]);
        assert_eq!(jumps.close().expect("outer").breaks, vec![FIRST]);
    }

    #[test]
    fn test_suspending_the_only_loop_refuses_a_jump() {
        let mut jumps: LoopJumps<u32> = LoopJumps::default();
        jumps.open(());
        let suspended = jumps.suspend();
        assert_eq!(
            jumps.record(Jump::Continue, FIRST),
            Recorded::OutsideEveryLoop
        );
        assert_eq!(jumps.resume(suspended), Ok(()));
        assert!(jumps.close().expect("frame").continues.is_empty());
    }

    /// Reddens if `resume` pushes without comparing depths: a loop opened while
    /// suspended and left open would receive the suspended frame on top of it.
    #[test]
    fn test_resume_after_an_unbalanced_loop_is_refused_and_changes_nothing() {
        let mut jumps: LoopJumps<u32> = LoopJumps::default();
        jumps.open(());
        let suspended = jumps.suspend();
        jumps.open(());
        assert_eq!(
            jumps.resume(suspended),
            Err(KernelError::LoopFrameMismatch {
                expected_depth: 0,
                actual_depth: 1
            })
        );
        assert!(jumps.close().is_some(), "the opened loop is still there");
        assert!(jumps.close().is_none(), "no suspended frame was pushed");
    }
}
