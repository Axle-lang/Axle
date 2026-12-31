//! The pre-check table — canonicalisation, inlining, the escape verdict and
//! the `string` hand-overs, all of it upstream of the blocking checks.
//!
//! Every row here declares [`PassTier::Lower`], and for most of them the tier
//! is a statement about **position** before it is one about worth: this half
//! runs ahead of the verifiers, and `check_order`'s first tier rule refuses an
//! optional row there, because a diagnostic that depends on the optimisation
//! level is a diagnostic nobody can read.
//!
//! That makes the row tier and `Transform::tier` diverge on purpose for the
//! four canonicalisers (`const_fold`, `peephole`, `abs_idiom`, `array_idioms`):
//! their toggles are `Optimise`, so the `-O0` floor skips them. What lets them
//! sit upstream of a verifier anyway is that skipping them moves no
//! diagnostic, a claim `axle_sema/tests/transform_independence.rs` holds. Only
//! `const_fold` and `array_idioms` rewrite the allocation shape `alloc_routing`
//! and the drop passes read, so they declare
//! [`SemaFact::DropPlan`](crate::pass::facts::SemaFact::DropPlan); the other
//! two carry no fact past themselves. The remaining rows (`param_passing`,
//! `for_of_range_end`, `retention`, `result_alias`, `factory_inline`,
//! `ctor_inline`, `escape_analyse`, `escape_promote`) are `Lower` in both senses
//! and stay on at the floor.
//!
//! The row that opens the table gives each owning tuple the struct it is laid out
//! as. The three after it settle what each launch runs and what a coroutine only
//! borrows. The first three rewrite the program for the code that is emitted and
//! leave the editor's source shapes alone.
//!
//! The seven rows after those settle what the lowered program is made of: the
//! constructor each site runs, the exits a returned choice leaves by, the
//! destructors nobody wrote, the body a bound trait call reaches, what each
//! function keeps of its arguments, which classes are shared, and the symbol each
//! function links under.
//!
//! The five rows that close the table settle who owns each `string` buffer
//! before the cleanup rows of the blocking table read the bodies. No toggle
//! reaches either group: they run on every path, the editor's included.

use super::*;

/// Publishes the proof `drop_insertion` reads. Hooked on the row so a gated-out
/// run cannot leave the fact claimed.
fn publish_escape_proof(program: &mut HirProgram) {
    program.record_escape_analysis_ran();
}

/// The crate-qualified link symbols of a workspace build.
///
/// A stamp, so it reports no change: it has nothing to invalidate.
fn stamp_crate_symbols(program: &mut HirProgram, inputs: &mut XformInputs) -> Changed {
    if let Some(crates) = &inputs.crate_symbols {
        crates.stamp(program);
    }
    Changed::No
}

/// Phase A + Phase B (allocation) — runs **before** the blocking checks.
///
/// # Errors
/// [`KernelError`] when the authored table violates its own `requires`
/// column — a table-authoring bug, unreachable while the pinned-order
/// tests hold.
pub(super) fn pre_check_schedule(
) -> Result<Pipeline<HirProgram, XformInputs, TransformsToggle, FactSet>, KernelError> {
    table(vec![
        // An owning tuple becomes the struct it is laid out as. Ahead of every
        // other row, so none of them has a tuple's parts to reason about. The
        // editor keeps the tuple the author wrote.
        Row {
            label: "owning_tuples",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, i| i.destination.emits_code(),
            body: RowBody::Rewrite(owning_tuples::run),
        }
        .into_entry(),
        // A `spawn` of a parking native becomes the call of its suspend form.
        // Ahead of the clones, which look at what a launch runs.
        Row {
            label: "native_launch",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, i| i.destination.emits_code(),
            body: RowBody::Rewrite(native_launch::run),
        }
        .into_entry(),
        // A machine clone for each spawned plain function whose frame can be a
        // machine. Ahead of every other row and of the checks, so each reads
        // the clone as the machine it is and judges it by the same rules.
        Row {
            label: "machine_clone",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["native_launch"],
            gate: |_, i| i.destination.emits_code(),
            body: RowBody::Rewrite(machine_clone::run),
        }
        .into_entry(),
        // Who releases what each coroutine borrows. After the clones, whose
        // calls are creations too; ahead of the escape stamp, its first reader.
        Row {
            label: "lent_arguments",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["machine_clone"],
            gate: |_, _| true,
            body: RowBody::Stamp(lent_arguments::run),
        }
        .into_entry(),
        // The constructor each compiler-built allocation site runs. Ahead of
        // every row that reads an allocation, so each finds it on the node.
        Row {
            label: "site_constructor",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Stamp(site_constructor::run),
        }
        .into_entry(),
        // One `return` per arm of a returned choice, so each path is an exit of
        // its own. Ahead of every row that reads a function's return paths,
        // `synth_destructors` being the first. `Lower`: an exit that hands out one
        // of two objects releases neither.
        Row {
            label: "returned_choice",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Rewrite(returned_choice::run),
        }
        .into_entry(),
        // A destructor for every class that owns fields and wrote none. The
        // name tables are frozen, so an appended function takes a fresh id and
        // moves none; ahead of escape promotion and of the cleanup rows of the
        // blocking table, which read the destructor registry.
        Row {
            label: "synth_destructors",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Rewrite(synth_destructors::run),
        }
        .into_entry(),
        // A trait call instantiation left on a receiver with one body to run
        // is retargeted to that body: a value has no header to dispatch
        // through. Ahead of the safety walkers, which then read a direct call.
        Row {
            label: "bound_dispatch",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Rewrite(bound_dispatch::run),
        }
        .into_entry(),
        // What each function keeps of its arguments, stated once for the passes that ask.
        // After `bound_dispatch`, since a direct call names the one body whose answer
        // counts, and after `synth_destructors`, so that the functions it appends are read
        // with the rest. `Lower`: the ownership checks and the releases rest on the answer.
        Row {
            label: "param_keeps",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["site_constructor", "synth_destructors", "bound_dispatch"],
            gate: |_, _| true,
            body: RowBody::Stamp(param_keeps::run),
        }
        .into_entry(),
        // Which classes may have an instance held by several owning places.
        // After `bound_dispatch`, since a direct call is what proves a
        // hand-over.
        Row {
            label: object_sharing::PASS_NAME,
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["bound_dispatch"],
            gate: |_, _| true,
            body: RowBody::Stamp(object_sharing::run),
        }
        .into_entry(),
        // A workspace build only. After `synth_destructors`: this stamp
        // reaches only the functions present when it runs.
        Row {
            label: "crate_symbols",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["synth_destructors"],
            gate: |_, inputs| inputs.crate_symbols.is_some(),
            body: RowBody::WithInputs(stamp_crate_symbols),
        }
        .into_entry(),
        // How each parameter crosses the call boundary, and the place each
        // by-address argument is lent. Ahead of every transform below, so each
        // reads the call in the shape codegen emits, and after `bound_dispatch`,
        // which settles the body a trait call reaches.
        Row {
            label: "param_passing",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["bound_dispatch"],
            gate: |t, _| t.param_passing,
            body: RowBody::Rewrite(param_passing::run),
        }
        .into_entry(),
        // The end of each range `for-of` bound once where a second evaluation
        // could answer differently. Not in the HIR builder: the rule reads which
        // bindings the whole function hands the address of, a fact a body still
        // being lowered does not have. After `param_passing`, whose lent
        // `&place` arguments are part of that fact; ahead of every other row and
        // every check, so each reads the loop as the program runs it, and ahead
        // of every elision analysis, which judge afresh the accesses whose
        // lowering proof it withdraws with the end. `Lower`: left out, an end
        // the body rewrites through a pointer is read again and the trip count
        // changes. It moves no owned value, so it destroys nothing.
        Row {
            label: "for_of_range_end",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["param_passing"],
            gate: |_, _| true,
            body: RowBody::Rewrite(for_of_range_end::run),
        }
        .into_entry(),
        // Declares the drop plan on a narrow verdict: `fold_program` answers
        // `Yes` only when a fold made an allocation's count or fill constant —
        // the one rewrite here `alloc_routing` reads.
        Row {
            label: "const_fold",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.const_fold,
            body: RowBody::WithInputs(|p, i| {
                const_fold::fold_program(p, i.lets, AllocationOperands::Fold)
            }),
        }
        .into_entry(),
        // `peephole`, `abs_idiom` and `array_idioms` are sibling
        // canonicalisation passes sharing the `peephole` toggle.
        Row {
            label: "peephole",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(peephole::run),
        }
        .into_entry(),
        Row {
            label: "abs_idiom",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(abs_idiom::run),
        }
        .into_entry(),
        Row {
            label: "array_idioms",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.peephole,
            body: RowBody::Rewrite(array_idioms::run),
        }
        .into_entry(),
        // What each constructor does with its receiver, stamped before the two
        // inliners below splice bodies into constructors: the escape stamp and
        // the allocation lowering read this one verdict, so it is taken over the
        // bodies as written rather than over whichever rewrite each reader ran
        // after. `Lower`: the raising-constructor release frees a block only on
        // this verdict. Stamps a function fact and moves no binding, so it
        // destroys nothing.
        Row {
            label: "retention",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::WithInputs(|p, i| retention::run(p, &mut i.faults)),
        }
        .into_entry(),
        // Which argument each function's result names, taken over the bodies as
        // written like `retention`. `Lower`: the escape stamp and `drop_insertion`
        // follow a call result back to its argument on this verdict.
        Row {
            label: "result_alias",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["retention"],
            gate: |_, _| true,
            body: RowBody::Rewrite(result_alias::run),
        }
        .into_entry(),
        // Factory inlining, then ctor inlining, then `escape_promote`: splicing
        // `let a = make(i)` into `let a = new Node(i)` produces the site
        // `ctor_inline` opens in turn, and what both leave behind is the
        // intra-function allocation the escape pass promotes. Each is a
        // position, so none declares a `requires`: spelling a position as a
        // dependency is what the tier rules reject.
        Row {
            label: "factory_inline",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.factory_inline,
            body: RowBody::Rewrite(factory_inline::run),
        }
        .into_entry(),
        // Its spliced `p.field = new Child(...)` stores are what stack / arena
        // promotion must see. The trivial-call inliner stays post-check, so its
        // substituted bodies do not bypass the ownership and flow checks.
        Row {
            label: "ctor_inline",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &[],
            gate: |t, _| t.ctor_inline,
            body: RowBody::Rewrite(ctor_inline::run),
        }
        .into_entry(),
        // Which functions hand their caller a fresh `string` buffer. Read off
        // the bodies as written, whose return paths no later row reshapes;
        // ahead of the escape stamp, which gives a launch the objects its
        // `string` result cannot name, of `string_acquire`, which consults the
        // verdict, and of `materialize_temps`, which hoists the calls it names.
        Row {
            label: "returns_owned_string",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Stamp(returns_owned_string::compute),
        }
        .into_entry(),
        // The object an argument of a launch is read out of gets a name. After the
        // callees' results are stamped, which say what a call only views, and
        // after `ctor_inline`; ahead of the escape stamp, which decides from names.
        Row {
            label: "launched_parts",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &["ctor_inline", "result_alias"],
            gate: |t, _| t.escape_analyse,
            body: RowBody::Rewrite(launched_parts::run),
        }
        .into_entry(),
        // The escape work is two rows because it is two things: the stamp is the
        // fact `drop_insertion` reads and runs at every level; the promotion
        // acts on it and does not. The edge belongs to the stamp, since a verdict
        // taken before `ctor_inline` splices its stores is about another program.
        XformEntry {
            on_ran: publish_escape_proof,
            ..Row {
                label: "escape_analyse",
                tier: PassTier::Lower,
                destroys: drops_plan(),
                requires: &["ctor_inline", "returns_owned_string", "launched_parts"],
                gate: |t, _| t.escape_analyse,
                body: RowBody::Rewrite(escape::stamp_escapes),
            }
            .into_entry()
        },
        Row {
            label: "escape_promote",
            tier: PassTier::Lower,
            destroys: drops_plan(),
            requires: &["escape_analyse"],
            gate: |t, _| t.escape_promote,
            body: RowBody::Rewrite(escape::promote_stack_allocations),
        }
        .into_entry(),
        // One probe where a container's lookup and insert share a key. `Lower`
        // by position: ahead of `string_acquire`, so the insert that row sees
        // already sits in the miss arm and the key copy lands on that path
        // alone. It names role methods nothing called before, which is why the
        // driver drops the unjudged bodies only once this table has run.
        Row {
            label: upsert_idiom::PASS_NAME,
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &[],
            gate: |_, _| true,
            body: RowBody::Rewrite(upsert_idiom::run),
        }
        .into_entry(),
        // Hand-over or copy, decided where a holder takes a `string`. Ahead of
        // `materialize_temps`: once hoisted, a fresh producer and a surviving
        // name are both a `Local`, and the decision rests on telling them
        // apart.
        Row {
            label: "string_acquire",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["returns_owned_string", upsert_idiom::PASS_NAME],
            gate: |_, _| true,
            body: RowBody::Rewrite(string_acquire::run),
        }
        .into_entry(),
        // The same question asked again: `string_acquire` wrapped a returning
        // view in a copy, and this reading is what tells a caller the copy is
        // its to free. The first reading is the one that row consulted.
        Row {
            label: "returns_owned_string_after_acquire",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["string_acquire"],
            gate: |_, _| true,
            body: RowBody::Stamp(returns_owned_string::compute),
        }
        .into_entry(),
        // What a function keeps of its texts, asked again: a constructor that stored a text
        // stores a copy after `string_acquire`, and the text is its caller's to release.
        Row {
            label: "param_keeps_after_acquire",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["param_keeps", "string_acquire"],
            gate: |_, _| true,
            body: RowBody::Stamp(param_keeps::run_on_texts),
        }
        .into_entry(),
        // Names each nested owned-string temporary, so the cleanup rows of the
        // next table have a binding to free.
        Row {
            label: "materialize_temps",
            tier: PassTier::Lower,
            destroys: FactSet::NONE,
            requires: &["returns_owned_string_after_acquire"],
            gate: |_, _| true,
            body: RowBody::Rewrite(materialize_temps::run),
        }
        .into_entry(),
    ])
}
