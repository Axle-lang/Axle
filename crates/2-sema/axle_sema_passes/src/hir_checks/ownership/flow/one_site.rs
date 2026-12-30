//! What the arguments of **one** call, `new` or `super(..)` do to each other.
//!
//! Every argument is read before any of them is charged, so the read walk sees a
//! variable written twice alive both times. Only the site knows that both uses
//! happen in the same breath:
//!
//! | Written | The callee | Verdict |
//! |---|---|---|
//! | `pair(own a, own a)` | owns one object twice | E0501 |
//! | `swap(own a, a)` | may release `a`, then read it through the other parameter | E0501 |
//! | `swap(own a, a.part)`, the callee releases `a` | the same, one field in | E0501 |
//! | `put(own a, a.part)`, the callee keeps `a` | reads an object that is still there | accepted |
//! | `swap(own a, a.count)` | holds a number, copied before the call | accepted |
//!
//! Entry: the arguments in order, each given or lent. Exit: the state after the
//! gifts, and one E0501 per argument that cannot stand beside them.
//!
//! Which way it errs: a value that reaches the object through a call (`a.me()`) is
//! not followed. A missed diagnostic is the side that errs.

use axle_diagnostics::Span;

use axle_hir::expr::{Binding, HirExpr};

use super::diagnostics::check_readable;
use super::gifts::{Gift, NewOwner};
use super::state::{BindingKey, BindingState, State};
use super::tracker::Tracker;
use super::transfers::{apply_transfer, TransferSource};
use crate::error::SemanticError;

/// One site: the bindings it took so far, and the arguments it only lends.
pub(super) struct OneSite<'e> {
    at: Span,
    taken: Vec<Taken>,
    lent: Vec<&'e HirExpr>,
}

/// A binding this site gave away, and what its new owner does with the object.
struct Taken {
    binding: BindingKey,
    new_owner: NewOwner,
}

impl<'e> OneSite<'e> {
    pub(super) fn at(span: Span) -> Self {
        Self {
            at: span,
            taken: Vec::new(),
            lent: Vec::new(),
        }
    }

    /// Note an argument the callee only reads. A number is copied before the call.
    pub(super) fn lend(&mut self, argument: &'e HirExpr) {
        if !argument.ty.is_value_primitive() {
            self.lent.push(argument);
        }
    }

    /// Charge `source`, or report it when this site already took the same binding. A
    /// binding an *earlier* site consumed was reported at its read.
    pub(super) fn give(
        &mut self,
        t: &mut Tracker<'_>,
        source: TransferSource,
        gift: Gift,
        state: &mut State,
    ) {
        let TransferSource::Binding(binding) = source else {
            apply_transfer(t, source, gift, state);
            return;
        };
        if self.taken.iter().any(|taken| taken.binding == binding) {
            let name = t.name_of(binding);
            t.errors
                .push(SemanticError::use_after_consume(&name, gift.value));
            return;
        }
        apply_transfer(t, TransferSource::Binding(binding), gift, state);
        if self.ended_here(binding, state) {
            self.taken.push(Taken {
                binding,
                new_owner: gift.new_owner,
            });
        }
    }

    /// E0501 on each lent argument whose object this site gave away.
    pub(super) fn refuse_lending_what_it_gave(self, t: &mut Tracker<'_>, state: &State) {
        for argument in &self.lent {
            let value = argument.peel_object_casts();
            let Some(root) = value.root_binding().map(BindingKey::of_root) else {
                continue;
            };
            let is_the_object = Binding::named_by(value).is_some();
            if self.ended_here(root, state) && (is_the_object || !self.lives_on(root)) {
                check_readable(t, root, argument.span, state);
            }
        }
    }

    /// Whether `binding` ended at this very site.
    fn ended_here(&self, binding: BindingKey, state: &State) -> bool {
        matches!(state.get(binding), Some(BindingState::Consumed { at }) if at == self.at)
    }

    /// Whether the object `binding` gave may still be there while the callee runs. A name
    /// this site ended without taking it is another name of an object it released.
    fn lives_on(&self, binding: BindingKey) -> bool {
        self.taken
            .iter()
            .any(|taken| taken.binding == binding && taken.new_owner == NewOwner::MayKeep)
    }
}

/// Source-level tests: each refusal sits beside the accepted program one gesture away.
#[cfg(test)]
mod tests {
    use crate::error::ErrorCode;
    use crate::tests::{accepts, refusals};

    const DECLARATIONS: &str = "
class Part { pub n : i32; Part(n : i32) { self.n = n; } }
class Node {
    pub v : i32;
    pub part : Part;
    Node(v : i32) { self.v = v; self.part = new Part(v); }
    pub fn beat(own self, other : Node) : i32 { return other.v; }
    pub fn add(self, own other : Node) : i32 { return other.v + self.v; }
}
class Pair { pub kept : Node; pub n : i32; Pair(own kept : Node, read : Node) { self.kept = kept; self.n = read.v; } }
class Tagged { pub kept : Node; pub n : i32; Tagged(own kept : Node, part : Part) { self.kept = kept; self.n = part.n; } }
class Derived extends Pair { Derived() { let a = new Node(1); let b = new Node(2); super(own a, b); } }
fn swap(own taken : Node, read : Node) : i32 { drop taken; return read.v; }
fn swapped(read : Node, own taken : Node) : i32 { drop taken; return read.v; }
fn maybe(own taken : Node, read : Node | null) : i32 { drop taken; return read?.v ?? 0; }
fn parted(own taken : Node, part : Part) : i32 { drop taken; return part.n; }
fn counted(own taken : Node, n : i32) : i32 { drop taken; return n; }
fn first(own taken : Node[], read : Node) : i32 { drop taken; return read.v; }
";

    fn in_main(body: &str) -> String {
        format!(
            "{DECLARATIONS}fn main() : i32 {{ let a = new Node(1); let b = new Node(2); {body} }}\n"
        )
    }

    #[test]
    fn test_one_site_an_object_given_and_lent_at_once_is_refused() {
        let bodies = [
            "return swap(own a, a);",
            "return swapped(a, own a);",
            "return maybe(own a, a);",
            "let c = a; return swap(own a, c);",
            "let c = a; return swap(own c, a);",
            "return a.beat(a);",
            "return a.add(own a);",
            "let p = new Pair(own a, a); return p.n;",
            "return parted(own a, a.part);",
            "let c = a; return parted(own a, c.part);",
            "let all : Node[] = [a, b]; return first(own all, all[0]);",
        ];
        for body in bodies {
            assert_eq!(refusals(&in_main(body)), vec![ErrorCode::E0501], "{body}");
        }
    }

    #[test]
    fn test_one_site_what_the_gift_leaves_standing_is_accepted() {
        let bodies = [
            "return swap(own a, b);",
            "return counted(own a, a.v);",
            "return counted(own a, a.part.n);",
            "return parted(own a, b.part);",
            "return a.beat(b);",
            "let p = new Pair(own a, b); return p.n;",
            "let t = new Tagged(own a, a.part); return t.n;",
        ];
        for body in bodies {
            let source = in_main(body);
            assert!(accepts(&source), "{body}: {:?}", refusals(&source));
        }
    }
}
