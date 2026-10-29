//! A `T[]` filled by a trait call, and a call that returns one: what they
//! release, counted.
//!
//! Neither leak changes an exit code. Both hide behind the same shape — a
//! generic `List<T : Copy>` fills its array through `rows[i].copy()`, a call to
//! a trait method that keeps its dispatch through instantiation — so the
//! caller cannot prove the array's objects are its own, and an exit that
//! returns the call keeps every operand alive. The tally is the only reading
//! that sees either.

use axle_codegen::OptLevel;

use super::alloc_stats::tally_at;

/// The `Copy` contract and the growing list built on it, as a library writes
/// them.
const LIST: &str = r#"
trait Copy<T> {
    fn copy(self) : T;
}

class List<T : Copy> {
    rows : T[];
    used : i32 = 0;
    room : i32;

    constructor() {
        self.room = 16;
        self.rows = malloc<T>(self.room as i64);
    }

    pub fn add(mut self, own item : T) : void {
        self.rows[self.used as i64] = item;
        self.used = self.used + 1;
    }

    pub fn toArray(self) : T[] {
        let mut out : T[] = malloc<T>(self.used as i64);
        for (i of 0..self.used) {
            out[i as i64] = self.rows[i as i64].copy();
        }
        return out;
    }
}
"#;

/// A row with a destructor, and the list function that hands its copies back.
const ITEM: &str = r#"
class Item : Copy<Item> {
    pub v : i32;
    constructor(v : i32) { self.v = v; }
    pub fn copy(self) : Item { return new Item(self.v); }
    drop() { println("drop"); }
}

fn build() : Item[] {
    let mut found : List<Item> = new List<Item>();
    found.add(new Item(1));
    found.add(new Item(2));
    return found.toArray();
}

fn main() : i32 {
    let all : Item[] = build();
    return 0;
}
"#;

/// A row without a destructor, a block that owns a buffer, and a function that
/// parses the block into rows. `RETURN` is how `snapshot` hands the rows back.
fn rows_source(snapshot_body: &str) -> String {
    format!(
        r#"{LIST}
class Block {{
    buf : i64[];
    constructor(n : i32) {{ self.buf = malloc<i64>(n as i64); }}
    drop() {{ println("block"); }}
}}

class Row : Copy<Row> {{
    pub id : i64;
    constructor(id : i64) {{ self.id = id; }}
    pub fn copy(self) : Row {{ return new Row(self.id); }}
}}

fn parse(table : Block, used : i32) : Row[] {{
    let mut found : List<Row> = new List<Row>();
    found.add(new Row(1));
    found.add(new Row(2));
    return found.toArray();
}}

fn snapshot() : Row[] {{
    let table : Block = new Block(4);
    {snapshot_body}
}}

fn main() : i32 {{
    let all : Row[] = snapshot();
    return 0;
}}
"#
    )
}

/// The array a list's `toArray` returns through a `return`, and the list it was
/// built from, are released: every allocation has its release.
#[test]
fn test_returning_a_trait_filled_array_releases_the_list_and_the_objects() {
    let source = format!("{LIST}{ITEM}");
    let (allocs, frees) = tally_at(&source, "array_producer_item", OptLevel::O0);
    assert_eq!(
        allocs, frees,
        "the objects of a `T[]` filled by `rows[i].copy()` are the caller's, and the list is freed at the return"
    );
}

/// `return parse(table, n)` frees `table` whether or not the rows have a
/// destructor — exactly as binding the result to a name first does.
#[test]
fn test_returning_a_producer_call_releases_its_operand_for_a_row_without_a_destructor() {
    let direct = rows_source("return parse(table, 4);");
    let named = rows_source("let rows : Row[] = parse(table, 4);\n    return rows;");
    assert_eq!(
        tally_at(&direct, "array_producer_direct", OptLevel::O0),
        tally_at(&named, "array_producer_named", OptLevel::O0),
        "the operand of a returned call that hands back a fresh array is released, as when the result is named first"
    );
}
