//! Anvil written in Anvil: selfhost/lexer.anv must give what the compiler's lexer gives, and
//! selfhost/parser.anv what its parser gives, byte for byte: the same tokens or syntax tree with
//! the same spans, or the same errors with the same notes and fixes. Each is compared on every
//! program of the repository and on generated text built to reach every error, both sides printed
//! as selfhost/lexdump.anv and selfhost/parsedump.anv print them.

use anvil_front::ast::*;
use anvil_front::diag::{Diagnostic, FixKind};
use anvil_front::lexer::{self, LexPart, Tok, Token};
use anvil_front::span::{SourceFile, Span};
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

fn dump_errors(errors: &[Diagnostic], out: &mut String) {
    for d in errors {
        writeln!(out, "error {} {} {}\nmessage {}", d.code, d.span.start, d.span.end, d.message).unwrap();
        for (note, span) in &d.notes {
            assert!(span.is_none(), "a lexer or parser note with a place: dump it too");
            writeln!(out, "note {note}").unwrap();
        }
        for f in &d.fixes {
            let kind = match f.kind {
                FixKind::Mechanical => "mechanical",
                FixKind::ChangesMeaning => "changes_meaning",
            };
            writeln!(out, "fix {kind} {}", f.description).unwrap();
            for e in &f.edits {
                writeln!(out, "edit {} {} x{}", e.span.start, e.span.end, hex(e.text.as_bytes())).unwrap();
            }
        }
    }
}

/// What the compiler's lexer gives for `text`, as lexdump.anv prints its own.
fn lex_dump(text: &str) -> String {
    let mut out = String::new();
    match lexer::lex_all(text) {
        Ok(tokens) => dump_tokens(&tokens, &mut out),
        Err(errors) => dump_errors(&errors, &mut out),
    }
    out
}

/// A node of the syntax tree as parser.anv builds its own: a kind, the bytes it covers, a text and
/// its children. A missing part is `none`, a sequence a `list`, a bare place a `span`.
struct N {
    kind: &'static str,
    span: Span,
    text: String,
    kids: Vec<N>,
}

fn n(kind: &'static str, span: Span, text: impl Into<String>, kids: Vec<N>) -> N {
    N { kind, span, text: text.into(), kids }
}

fn bare(kind: &'static str, kids: Vec<N>) -> N {
    n(kind, Span::new(0, 0), "", kids)
}

fn none() -> N {
    bare("none", Vec::new())
}

fn list(kids: Vec<N>) -> N {
    bare("list", kids)
}

fn sp(s: Span) -> N {
    n("span", s, "", Vec::new())
}

fn osp(s: Option<Span>) -> N {
    s.map_or_else(none, sp)
}

fn opt<T: ?Sized>(o: Option<&T>, f: impl Fn(&T) -> N) -> N {
    o.map_or_else(none, f)
}

fn id(i: &Ident) -> N {
    n("ident", i.span, &i.name, Vec::new())
}

fn ids(v: &[Ident]) -> N {
    list(v.iter().map(id).collect())
}

fn public(p: bool) -> &'static str {
    if p {
        "pub"
    } else {
        ""
    }
}

fn unit_expr(u: &UnitExpr) -> N {
    n(
        "unitexpr",
        u.span,
        "",
        u.terms.iter().map(|(i, e)| n("term", i.span, format!("{} {e}", i.name), Vec::new())).collect(),
    )
}

fn tparam(p: &TypeParamDecl) -> N {
    bare("tparam", vec![id(&p.name), ids(&p.constraints)])
}

fn ty(t: &TypeExpr) -> N {
    match &t.kind {
        TypeKind::Named { name, unit, args } => {
            n("named", t.span, "", vec![id(name), opt(unit.as_ref(), unit_expr), list(args.iter().map(ty).collect())])
        }
        TypeKind::Array(e) => n("array", t.span, "", vec![ty(e)]),
        TypeKind::Tuple(parts) => n("tuple", t.span, "", parts.iter().map(ty).collect()),
        TypeKind::Fn { params, ret, uses, noalloc } => n(
            "fntype",
            t.span,
            "",
            vec![list(params.iter().map(ty).collect()), opt(ret.as_deref(), ty), ids(uses), osp(*noalloc)],
        ),
    }
}

fn fields(v: &[(Ident, TypeExpr)]) -> N {
    list(v.iter().map(|(f, t)| bare("field", vec![id(f), ty(t)])).collect())
}

fn param(p: &Param) -> N {
    bare("param", vec![id(&p.name), ty(&p.ty), osp(p.var)])
}

fn allow(a: &AllowDecl) -> N {
    n(
        "allow",
        a.span,
        &a.reason,
        vec![
            id(&a.lint),
            opt(a.at.as_ref(), |(c, s)| n("at", *s, c.to_string(), Vec::new())),
            sp(a.reason_span),
            list(a.pieces.iter().map(|p| sp(*p)).collect()),
        ],
    )
}

fn fn_decl(f: &FnDecl) -> N {
    n(
        "fn",
        f.span,
        public(f.public),
        vec![
            id(&f.name),
            list(f.type_params.iter().map(tparam).collect()),
            list(f.params.iter().map(param).collect()),
            opt(f.ret.as_ref(), ty),
            ids(&f.uses),
            osp(f.uses_span),
            sp(f.uses_insert),
            osp(f.noalloc),
            opt(f.external.as_ref(), |x| {
                n("extern", x.span, "", vec![opt(x.source.as_ref(), |(s, at)| n("source", *at, s, Vec::new()))])
            }),
            list(f.requires.iter().map(expr).collect()),
            list(f.ensures.iter().map(expr).collect()),
            opt(f.steps.as_ref(), expr),
            opt(f.allocs.as_ref(), expr),
            block(&f.body),
            list(f.allows.iter().map(allow).collect()),
            osp(f.sample),
            opt(f.receiver.as_ref(), |r| {
                bare("receiver", vec![id(&r.ty), list(r.type_params.iter().map(tparam).collect())])
            }),
            osp(f.export),
            osp(f.sealed),
        ],
    )
}

fn item(i: &Item) -> N {
    match i {
        Item::Import(d) => n("import", d.span, "", vec![ids(&d.path), ids(&d.names)]),
        Item::Unit(d) => n("unit", d.span, public(d.public), vec![id(&d.name), opt(d.def.as_ref(), unit_expr)]),
        Item::Const(d) => n(
            "const",
            d.span,
            public(d.public),
            vec![id(&d.name), ty(&d.ty), expr(&d.value), list(d.allows.iter().map(allow).collect())],
        ),
        Item::Struct(d) => n(
            "struct",
            d.span,
            public(d.public),
            vec![id(&d.name), list(d.type_params.iter().map(tparam).collect()), fields(&d.fields)],
        ),
        Item::Enum(d) => n(
            "enum",
            d.span,
            public(d.public),
            vec![
                id(&d.name),
                list(d.type_params.iter().map(tparam).collect()),
                list(
                    d.variants.iter().map(|v| n("variant", v.span, "", vec![id(&v.name), fields(&v.fields)])).collect(),
                ),
            ],
        ),
        Item::Fn(f) => fn_decl(f),
        Item::Layout(d) => n(
            if d.bits { "bits" } else { "layout" },
            d.span,
            public(d.public),
            vec![
                id(&d.name),
                list(
                    d.fields
                        .iter()
                        .map(|f| {
                            n(
                                "lfield",
                                f.name.span.to(f.offset_span),
                                "",
                                vec![
                                    id(&f.name),
                                    n("int", f.width_span, f.width.to_string(), Vec::new()),
                                    n("int", f.offset_span, f.offset.to_string(), Vec::new()),
                                ],
                            )
                        })
                        .collect(),
                ),
            ],
        ),
        Item::Interface(d) => {
            n("interface", d.span, public(d.public), vec![id(&d.name), list(d.methods.iter().map(fn_decl).collect())])
        }
        Item::Test(d) => n(
            "test",
            d.span,
            &d.name,
            vec![
                sp(d.name_span),
                list(d.inputs.iter().map(param).collect()),
                list(
                    d.ranges
                        .iter()
                        .map(|r| r.as_ref().map_or_else(none, |(a, b)| bare("range", vec![expr(a), expr(b)])))
                        .collect(),
                ),
                ids(&d.uses),
                osp(d.uses_span),
                sp(d.uses_insert),
                block(&d.body),
            ],
        ),
    }
}

fn block(b: &Block) -> N {
    n("block", b.span, "", b.stmts.iter().map(stmt).collect())
}

fn let_else(l: &LetElse) -> N {
    bare("else", vec![opt(l.binding.as_ref(), id), block(&l.body)])
}

fn patfields(v: &[PatField]) -> N {
    list(v.iter().map(|p| n("patfield", p.span, "", vec![id(&p.field), opt(p.binding.as_ref(), id)])).collect())
}

fn stmt(s: &Stmt) -> N {
    let al = list(s.allows.iter().map(allow).collect());
    let mutable = |m: &bool| if *m { "var" } else { "let" };
    match &s.kind {
        StmtKind::Let { mutable: m, kw_span, name, ty: t, init, otherwise } => n(
            "let",
            s.span,
            mutable(m),
            vec![al, sp(*kw_span), id(name), ty(t), expr(init), opt(otherwise.as_ref(), let_else)],
        ),
        StmtKind::LetParts { mutable: m, kw_span, names, ty: t, init, otherwise } => n(
            "letparts",
            s.span,
            mutable(m),
            vec![al, sp(*kw_span), ids(names), ty(t), expr(init), opt(otherwise.as_ref(), let_else)],
        ),
        StmtKind::Assign { target, value, otherwise } => {
            n("assign", s.span, "", vec![al, expr(target), expr(value), opt(otherwise.as_ref(), let_else)])
        }
        StmtKind::Expr(e) => n("exprstmt", s.span, "", vec![al, expr(e)]),
        StmtKind::If { cond, then, else_ } => n(
            "if",
            s.span,
            "",
            vec![
                al,
                expr(cond),
                block(then),
                opt(else_.as_deref(), |e| match e {
                    Else::Block(b) => bare("elseblock", vec![block(b)]),
                    Else::If(st) => stmt(st),
                }),
            ],
        ),
        StmtKind::While { cond, body } => n("while", s.span, "", vec![al, expr(cond), block(body)]),
        StmtKind::For { var, start, end, body, reversed } => n(
            "for",
            s.span,
            if *reversed { "reversed" } else { "" },
            vec![al, id(var), expr(start), expr(end), block(body)],
        ),
        StmtKind::ForEach { var, parts, iter, body } => {
            n("foreach", s.span, "", vec![al, id(var), ids(parts), expr(iter), block(body)])
        }
        StmtKind::Match { scrutinee, arms, span_end } => n(
            "match",
            s.span,
            "",
            vec![
                al,
                expr(scrutinee),
                list(
                    arms.iter()
                        .map(|a| {
                            n(
                                "arm",
                                a.span,
                                "",
                                vec![
                                    id(&a.variant),
                                    list(
                                        a.also
                                            .iter()
                                            .map(|x| {
                                                bare(
                                                    "alt",
                                                    vec![
                                                        id(&x.variant),
                                                        opt(x.fields.as_deref(), patfields),
                                                        sp(x.fields_span),
                                                    ],
                                                )
                                            })
                                            .collect(),
                                    ),
                                    opt(a.fields.as_deref(), patfields),
                                    sp(a.fields_span),
                                    block(&a.body),
                                ],
                            )
                        })
                        .collect(),
                ),
                sp(*span_end),
            ],
        ),
        StmtKind::Return(v) => n("return", s.span, "", vec![al, opt(v.as_ref(), expr)]),
        StmtKind::Break => n("break", s.span, "", vec![al]),
        StmtKind::Continue => n("continue", s.span, "", vec![al]),
    }
}

fn args(v: &[Arg]) -> N {
    list(v.iter().map(|a| bare("arg", vec![opt(a.name.as_ref(), id), expr(&a.value)])).collect())
}

fn expr(e: &Expr) -> N {
    let s = e.span;
    match &e.kind {
        ExprKind::Int(v) => n("int", s, v.to_string(), Vec::new()),
        ExprKind::Float(v, unit) => n("float", s, anvil_front::ir::format_f64(*v), vec![opt(unit.as_ref(), unit_expr)]),
        ExprKind::Bool(b) => n("bool", s, b.to_string(), Vec::new()),
        ExprKind::Str(v) => n("str", s, v, Vec::new()),
        ExprKind::Bytes(b) => n("bytes", s, hex(b), Vec::new()),
        ExprKind::Name(i) => n("name", s, "", vec![id(i)]),
        ExprKind::Result => n("result", s, "", Vec::new()),
        ExprKind::Field(r, f) => n("field", s, "", vec![expr(r), id(f)]),
        ExprKind::Call { callee, args: a } => n("call", s, "", vec![id(callee), args(a)]),
        ExprKind::Method { receiver, method, args: a } => n("method", s, "", vec![expr(receiver), id(method), args(a)]),
        ExprKind::Index(a, b) => n("index", s, "", vec![expr(a), expr(b)]),
        ExprKind::Slice(a, b, c) => n("slice", s, "", vec![expr(a), expr(b), expr(c)]),
        ExprKind::Array(v) => n("arraylit", s, "", v.iter().map(expr).collect()),
        ExprKind::Tuple(v) => n("tuplelit", s, "", v.iter().map(expr).collect()),
        ExprKind::MapLit(v) => n("map", s, "", v.iter().map(|(k, x)| bare("entry", vec![expr(k), expr(x)])).collect()),
        ExprKind::Interp(parts) => n(
            "interp",
            s,
            "",
            parts
                .iter()
                .map(|p| match p {
                    InterpPart::Lit(t) => n("lit", Span::new(0, 0), t, Vec::new()),
                    InterpPart::Expr(x) => expr(x),
                })
                .collect(),
        ),
        ExprKind::Try(x) => n("try", s, "", vec![expr(x)]),
        ExprKind::StructLit { name, fields: f } => n(
            "structlit",
            s,
            "",
            vec![id(name), list(f.iter().map(|(k, v)| bare("fieldinit", vec![id(k), expr(v)])).collect())],
        ),
        ExprKind::Unary(op, x) => {
            let o = match op {
                UnOp::Neg => "-",
                UnOp::Not => "!",
                UnOp::BitNot => "~",
            };
            n("unary", s, o, vec![expr(x)])
        }
        ExprKind::Binary(op, l, r) => n("binary", s, op.text(), vec![expr(l), expr(r)]),
        ExprKind::Paren(x) => n("paren", s, "", vec![expr(x)]),
        ExprKind::If(c, a, b) => n("ifvalue", s, "", vec![expr(c), expr(a), expr(b)]),
        ExprKind::Lambda(f) => n("lambda", s, "", vec![fn_decl(f)]),
    }
}

/// `\`, line breaks, tabs and control characters as escapes, so a text stays on its line.
fn escaped(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 32 || c as u32 == 127 => write!(out, "\\x{:02x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out
}

fn print_node(x: &N, depth: usize, out: &mut String) {
    writeln!(out, "{}{} {} {} {}", "  ".repeat(depth), x.kind, x.span.start, x.span.end, escaped(&x.text)).unwrap();
    for k in &x.kids {
        print_node(k, depth + 1, out);
    }
}

/// What the compiler's front gives for `text` up to the syntax tree, as parsedump.anv prints its own.
fn parse_dump(text: &str) -> String {
    let mut out = String::new();
    match lexer::lex_all(text) {
        Ok(tokens) => {
            let (file, errors) = anvil_front::parser::parse(tokens);
            out.push_str("tree\n");
            print_node(&bare("file", file.items.iter().map(item).collect()), 0, &mut out);
            out.push_str("errors\n");
            dump_errors(&errors, &mut out);
        }
        Err(errors) => dump_errors(&errors, &mut out),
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

/// Seeded text of 1 to `most` of the pieces with `between` between them, so a failure names a case
/// that comes back.
fn generated(pieces: &[&str], seed: u64, count: usize, most: usize, between: &str) -> Vec<String> {
    let mut x = seed;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n
    };
    let mut cases = Vec::new();
    for _ in 0..count {
        let mut s = String::new();
        for k in 0..1 + next(most) {
            if k > 0 {
                s.push_str(between);
            }
            s.push_str(pieces[next(pieces.len())]);
        }
        cases.push(s);
    }
    cases
}

/// Texts for the parser: items, whole and broken, and statements in the body of a `main`, in turn.
fn parse_cases() -> Vec<String> {
    let items = generated(PARSE_PIECES, 17, 2000, 8, "\n");
    let stmts = generated(STMT_PIECES, 29, 2000, 10, " ");
    items.into_iter().zip(stmts).flat_map(|(i, s)| [i, format!("fn main() {{\n{s}\n}}\n")]).collect()
}

/// Pieces that lexing treats specially, so that every token and every error of the lexer is
/// reached.
const LEX_PIECES: &[&str] = &[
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

/// Pieces of programs, whole and broken, so that every rule and every error of the parser is
/// reached, recovery included.
const PARSE_PIECES: &[&str] = &[
    " ",
    "\n",
    "fn f(",
    "fn g(x: i64) -> i64 { return x; }\n",
    "fn S.m(self",
    "fn S[T].m[U](self, u: U)",
    "x: i64",
    "xs: [str]",
    "p: (i64, f64[m/s])",
    "f: fn(i64) -> bool uses io, fs noalloc",
    "g: fn() uses io, x: i64",
    ")",
    ") -> i64",
    ") -> fn(i64) -> i64",
    " uses io",
    " noalloc",
    " requires x > 0",
    " ensures result >= 0",
    " steps 10 * x",
    " allocs 0",
    " {",
    "}",
    "}\n",
    "let a: i64 = ",
    "var b: [i64] = []",
    "let (a, b): (i64, str) = t",
    "let c: i64 = o else why { return 0; }",
    "let d i64 = 1",
    "x = y else { }",
    "1 + 2 * 3",
    "a < b == c < d",
    "a < b < c",
    "a == b < c",
    "i + 1 >> 2",
    "1 << n - 1",
    "-1.abs()",
    "- 2.5.floor()",
    "!ok && ~m | k & 3 ^ 4",
    "f(a: 1, b: 2)",
    "s.m(1).n",
    "t.0.1",
    "xs[1..n]",
    "xs[i]?",
    "[1, 2]",
    "[1: \"a\", 2: \"b\"]",
    "[:]",
    "[1: 2, 3]",
    "S { a: 1, b: x }",
    "(1, 2)",
    "(x)",
    "if c { 1 } else { 2 }",
    "if c { 1 } else if d { 2 } else { 3 }",
    "if c { 1 }",
    "fn(v: i64) -> i64 { return v; }",
    "fn(v: i64) requires v > 0 { }",
    "\"a{x + 1}b\"",
    "\"{x y}\"",
    "\"{)}\"",
    "b\"\\x00\"",
    "1.5[m/s^2]",
    "2.0[1/s]",
    "2.0[m^0]",
    "1e20",
    "result",
    "self",
    ";",
    ";\n",
    ",",
    ":",
    ".",
    "=>",
    "|",
    "if x > 0 { return; } else { break; }\n",
    "while i < n { i = i + 1; continue; }\n",
    "for i in 0..n { }\n",
    "for i in (0..n).reversed() { }\n",
    "for (a, b) in pairs { }\n",
    "for (a, b) in 0..3 { }\n",
    "for (a, b) in (0..3).reversed() { }\n",
    "for x in (xs).reversed() { }\n",
    "match s { Circle(radius) => { } Rect(width, height: h) | Square(width: _) => { } Empty => { } }\n",
    "match s { Circle(r) { } }\n",
    "match s {",
    "allow mutants \"why\" ",
    "allow mutants at 25 \"a\" \"b\" ",
    "allow untested \"why\"\n",
    "allow untested at 3 \"x\" ",
    "allow mutants at 0 \"x\" ",
    "allow mutants ",
    "pub ",
    "pub fn h() { }\n",
    "pub struct S { a: i64, result: str }\n",
    "struct T[K: key + text] { k: K }\n",
    "struct U[] { }\n",
    "enum E { A, B(x: i64), }\n",
    "enum F { }\n",
    "enum G { A(i64) }\n",
    "pub enum H[T] { V(t: T) }\n",
    "import a.b.{c, D};\n",
    "import a.{};\n",
    "import a;\n",
    "const C: i64 = 1;\n",
    "allow mutants \"k\" pub const K: str = \"k\";\n",
    "allow untested \"k\" const L: i64 = 2;\n",
    "unit m;\n",
    "pub unit N = kg*m/s^2;\n",
    "unit Hz = 1/s;\n",
    "unit q = m^65;\n",
    "test \"t\" { assert(true); }\n",
    "test \"p\" for all n: i64 in 0..10, xs: [i64] uses io { }\n",
    "test \"q\" for each n: i64 { }\n",
    "test t { }\n",
    "sample fn make() -> S { }\n",
    "pub sample fn mk() -> S { }\n",
    "extern \"lib.c\" fn c_add(a: i64, b: i64) -> i64 noalloc;\n",
    "extern fn c_x() requires true;\n",
    "extern 5",
    "interface I { fn area(self) -> f64; fn m(self, x: i64) uses io noalloc; }\n",
    "interface J { fn g[T](self); }\n",
    "interface K { x }\n",
    "fn k(self) { }\n",
    "fn unit() { }\n",
    "let match: i64 = 1;",
    "let x: i64 = result;",
    "fn r() steps 1 requires true { }\n",
    "fn s() steps 1 steps 2 { }\n",
    "fn t() ensures true requires true { }\n",
    "x;",
    "f(x)",
    "return",
    "return x;",
    "#",
    "\"unclosed",
    "1 2",
    "struct W { f: fn() uses io, n: i64 }\n",
    "fn extern() { }\n",
];

/// Statements and pieces of them, for the body of a function: every statement, expression and
/// error that only a body reaches.
const STMT_PIECES: &[&str] = &[
    "let a: i64 = 1;",
    "var b: [i64] = [1, 2, 3];",
    "let (p, q): (i64, str) = pair;",
    "var (p, q): (i64, str) = pair else e { return; };",
    "let c: i64 = maybe else { return 0; };",
    "let d i64 = 1;",
    "let (p q): (i64, i64) = t;",
    "let (p, q) = t;",
    "let result: i64 = 1;",
    "let unit: i64 = 1;",
    "x = y + 1;",
    "x = f() else why { panic(why); };",
    "xs[i] = 2;",
    "s.f = 3;",
    "f(x);",
    "f(a: 1, b: \"two\", c: [1: 2]);",
    "s.m(1).n.o(p: 2);",
    "a < b == c < d;",
    "a < b < c;",
    "a == b < c;",
    "a < b == c;",
    "a != b != c;",
    "a < b < c < d < e;",
    "i + 1 >> 2;",
    "1 << n - 1;",
    "(i + 1) >> (n - 1);",
    "-1.abs();",
    "- 1.abs();",
    "-2.5.floor();",
    "-x.abs();",
    "!ok && ~m | k & 3 ^ 4 || z;",
    "t.0.1;",
    "xs[1..n];",
    "xs[i]?;",
    "[1, 2];",
    "[1: \"a\", 2: \"b\"];",
    "[:];",
    "[1: 2, 3];",
    "[];",
    "S { a: 1, b: x };",
    "S { a: 1, };",
    "(1, 2, 3);",
    "(x);",
    "();",
    "let v: i64 = if c { 1 } else { 2 };",
    "let v: i64 = if c { 1 } else if d { 2 } else { 3 };",
    "let v: i64 = if c { 1 };",
    "let g: fn(i64) -> i64 = fn(v: i64) -> i64 { return v; };",
    "let h: fn() = fn() requires true { };",
    "let k: fn() uses io = fn() uses io noalloc { };",
    "print(\"a{x + 1}b\");",
    "print(\"{x y}\");",
    "print(\"{f(\"in\")}\");",
    "print(\"{)}\");",
    "print(\"{s.0}\");",
    "let m: f64[m/s] = 1.5[m/s];",
    "let n: f64 = 2.0[1/s];",
    "let o: f64 = 2.0[m^0];",
    "let p: f64 = 1e20 + 1.5e-7;",
    "ensures result;",
    "return;",
    "return x;",
    "return",
    "break;",
    "continue;",
    "break",
    "if x > 0 { return; } else { break; }",
    "if x > 0 { } else if y { } else { }",
    "if S { a: 1 } { }",
    "while i < n { i = i + 1; }",
    "while { }",
    "for i in 0..n { }",
    "for i in 0..n >> 1 { }",
    "for i in (0..n).reversed() { }",
    "for i in (0..n).sorted() { }",
    "for i in (0..(n)).reversed() { }",
    "for (a, b) in pairs { }",
    "for (a, b) in 0..3 { }",
    "for (a, b) in (0..3).reversed() { }",
    "for x in (xs).reversed() { }",
    "for x xs { }",
    "match s { Circle(radius) => { } Rect(width, height: h) | Square(width: _) => { } Empty => { } }",
    "match s { Circle(r) { } }",
    "match s { A => { }",
    "match s { 1 => { } }",
    "match s { A(x: 1) => { } }",
    "allow mutants \"why\" x = 1;",
    "allow mutants at 9 \"a\" \"b\" x = 1;",
    "allow untested \"why\" x = 1;",
    "allow untested at 3 \"x\" x = 1;",
    "allow mutants at 0 \"x\" x = 1;",
    "allow mutants x = 1;",
    "a < b == c == d;",
    "let m: i64 = [1, 2: 3];",
    "let t: (fn() uses io, i64) = p;",
    "let u: (fn() uses io, fs, i64) = p;",
    "let extern: i64 = 1;",
    "let noalloc: i64 = 1;",
    "let uses: i64 = 1;",
    "let interface: i64 = 1;",
    "let const: i64 = 1;",
    "let import: i64 = 1;",
    "let pub: i64 = 1;",
    "let true: i64 = 1;",
    "let allow: i64 = 1;",
    "let test: i64 = 1;",
    "let self: i64 = 1;",
    "let requires: i64 = 1;",
    "let while: i64 = 1;",
    "{",
    "}",
    ";",
    "=",
    ",",
    "x",
    "1",
    "#",
    "fn",
    "f(",
    "(",
    "[",
    "let",
];

fn tests_of(stem: &str, dump: fn(&str) -> String, cases: Vec<String>) {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let work = std::env::temp_dir().join(format!("anvil-selfhost-{stem}-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    for (n, text) in cases.iter().enumerate() {
        let p = work.join(format!("case{n:04}.anv"));
        std::fs::write(&p, text).unwrap();
        files.push(p);
    }
    let mut expected = Vec::new();
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let shown = p.strip_prefix(&r).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let want = format!("== {shown}\n{}", dump(&text));
        expected.push((shown, text, want));
    }
    // The native build does everything; the interpreter, the reference, the selfhost sources and
    // the first generated cases (all of it takes it minutes).
    let driver = format!("selfhost/{stem}.anv");
    let exe = work.join(format!("{stem}{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["build", &driver, "-o"])
        .arg(&exe)
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(built.status.success(), "{driver} does not build: {}", String::from_utf8_lossy(&built.stderr));
    let native = run(&work, &expected, Command::new(&exe).current_dir(&r));
    let few: Vec<_> = expected
        .iter()
        .filter(|e| e.0.starts_with("selfhost/") || e.0.contains("case00") || e.0.contains("case01"))
        .cloned()
        .collect();
    assert!(few.len() > 200);
    let interpreted =
        run(&work, &few, Command::new(env!("CARGO_BIN_EXE_anvil")).args(["run", &driver, "--"]).current_dir(&r));
    std::fs::remove_dir_all(&work).ok();
    compare(&expected, &native, &format!("{driver}'s native build"));
    compare(&few, &interpreted, &format!("{driver} interpreted"));
}

#[test]
fn the_lexer_written_in_anvil_lexes_as_the_compiler_does() {
    tests_of("lexdump", lex_dump, generated(LEX_PIECES, 17, 4000, 24, ""));
}

#[test]
fn the_parser_written_in_anvil_parses_as_the_compiler_does() {
    tests_of("parsedump", parse_dump, parse_cases());
}

#[test]
fn the_formatter_written_in_anvil_formats_as_the_compiler_does() {
    tests_of("fmtdump", fmt_dump, fmt_cases());
}

/// What the compiler's formatter gives for `text`, as fmtdump.anv prints its own: the formatted
/// text a line each, or why it cannot be formatted; then, for a file that parses, its layout check.
fn fmt_dump(text: &str) -> String {
    let src = SourceFile::new("case.anv", text);
    let mut out = String::new();
    match anvil_front::fmt::format(&src) {
        Ok(f) => {
            writeln!(out, "formatted {}", f.len()).unwrap();
            let lines: Vec<&str> = f.split('\n').collect();
            for l in &lines[..lines.len() - 1] {
                writeln!(out, "| {l}").unwrap();
            }
        }
        Err(d) => {
            out.push_str("unformatted\n");
            dump_errors(&[d], &mut out);
        }
    }
    if let Ok(file) = anvil_front::parse(&src) {
        match anvil_front::fmt::check_layout(&src, &file) {
            None => out.push_str("layout ok\n"),
            Some(d) => {
                out.push_str("layout\n");
                dump_errors(&[d], &mut out);
            }
        }
    }
    out
}

/// Programs written to reach what the layout does rarely: each is formatted as it is.
const FMT_CASES: &[&str] = &[
    "/// doc\nallow untested \"x\"\n// between\nfn f() {}\n",
    "allow untested \"x\"\n// doc\n// more\nallow mutants \"y\"\npub fn f() {}\n",
    "import b.{z, A, a};\nimport a.{\n    x,\n    y,\n};\n\nfn main() {}\n",
    "fn f(x: (i64)) -> i64 {\n    return x;\n}\n",
    "fn f() -> fn(i64) -> i64 uses io {\n    return g;\n}\n",
    "fn f() -> (fn(i64) -> i64) {\n    return g;\n}\n",
    "fn main() {\n    let g: fn(i64) -> i64 = fn(x: i64) -> i64 {\n        // inside\n        return x; // after\n    };\n}\n",
    "fn main() {\n    match s {\n        A => { return 1; }\n        B => {\n            // why\n            return 2;\n        }\n        C(x: y) | D(x: y) => { f(averyveryveryveryveryveryveryveryveryverylongname, anotherveryveryveryverylongname); }\n    }\n}\n",
    "fn f(alpha_parameter: i64, beta_parameter: i64, gamma_parameter: i64, delta_parameter: i64) -> i64 {\n    return 1;\n}\n",
    "extern \"lib.c\" fn c_function_with_long_name(alpha_parameter: i64, beta_parameter: i64, gamma: i64) -> i64 noalloc;\n",
    "fn main() {\n    let value: i64 = something_long(first_argument_name: 1, second_argument_name: 2, third: 3) else why {\n        return;\n    };\n}\n",
    "fn main() {\n    if ready && same(first_argument_name: 1, second_argument_name: 2, third_argument: 3, x: 4) {\n        go();\n    }\n}\n",
    "fn main() {\n    while ready && same(first_argument_name: 1, second_argument_name: 2, third_argument: 3, x: 4) {\n        go();\n    }\n}\n",
    "fn main() {\n    out = out + hunk_text(first_argument_name: 1, second_argument_name: 2, third_argument: 3);\n}\n",
    "fn main() {\n    return Ok(Table { first_field_name: 1, second_field_name: 2, third_field_name: 3, more: 4 });\n}\n",
    "fn main() {\n    let m: Map[str, i64] = [\"first key here\": 1, \"second key here\": 2, \"third key here\": 3, \"x\": 4];\n}\n",
    "fn main() {\n    let t: (i64, i64, i64) = (first_long_value_name, second_long_value_name, third_long_value_name_x);\n}\n",
    "fn main() {\n    let v: i64 = f(x)?;\n    g(first_argument_name_long, second_argument_name_long, third_argument_name_long)?;\n}\n",
    "fn f(x: i64) -> i64\n    requires x > 0\n    ensures result > 0\n    steps 10\n    allocs 0\n{\n    return x;\n}\n",
    "test \"p\" for all n: i64 in 0..10, xs: [i64] uses io, fs {\n}\n",
    "unit m;\nunit s;\nunit N = kg * m / s ^ 2;\nconst A: i64 = 1;\nconst B: f64[m / s] = 2.0[m / s];\n",
    "struct S[T: ordered + text] {\n    // first\n    a: T, // trailing\n\n\n    b: i64,\n}\n",
    "enum E {\n    A,\n    // b\n    B(x: i64, y: str),\n}\n\ninterface I {\n    fn area(self) -> f64;\n}\n\ninterface J {\n}\n",
    "fn main() {\n    let x: i64 = 1 +\n        // inside\n        2;\n}\n",
    "fn main() {\n    let x: i64 = if a { 1 } else if b { 2 } else { 3 };\n    let y: i64 = -a.abs() + !b - ~c;\n}\n",
    "fn main() {\n    for (a, b) in pairs { }\n    for i in (0..n).reversed() { }\n    for i in 0..n { }\n}\n",
    "fn main() {}",
    "fn main() {}  \n",
    "fn main() {\r\n}\r\n",
    "\n\n\nfn main() {\n\n\n    let x: i64 = 1;\n\n\n    x = 2;\n\n}\n\n\n",
    "// only a comment\n",
    "",
    "fn S.m(self, x: i64) -> i64 {\n    return x;\n}\nfn S[T].n[U](self, u: U) {}\nsample fn make() -> S {\n    return S {};\n}\n",
    // At the width exactly: an arm of 100 columns, a signature of one parameter, a condition.
    "fn main() {\n    match s {\n        A => { return f(xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx); }\n        B => {}\n    }\n}\n",
    "fn f(pppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppp: i64) -> i64 {\n    return 1;\n}\n",
    // Over the width, one parameter still stays on the line.
    "fn f(pppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppppp: i64) -> i64 {\n    return 1;\n}\n",
    "fn main() {\n    if ready && same(first: 1, second: 2, tttttttttttttttttttttttttttttttttttttttttttttttttttt: 3) {\n        go();\n    }\n}\n",
    // A doc comment touching its `allow`.
    "allow untested \"x\"// doc\nfn f() {}\n",
];

/// Texts for the formatter: programs written for it, every text the parser is tried on, and the
/// repository's programs with their layout disturbed (lines joined or split, blank lines, comments
/// in and out of place, indents lost), seeded.
fn fmt_cases() -> Vec<String> {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests/programs", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let texts: Vec<String> = files.iter().map(|p| std::fs::read_to_string(p).unwrap()).collect();
    let mut cases: Vec<String> = FMT_CASES.iter().map(|c| c.to_string()).collect();
    cases.extend(parse_cases().into_iter().take(1500));
    let mut x: u64 = 41;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n.max(1)
    };
    while cases.len() < 4000 {
        let mut t = texts[next(texts.len())].clone();
        for _ in 0..1 + next(4) {
            let breaks: Vec<usize> = t.match_indices('\n').map(|(i, _)| i).collect();
            if breaks.is_empty() {
                break;
            }
            let at = breaks[next(breaks.len())];
            let indent = t[at + 1..].len() - t[at + 1..].trim_start_matches(' ').len();
            match next(9) {
                // A line joined to the next.
                0 | 1 => t.replace_range(at..at + 1 + indent, " "),
                2 => t.insert_str(at, "\n\n\n"),
                3 => t.insert_str(at + 1, "// note\n"),
                4 => t.insert_str(at, " // after"),
                5 => t.replace_range(at + 1..at + 1 + indent, ""),
                6 => t.insert_str(at, "  "),
                7 => {
                    // A comment inside whatever the line holds.
                    let line_end = t[at + 1..].find('\n').map_or(t.len(), |n| at + 1 + n);
                    if let Some(sp) = t[at + 1 + indent..line_end].find(' ') {
                        t.insert_str(at + 1 + indent + sp, " // inside\n");
                    }
                }
                _ => t = t.replace('\n', "\r\n"),
            }
        }
        cases.push(t);
    }
    cases
}

/// Runs `how` on a list of the files of `expected`, giving what it printed.
fn run(work: &Path, expected: &[(String, String, String)], how: &mut Command) -> String {
    let list: String = expected.iter().map(|e| format!("{}\n", e.0)).collect();
    let list_path = work.join("files.txt");
    std::fs::write(&list_path, &list).unwrap();
    let out = how.arg(&list_path).output().unwrap();
    assert!(out.status.success(), "the selfhost program failed: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8(out.stdout).unwrap()
}

/// One block a file, each starting `== PATH`; the first that differs is the one shown.
fn compare(expected: &[(String, String, String)], actual: &str, by: &str) {
    let mut blocks = actual.split_inclusive('\n').fold(Vec::<String>::new(), |mut v, line| {
        if line.starts_with("== ") || v.is_empty() {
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
                "{shown} differs in {by}; its text: {text:?}\nfirst difference at line {}:\n  compiler: {:?}\n  anvil:    {:?}\n\ncompiler's whole dump:\n{want}\nanvil's:\n{got}",
                first + 1,
                want.lines().nth(first),
                got.lines().nth(first),
            );
        }
    }
    assert_eq!(blocks.len(), expected.len(), "{by} printed more files than it was given");
}

/// Why a module cannot be read, in the words checkdump.anv gives for each `FileError`.
fn read_why(e: &std::io::Error) -> String {
    use std::io::ErrorKind::*;
    match e.kind() {
        NotFound => "not found",
        IsADirectory => "is a directory",
        NotADirectory => "a part of the path is not a directory",
        PermissionDenied => "permission denied",
        InvalidData => "not UTF-8 text",
        _ => "cannot be read",
    }
    .to_string()
}

/// What the compiler says of the program rooted at `shown` before checking its types, as
/// checkdump.anv prints its own: the errors as `anvil check` writes them, or the files in the
/// order they would be checked.
fn check_dump(shown: &str, text: &str) -> String {
    let r = root();
    let src = SourceFile::new(shown, text);
    let load = |name: &str| std::fs::read_to_string(r.join(name)).map_err(|e| read_why(&e));
    match anvil_front::read_program(&src, &load) {
        (_, Ok(order)) => {
            let named: Vec<String> = order.iter().map(|(file, name)| format!("{file} as `{name}`")).collect();
            format!("to the checker: {}\n", named.join(", "))
        }
        (sources, Err(diags)) => anvil_ops::errors_text(&sources, &diags),
    }
}

/// What goes in the files of the generated programs: whole items, and functions whose doc
/// examples are each one expression (after `//` with no space, between Unicode spaces, above
/// `allow` lines, with a comment after it, or not a doc for a blank line between).
const CHECK_WHOLE: &[&str] = &[
    "fn whole(n: i64) -> i64 {\n    return n + 1;\n}\n",
    "// Doubles.\n// example: twice(2) == 4\nfn twice(n: i64) -> i64 {\n    return n * 2;\n}\n",
    "//example: 1 == 1\nfn tight() {}\n",
    "// example:\u{3000}1 == 1\u{a0}\nfn wide() {}\n",
    "// example: 1 == 1\nallow untested \"a reason\"\nfn allowed() {}\n",
    "// example: x\n\nfn apart() {}\n",
    "// example: P { a: 1 }.a == 1\nfn literal() {}\n",
    "// Of a point.\n// example: P { a: 2 }.get() == 2\nfn P.get(self) -> i64 {\n    return self.a;\n}\n",
    "struct P {\n    a: i64,\n}\n",
    "// example: 1 == 1 // and a comment\nfn commented() {}\n",
    "// example: \"{x}\" == \"\"\nfn braced() {}\n",
    "fn main() {}\n",
];

/// Pieces with an error: broken items, and examples that are none, two expressions, or do not
/// lex or parse, also above `allow` lines, in CRLF, indented, or on a method.
const CHECK_BROKEN: &[&str] = &[
    "// example:\nfn none() {}\n",
    "// example:\n// example:\n// example: 1 2\n// example:\nfn many() {}\n",
    "// example:   \nfn spaces() {}\n",
    "// example: 1 2\nfn two() {}\n",
    "// example: \"open\nfn unclosed() {}\n",
    "// example: a +\nfn half() {}\n",
    "// example:\u{3000}\nfn wide_none() {}\n",
    "// example:\nallow untested \"a reason\"\nallow mutants \"another\"\nfn allowed_twice() {}\n",
    "// example: 1 == 1\r\n// example:\r\nfn crlf() {}\r\n",
    "    // example:\nfn indented() {}\n",
    "// Of a point.\n// example:\nfn P.size(self) -> i64 {\n    return self.a;\n}\n",
    "// example: \"{\" == \"\"\nfn brace_error() {}\n",
    "// example: 1 == 1;\nfn semi() {}\n",
    "// example: é\nfn accent() {}\n",
    "fn broken( {\n}\n",
    "struct S { a i64 }\n",
    "fn x() {\n    let = 1;\n}\n",
    "@\n",
    "fn f() {\n    let s: str = \"{\";\n}\n",
];

/// Generated programs of up to five files in two directories, importing each other, the standard
/// library, and modules that are not there; each program's root is `main.anv` in its own directory.
fn check_programs(work: &Path, count: usize) -> Vec<PathBuf> {
    let mut x: u64 = 53;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n.max(1)
    };
    // Imports of files further down (there, so most programs are read whole), and one time in
    // six one that is not there or goes back up, making a cycle.
    let main = ["a", "b", "lib.c", "lib.d", "std.list"];
    let a = ["b", "lib.c", "lib.d", "std.math"];
    let b = ["lib.c", "lib.d", "std.set"];
    let c = ["d", "std.text"];
    let d = ["std.heap", "std.expect"];
    let top_bad = ["std.lists", "std.math.deep", "nope", "lib.nope", "main", "a", "b"];
    let below_bad = ["a", "e", "c", "d"];
    let mut roots = Vec::new();
    for k in 0..count {
        let dir = work.join(format!("p{k:04}"));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        for (file, good, bad) in [
            ("main.anv", &main[..], &top_bad[..]),
            ("a.anv", &a[..], &top_bad[..]),
            ("b.anv", &b[..], &top_bad[..]),
            ("lib/c.anv", &c[..], &below_bad[..]),
            ("lib/d.anv", &d[..], &below_bad[..]),
        ] {
            if file != "main.anv" && next(8) == 0 {
                continue;
            }
            let mut text = String::new();
            for _ in 0..next(4) {
                let module = if next(6) == 0 { bad[next(bad.len())] } else { good[next(good.len())] };
                text.push_str(&format!("import {module}.{{thing}};\n"));
            }
            // Mostly whole files, so most programs reach the imports they make.
            for _ in 0..next(6) {
                let piece = if next(8) == 0 {
                    CHECK_BROKEN[next(CHECK_BROKEN.len())]
                } else {
                    CHECK_WHOLE[next(CHECK_WHOLE.len())]
                };
                text.push_str(piece);
            }
            std::fs::write(dir.join(file), text).unwrap();
        }
        roots.push(dir.join("main.anv"));
    }
    roots
}

#[test]
fn the_checks_before_types_written_in_anvil_say_what_the_compiler_does() {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let work = std::env::temp_dir().join(format!("anvil-selfhost-check-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    files.extend(check_programs(&work, 800));
    let mut expected = Vec::new();
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let shown = p.strip_prefix(&r).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let want = format!("== {shown}\n{}", check_dump(&shown, &text));
        expected.push((shown, text, want));
    }
    // Most generated programs must get past their imports, and many must not.
    let generated = &expected[expected.len() - 800..];
    let reached = generated.iter().filter(|e| e.2.contains("to the checker: ")).count();
    let two_deep = generated.iter().filter(|e| e.2.contains("as `lib.c`") || e.2.contains("as `lib.d`")).count();
    let cycles = generated.iter().filter(|e| e.2.contains("error[E0605]")).count();
    let missing = generated.iter().filter(|e| e.2.contains("error[E0601]")).count();
    let examples = generated.iter().filter(|e| e.2.contains("example")).count();
    let more = generated.iter().filter(|e| e.2.contains("... and ")).count();
    assert!(
        reached > 100 && two_deep > 50 && cycles > 50 && missing > 100 && examples > 100 && more > 10,
        "the generated programs reach too little: {reached} reach the checker, {two_deep} with modules two \
         deep, {cycles} cycles, {missing} missing modules, {examples} examples, {more} repeated errors"
    );
    let driver = "selfhost/checkdump.anv";
    let exe = work.join(format!("checkdump{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["build", driver, "-o"])
        .arg(&exe)
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(built.status.success(), "{driver} does not build: {}", String::from_utf8_lossy(&built.stderr));
    let run_with = |list: &[(String, String, String)], how: &mut Command| -> String {
        let text: String = list.iter().map(|e| format!("{}\n", e.0)).collect();
        let list_path = work.join("files.txt");
        std::fs::write(&list_path, &text).unwrap();
        let out = how.arg(&list_path).arg("crates/anvil_front/std/").output().unwrap();
        assert!(out.status.success(), "{driver} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let native = run_with(&expected, Command::new(&exe).current_dir(&r));
    let few: Vec<_> = expected
        .iter()
        .filter(|e| e.0.starts_with("selfhost/") || e.0.starts_with("tests/errors/E06") || e.0.contains("/p00"))
        .cloned()
        .collect();
    assert!(few.len() > 100);
    let interpreted =
        run_with(&few, Command::new(env!("CARGO_BIN_EXE_anvil")).args(["run", driver, "--"]).current_dir(&r));
    std::fs::remove_dir_all(&work).ok();
    compare(&expected, &native, &format!("{driver}'s native build"));
    compare(&few, &interpreted, &format!("{driver} interpreted"));
}

/// What the compiler says of the declarations of the program rooted at `shown`, as
/// declaredump.anv prints its own: the errors that stop reading it; or the errors of its
/// declarations as `anvil check` writes them, each fix's edits, and what each module declares
/// (generic items and interfaces too, and the instances of generic types made), in the order the
/// modules are checked.
fn declare_dump(shown: &str, text: &str) -> String {
    let r = root();
    let src = SourceFile::new(shown, text);
    let load = |name: &str| std::fs::read_to_string(r.join(name)).map_err(|e| read_why(&e));
    let order = match anvil_front::read_program(&src, &load) {
        (_, Ok(order)) => order,
        (sources, Err(diags)) => return anvil_ops::errors_text(&sources, &diags),
    };
    let (sources, declared) = anvil_front::declare_program(&src, &load);
    let d = declared.expect("a program that was read is declared");
    let mut out = anvil_ops::errors_text(&sources, &d.diags);
    for (i, e) in d.diags.iter().enumerate() {
        for f in &e.fixes {
            for x in &f.edits {
                writeln!(out, "fix {i} {} {} {} {}", e.code, x.span.start, x.span.end, escaped(&x.text)).unwrap();
            }
        }
    }
    for ((file, name), lines) in order.iter().zip(&d.modules) {
        writeln!(out, "module {file} as `{name}`").unwrap();
        for l in lines {
            writeln!(out, "  {}", escaped(l)).unwrap();
        }
    }
    out
}

/// Whole declarations for the generated programs: units and aliases, structs, enums, tuples,
/// maps, functions and methods of every signature, constants of every operator, an extern;
/// interfaces, generic structs, enums, functions and methods, and types that meet interfaces.
const DECL_WHOLE: &[&str] = &[
    "pub unit m;\n",
    "unit s;\n",
    "pub unit kg;\n",
    "pub unit N = kg*m/s^2;\n",
    "unit hz = 1/s;\n",
    "pub struct Point {\n    x: f64[m],\n    y: f64[m],\n}\n",
    "struct Hidden {\n    n: i64,\n}\n",
    "pub enum Shape {\n    Circle(r: f64[m]),\n    Box(p: Point, q: Point),\n    Empty,\n}\n",
    "pub struct Pair {\n    both: (i64, str),\n    named: Map[(str, i64), [Point]],\n}\n",
    "pub fn area(s: Shape) -> f64[m^2] {}\n",
    "fn Point.norm(self) -> f64[m] {}\n",
    "pub fn Shape.grow(self, by: f64) -> Shape {}\n",
    "pub fn run(f: fn(i64) -> bool uses io, g: fn() -> fn(i64)) -> Option[Result[i64, FileError]] uses io, fs noalloc {}\n",
    "pub const LIMIT: i64 = ((10 * 4) - (7 % 3)) << 2;\n",
    "const HALF: f64 = 1.0 / 2.0;\n",
    "pub const SPEED: f64[m/s] = 3.0[m] / 1.5[s];\n",
    "pub const NAME: str = \"ab\" + \"c\\n\";\n",
    "const ON: bool = (LIMIT > 3 && !false) || NAME < \"x\";\n",
    "pub const NEG: i64 = -LIMIT + ~0;\n",
    "extern fn atan2(y: f64, x: f64) -> f64 noalloc;\n",
    "fn keyed(m: Map[bytes, Map[i64, str]], t: (i64, (str, bytes))) -> [[f64[hz]]] {}\n",
    "allow mutants \"kept\"\npub const KEPT: i64 = 1;\n",
    "pub fn Point.x2(self) -> f64[m] {}\n",
    "const SHIFTED: i64 = (LIMIT >> 1) & (LIMIT | 6);\n",
    "const WIDE: f64[kg*m] = 2.0[kg] * 3.0[m] - 1.0[m*kg];\n",
    "pub interface Area {\n    fn area(self) -> f64[m^2];\n    fn named(self, prefix: str) -> str uses io;\n}\n",
    "interface Sized {\n    fn size(self) -> i64 noalloc;\n}\n",
    "pub interface Scales {\n    fn scale(self, by: f64) -> Self;\n}\n",
    "pub struct Stack[T] {\n    items: [T],\n}\n",
    "pub fn Stack[T].push(self, x: T) -> Stack[T] {}\n",
    "pub fn Stack[T].top(self) -> Option[T] {}\n",
    "pub enum Tree[K: ordered, V] {\n    Leaf,\n    Node(key: K, value: V, kids: [Tree[K, V]]),\n}\n",
    "pub fn largest[T: ordered](xs: [T]) -> Option[T] {}\n",
    "fn keyed_by[K: key, V: text](m: Map[K, V], show: fn(V) -> str) -> [(K, V)] {}\n",
    "pub fn total[T: Area](xs: [T]) -> f64[m^2] {}\n",
    "pub struct Circle {\n    r: f64[m],\n}\npub fn Circle.area(self) -> f64[m^2] {}\npub fn Circle.named(self, prefix: str) -> str uses io {}\n",
    "pub struct Sorted[T: Area] {\n    items: [T],\n}\n",
    "pub struct Shapes {\n    stacked: Stack[(i64, str)],\n    tree: Tree[str, Point],\n    areas: Sorted[Circle],\n}\n",
    "pub fn Point.size(self) -> i64 noalloc {}\n",
    "pub fn count_all[T: Sized + text](xs: [T]) -> i64 {}\n",
    "struct Cell[T] {\n    value: Option[T],\n    pair: (T, i64),\n    by: Map[str, Result[T, FileError]],\n}\nstruct Cells {\n    a: Cell[str],\n    b: Cell[(i64, bool)],\n}\n",
    "pub fn Circle.scale(self, by: f64) -> Circle {}\n",
    "pub struct Scaled[T: Scales] {\n    t: T,\n}\npub fn rescale(s: Scaled[Circle]) -> Scaled[Circle] {}\n",
    "pub fn swap[A, B](p: (A, B), f: fn(A) -> B uses io) -> (B, A) uses io noalloc {}\n",
    "pub fn trees[K: ordered + key, V](t: Tree[K, V], m: Map[K, Tree[K, [V]]]) -> Stack[Tree[K, V]] {}\n",
    "pub fn Tree[K: ordered, V].depth(self) -> i64 {}\n",
    "pub fn stack_areas(s: Sorted[Circle], t: Stack[Sorted[Circle]]) -> f64[m^2] {}\n",
    "struct Keyed[K: key] {\n    k: K,\n}\nstruct KeyedUse {\n    a: Keyed[(i64, str)],\n    b: Keyed[(i64, (str, bytes))],\n}\n",
    "interface Lengthy {\n    fn length(self) -> i64;\n}\nstruct Bag[T] {\n    items: [T],\n}\nfn Bag[T].length(self) -> i64 {}\nstruct NeedsLength[L: Lengthy] {\n    l: L,\n}\nstruct Bags {\n    b: NeedsLength[Bag[str]],\n}\n",
    "interface Merges {\n    fn merge(self, other: Self) -> Self;\n}\nstruct Blend {\n    n: i64,\n}\nfn Blend.merge(self, other: Blend) -> Blend {}\nstruct NeedsMerge[M: Merges] {\n    m: M,\n}\nfn merges(n: NeedsMerge[Blend]) {}\n",
    "struct Ranks[T: ordered] {\n    t: T,\n}\nstruct RankUse {\n    a: Ranks[bytes],\n    b: Ranks[[i64]],\n    c: Ranks[(str, [f64])],\n}\n",
];

/// Declarations with errors: types holding themselves, built-in names, private types shown, unknown
/// types, units and effects, aliases of themselves, constants of every way to fail, allows, methods
/// of no type of the module, keys that cannot key a map, names declared twice; type parameters that
/// cannot be inferred, constraints unknown or not met, interfaces not met in every way, instances
/// without end, generic externs, methods with the wrong type parameters.
const DECL_BROKEN: &[&str] = &[
    "struct Loop {\n    next: Loop,\n    other: (i64, Loop),\n}\n",
    "enum Chain {\n    More(next: Option[Chain]),\n    End,\n}\n",
    "struct Map {\n    a: i64,\n}\n",
    "fn print(x: i64) {}\n",
    "pub fn leak(h: Hidden) -> [Hidden] {}\n",
    "fn wrong(a: Strng, b: Option[i64, i64], c: Map[f64, i64], d: i64[m], e: Pointt, f: Map[i64]) {}\n",
    "fn effects() uses io, io, net, alloc, fss {}\n",
    "unit loopy = loopy*m;\n",
    "unit bad = meter/s;\n",
    "const C1: i64 = C2 + 1;\nconst C2: i64 = C1;\n",
    "const F1: i64 = 1.5;\nconst F2: f64[m] = 2;\nconst F3: f64[m] = 2.0;\nconst F4: f64 = LIMIT;\n",
    "const O1: i64 = 9223372036854775807 + 1;\nconst O2: i64 = 1 / 0;\nconst O3: i64 = 1 << 64;\nconst O4: i64 = -(-9223372036854775807 - 1);\n",
    "const M1: str = \"a\" - \"b\";\nconst M2: [i64] = 1;\nconst M3: i64 = len(1);\nconst M4: bool = !5;\nconst M5: f64 = 1.0[m] + 1.0[s];\n",
    "allow mutants \"\u{3000} \"\nconst A1: i64 = 1;\n",
    "allow mutants \"  \"\nconst A2: i64 = 2;\n",
    "allow mutants \"x\"\nallow mutants \"y\"\nconst A3: i64 = 3;\n",
    "allow mutants \"x\"\nallow mutants \"\"\nallow mutants \"z\"\npub const A4: i64 = 4;\n",
    "fn Shape.Circle(self) {}\n",
    "fn i64.twice(self) -> i64 {}\n",
    "fn Nowhere.x(self) {}\n",
    "const area: i64 = 1;\n",
    "fn big(m: Map[(i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64), i64], n: Map[(i64, f64), i64], o: Map[(i64, (str, bool)), i64]) {}\n",
    "fn selfish(x: Self, y: FileError) -> fn(Strng) {}\n",
    "pub enum Shape {\n    Circle(r: f64, r: f64),\n    Circle,\n}\n",
    "pub fn Point.norm(self) -> f64[m] {}\n",
    "fn Point.x(self) {}\n",
    "pub const CYCLE: i64 = CYCLE;\n",
    "const Z: f64 = 1.0 / 0.0 * 0.0;\nconst ZZ: bool = Z == Z;\n",
    "pub fn hidden_pair() -> (Hidden, i64) {}\n",
    "pub fn opt_leak() -> Option[Hidden] {}\n",
    "pub fn map_leak(m: Map[i64, Hidden], k: fn(Hidden)) {}\n",
    "extern fn Point.outside(self);\n",
    "struct Twice {\n    a: i64,\n    a: str,\n}\n",
    "pub struct Point {\n    z: i64,\n}\n",
    "unit u;\nconst U1: f64[u] = 2.5;\nconst U2: f64[u] = 1.0[u*u];\n",
    "struct Secret {\n    n: i64,\n}\npub fn show(s: Secret) -> Option[[Secret]] {}\npub struct Open {\n    s: Map[str, Secret],\n}\n",
    "fn arguments(a: Result[i64], b: str[m]) {}\n",
    "allow mutants \"a\"\nallow mutants \"b\"\nallow mutants \"c\"\nconst A5: i64 = 5;\n",
    "unit q;\nunit r;\nconst M6: f64[q] = 1.0[q] + 1.0[r];\n",
    "struct Unused[T, U] {\n    a: T,\n}\n",
    "fn ghost[T]() -> T {}\n",
    "enum Maybe[T] {\n    Nothing,\n    Some2(x: i64),\n}\n",
    "fn bad_constraint[T: orderd, U: Aera, V: nonsense](a: T, b: U, c: V) {}\n",
    "fn unkeyed[T](m: Map[T, i64]) {}\nfn texty[T: text](m: Map[T, str], n: Map[(T, i64), i64]) {}\n",
    "struct Wants {\n    a: Stack[i64, str],\n    b: Tree[bool, i64],\n    c: Tree[Map[i64, i64], i64],\n    d: Stack,\n}\n",
    "struct Grow[T] {\n    next: Option[Grow[[T]]],\n}\n",
    "struct Holds[T] {\n    inner: Holds[T],\n}\nenum Again[T] {\n    More(x: (T, Again[T])),\n}\n",
    "extern fn generic_c[T](x: T) -> T;\n",
    "fn Stack.peek(self) {}\n",
    "fn Point[T].weird(self, x: T) {}\n",
    "fn Stack[T].items(self) {}\nfn Stack[T].push(self, x: T) -> Stack[T] {}\n",
    "fn shadow[T, T, i64, Point](a: T) {}\n",
    "pub fn leak_generic[T](x: Hidden, y: T) {}\npub struct Exposed[T] {\n    h: [Hidden],\n    t: T,\n}\n",
    "struct Private[T] {\n    t: T,\n}\npub fn uses_private(p: Private[i64]) -> Option[Private[str]] {}\n",
    "interface Area {\n    fn area(self) -> f64;\n    fn area(self) -> i64;\n}\n",
    "interface Point {\n}\ninterface str {\n}\n",
    "interface Keyed {\n    fn key(self, m: Map[Self, i64]) -> Self;\n    fn odd(self) -> Self[i64];\n}\n",
    "fn both[T](x: T) {}\nfn both() {}\n",
    "struct Dup[T] {\n    a: T,\n}\nenum Dup[U] {\n    V(u: U),\n}\nstruct Dup {\n    b: i64,\n}\n",
    "const largest: i64 = 1;\nconst Stack: i64 = 2;\n",
    "fn Point.area(self) -> f64 {}\nfn Point.named(self, prefix: str) -> str {}\n",
    "struct NoArea {\n    s: Sorted[Point],\n    i: Sorted[i64],\n    t: Sorted[(i64, i64)],\n    h: Sorted[Shape],\n}\n",
    "fn Circle.scale[U](self, by: U) -> Circle {}\nstruct Twisted[T] {\n    s: Scaled[Circle],\n    t: T,\n}\n",
    "fn Circle.named(self, prefix: str) -> str uses io, fs {}\nfn needs_named(s: Sorted[Circle]) {}\n",
    "struct Carry[T] {\n    s: Sorted[T],\n    k: Map[T, i64],\n}\n",
    "fn calls_through[T: text](x: Tree[T, i64]) -> Sorted[T] {}\n",
    "fn Stack[T: ordered].sorted(self) -> Stack[T] {}\nfn Tree[K, V].bare(self) {}\n",
    "struct Ranked[T: ordered] {\n    t: T,\n}\nstruct Unranked {\n    a: Ranked[bool],\n    b: Ranked[Map[i64, str]],\n    c: Ranked[[(i64, bool)]],\n}\n",
    "interface Named {\n    fn name(self) -> str;\n}\nstruct Tag {\n    n: i64,\n}\nfn Tag.name(self) -> i64 {}\nstruct Shown[T: Named] {\n    t: T,\n}\nfn shown(s: Shown[Tag], t: Shown[str]) {}\n",
    "struct Grow2[T] {\n    next: Option[Grow2[[T]]],\n}\nenum Spread[T] {\n    More(next: [Spread[(T, T)]]),\n    End,\n}\n",
    "interface Shows {\n    fn shown(self, x: i64) -> i64;\n}\nstruct Two[A, B] {\n    a: A,\n    b: B,\n}\nfn Two[T, T].shown(self, x: T) -> T {}\nstruct NeedsShows[S: Shows] {\n    s: S,\n}\nstruct UsesTwo {\n    n: NeedsShows[Two[i64, str]],\n}\n",
    "interface Quiet {\n    fn hush(self) -> i64;\n    fn tick(self) noalloc;\n}\nstruct Loud {\n    n: i64,\n}\nfn Loud.hush(self) -> i64 uses io {}\nfn Loud.tick(self) noalloc {}\nstruct Soft {\n    n: i64,\n}\nfn Soft.hush(self) -> i64 {}\nfn Soft.tick(self) {}\nstruct NeedsQuiet[Q: Quiet] {\n    q: Q,\n}\nfn quiet(a: NeedsQuiet[Loud], b: NeedsQuiet[Soft]) {}\n",
    "interface Grows {\n    fn grow(self, by: f64) -> Self;\n}\nstruct Blob {\n    n: i64,\n}\nfn Blob.grow[U](self, by: U) -> Blob {}\nstruct NeedsGrow[G: Grows] {\n    g: G,\n}\nfn grows(n: NeedsGrow[Blob]) {}\n",
    "struct Twin {\n    a: i64,\n}\ninterface Twin {\n}\nenum Twin2 {\n    A,\n}\ninterface Twin2 {\n}\nstruct Twin3[T] {\n    t: T,\n}\ninterface Twin3 {\n}\n",
    "struct Inner {\n    n: i64,\n}\npub struct Outer[T] {\n    i: Inner,\n    t: T,\n}\npub fn outer_of[T](t: T) -> Outer[T] {}\n",
];

/// The names the generated programs import, declared or not, pub or not, and near misses (by a
/// letter, by two swapped, by a long tail, and a method's name, which is not imported).
const DECL_IMPORTS: &[&str] = &[
    "Point",
    "Shape",
    "area",
    "LIMIT",
    "m",
    "kg",
    "N",
    "Hidden",
    "HALF",
    "s",
    "Pointt",
    "nothing",
    "run",
    "Pair",
    "NAME",
    "CYCLE",
    "aera",
    "Shapeless",
    "nrom",
    "grwo",
    "x3",
    "Stack",
    "Tree",
    "Area",
    "Sorted",
    "Circle",
    "largest",
    "Sized",
    "Scales",
    "Cell",
    "Stak",
    "Aera",
    "push",
    "keyed_by",
];

/// Generated programs of three files (`main.anv` importing `a` and `lib.c`, `a` importing `lib.c`),
/// each a run of whole and broken declarations, importing names the others may declare.
fn decl_programs(work: &Path, count: usize) -> Vec<PathBuf> {
    let mut x: u64 = 71;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n.max(1)
    };
    let mut roots = Vec::new();
    for k in 0..count {
        let dir = work.join(format!("d{k:04}"));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        for (file, targets) in [("main.anv", &["a", "lib.c"][..]), ("a.anv", &["lib.c"][..]), ("lib/c.anv", &[][..])] {
            let mut text = String::new();
            if !targets.is_empty() {
                for _ in 0..next(3) {
                    let module = if next(20) == 0 { "nope" } else { targets[next(targets.len())] };
                    let names: Vec<&str> = (0..1 + next(3)).map(|_| DECL_IMPORTS[next(DECL_IMPORTS.len())]).collect();
                    text.push_str(&format!("import {module}.{{{}}};\n", names.join(", ")));
                }
            }
            for _ in 0..next(9) {
                let piece = if next(3) == 0 {
                    DECL_BROKEN[next(DECL_BROKEN.len())]
                } else {
                    DECL_WHOLE[next(DECL_WHOLE.len())]
                };
                text.push_str(piece);
            }
            std::fs::write(dir.join(file), text).unwrap();
        }
        roots.push(dir.join("main.anv"));
    }
    roots
}

#[test]
fn the_declarations_written_in_anvil_say_what_the_compiler_does() {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let repo = files.len();
    let work = std::env::temp_dir().join(format!("anvil-selfhost-declare-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    files.extend(decl_programs(&work, 800));
    let mut expected = Vec::new();
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let shown = p.strip_prefix(&r).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let want = format!("== {shown}\n{}", declare_dump(&shown, &text));
        expected.push((shown, text, want));
    }
    // Most programs must reach their declarations, and the generated ones every error of them.
    let declared = |e: &&(String, String, String)| e.2.contains("\nmodule ");
    let in_repo = expected[..repo].iter().filter(declared).count();
    let generated = &expected[repo..];
    let reached = generated.iter().filter(declared).count();
    assert!(in_repo * 10 > repo * 9, "only {in_repo} of {repo} files of the repository reach their declarations");
    assert!(reached > 600, "only {reached} of 800 generated programs reach their declarations");
    let codes = [
        "E0200", "E0201", "E0300", "E0301", "E0307", "E0308", "E0332", "E0351", "E0408", "E0415", "E0501", "E0502",
        "E0602", "E0603", "E0607", "E0700", "E0701", "E0702", "E0703", "E0704", "E0800",
    ];
    for code in codes {
        let n = generated.iter().filter(|e| e.2.contains(&format!("error[{code}]"))).count();
        assert!(n >= 10, "only {n} generated programs have {code}");
    }
    let driver = "selfhost/declaredump.anv";
    let exe = work.join(format!("declaredump{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["build", driver, "-o"])
        .arg(&exe)
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(built.status.success(), "{driver} does not build: {}", String::from_utf8_lossy(&built.stderr));
    let run_with = |list: &[(String, String, String)], how: &mut Command| -> String {
        let text: String = list.iter().map(|e| format!("{}\n", e.0)).collect();
        let list_path = work.join("files.txt");
        std::fs::write(&list_path, &text).unwrap();
        let out = how.arg(&list_path).arg("crates/anvil_front/std/").output().unwrap();
        assert!(out.status.success(), "{driver} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let native = run_with(&expected, Command::new(&exe).current_dir(&r));
    let few: Vec<_> = expected
        .iter()
        .filter(|e| e.0.starts_with("selfhost/") || e.0.starts_with("tests/errors/E02") || e.0.contains("/d00"))
        .cloned()
        .collect();
    assert!(few.len() > 100);
    let interpreted =
        run_with(&few, Command::new(env!("CARGO_BIN_EXE_anvil")).args(["run", driver, "--"]).current_dir(&r));
    std::fs::remove_dir_all(&work).ok();
    compare(&expected, &native, &format!("{driver}'s native build"));
    compare(&few, &interpreted, &format!("{driver} interpreted"));
}

#[test]
fn every_selfhost_file_checks_on_its_own() {
    // An imported module's unused imports are reported only when it is checked as the root.
    let r = root();
    let mut files = Vec::new();
    programs(&r.join("selfhost"), &mut files);
    files.sort();
    for f in files {
        let shown = f.strip_prefix(&r).unwrap().to_string_lossy().replace('\\', "/");
        let out = Command::new(env!("CARGO_BIN_EXE_anvil")).args(["check", &shown]).current_dir(&r).output().unwrap();
        assert!(out.status.success(), "{shown} does not check alone:\n{}", String::from_utf8_lossy(&out.stdout));
    }
}

// ---- bodies ----

/// The first construct of a program that selfhost/bodies.anv leaves to a later layer, walking its
/// files in the order they are checked, each item in order (its contracts, then its body,
/// pre-order), then the root's doc examples: what it is, its file and where it starts.
fn beyond(sources: &[SourceFile], order: &[(String, String)]) -> Option<(&'static str, String, usize)> {
    fn in_expr(e: &Expr) -> Option<(&'static str, usize)> {
        let here = |what| Some((what, e.span.start));
        match &e.kind {
            ExprKind::Lambda(_) => here("a function literal"),
            ExprKind::Try(x) => in_expr(x),
            ExprKind::Method { receiver, args, .. } => {
                in_expr(receiver).or_else(|| args.iter().find_map(|a| in_expr(&a.value)))
            }
            ExprKind::Call { callee, .. } if anvil_front::ir::HwOp::from_name(&callee.name).is_some() => {
                here("a hardware intrinsic")
            }
            ExprKind::Call { args, .. } => args.iter().find_map(|a| in_expr(&a.value)),
            ExprKind::Field(x, _) | ExprKind::Unary(_, x) | ExprKind::Paren(x) => in_expr(x),
            ExprKind::Index(a, b) | ExprKind::Binary(_, a, b) => in_expr(a).or_else(|| in_expr(b)),
            ExprKind::Slice(a, b, c) | ExprKind::If(a, b, c) => {
                in_expr(a).or_else(|| in_expr(b)).or_else(|| in_expr(c))
            }
            ExprKind::Array(v) | ExprKind::Tuple(v) => v.iter().find_map(in_expr),
            ExprKind::MapLit(v) => v.iter().find_map(|(k, x)| in_expr(k).or_else(|| in_expr(x))),
            ExprKind::Interp(parts) => parts.iter().find_map(|p| match p {
                InterpPart::Expr(x) => in_expr(x),
                InterpPart::Lit(_) => None,
            }),
            ExprKind::StructLit { fields, .. } => fields.iter().find_map(|(_, x)| in_expr(x)),
            _ => None,
        }
    }
    fn in_block(b: &Block) -> Option<(&'static str, usize)> {
        b.stmts.iter().find_map(in_stmt)
    }
    fn in_stmt(s: &Stmt) -> Option<(&'static str, usize)> {
        let otherwise = |o: &Option<LetElse>| o.as_ref().and_then(|o| in_block(&o.body));
        match &s.kind {
            StmtKind::Match { scrutinee, arms, .. } => {
                in_expr(scrutinee).or_else(|| arms.iter().find_map(|a| in_block(&a.body)))
            }
            StmtKind::Let { init, otherwise: o, .. } | StmtKind::LetParts { init, otherwise: o, .. } => {
                in_expr(init).or_else(|| otherwise(o))
            }
            StmtKind::Assign { target, value, otherwise: o } => {
                in_expr(target).or_else(|| in_expr(value)).or_else(|| otherwise(o))
            }
            StmtKind::Expr(e) => in_expr(e),
            StmtKind::If { cond, then, else_ } => {
                in_expr(cond).or_else(|| in_block(then)).or_else(|| match else_.as_deref() {
                    Some(Else::Block(b)) => in_block(b),
                    Some(Else::If(st)) => in_stmt(st),
                    None => None,
                })
            }
            StmtKind::While { cond, body } => in_expr(cond).or_else(|| in_block(body)),
            StmtKind::For { start, end, body, .. } => {
                in_expr(start).or_else(|| in_expr(end)).or_else(|| in_block(body))
            }
            StmtKind::ForEach { iter, body, .. } => in_expr(iter).or_else(|| in_block(body)),
            StmtKind::Return(v) => v.as_ref().and_then(in_expr),
            StmtKind::Break | StmtKind::Continue => None,
        }
    }
    fn in_item(item: &Item) -> Option<(&'static str, usize)> {
        match item {
            Item::Interface(d) => Some(("an interface", d.span.start)),
            Item::Layout(d) => Some(("a layout", d.span.start)),
            Item::Enum(d) if !d.type_params.is_empty() => Some(("a generic", d.span.start)),
            Item::Struct(d) if !d.type_params.is_empty() => Some(("a generic", d.span.start)),
            Item::Fn(d) => {
                if !d.type_params.is_empty() || d.receiver.as_ref().is_some_and(|r| !r.type_params.is_empty()) {
                    return Some(("a generic", d.span.start));
                }
                if d.external.is_some() {
                    return Some(("an extern function", d.span.start));
                }
                if d.export.is_some() {
                    return Some(("an exported function", d.span.start));
                }
                if d.sample.is_some() {
                    return Some(("a sample function", d.span.start));
                }
                if d.sealed.is_some() {
                    return Some(("a sealed function", d.span.start));
                }
                if d.params.iter().any(|p| p.var.is_some()) {
                    return Some(("a var parameter", d.span.start));
                }
                let mut contracts = d.requires.iter().chain(&d.ensures).chain(&d.steps).chain(&d.allocs);
                contracts.find_map(in_expr).or_else(|| in_block(&d.body))
            }
            Item::Test(t) => t
                .ranges
                .iter()
                .flatten()
                .find_map(|(lo, hi)| in_expr(lo).or_else(|| in_expr(hi)))
                .or_else(|| in_block(&t.body)),
            _ => None,
        }
    }
    let root_file = &order.last().unwrap().0;
    for (file, _) in order {
        let src = sources.iter().find(|s| s.name == *file).unwrap();
        let tokens = lexer::lex_all(&src.text).ok()?;
        let (tree, _) = anvil_front::parser::parse(tokens);
        if let Some((what, at)) = tree.items.iter().find_map(in_item) {
            return Some((what, file.clone(), at));
        }
        if file == root_file {
            let (examples, _) = anvil_front::doc::examples(src, &tree);
            if let Some(t) = examples.first() {
                return Some(("a doc example", file.clone(), t.span.start));
            }
        }
    }
    None
}

/// An IR node: its kind and a line of text, and the nodes under it.
fn ir_node(kind: &'static str, text: impl Into<String>, kids: Vec<N>) -> N {
    n(kind, Span::new(0, 0), text, kids)
}

fn ir_text(text: impl Into<String>) -> N {
    ir_node("text", text, Vec::new())
}

fn ir_effects(e: anvil_front::ir::Effects) -> String {
    e.iter().map(|x| x.name()).collect::<Vec<_>>().join(", ")
}

fn ir_ty(t: &anvil_front::ir::Ty, b: &anvil_front::check::Bodies) -> String {
    use anvil_front::ir::Ty as T;
    match t {
        T::Void => "void".into(),
        T::I64 => "i64".into(),
        T::F64(u) if u.is_dimensionless() => "f64".into(),
        T::F64(u) => format!("f64[{u}]"),
        T::Bool => "bool".into(),
        T::Str => "str".into(),
        T::Bytes => "bytes".into(),
        T::Struct(id) => format!("{}#{id}", b.structs[*id].name),
        T::Array(e) => format!("[{}]", ir_ty(e, b)),
        T::Map(k, v) => format!("Map[{}, {}]", ir_ty(k, b), ir_ty(v, b)),
        T::Enum(id) => format!("{}#{id}", b.enums[*id].name),
        T::Fn(f) => {
            let params: Vec<String> = f.params.iter().map(|p| ir_ty(p, b)).collect();
            let mut s = format!("fn({}) -> {}", params.join(", "), ir_ty(&f.ret, b));
            if !f.effects.is_pure() {
                write!(s, " uses {}", ir_effects(f.effects)).unwrap();
            }
            if f.noalloc {
                s.push_str(" noalloc");
            }
            s
        }
        T::Param(name) => format!("param {name}"),
        T::Error => "error".into(),
    }
}

fn ir_expr(x: &anvil_front::ir::Expr, b: &anvil_front::check::Bodies) -> N {
    use anvil_front::ir::{Builtin, ExprKind as K};
    let ty = ir_ty(&x.ty, b);
    let e = |x: &anvil_front::ir::Expr| ir_expr(x, b);
    let all = |xs: &[anvil_front::ir::Expr]| xs.iter().map(|x| ir_expr(x, b)).collect::<Vec<_>>();
    let branch = |id: &Option<usize>| id.map_or("-".to_string(), |i| i.to_string());
    match &x.kind {
        K::Cond { cond, then, otherwise, then_branch, else_branch } => ir_node(
            "cond",
            format!("{ty} {} {}", branch(then_branch), branch(else_branch)),
            vec![e(cond), e(then), e(otherwise)],
        ),
        K::Int(v) => ir_node("int", format!("{ty} {v}"), Vec::new()),
        K::Float(v) => ir_node("float", format!("{ty} {}", anvil_front::ir::format_f64(*v)), Vec::new()),
        K::Bool(v) => ir_node("bool", format!("{ty} {v}"), Vec::new()),
        K::Str(s) => ir_node("str", format!("{ty} {s}"), Vec::new()),
        K::BytesLit(v) => ir_node("bytes", format!("{ty} {}", hex(v)), Vec::new()),
        K::Local(l) => ir_node("local", format!("{ty} {l}"), Vec::new()),
        K::Field(base, i) => ir_node("field", format!("{ty} {i}"), vec![e(base)]),
        K::Call(f, args, site) => ir_node("call", format!("{ty} {f} {site}"), all(args)),
        K::FnRef(f) => ir_node("fnref", format!("{ty} {f}"), Vec::new()),
        K::CallValue(callee, args, site) => {
            let mut kids = vec![e(callee)];
            kids.extend(all(args));
            ir_node("callvalue", format!("{ty} {site}"), kids)
        }
        K::StructLit(id, vals) => ir_node("structlit", format!("{ty} {id}"), all(vals)),
        K::ArrayLit(vals) => ir_node("arraylit", ty, all(vals)),
        K::Index { base, index, site, plain } => {
            ir_node("index", format!("{ty} {site} {plain}"), vec![e(base), e(index)])
        }
        K::Slice { base, from, to, site } => ir_node("slice", format!("{ty} {site}"), vec![e(base), e(from), e(to)]),
        K::MapLit { entries, duplicate } => {
            let mut kids = vec![ir_text(duplicate)];
            for (k, v) in entries {
                kids.push(e(k));
                kids.push(e(v));
            }
            ir_node("maplit", ty, kids)
        }
        K::Interp(parts) => ir_node("interp", ty, all(parts)),
        K::StrConcat(l, r, site) => ir_node("strconcat", format!("{ty} {site}"), vec![e(l), e(r)]),
        K::IArith { op, l, r, overflow, div_zero } => {
            ir_node("iarith", format!("{ty} {op:?}"), vec![e(l), e(r), ir_text(overflow), ir_text(div_zero)])
        }
        K::FArith(op, l, r) => ir_node("farith", format!("{ty} {op:?}"), vec![e(l), e(r)]),
        K::Cmp(op, l, r) => ir_node("cmp", format!("{ty} {op:?}"), vec![e(l), e(r)]),
        K::And(l, r) => ir_node("and", ty, vec![e(l), e(r)]),
        K::Or(l, r) => ir_node("or", ty, vec![e(l), e(r)]),
        K::Not(v) => ir_node("not", ty, vec![e(v)]),
        K::INeg { e: v, overflow } => ir_node("ineg", ty, vec![e(v), ir_text(overflow)]),
        K::FNeg(v) => ir_node("fneg", ty, vec![e(v)]),
        K::Bits { op, l, r, site } => ir_node("bits", format!("{ty} {op:?} {site}"), vec![e(l), e(r)]),
        K::BitNot(v) => ir_node("bitnot", ty, vec![e(v)]),
        K::Builtin(Builtin::ArrConcat { site }, args) => ir_node("arrconcat", format!("{ty} {site}"), all(args)),
        K::Builtin(bi, args) => {
            let (name, texts) = ir_builtin(bi);
            let mut kids: Vec<N> = texts.into_iter().map(ir_text).collect();
            kids.extend(all(args));
            ir_node("builtin", format!("{ty} {name}"), kids)
        }
        K::Variant { enum_id, variant, fields } => ir_node("variant", format!("{ty} {enum_id} {variant}"), all(fields)),
        K::Take { local, path } => ir_node("take", format!("{ty} {local}"), vec![ir_path(path, b)]),
        K::Try { held, inner, ret_enum } => ir_node("try", format!("{ty} {held} {ret_enum}"), vec![e(inner)]),
        K::Push { local, path, value, at } => {
            ir_node("push", format!("{ty} {local} {at}"), vec![ir_path(path, b), e(value)])
        }
        K::Pop { local, path, message, at } => {
            ir_node("pop", format!("{ty} {local} {at}"), vec![ir_path(path, b), ir_text(message)])
        }
        K::Truncate { local, path, len, message, at } => {
            ir_node("truncate", format!("{ty} {local} {at}"), vec![ir_path(path, b), e(len), ir_text(message)])
        }
        K::MapSet { local, path, key, value, at, get } => {
            ir_node("mapset", format!("{ty} {local} {at} {get}"), vec![ir_path(path, b), e(key), e(value)])
        }
        K::MapRemove { local, path, key, missing, at } => {
            ir_node("mapremove", format!("{ty} {local} {at}"), vec![ir_path(path, b), e(key), ir_text(missing)])
        }
        other => ir_node("other", format!("{ty} {other:?}"), Vec::new()),
    }
}

/// A built-in's name in the compiler and the texts it keeps (messages and sites), in order.
fn ir_builtin(bi: &anvil_front::ir::Builtin) -> (String, Vec<String>) {
    use anvil_front::ir::Builtin as B;
    let debug = format!("{bi:?}");
    let name = debug.split([' ', '{']).next().unwrap_or("").to_string();
    let texts = match bi {
        B::AssertCmp { message, op } => vec![message.clone(), format!("{op:?}")],
        B::Assert { message }
        | B::AbsI64 { message }
        | B::ToI64 { message }
        | B::StrSplit { message }
        | B::ReadLine { message }
        | B::StrReplace { message }
        | B::FloatFixed { message }
        | B::ArrSorted { message } => vec![message.clone()],
        B::Panic { site }
        | B::StrFindFrom { site }
        | B::BytesWordAt { site }
        | B::RandomBelow { site }
        | B::SaturatingPow { site }
        | B::BytesOf { site }
        | B::ToByte { site }
        | B::ArrWordBytes { site }
        | B::ArrConcat { site }
        | B::Exit { site } => vec![site.clone()],
        _ => Vec::new(),
    };
    (name, texts)
}

/// The steps from a local to the place a statement or method changes.
fn ir_path(path: &[anvil_front::ir::Step], b: &anvil_front::check::Bodies) -> N {
    use anvil_front::ir::Step;
    let steps = path
        .iter()
        .map(|p| match p {
            Step::Field(i) => ir_node("step", format!("field {i}"), Vec::new()),
            Step::Index { index, site } => ir_node("step", format!("index {site}"), vec![ir_expr(index, b)]),
        })
        .collect();
    ir_node("path", "", steps)
}

fn ir_block(kind: &'static str, stmts: &[anvil_front::ir::Stmt], b: &anvil_front::check::Bodies) -> N {
    ir_node(kind, "", stmts.iter().map(|s| ir_stmt(s, b)).collect())
}

fn ir_stmt(s: &anvil_front::ir::Stmt, b: &anvil_front::check::Bodies) -> N {
    use anvil_front::ir::Stmt as S;
    let e = |x: &anvil_front::ir::Expr| ir_expr(x, b);
    match s {
        S::Let(l, x) => ir_node("let", l.to_string(), vec![e(x)]),
        S::Assign(l, path, x, site) => ir_node("assign", format!("{l} {site}"), vec![ir_path(path, b), e(x)]),
        S::Expr(x) => ir_node("expr", "", vec![e(x)]),
        S::If(c, t, f) => ir_node("if", "", vec![e(c), ir_block("then", t, b), ir_block("else", f, b)]),
        S::While(c, body) => ir_node("while", "", vec![e(c), ir_block("body", body, b)]),
        S::For(l, from, to, body) => ir_node("for", l.to_string(), vec![e(from), e(to), ir_block("body", body, b)]),
        S::ForEach { var, held, iter, body } => {
            ir_node("foreach", format!("{var} {held}"), vec![e(iter), ir_block("body", body, b)])
        }
        S::Match { held, scrutinee, arms } => {
            let mut kids = vec![e(scrutinee)];
            for arm in arms {
                let also = arm.also.iter().map(|(v, fields)| {
                    let fields: Vec<String> = fields.iter().map(|f| f.to_string()).collect();
                    ir_text(format!("{v} {}", fields.join(" ")))
                });
                let bindings: Vec<String> = arm.bindings.iter().map(|(f, l)| format!("{f}:{l}")).collect();
                kids.push(ir_node(
                    "arm",
                    arm.variant.to_string(),
                    vec![
                        ir_node("also", "", also.collect()),
                        ir_node("bindings", bindings.join(" "), Vec::new()),
                        ir_block("body", &arm.body, b),
                    ],
                ));
            }
            ir_node("match", held.to_string(), kids)
        }
        S::Return(v) => ir_node("return", "", v.iter().map(e).collect()),
        S::Break => ir_node("break", "", Vec::new()),
        S::Continue => ir_node("continue", "", Vec::new()),
        S::Reached(id) => ir_node("reached", id.to_string(), Vec::new()),
        other => ir_node("other", format!("{other:?}"), Vec::new()),
    }
}

fn ir_check(c: &anvil_front::ir::Check, b: &anvil_front::check::Bodies) -> N {
    ir_node("check", c.message.clone(), vec![ir_expr(&c.expr, b)])
}

fn ir_locals(locals: &[anvil_front::ir::Local], b: &anvil_front::check::Bodies) -> N {
    let kids = locals.iter().enumerate().map(|(i, l)| ir_text(format!("{i} {} {}", l.name, ir_ty(&l.ty, b)))).collect();
    ir_node("locals", "", kids)
}

fn ir_func(id: usize, f: &anvil_front::ir::Func, b: &anvil_front::check::Bodies) -> N {
    let opt = |v: Option<usize>| v.map_or("-".to_string(), |v| v.to_string());
    let params: Vec<String> = f.params.iter().map(|p| p.to_string()).collect();
    ir_node(
        "fn",
        format!("{id} {}", f.name),
        vec![
            ir_text(format!(
                "module {} at {} {} sample {} instance {} external {}",
                f.module,
                f.span.start,
                f.span.end,
                f.sample,
                f.instance,
                f.external.is_some()
            )),
            ir_node("allows", "", f.allows.iter().map(|(l, r)| ir_text(format!("{l} {r}"))).collect()),
            ir_node("params", params.join(" "), Vec::new()),
            ir_node("ret", ir_ty(&f.ret, b), Vec::new()),
            ir_node("effects", ir_effects(f.effects), Vec::new()),
            ir_node("requires", "", f.requires.iter().map(|c| ir_check(c, b)).collect()),
            ir_node("ensures", "", f.ensures.iter().map(|c| ir_check(c, b)).collect()),
            ir_node("steps", "", f.steps.iter().map(|c| ir_check(c, b)).collect()),
            ir_node("allocs", "", f.allocs.iter().map(|c| ir_check(c, b)).collect()),
            ir_node("result", opt(f.result_local), Vec::new()),
            ir_node("captures", opt(f.captures), Vec::new()),
            ir_locals(&f.locals, b),
            ir_block("body", &f.body, b),
        ],
    )
}

fn ir_test(t: &anvil_front::ir::Test, b: &anvil_front::check::Bodies) -> N {
    let inputs: Vec<String> = t.inputs.iter().map(|p| p.to_string()).collect();
    let ranges = t.ranges.iter().map(|r| ir_text(r.map_or("-".to_string(), |(lo, hi)| format!("{lo} {hi}")))).collect();
    ir_node(
        "test",
        t.name.clone(),
        vec![
            ir_node("inputs", inputs.join(" "), Vec::new()),
            ir_node("ranges", "", ranges),
            ir_node("effects", ir_effects(t.effects), Vec::new()),
            ir_locals(&t.locals, b),
            ir_block("body", &t.body, b),
        ],
    )
}

fn print_ir(x: &N, depth: usize, out: &mut String) {
    out.push_str(&"  ".repeat(depth));
    out.push_str(x.kind);
    if !x.text.is_empty() {
        out.push(' ');
        out.push_str(&escaped(&x.text));
    }
    out.push('\n');
    for k in &x.kids {
        print_ir(k, depth + 1, out);
    }
}

/// What the compiler says of the bodies of the program rooted at `text`, as bodydump.anv prints its
/// own: the errors that stop reading it; or the first construct left to a later layer; or the
/// errors up to the end of its bodies with each fix's edits, then each function, the root's tests
/// and main, and the branches counted for coverage.
fn body_dump(shown: &str, text: &str) -> String {
    let r = root();
    let src = SourceFile::new(shown, text);
    let load = |name: &str| std::fs::read_to_string(r.join(name)).map_err(|e| read_why(&e));
    let (sources, order) = match anvil_front::read_program(&src, &load) {
        (sources, Ok(order)) => (sources, order),
        (sources, Err(diags)) => return anvil_ops::errors_text(&sources, &diags),
    };
    if let Some((what, file, at)) = beyond(&sources, &order) {
        return format!("beyond this layer: {what} in {file} at {at}\n");
    }
    let (sources, bodies) = anvil_front::body_program(&src, &load);
    let b = bodies.expect("a program that was read is checked");
    let mut out = anvil_ops::errors_text(&sources, &b.diags);
    for (i, e) in b.diags.iter().enumerate() {
        for f in &e.fixes {
            for x in &f.edits {
                writeln!(out, "fix {i} {} {} {} {}", e.code, x.span.start, x.span.end, escaped(&x.text)).unwrap();
            }
        }
    }
    for (id, f) in &b.funcs {
        print_ir(&ir_func(*id, f, &b), 0, &mut out);
    }
    for t in &b.tests {
        print_ir(&ir_test(t, &b), 0, &mut out);
    }
    writeln!(out, "main {}", b.main.map_or("-".to_string(), |m| m.to_string())).unwrap();
    for (i, br) in b.branches.iter().enumerate() {
        writeln!(out, "branch {i} {} {} {} {} {:?}", br.module, br.at.start, br.at.end, br.owner.start, br.kind)
            .unwrap();
    }
    out
}

/// What every file of a generated program declares, each piece kept seven times in eight: the
/// types, constants and units its statements name, and functions to call (pure, with effects,
/// noalloc, with contracts).
const BODY_PRELUDE: &[&str] = &[
    "pub unit m;\n",
    "unit s;\n",
    "pub struct P {\n    a: i64,\n    b: str,\n}\n",
    "struct Q {\n    p: P,\n    xs: [i64],\n    t: (i64, str),\n}\n",
    "pub const N: i64 = 3;\n",
    "const NAME: str = \"n\";\n",
    "pub const RATE: f64[m] = 2.5[m];\n",
    "pub fn h(a: i64, b: str) -> i64 {\n    let n: i64 = a;\n    return n;\n}\n",
    "pub fn one(x: i64) -> i64 {\n    return x;\n}\n",
    "fn two(a: i64, b: i64) -> i64 noalloc {\n    return a * b;\n}\n",
    "fn mk(x: i64) -> P {\n    return P { a: x, b: \"p\" };\n}\n",
    "pub fn loud() uses io {}\n",
    "fn timed(n: i64) -> i64 uses clock, io {\n    return n;\n}\n",
    "fn pos(x: i64) -> i64 requires x > 0 ensures result >= x {\n    return x;\n}\n",
    "fn slow(n: i64) -> i64 steps n * 2 + 1 allocs 0 {\n    return n;\n}\n",
    "fn unit_fn(f: f64[m]) -> f64[m^2] {\n    return f * f;\n}\n",
    "fn pick(c: bool, a: i64, b: i64) -> i64 {\n    if c {\n        return a;\n    }\n    return b;\n}\n",
    "fn take_fn(g: fn(i64) -> i64, x: i64) -> i64 {\n    return g(x);\n}\n",
    "fn opt(a: i64, o: Option[i64]) -> i64 {\n    return a;\n}\n",
    "fn P.area(self) -> i64 {\n    return self.a * 2;\n}\n",
    "pub fn P.with(self, n: i64, label: str) -> P {\n    return P { a: n, b: label };\n}\n",
    "fn P.say(self) uses io {\n    print(self.b);\n}\n",
    "fn P.tight(self) -> i64 noalloc {\n    return self.a;\n}\n",
    "fn Q.first(self) -> i64 {\n    return self.p.a;\n}\n",
    "pub enum Shape {\n    Circle(r: f64),\n    Rect(w: f64, h: f64),\n    Empty,\n}\n",
    "enum Color {\n    Red,\n    Green,\n    Blue,\n}\n",
    "enum Tok {\n    Num(v: i64),\n    Word(v: str),\n    End,\n}\n",
    "fn half(x: i64) -> Option[i64] {\n    if x % 2 == 0 {\n        return Some(x / 2);\n    }\n    return None;\n}\n",
    "fn parse(s: str) -> Result[i64, str] {\n    if s == \"\" {\n        return Err(\"empty\");\n    }\n    return Ok(s.len());\n}\n",
    "fn pair(x: i64) -> (i64, str) {\n    return (x, \"p\");\n}\n",
    "fn maybe_pair(x: i64) -> Option[(i64, str)] {\n    return Some((x, \"m\"));\n}\n",
];

/// What the module every other one imports declares besides: names to import and use.
const BODY_LIB: &str = "pub fn lc(x: i64) -> i64 {\n    return x + LN;\n}\n\npub struct LP {\n    v: i64,\n}\n\npub const LN: i64 = 7;\n\nfn hidden_fn() -> i64 {\n    return 1;\n}\n\npub fn lp(v: i64) -> LP {\n    return LP { v: v };\n}\n\npub fn LP.get(self) -> i64 {\n    return self.v;\n}\n\nfn LP.secret(self) -> i64 {\n    return self.v + 1;\n}\n\npub enum LE {\n    One(v: i64),\n    Two,\n}\n\nenum Hid {\n    H,\n}\n";

/// Other items: unused and quiet constants, a function declared twice, loops that never end, allow
/// lines, mains, tests of every kind, and functions that match, take values with `?` and
/// `let ... else`, and build variants.
const BODY_ITEMS: &[&str] = &[
    "const _QUIET: i64 = 1;\n",
    "const BASE: i64 = 2;\nconst TWICE: i64 = BASE * 2;\n",
    "const UNUSED: i64 = 4;\n",
    "pub fn h(a: i64, b: str) -> i64 {\n    return a + 1;\n}\n",
    "fn spin() -> i64 {\n    while true {\n        return 1;\n    }\n}\n",
    "fn loop_forever() -> i64 {\n    while true {}\n}\n",
    "fn breaks2() -> i64 {\n    while true {\n        if N > 2 {\n            return 1;\n        } else if N < 0 {\n            break;\n        }\n    }\n}\n",
    "test \"one value\" for all n: i64 in 3..4 {\n    let _m: i64 = n;\n}\n",
    "fn breaks() -> i64 {\n    while true {\n        if N > 2 {\n            break;\n        }\n    }\n}\n",
    "fn branches(x: i64) -> i64 {\n    if x > 0 {\n        return 1;\n    } else if x < 0 {\n        return 2;\n    } else {\n        return 3;\n    }\n}\n",
    "// Steps.\nallow contract \"checked by hand\"\nallow contract \"twice\"\nallow nope \"x\"\nallow untested \"\"\nfn allowed(x: i64) -> i64 {\n    return x;\n}\n",
    "allow unreached \"the else\"\nfn quietly(x: i64) -> i64 {\n    return x;\n}\n",
    "fn main() {}\n",
    "fn main() -> i64 {\n    return 0;\n}\n",
    "test \"adds\" {\n    let a: i64 = one(2);\n}\n",
    "test \"adds\" {\n    let _a: i64 = 1;\n}\n",
    "test \"ranged\" for all n: i64 in 1..10, k: i64 in -5..N {\n    let _m: i64 = n + k;\n}\n",
    "test \"empty range\" for all n: i64 in 10..1 {\n    let _m: i64 = n;\n}\n",
    "test \"unknown range\" for all n: i64 in 1..one(2) {\n    let _m: i64 = n;\n}\n",
    "test \"not i64\" for all t: str in 1..2 {\n    let _u: str = t;\n}\n",
    "test \"functions\" for all g: fn(i64) -> i64 {\n    let _u: i64 = 1;\n}\n",
    "test \"loud\" uses io {\n    loud();\n}\n",
    "test \"quiet\" uses io, fs {\n    let _x: i64 = 1;\n}\n",
    "test \"pure\" {\n    loud();\n}\n",
    "test \"loops\" {\n    for i in 0..3 {\n        let _j: i64 = i;\n    }\n}\n",
    "fn area(s: Shape) -> f64 {\n    match s {\n        Circle(r) => {\n            return r * r;\n        }\n        Rect(w, h) => {\n            return w * h;\n        }\n        Empty => {\n            return 0.0;\n        }\n    }\n}\n",
    "fn lift(s: str) -> Result[str, str] {
    let n: i64 = parse(s)?;
    return Ok(\"{n}\");
}
",
    "fn quarter(x: i64) -> Option[i64] {\n    let h: i64 = half(x)?;\n    return half(h);\n}\n",
    "fn total(a: str, b: str) -> Result[i64, str] {\n    let x: i64 = parse(a)?;\n    var y: i64 = 0;\n    y = parse(b)?;\n    return Ok(x + y);\n}\n",
    "fn read_it(path: str) -> Result[str, FileError] uses fs {\n    return Ok(read_file(path)?);\n}\n",
    "fn kinds(e: FileError) -> str {\n    match e {\n        NotFound | NotDirectory => {\n            return \"missing\";\n        }\n        IsDirectory | Denied | NotText | Failed => {\n            return \"other\";\n        }\n    }\n}\n",
    "fn paint(c: Color) -> i64 {\n    match c {\n        Red | Green => {\n            return 1;\n        }\n        Blue => {\n            return 2;\n        }\n    }\n}\n",
    "fn widest(s: Shape) -> f64 {\n    match s {\n        Circle(r: w) | Rect(w, h: _) => {\n            return w;\n        }\n        Empty => {\n            return 0.0;\n        }\n    }\n}\n",
    "fn words(ts: [Tok]) -> i64 {\n    var n: i64 = 0;\n    for t in ts {\n        match t {\n            Word(v) => {\n                n = n + v.len();\n            }\n            Num(v: _) | End => {\n                continue;\n            }\n        }\n    }\n    return n;\n}\n",
    "fn first_half(xs: [i64]) -> i64 {\n    for x in xs {\n        let h: i64 = half(x) else {\n            continue;\n        };\n        return h;\n    }\n    return 0;\n}\n",
    "fn sum_parsed(a: str) -> i64 {\n    let n: i64 = parse(a) else why {\n        panic(why);\n    };\n    return n;\n}\n",
    "test \"shapes\" {\n    let s: Shape = Shape.Circle(r: 1.0);\n    match s {\n        Circle(r) => {\n            assert(r > 0.0);\n        }\n        Rect(w: _, h: _) | Empty => {}\n    }\n}\n",
    "fn tok_eq(a: Color, b: Color) -> bool {\n    return a == b || a != Color.Blue;\n}\n",
    "fn lib_enum(x: i64) -> i64 {\n    let e: LE = LE.One(v: x);\n    match e {\n        One(v) => {\n            return v;\n        }\n        Two => {\n            return 0;\n        }\n    }\n}\n",
    "fn read_or(p: str) -> str uses fs {\n    let t: str = read_file(p) else why {\n        let _w: FileError = why;\n        return \"\";\n    };\n    return t;\n}\n",
    "fn spin_match(c: Color) -> i64 {\n    while true {\n        match c {\n            Red => {\n                break;\n            }\n            Green | Blue => {\n                return 1;\n            }\n        }\n    }\n}\n",
    "fn spin_else(xs: [i64]) -> i64 {\n    while true {\n        let h: i64 = half(xs.len()) else {\n            break;\n        };\n        return h;\n    }\n}\n",
];

/// Broken items: a function with no return on a path, one that returns in its contracts or reads
/// `result` without a value, main with parameters, a noalloc function that allocates or calls one
/// that may, contracts with effects, `?` where the function cannot return early, a match short of
/// arms.
const BODY_BROKEN: &[&str] = &[
    "fn noret(x: i64) -> i64 {\n    if x > 0 {\n        return 1;\n    }\n}\n",
    "fn r2(x: i64) requires result > 0 {\n    let _y: i64 = x;\n}\n",
    "fn main(x: i64) {\n    let _y: i64 = x;\n}\n",
    "fn tight(x: i64) -> [i64] noalloc {\n    return [x, one(x)];\n}\n",
    "fn tighter(s: str) -> str noalloc {\n    return \"{s}!\" + s;\n}\n",
    "fn contracted(x: i64) -> i64 requires timed(x) > 0 {\n    return x;\n}\n",
    "fn unused_param(x: i64, _y: i64) -> i64 {\n    return 1;\n}\n",
    "fn unread(x: i64) uses io, fs, random {\n    let _y: i64 = x;\n}\n",
    "fn twice_fx() uses io, io {}\n",
    "fn quiet() uses io {\n    timed(1);\n}\n",
    "fn loud2() {\n    let _t: i64 = timed(2);\n}\n",
    "fn lib_methods(x: i64) -> i64 {\n    return lp(x).get() + lp(1).secret();\n}\n",
    "fn wrong_try(x: i64) -> i64 {\n    let h: i64 = half(x)?;\n    return h;\n}\n",
    "fn wrong_try2(x: i64) -> Option[i64] {\n    let h: i64 = x?;\n    return Some(h);\n}\n",
    "fn wrong_try3(p: str) -> Result[i64, str] uses fs {\n    let t: str = read_file(p)?;\n    return Ok(t.len());\n}\n",
    "fn wrong_try4(p: str) -> Result[i64, str] {\n    let h: i64 = half(p.len())?;\n    return Ok(h);\n}\n",
    "fn wrong_try5(x: i64) -> Option[str] {\n    let h: str = half(x)?;\n    return Some(h);\n}\n",
    "fn no_arms(c: Color) -> i64 {\n    match c {\n        Red => {\n            return 1;\n        }\n    }\n    return 0;\n}\n",
    "fn one_line(c: Color) -> i64 {\n    match c { Red => {} }\n    return 0;\n}\n",
    "fn hid() -> i64 {\n    let h: Hid = Hid.H;\n    return 0;\n}\n",
];

/// The headers of generated functions, each with its parameters, and the ends of their bodies.
const BODY_HEADS: &[&str] = &[
    "(x: i64, s: str, p: P, xs: [i64], f: f64[m], b: bytes, m: Map[str, i64], t: (i64, str), g: fn(i64) -> i64, q: Q) -> i64 {\n",
    "(x: i64, s: str, p: P, xs: [i64], f: f64[m], b: bytes, m: Map[str, i64], t: (i64, str), g: fn(i64) -> i64, q: Q) {\n",
    "(x: i64, s: str, p: P, xs: [i64], f: f64[m]) -> i64 {\n",
    "(x: i64, s: str, xs: [i64]) {\n",
    "(x: i64, b: bytes, m: Map[str, i64], t: (i64, str)) -> i64 uses io {\n",
    "(x: i64, p: P, g: fn(i64) -> i64) -> str noalloc {\n",
    "(x: i64, s: str, xs: [i64], b: bytes) -> i64 noalloc {\n",
    "(q: Q, x: i64, f: f64[m]) -> f64[m] {\n",
];
const BODY_ENDS: &[&str] = &[
    "    return x;\n",
    "    return 1;\n",
    "    return \"s\";\n",
    "    return f;\n",
    "    return;\n",
    "",
    "    return x;\n    let late: i64 = 1;\n",
];

/// Statements of generated bodies: every kind this layer checks, whole and with each of its errors.
const BODY_STMTS: &[&str] = &[
    "let a: i64 = x + 1;",
    "var v: i64 = 0;\n    v = v + x * 2 - 1;",
    "var v: i64 = x / 2 % 3;",
    "if x > 2 {\n        v = 1;\n    } else if x < 0 {\n        v = 2;\n    } else {\n        v = 3;\n    }",
    "if x == 1 {}",
    "for i in 0..x {\n        v = v + i;\n    }",
    "for i in (0..x).reversed() {\n        v = v - i;\n        continue;\n    }",
    "for i in 0..3 {}",
    "for e in xs {\n        v = v + e;\n    }",
    "for c in s {}",
    "for k in m {}",
    "for y in b {}",
    "for z in 5 {}",
    "while v < 10 {\n        v = v + 1;\n        if v == 5 {\n            break;\n        }\n    }",
    "while true {\n        break;\n    }",
    "let u: i64 = t.0;",
    "let w: str = t.1 + s;",
    "let tt: (i64, str) = (x, s);",
    "let mm: Map[str, i64] = [\"a\": 1, \"b\": x];",
    "let mk2: Map[(i64, str), i64] = [(1, \"a\"): 2];",
    "let mf: Map[f64, i64] = [1.0: 2];",
    "let em: Map[str, i64] = [:];",
    "let bad_map: i64 = [:];",
    "let e1: [i64] = [];",
    "let e2: i64 = [];",
    "let e3: [str] = [s, \"t\", x];",
    "let q1: P = P { a: x, b: s };",
    "let q2: P = P { b: s, a: x };",
    "let q3: P = P { a: 1 };",
    "let q4: P = P { a: 1, a: 2, b: s };",
    "let q5: P = P { a: 1, b: s, c: 3 };",
    "let q6: P = Pp { a: 1 };",
    "let qq: Q = Q { p: p, xs: xs, t: (1, \"a\") };",
    "p.a = 3;",
    "x = 2;",
    "N = 2;",
    "xs[0] = 1;",
    "q.p.a = 2;",
    "q.xs[x] = 2;",
    "s[0] = 1;",
    "b[0] = 1;",
    "one(1) = 2;",
    "v.c = 2;",
    "let w2: f64[m] = f * 2.0;",
    "let w3: f64[m] = f + 1.0;",
    "let w4: f64[m^2] = f * f + RATE * RATE;",
    "let w5: f64[m] = 1.5 * f / 1.0 - f;",
    "let w6: bool = f < RATE;",
    "let w7: f64 = x;",
    "let w8: f64 = 2;",
    "let w9: i64 = 2.5;",
    "let w10: f64[m] = 2;",
    "let w11: f64[s] = f;",
    "let w12: f64 = 1.0 + x;",
    "let w13: i64 = x - 1.0;",
    "let w14: f64 = f % 2.0;",
    "let r: str = \"{x} and {s} {f} {x > 1}\";",
    "let r2: str = \"{xs}\";",
    "let r3: str = \"{p} {b}\";",
    "let k1: i64 = h(a: x, b: s);",
    "h(x, s);",
    "h(a: x);",
    "h(b: s, a: x);",
    "h(a: x, c: s);",
    "h(a: x, a: x);",
    "h(x, b: s);",
    "one(x: 1);",
    "let z: i64 = one(2);",
    "one(2);",
    "two(a: 1, b: 2);",
    "let z2: i64 = two();",
    "let z3: i64 = mk(1).a;",
    "let z4: i64 = nope(1);",
    "let z5: i64 = tow(a: 1, b: 2);",
    "let z6: i64 = sum(xs);",
    "x + 1;",
    "(x);",
    "return;",
    "return x;",
    "return 1, 2;",
    "break;",
    "continue;",
    "if x {}",
    "if s {}",
    "while 1 {}",
    "let c1: i64 = x & 1 | x << 2 >> 1;",
    "let c2: bool = true & false;",
    "let c3: bool = true | x;",
    "let c4: i64 = 2 ^ 3;",
    "let c5: i64 = x ^ (x + 1);",
    "let c6: str = s - s;",
    "let c7: bool = p < p;",
    "let c8: bool = p == p && xs != [1];",
    "let c9: bool = tt < tt || xs <= [1, 2];",
    "let c10: bool = s < \"b\" && s == s;",
    "let c11: bool = true == false || !true;",
    "let c12: bool = x && true;",
    "let c13: [i64] = xs + [1] + xs;",
    "let c14: str = s + \"!\" + s;",
    "let c15: bytes = b + \"c\" + b;",
    "let c16: bool = b < b\"z\";",
    "let c17: bytes = b - b;",
    "let c18: bool = m == m;",
    "let c19: bool = m < m;",
    "let c20: bool = [p] < [p];",
    "let sl: [i64] = xs[0..1];",
    "let ss: str = s[0..x];",
    "let sb: bytes = b[1..2];",
    "let sx: i64 = x[0..1];",
    "let ia: i64 = x[0];",
    "let ib: i64 = s[0];",
    "let ic: i64 = b[x] + xs[x];",
    "let n1: i64 = undefined_thing;",
    "let n2: i64 = cuont;",
    "let n3: i64 = vv + 1;",
    "let a: i64 = 1;\n    let a: i64 = 2;",
    "if true {\n        let inner: i64 = 1;\n    }\n    let o: i64 = inner;",
    "let N: i64 = 2;",
    "let one: i64 = 1;",
    "let P: i64 = 1;",
    "let Some: i64 = 1;",
    "var never: i64 = 1;",
    "let unused_local: i64 = 1;",
    "let _fine: i64 = 1;",
    "let fv: fn(i64) -> i64 = one;",
    "let fr: i64 = g(1);",
    "g(x: 1);",
    "g(1, 2);",
    "let notfn: i64 = 1;\n    let nf: i64 = notfn(2);",
    "let cmpf: bool = one == one;",
    "let cmpg: bool = g != g;",
    "let pr: i64 = print;",
    "let gv: fn(i64) -> i64 = h;",
    "let gw: fn(i64, str) -> i64 uses io = h;",
    "let gx: fn(i64) -> i64 noalloc = one;",
    "let gy: fn() uses io = loud;",
    "let gz: fn() = loud;",
    "loud();",
    "let tm: i64 = timed(1);",
    "let x2: i64 = -x;",
    "let nb: bool = !true;",
    "let bn: i64 = ~x;",
    "let fn2: f64[m] = -f;",
    "let ns: str = -s;",
    "let nn: bool = !x;",
    "let iv: i64 = if x > 0 { 1 } else { 2 };",
    "let iv2: i64 = if x { 1 } else { 2.0 };",
    "let iv3: str = if true { s } else { \"t\" };",
    "let res: i64 = result;",
    "let fa: i64 = p.c;",
    "let fb: i64 = x.a;",
    "let fc: str = t.2;",
    "let fd: i64 = q.p.a + q.xs[0];",
    "let ba: bytes = b\"ab\" + b;",
    "let k2: i64 = pick(c: true, a: x, b: 2);",
    "let k3: i64 = take_fn(g: one, x: 2);",
    "let k4: i64 = slow(N);",
    "let k5: i64 = pos(x);",
    "let k6: f64[m^2] = unit_fn(f);",
    "let k7: i64 = NAME;",
    "let k8: f64[m] = RATE;",
    "let k9: i64 = N * N;",
    "let lp: [P] = [p, mk(1)];",
    "let lq: [[i64]] = [xs, [], [1]];",
    "let lv: i64 = lc(x) + LN;",
    "let lp: LP = LP { v: LN };",
    "let lw: i64 = lc(x: 1);",
    "let pv: i64 = asb(x);",
    "nope_name + 1;",
    "let te: (i64, [i64]) = (1, []);",
    "let tw: (i64, str) = (x, 1);",
    "let sa: [str] = [s];\n    let c21: [str] = xs + sa;",
    "let q8: Q = Q { p: p };",
    "let ov: i64 = opt(a: 1);",
    "let rv: i64 = v * 2;",
    "var w: i64 = x;\n    let rw: i64 = w + 1;",
    "var held: [i64] = xs;\n    for e in held {\n        let _e2: i64 = e;\n    }",
    "print(\"x = {x}\");",
    "print(x, \" \", s);",
    "print();",
    "print(p);",
    "eprint(xs);",
    "print_raw(b);\n    eprint_raw(s);",
    "eprint_raw(x);",
    "assert(x > 0);",
    "assert(x > 0 && s == \"a\" && xs.len() > 1);",
    "assert((x > 0 && x < 9));",
    "assert(x);",
    "assert(xs == [1]);",
    "let r1: f64[m] = sqrt(f * f);",
    "let r2: f64 = sqrt(f);",
    "let r3: f64 = sqrt(x);",
    "let r4: f64 = sqrt(RATE);",
    "let r5: f64[m] = sqrt(f * f * f);",
    "let ab: i64 = abs(x) + abs(-3);",
    "let af: f64[m] = abs(f);",
    "let a2: i64 = abs(s);",
    "let fl: f64 = to_f64(x) + to_f64(s);",
    "let ti: i64 = to_i64(2.5) + to_i64(f);",
    "let c1: i64 = clock_ns();",
    "let c2: i64 = clock_ns(1);",
    "let rb: i64 = random_below(6);\n    random_seed(x);",
    "let rf: f64 = random_f64();",
    "random_below(1, 2);",
    "let av: [str] = args();",
    "let line: Option[str] = read_line();",
    "let all: bytes = read_stdin();",
    "let rd: Result[str, FileError] = read_file(\"a.txt\");",
    "let rd2: Result[bytes, FileError] = read_bytes(s);",
    "let rd3: Result[str, FileError] = read_file(x);",
    "let wf: Result[i64, FileError] = write_file(path: \"o.txt\", text: s);",
    "write_file(\"o.txt\", s);",
    "let wb: Result[i64, FileError] = write_bytes(path: s, data: b);",
    "let wb2: Result[i64, FileError] = write_bytes(path: s, data: s);",
    "exit(1);",
    "panic(\"no\");",
    "if x > 100 {\n        panic(\"big\");\n    }",
    "panic(x);",
    "let ev: Option[str] = env(\"HOME\");",
    "let ld: Result[[str], FileError] = list_dir(\".\");",
    "let bo: bytes = bytes_of([1, 2, x]);",
    "let bo2: bytes = bytes_of([]);",
    "let bo3: bytes = bytes_of(s);",
    "let n2: i64 = abs(value: x);",
    "exit(\"no\");",
    "let o1: Option[i64] = Some(x);",
    "let o2: Option[i64] = None;",
    "let o3: Option[str] = Some(x);",
    "let o4: i64 = None;",
    "let o5: Result[i64, str] = Ok(x);",
    "let o6: Result[i64, str] = Err(\"bad\");",
    "let o7: Option[i64] = None();",
    "let o8: Option[i64] = Some(value: x);",
    "let o9: Option[i64] = Some(1, 2);",
    "let o10: i64 = opt(a: 1, o: None);",
    "let o11: Option[i64] = Some(Some(x));",
    "let o12: [Option[i64]] = [None, Some(1)];",
    "let o13: i64 = opt(a: 1, o: Err(\"e\"));",
    "let o14: Option[i64] = if x > 0 { Some(x) } else { None };",
    "let o15: bool = None == Some(1);",
    "let o16: Option[i64] = Some(nope_name);",
    "let o17: Result[str, i64] = Ok();",
    "let o18: bool = Some(s) == None;",
    "let o19: bool = Some(p) == Some(p);",
    "let n4: i64 = xs.len() + s.len() + b.len() + m.len();",
    "var ys: [i64] = xs;\n    ys.push(x);\n    let last: i64 = ys.pop();\n    ys.truncate(1);",
    "var zs: [str] = [];\n    zs.push(s);\n    zs.pop();",
    "xs.push(1);",
    "[1, 2].push(3);",
    "var mm2: Map[str, i64] = m;\n    mm2.set(key: s, value: x);\n    mm2.remove(s);\n    let got: i64 = mm2.get_or_set(key: \"k\", value: 0);",
    "var mm3: Map[str, i64] = m;\n    mm3.set(s, x);",
    "var mm4: Map[str, i64] = m;\n    mm4.set(key: x, value: s);",
    "var mm5: Map[str, i64] = [:];\n    mm5.set(key: s);",
    "let has: bool = m.has(s) && m.has(key: s);",
    "let g1: Option[i64] = m.get(s);",
    "let ks: [str] = m.keys();\n    let vs: [i64] = m.values();",
    "let up: str = s.to_upper() + s.to_lower() + s.trim();",
    "let cs: [str] = s.chars();",
    "let j: str = s.split(\",\").join(\"-\");",
    "let fd: Option[i64] = s.find(\"a\");\n    let ff: Option[i64] = s.find_from(t: \"a\", at: 1);",
    "let ff2: Option[i64] = s.find_from(\"a\", 1);",
    "let rp: str = s.replace(old: \"a\", new: \"b\");",
    "let rp2: str = s.replace(\"a\");",
    "let rp3: str = s.replace(old: 1, new: \"b\");",
    "let pi: Option[i64] = s.parse_i64();\n    let pf: Option[f64] = s.parse_f64();",
    "let sw: bool = s.starts_with(\"a\") || s.ends_with(\"b\") || s.contains(\"c\");",
    "let tb: bytes = s.to_bytes();\n    let ts: Option[str] = b.to_str();",
    "let hx: str = b.hex();\n    let ta: [i64] = b.to_array();\n    let wa: i64 = b.word_at(0);",
    "let fx: str = f.fixed(2);",
    "let sr: [i64] = xs.sorted().reversed();",
    "let ss: [str] = [s].sorted();",
    "let sf: [f64[m]] = [f].sorted();",
    "let st: [(i64, str)] = [t].sorted();",
    "let sp: [P] = [p].sorted();",
    "let sb: [bool] = [true].sorted();",
    "let xo: i64 = x.xor(3) + x.unsigned_shr(1) + x.wrapping_add(1) + x.mul_hi(2);",
    "let ca: Option[i64] = x.checked_add(1);\n    let cn: Option[i64] = x.checked_neg();",
    "let bl: i64 = x.bit_len() + x.leading_zeros() + x.count_ones() + x.saturating_pow(2);",
    "let ul: bool = x.unsigned_lt(3);\n    let sat: i64 = x.saturating_add(1) + x.swap_bytes();",
    "let tbt: bytes = x.to_byte();",
    "let wb3: bytes = xs.word_bytes(8);",
    "let pm: [i64] = xs.parallel_map(one);",
    "let pm2: [i64] = xs.parallel_map(timed);",
    "let pm3: [i64] = xs.parallel_map(two);",
    "let pm4: [i64] = xs.parallel_map(g);",
    "let bad1: i64 = x.len();",
    "let bad2: i64 = s.lenn();",
    "let bad3: i64 = xs.sum();",
    "let bad4: str = f.fixed(\"2\");",
    "let bad5: i64 = s.len(1);",
    "let bad6: i64 = nope.len();",
    "let bad7: i64 = s.len(value: 1);",
    "let bad8: i64 = t.len();",
    "let bad9: bool = q.xs.has(1);",
    "let bad10: str = x.xor(\"a\");",
    "let bad11: bool = p.b.push(1);",
    "q.xs.push(1);",
    "var qq: Q = q;\n    qq.xs.push(x);\n    qq.xs[0] = qq.xs.pop();",
    "var gg: [[i64]] = [xs];\n    gg[0].push(1);",
    "var mv: Map[str, i64] = m;\n    mv.push(1);",
    "s.len();",
    "let ar: i64 = p.area() + mk(x).area();",
    "let pw: P = p.with(n: x, label: s);",
    "let pw2: P = p.with(x, s);",
    "let pw3: P = p.with(n: x);",
    "p.say();",
    "let pt: i64 = p.tight();",
    "let pa: i64 = p.aera();",
    "let pb: i64 = p.b();",
    "let qf: i64 = q.first() + q.p.area();",
    "p.area();",
    "let ps: i64 = p.push(1);",
    "var pv: P = p;\n    pv.push(1);",
    "print(x, \" {{a}} \", s);",
    "nope.push(1);",
    "let sft: [(f64[m], i64)] = [(f, x)].sorted();",
    "let on: Option[i64] = m.get(s);\n    let ol: i64 = on.len();",
    "let sh: Shape = Shape.Circle(r: 2.0);\n    match sh {\n        Circle(r) => {\n            let _a: f64 = r;\n        }\n        Rect(w, h) => {\n            let _a: f64 = w * h;\n        }\n        Empty => {}\n    }",
    "match Shape.Empty {\n        Circle(r) => {}\n    }",
    "match Color.Red {\n        Red => {}\n        Green => {}\n        Bleu => {\n            let _u: i64 = 1;\n        }\n    }",
    "match Color.Red {\n        Red | Red => {}\n        Green | Blue | Gren => {}\n        Blue => {\n            let _b: i64 = s;\n        }\n    }",
    "match x {\n        Red => {\n            let _z: i64 = 1;\n        }\n        Green(g) => {\n            let _g: i64 = g;\n        }\n    }",
    "match Shape.Empty {\n        Circle(radius) => {}\n        Rect(h: a, w: b) => {}\n        Empty(z) => {}\n    }",
    "match Shape.Empty {\n        Rect(w) => {}\n        Circle(q: z) => {}\n        Empty() => {}\n    }",
    "match Shape.Empty {\n        Rect(w, w) => {}\n        Circle(r: _) | Empty => {}\n    }",
    "match Shape.Empty {\n        Circle(r) | Rect(w: r, h) => {\n            let _h: f64 = h;\n        }\n        Empty => {}\n    }",
    "match Shape.Empty {\n        Rect(w: r, h: _) | Circle(r) => {\n            let _r: f64 = r;\n        }\n        Empty => {}\n    }",
    "match Tok.End {\n        Num(v) | Word(v) => {}\n        End => {}\n    }",
    "match Tok.End {\n        Word(v) | Num => {}\n        End => {}\n    }",
    "match Tok.Num(v: x) {\n        Num(v) => {\n            let _n: i64 = v + x;\n        }\n        Word(v) => {\n            let _w: str = v;\n        }\n    }",
    "match nope {\n        A => {}\n    }",
    "match half(x) {\n        Some(h) => {\n            let _h: i64 = h;\n        }\n        None => {}\n    }",
    "match parse(s) {\n        Ok(n) => {\n            let _n: i64 = n;\n        }\n        Err(e) => {}\n    }",
    "let c: Color = Color.Red;",
    "let c2: Color = Color.Rde;",
    "let sh2: Shape = Shape.Circle;",
    "let sh3: Shape = Shape.Empty();",
    "let sh4: Shape = Shape.Rect(w: 1.0);",
    "let sh5: Shape = Shape.Rect(1.0, 2.0);",
    "let sh6: Shape = Shape.Circle(r: x);",
    "let sh7: Shape = Shape.Empty(1);",
    "let le: LE = LE.One(v: x);",
    "let fe: FileError = FileError.NotFound;",
    "let fe2: FileError = FileError.Lost;",
    "let bad12: i64 = Color.Red.x;",
    "let same: bool = Color.Red == Color.Blue;",
    "let h: i64 = half(x) else {\n        panic(\"odd\");\n    };",
    "let pv: i64 = parse(s) else why {\n        panic(why);\n    };",
    "let ne: i64 = half(x) else why {\n        panic(\"n\");\n    };",
    "let nl: i64 = x else {\n        panic(\"n\");\n    };\n    let _n2: i64 = nl;",
    "let nt: str = half(x) else {\n        panic(\"n\");\n    };",
    "let nleave: i64 = half(x) else {\n        let _z: i64 = 1;\n    };",
    "for e in xs {\n        let he: i64 = half(e) else {\n            continue;\n        };\n        let _u: i64 = he;\n    }",
    "var av: i64 = 0;\n    av = half(x) else {\n        panic(\"odd\");\n    };\n    let _w: i64 = av;",
    "var axs: [i64] = xs;\n    axs[0] = half(x) else {\n        panic(\"odd\");\n    };",
    "var as2: str = s;\n    as2 = half(x) else {\n        panic(\"odd\");\n    };",
    "var as3: i64 = 0;\n    as3 = x else {\n        panic(\"odd\");\n    };",
    "var as4: i64 = 0;\n    as4 = half(x) else {\n        let _q: i64 = 1;\n    };",
    "let (pa, pb): (i64, str) = t;",
    "let (pa2, _): (i64, str) = pair(x);\n    let _u: i64 = pa2;",
    "let (one1): (i64, str) = t;",
    "let (na, nb): i64 = x;\n    let _nn: i64 = na;",
    "var (ma, mb): (i64, str) = t;\n    ma = 1;\n    let _m: str = mb;",
    "var (mc): (i64) = x;",
    "let (oa, ob): (i64, str) = maybe_pair(x) else {\n        panic(\"none\");\n    };\n    let _o: str = ob + \"{oa}\";",
    "let (oc, od): (i64, str) = half(x) else {\n        panic(\"none\");\n    };",
    "let (oe, og): (i64, str) = t else {\n        panic(\"none\");\n    };",
    "var ap: i64 = 0;\n    var bp: str = \"\";\n    (ap, bp) = t;\n    let _c: str = bp + \"{ap}\";",
    "var aq: i64 = 0;\n    (aq, nope2) = (s, nope3);",
    "var ar2: [i64] = xs;\n    (ar2[0], ar2[1]) = (1, 2);",
    "var at2: i64 = 0;\n    (at2, at2) = (s, 1);",
    "for (fa, fb) in [t, t] {\n        let _u: str = fb + \"{fa}\";\n    }",
    "for (fa, fb, fc) in [t] {}",
    "for (fa, fb) in xs {}",
    "for (_, fb) in [t] {\n        let _u: str = fb;\n    }",
    "let tq: i64 = half(x)?;",
    "let tr: i64 = parse(s)?;",
    "let ts: i64 = (half(x)?) + 1;",
    "match Color.Red {\n        Red | Bleu => {}\n    }",
    "match Color.Red {\n        Red => {\n            let lit: fn(i64) -> i64 = fn(y: i64) -> i64 {\n                return y;\n            };\n        }\n        Green | Blue => {}\n    }",
    "let lf: i64 = half(x) else {\n        let lit2: fn(i64) -> i64 = fn(y: i64) -> i64 {\n            return y;\n        };\n        panic(\"n\");\n    };",
    "let Color: P = p;\n    let cx: i64 = Color.a;",
    "match Shape.Empty {\n        Circle(r) | Rect(w, h: _) => {}\n        Empty => {}\n    }",
    "match Color.Red {\n        Red => {}\n        Red => {}\n        Red => {}\n        Green | Blue => {}\n    }",
    "var hv: i64 = half(x) else {\n        panic(\"odd\");\n    };\n    let _hv: i64 = hv;",
    "for (fa, fb) in [t] {\n        let _u: str = fb;\n    }",
];

/// The names the generated files import from each other.
const BODY_IMPORTS: &[&str] =
    &["lc", "LP", "LN", "lc", "LP", "LN", "P", "hidden_fn", "missing", "lp", "lp", "LE", "Hid", "LE"];

/// Programs of three files (a root importing two modules, one of them importing the other), each
/// file some items and functions whose bodies are generated statements.
fn body_programs(work: &Path, count: usize) -> Vec<PathBuf> {
    let mut x: u64 = 105;
    let mut next = |n: usize| {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 33) as usize % n.max(1)
    };
    let mut roots = Vec::new();
    for k in 0..count {
        let dir = work.join(format!("b{k:04}"));
        std::fs::create_dir_all(dir.join("lib")).unwrap();
        for (file, targets) in [("main.anv", &["a", "lib.c"][..]), ("a.anv", &["lib.c"][..]), ("lib/c.anv", &[][..])] {
            let mut text = String::new();
            if !targets.is_empty() && next(3) > 0 {
                for _ in 0..1 + next(2) {
                    let module = targets[next(targets.len())];
                    let names: Vec<&str> = (0..1 + next(3)).map(|_| BODY_IMPORTS[next(BODY_IMPORTS.len())]).collect();
                    text.push_str(&format!("import {module}.{{{}}};\n", names.join(", ")));
                }
            }
            if targets.is_empty() {
                text.push_str(BODY_LIB);
            }
            for piece in BODY_PRELUDE {
                if next(8) > 0 {
                    text.push_str(piece);
                }
            }
            for _ in 0..next(4) {
                let piece = if next(3) == 0 {
                    BODY_BROKEN[next(BODY_BROKEN.len())]
                } else {
                    BODY_ITEMS[next(BODY_ITEMS.len())]
                };
                text.push_str(piece);
            }
            for f in 0..1 + next(3) {
                text.push_str(&format!("fn g{f}{}", BODY_HEADS[next(BODY_HEADS.len())]));
                if next(2) == 0 {
                    text.push_str("    var v: i64 = x;\n");
                }
                for _ in 0..next(7) {
                    text.push_str(&format!("    {}\n", BODY_STMTS[next(BODY_STMTS.len())]));
                }
                text.push_str(BODY_ENDS[next(BODY_ENDS.len())]);
                text.push_str("}\n");
            }
            std::fs::write(dir.join(file), text).unwrap();
        }
        roots.push(dir.join("main.anv"));
    }
    roots
}

#[test]
fn the_bodies_written_in_anvil_say_what_the_compiler_does() {
    let r = root();
    let mut files = Vec::new();
    for dir in ["examples", "tests", "bench", "crates/anvil_front/std", "selfhost"] {
        programs(&r.join(dir), &mut files);
    }
    files.sort();
    let repo = files.len();
    let work = std::env::temp_dir().join(format!("anvil-selfhost-bodies-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    files.extend(body_programs(&work, 800));
    let mut expected = Vec::new();
    for p in &files {
        let text = std::fs::read_to_string(p).unwrap();
        let shown = p.strip_prefix(&r).unwrap_or(p).to_string_lossy().replace('\\', "/");
        let want = format!("== {shown}\n{}", body_dump(&shown, &text));
        expected.push((shown, text, want));
    }
    // Programs of the repository reach their bodies when they use only what this layer checks; the
    // generated ones nearly all do, and between them have every error of it.
    let reached = |e: &&(String, String, String)| e.2.contains("\nmain ");
    let in_repo = expected[..repo].iter().filter(reached).count();
    let generated = &expected[repo..];
    let reached_generated = generated.iter().filter(reached).count();
    assert!(in_repo >= 330, "only {in_repo} files of the repository reach their bodies");
    assert!(reached_generated > 700, "only {reached_generated} of 800 generated programs reach their bodies");
    let codes = [
        "E0200", "E0201", "E0202", "E0300", "E0301", "E0302", "E0303", "E0304", "E0305", "E0306", "E0310", "E0311",
        "E0320", "E0321", "E0322", "E0323", "E0330", "E0331", "E0333", "E0334", "E0340", "E0341", "E0350", "E0370",
        "E0360", "E0380", "E0390", "E0392", "E0393", "E0352", "E0400", "E0401", "E0402", "E0403", "E0404", "E0405",
        "E0406", "E0407", "E0408", "E0411", "E0412", "E0413", "E0414", "E0416", "E0500", "E0501", "E0502", "E0603",
        "E0604", "E0606",
    ];
    for code in codes {
        let n = generated.iter().filter(|e| e.2.contains(&format!("error[{code}]"))).count();
        assert!(n >= 10, "only {n} generated programs have {code}");
    }
    let driver = "selfhost/bodydump.anv";
    let exe = work.join(format!("bodydump{}", std::env::consts::EXE_SUFFIX));
    let built = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["build", driver, "-o"])
        .arg(&exe)
        .current_dir(&r)
        .output()
        .unwrap();
    assert!(built.status.success(), "{driver} does not build: {}", String::from_utf8_lossy(&built.stderr));
    let run_with = |list: &[(String, String, String)], how: &mut Command| -> String {
        let text: String = list.iter().map(|e| format!("{}\n", e.0)).collect();
        let list_path = work.join("files.txt");
        std::fs::write(&list_path, &text).unwrap();
        let out = how.arg(&list_path).arg("crates/anvil_front/std/").output().unwrap();
        assert!(out.status.success(), "{driver} failed: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    let native = run_with(&expected, Command::new(&exe).current_dir(&r));
    let few: Vec<_> = expected
        .iter()
        .filter(|e| e.0.starts_with("selfhost/") || e.0.starts_with("tests/errors/E03") || e.0.contains("/b00"))
        .cloned()
        .collect();
    assert!(few.len() > 100);
    let interpreted =
        run_with(&few, Command::new(env!("CARGO_BIN_EXE_anvil")).args(["run", driver, "--"]).current_dir(&r));
    std::fs::remove_dir_all(&work).ok();
    compare(&expected, &native, &format!("{driver}'s native build"));
    compare(&few, &interpreted, &format!("{driver} interpreted"));
}
