//! The values a journey carries: how each is made, read and handed over.

/// A value that owns storage, reached through a different number of owners.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Item {
    Object,
    Array,
    Objects,
    Rows,
    Shared,
    EnumPayload,
    Struct,
    Holder,
}

impl Item {
    /// The type as a program spells it.
    pub(super) fn ty(self) -> &'static str {
        match self {
            Item::Object => "Node",
            Item::Array => "i32[]",
            Item::Objects => "Node[]",
            Item::Rows => "i32[][]",
            Item::Shared => "Shared<Node>",
            Item::EnumPayload => "Slot",
            Item::Struct => "Inner",
            Item::Holder => "Holder",
        }
    }

    /// The expression that builds one holding `v`.
    pub(super) fn made(self) -> &'static str {
        match self {
            Item::Object => "new Node(v)",
            Item::Array => "filled(v)",
            Item::Objects => "row(v)",
            Item::Rows => "grid(v)",
            Item::Shared => "share new Node(v)",
            Item::EnumPayload => "Slot::Full(new Node(v))",
            Item::Struct => "Inner { node: new Node(v), tag: v }",
            Item::Holder => "new Holder(new Node(v))",
        }
    }

    /// The expression that reads back what the one at `place` was built with.
    pub(super) fn read(self, place: &str) -> String {
        match self {
            Item::Object | Item::Shared => format!("{place}.v"),
            Item::Array => format!("{place}[0]"),
            Item::Objects => format!("{place}[1].v"),
            Item::Rows => format!("{place}[1][0]"),
            Item::EnumPayload => format!("peek({place})"),
            Item::Struct | Item::Holder => format!("{place}.node.v"),
        }
    }

    /// The word a plain store or return of a name needs in front of it: only a
    /// struct must say whether it is copied or handed over.
    pub(super) fn moved_by(self) -> &'static str {
        match self {
            Item::Struct => "own ",
            Item::Object
            | Item::Array
            | Item::Objects
            | Item::Rows
            | Item::Shared
            | Item::EnumPayload
            | Item::Holder => "",
        }
    }

    /// The word an `own` parameter needs at the call site: a counted handle and
    /// an enum take none.
    pub(super) fn given_by(self) -> &'static str {
        match self {
            Item::Shared | Item::EnumPayload => "",
            Item::Object
            | Item::Array
            | Item::Objects
            | Item::Rows
            | Item::Struct
            | Item::Holder => "own ",
        }
    }
}
