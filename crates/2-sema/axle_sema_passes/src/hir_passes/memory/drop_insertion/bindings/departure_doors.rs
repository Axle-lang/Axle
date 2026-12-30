//! The doors a local leaves its frame by, read once for the planner and the
//! marker of a drop flag.
//!
//! A value a name owns leaves through one of a closed set of operand slots: an
//! argument a callee keeps, an argument a constructor parks in the object, a
//! value stored into a field, a slot or through a pointer, an enum payload, a slot
//! of the literal of an array that releases it, the operand of `share`, or an
//! argument handed to a launched task. Each such slot is a **door**.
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
//! rather than disagreeing with the table. Whether the array a literal fills releases
//! its objects is settled before either reader runs, and reaches the table as the names
//! such arrays took ([`DepartureDoors::placed_in_slots`]).
//!
//! Entry: an expression of a body, untouched or rewritten by the walk. Exit:
//! its doors, one per slot naming a local, in slot order.

use std::collections::HashSet;

use axle_hir_core::ids::{HirNodeId, LocalId, TypeId};

use axle_hir::expr::{HirExpr, HirExprKind, HirSpawn};

use super::call_moves::{self, CallMoves};

/// Which operand slot of a node a value leaves through.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum DoorSlot {
    /// Argument `i` of a call whose callee keeps it.
    CallArg(usize),
    /// Argument `i` of an allocation whose constructor parks it in an object a
    /// teardown releases.
    CtorArg(usize),
    /// The value of a store into a field, an array slot, through a pointer or over
    /// the caller's value.
    StoredValue,
    /// The operand of `share`, which becomes counted storage there.
    SharedOperand,
    /// Payload `i` of an enum constructor.
    EnumPayload(usize),
    /// Slot `i` of an array literal, in an array that releases what it holds.
    ArraySlot(usize),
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

/// When a value passes its door, once the node runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) enum Passage {
    /// Each time: the operand is the name.
    Always,
    /// When its branch is taken: the operand is a choice, `c ? t : make()`.
    OnItsBranch,
}

/// One way a local leaves at one node.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(in super::super) struct Door {
    /// The operand slot it leaves through.
    pub(in super::super) slot: DoorSlot,
    /// The local that slot names.
    pub(in super::super) local: LocalId,
    /// Whether the slot names it on every path.
    pub(in super::super) passage: Passage,
}

impl Door {
    /// Whether the walk can mark this door.
    pub(in super::super) fn markable(self) -> Markable {
        match self.slot {
            DoorSlot::CallArg(_)
            | DoorSlot::CtorArg(_)
            | DoorSlot::StoredValue
            | DoorSlot::SharedOperand
            | DoorSlot::EnumPayload(_)
            | DoorSlot::ArraySlot(_) => Markable::InPlace,
            DoorSlot::LaunchedCallee | DoorSlot::LaunchArg(_) => Markable::Never,
        }
    }

    /// The read of the name in `node` this door is, readied for what replaces it: the
    /// whole operand, or the branch of it that ends in the name.
    ///
    /// What replaces it may be an effect, so a `??` on the way gives up running both
    /// its sides.
    pub(in super::super) fn operand_to_replace(self, node: &mut HirExpr) -> Option<&mut HirExpr> {
        let operand = self.slot.operand_mut(node)?;
        match self.passage {
            Passage::Always => Some(operand),
            Passage::OnItsBranch => {
                operand.withdraw_branchless_coalesce();
                operand.choice_operand_reading_mut(self.local)
            }
        }
    }
}

impl DoorSlot {
    /// The one door of a slot whose operand is `local`.
    fn door_of(self, local: LocalId) -> Door {
        Door {
            slot: self,
            local,
            passage: Passage::Always,
        }
    }

    /// The doors of the slot `operand` stands in: the local it names, or the one each
    /// branch of a choice ends in.
    ///
    /// A name is read through the casts that keep its value and never through a block.
    /// A block's tail is no name the walk can mark: the walk rewrites a value block
    /// before it reaches the statement holding it, and the tail it hoists is a
    /// temporary, so `self.items = { let buf = ..; buf }` would be a door the plan
    /// counts for `buf` and the walk never meets — and the flag, declared inside
    /// the block, is out of scope at the store. Such a departure is still a move
    /// (`bindings::moved_out` reads it through the block), which keeps the name's
    /// release withheld body-wide: a leak on the paths that skip it, never a
    /// second release.
    fn doors_in(self, operand: &HirExpr) -> Vec<Door> {
        let passage = match operand.peel_casts().is_branching_value() {
            true => Passage::OnItsBranch,
            false => Passage::Always,
        };
        operand
            .choice_operands()
            .into_iter()
            .filter_map(HirExpr::reads_local_under_casts)
            .map(|local| Door {
                slot: self,
                local,
                passage,
            })
            .collect()
    }

    /// The operand of `node` in this slot, `None` when `node` has no such operand.
    fn operand_mut(self, node: &mut HirExpr) -> Option<&mut HirExpr> {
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
            DoorSlot::ArraySlot(index) => {
                let HirExprKind::ArrayInit(values) = &mut node.kind else {
                    return None;
                };
                values.get_mut(index)
            }
            DoorSlot::LaunchedCallee | DoorSlot::LaunchArg(_) => None,
        }
    }
}

/// The one table of doors; see the module doc.
#[derive(Clone, Copy)]
pub(in super::super) struct DepartureDoors<'a> {
    /// Which arguments a call keeps past its return.
    pub(in super::super) calls: CallMoves<'a>,
    /// The classes whose teardown releases what their constructor parks: an
    /// argument parked in any other object gains no releaser.
    pub(in super::super) destructors: &'a HashSet<TypeId>,
    /// The names whose objects an array of the body releases from its slots
    /// (`elements::placed_names`); `None` where no array of it was judged, and a
    /// literal is then no door.
    pub(in super::super) placed_in_slots: Option<&'a HashSet<LocalId>>,
}

impl DepartureDoors<'_> {
    /// `true` when an array of the body releases the object `local` names.
    pub(in super::super) fn array_takes(&self, local: LocalId) -> bool {
        self.placed_in_slots
            .is_some_and(|names| names.contains(&local))
    }

    /// The doors at `node` itself, its operands' own doors excluded.
    ///
    /// A strong-refcounted operand of a constructor or an enum payload is
    /// co-owned, not moved: the slot raises a count and the name keeps its own.
    pub(in super::super) fn at(&self, node: &HirExpr) -> Vec<Door> {
        match &node.kind {
            HirExprKind::Call(call) => self.kept_argument_doors(node, &call.args),
            HirExprKind::HeapAlloc(_)
            | HirExprKind::StackAlloc(_)
            | HirExprKind::SharedAlloc(_)
            | HirExprKind::ArenaAlloc(_) => self.constructor_doors(node),
            HirExprKind::Assign(assign) => match assign.target.is_memory_place() {
                true => DoorSlot::StoredValue.doors_in(&assign.value),
                false => Vec::new(),
            },
            HirExprKind::ShareOwned(inner) => Self::shared_operand_door(inner),
            HirExprKind::EnumCtor { payload, .. } => Self::payload_doors(payload),
            HirExprKind::ArrayInit(values) => self.slot_doors(values),
            HirExprKind::Spawn(spawn) => Self::launch_doors(spawn),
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
            | HirExprKind::Await(_)
            | HirExprKind::HandleIsDone(_)
            | HirExprKind::HandleIsAlive(_)
            | HirExprKind::AwaitTimeout(_)
            | HirExprKind::CoroCreate(_)
            | HirExprKind::JoinCreate(_)
            | HirExprKind::FnValue(_)
            | HirExprKind::Closure(_)
            | HirExprKind::EnvCapture(_)
            | HirExprKind::Prefetch(_)
            | HirExprKind::Error => Vec::new(),
        }
    }

    /// The arguments `call` keeps past its return.
    fn kept_argument_doors(&self, call: &HirExpr, args: &[HirExpr]) -> Vec<Door> {
        args.iter()
            .enumerate()
            .filter(|(index, _)| self.calls.keeps_argument(call, *index))
            .flat_map(|(index, arg)| DoorSlot::CallArg(index).doors_in(arg))
            .collect()
    }

    /// The operand a `share` takes over.
    ///
    /// Read as `ReleasedElsewhere::consumed_by_transition` reads it, through every wrapper:
    /// the withholding a flag lifts and the door that sets the flag must name the same
    /// local.
    fn shared_operand_door(operand: &HirExpr) -> Vec<Door> {
        let taken = operand.peel_to_local();
        taken
            .map(|local| DoorSlot::SharedOperand.door_of(local))
            .into_iter()
            .collect()
    }

    /// The payload values an enum takes over. A counted one is co-owned.
    fn payload_doors(payload: &[HirExpr]) -> Vec<Door> {
        payload
            .iter()
            .enumerate()
            .filter(|(_, value)| !value.ty.is_strong_refcounted())
            .flat_map(|(index, value)| DoorSlot::EnumPayload(index).doors_in(value))
            .collect()
    }

    /// The values of an array literal whose slots release them.
    fn slot_doors(&self, values: &[HirExpr]) -> Vec<Door> {
        values
            .iter()
            .enumerate()
            .flat_map(|(index, value)| DoorSlot::ArraySlot(index).doors_in(value))
            .filter(|door| self.array_takes(door.local))
            .collect()
    }

    /// The closure a launch runs, and the arguments the launching frame gives up.
    fn launch_doors(spawn: &HirSpawn) -> Vec<Door> {
        let callee = spawn.call.reads_local();
        let callee = callee.map(|local| DoorSlot::LaunchedCallee.door_of(local));
        let given_up = spawn
            .launch_args()
            .iter()
            .enumerate()
            .filter(|(index, _)| spawn.arg_handover(*index).frame_gives_up())
            .filter_map(|(index, arg)| {
                let local = arg.reads_local()?;
                Some(DoorSlot::LaunchArg(index).door_of(local))
            });
        callee.into_iter().chain(given_up).collect()
    }

    /// The arguments an allocation's constructor parks in an object whose
    /// class a teardown releases, each a local the object takes over.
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
            .flat_map(|(index, arg)| DoorSlot::CtorArg(index).doors_in(arg.value))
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

    /// The doors at `node` a value passes whenever `node` runs.
    fn always_passed_at(&self, node: &HirExpr) -> impl Iterator<Item = Door> {
        let doors = self.at(node).into_iter();
        doors.filter(|door| door.passage == Passage::Always)
    }

    /// The doors `expr` passes whenever it runs, every one of them, for the
    /// planner that counts a departure there as unconditional at its depth.
    pub(in super::super) fn on_spine(&self, expr: &HirExpr) -> Vec<Door> {
        let mut doors = Vec::new();
        call_moves::for_each_spine_node(expr, &mut |node| {
            doors.extend(self.always_passed_at(node));
        });
        doors
    }

    /// The doors on the spine of `expr` the mark ahead of its statement
    /// covers ([`Self::spine_nodes`]).
    pub(in super::super) fn covered_on_spine(&self, expr: &HirExpr) -> Vec<Door> {
        let mut doors = Vec::new();
        call_moves::for_each_spine_node(expr, &mut |node| {
            if node.id.names_one_node() {
                doors.extend(self.always_passed_at(node));
            }
        });
        doors
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_hir_core::ids::{HirNodeId, ParamId, TypeId};
    use axle_hir_core::positions::FieldIndex;

    use axle_hir::expr::{HirAssignExpr, HirLValue};
    use axle_hir::program::HirProgram;
    use axle_hir::stmt::HirBlock;

    use super::*;
    use crate::hir_passes::memory::drop_insertion::test_support::{
        local_operand, with_program_tables,
    };
    use crate::tests;

    const STORED: LocalId = LocalId::new(3);
    const OTHER: LocalId = LocalId::new(4);

    fn sp() -> Span {
        Span::new(0, 1)
    }

    /// `<target> = <value>`, the node a store door sits at.
    fn store(target: HirLValue, value: HirExpr) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(2),
            sp(),
            value.ty.clone(),
            HirExprKind::Assign(HirAssignExpr {
                target,
                value: Box::new(value),
            }),
        )
    }

    /// `self.f = <value>`.
    fn field_store(value: HirExpr) -> HirExpr {
        let receiver = HirExpr::new(
            HirNodeId::new(1),
            sp(),
            value.ty.clone(),
            HirExprKind::SelfExpr,
        );
        let field = HirLValue::Field {
            receiver: Box::new(receiver),
            index: FieldIndex::new(0),
            origin: TypeId::new(1),
            bytes: Default::default(),
        };
        store(field, value)
    }

    fn doors_at(node: &HirExpr) -> Vec<Door> {
        with_program_tables(&HirProgram::new(), |tables| {
            tables.departure_doors(None).at(node)
        })
    }

    /// A name stored into a field, or over the value a `mut` parameter is, leaves
    /// through the store; one stored into another name of the frame stays.
    #[test]
    fn test_departure_doors_a_name_stored_past_the_frame_is_a_door() {
        let door = Door {
            slot: DoorSlot::StoredValue,
            local: STORED,
            passage: Passage::Always,
        };
        let stored = || local_operand(STORED);
        let into_caller = store(HirLValue::Param(ParamId::new(0)), stored());
        let into_local = store(HirLValue::Local(OTHER), stored());

        assert_eq!(doors_at(&field_store(stored())), [door]);
        assert_eq!(doors_at(&into_caller), [door]);
        assert_eq!(doors_at(&into_local), []);
    }

    /// A slot of a literal takes a name when the array it fills releases it.
    #[test]
    fn test_departure_doors_a_slot_is_a_door_for_the_names_an_array_took() {
        let values = vec![local_operand(OTHER), local_operand(STORED)];
        let ty = values[0].ty.clone();
        let literal = HirExpr::new(HirNodeId::new(5), sp(), ty, HirExprKind::ArrayInit(values));
        let taken = HashSet::from([STORED]);

        with_program_tables(&HirProgram::new(), |tables| {
            assert_eq!(tables.departure_doors(None).at(&literal), []);
            let door = Door {
                slot: DoorSlot::ArraySlot(1),
                local: STORED,
                passage: Passage::Always,
            };
            assert_eq!(tables.departure_doors(Some(&taken)).at(&literal), [door]);
        });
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
    Cell(v : i32) { self.n = v; }
}
class OwnedBag {
    pub(file) items : Cell[];
    OwnedBag() { self.items = [new Cell(10), new Cell(20)]; }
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
