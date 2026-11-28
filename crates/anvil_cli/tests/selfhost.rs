//! Anvil written in Anvil: selfhost/lexer.anv must give what the compiler's lexer gives, the same
//! tokens with the same spans, or the same errors with the same notes and fixes, byte for byte. It
//! is compared on every program of the repository and on generated text built to reach every
//! error, both printed as selfhost/lexdump.anv prints them.

use anvil_front::lexer::{self, LexPart, Tok, Token};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn dump_tokens(tokens: &[Token], out: &mut String) {
    for t in tokens {
        write!(out, "{} {} ", t.span.start, t.span.end).unwrap();
        match &t.tok {
            Tok::Ident(name) => writeln!(out, "ident {name}"),
            Tok::Int(v) => writeln!(out, "int {v}"),
            Tok::Float(v) => writeln!(out, "float {}", anvil_front::ir::format_f64(*v)),
            Tok::Str(s) => writeln!(out, "str x{}", hex(s.as_bytes())),
            Tok::Bytes(b) => writeln!(out, "bytes x{}", hex(b)),
            Tok::Interp(parts) => {
                out.push_str("interp\n");
                for p in parts {
                    match p {
                        LexPart::Lit(s) => writeln!(out, "lit x{}", hex(s.as_bytes())).unwrap(),
                        LexPart::Code(code) => {
                            out.push_str("code\n");
                            dump_tokens(code, out);
                        }
                    }
                }
                writeln!(out, "end")
            }
            Tok::Eof => writeln!(out, "eof"),
            other => writeln!(out, "{}", other.text()),
        }
        .unwrap();
    }
}

/// What the compiler's lexer gives for `text`, as lexdump.anv prints its own.
fn dump(text: &str) -> String {
    let mut out = String::new();
    match lexer::lex_all(text) {
        Ok(tokens) => dump_tokens(&tokens, &mut out),
        Err(errors) => {
            for d in errors {
                writeln!(out, "error {} {} {}\nmessage {}", d.code, d.span.start, d.span.end, d.message).unwrap();
                for (note, span) in &d.notes {
                    assert!(span.is_none(), "a lexer note with a place: dump it too");
                    writeln!(out, "note {note}").unwrap();
                }
                for f in &d.fixes {
                    let kind = match f.kind {
                        anvil_front::diag::FixKind::Mechanical => "mechanical",
                        anvil_front::diag::FixKind::ChangesMeaning => "changes_meaning",
                    };
                    writeln!(out, "fix {kind} {}", f.description).unwrap();
                    for e in &f.edits {
                        writeln!(out, "edit {} {} x{}", e.span.start, e.span.end, hex(e.text.as_bytes())).unwrap();
                    }
                }
            }
        }
    }
    out
}

/// Every `.anv` file under `dir`, relative to the repository.
fn programs(dir: &Path, out: &mut Vec<PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            programs(&p, out);
        } else if p.extension().is_some_and(|x| x == "anv") {
            out.push(p);
        }
    }
}

/// Text made of pieces that lexing treats specially, so that every token and every error of the
/// lexer is reached; seeded, so a failure names a case that comes back.
fn generated(seed: u64, count: usize) -> Vec<String> {
    const PIECES: &[&str] = &[
        " ",
        " ",
        "\n",
        "\r\n",
        "\t",
        "\r",
        "\u{b}",
        "\u{1}",
        "\0",
        "// note",
        "x",
        "y1",
        "_a",
        "fn",
        "let",
        "self",
        "result",
        "b",
        "b\"",
        "\"",
        "\"",
        "'",
        "`",
        "\\",
        "\\n",
        "\\x",
        "\\x7",
        "\\x7f",
        "\\x80",
        "\\xg",
        "\\q",
        "\\'",
        "\\\"",
        "{",
        "{",
        "}",
        "}",
        "{{",
        "}}",
        "{x}",
        "{ }",
        "{2}",
        "{-3_0}",
        "{true}",
        "{\"a\"}",
        "0",
        "7",
        "1_000",
        "0x",
        "0xFF",
        "0b",
        "0b102",
        "0xffff_ffff_ffff_ffff",
        "0x1_0000_0000_0000_0000",
        "1.",
        "1.5",
        "2e",
        "3e+",
        "4E-2",
        "1e999",
        "9223372036854775807",
        "9223372036854775808",
        "99999999999999999999",
        "5abc",
        ".",
        "..",
        "t.0",
        ".1",
        ".99999999999999999999",
        "->",
        "=>",
        "==",
        "!=",
        "<=",
        ">=",
        "&&",
        "||",
        "<<",
        ">>",
        "(",
        ")",
        "[",
        "]",
        ",",
        ":",
        ";",
        "=",
        "<",
        ">",
        "+",
        "-",
        "*",
        "/",
        "%",
        "^",
        "!",
        "?",
        "&",
        "|",
        "~",
        "é",
        "\u{a0}",
        "\u{3000}",
        "日本",
        "#",
        "$",
        "@",
        "\u{feff}",
        // Whole pieces where the parts alone seldom meet: whitespace Rust trims and `s.trim()`
        // does not, a CRLF in a raw string, an escape of a character of several bytes.
        "\"{\u{a0}}\"",
        "\"{\u{3000}}\"",
        "\"{\u{b}}\"",
        "\"{\u{c} x}\"",
        "`a\r\nb`",
        "\"\\é\"",
        "b\"\\é\"",
    ];
    let mut x = seed;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n
    };
    let mut cases = Vec::new();
    for _ in 0..count {
        let mut s = String::new();
        for _ in 0..1 + next(24) {
            s.push_str(PIECES[next(PIECES.len())]);
        }
        cases.push(s);
    }
    cases
}

#[test]
fn the_lexer_written_in_anvil_lexes_as_the_compiler_does() {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let work = std::env::temp_dir().join(format!("anvil-selfhost-lexer-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    for (n, text) in generated(17, 4000).iter().enumerate() {
        let p = work.join(format!("case{n:04}.anv"));
        std::fs::write(&p, text).unwrap();
        files.push(p);
    }
    let mut expected = Vec::new();
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let shown = p.strip_prefix(&r).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let want = format!("file {shown}\n{}", dump(&text));
        expected.push((shown, text, want));
    }
    // The native build lexes everything; the interpreter, the reference, the lexer's own source and
    // the first generated cases (all of it takes it minutes).
    let exe = work.join(format!("lexdump{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["build", "selfhost/lexdump.anv", "-o"])
        .arg(&exe)
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(built.status.success(), "lexdump.anv does not build: {}", String::from_utf8_lossy(&built.stderr));
    let native = run(&work, &expected, Command::new(&exe).current_dir(&r));
    let few: Vec<_> = expected
        .iter()
        .filter(|e| e.0.starts_with("selfhost/") || e.0.contains("case00") || e.0.contains("case01"))
        .cloned()
        .collect();
    assert!(few.len() > 200);
    let interpreted = run(
        &work,
        &few,
        Command::new(env!("CARGO_BIN_EXE_anvil")).args(["run", "selfhost/lexdump.anv", "--"]).current_dir(&r),
    );
    std::fs::remove_dir_all(&work).ok();
    compare(&expected, &native, "the native build");
    compare(&few, &interpreted, "the interpreter");
}

/// Runs `how` on a list of the files of `expected`, giving what it printed.
fn run(work: &Path, expected: &[(String, String, String)], how: &mut Command) -> String {
    let list: String = expected.iter().map(|e| format!("{}\n", e.0)).collect();
    let list_path = work.join("files.txt");
    std::fs::write(&list_path, &list).unwrap();
    let out = how.arg(&list_path).output().unwrap();
    assert!(out.status.success(), "lexdump.anv failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// One block a file, each starting `file PATH`; the first that differs is the one shown.
fn compare(expected: &[(String, String, String)], actual: &str, by: &str) {
    let mut blocks = actual.split_inclusive('\n').fold(Vec::<String>::new(), |mut v, line| {
        if line.starts_with("file ") || v.is_empty() {
            v.push(String::new());
        }
        v.last_mut().unwrap().push_str(line);
        v
    });
    blocks.resize(expected.len().max(blocks.len()), String::new());
    for ((shown, text, want), got) in expected.iter().zip(&blocks) {
        if want != got {
            let first = want.lines().zip(got.lines()).position(|(a, b)| a != b).unwrap_or(0);
            panic!(
                "{shown} lexes differently in {by}; its text: {text:?}\nfirst difference at line {}:\n  compiler: {:?}\n  anvil:    {:?}\n\ncompiler's whole dump:\n{want}\nanvil's:\n{got}",
                first + 1,
                want.lines().nth(first),
                got.lines().nth(first),
            );
        }
    }
    assert_eq!(blocks.len(), expected.len(), "{by} printed more files than it was given");
}
