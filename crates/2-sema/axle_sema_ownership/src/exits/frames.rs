//! The stack itself: frames opened and closed with their blocks, and what each
//! one owes.
//!
//! Entry: a consumer walking nested blocks. Exit: every entry sits in the frame
//! of the block that owes it, addressed by a serial no other block of the walk
//! has held, and nothing leaves a frame except by [`ExitFrames::retract`] or by
//! the frame closing.

use super::fault::{ExitFault, Region};

/// Which block a frame is.
///
/// Minted in the order blocks are entered and never reused within one stack, so
/// "is that block still open" is a lookup and not an assumption about depth: a
/// sibling block reopens at the same depth.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct FrameSerial {
    ordinal: u32,
}

impl FrameSerial {
    /// The serial [`ExitFrames::open`] never mints, for a consumer that must
    /// name "no block" in a table keyed by serial: a lookup against it misses.
    pub const NONE_OPEN: Self = Self { ordinal: u32::MAX };

    const FIRST: Self = Self { ordinal: 0 };

    /// The serial after this one, or `None` once the next would be
    /// [`Self::NONE_OPEN`].
    fn next(self) -> Option<Self> {
        let ordinal = self.ordinal.checked_add(1)?;
        (ordinal != Self::NONE_OPEN.ordinal).then_some(Self { ordinal })
    }
}

/// One block's frame: which block it is, and what it owes in registration
/// order.
#[derive(Debug, Clone)]
pub(super) struct Frame<E> {
    pub(super) serial: FrameSerial,
    pub(super) entries: Vec<E>,
}

/// A handler's protected body: where its frames start, and what it receives.
#[derive(Debug, Clone)]
pub(super) struct Handler<H> {
    pub(super) floor: usize,
    pub(super) receives: H,
}

/// The frames a walk is inside, the loops and handlers it is under, and what
/// each way out of them runs.
///
/// `E` is one thing a block owes at exit; `H` is what a handler receives, read
/// only by the predicate the consumer passes to [`ExitFrames::raising`].
#[derive(Debug, Clone)]
pub struct ExitFrames<E, H> {
    pub(super) frames: Vec<Frame<E>>,
    next_serial: Option<FrameSerial>,
    /// The depth each enclosing loop body was entered at, innermost last.
    pub(super) loops: Vec<usize>,
    /// The enclosing handlers, innermost last.
    pub(super) handlers: Vec<Handler<H>>,
    /// The kind of every enclosing region in the order it was entered, innermost
    /// last: the one order loops and handlers share, so a crossed leave is seen.
    pub(super) regions: Vec<Region>,
}

impl<E, H> Default for ExitFrames<E, H> {
    fn default() -> Self {
        Self::new()
    }
}

impl<E, H> ExitFrames<E, H> {
    /// A stack with no frame open and no region entered.
    pub fn new() -> Self {
        Self {
            frames: Vec::new(),
            next_serial: Some(FrameSerial::FIRST),
            loops: Vec::new(),
            handlers: Vec::new(),
            regions: Vec::new(),
        }
    }

    /// Open the frame of a block being entered, and answer its serial.
    pub fn open(&mut self) -> Result<FrameSerial, ExitFault> {
        let serial = self.next_serial.ok_or(ExitFault::SerialsExhausted)?;
        self.next_serial = serial.next();
        self.frames.push(Frame {
            serial,
            entries: Vec::new(),
        });
        Ok(serial)
    }

    /// Close the innermost frame and hand back what it owed, in registration
    /// order.
    ///
    /// Refused while a region entered above the frame is still open: the
    /// region's floor would outlive the frames it bounds, and a later jump or
    /// raise would release from frames already closed.
    pub fn close(&mut self) -> Result<Vec<E>, ExitFault> {
        let depth = self
            .frames
            .len()
            .checked_sub(1)
            .ok_or(ExitFault::NoOpenFrame)?;
        self.region_above(depth).map_or(Ok(()), Err)?;
        self.frames
            .pop()
            .map(|frame| frame.entries)
            .ok_or(ExitFault::NoOpenFrame)
    }

    /// The fault a stack of `depth` frames would be in, when a region's floor
    /// lies above it.
    fn region_above(&self, depth: usize) -> Option<ExitFault> {
        let loop_floor = self
            .loops
            .last()
            .copied()
            .map(|floor| (Region::Loop, floor));
        let handler_floor = self
            .handlers
            .last()
            .map(|handler| (Region::Handler, handler.floor));
        [loop_floor, handler_floor]
            .into_iter()
            .flatten()
            .find(|(_, floor)| *floor > depth)
            .map(|(region, floor)| ExitFault::RegionOutlivesFrame {
                region,
                floor,
                depth,
            })
    }

    /// Record that the innermost block owes `entry` at exit.
    pub fn register(&mut self, entry: E) -> Result<(), ExitFault> {
        let frame = self.frames.last_mut().ok_or(ExitFault::NoOpenFrame)?;
        frame.entries.push(entry);
        Ok(())
    }

    /// Record that the block `serial` names owes `entry` at exit — for an entry
    /// decided somewhere other than the block that owes it.
    pub fn register_in(&mut self, serial: FrameSerial, entry: E) -> Result<(), ExitFault> {
        self.frame_mut(serial)?.entries.push(entry);
        Ok(())
    }

    /// [`Self::register_in`] for an entry that must run after every entry of that
    /// block `runs_first` accepts, though it is decided once they are registered.
    ///
    /// ```text
    ///  registered   a   reader   b            exits run right to left
    ///                 ▲
    ///               entry                     b, reader, entry, a
    /// ```
    ///
    /// With no such entry it runs first, as any late one does.
    pub fn register_in_behind(
        &mut self,
        serial: FrameSerial,
        entry: E,
        runs_first: impl FnMut(&E) -> bool,
    ) -> Result<(), ExitFault> {
        let entries = &mut self.frame_mut(serial)?.entries;
        let position = entries.iter().position(runs_first);
        entries.insert(position.unwrap_or(entries.len()), entry);
        Ok(())
    }

    /// The open frame `serial` names.
    fn frame_mut(&mut self, serial: FrameSerial) -> Result<&mut Frame<E>, ExitFault> {
        self.frames
            .iter_mut()
            .find(|frame| frame.serial == serial)
            .ok_or(ExitFault::FrameNotOpen { frame: serial })
    }

    /// Remove every entry `gone` accepts from every open frame, and answer how
    /// many were removed.
    pub fn retract(&mut self, mut gone: impl FnMut(&E) -> bool) -> usize {
        let before = self.len();
        for frame in &mut self.frames {
            frame.entries.retain(|entry| !gone(entry));
        }
        before - self.len()
    }

    /// The innermost open block, or `None` when no frame is open.
    pub fn innermost(&self) -> Option<FrameSerial> {
        self.frames.last().map(|frame| frame.serial)
    }

    /// `true` when the block `serial` names is still open.
    pub fn is_open(&self, serial: FrameSerial) -> bool {
        self.frames.iter().any(|frame| frame.serial == serial)
    }

    /// `true` when `outer` is open and was opened no later than `inner`, which
    /// is open too: the block `outer` names is still running when the block
    /// `inner` names finishes. A frame encloses itself. Either serial closed
    /// or never opened answers `false`, so a caller cannot read an ordering
    /// into a block that no longer exists.
    pub fn encloses(&self, outer: FrameSerial, inner: FrameSerial) -> bool {
        let position = |serial: FrameSerial| self.frames.iter().position(|f| f.serial == serial);
        match (position(outer), position(inner)) {
            (Some(outer_depth), Some(inner_depth)) => outer_depth <= inner_depth,
            (None, _) | (_, None) => false,
        }
    }

    /// `true` when a loop body was entered between `outer` and `inner`: the block
    /// `inner` names closes and opens again while the one `outer` names stays
    /// open. A serial that names no open frame answers `false`.
    pub fn repeats_within(&self, outer: FrameSerial, inner: FrameSerial) -> bool {
        let position = |serial: FrameSerial| self.frames.iter().position(|f| f.serial == serial);
        match (position(outer), position(inner)) {
            (Some(outer_depth), Some(inner_depth)) => self
                .loops
                .iter()
                .any(|floor| outer_depth < *floor && *floor <= inner_depth),
            (None, _) | (_, None) => false,
        }
    }

    /// How many frames are open.
    pub fn depth(&self) -> usize {
        self.frames.len()
    }

    /// How many entries the open frames owe together.
    pub fn len(&self) -> usize {
        self.frames.iter().map(|frame| frame.entries.len()).sum()
    }

    /// `true` when no open frame owes anything.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// What the innermost block owes, in registration order, or `None` when no
    /// frame is open.
    pub fn innermost_entries(&self) -> Option<&[E]> {
        self.frames.last().map(|frame| frame.entries.as_slice())
    }

    /// Every entry of every open frame, outermost frame first and in
    /// registration order within each.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &E> + '_ {
        self.frames.iter().flat_map(|frame| frame.entries.iter())
    }
}
