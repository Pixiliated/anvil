//! The formatter over every program in the repository: it keeps every token (it may add a
//! trailing comma to a list it splits) and every comment, and formatting its output changes
//! nothing.

use anvil_front::lexer::{self, LexPart, Tok};
use anvil_front::span::SourceFile;
use std::path::Path;

fn sources() -> Vec<(String, String)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut out = Vec::new();
    for dir in ["examples", "tests/programs", "tests/errors"] {
        for e in std::fs::read_dir(root.join(dir)).unwrap() {
            let p = e.unwrap().path();
            if p.extension().is_some_and(|x| x == "anv") {
                out.push((
                    format!("{dir}/{}", p.file_name().unwrap().to_string_lossy()),
                    std::fs::read_to_string(&p).unwrap(),
                ));
            }
        }
    }
    out.sort();
    assert!(out.len() > 60, "found only {} programs", out.len());
    out
}

/// The tokens of `text` without positions, leaving out commas that end a list.
fn tokens(text: &str) -> Vec<String> {
    let toks: Vec<Tok> = lexer::lex(text).unwrap().into_iter().map(|t| t.tok).collect();
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let closes = matches!(toks.get(i + 1), Some(Tok::RParen | Tok::RBracket | Tok::RBrace));
        if !(*t == Tok::Comma && closes) {
            out.push(describe(t));
        }
    }
    out
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Interp(parts) => {
            let parts: Vec<String> = parts
                .iter()
                .map(|p| match p {
                    LexPart::Lit(s) => format!("{s:?}"),
                    LexPart::Code(code) => code.iter().map(|c| describe(&c.tok)).collect::<Vec<_>>().join(" "),
                })
                .collect();
            format!("Interp[{}]", parts.join(" | "))
        }
        t => format!("{t:?}"),
    }
}

fn comment_texts(text: &str) -> Vec<String> {
    lexer::comments(text).iter().map(|s| text[s.start..s.end].trim_end().to_string()).collect()
}

#[test]
fn formatting_keeps_tokens_and_comments_and_settles() {
    let mut formatted_any = 0;
    for (name, text) in sources() {
        let src = SourceFile::new(name.clone(), text.clone());
        let Ok(out) = anvil_front::fmt::format(&src) else { continue };
        formatted_any += 1;
        assert_eq!(tokens(&out), tokens(&text), "{name}: tokens changed:\n{out}");
        assert_eq!(comment_texts(&out), comment_texts(&text), "{name}: comments changed:\n{out}");
        let again = anvil_front::fmt::format(&SourceFile::new(name.clone(), out.clone())).unwrap();
        assert_eq!(again, out, "{name}: formatting the output changed it");
    }
    assert!(formatted_any > 60);
}

#[test]
fn comments_keep_their_places() {
    let text = "// file header\n\nunit m;\nunit s;\n// speed\nstruct Body {\n    // how fast\n    v: f64[m / s], // per second\n}\nfn f(b: Body) -> f64[m/s] {\n\n    // first\n    let v: f64[m/s] = b.v;    // read\n\n\n    return v;\n    // after the last statement\n} // end of f\n\n\n// trailing\n";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", text.to_string())).unwrap();
    assert_eq!(
        out,
        "// file header\n\nunit m;\nunit s;\n\n// speed\nstruct Body {\n    // how fast\n    v: f64[m/s], // per second\n}\n\nfn f(b: Body) -> f64[m/s] {\n    // first\n    let v: f64[m/s] = b.v; // read\n\n    return v;\n    // after the last statement\n} // end of f\n\n// trailing\n"
    );
}

#[test]
fn a_long_signature_puts_one_parameter_per_line() {
    let long = "fn decode_run(source_bytes: bytes, limit: i64, table: [i64], count: [i64], symbols: [i64]) -> Option[i64] {\n    return None;\n}\n";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", long.to_string())).unwrap();
    assert_eq!(
        out,
        "fn decode_run(\n    source_bytes: bytes,\n    limit: i64,\n    table: [i64],\n    count: [i64],\n    symbols: [i64],\n) -> Option[i64] {\n    return None;\n}\n"
    );
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", out.clone())).unwrap(), out);
    let with_contract = "pub fn clamp_into_range(value_to_clamp: i64, lowest_allowed_value: i64, highest_allowed_value: i64) -> i64\n    requires lowest_allowed_value <= highest_allowed_value\n{\n    return value_to_clamp;\n}\n";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", with_contract.to_string())).unwrap();
    assert!(out.starts_with("pub fn clamp_into_range(\n    value_to_clamp: i64,\n"), "{out}");
    assert!(out.contains("\n) -> i64\n    requires lowest_allowed_value <= highest_allowed_value\n{\n"), "{out}");
    let short = "fn f(a: i64, b: i64) -> i64 {\n    return a + b;\n}\n";
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", short.to_string())).unwrap(), short);
}

#[test]
fn a_long_let_else_puts_its_list_one_element_per_line() {
    let long = "fn main() -> i64 {\n    let chosen_value: i64 = pick(first_argument: 1, second_argument: 2, third_argument: 3, fourth: 4) else {\n        return 1;\n    };\n    return chosen_value;\n}\n";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", long.to_string())).unwrap();
    assert_eq!(
        out,
        "fn main() -> i64 {\n    let chosen_value: i64 = pick(\n        first_argument: 1,\n        second_argument: 2,\n        third_argument: 3,\n        fourth: 4,\n    ) else {\n        return 1;\n    };\n    return chosen_value;\n}\n"
    );
    let again = anvil_front::fmt::format(&SourceFile::new("t.anv", out.clone())).unwrap();
    assert_eq!(again, out);
    let short =
        "fn main() -> i64 {\n    let v: i64 = pick(a: 1, b: 2) else {\n        return 1;\n    };\n    return v;\n}\n";
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", short.to_string())).unwrap(), short);
}

#[test]
fn an_allowed_statement_alone_in_an_arm_keeps_its_allow() {
    let text = "enum E {
    A,
    B,
}

pub fn f(e: E) -> i64 {
    match e {
        A => {
            allow mutants \"never B here\"
            return 1;
        }
        B => { return 2; }
    }
}
";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", text.to_string())).unwrap();
    assert_eq!(out, text);
}

#[test]
fn a_long_list_inside_a_call_of_one_argument_takes_a_line_per_element() {
    let one_line = "struct T {\n    a: i64,\n    b: i64,\n    c: i64,\n}\n\npub fn f(n: i64) -> Result[T, str] {\n    return Ok(T { a: n + 1000000000, b: n + 2000000000, c: n + 3000000000 + 4000000000 + 5000000000 });\n}\n";
    let want = "struct T {\n    a: i64,\n    b: i64,\n    c: i64,\n}\n\npub fn f(n: i64) -> Result[T, str] {\n    return Ok(T {\n        a: n + 1000000000,\n        b: n + 2000000000,\n        c: n + 3000000000 + 4000000000 + 5000000000,\n    });\n}\n";
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", one_line.to_string())).unwrap();
    assert_eq!(out, want);
    // And it is the canonical layout: formatting it again changes nothing.
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", want.to_string())).unwrap(), want);
}

#[test]
fn a_long_call_that_ends_a_sum_or_a_condition_takes_a_line_per_argument() {
    let head = "fn g(alpha: i64, beta: i64, gamma: i64, delta: i64) -> i64 {\n    return alpha + beta + gamma + delta;\n}\n\nfn ok(alpha: i64, beta: i64, gamma: i64) -> bool {\n    return alpha + beta > gamma;\n}\n\n";
    let one_line = format!(
        "{head}fn f(total: i64, first: i64) -> i64 {{\n    var t: i64 = total;\n    t = t + g(alpha: first + 1000000, beta: first + 2000000, gamma: first + 3000000, delta: 4000000);\n    if t > first && ok(alpha: first + 1000000, beta: first + 2000000, gamma: first + 3000000 + total) {{\n        t = 0;\n    }}\n    return t;\n}}\n"
    );
    let want = format!(
        "{head}fn f(total: i64, first: i64) -> i64 {{\n    var t: i64 = total;\n    t = t + g(\n        alpha: first + 1000000,\n        beta: first + 2000000,\n        gamma: first + 3000000,\n        delta: 4000000,\n    );\n    if t > first && ok(\n        alpha: first + 1000000,\n        beta: first + 2000000,\n        gamma: first + 3000000 + total,\n    ) {{\n        t = 0;\n    }}\n    return t;\n}}\n"
    );
    let out = anvil_front::fmt::format(&SourceFile::new("t.anv", one_line)).unwrap();
    assert_eq!(out, want);
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", want.clone())).unwrap(), want);
    // Inside a call's argument, a list keeps its line, however long: it was laid out that way.
    let inside = format!(
        "{head}test \"t\" {{
    assert(g(alpha: 1, beta: 2, gamma: 3, delta: 4) > 0 && ok(alpha: 1000000, beta: 2000000, gamma: 3000000));
}}
"
    );
    assert_eq!(anvil_front::fmt::format(&SourceFile::new("t.anv", inside.clone())).unwrap(), inside);
}
