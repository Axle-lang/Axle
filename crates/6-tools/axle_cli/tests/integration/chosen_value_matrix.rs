//! Every pair of owners a choice can pick from, in every position the choice
//! can sit in, called and launched: whoever owns the value that was picked, it
//! is released once.
//!
//! ```text
//! let x = c == 1 ? <first> : <second>;
//! ```
//!
//! The axes are the kind of value ([`Shape`]), where each side comes from
//! ([`Source`]), how the choice is written ([`Choice`]) and what is done with
//! it ([`Position`]). One program holds every case of a shape and a position,
//! so a case costs a function and not a build. A destructor overwrites the
//! field a case reads: a value released too early is a wrong sum, not luck.
//!
//! Pairs that leak are named by [`Case::leaks`] and held to reading the
//! right values; the day none of them leaks, the exception has to go.

use axle_codegen::OptLevel;

use super::alloc_stats::{build_source_and_run_at, tally_at, AllocCounter};

/// What `lent` and `holder.kept` read as.
const LENT: i32 = 7;
const KEPT: i32 = 8;
/// What a name reads as before a store reaches it.
const BEFORE: i32 = 9;
/// Added by the handler of a case that raises.
const CAUGHT: i32 = 1000;
/// The values of `c` a case runs with: each side, and the last arm of a choice
/// nested in another.
const PATHS: [i32; 3] = [0, 1, 2];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Shape {
    Object,
    EnumPayload,
}

impl Shape {
    fn ty(self) -> &'static str {
        match self {
            Shape::Object => "Node",
            Shape::EnumPayload => "Got",
        }
    }

    fn literal(self, value: impl std::fmt::Display) -> String {
        match self {
            Shape::Object => format!("new Node({value})"),
            Shape::EnumPayload => format!("Got::Full(new Node({value}))"),
        }
    }
}

/// Who owns one side of a choice.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Source {
    /// Written in the branch.
    New,
    /// Handed over by a callee.
    Made,
    /// Handed over by a callee that waits first.
    MadeLate,
    /// Another name of the body.
    Named,
    /// The caller, through a parameter.
    Lent,
    /// The caller's object, through a field.
    Kept,
}

const SOURCES: [Source; 6] = [
    Source::New,
    Source::Made,
    Source::MadeLate,
    Source::Named,
    Source::Lent,
    Source::Kept,
];

impl Source {
    fn written(self, shape: Shape, side: i32) -> String {
        match self {
            Source::New => shape.literal(side),
            Source::Made => format!("made({side})"),
            Source::MadeLate => format!("made_late({side})"),
            Source::Named => format!("named{side}"),
            Source::Lent => "lent".to_string(),
            Source::Kept => "holder.kept".to_string(),
        }
    }

    fn reads_as(self, side: i32) -> i32 {
        match self {
            Source::New | Source::Made | Source::MadeLate | Source::Named => side,
            Source::Lent => LENT,
            Source::Kept => KEPT,
        }
    }

    fn is_handed_over(self) -> bool {
        matches!(self, Source::Made | Source::MadeLate)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Choice {
    Ternary,
    Match,
    /// A choice in the second branch of another; its last arm is the second
    /// side again.
    Nested,
}

const CHOICES: [Choice; 3] = [Choice::Ternary, Choice::Match, Choice::Nested];

/// What is done with the value that was picked.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Position {
    Bound,
    BoundEachTurn,
    BoundUntilABreak,
    BoundBeforeAnEarlyReturn,
    BoundUnderARaise,
    BoundAcrossAWait,
    BoundThenReplaced,
    StoredEachTurn,
    StoredOnOnePath,
    Lent,
    Returned,
}

#[derive(Clone, Copy, Debug)]
struct Case {
    shape: Shape,
    first: Source,
    second: Source,
    choice: Choice,
    position: Position,
}

impl Case {
    fn all(shape: Shape, position: Position) -> Vec<Self> {
        let mut cases = Vec::new();
        for first in SOURCES {
            for second in SOURCES {
                for choice in CHOICES {
                    cases.push(Self {
                        shape,
                        first,
                        second,
                        choice,
                        position,
                    });
                }
            }
        }
        cases.retain(|case| !case.is_refused());
        cases
    }

    fn has(self, wanted: impl Fn(Source) -> bool) -> bool {
        wanted(self.first) || wanted(self.second)
    }

    /// A borrowed parameter cannot be returned (E0513).
    fn is_refused(self) -> bool {
        self.position == Position::Returned && self.has(|side| side == Source::Lent)
    }

    /// The pairs whose release is withheld: they leak, and never free twice.
    fn leaks(self) -> bool {
        let has_kept = self.has(|side| side == Source::Kept);
        match self.shape {
            Shape::Object => match self.position {
                Position::Returned => has_kept || self.has(|side| side == Source::Named),
                Position::StoredEachTurn | Position::StoredOnOnePath => {
                    self.first == Source::New && self.second == Source::New
                }
                Position::Bound
                | Position::BoundEachTurn
                | Position::BoundUntilABreak
                | Position::BoundBeforeAnEarlyReturn
                | Position::BoundUnderARaise
                | Position::BoundAcrossAWait
                | Position::BoundThenReplaced
                | Position::Lent => false,
            },
            Shape::EnumPayload => match self.position {
                Position::Returned => has_kept || self.has(|side| side == Source::Named),
                // No name holds an enum handed straight to a call.
                Position::Lent => self.has(|side| side == Source::New || side.is_handed_over()),
                // The object the enum was read out of no longer releases it.
                Position::StoredEachTurn
                | Position::StoredOnOnePath
                | Position::BoundThenReplaced
                | Position::BoundAcrossAWait => has_kept,
                Position::Bound
                | Position::BoundEachTurn
                | Position::BoundUntilABreak
                | Position::BoundBeforeAnEarlyReturn
                | Position::BoundUnderARaise => {
                    has_kept && self.has(|side| side == Source::MadeLate)
                }
            },
        }
    }

    fn picked(self) -> String {
        let first = self.first.written(self.shape, 1);
        let second = self.second.written(self.shape, 2);
        match self.choice {
            Choice::Ternary => format!("c == 1 ? {first} : {second}"),
            Choice::Match => format!("match c {{ 1 => {first}, _ => {second} }}"),
            Choice::Nested => format!("c == 1 ? {first} : (c == 2 ? {second} : {second})"),
        }
    }

    /// The functions of the case; `case{index}` is the one to run.
    fn written(self, index: usize) -> String {
        let ty = self.shape.ty();
        let picked = self.picked();
        let start = self.shape.literal(BEFORE);
        let named: String = [(self.first, 1), (self.second, 2)]
            .into_iter()
            .filter(|(source, _)| *source == Source::Named)
            .map(|(_, side)| format!("let named{side} : {ty} = {}; ", self.shape.literal(side)))
            .collect();
        let parameters = format!("c : i32, lent : {ty}, holder : Holder");
        let body = match self.position {
            Position::Bound => format!("let x : {ty} = {picked}; sum = read(x);"),
            Position::BoundEachTurn => {
                format!("for (i of 0..3) {{ let x : {ty} = {picked}; sum = sum + read(x); }}")
            }
            Position::BoundUntilABreak => format!(
                "for (i of 0..5) {{ let x : {ty} = {picked}; sum = sum + read(x); if (i == 1) {{ break; }} }}"
            ),
            Position::BoundBeforeAnEarlyReturn => {
                format!("let x : {ty} = {picked}; if (c > 0) {{ return read(x); }}")
            }
            Position::BoundUnderARaise => format!(
                "try {{ let x : {ty} = {picked}; sum = sum + read(x); raise(c); }} catch e : Exception {{ sum = sum + {CAUGHT}; }}"
            ),
            Position::BoundAcrossAWait => {
                format!("let x : {ty} = {picked}; sleep(1); sum = read(x);")
            }
            Position::BoundThenReplaced => format!(
                "var x : {ty} = {picked}; sum = read(x); x = {picked}; sum = sum + read(x);"
            ),
            Position::StoredEachTurn => format!(
                "var x : {ty} = {start}; for (i of 0..3) {{ x = {picked}; sum = sum + read(x); }}"
            ),
            Position::StoredOnOnePath => {
                format!("var x : {ty} = {start}; if (c > 1) {{ x = {picked}; }} sum = read(x);")
            }
            Position::Lent => format!("sum = read({picked});"),
            Position::Returned => {
                return format!(
                    "fn give{index}({parameters}) : {ty} {{ {named}return {picked}; }}
fn case{index}({parameters}) : i32 {{ let x : {ty} = give{index}(c, lent, holder); return read(x); }}
"
                );
            }
        };
        format!("fn case{index}({parameters}) : i32 {{ var sum : i32 = 0; {named}{body} return sum; }}\n")
    }

    fn expected(self, c: i32) -> i32 {
        let value = match c {
            1 => self.first.reads_as(1),
            _ => self.second.reads_as(2),
        };
        match self.position {
            Position::Bound | Position::BoundAcrossAWait | Position::Lent | Position::Returned => {
                value
            }
            Position::BoundEachTurn | Position::StoredEachTurn => 3 * value,
            Position::BoundUntilABreak | Position::BoundThenReplaced => 2 * value,
            Position::BoundBeforeAnEarlyReturn => match c > 0 {
                true => value,
                false => 0,
            },
            Position::BoundUnderARaise => match c > 0 {
                true => value + CAUGHT,
                false => value,
            },
            Position::StoredOnOnePath => match c > 1 {
                true => value,
                false => BEFORE,
            },
        }
    }
}

/// One program running `cases`, each called and launched. It exits with the
/// number of the first case that reads a wrong value, counted from one.
fn program(shape: Shape, cases: &[Case]) -> String {
    let ty = shape.ty();
    let made = shape.literal("n");
    let functions: String = cases
        .iter()
        .enumerate()
        .map(|(index, case)| case.written(index))
        .collect();
    let read = match shape {
        Shape::Object => "return x.n;",
        Shape::EnumPayload => "return match x { Got::Full(node) => node.n, Got::Empty => 0 };",
    };
    let mut runs = String::new();
    for (index, case) in cases.iter().enumerate() {
        for c in PATHS {
            let expected = case.expected(c);
            let number = index + 1;
            runs.push_str(&format!(
                "    if (case{index}({c}, lent, holder) != {expected}) {{ return {number}; }}
    if ((await spawn case{index}({c}, lent, holder)) != {expected}) {{ return {number}; }}\n"
            ));
        }
    }
    format!(
        "class Node {{ pub n : i32; constructor(n : i32) {{ self.n = n; }} drop() {{ self.n = -1; }} }}
enum Got {{ Full(Node), Empty }}
class Holder {{ pub kept : {ty}; constructor(own kept : {ty}) {{ self.kept = kept; }} }}
fn made(n : i32) : {ty} {{ return {made}; }}
fn made_late(n : i32) : {ty} {{ sleep(1); return {made}; }}
fn read(x : {ty}) : i32 {{ {read} }}
fn raise(c : i32) : void ! Exception {{ if (c > 0) {{ throw Exception(\"raised\"); }} }}
{functions}
fn main() : i32 {{
    let lent : {ty} = {lent};
    let holder : Holder = new Holder({kept});
{runs}    return 0;
}}
",
        lent = shape.literal(LENT),
        kept = shape.literal(KEPT),
    )
}

/// Every case of `shape` in `position`: the sound ones read the right values
/// and free what they allocate, the others still leak.
fn assert_each_value_is_released_once(shape: Shape, position: Position) {
    let (leaking, sound): (Vec<Case>, Vec<Case>) = Case::all(shape, position)
        .into_iter()
        .partition(|case| case.leaks());
    let tag = format!("chosen_{shape:?}_{position:?}").to_lowercase();

    let source = program(shape, &sound);
    let (allocs, frees) = tally_at(&source, &tag, OptLevel::O0);
    assert_eq!(allocs, frees, "{tag}: allocations against releases");
    let (code, stderr) =
        build_source_and_run_at(&source, AllocCounter::Uncounted, &tag, OptLevel::O2);
    assert_eq!(code, Some(0), "{tag}: the case at O2, from one\n{stderr}");

    if !leaking.is_empty() {
        let tag = format!("{tag}_leaks");
        let (allocs, frees) = tally_at(&program(shape, &leaking), &tag, OptLevel::O0);
        assert!(
            allocs > frees,
            "{tag}: nothing leaks any more, take the pairs out of `Case::leaks`"
        );
    }
}

#[test]
fn test_chosen_object_bound_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::Bound);
}

#[test]
fn test_chosen_object_bound_each_turn_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundEachTurn);
}

#[test]
fn test_chosen_object_bound_until_a_break_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundUntilABreak);
}

#[test]
fn test_chosen_object_bound_before_an_early_return_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundBeforeAnEarlyReturn);
}

#[test]
fn test_chosen_object_bound_under_a_raise_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundUnderARaise);
}

#[test]
fn test_chosen_object_bound_across_a_wait_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundAcrossAWait);
}

#[test]
fn test_chosen_object_bound_then_replaced_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::BoundThenReplaced);
}

#[test]
fn test_chosen_object_stored_each_turn_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::StoredEachTurn);
}

#[test]
fn test_chosen_object_stored_on_one_path_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::StoredOnOnePath);
}

#[test]
fn test_chosen_object_lent_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::Lent);
}

#[test]
fn test_chosen_object_returned_is_released_once() {
    assert_each_value_is_released_once(Shape::Object, Position::Returned);
}

#[test]
fn test_chosen_enum_payload_bound_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::Bound);
}

#[test]
fn test_chosen_enum_payload_bound_each_turn_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundEachTurn);
}

#[test]
fn test_chosen_enum_payload_bound_until_a_break_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundUntilABreak);
}

#[test]
fn test_chosen_enum_payload_bound_before_an_early_return_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundBeforeAnEarlyReturn);
}

#[test]
fn test_chosen_enum_payload_bound_under_a_raise_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundUnderARaise);
}

#[test]
fn test_chosen_enum_payload_bound_across_a_wait_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundAcrossAWait);
}

#[test]
fn test_chosen_enum_payload_bound_then_replaced_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::BoundThenReplaced);
}

#[test]
fn test_chosen_enum_payload_stored_each_turn_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::StoredEachTurn);
}

#[test]
fn test_chosen_enum_payload_stored_on_one_path_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::StoredOnOnePath);
}

#[test]
fn test_chosen_enum_payload_lent_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::Lent);
}

#[test]
fn test_chosen_enum_payload_returned_is_released_once() {
    assert_each_value_is_released_once(Shape::EnumPayload, Position::Returned);
}
