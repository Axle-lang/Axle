//! Loops whose body brings a value of its own, before or after a copy.

use super::Shape;

pub(super) const A_RETURN_AHEAD_OF_A_REFILL: Shape = Shape {
    answers: [1, 2, 0, 0, 0],
    leaked: 7,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 2) {
            return a[0];
        }
        a = b;
        b = mk(k);
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_REFILL: Shape = Shape {
    answers: [1, 2, 0, 1, 2],
    leaked: 10,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
        b = mk(k);
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_NEW_VALUE_REPLACED_BY_A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 4,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = mk(k);
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const THE_TARGET_REFILLED_AFTER_THE_LOOP: Shape = Shape {
    answers: [9, 9, 2, 2, 2],
    leaked: 2,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    a = mk(9);
    churn();
    return a[0];
}
",
};

pub(super) const THE_SOURCE_REFILLED_AFTER_THE_LOOP: Shape = Shape {
    answers: [10, 11, 2, 2, 2],
    leaked: 2,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    b = mk(9);
    churn();
    return a[0] + b[0];
}
",
};

pub(super) const A_NEW_VALUE_ON_EACH_TURN: Shape = Shape {
    answers: [1, 5, 5, 5, 5],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = mk(5);
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_VALUE_OF_THE_TURN: Shape = Shape {
    answers: [1, 7, 7, 7, 7],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let c = mk(7);
        a = c;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_VALUE_OF_THE_TURN_WITH_NO_EXIT: Shape = Shape {
    answers: [1, 7, 7, 7, 7],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    for (k of 0..n) {
        let c = mk(7);
        a = c;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_THEN_A_VALUE_OF_THE_TURN: Shape = Shape {
    answers: [1, 7, 7, 7, 7],
    leaked: 4,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
        let c = mk(7);
        a = c;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_VALUE_OF_THE_TURN_THEN_A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 4,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let c = mk(7);
        a = c;
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const ONE_VALUE_OF_THE_TURN_TAKEN_TWICE: Shape = Shape {
    answers: [3, 14, 7, 7, 7],
    leaked: 4,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        let c = mk(7);
        a = c;
        b = c;
    }
    churn();
    return a[0] + b[0];
}
",
};

pub(super) const A_CHOICE_BETWEEN_THE_OWNERS: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 4,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = k == 0 ? b : a;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_HANDED_BACK_BY_A_CALL: Shape = Shape {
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
        a = pick(b);
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_READER_BOUND_AHEAD_OF_THE_LOOP: Shape = Shape {
    answers: [2, 3, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    let r = a;
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    churn();
    return a[0] + r[0];
}
",
};
