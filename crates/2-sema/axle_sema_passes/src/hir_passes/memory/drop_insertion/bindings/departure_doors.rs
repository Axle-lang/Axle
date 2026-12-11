//! The doors a local leaves its frame by, read once for the planner and the
//! marker of a drop flag.
//!
//! A value a name owns leaves through one of a closed set of operand slots: an
//! argument a callee keeps, an argument a constructor parks in the object, a
//! value stored into a field, a slot or through a pointer, an enum payload, the
//! operand of `share`, or an argument handed to a launched task. Each such slot
//! is a **door**.
//!
//! Two readers must agree on every door, or a value released by its new holder
//! is released again at the exit: the planner that decides a name carries a
//! flag (`bindings::moved_out`, `bindings::flag_candidates`), and the walk that
//! sets the flag where the value leaves (`bindings::flag_in_place`,
//! `Walker::flag_moves_before`). Both read [`DepartureDoors`], so the door the
//! plan counted is the door the walk marks; the walk counts what it reached and
//! the pass refuses a body where the two differ.
//!
//! A door is read off the node alone, never off where the node sits: whether
//! a constructor's object is ever torn down depends on the binding it is
//! stored under, and that context is the planner's to weigh
//! (`MovedOutCollector::note_ctor_args`), which refuses a flag for the name
//! rather than disagreeing with the table.
//!
//! Entry: an expression of a body, untouched or rewritten by the walk. Exit:
//! its doors, one per slot naming a local, in slot order.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};

use axle_hir::expr::{HirExpr, HirExprKind, HirLValue};

use super::call_moves::{self, CallMoves};

/// Which operand slot of a node a value leaves through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum DoorSlot {
    /// Argument `i` of a call whose callee keeps it.
    CallArg(usize),
    /// Argument `i` of an allocation whose constructor parks it in an object a
    /// teardown releases.
    CtorArg(usize),
    /// The value of a store into a field, an array slot or through a pointer.
    StoredValue,
    /// The operand of `share`, which becomes counted storage there.
    SharedOperand,
    /// Payload `i` of an enum constructor.
    EnumPayload(usize),
    /// The launched callee of a `spawn`.
    LaunchedCallee,
    /// Launch argument `i` the frame gives up to the task.
    LaunchArg(usize),
}

/// Whether the walk can set a flag where a value leaves by a door.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) enum Markable {
    /// The operand is evaluated in this frame, where the walk can set the flag
    /// right before the door takes it.
    InPlace,
    /// The value is handed to a task under rules of its own, so no mark of
    /// this frame says which path launched it.
    Never,
}

/// One way a local leaves at one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) struct Door {
    /// The operand slot it leaves through.
    pub(in super::super) slot: DoorSlot,
    /// The local that slot names.
    pub(in super::super) local: LocalId,
}

impl Door {
    /// Whether the walk can mark this door.
    pub(in super::super) fn markable(self) -> Markable {
        match self.slot {
            DoorSlot::CallArg(_)
            | DoorSlot::CtorArg(_)
            | DoorSlot::StoredValue
            | DoorSlot::SharedOperand
            | DoorSlot::EnumPayload(_) => Markable::InPlace,
            DoorSlot::LaunchedCallee | DoorSlot::LaunchArg(_) => Markable::Never,
        }
    }
}

impl DoorSlot {
    /// The operand of `node` this slot names, for the walk to mark in place.
    /// `None` when `node` has no such operand.
    pub(in super::super) fn operand_mut(self, node: &mut HirExpr) -> Option<&mut HirExpr> {
        match self {
            DoorSlot::CtorArg(index) => node
                .allocation_args_mut()
                .and_then(|args| args.get_mut(index)),
            DoorSlot::CallArg(index) => {
                let HirExprKind::Call(call) = &mut node.kind else {
                    return None;
                };
                call.args.get_mut(index)
            }
            DoorSlot::StoredValue => {
                let HirExprKind::Assign(assign) = &mut node.kind else {
                    return None;
                };
                Some(&mut assign.value)
            }
            DoorSlot::SharedOperand => {
                let HirExprKind::ShareOwned(inner) = &mut node.kind else {
                    return None;
                };
                Some(inner)
            }
            DoorSlot::EnumPayload(index) => {
                let HirExprKind::EnumCtor { payload, .. } = &mut node.kind else {
                    return None;
                };
                payload.get_mut(index)
            }
            DoorSlot::LaunchedCallee | DoorSlot::LaunchArg(_) => None,
        }
    }
}

/// The local an operand hands over at its door, read through the casts that
/// keep its value and never through a block.
///
/// A block's tail is no name the walk can mark: the walk rewrites a value block
/// before it reaches the statement holding it, and the tail it hoists is a
/// temporary, so `self.items = { let buf = ..; buf }` would be a door the plan
/// counts for `buf` and the walk never meets — and the flag, declared inside
/// the block, is out of scope at the store. Such a departure is still a move
/// (`bindings::moved_out` reads it through the block), which keeps the name's
/// release withheld body-wide: a leak on the paths that skip it, never a
/// second release.
fn named_at_the_door(operand: &HirExpr) -> Option<LocalId> {
    operand.peel_casts().reads_local()
}

/// The one table of doors; see the module doc.
#[derive(Clone, Copy)]
pub(in super::super) struct DepartureDoors<'a> {
    /// Which arguments a call keeps past its return.
    pub(in super::super) calls: CallMoves<'a>,
    /// The classes whose teardown releases what their constructor parks: an
    /// argument parked in any other object gains no releaser.
    pub(in super::super) destructors: &'a HashSet<TypeId>,
}

impl DepartureDoors<'_> {
    /// The doors at `node` itself, its operands' own doors excluded.
    ///
    /// A strong-refcounted operand of a constructor or an enum payload is
    /// co-owned, not moved: the slot raises a count and the name keeps its own.
    pub(in super::super) fn at(&self, node: &HirExpr) -> Vec<Door> {
        match &node.kind {
            HirExprKind::Call(call) => call
                .args
                .iter()
                .enumerate()
                .filter(|(index, _)| self.calls.keeps_argument(node, *index))
                .filter_map(|(index, arg)| {
                    named_at_the_door(arg).map(|local| Door {
                        slot: DoorSlot::CallArg(index),
                        local,
                    })
                })
                .collect(),
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.constructor_doors(node),
            HirExprKind::Assign(assign) => match &assign.target {
                HirLValue::Field { .. } | HirLValue::Index { .. } | HirLValue::Deref(_) => {
                    named_at_the_door(&assign.value)
                        .map(|local| Door {
                            slot: DoorSlot::StoredValue,
                            local,
                        })
                        .into_iter()
                        .collect()
                }
                HirLValue::Local(_) | HirLValue::Param(_) | HirLValue::Error => Vec::new(),
            },
            // Read as `ReleasedElsewhere::consumed_by_transition` reads it, through
            // every wrapper: the withholding a flag lifts and the door that sets
            // the flag must name the same local.
            HirExprKind::ShareOwned(inner) => inner
                .peel_to_local()
                .map(|local| Door {
                    slot: DoorSlot::SharedOperand,
                    local,
                })
                .into_iter()
                .collect(),
            HirExprKind::EnumCtor { payload, .. } => payload
                .iter()
                .enumerate()
                .filter(|(_, value)| !value.ty.is_strong_refcounted())
                .filter_map(|(index, value)| {
                    value.reads_local().map(|local| Door {
                        slot: DoorSlot::EnumPayload(index),
                        local,
                    })
                })
                .collect(),
            HirExprKind::Spawn(spawn) => {
                let callee = spawn.call.reads_local().map(|local| Door {
                    slot: DoorSlot::LaunchedCallee,
                    local,
                });
                let given_up = spawn
                    .launch_args()
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| spawn.arg_handover(*index).frame_gives_up())
                    .filter_map(|(index, arg)| {
                        arg.reads_local().map(|local| Door {
                            slot: DoorSlot::LaunchArg(index),
                            local,
                        })
                    });
                callee.into_iter().chain(given_up).collect()
            }
            // No operand of these leaves the frame through the node itself.
            // Enumerated, so a new kind that moves a value must name its door.
            HirExprKind::IntLiteral(_)
            | HirExprKind::LayoutQuery(_)
            | HirExprKind::FloatLiteral(_)
            | HirExprKind::BoolLiteral(_)
            | HirExprKind::CharLiteral(_)
            | HirExprKind::StringLiteral(_)
            | HirExprKind::NullLiteral
            | HirExprKind::Local(_)
            | HirExprKind::Param(_)
            | HirExprKind::Global(_)
            | HirExprKind::Field(_)
            | HirExprKind::SafeField(_)
            | HirExprKind::Index(_)
            | HirExprKind::ScopedPath { .. }
            | HirExprKind::SelfExpr
            | HirExprKind::ArithBinary(_)
            | HirExprKind::CmpBinary(_)
            | HirExprKind::LogicBinary(_)
            | HirExprKind::BitBinary(_)
            | HirExprKind::RangeBinary(_)
            | HirExprKind::StringConcat { .. }
            | HirExprKind::Unary(_)
            | HirExprKind::NewArray(_)
            | HirExprKind::StructInit(_)
            | HirExprKind::ArrayInit(_)
            | HirExprKind::HeapArrayInit { .. }
            | HirExprKind::ArrayConcat { .. }
            | HirExprKind::ArrayRepeat { .. }
            | HirExprKind::TupleInit(_)
            | HirExprKind::TupleAccess { .. }
            | HirExprKind::Block(_)
            | HirExprKind::Ternary(_)
            | HirExprKind::Match(_)
            | HirExprKind::MatchType(_)
            | HirExprKind::NullCoalesce(_)
            | HirExprKind::Compound(_)
            | HirExprKind::IncDec(_)
            | HirExprKind::Deref(_)
            | HirExprKind::ArrayLen(_)
            | HirExprKind::AddrOf(_)
            | HirExprKind::RefcountInc { .. }
            | HirExprKind::RefcountDec { .. }
            | HirExprKind::TryUnwrapShared(_)
            | HirExprKind::Downgrade(_)
            | HirExprKind::UpgradeWeak(_)
            | HirExprKind::WeakDec(_)
            | HirExprKind::Cast(_)
            | HirExprKind::TypeCheck(_)
            | HirExprKind::AsyncBlock(_)
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::Lambda(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => Vec::new(),
        }
    }

    /// The arguments an allocation's constructor parks in an object whose
    /// class a teardown releases, each a bare local the object takes over.
    fn constructor_doors(&self, alloc: &HirExpr) -> Vec<Door> {
        let torn_down = alloc
            .allocation_ctor_type()
            .is_some_and(|class| self.destructors.contains(&class));
        if !torn_down {
            return Vec::new();
        }
        self.calls
            .facts
            .allocation_ctor_args(alloc)
            .into_iter()
            .enumerate()
            .filter(|(_, arg)| !arg.value.ty.is_strong_refcounted() && arg.retains())
            .filter_map(|(index, arg)| {
                arg.value.reads_local().map(|local| Door {
                    slot: DoorSlot::CtorArg(index),
                    local,
                })
            })
            .collect()
    }

    /// The nodes `expr` evaluates whenever it runs, as the walk marks them
    /// ahead of a statement: those whose id names that node alone. A node
    /// sharing its id with others is left to the mark in place, so no door is
    /// marked twice or claimed by the wrong statement.
    pub(in super::super) fn spine_nodes(&self, expr: &HirExpr) -> HashSet<HirNodeId> {
        let mut nodes = HashSet::new();
        call_moves::for_each_spine_node(expr, &mut |node| {
            if node.id.names_one_node() {
                nodes.insert(node.id);
            }
        });
        nodes
    }

    /// The doors on the spine of `expr`, every one of them, for the planner
    /// that counts a departure there as unconditional at its depth.
    pub(in super::super) fn on_spine(&self, expr: &HirExpr) -> Vec<Door> {
        let mut doors = Vec::new();
        call_moves::for_each_spine_node(expr, &mut |node| doors.extend(self.at(node)));
        doors
    }

    /// The doors on the spine of `expr` the mark ahead of its statement
    /// covers ([`Self::spine_nodes`]).
    pub(in super::super) fn covered_on_spine(&self, expr: &HirExpr) -> Vec<Door> {
        let mut doors = Vec::new();
        call_moves::for_each_spine_node(expr, &mut |node| {
            if node.id.names_one_node() {
                doors.extend(self.at(node));
            }
        });
        doors
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, TypeId};

    use axle_hir::expr::HirAssignExpr;
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, with_program_tables,
    };
    use crate::tests;

    const STORED: u32 = 3;

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `self.f = <value>`, the node a store door sits at.
    fn field_store(value: HirExpr) -> HirExpr {
        let receiver = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            value.ty.clone(),
            HirExprKind::SelfExpr,
        );
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            value.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target: HirLValue::Field {
                    receiver: Box::new(receiver),
                    index: 0,
                    origin: TypeId::new(1),
                    bytes: Default::default(),
                },
                value: Box::new(value),
            }),
        )
    }

    fn doors_at(node: &HirExpr) -> Vec<Door> {
        with_program_tables(&HirProgram::new(), |tables| {
            tables.departure_doors().at(node)
        })
    }

    /// A name stored into a field leaves through the store.
    #[test]
    fn test_departure_doors_a_name_stored_into_a_field_is_a_door() {
        let doors = doors_at(&field_store(local_operand(STORED)));
        assert_eq!(
            doors,
            vec![Door {
                slot: DoorSlot::StoredValue,
                local: LocalId::new(STORED),
            }]
        );
    }

    /// A value block whose tail is the name is no door of it: the walk
    /// rewrites the block before it reaches the store, and the flag declared
    /// inside it is out of scope there.
    #[test]
    fn test_departure_doors_a_block_tail_stored_into_a_field_is_no_door() {
        let tail = local_operand(STORED);
        let ty = tail.ty.clone();
        let block = HirExpr::new(
            HirNodeId::new(4),
            sp(),
            ty,
            HirExprKind::Block(Box::new(HirBlock::with_result(Vec::new(), tail, sp()))),
        );
        assert!(doors_at(&field_store(block)).is_empty());
    }

    /// An owning-element array literal stored into a field lowers to a value
    /// block whose tail is the buffer: the body must analyse, the planner and
    /// the walk agreeing that the store is no door of the buffer.
    #[test]
    fn test_departure_doors_an_array_literal_stored_into_a_field_analyses() {
        let program = tests::analyze_code_uninlined(
            "class Cell {
    pub(file) n : i32;
    constructor(v : i32) { self.n = v; }
}
class OwnedBag {
    pub(file) items : Cell[];
    constructor() { self.items = [new Cell(10), new Cell(20)]; }
}
fn main() : i32 {
    let ob : OwnedBag = new OwnedBag();
    return ob.items[0].n + ob.items[1].n - 30;
}
",
        );
        assert!(program.functions.iter().any(|f| f.name == "main"));
    }
}
