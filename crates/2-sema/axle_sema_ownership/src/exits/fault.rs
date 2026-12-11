//! The questions an [`ExitFrames`](super::ExitFrames) refuses.
//!
//! Entry: an operation the stack cannot perform as asked. Exit: a value naming
//! what was missing, with the stack untouched, so the consumer reports a drifted
//! walk instead of releasing from a slice that does not exist.

use std::fmt;

use super::FrameSerial;

/// The two regions a frame stack is entered under.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Region {
    /// A loop body: a jump out of it releases what the body registered.
    Loop,
    /// A handler's protected body: an exception it receives releases what that
    /// body registered, and the handler reads the rest.
    Handler,
}

/// Why an [`ExitFrames`](super::ExitFrames) operation was refused.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ExitFault {
    /// No frame is open: nothing to register into, close, or leave.
    NoOpenFrame,
    /// The frame named is not on the stack. A release registered against it
    /// would run on a path that never opened that block.
    FrameNotOpen {
        /// The serial that names no open frame.
        frame: FrameSerial,
    },
    /// A region was left, or jumped out of, with none of its kind entered.
    RegionNotEntered {
        /// The kind of region that was expected.
        region: Region,
    },
    /// A region was left while a region of the other kind, entered after it, is
    /// still open: loops and handlers nest, and the innermost leaves first.
    RegionsCrossed {
        /// The kind of region being left.
        leaving: Region,
        /// The kind of the innermost region, which is still open.
        innermost: Region,
    },
    /// A frame was closed while a region entered above it is still open: the
    /// region's floor would point past the stack.
    RegionOutlivesFrame {
        /// The kind of region left open.
        region: Region,
        /// The depth the region was entered at.
        floor: usize,
        /// The depth the stack would have had after the close.
        depth: usize,
    },
    /// Every serial has been handed out. Reusing one would make two blocks
    /// answer to the same name.
    SerialsExhausted,
}

/// The wording of every exit-frame refusal, in one table.
mod msg {
    pub(super) const NO_OPEN_FRAME: &str = "no exit frame is open";
    pub(super) const FRAME_NOT_OPEN: &str = "names no open exit frame";
    pub(super) const REGION_NOT_ENTERED: &str = "was left without having been entered";
    pub(super) const REGIONS_CROSSED: &str = "cannot be left while the innermost region is";
    pub(super) const REGION_OUTLIVES_FRAME: &str = "is still open above a frame being closed";
    pub(super) const SERIALS_EXHAUSTED: &str = "every exit frame serial is in use";
    pub(super) const LOOP: &str = "a loop";
    pub(super) const HANDLER: &str = "a handler";
}

impl fmt::Display for Region {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Region::Loop => msg::LOOP,
            Region::Handler => msg::HANDLER,
        })
    }
}

impl fmt::Display for ExitFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ExitFault::NoOpenFrame => f.write_str(msg::NO_OPEN_FRAME),
            ExitFault::FrameNotOpen { frame } => {
                write!(f, "{frame:?} {}", msg::FRAME_NOT_OPEN)
            }
            ExitFault::RegionNotEntered { region } => {
                write!(f, "{region} {}", msg::REGION_NOT_ENTERED)
            }
            ExitFault::RegionsCrossed { leaving, innermost } => {
                write!(f, "{leaving} {} {innermost}", msg::REGIONS_CROSSED)
            }
            ExitFault::RegionOutlivesFrame {
                region,
                floor,
                depth,
            } => write!(
                f,
                "{region} entered at depth {floor} {} (depth {depth})",
                msg::REGION_OUTLIVES_FRAME
            ),
            ExitFault::SerialsExhausted => f.write_str(msg::SERIALS_EXHAUSTED),
        }
    }
}

impl std::error::Error for ExitFault {}
