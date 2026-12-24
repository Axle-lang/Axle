//! The same loops over other kinds of owners: objects, strings, handles,
//! parameters, a name of the header, a task.

use super::Shape;

pub(super) const OBJECTS: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = new Node(1);
    var b = new Node(2);
    for (k of 0..n) {
        if (k == 1) {
            return a.n;
        }
        a = b;
    }
    churn();
    return a.n;
}
",
};

pub(super) const ARRAYS_OF_OBJECTS: Shape = Shape {
    answers: [1, 3, 3, 3, 3],
    leaked: 20,
    source: r"
fn go(n : i32) : i32 {
    var a = [new Node(1), new Node(2)];
    var b = [new Node(3), new Node(4)];
    for (k of 0..n) {
        if (k == 1) {
            return a[0].n;
        }
        a = b;
    }
    churn();
    return a[0].n;
}
",
};

pub(super) const STRINGS: Shape = Shape {
    answers: [2, 3, 3, 3, 3],
    leaked: 0,
    source: r#"
fn go(n : i32) : i32 {
    var a = "a${n}";
    var b = "bb${n}";
    for (k of 0..n) {
        if (k == 1) {
            return seen(a);
        }
        a = b;
    }
    churnText(n);
    return seen(a);
}
"#,
};

pub(super) const A_CHAIN_OF_STRINGS: Shape = Shape {
    answers: [2, 3, 4, 4, 4],
    leaked: 0,
    source: r#"
fn go(n : i32) : i32 {
    var a = "a${n}";
    var b = "bb${n}";
    var c = "ccc${n}";
    for (k of 0..n) {
        a = b;
        b = c;
    }
    churnText(n);
    return seen(a);
}
"#,
};

pub(super) const A_STRING_REFILLED: Shape = Shape {
    answers: [2, 3, 4, 4, 4],
    leaked: 0,
    source: r#"
fn go(n : i32) : i32 {
    var a = "a${n}";
    var b = "bb${n}";
    for (k of 0..n) {
        if (k == 2) {
            return seen(a);
        }
        a = b;
        b = b + "x";
    }
    churnText(n);
    return seen(a);
}
"#,
};

pub(super) const SHARED_HANDLES: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    var a = share new Node(1);
    var b = share new Node(2);
    for (k of 0..n) {
        if (k == 1) {
            return a.n;
        }
        a = b;
    }
    churn();
    return a.n;
}
",
};

pub(super) const A_FIELD_LENT_TO_A_NAME: Shape = Shape {
    answers: [1, 5, 5, 5, 5],
    leaked: 0,
    source: r"
fn go(n : i32) : i32 {
    let h = new Box(mk(5));
    var a = mk(1);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = h.kept;
    }
    churn();
    return a[0];
}
",
};

pub(super) const A_PARAMETER_LENT_TO_A_NAME: Shape = Shape {
    answers: [7, 12, 12, 12, 12],
    leaked: 0,
    source: r"
fn inner(n : i32, p : i32[]) : i32 {
    var a = mk(1);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = p;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    let q = mk(6);
    churn();
    return inner(n, q) + q[0];
}
",
};

pub(super) const A_COPY_OF_A_PARAMETER_LENT_TO_A_NAME: Shape = Shape {
    answers: [7, 12, 12, 12, 12],
    leaked: 0,
    source: r"
fn inner(n : i32, p : i32[]) : i32 {
    var a = mk(1);
    let b = p;
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    let q = mk(6);
    churn();
    return inner(n, q) + q[0];
}
",
};

pub(super) const AN_OWN_PARAMETER: Shape = Shape {
    answers: [1, 6, 6, 6, 6],
    leaked: 5,
    source: r"
fn inner(n : i32, own p : i32[]) : i32 {
    var a = mk(1);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = p;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    churn();
    return inner(n, mk(6));
}
",
};

pub(super) const A_PARAMETER_THEN_A_VALUE_OF_THE_TURN: Shape = Shape {
    answers: [12, 13, 13, 13, 13],
    leaked: 10,
    source: r"
fn inner(n : i32, p : i32[]) : i32 {
    var a = p;
    for (k of 0..n) {
        let c = mk(7);
        a = c;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    let q = mk(6);
    churn();
    return inner(n, q) + q[0];
}
",
};

pub(super) const AN_OWNER_DECLARED_BY_THE_HEADER: Shape = Shape {
    answers: [2, 2, 2, 2, 2],
    leaked: 7,
    source: r"
fn go(n : i32) : i32 {
    var b = mk(2);
    var k = 0;
    for (var a = mk(1); k < n; k = k + 1) {
        churn();
        if (k == 1) {
            return a[0];
        }
        a = b;
    }
    churn();
    return b[0];
}
",
};

pub(super) const A_TASK_THAT_WAITS_BETWEEN_TURNS: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 7,
    source: r"
fn inner(n : i32) : i32 {
    var a = mk(1);
    var b = mk(2);
    for (k of 0..n) {
        churn();
        if (k == 1) {
            return a[0];
        }
        sleep(1);
        a = b;
    }
    return a[0];
}
fn go(n : i32) : i32 {
    churn();
    return await spawn inner(n);
}
",
};

pub(super) const ENUM_PAYLOADS: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
enum Got { Full(Node), Empty }
fn got(v : i32) : Got { return Got::Full(new Node(v)); }
fn held(g : Got) : i32 { return match g { Got::Full(node) => node.n, Got::Empty => 0 }; }
fn go(n : i32) : i32 {
    var a = got(1);
    var b = got(2);
    for (k of 0..n) {
        if (k == 1) {
            return held(a);
        }
        a = b;
    }
    churn();
    return held(a);
}
",
};

pub(super) const NULLABLE_OWNERS: Shape = Shape {
    answers: [1, 2, 2, 2, 2],
    leaked: 0,
    source: r"
fn maybe(v : i32) : Node | null { return new Node(v); }
fn held(x : Node | null) : i32 { if (x != null) { return x.n; } return 0; }
fn go(n : i32) : i32 {
    var a = maybe(1);
    var b = maybe(2);
    for (k of 0..n) {
        if (k == 1) {
            return held(a);
        }
        a = b;
    }
    churn();
    return held(a);
}
",
};
