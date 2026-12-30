//! What may have become of one storage by a point of a body, over every path
//! that reaches the point.
//!
//! A set and not a single answer: two paths that disagree keep both, and a
//! question is answered only when every member of the set agrees. That is what
//! makes an accusation certain and leaves the rest unproven.

/// The things that may have happened to one storage.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Standing {
    /// A path reaches here without having made it.
    pub unmade: bool,
    /// Made, and nobody has released it.
    pub owed: bool,
    /// Released.
    pub released: bool,
    /// Given to somebody else, who answers for it.
    pub handed_over: bool,
}

/// What a release does to a storage of a given standing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use = "a second release is the double free this module exists to see"]
pub enum ReleaseCheck {
    /// Every path that made the storage still owes it.
    First,
    /// Every path that reaches here has released it already.
    Second,
    /// The paths disagree, or somebody else answers for it.
    Unproven,
}

/// What a storage is left as when its body ends, or when its name is made anew.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[must_use = "a leak nobody reads is a leak nobody sees"]
pub enum EndCheck {
    /// Nothing is left owed.
    Settled,
    /// A path that made it owes it still, and no path ever settled it.
    Leaked,
    /// Some path settled it and another did not.
    Unproven,
}

impl Standing {
    /// No path has made it.
    pub const UNMADE: Self = Self {
        unmade: true,
        ..Self::NOWHERE
    };
    /// It has just been made.
    pub const OWED: Self = Self {
        owed: true,
        ..Self::NOWHERE
    };
    /// It has just been released.
    pub const RELEASED: Self = Self {
        released: true,
        ..Self::NOWHERE
    };
    /// It has just been given away.
    pub const HANDED_OVER: Self = Self {
        handed_over: true,
        ..Self::NOWHERE
    };
    /// No path reaches the point.
    const NOWHERE: Self = Self {
        unmade: false,
        owed: false,
        released: false,
        handed_over: false,
    };

    /// Everything either side says may have happened.
    #[must_use]
    pub fn join(self, other: Self) -> Self {
        Self {
            unmade: self.unmade || other.unmade,
            owed: self.owed || other.owed,
            released: self.released || other.released,
            handed_over: self.handed_over || other.handed_over,
        }
    }

    /// Whether `other` allows everything `self` does.
    pub fn is_within(self, other: Self) -> bool {
        self.join(other) == other
    }

    /// What releasing it here does.
    pub fn on_release(self) -> ReleaseCheck {
        match self {
            Self::RELEASED => ReleaseCheck::Second,
            Self {
                owed: true,
                released: false,
                handed_over: false,
                ..
            } => ReleaseCheck::First,
            Self { .. } => ReleaseCheck::Unproven,
        }
    }

    /// What it is left as if nothing more happens to it.
    pub fn at_end(self) -> EndCheck {
        match (self.owed, self.released || self.handed_over) {
            (false, _) => EndCheck::Settled,
            (true, false) => EndCheck::Leaked,
            (true, true) => EndCheck::Unproven,
        }
    }
}
