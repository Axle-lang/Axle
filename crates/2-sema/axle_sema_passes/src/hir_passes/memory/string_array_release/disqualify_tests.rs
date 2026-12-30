//! Which uses of a payload leave its array the only owner, read off real front-end
//! output: the release of the array walks its slots, or frees the buffer alone.

use crate::tests::{self, FreeArrays};

/// How many releases of `scenario` walk the slots of `words`, once `rest` has run.
fn walks_after(rest: &str) -> usize {
    let source = format!(
        "class Holder {{
    pub text : string;
    Holder() {{ self.text = \"\"; }}
    pub fn keep(mut self, text : string) : void {{ self.text = text; }}
}}
struct Pair {{ a : string; n : i32; }}
fn made(n : i32) : string {{ return \"made ${{n}}\"; }}
fn size(text : string) : i32 {{ return text.length as i32; }}
fn scenario(n : i32) : i32 {{
    let words = new string[3];
    words[0] = made(n);
    words[1] = made(n + 1);
    {rest}
}}
"
    );
    let program = tests::analyze_code(&source).expect("the fixture is accepted");
    FreeArrays::of(&program, "scenario").walking
}

#[test]
fn test_string_array_release_a_payload_looked_at_stays_its_arrays() {
    let looks = [
        "return words.length as i32;",
        "return size(words[0]);",
        "let joined = \"x\" + words[0]; return size(joined);",
        "let joined = \"${words[0]} ${n} ${words[1]}\"; return size(joined);",
        "return words[0] == words[1] ? 1 : 0;",
        "if (\"x\" != words[0]) { return 1; } return 0;",
        "return match words[0] { \"a\" => 1, \"b\" => 2, _ => 3, };",
        "var all = \"\"; for i of 0..2 { all = all + words[i]; } return size(all);",
    ];
    for rest in looks {
        assert!(walks_after(rest) > 0, "{rest}");
    }
}

#[test]
fn test_string_array_release_a_second_name_is_judged_by_its_uses() {
    let looked_at = [
        "let k = words[0]; let joined = k + \"y\"; return size(joined);",
        "let k = words[0]; let again = k; return again == \"a\" ? 1 : 0;",
        "return match words[0] { \"a\" => 1, other => size(other), };",
        "var t = 0; for word of words { t = t + size(word + \"-\"); } return t;",
    ];
    for rest in looked_at {
        assert!(walks_after(rest) > 0, "{rest}");
    }

    let handed_on = [
        "let h = new Holder(); let k = words[0]; h.keep(k); return size(h.text);",
        "let h = new Holder(); let k = words[0]; let again = k; h.text = again; return 0;",
        "let h = new Holder(); match words[0] { \"a\" => {}, other => { h.keep(other); }, } return 0;",
        "var k = words[0]; k = made(n); return size(k);",
    ];
    for rest in handed_on {
        assert_eq!(walks_after(rest), 0, "{rest}");
    }
}

#[test]
fn test_string_array_release_a_payload_handed_on_keeps_the_bare_free() {
    let hand_overs = [
        "let h = new Holder(); h.text = words[0]; return size(h.text);",
        "let h = new Holder(); h.keep(words[0]); return size(h.text);",
        "let p = Pair { a: words[0], n: n }; return size(p.a);",
        "let others = new string[1]; others[0] = words[0]; return 0;",
        "let k = n > 0 ? words[0] : \"\"; return size(k);",
    ];
    for rest in hand_overs {
        assert_eq!(walks_after(rest), 0, "{rest}");
    }
}

/// A slot may be read to build what the next store puts in it: the new string is a copy.
#[test]
fn test_string_array_release_a_slot_rebuilt_from_itself_is_a_fresh_store() {
    assert!(walks_after("words[2] = words[0] + words[1]; return size(words[2]);") > 0);
    assert!(walks_after("words[0] = words[0] + \"!\"; return size(words[0]);") > 0);
}

/// Each element of a literal is a store, and the first one that is somebody else's keeps
/// the bare free.
#[test]
fn test_string_array_release_a_literal_owns_what_it_was_made_of() {
    let walks = |elements: &str| {
        walks_after(&format!(
            "let row : string[] = [{elements}]; return size(words[0] + row[0]);"
        ))
    };
    let only_words = walks_after("return size(words[0]);");
    assert_eq!(walks("made(n), made(n + 1)"), only_words + 1);
    assert_eq!(walks("\"literal\", made(n)"), only_words + 1);
    assert_eq!(walks("made(n) + \"!\""), only_words + 1);

    let other = "let kept = made(n); let row : string[] = [made(n), kept]; return size(kept);";
    assert_eq!(walks_after(other), only_words);
}

/// A comparison looks at its operands, and at nothing they had to call to be computed.
#[test]
fn test_string_array_release_an_operand_that_hands_a_payload_on_is_still_seen() {
    let through_a_choice = "return (n > 0 ? words[0] : \"\") == \"a\" ? 1 : 0;";
    assert_eq!(walks_after(through_a_choice), 0);
}
