//! Loops whose owners leave the function afterwards, or whose body leaves by a
//! raise.

use super::Shape;

pub(super) const THE_TARGET_GIVEN_AWAY_AFTER_THE_LOOP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 5,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    churn();
    return eat(own a);
}
",
};

pub(super) const THE_SOURCE_GIVEN_AWAY_AFTER_THE_LOOP: Shape = Shape {
    answers: [2, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    churn();
    return eat(own b);
}
",
};

pub(super) const THE_HEAD_OF_A_CHAIN_GIVEN_AWAY: Shape = Shape {
    answers: [1, 2, 3, 3, 3],
    leaked: 10,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var c = mk(3);
    for (k of 0..n) {
        a = b;
        b = c;
    }
    churn();
    return eat(own a);
}
",
};

pub(super) const A_SECOND_NAME_GIVEN_AWAY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 5,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    let d = a;
    churn();
    return eat(own d);
}
",
};

pub(super) const THE_TARGET_KEPT_BY_AN_OBJECT: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 5,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    let h = new Box(own a);
    churn();
    return h.kept[0];
}
",
};

pub(super) const THE_TARGET_DROPPED: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 5,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    let r = a[0];
    drop a;
    churn();
    return r;
}
",
};

pub(super) const THE_TARGET_RETURNED: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 10,
    source: r"
fn inner(n : i32) : i32[] {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    return a;
}
fn go(n : i32) : i32 {
    let r = inner(n);
    churn();
    return r[0];
}
",
};

pub(super) const THE_TARGET_RETURNED_AHEAD_OF_THE_COPY: Shape = Shape {
    answers: [8, 8, 2, 2, 2],
    leaked: 12,
    source: r"
fn inner(n : i32) : i32[] {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 1) {
            return a;
        }
        a = b;
    }
    return mk(8);
}
fn go(n : i32) : i32 {
    let r = inner(n);
    churn();
    return r[0];
}
",
};

pub(super) const THE_SOURCE_RETURNED_AHEAD_OF_THE_COPY: Shape = Shape {
    answers: [8, 8, 2, 2, 2],
    leaked: 5,
    source: r"
fn inner(n : i32) : i32[] {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 1) {
            return b;
        }
        a = b;
    }
    return mk(8);
}
fn go(n : i32) : i32 {
    let r = inner(n);
    churn();
    return r[0];
}
",
};

pub(super) const THE_HEAD_OF_A_CHAIN_RETURNED: Shape = Shape {
    answers: [1, 2, 3, 3, 3],
    leaked: 15,
    source: r"
fn inner(n : i32) : i32[] {
    var a = mk(1);
    var b = mk(2);
    var c = mk(3);
    for (k of 0..n) {
        a = b;
        b = c;
    }
    return a;
}
fn go(n : i32) : i32 {
    let r = inner(n);
    churn();
    return r[0];
}
",
};

pub(super) const A_RAISE_IN_A_CALL_AHEAD_OF_A_COPY: Shape = Shape {
    answers: [1, 2, 9, 9, 9],
    leaked: 0,
    source: r"
fn inner(n : i32) : i32 ! Boom {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        boom(k);
        a = b;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    try {
        return inner(n);
    } catch e : Boom {
        return 9;
    }
}
",
};

pub(super) const A_THROW_AHEAD_OF_A_COPY: Shape = Shape {
    answers: [1, 2, 9, 9, 9],
    leaked: 0,
    source: r"
fn inner(n : i32) : i32 ! Boom {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 1) {
            throw Boom();
        }
        a = b;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    try {
        return inner(n);
    } catch e : Boom {
        return 9;
    }
}
",
};

pub(super) const A_LOOP_INSIDE_A_TRY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    try {
        for (k of 0..n) {
            boom(k);
            a = b;
        }
    } catch e : Boom {
        return a[0];
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_TRY_INSIDE_A_LOOP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        try {
            boom(k);
            a = b;
        } catch e : Boom {
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_IN_A_FINALLY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        try {
            churn();
            if (k == 1) {
                return a[0];
            }
        } finally {
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_DEFER_READING_THE_TARGET: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        defer look(a);
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    churn();
    return a[0];
}
",
};
