//! The ways out: the regions a walk is under, and the entries each exit runs.
//!
//! Entry: an [`ExitFrames`] whose frames and regions mirror the blocks, loops
//! and handlers the walk is inside. Exit: one list per way out, innermost frame
//! first and last registration first, taken from the one slice of the stack
//! that way out leaves.

use std::iter;
use std::ops::Range;

use super::fault::{ExitFault, Region};
use super::frames::{ExitFrames, Handler};

/// What a raising site owes, split by when it runs.
///
/// Together the lists name every entry of every open frame exactly once:
/// `released` starts at the floor of the handler that receives the exception,
/// and each level of `withheld` is the slice between two handler floors below
/// it.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Raise<E> {
    /// What runs on the site's own edge: every frame from the floor of the
    /// innermost handler that receives the exception, or every frame when none
    /// does and the exception leaves the body.
    pub released: Vec<E>,
    /// What is owed each time the exception leaves a handler unhandled, one
    /// level per enclosing handler, **innermost first** — the order the
    /// exception crosses them. A level holds the frames opened before that
    /// handler and after the one around it: that handler's own clauses may read
    /// them, and nothing further out can. The last level is owed when the
    /// exception leaves the body.
    ///
    /// A handler inside the one that receives the exception has an empty
    /// level, since `released` already covers its frames. Empty altogether when
    /// no handler receives the exception.
    pub withheld: Vec<Vec<E>>,
}

/// One step of a way out, in the order the exit takes them.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step<E, H> {
    /// An entry the exit runs. What it raises is still for the innermost handler
    /// no earlier step left.
    Run(E),
    /// The exit is out of this handler's protected body: what a later step
    /// raises is no longer this handler's to receive.
    LeaveHandler(H),
}

impl<E, H> ExitFrames<E, H> {
    /// Enter a loop body: a jump out of it releases the frames opened from here.
    pub fn enter_loop(&mut self) {
        self.loops.push(self.frames.len());
        self.regions.push(Region::Loop);
    }

    /// Leave the innermost loop body. Refused, changing nothing, when no loop is
    /// entered or a handler entered inside it is still open.
    pub fn leave_loop(&mut self) -> Result<(), ExitFault> {
        self.require_innermost(Region::Loop)?;
        self.regions.pop();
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
        self.regions.push(Region::Handler);
    }

    /// Leave the innermost handler's protected body, and hand back what it
    /// received. Refused, changing nothing, when no handler is entered or a loop
    /// entered inside it is still open.
    pub fn leave_handler(&mut self) -> Result<H, ExitFault> {
        self.require_innermost(Region::Handler)?;
        self.regions.pop();
        self.handlers
            .pop()
            .map(|handler| handler.receives)
            .ok_or(ExitFault::RegionNotEntered {
                region: Region::Handler,
            })
    }

    /// `Ok` when the innermost region entered is of kind `region`.
    fn require_innermost(&self, region: Region) -> Result<(), ExitFault> {
        let Some(&innermost) = self.regions.last() else {
            return Err(ExitFault::RegionNotEntered { region });
        };
        match (innermost == region, self.regions.contains(&region)) {
            (true, _) => Ok(()),
            (false, true) => Err(ExitFault::RegionsCrossed {
                leaving: region,
                innermost,
            }),
            (false, false) => Err(ExitFault::RegionNotEntered { region }),
        }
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

/// The floor of the handler around the one at `level`, `0` for the outermost —
/// where the frames that handler alone may read start.
fn floor_below(floors: &[usize], level: usize) -> usize {
    level
        .checked_sub(1)
        .and_then(|outer| floors.get(outer))
        .copied()
        .unwrap_or(0)
}

/// How far a walk outwards goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// To the end of the innermost block.
    Block,
    /// Out of the body of the innermost loop.
    Loop,
    /// Out of the whole body.
    Body,
}

impl<E, H> ExitFrames<E, H> {
    /// Take the next step out of the body, off the stack: what is left is what an
    /// exit taken from there still has to run. `None` once everything is left.
    pub fn step_out(&mut self) -> Option<Step<E, H>> {
        self.step_within(Reach::Body)
    }

    /// Take steps out until `reached` accepts one, and hand back every step
    /// taken, that one last. The whole stack is left when none is accepted.
    pub fn step_out_to(&mut self, reached: impl Fn(&Step<E, H>) -> bool) -> Vec<Step<E, H>> {
        let mut taken = Vec::new();
        while let Some(step) = self.step_out() {
            let arrived = reached(&step);
            taken.push(step);
            if arrived {
                break;
            }
        }
        taken
    }

    /// The next step, or `None` where `reach` stops.
    fn step_within(&mut self, reach: Reach) -> Option<Step<E, H>> {
        loop {
            let depth = self.frames.len();
            match self.regions.last() {
                Some(Region::Handler) if self.innermost_handler_floor() == Some(depth) => {
                    self.regions.pop();
                    return self
                        .handlers
                        .pop()
                        .map(|handler| Step::LeaveHandler(handler.receives));
                }
                Some(Region::Loop) if self.loops.last() == Some(&depth) => {
                    if reach == Reach::Loop {
                        return None;
                    }
                    self.regions.pop();
                    self.loops.pop();
                }
                Some(_) | None => {
                    if let Some(entry) = self.frames.last_mut()?.entries.pop() {
                        return Some(Step::Run(entry));
                    }
                    self.frames.pop();
                    if reach == Reach::Block {
                        return None;
                    }
                }
            }
        }
    }

    fn innermost_handler_floor(&self) -> Option<usize> {
        self.handlers.last().map(|handler| handler.floor)
    }
}

impl<E: Clone, H: Clone> ExitFrames<E, H> {
    /// What a `return` runs: every open frame, leaving every handler.
    pub fn leaving_body(&self) -> Vec<Step<E, H>> {
        self.steps(Reach::Body)
    }

    /// What falling out of the innermost block runs: its own frame.
    pub fn leaving_block(&self) -> Vec<Step<E, H>> {
        self.steps(Reach::Block)
    }

    /// What a jump out of the innermost loop runs: the frames its body opened,
    /// leaving the handlers entered inside it.
    pub fn leaving_loop(&self) -> Result<Vec<Step<E, H>>, ExitFault> {
        match self.loops.is_empty() {
            true => Err(ExitFault::RegionNotEntered {
                region: Region::Loop,
            }),
            false => Ok(self.steps(Reach::Loop)),
        }
    }

    /// The steps as far as `reach`, the stack left as it is.
    fn steps(&self, reach: Reach) -> Vec<Step<E, H>> {
        let mut walked = self.clone();
        iter::from_fn(|| walked.step_within(reach)).collect()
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

    /// What a site raising an exception owes, given which handlers receive it.
    ///
    /// The innermost handler `receives` accepts wins: on the path where it
    /// handles the exception, everything below its floor is still read. A site
    /// no handler receives leaves the body and releases every frame itself.
    pub fn raising(&self, mut receives: impl FnMut(&H) -> bool) -> Raise<E> {
        let receiving = self
            .handlers
            .iter()
            .rposition(|handler| receives(&handler.receives));
        let Some(receiving) = receiving else {
            return Raise {
                released: self.run_order(0..self.frames.len()),
                withheld: Vec::new(),
            };
        };
        let floors: Vec<usize> = self.handlers.iter().map(|handler| handler.floor).collect();
        let withheld = (0..floors.len())
            .rev()
            .map(|level| match level > receiving {
                true => Vec::new(),
                false => self.run_order(floor_below(&floors, level)..floors[level]),
            })
            .collect();
        Raise {
            released: self.run_order(floors[receiving]..self.frames.len()),
            withheld,
        }
    }
}
