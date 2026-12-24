//! Loops whose body trades the values of its owners, whole or interrupted.

use super::Shape;

pub(super) const A_RETURN_AHEAD_OF_A_SWAP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let t = a;
        a = b;
        b = t;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_SWAP: Shape = Shape {
    answers: [1, 2, 1, 2, 1],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        let t = a;
        a = b;
        b = t;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_SWAPPED_VALUE_GIVEN_AWAY: Shape = Shape {
    answers: [1, 2, 1, 2, 1],
    leaked: 5,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        let t = a;
        a = b;
        b = t;
    }
    churn();
    return eat(own a);
}
",
};

pub(super) const A_SWAP_THROUGH_A_NAME_READ_AHEAD_OF_THE_LOOP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    let t = a;
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
        b = t;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_SWAP_WITH_A_RETURN_INSIDE: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        let t = a;
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
        look(a);
        b = t;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_ROTATION: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var c = mk(3);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let t = a;
        a = b;
        b = c;
        c = t;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_SWAP_THEN_A_COPY: Shape = Shape {
    answers: [1, 3, 3, 3, 3],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var c = mk(3);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let t = b;
        b = c;
        c = t;
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_BREAK_AHEAD_OF_A_SWAP: Shape = Shape {
    answers: [1, 2, 1, 1, 1],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 2) {
            break;
        }
        let t = a;
        a = b;
        b = t;
    }
    churn();
    return a[0];
}
",
};
