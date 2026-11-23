//! Which input a function's result may name, and the solve of that answer
//! over a call graph.
//!
//! A caller binding a call's result must know whether the result is storage
//! it now owns, an input it handed in under another name, or neither proven.
//! Reading it as owned when it is an input frees one value twice; reading it
//! as unrelated when it is an input lets the input's frame slot die under it.
//!
//! The solve starts from [`ResultAlias::AnyInput`] for every function, the
//! answer no reader can be hurt by, and every round recomputes each verdict
//! from the previous table. Each round is therefore a sound answer on its own:
//! a verdict only moves from `AnyInput` to a precise one when every return path
//! agrees, and a forwarded path is read through a verdict that was already
//! sound. The round bound is a guard the solve never reaches: see
//! [`ResultAliasTable::solve`].
//!
//! Entry: one list of return sources per function, stated by the caller's
//! walk. Exit: one verdict per function; a function outside the solve is
//! [`ResultAlias::Unread`], and a path forwarded to one reads as `AnyInput`.

use std::collections::BTreeMap;

/// What the result of a call names, as far as its callee was read.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ResultAlias {
    /// No walk read the function: a body the solve was not given. A reader
    /// keeps whatever it decides for a call it knows nothing about.
    #[default]
    Unread,
    /// Read, and nothing proven: the result may name any input, or a part of
    /// one.
    AnyInput,
    /// The result names no input: storage the caller now owns alone, or a
    /// value that carries no storage.
    NoInput,
    /// On every return path the result is the input at this position (the
    /// receiver is position 0 of a method), never a part of it.
    Input {
        /// The argument position, receiver included.
        index: usize,
    },
}

impl ResultAlias {
    /// The verdict of a function one path of which yields `self` and another
    /// `other`: equal answers survive, any disagreement is `AnyInput`.
    pub fn join(self, other: ResultAlias) -> ResultAlias {
        match self == other {
            true => self,
            false => ResultAlias::AnyInput,
        }
    }

    /// The input position the result is, whole, on every return path: the one
    /// verdict a caller can join to a name rather than withhold around.
    pub fn whole_input(self) -> Option<usize> {
        match self {
            ResultAlias::Input { index } => Some(index),
            ResultAlias::Unread | ResultAlias::AnyInput | ResultAlias::NoInput => None,
        }
    }
}

/// What one return path of a function yields.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnSource<F> {
    /// A value the walk can say nothing about.
    Unread,
    /// The function's own input at this position.
    Input {
        /// The position, receiver included.
        index: usize,
    },
    /// The result of a call to `callee`, whose argument at position `j` is the
    /// calling function's input `inputs[j]` (`None`: not an input).
    Forwarded {
        /// The function called.
        callee: F,
        /// Per argument position, the caller input it passes on.
        inputs: Vec<Option<usize>>,
    },
}

/// How a caller states one function to the solve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReturnShape<F> {
    /// Every return path is storage the caller owns alone, or no storage: the
    /// caller's own proof, which the solve does not second-guess.
    Owned,
    /// The return paths, one source each.
    Paths(Vec<ReturnSource<F>>),
}

/// One [`ResultAlias`] per function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultAliasTable<F: Ord> {
    verdicts: BTreeMap<F, ResultAlias>,
}

impl<F: Ord + Clone> ResultAliasTable<F> {
    /// Solve the functions of `shapes`.
    ///
    /// # Termination
    /// A verdict only ever moves from `AnyInput` to a precise one: a path reads
    /// its callee's verdict, which is precise only once it has been, and a
    /// precise verdict names one fixed input whatever later rounds learn, so the
    /// join of fixed answers is fixed. Each function therefore changes at most
    /// once and a round that changes nothing is the fixpoint, so `shapes.len()`
    /// moving rounds and one stable one fit under the round cap, which a table
    /// never reaches. A cap that did trip would still leave a table every round
    /// of which is sound, so there is no refusal to return.
    pub fn solve(shapes: &BTreeMap<F, ReturnShape<F>>) -> Self {
        let mut table = ResultAliasTable {
            verdicts: shapes
                .keys()
                .map(|function| (function.clone(), ResultAlias::AnyInput))
                .collect(),
        };
        let round_cap = shapes.len() + 2;
        for _ in 0..round_cap {
            let next: BTreeMap<F, ResultAlias> = shapes
                .iter()
                .map(|(function, shape)| (function.clone(), table.verdict_of(shape)))
                .collect();
            if next == table.verdicts {
                break;
            }
            table.verdicts = next;
        }
        table
    }

    /// The verdict of `function`; one outside the solve is `Unread`.
    pub fn get(&self, function: &F) -> ResultAlias {
        self.verdicts
            .get(function)
            .copied()
            .unwrap_or(ResultAlias::Unread)
    }

    fn verdict_of(&self, shape: &ReturnShape<F>) -> ResultAlias {
        let paths = match shape {
            ReturnShape::Owned => return ResultAlias::NoInput,
            ReturnShape::Paths(paths) => paths,
        };
        let mut verdicts = paths.iter().map(|source| self.source_verdict(source));
        let Some(first) = verdicts.next() else {
            return ResultAlias::AnyInput;
        };
        verdicts.fold(first, ResultAlias::join)
    }

    fn source_verdict(&self, source: &ReturnSource<F>) -> ResultAlias {
        match source {
            ReturnSource::Unread => ResultAlias::AnyInput,
            ReturnSource::Input { index } => ResultAlias::Input { index: *index },
            ReturnSource::Forwarded { callee, inputs } => match self.get(callee) {
                ResultAlias::Input { index } => match inputs.get(index).copied().flatten() {
                    Some(input) => ResultAlias::Input { index: input },
                    None => ResultAlias::AnyInput,
                },
                // An owned result of the callee is owned on this path only; the
                // function's own proof of ownership is `ReturnShape::Owned`.
                ResultAlias::NoInput | ResultAlias::AnyInput | ResultAlias::Unread => {
                    ResultAlias::AnyInput
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RECEIVER: usize = 0;

    fn table(shapes: Vec<(u32, ReturnShape<u32>)>) -> ResultAliasTable<u32> {
        ResultAliasTable::solve(&shapes.into_iter().collect())
    }

    /// Reddens when a chain needs more rounds than the cap allows: the head of a
    /// long forwarding chain must still resolve to the input the tail returns.
    #[test]
    fn test_result_alias_solve_resolves_a_forwarding_chain_as_long_as_the_table() {
        const CHAIN: u32 = 64;
        let mut shapes = vec![(
            CHAIN,
            ReturnShape::Paths(vec![ReturnSource::Input { index: RECEIVER }]),
        )];
        for function in 0..CHAIN {
            shapes.push((
                function,
                ReturnShape::Paths(vec![ReturnSource::Forwarded {
                    callee: function + 1,
                    inputs: vec![Some(RECEIVER)],
                }]),
            ));
        }
        let solved = table(shapes);
        for function in 0..=CHAIN {
            assert_eq!(
                solved.get(&function),
                ResultAlias::Input { index: RECEIVER },
                "function {function}"
            );
        }
    }

    #[test]
    fn test_result_alias_returned_receiver_names_input_zero() {
        let solved = table(vec![(
            1,
            ReturnShape::Paths(vec![ReturnSource::Input { index: RECEIVER }]),
        )]);
        assert_eq!(solved.get(&1), ResultAlias::Input { index: RECEIVER });
    }

    #[test]
    fn test_result_alias_forwarded_receiver_maps_through_the_argument() {
        let solved = table(vec![
            (
                1,
                ReturnShape::Paths(vec![ReturnSource::Input { index: RECEIVER }]),
            ),
            (
                2,
                ReturnShape::Paths(vec![ReturnSource::Forwarded {
                    callee: 1,
                    inputs: vec![Some(1)],
                }]),
            ),
        ]);
        assert_eq!(solved.get(&2), ResultAlias::Input { index: 1 });
    }

    #[test]
    fn test_result_alias_two_inputs_disagree_any_input() {
        let solved = table(vec![(
            1,
            ReturnShape::Paths(vec![
                ReturnSource::Input { index: 0 },
                ReturnSource::Input { index: 1 },
            ]),
        )]);
        assert_eq!(solved.get(&1), ResultAlias::AnyInput);
    }

    #[test]
    fn test_result_alias_forwarded_non_input_argument_any_input() {
        let solved = table(vec![
            (
                1,
                ReturnShape::Paths(vec![ReturnSource::Input { index: 0 }]),
            ),
            (
                2,
                ReturnShape::Paths(vec![ReturnSource::Forwarded {
                    callee: 1,
                    inputs: vec![None],
                }]),
            ),
        ]);
        assert_eq!(solved.get(&2), ResultAlias::AnyInput);
    }

    #[test]
    fn test_result_alias_self_recursion_stays_any_input() {
        let solved = table(vec![(
            1,
            ReturnShape::Paths(vec![
                ReturnSource::Input { index: 0 },
                ReturnSource::Forwarded {
                    callee: 1,
                    inputs: vec![Some(0)],
                },
            ]),
        )]);
        assert_eq!(solved.get(&1), ResultAlias::AnyInput);
    }

    #[test]
    fn test_result_alias_owned_and_outside_the_solve() {
        let solved = table(vec![(1, ReturnShape::Owned)]);
        assert_eq!(solved.get(&1), ResultAlias::NoInput);
        assert_eq!(solved.get(&9), ResultAlias::Unread);
    }

    /// Only a precise verdict names an input whole; the three others name none
    /// a caller may join to.
    #[test]
    fn test_result_alias_whole_input_only_for_a_precise_verdict() {
        assert_eq!(
            ResultAlias::Input { index: RECEIVER }.whole_input(),
            Some(RECEIVER)
        );
        for verdict in [
            ResultAlias::Unread,
            ResultAlias::AnyInput,
            ResultAlias::NoInput,
        ] {
            assert_eq!(verdict.whole_input(), None, "{verdict:?}");
        }
    }
}
