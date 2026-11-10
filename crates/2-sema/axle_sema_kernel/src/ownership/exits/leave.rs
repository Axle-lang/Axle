//! The ways out: the regions a walk is under, and the entries each exit runs.
//!
//! Entry: an [`ExitFrames`] whose frames and regions mirror the blocks, loops
//! and handlers the walk is inside. Exit: one list per way out, innermost frame
//! first and last registration first, taken from the one slice of the stack
//! that way out leaves.

use std::ops::Range;

use super::fault::{ExitFault, Region};
use super::frames::{ExitFrames, Handler};

/// What a raising site owes, split by who runs it.
///
/// The two lists never share a frame: `released` starts at the floor of the
/// handler that receives the exception, `withheld` stops at it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raise<E> {
    /// What runs on the site's own edge: every frame from the floor of the
    /// innermost handler that receives the exception, or every frame when none
    /// does and the exception leaves the body.
    pub released: Vec<E>,
    /// What is owed only once the exception has left the body: the frames
    /// below both that floor and the outermost handler, which every handler on
    /// the way still reads. Empty when no handler receives the exception, since
    /// `released` then covers every frame.
    pub withheld: Vec<E>,
}

impl<E, H> ExitFrames<E, H> {
    /// Enter a loop body: a jump out of it releases the frames opened from here.
    pub fn enter_loop(&mut self) {
        self.loops.push(self.frames.len());
    }

    /// Leave the innermost loop body.
    pub fn leave_loop(&mut self) -> Result<(), ExitFault> {
        self.loops
            .pop()
            .map(|_| ())
            .ok_or(ExitFault::RegionNotEntered {
                region: Region::Loop,
            })
    }

    /// Enter a handler's protected body, which receives what `receives` says.
    pub fn enter_handler(&mut self, receives: H) {
        self.handlers.push(Handler {
            floor: self.frames.len(),
            receives,
        });
    }

    /// Leave the innermost handler's protected body, and hand back what it
    /// received.
    pub fn leave_handler(&mut self) -> Result<H, ExitFault> {
        self.handlers
            .pop()
            .map(|handler| handler.receives)
            .ok_or(ExitFault::RegionNotEntered {
                region: Region::Handler,
            })
    }

    /// `true` when every frame is closed and every region left — the state a
    /// walk that mirrored its blocks ends in. Anything else at the end of a
    /// body is a block, a loop or a handler the walk entered and never left.
    pub fn is_settled(&self) -> bool {
        self.frames.is_empty() && self.loops.is_empty() && self.handlers.is_empty()
    }

    /// `true` when the walk is inside at least one handler's protected body.
    pub fn is_under_handler(&self) -> bool {
        !self.handlers.is_empty()
    }
}

impl<E: Clone, H> ExitFrames<E, H> {
    /// The entries of the frames in `range`, in the order they run on an exit.
    ///
    /// Every caller derives `range` from a floor this stack recorded, and
    /// [`ExitFrames::close`] keeps a floor at or below the depth, so the slice
    /// exists; a range the stack does not hold answers nothing rather than a
    /// clamped slice.
    fn run_order(&self, range: Range<usize>) -> Vec<E> {
        self.frames
            .get(range)
            .unwrap_or_default()
            .iter()
            .rev()
            .flat_map(|frame| frame.entries.iter().rev().cloned())
            .collect()
    }

    /// What a `return` runs: every open frame.
    pub fn leaving_body(&self) -> Vec<E> {
        self.run_order(0..self.frames.len())
    }

    /// What a jump out of the innermost loop runs: the frames its body opened.
    pub fn leaving_loop(&self) -> Result<Vec<E>, ExitFault> {
        let floor = self
            .loops
            .last()
            .copied()
            .ok_or(ExitFault::RegionNotEntered {
                region: Region::Loop,
            })?;
        Ok(self.run_order(floor..self.frames.len()))
    }

    /// What a site raising an exception owes, given which handlers receive it.
    ///
    /// The innermost handler `receives` accepts wins: on the path where it
    /// handles the exception, everything below its floor is still read. A site
    /// no handler receives leaves the body and releases every frame itself.
    pub fn raising(&self, mut receives: impl FnMut(&H) -> bool) -> Raise<E> {
        let floor = self
            .handlers
            .iter()
            .rev()
            .find(|handler| receives(&handler.receives))
            .map_or(0, |handler| handler.floor);
        let outermost = self.handlers.first().map_or(0, |handler| handler.floor);
        Raise {
            released: self.run_order(floor..self.frames.len()),
            withheld: self.run_order(0..outermost.min(floor)),
        }
    }
}
