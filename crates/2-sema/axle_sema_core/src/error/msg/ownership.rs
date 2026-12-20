//! Ownership / refcount diagnostics — E0281 and the
//! flow-sensitive E0501-E0506 family.
//!
//! E0280 (`own` parameter consumed multiple times) is not emitted: its
//! branch-blind counter-based semantics give false positives on
//! conditional consume, and the flow-sensitive E0501
//! (`use_after_consume`) supersedes it.

use crate::error::diag::def_error;
use crate::error::SemanticError;

impl SemanticError {
    def_error!(
        mut_param_never_mutated(name: &str) = E0281,
        "`mut` parameter `{name}` is never mutated",
        label = "declared `mut` here, but never written",
        hint = "Remove `mut` from `{name}`, or write to it in the body."
    );

    def_error!(
        receiver_readonly_write(in_method: &str) = E0283,
        "Cannot mutate through a read-only `self` receiver in `{in_method}`",
        label = "written through the read-only `self` here",
        hint = "Declare the method `mut self` to write the receiver's fields."
    );

    def_error!(
        receiver_readonly_call(in_method: &str, method: &str) = E0283,
        "Cannot call the mutating method `{method}` on a read-only `self` receiver in `{in_method}`",
        label = "mutating method called on `self` here",
        hint = "Declare the calling method `mut self` (a `self` receiver is read-only)."
    );

    def_error!(
        param_readonly_write(name: &str, in_function: &str) = E0283,
        "Cannot write through the read-only parameter `{name}` in `{in_function}`",
        label = "written here, through a read-only parameter",
        hint = "Declare it `mut {name}` to write through it; an ordinary parameter is a read-only borrow."
    );

    def_error!(
        param_readonly_call(name: &str, method: &str, in_function: &str) = E0283,
        "Cannot call the mutating method `{method}` on the read-only parameter `{name}` in `{in_function}`",
        label = "mutating method called here",
        hint = "Declare it `mut {name}`; an ordinary parameter is a read-only borrow."
    );

    def_error!(
        readonly_param_lent_to_mut(name: &str, in_function: &str) = E0283,
        "Cannot pass the read-only parameter `{name}` to a `mut` parameter in `{in_function}`",
        label = "passed here to a `mut` parameter",
        hint = "Declare it `mut {name}`: the callee writes the struct it is handed, and a \
                read-only `{name}` is a copy the caller of `{in_function}` never sees."
    );

    def_error!(
        mut_struct_param_in_constructor(name: &str, function: &str) = E0793,
        "`mut {name}` cannot write the caller's struct in the constructor `{function}`",
        label = "constructor takes a `mut` struct parameter",
        hint = "A constructor is handed a copy of each argument by the allocation site. \
                Take `{name}` by value and keep what the object needs in a field."
    );

    def_error!(
        mut_struct_param_in_async_fn(name: &str, function: &str) = E0793,
        "`mut {name}` cannot write the caller's struct in the `async fn` `{function}`",
        label = "`async fn` takes a `mut` struct parameter",
        hint = "An `async fn` owns its arguments in its own frame, which outlives the call \
                that started it. Take `{name}` by value and return the new struct."
    );

    def_error!(
        mut_struct_param_in_extern_fn(name: &str, function: &str) = E0793,
        "`mut {name}` cannot write the caller's struct in the `extern \"C\"` function `{function}`",
        label = "`extern \"C\"` function takes a `mut` struct parameter",
        hint = "The C convention passes a struct by value. Take a `ptr<T>` to write through, \
                or return the new struct."
    );

    def_error!(
        mut_struct_param_in_lambda(name: &str) = E0793,
        "`mut {name}` cannot write the caller's struct in a lambda",
        label = "lambda takes a `mut` struct parameter",
        hint = "A lambda is called through a function value, which hands every argument \
                over by value. Take `{name}` by value and return the new struct."
    );

    def_error!(
        mut_struct_param_spawned(function: &str, name: &str) = E0793,
        "`{function}` cannot be spawned: its `mut` parameter `{name}` writes the caller's struct",
        label = "spawned here",
        hint = "A spawned task runs on a copy of its arguments, which the launching frame \
                may not outlive. Give the task a function that takes `{name}` by value and \
                returns the new struct."
    );

    def_error!(
        use_after_consume(name: &str) = E0501,
        "Use of `{name}` after it was consumed by an `own` argument earlier on this path",
        label = "used here, after the call that took it",
        hint = "Move the read above the consuming call, or clone the value before passing it."
    );

    def_error!(
        use_after_store(name: &str) = E0501,
        "Use of `{name}` after it was stored into another object earlier on this path",
        label = "used here, after the store that took it",
        hint = "Read the value before the store, or read it back through the place that now holds it."
    );

    def_error!(
        element_view_released(name: &str) = E0501,
        "`{name}` names an element of the container, and an earlier call on this path may have released it",
        label = "read here, after a call that may have released the element",
        hint = "Read what you need from `{name}` before the call that modifies the container, \
                or keep a copy of it."
    );

    def_error!(
        payload_moved_out(name: &str) = E0501,
        "Use of `{name}` after a `match` took its payload out earlier on this path",
        label = "used here, after the `match` took the payload",
        hint = "Match the value once. A later `match`, or passing the value on, would read a \
                payload another owner already released."
    );

    def_error!(
        field_transferred_while_owned(place: &str) = E0502,
        "`{place}` is handed to a new owner here, and the object it was read out of still releases it at teardown",
        label = "handed to a new owner here",
        hint = "Two owners release one allocation. Move the whole object, or assign `{place}` a value of its own so only one owner releases the original."
    );

    def_error!(
        own_from_borrow(name: &str) = E0504,
        "Cannot transfer ownership of `{name}` to an `own` parameter, because the caller only borrowed it",
        label = "passed here to an `own` parameter",
        hint = "Receive the binding as `own` yourself, or clone before passing."
    );

    def_error!(
        own_self_through_shared(method: &str) = E0504,
        "Cannot call `{method}` on a `Shared<T>` handle — it takes `own self`, \
         and other handles may still hold the object",
        label = "`own self` method called on the handle here",
        hint = "A handle lends its object for the call (`self`, `mut self`); it cannot \
                give it away. Declare the method `self` or `mut self`, or call it on \
                an owned object."
    );

    def_error!(
        conditional_consume(name: &str) = E0505,
        "Use of `{name}` after a conditional consume: one branch consumed it, another did not",
        label = "read here, after the branch that consumed it",
        hint = "Either consume in both branches, or read before the branch."
    );

    def_error!(
        conditional_drop(name: &str) = E0506,
        "`{name}` is dropped on some paths only, and a path that leaves it alive releases nothing",
        label = "dropped here, on only some paths",
        hint = "A `drop` withdraws the automatic release of `{name}` on every path, so drop it on all of them, or leave the release to the scope end. \
                To release it conditionally, declare it `T | null` and assign `null`."
    );

    def_error!(
        use_after_drop(name: &str) = E0506,
        "Use of `{name}` after `drop`: the binding was released earlier on this path",
        label = "used here, after the `drop`",
        hint = "Move the read above the `drop` statement, or rebind the value before reading it."
    );

    def_error!(
        drop_of_borrowed_param(name: &str) = E0514,
        "Cannot drop `{name}`: the parameter is borrowed, so the caller still owns the buffer and releases it too",
        label = "dropped here, but the caller owns it",
        hint = "Declare it `own {name} : …` to take the transfer, or let the owner drop it."
    );

    def_error!(
        share_of_lent_param(name: &str) = E0521,
        "Cannot `share` `{name}`: the function only borrows it, so its owner releases it too",
        label = "handed to `share` here",
        hint = "`share` gives the object to a counted handle that releases it. Declare it \
                `own {name} : …` (`own self` for a receiver) so the function owns what it \
                shares, or share a fresh object with `share new …`."
    );

    def_error!(
        share_of_lent_storage(name: &str, owner: &str) = E0521,
        "Cannot `share` `{name}`: it names an object the function borrows through `{owner}`, so its owner releases it too",
        label = "handed to `share` here",
        hint = "Declare it `own {owner} : …` so the function owns what it shares, or share a \
                fresh object with `share new …`."
    );

    def_error!(
        share_of_a_part(name: &str, holder: &str) = E0521,
        "Cannot `share` `{name}`: it is held inside `{holder}`, which still releases it at teardown",
        label = "handed to `share` here",
        hint = "Only an object the function owns whole can become a `Shared<T>`. Hold the part \
                as a `Shared<T>` from the start (`share new …`), or share `{holder}` itself."
    );

    def_error!(
        share_of_a_field(place: &str) = E0521,
        "Cannot `share` `{place}`: the object it is read out of still releases it at teardown",
        label = "field read here, handed to `share`",
        hint = "A field belongs to its object. Declare the field `Shared<T>` and fill it with \
                `share new …`, or share the whole object when the function owns it."
    );

    def_error!(
        share_of_an_element() = E0521,
        "Cannot `share` an element: the array that holds it still releases it at teardown",
        label = "element read here, handed to `share`",
        hint = "An element belongs to its array. Store `Shared<T>` elements filled with \
                `share new …`, or share an object the function owns whole."
    );

    def_error!(
        unshare_of_a_param(name: &str) = E0521,
        "Cannot `unshare` `{name}`: a `Shared<T>` parameter holds its caller's reference, which the caller releases too",
        label = "handed to `unshare` here",
        hint = "`unshare` releases the reference it is given, whether or not it recovers the \
                object, and `own` does not change whose reference a handle parameter holds. \
                Return the handle and unshare it in the caller, or copy it into a local \
                (`let mine = {name};`), whose `unshare` answers null while the caller holds \
                `{name}`."
    );

    def_error!(
        unshare_of_a_field(place: &str) = E0521,
        "Cannot `unshare` `{place}`: the object it is read out of holds that reference and releases it at teardown",
        label = "field read here, handed to `unshare`",
        hint = "`unshare` releases the reference it is given. Copy the handle into a local \
                (`let s = {place};`), which holds a count of its own, and unshare the local."
    );

    def_error!(
        unshare_of_an_element() = E0521,
        "Cannot `unshare` an element: the array that holds it releases that reference at teardown",
        label = "element read here, handed to `unshare`",
        hint = "`unshare` releases the reference it is given. Copy the element into a local, \
                which holds a count of its own, and unshare the local."
    );

    def_error!(
        closeable_not_closed(name: &str) = E0511,
        "Resource `{name}` implements `Closeable`, but no `close()` call is visible on this path",
        label = "opened here, never closed on this path",
        hint = "Close `{name}` on every path that ends its life: declare it with `try ({name} : T = …) {{ … }}`, \
                or write `defer {name}.close();` right after the declaration. \
                Handing it on (`return {name}`, an `own` parameter) moves the duty to the receiver."
    );

    def_error!(
        move_out_of_receiver(field: &str) = E0765,
        "`{field}` is handed to a new owner here, but `self` still owns it",
        label = "moved out of `self` here",
        hint = "`self` releases `{field}` when it is destroyed, and so does the owner \
                it is handed to. Create the value where it is to live, give the new \
                owner a fresh one, or share it as a `Shared<T>`."
    );

    def_error!(
        owner_drop_skipped_by_field_move(field: &str) = E0788,
        "`{field}` is moved out of `self`, and its class's `drop()` would never run",
        label = "field moved out of `self` here",
        hint = "Returning a field from a method taking `own self` hands that storage \
                on without tearing the object down, so the user-written `drop()` is \
                skipped. Return a value created for the caller instead of the field, \
                give this owner a value of its own, or hold the field as a `Shared<T>`."
    );

    def_error!(
        struct_copy_unwritten(ty: &str) = E0794,
        "`{ty}` holds an array, an object or a `Shared<T>`, so this line must say what happens to it",
        label = "struct read here, without `copy` or `own`",
        hint = "Write `copy <value>` to duplicate it and keep the original readable, or \
                `own <value>` to hand it over and stop using the original."
    );

    def_error!(
        gesture_has_nothing_to_act_on(gesture: &str, found: &str) = E0795,
        "`{gesture}` has nothing to say about a `{found}`",
        label = "`{gesture}` written on this value",
        hint = "Remove `{gesture}`. A number, a `string` or an enum is copied by the \
                assignment itself, a `Shared<T>` is shared by the call itself (the callee \
                takes a reference of its own), and `copy` takes a struct. `own` takes a \
                struct, an object or an array; `mut` takes a value the callee can write."
    );

    def_error!(
        own_of_a_projection() = E0795,
        "`own` takes a variable or an `own` parameter, not a field or an element",
        label = "`own` written before this field or element",
        hint = "A field handed on would stay inside a value that still releases it. \
                Write `copy` to duplicate it, or hand over the whole value."
    );

    def_error!(
        call_mut_for_a_reading_parameter(parameter: &str) = E0795,
        "`mut` is written for the parameter `{parameter}`, which only reads its argument",
        label = "`mut` written on this argument",
        hint = "Remove `mut`: the function does not write the value. Declare the parameter \
                `mut` if it should."
    );

    def_error!(
        call_own_for_a_reading_parameter(gesture: &str, parameter: &str) = E0795,
        "`{gesture}` is written for the parameter `{parameter}`, which only reads its argument",
        label = "`{gesture}` written on this argument",
        hint = "Remove `{gesture}`: the function does not keep the value. Declare the \
                parameter `own` if it should, or write `drop` on the variable after the \
                call to end the value's life."
    );

    def_error!(
        call_grant_for_a_mut_parameter(gesture: &str, parameter: &str) = E0795,
        "`{gesture}` is written for the parameter `{parameter}`, which writes its argument and does not keep it",
        label = "`{gesture}` written on this argument",
        hint = "Write `mut` in front of the argument: the parameter is declared `mut`."
    );

    def_error!(
        call_grant_for_an_own_parameter(gesture: &str, parameter: &str) = E0795,
        "`{gesture}` is written for the parameter `{parameter}`, which takes its argument and does not write the caller's value",
        label = "`{gesture}` written on this argument",
        hint = "Write `own` in front of the argument: the parameter is declared `own`."
    );

    def_error!(
        call_grant_on_a_temporary(gesture: &str) = E0795,
        "`{gesture}` names a variable the caller still holds, and this is a temporary",
        label = "`{gesture}` written on this temporary",
        hint = "Remove `{gesture}`: a value built in the argument is the callee's already, \
                and nothing of the caller's is written or given up."
    );

    def_error!(
        call_grant_outside_an_argument(gesture: &str) = E0795,
        "`{gesture}` is written where no declared parameter claims it",
        label = "`{gesture}` written outside any argument",
        hint = "`{gesture}` goes in front of an argument of a call whose parameter is \
                declared `{gesture}`. Remove it here."
    );

    def_error!(
        call_grant_missing(gesture: &str, verb: &str, callee: &str, parameter: &str) = E0798,
        "`{callee}` {verb} its argument `{parameter}`: write `{gesture}` before it at the call site",
        label = "passed here without `{gesture}`",
        hint = "The parameter `{parameter}` is declared `{gesture}`, so the caller grants it \
                the same way: `{callee}({gesture} value)`."
    );

    def_error!(
        write_into_a_silent_copy(name: &str) = E0799,
        "`{name}` is a copy of the place it was read from, and this write changes the copy only",
        label = "written here, into the copy",
        hint = "Say which one you mean: `var {name} = copy …;` for a copy of your own, or write \
                the place itself (`items[i].x = …`) to change it."
    );

    def_error!(
        mut_parameter_has_nothing_to_write(parameter: &str, ty: &str) = E0797,
        "The parameter `{parameter}` is declared `mut`, and a `{ty}` has nothing a callee can write through",
        label = "`mut` declared on this parameter",
        hint = "`mut` says the callee writes the caller's struct, object or array. Remove \
                it: the callee reads the `{ty}`, and copies it into a `var` of its own name \
                to change it."
    );

    def_error!(
        value_has_no_copy(field: &str, held: &str) = E0796,
        "This struct cannot be copied: its field `{field}` is a `{held}`, which has no duplicate",
        label = "copy requested here",
        hint = "A class says how its objects are duplicated by declaring `clone()`. \
                Otherwise build the new value field by field, hand the original over \
                with `own`, or hold the field as a `Shared<T>` so both values can name it."
    );

    def_error!(
        owned_field_of_borrow_escapes(field: &str, via: &str) = E0513,
        "`{field}` is owned by a borrowed object, and it is {via} here",
        label = "field read here, escapes its owner",
        hint = "The object `{field}` belongs to releases it, and so would its new owner. \
                Take the parameter as `own` to move the field out, give this owner a \
                value of its own, or hold it as a `Shared<T>`."
    );

    def_error!(
        borrow_escapes_owner(name: &str, via: &str) = E0513,
        "Borrowed reference `{name}` may not escape its owner: it is {via} here, but a `borrowed` / `mut` reference is only valid for the duration of the call",
        label = "borrowed value leaves the call here",
        hint = "Take `{name}` as `own` (transfer ownership) or `Shared<T>` (co-ownership) \
                if it must outlive this function; a plain borrow cannot be returned or stored."
    );
}

/// Secondary-label text for the ownership family, kept out of the call site so
/// it has a single home (mirrors `error::msg::types::decl_label`).
pub mod copy_label {
    /// The label on the read a `var` silently copied, shown beside an E0799.
    pub const COPIED_WITHOUT_COPY: &str = "copied here, without `copy`";
}
