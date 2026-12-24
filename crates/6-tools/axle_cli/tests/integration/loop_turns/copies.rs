//! Loops whose body copies one owner into another, in every kind of loop and
//! under every kind of exit.

use super::Shape;

pub(super) const A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_RETURN_AHEAD_OF_A_COPY: Shape = Shape {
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
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_BREAK_AHEAD_OF_A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 1) {
            break;
        }
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_CONTINUE_AHEAD_OF_A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 1) {
            continue;
        }
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_RETURN_AFTER_A_COPY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        a = b;
        churn();
        if (k == 1) {
            return a[0];
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_UNDER_A_BRANCH: Shape = Shape {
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
        if (k == 0) {
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_ON_THE_FIRST_TURN_ONLY: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        if (k == 0) {
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_RETURN_AHEAD_OF_A_CHAIN: Shape = Shape {
    answers: [1, 2, 3, 3, 3],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var c = mk(3);
    for (k of 0..n) {
        if (k == 2) {
            return a[0];
        }
        a = b;
        b = c;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_CHAIN: Shape = Shape {
    answers: [1, 2, 3, 3, 3],
    leaked: 0,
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
    return a[0];
}
",
};

pub(super) const A_RETURN_IN_AN_INNER_LOOP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        for (j of 0..2) {
            churn();
            if (k == 1) {
                return a[0];
            }
        }
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_IN_AN_INNER_LOOP: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        for (j of 0..2) {
            if (j == 1) {
                return a[0];
            }
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const OWNERS_DECLARED_ON_EACH_OUTER_TURN: Shape = Shape {
    answers: [0, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    for (k of 0..n) {
        var a = mk(1);
        var b = mk(2);
        for (j of 0..3) {
            if (j == 2) {
                return a[0];
            }
            a = b;
        }
    }
    churn();
    return 0;
}
",
};

pub(super) const A_WHILE: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var k = 0;
    while (k < n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
        k = k + 1;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_DO_WHILE: Shape = Shape {
    answers: [2, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var k = 0;
    do {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
        k = k + 1;
    } while (k < n);
    churn();
    return a[0];
}
",
};

pub(super) const A_COUNTED_FOR: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (var k = 0; k < n; k = k + 1) {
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

pub(super) const A_LOOP_UNDER_A_BRANCH: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    if (n > 0) {
        for (k of 0..n) {
            churn();
            if (k == 1) {
                return a[0];
            }
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_IN_A_BLOCK: Shape = Shape {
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
        {
            a = b;
        }
    }
    churn();
    return a[0];
}
",
};

pub(super) const TWO_LOOPS: Shape = Shape {
    answers: [6, 8, 2, 2, 2],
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
    a = mk(4);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        b = a;
    }
    churn();
    return a[0] + b[0];
}
",
};

pub(super) const COPIES_IN_BOTH_DIRECTIONS: Shape = Shape {
    answers: [3, 4, 2, 2, 2],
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
        if (k % 2 == 0) {
            a = b;
        } else {
            b = a;
        }
    }
    churn();
    return a[0] + b[0];
}
",
};

pub(super) const A_CONTINUE_IN_A_WHILE: Shape = Shape {
    answers: [1, 1, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var k = 0;
    while (k < n) {
        k = k + 1;
        churn();
        if (k == 1) {
            continue;
        }
        a = b;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_CONTINUE_IN_A_DO_WHILE: Shape = Shape {
    answers: [1, 1, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    var k = 0;
    do {
        k = k + 1;
        churn();
        if (k == 1) {
            continue;
        }
        a = b;
    } while (k < n);
    churn();
    return a[0];
}
",
};

pub(super) const A_COPY_IN_A_MATCH_ARM: Shape = Shape {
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
        match k {
            0 => { a = b; },
            _ => { a = a; },
        }
    }
    churn();
    return a[0];
}
",
};
