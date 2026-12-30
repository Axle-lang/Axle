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
        "`{name}` is declared `mut` but is never changed",
        label = "declared `mut` here, but never written",
        hint = "Remove `mut` from `{name}`, or write to it in the body."
    );

    def_error!(
        receiver_readonly_write(in_method: &str) = E0283,
        "`{in_method}` changes the object, but takes a read-only `self`",
        label = "written through the read-only `self` here",
        hint = "Write `mut self` in the declaration of `{in_method}`: with `self`, a \
                method only reads the object."
    );

    def_error!(
        receiver_readonly_call(in_method: &str, method: &str) = E0283,
        "`{in_method}` calls `{method}`, which changes the object, but takes a read-only \
         `self`",
        label = "mutating method called on `self` here",
        hint = "Write `mut self` in the declaration of `{in_method}`: with `self`, a \
                method only reads the object."
    );

    def_error!(
        param_readonly_write(name: &str, in_function: &str) = E0283,
        "Cannot write through the read-only parameter `{name}` in `{in_function}`",
        label = "written here, through a read-only parameter",
        hint = "Declare the parameter `mut {name}`: without `mut`, a function only reads \
                what it receives."
    );

    def_error!(
        param_readonly_call(name: &str, method: &str, in_function: &str) = E0283,
        "Cannot call the mutating method `{method}` on the read-only parameter `{name}` \
         in `{in_function}`",
        label = "mutating method called here",
        hint = "Declare the parameter `mut {name}`: without `mut`, a function only reads \
                what it receives."
    );

    def_error!(
        readonly_param_lent_to_mut(name: &str, in_function: &str) = E0283,
        "Cannot pass the read-only parameter `{name}` to a `mut` parameter in `{in_function}`",
        label = "passed here to a `mut` parameter",
        hint = "Declare the parameter `mut {name}`. Without `mut` it is a copy, so the \
                caller of `{in_function}` would never see the change."
    );

    def_error!(
        mut_value_param_in_constructor(name: &str, function: &str) = E0793,
        "A constructor cannot take `{name}` of `{function}` as `mut`: it receives a copy",
        label = "`mut` parameter of a constructor",
        hint = "Take `{name}` without `mut`, and keep what the object needs in a field: \
                `new` gives the constructor a copy of each struct and tuple, so the \
                caller would see no change."
    );

    def_error!(
        mut_value_param_in_extern_fn(name: &str, function: &str) = E0793,
        "An `extern \"C\"` function cannot take `{name}` of `{function}` as `mut`: it \
         receives a copy",
        label = "`mut` parameter of an `extern \"C\"` function",
        hint = "Take a `ptr<T>` to write through, or return the new value: C receives a \
                struct as a copy."
    );

    def_error!(
        mut_value_param_in_lambda(name: &str) = E0793,
        "A lambda cannot take `{name}` as `mut`: it receives a copy",
        label = "`mut` parameter of a lambda",
        hint = "Take `{name}` without `mut` and return the new value: a lambda always \
                receives its arguments as copies."
    );

    def_error!(
        mut_value_param_spawned(function: &str, name: &str) = E0793,
        "`{function}` cannot be spawned, because its `mut` parameter `{name}` changes the \
         caller's value",
        label = "spawned here",
        hint = "Use a function that takes `{name}` without `mut` and returns the new \
                value: a task works on a copy of its arguments, because it may run longer \
                than the function that launched it."
    );

    def_error!(
        use_after_consume(name: &str) = E0501,
        "`{name}` is used after it was given away to an `own` parameter",
        label = "used here, after it was given away",
        hint = "Use `{name}` before that call, or make a copy first and give the copy away."
    );

    def_error!(
        use_after_gift_of(name: &str, given: &str) = E0501,
        "`{name}` is used after the object it names was given away through `{given}`",
        label = "used here, after the object was given away through `{given}`",
        hint = "Use `{name}` before the object is given away, or give away a copy."
    );

    def_error!(
        use_after_store(name: &str) = E0501,
        "`{name}` is used after it was stored in another object, which owns it now",
        label = "used here, after the store that took it",
        hint = "Use `{name}` before it is stored, or read it from the object that holds it."
    );

    def_error!(
        element_view_released(name: &str) = E0501,
        "`{name}` is an element of a collection, and a call above may have removed it",
        label = "read here, after that call",
        hint = "Read what you need from `{name}` before that call, or keep a copy."
    );

    def_error!(
        payload_moved_out(name: &str) = E0501,
        "`{name}` is used after a `match` took its content",
        label = "used here, after the `match` took the payload",
        hint = "Match the value once, and do everything that needs its content in that \
                `match`: its new owner may have released it since."
    );

    def_error!(
        field_transferred_while_owned(place: &str) = E0502,
        "`{place}` is given to a new owner, but the object it belongs to still owns it",
        label = "given away here",
        hint = "Give the whole object away, or put a new value in `{place}` right after. \
                Otherwise two owners would release the same value."
    );

    def_error!(
        own_from_borrow(name: &str) = E0504,
        "`{name}` cannot be given away: this function only borrows it",
        label = "given to an `own` parameter here",
        hint = "Declare the parameter `own {name}`, so that this function owns it, or \
                give a copy away."
    );

    def_error!(
        own_self_through_shared(method: &str) = E0504,
        "`{method}` takes the object away (`own self`), and a `Shared<T>` may have other \
         owners",
        label = "`own self` method called on the handle here",
        hint = "A `Shared<T>` only lends its object for the call. Declare the method with \
                `self` or `mut self`, or call it on an object that has one owner."
    );

    def_error!(
        conditional_consume(name: &str) = E0505,
        "`{name}` is used here, but one branch above gave it away",
        label = "used here, after the branch that gave it away",
        hint = "Use `{name}` before the branch, or give it away in every branch and not \
                use it after."
    );

    def_error!(
        conditional_drop(name: &str) = E0506,
        "`{name}` is dropped in some branches only, so the other ones would never release it",
        label = "dropped here, on only some paths",
        hint = "Drop it in every branch, or remove the `drop`: it is released by itself \
                at the end of its scope. To release it early in one branch, declare it `T \
                | null` and write `{name} = null;`."
    );

    def_error!(
        use_after_drop(name: &str) = E0506,
        "`{name}` is used after it was dropped",
        label = "used here, after the `drop`",
        hint = "Use it before the `drop`, or give it a new value first."
    );

    def_error!(
        drop_of_borrowed_param(name: &str) = E0514,
        "`{name}` cannot be dropped: this function only borrows it, and the caller releases it",
        label = "dropped here, but the caller owns it",
        hint = "Remove the `drop`, or declare the parameter `own {name}` so that the \
                function owns it."
    );

    def_error!(
        share_of_lent_param(name: &str) = E0521,
        "`{name}` cannot be shared: this function only borrows it",
        label = "handed to `share` here",
        hint = "`share` needs an object this function owns, or its owner would release it \
                too. Declare the parameter `own {name}` (`own self` for a method), or \
                share a new object with `share new …`."
    );

    def_error!(
        share_of_lent_storage(name: &str, owner: &str) = E0521,
        "`{name}` cannot be shared: it belongs to `{owner}`, which this function only borrows",
        label = "handed to `share` here",
        hint = "`share` needs an object this function owns, or its owner would release it \
                too. Declare the parameter `own {owner}`, or share a new object with \
                `share new …`."
    );

    def_error!(
        share_of_a_part(name: &str, holder: &str) = E0521,
        "`{name}` cannot be shared: it belongs to `{holder}`",
        label = "handed to `share` here",
        hint = "`{holder}` would still release it. Share `{holder}` itself, or declare \
                the part `Shared<T>` and fill it with `share new …`."
    );

    def_error!(
        share_of_a_field(place: &str) = E0521,
        "`{place}` cannot be shared: it belongs to the object that holds it",
        label = "field given to `share`",
        hint = "That object would still release it. Declare the field `Shared<T>` and \
                fill it with `share new …`, or share the whole object if this function \
                owns it."
    );

    def_error!(
        share_of_an_element() = E0521,
        "An element of an array cannot be shared: it belongs to the array",
        label = "element given to `share`",
        hint = "The array would still release it. Declare the array `Shared<T>[]` and \
                fill it with `share new …`, or share an object this function owns whole."
    );

    def_error!(
        unshare_of_a_param(name: &str) = E0521,
        "`{name}` cannot be unshared: the handle belongs to the caller",
        label = "handed to `unshare` here",
        hint = "`unshare` gives up the handle it receives, and the caller gives up the \
                same one. Return the handle and unshare it in the caller, or make one of \
                your own: `let mine = {name};`. Its `unshare` gives `null` while the \
                caller still holds `{name}`."
    );

    def_error!(
        unshare_of_a_field(place: &str) = E0521,
        "`{place}` cannot be unshared: the handle belongs to the object that holds it",
        label = "field given to `unshare`",
        hint = "`unshare` gives up the handle it receives, and that object would give it \
                up again. Make a handle of your own first, `let s = {place};`, and unshare \
                `s`."
    );

    def_error!(
        unshare_of_an_element() = E0521,
        "An element of an array cannot be unshared: the handle belongs to the array",
        label = "element given to `unshare`",
        hint = "`unshare` gives up the handle it receives, and the array would give it up \
                again. Make a handle of your own first, `let s = items[i];`, and unshare \
                `s`."
    );

    def_error!(
        closeable_not_closed(name: &str) = E0511,
        "`{name}` is opened here and never closed on some path",
        label = "opened here",
        hint = "Write `defer {name}.close();` right after this line, or declare it with \
                `try ({name} : T = …) {{ … }}`: both close it on every path. Returning it, \
                or giving it to an `own` parameter, leaves the closing to the receiver."
    );

    def_error!(
        move_out_of_receiver(field: &str) = E0765,
        "`{field}` is given to a new owner, but `self` still owns it",
        label = "given away here",
        hint = "Two owners would release the same value. Create it where it will live, \
                give the new owner a copy or a new object, or declare the field \
                `Shared<T>`."
    );

    def_error!(
        owner_drop_skipped_by_field_move(field: &str) = E0788,
        "Taking `{field}` out of `self` would skip the `drop()` of its class",
        label = "field taken out here",
        hint = "The object would be taken apart instead of dropped, so the `drop()` you \
                wrote would not run. Return a copy or a new object, or declare the field \
                `Shared<T>`."
    );

    def_error!(
        struct_copy_unwritten(ty: &str) = E0794,
        "`{ty}` holds an array, an object or a `Shared<T>`, so this line must say whether \
         to copy it or give it away",
        label = "struct read here, without `copy` or `own`",
        hint = "Write `copy value` to have two of them, or `own value` to give this one \
                away and stop using it."
    );

    def_error!(
        gesture_has_nothing_to_act_on(gesture: &str, found: &str) = E0795,
        "`{gesture}` has no meaning on a `{found}`",
        label = "`{gesture}` written on this value",
        hint = "Remove `{gesture}`. A number, a `string` or an enum is copied, and a \
                `Shared<T>` is shared, without a word. `copy` takes a struct; `own` takes \
                a struct, an object or an array; `mut` takes a value the function can \
                change."
    );

    def_error!(
        own_of_a_projection() = E0795,
        "`own` takes a variable, not a field or an element",
        label = "`own` written before this field or element",
        hint = "The value around it would still release it. Write `copy` to give a copy, \
                or give away the whole value."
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
        "`{gesture}` is written on a new value, which has no other owner",
        label = "`{gesture}` written on this temporary",
        hint = "Remove `{gesture}`: a value created in the argument already belongs to \
                the function that receives it."
    );

    def_error!(
        call_grant_outside_an_argument(gesture: &str) = E0795,
        "`{gesture}` is written where no parameter asks for it",
        label = "`{gesture}` written outside any argument",
        hint = "Remove `{gesture}`. It goes in front of an argument whose parameter is \
                declared `{gesture}`."
    );

    def_error!(
        call_grant_missing(gesture: &str, verb: &str, callee: &str, parameter: &str) = E0798,
        "`{callee}` {verb} its argument `{parameter}`: write `{gesture}` before it at the \
         call site",
        label = "passed here without `{gesture}`",
        hint = "Write `{callee}({gesture} value)`: the parameter `{parameter}` is \
                declared `{gesture}`, and the call says so too."
    );

    def_error!(
        write_into_a_silent_copy(name: &str) = E0799,
        "This write changes only `{name}`, which is a copy, not the original",
        label = "written here, into the copy",
        hint = "Write `var {name} = copy …;` if you want a copy, or change the original \
                directly: `items[i].x = …;`."
    );

    def_error!(
        mut_parameter_has_nothing_to_write(parameter: &str, ty: &str) = E0797,
        "`{parameter}` is declared `mut`, but a `{ty}` is passed as a copy, so the caller \
         would see no change",
        label = "`mut` declared on this parameter",
        hint = "Remove `mut`. Return the new value, or copy the parameter into a `var` to \
                change it inside the function. `mut` is for a struct, an object or an \
                array."
    );

    def_error!(
        value_has_no_copy(field: &str, held: &str) = E0796,
        "This struct cannot be copied: nothing says how to copy its field `{field}`, a \
         `{held}`",
        label = "copy requested here",
        hint = "Add `@derive(Clone)` or a `clone()` method to the class, build the new \
                struct field by field, give this one away with `own`, or declare the field \
                `Shared<T>` so that both structs hold it."
    );

    def_error!(
        owned_field_of_borrow_escapes(field: &str, via: &str) = E0513,
        "`{field}` belongs to a borrowed object, and it is {via} here",
        label = "the field leaves its object here",
        hint = "The object still releases `{field}`, and its new owner would too. Declare \
                the parameter `own` to take the field out, use a copy, or declare the \
                field `Shared<T>`."
    );

    def_error!(
        lent_result_given_away(owner: &str) = E0513,
        "this value still belongs to `{owner}`, and it is given to a new owner here",
        label = "a part of `{owner}`, handed back by a function",
        hint = "`{owner}` still releases it, and its new owner would too. Give a new object \
                made from it, or declare the field that holds it `Shared<T>`."
    );

    def_error!(
        borrow_escapes_owner(name: &str, via: &str) = E0513,
        "`{name}` is only borrowed for this call, and it is {via} here",
        label = "borrowed value leaves the call here",
        hint = "The caller may release it right after the call. Declare the parameter \
                `own {name}`, or `Shared<T>` if the caller keeps it too."
    );

    def_error!(
        shared_object_kept(how: &str) = E0513,
        "`*` only lends what a `Shared<T>` holds, and it is {how} here",
        label = "lent for one use",
        hint = "Keep the `Shared<T>` itself: write it without the `*`. It reads the same \
                object and keeps it alive."
    );
}

/// Secondary-label text for the ownership family, kept out of the call site so
/// it has a single home (mirrors `error::msg::types::decl_label`).
pub mod copy_label {
    /// The label on the read a `var` silently copied, shown beside an E0799.
    pub const COPIED_WITHOUT_COPY: &str = "copied here, without `copy`";
}
