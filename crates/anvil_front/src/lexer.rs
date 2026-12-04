use crate::diag::{Diagnostic, FixKind};
use crate::span::Span;

#[derive(Clone, Debug, PartialEq)]
pub enum Tok {
    Ident(String),
    Int(i64),
    Float(f64),
    Str(String),
    /// `b"..."`: bytes, any of them, written with `\xNN`.
    Bytes(Vec<u8>),
    /// A string with `{expr}` parts; each code part is its own token list ending in Eof.
    Interp(Vec<LexPart>),
    // keywords
    Allow,
    Import,
    Pub,
    Fn,
    Enum,
    Match,
    Let,
    Var,
    If,
    Else,
    While,
    For,
    In,
    Return,
    Break,
    Continue,
    Struct,
    Unit,
    Const,
    Test,
    Requires,
    Ensures,
    Uses,
    Noalloc,
    Extern,
    Export,
    Interface,
    SelfValue,
    True,
    False,
    Result,
    // punctuation
    LParen,
    RParen,
    LBrace,
    RBrace,
    LBracket,
    RBracket,
    Comma,
    Colon,
    Semi,
    Dot,
    DotDot,
    Arrow,
    FatArrow,
    Question,
    Assign,
    EqEq,
    NotEq,
    Lt,
    Le,
    Gt,
    Ge,
    Plus,
    Minus,
    Star,
    Slash,
    Percent,
    Caret,
    Bang,
    AndAnd,
    OrOr,
    Amp,
    Pipe,
    Tilde,
    Shl,
    Shr,
    Eof,
}

impl Tok {
    pub fn describe(&self) -> String {
        match self {
            Tok::Ident(s) => format!("identifier `{s}`"),
            Tok::Int(v) => format!("integer `{v}`"),
            Tok::Float(v) => format!("float `{v}`"),
            Tok::Str(_) | Tok::Interp(_) => "string literal".into(),
            Tok::Bytes(_) => "bytes literal".into(),
            Tok::Eof => "end of file".into(),
            other => format!("`{}`", other.text()),
        }
    }

    pub fn text(&self) -> &'static str {
        match self {
            Tok::Fn => "fn",
            Tok::Enum => "enum",
            Tok::Match => "match",
            Tok::Let => "let",
            Tok::Var => "var",
            Tok::If => "if",
            Tok::Else => "else",
            Tok::While => "while",
            Tok::For => "for",
            Tok::In => "in",
            Tok::Return => "return",
            Tok::Break => "break",
            Tok::Continue => "continue",
            Tok::Struct => "struct",
            Tok::Unit => "unit",
            Tok::Const => "const",
            Tok::Test => "test",
            Tok::Allow => "allow",
            Tok::Import => "import",
            Tok::Pub => "pub",
            Tok::Requires => "requires",
            Tok::Ensures => "ensures",
            Tok::Uses => "uses",
            Tok::Noalloc => "noalloc",
            Tok::Extern => "extern",
            Tok::Export => "export",
            Tok::Interface => "interface",
            Tok::SelfValue => "self",
            Tok::True => "true",
            Tok::False => "false",
            Tok::Result => "result",
            Tok::LParen => "(",
            Tok::RParen => ")",
            Tok::LBrace => "{",
            Tok::RBrace => "}",
            Tok::LBracket => "[",
            Tok::RBracket => "]",
            Tok::Comma => ",",
            Tok::Colon => ":",
            Tok::Semi => ";",
            Tok::Dot => ".",
            Tok::DotDot => "..",
            Tok::Arrow => "->",
            Tok::FatArrow => "=>",
            Tok::Question => "?",
            Tok::Assign => "=",
            Tok::EqEq => "==",
            Tok::NotEq => "!=",
            Tok::Lt => "<",
            Tok::Le => "<=",
            Tok::Gt => ">",
            Tok::Ge => ">=",
            Tok::Plus => "+",
            Tok::Minus => "-",
            Tok::Star => "*",
            Tok::Slash => "/",
            Tok::Percent => "%",
            Tok::Caret => "^",
            Tok::Bang => "!",
            Tok::AndAnd => "&&",
            Tok::OrOr => "||",
            Tok::Amp => "&",
            Tok::Pipe => "|",
            Tok::Tilde => "~",
            Tok::Shl => "<<",
            Tok::Shr => ">>",
            Tok::Ident(_) | Tok::Int(_) | Tok::Float(_) | Tok::Str(_) | Tok::Bytes(_) | Tok::Interp(_) | Tok::Eof => "",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LexPart {
    Lit(String),
    Code(Vec<Token>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Token {
    pub tok: Tok,
    pub span: Span,
}

/// Every keyword, for completion (a test checks each is one).
pub const KEYWORDS: &[&str] = &[
    "allow",
    "import",
    "pub",
    "fn",
    "enum",
    "match",
    "let",
    "var",
    "if",
    "else",
    "while",
    "for",
    "in",
    "return",
    "break",
    "continue",
    "struct",
    "unit",
    "const",
    "test",
    "requires",
    "ensures",
    "uses",
    "noalloc",
    "extern",
    "export",
    "interface",
    "self",
    "true",
    "false",
    "result",
];

pub(crate) fn keyword(s: &str) -> Option<Tok> {
    Some(match s {
        "allow" => Tok::Allow,
        "import" => Tok::Import,
        "pub" => Tok::Pub,
        "fn" => Tok::Fn,
        "enum" => Tok::Enum,
        "match" => Tok::Match,
        "let" => Tok::Let,
        "var" => Tok::Var,
        "if" => Tok::If,
        "else" => Tok::Else,
        "while" => Tok::While,
        "for" => Tok::For,
        "in" => Tok::In,
        "return" => Tok::Return,
        "break" => Tok::Break,
        "continue" => Tok::Continue,
        "struct" => Tok::Struct,
        "unit" => Tok::Unit,
        "const" => Tok::Const,
        "test" => Tok::Test,
        "requires" => Tok::Requires,
        "ensures" => Tok::Ensures,
        "uses" => Tok::Uses,
        "noalloc" => Tok::Noalloc,
        "extern" => Tok::Extern,
        "export" => Tok::Export,
        "interface" => Tok::Interface,
        "self" => Tok::SelfValue,
        "true" => Tok::True,
        "false" => Tok::False,
        "result" => Tok::Result,
        _ => return None,
    })
}

pub fn lex(text: &str) -> Result<Vec<Token>, Diagnostic> {
    if text.starts_with('\u{feff}') {
        let span = Span::new(0, '\u{feff}'.len_utf8());
        return Err(Diagnostic::new("E0001", span, "the file starts with a byte-order mark")
            .note("some editors and PowerShell 5.1's `Set-Content -Encoding UTF8` write one", None)
            .fix1(FixKind::Mechanical, "remove it", span, ""));
    }
    lex_range(text, 0, text.len())
}

/// Lexes `text`, reporting every brace error in a string at once rather than one per run: each is
/// blanked out (spaces of the same length, so later spans stay right) and lexing starts again.
/// Stops at the first other error, which it reports after them.
pub fn lex_all(text: &str) -> Result<Vec<Token>, Vec<Diagnostic>> {
    let mut found = Vec::new();
    let mut blanked = std::borrow::Cow::Borrowed(text);
    loop {
        match lex(&blanked) {
            Ok(toks) if found.is_empty() => return Ok(toks),
            Ok(_) => return Err(found),
            Err(d) if d.code == "E0004" && found.len() < 100 => {
                let (from, to) = (d.span.start, d.span.end);
                let mut owned = blanked.into_owned();
                owned.replace_range(from..to, &" ".repeat(to - from));
                blanked = std::borrow::Cow::Owned(owned);
                found.push(d);
            }
            Err(d) => {
                found.push(d);
                return Err(found);
            }
        }
    }
}

/// Lexes text[start..end]; spans stay relative to the whole text. Used again for `{expr}` parts.
pub(crate) fn lex_range(text: &str, start: usize, end: usize) -> Result<Vec<Token>, Diagnostic> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = start;
    while i < end {
        let c = bytes[i];
        if c == b' ' || c == b'\t' || c == b'\n' || c == b'\r' {
            i += 1;
            continue;
        }
        if c == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        if c == b'b' && bytes.get(i + 1) == Some(&b'"') {
            out.push(lex_bytes(text, &mut i)?);
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            let tok = keyword(word).unwrap_or_else(|| Tok::Ident(word.to_string()));
            out.push(Token { tok, span: Span::new(start, i) });
            continue;
        }
        // After a `.`, digits name a tuple's part: `t.0.1` is parts 0 then 1, never the float 0.1.
        if c.is_ascii_digit() && out.last().is_some_and(|t| t.tok == Tok::Dot) {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            let span = Span::new(start, i);
            let v: i64 = text[start..i]
                .parse()
                .map_err(|_| Diagnostic::new("E0003", span, "a tuple has no part this far along"))?;
            out.push(Token { tok: Tok::Int(v), span });
            continue;
        }
        if c.is_ascii_digit() {
            out.push(lex_number(text, &mut i)?);
            continue;
        }
        if c == b'"' {
            out.push(lex_string(text, &mut i)?);
            continue;
        }
        if c == b'`' {
            out.push(lex_raw(text, &mut i)?);
            continue;
        }
        if c == b'\'' {
            out.push(lex_char(text, &mut i)?);
            continue;
        }
        let two = if i + 1 < end { text.get(i..i + 2).unwrap_or("") } else { "" };
        let tok2 = match two {
            ".." => Some(Tok::DotDot),
            "->" => Some(Tok::Arrow),
            "=>" => Some(Tok::FatArrow),
            "==" => Some(Tok::EqEq),
            "!=" => Some(Tok::NotEq),
            "<=" => Some(Tok::Le),
            ">=" => Some(Tok::Ge),
            "&&" => Some(Tok::AndAnd),
            "||" => Some(Tok::OrOr),
            "<<" => Some(Tok::Shl),
            ">>" => Some(Tok::Shr),
            _ => None,
        };
        if let Some(tok) = tok2 {
            i += 2;
            out.push(Token { tok, span: Span::new(start, i) });
            continue;
        }
        let tok = match c {
            b'(' => Tok::LParen,
            b')' => Tok::RParen,
            b'{' => Tok::LBrace,
            b'}' => Tok::RBrace,
            b'[' => Tok::LBracket,
            b']' => Tok::RBracket,
            b',' => Tok::Comma,
            b':' => Tok::Colon,
            b';' => Tok::Semi,
            b'.' => Tok::Dot,
            b'=' => Tok::Assign,
            b'<' => Tok::Lt,
            b'>' => Tok::Gt,
            b'+' => Tok::Plus,
            b'-' => Tok::Minus,
            b'*' => Tok::Star,
            b'/' => Tok::Slash,
            b'%' => Tok::Percent,
            b'^' => Tok::Caret,
            b'!' => Tok::Bang,
            b'?' => Tok::Question,
            b'&' => Tok::Amp,
            b'|' => Tok::Pipe,
            b'~' => Tok::Tilde,
            _ => {
                let ch = text[i..].chars().next().unwrap();
                let span = Span::new(i, i + ch.len_utf8());
                return Err(Diagnostic::new("E0001", span, format!("unexpected character `{ch}`")));
            }
        };
        i += 1;
        out.push(Token { tok, span: Span::new(start, i) });
    }
    out.push(Token { tok: Tok::Eof, span: Span::new(end, end) });
    Ok(out)
}

/// The `//` comments of `text`, each from `//` to the end of its line (not including the line
/// break). Strings are skipped, so `"a // b"` is not a comment. The formatter puts them back.
pub fn comments(text: &str) -> Vec<Span> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            // A bytes literal has no interpolation: its braces are bytes.
            b'"' if i > 0
                && bytes[i - 1] == b'b'
                && (i < 2 || !(bytes[i - 2].is_ascii_alphanumeric() || bytes[i - 2] == b'_')) =>
            {
                i = bytes_end(bytes, i).unwrap_or_else(|| text[i..].find('\n').map_or(bytes.len(), |n| i + n));
            }
            b'"' => {
                i = string_end(bytes, i).unwrap_or_else(|| text[i..].find('\n').map_or(bytes.len(), |n| i + n));
            }
            b'`' => i = text[i + 1..].find('`').map_or(bytes.len(), |n| i + n + 2),
            // `'"'` opens no string; a broken literal stops the lexer before this is asked.
            b'\'' => i += if bytes.get(i + 1) == Some(&b'\\') { 4 } else { 3 },
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                let mut end = text[i..].find('\n').map_or(bytes.len(), |n| i + n);
                if end > i && bytes[end - 1] == b'\r' {
                    end -= 1;
                }
                out.push(Span::new(i, end));
                i = end;
            }
            _ => i += 1,
        }
    }
    out
}

/// Index just past the bytes literal whose `"` is at `start`, or None if it does not close on its line.
fn bytes_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    loop {
        match *bytes.get(i)? {
            b'\n' => return None,
            b'"' => return Some(i + 1),
            b'\\' => i += 2,
            _ => i += 1,
        }
    }
}

/// The value of the two hex digits after `\x` at `at` (the `\`), or None.
/// `end`, moved on past the rest of a character it falls inside, and at most the end: a span
/// that ends inside one cannot be shown (round seventeen's `"\é"` stopped every command).
fn whole_chars(bytes: &[u8], end: usize) -> usize {
    let mut end = end.min(bytes.len());
    while end < bytes.len() && bytes[end] & 0xC0 == 0x80 {
        end += 1;
    }
    end
}

fn hex_escape(bytes: &[u8], at: usize) -> Option<u8> {
    let digit = |b: u8| (b as char).to_digit(16);
    Some((digit(*bytes.get(at + 2)?)? * 16 + digit(*bytes.get(at + 3)?)?) as u8)
}

/// `b"..."` starting at the `b`: bytes, no interpolation; escapes `\n \r \t \" \\ \0 \xNN`.
fn lex_bytes(text: &str, i: &mut usize) -> Result<Token, Diagnostic> {
    let bytes = text.as_bytes();
    let start = *i;
    *i += 2;
    let mut out = Vec::new();
    loop {
        match bytes.get(*i) {
            None | Some(b'\n') => {
                return Err(Diagnostic::new("E0002", Span::new(start, *i), "unterminated bytes literal"));
            }
            Some(&c) if c < 0x20 && c != b'\t' => return Err(raw_control(c, *i)),
            Some(b'"') => {
                *i += 1;
                break;
            }
            Some(b'\\') => {
                let (b, len) = match bytes.get(*i + 1) {
                    Some(b'n') => (b'\n', 2),
                    Some(b'r') => (b'\r', 2),
                    Some(b't') => (b'\t', 2),
                    Some(b'"') => (b'"', 2),
                    Some(b'\\') => (b'\\', 2),
                    Some(b'0') => (0, 2),
                    Some(b'x') => match hex_escape(bytes, *i) {
                        Some(v) => (v, 4),
                        None => {
                            return Err(Diagnostic::new(
                                "E0002",
                                Span::new(*i, whole_chars(bytes, *i + 4)),
                                "`\\x` takes two hex digits: `\\x00` to `\\xff`",
                            ))
                        }
                    },
                    _ => {
                        return Err(Diagnostic::new(
                            "E0002",
                            Span::new(*i, whole_chars(bytes, *i + 2)),
                            "unknown escape; valid escapes in bytes are \\n \\r \\t \\\" \\\\ \\0 \\xNN",
                        ))
                    }
                };
                out.push(b);
                *i += len;
            }
            Some(&b) => {
                out.push(b);
                *i += 1;
            }
        }
    }
    Ok(Token { tok: Tok::Bytes(out), span: Span::new(start, *i) })
}

/// Index just past the string literal starting at `start` (a `"`), or None if it does not close
/// on its line. Only finds the end; lex_string reports what is wrong inside.
fn string_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start + 1;
    loop {
        match *bytes.get(i)? {
            b'\n' => return None,
            b'"' => return Some(i + 1),
            b'\\' => i += 2,
            b'{' if bytes.get(i + 1) == Some(&b'{') => i += 2,
            b'{' => {
                i += 1;
                loop {
                    match *bytes.get(i)? {
                        b'\n' => return None,
                        b'"' => i = string_end(bytes, i)?,
                        b'}' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
            }
            _ => i += 1,
        }
    }
}

/// A control character written as itself in a string or bytes literal, at `at`: round sixteen's
/// route had carriage returns from a shell edit sit unseen in seven literals until a test's output
/// showed `\r\n`. A tab may stand as itself; the others are written as escapes.
fn raw_control(c: u8, at: usize) -> Diagnostic {
    let escape = match c {
        b'\r' => "\\r".to_string(),
        0 => "\\0".to_string(),
        _ => format!("\\x{c:02x}"),
    };
    let what = if c == b'\r' { "a carriage return (CR)".to_string() } else { format!("control character {c:#04x}") };
    let span = Span::new(at, at + 1);
    Diagnostic::new("E0002", span, format!("{what} written as itself in a string literal; write it as `{escape}`"))
        .note("only a tab may stand as itself; a line break or CR in a file is easy to put there unseen", None)
        .fix1(FixKind::Mechanical, format!("write it as `{escape}`"), span, &escape)
}

/// A string literal starting at `"`. `{expr}` interpolates; `{{` and `}}` are literal braces.
fn lex_string(text: &str, i: &mut usize) -> Result<Token, Diagnostic> {
    let bytes = text.as_bytes();
    let start = *i;
    *i += 1;
    let mut parts = Vec::new();
    let mut s = String::new();
    loop {
        match bytes.get(*i) {
            None | Some(b'\n') => {
                // No fix: where the string should end is a guess, and a wrong guess compiles.
                return Err(Diagnostic::new("E0002", Span::new(start, *i), "unterminated string literal"));
            }
            Some(&c) if c < 0x20 && c != b'\t' => return Err(raw_control(c, *i)),
            Some(b'"') => {
                *i += 1;
                break;
            }
            Some(b'\\') => {
                let (esc, len) = match bytes.get(*i + 1) {
                    Some(b'n') => ('\n', 2),
                    Some(b'r') => ('\r', 2),
                    Some(b't') => ('\t', 2),
                    Some(b'"') => ('"', 2),
                    Some(b'\\') => ('\\', 2),
                    Some(b'0') => ('\0', 2),
                    // A str is UTF-8, so `\x` names one of its first 128 characters; other bytes
                    // belong in a bytes literal.
                    Some(b'x') => match hex_escape(bytes, *i) {
                        Some(v) if v < 0x80 => (v as char, 4),
                        _ => {
                            return Err(Diagnostic::new(
                                "E0002",
                                Span::new(*i, whole_chars(bytes, *i + 4)),
                                "`\\x` in a str takes `\\x00` to `\\x7f`: a str is UTF-8",
                            )
                            .note("for any byte, write a bytes literal: b\"\\xff\"", None))
                        }
                    },
                    _ => {
                        return Err(Diagnostic::new(
                            "E0002",
                            Span::new(*i, whole_chars(bytes, *i + 2)),
                            "unknown escape; valid escapes are \\n \\r \\t \\\" \\\\ \\0 \\xNN",
                        ))
                    }
                };
                s.push(esc);
                *i += len;
            }
            Some(b'{') if bytes.get(*i + 1) == Some(&b'{') => {
                s.push('{');
                *i += 2;
            }
            Some(b'}') if bytes.get(*i + 1) == Some(&b'}') => {
                s.push('}');
                *i += 2;
            }
            Some(b'}') => {
                let span = Span::new(*i, *i + 1);
                return Err(Diagnostic::new("E0004", span, "a `}` in a string is written `}}`")
                    .note("or write the text as a raw string between backticks, which has no interpolation", None)
                    .fix1(FixKind::Mechanical, "double it", span, "}}"));
            }
            Some(b'{') => {
                let open = *i;
                let mut j = open + 1;
                let unclosed = |j: usize| {
                    let d = Diagnostic::new(
                        "E0004",
                        Span::new(open, j),
                        "`{` in a string starts an interpolation that must close with `}` on the same line, \
                         with no braces inside",
                    )
                    .note(
                        "write `{{` for a literal `{`; text full of braces, such as JSON, reads better as a raw \
                         string between backticks, which has no interpolation: `{\"a\": 1}`",
                        None,
                    );
                    // With no `}` on the line it cannot be an interpolation.
                    let line = text[open..].split('\n').next().unwrap_or("");
                    if line.contains('}') {
                        return d;
                    }
                    d.fix1(FixKind::Mechanical, "double it", Span::new(open, open + 1), "{{")
                };
                loop {
                    match bytes.get(j) {
                        Some(b'}') => break,
                        // A string inside the expression, as in "{f("x")}"; it may interpolate too.
                        Some(b'"') => j = string_end(bytes, j).ok_or_else(|| unclosed(j))?,
                        None | Some(b'\n') | Some(b'{') => return Err(unclosed(j)),
                        Some(_) => j += 1,
                    }
                }
                if text[open + 1..j].trim().is_empty() {
                    let span = Span::new(open, j + 1);
                    let doubled = format!("{{{}}}", &text[open..j + 1]);
                    return Err(Diagnostic::new("E0004", span, "empty `{}` in a string")
                        .note("put an expression inside, or write `{{}}` for literal braces", None)
                        .fix1(FixKind::Mechanical, "write the braces as literal ones", span, &doubled));
                }
                // `"a{2}"` interpolates the number 2, which writes what the literal already says:
                // nobody means it, and someone writing braces would not see the mistake.
                let inner = text[open + 1..j].trim();
                let digits = inner.strip_prefix('-').unwrap_or(inner);
                let literal = inner == "true"
                    || inner == "false"
                    || (digits.starts_with(|c: char| c.is_ascii_digit())
                        && digits.chars().all(|c| c.is_ascii_digit() || c == '_'));
                if literal {
                    let span = Span::new(open, j + 1);
                    let doubled = format!("{{{}}}", &text[open..j + 1]);
                    return Err(Diagnostic::new(
                        "E0004",
                        span,
                        format!(
                            "`{{{inner}}}` in a string interpolates the literal {inner}, which writes just `{inner}`"
                        ),
                    )
                    .note("write `{{` and `}}` for literal braces, or the text itself without them", None)
                    .fix1(FixKind::Mechanical, "write the braces as literal ones", span, &doubled));
                }
                if !s.is_empty() {
                    parts.push(LexPart::Lit(std::mem::take(&mut s)));
                }
                parts.push(LexPart::Code(lex_range(text, open + 1, j)?));
                *i = j + 1;
            }
            Some(_) => {
                let ch = text[*i..].chars().next().unwrap();
                s.push(ch);
                *i += ch.len_utf8();
            }
        }
    }
    let span = Span::new(start, *i);
    if parts.is_empty() {
        return Ok(Token { tok: Tok::Str(s), span });
    }
    if !s.is_empty() {
        parts.push(LexPart::Lit(s));
    }
    Ok(Token { tok: Tok::Interp(parts), span })
}

/// `` `text` ``: exactly the characters between the backticks, line breaks included (a CRLF as a
/// line feed, so the value does not depend on how the file was saved).
/// `'*'`: the number of one ASCII character, as an i64.
fn lex_char(text: &str, i: &mut usize) -> Result<Token, Diagnostic> {
    let start = *i;
    let rest = &text[start + 1..];
    let bad = |message: String| Err(Diagnostic::new("E0002", Span::new(start, start + 1), message));
    let (value, len) = match rest.chars().next() {
        Some('\\') => match rest[1..].chars().next() {
            Some('n') => (10, 2),
            Some('r') => (13, 2),
            Some('t') => (9, 2),
            Some('\\') => (92, 2),
            Some('\'') => (39, 2),
            _ => {
                return bad("unknown escape in a character literal; valid escapes are \\n \\r \\t \\\\ \\'".to_string())
            }
        },
        Some(c) if c.is_ascii() && c != '\'' && c != '\n' => (c as i64, 1),
        Some(c) if !c.is_ascii() => return bad(format!("`{c}` is not ASCII; a character literal is one byte")),
        _ => return bad("a character literal holds one character".to_string()),
    };
    if rest.as_bytes().get(len) != Some(&b'\'') {
        return bad("a character literal holds one character; text is written in double quotes".to_string());
    }
    *i = start + len + 2;
    Ok(Token { tok: Tok::Int(value), span: Span::new(start, *i) })
}

fn lex_raw(text: &str, i: &mut usize) -> Result<Token, Diagnostic> {
    let start = *i;
    let Some(n) = text[start + 1..].find('`') else {
        return Err(Diagnostic::new(
            "E0002",
            Span::new(start, start + 1),
            "unterminated raw string: no closing backtick",
        ));
    };
    *i = start + n + 2;
    let s = text[start + 1..start + 1 + n].replace("\r\n", "\n");
    Ok(Token { tok: Tok::Str(s), span: Span::new(start, *i) })
}

fn lex_number(text: &str, i: &mut usize) -> Result<Token, Diagnostic> {
    let bytes = text.as_bytes();
    let start = *i;
    // `0xFF`, `0b1010`: 64 bits written out, read as the i64 with those bits.
    if bytes[start] == b'0' && matches!(bytes.get(start + 1), Some(b'x' | b'X' | b'b' | b'B')) {
        let radix = if matches!(bytes[start + 1], b'x' | b'X') { 16 } else { 2 };
        *i += 2;
        while *i < bytes.len() && ((bytes[*i] as char).is_digit(radix) || bytes[*i] == b'_') {
            *i += 1;
        }
        let span = Span::new(start, *i);
        if bytes.get(*i).is_some_and(|b| b.is_ascii_alphanumeric()) {
            return Err(Diagnostic::new("E0003", span, "this digit does not belong to the literal")
                .note("hex literals use 0-9 and a-f, binary literals 0 and 1", None));
        }
        let clean: String = text[start + 2..*i].chars().filter(|c| *c != '_').collect();
        if clean.is_empty() {
            return Err(Diagnostic::new("E0003", span, "the literal has no digits"));
        }
        let bits = u64::from_str_radix(&clean, radix)
            .map_err(|_| Diagnostic::new("E0003", span, "the literal has more than 64 bits"))?;
        return Ok(Token { tok: Tok::Int(bits as i64), span });
    }
    let digits = |i: &mut usize| {
        while *i < bytes.len() && (bytes[*i].is_ascii_digit() || bytes[*i] == b'_') {
            *i += 1;
        }
    };
    digits(i);
    let mut is_float = false;
    // `1..5` is a range and `6.xor(3)` a method call, not floats.
    let after = bytes.get(*i + 1).copied();
    if bytes.get(*i) == Some(&b'.')
        && after != Some(b'.')
        && !after.is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
    {
        is_float = true;
        *i += 1;
        if !bytes.get(*i).is_some_and(|b| b.is_ascii_digit()) {
            let span = Span::new(start, *i);
            return Err(Diagnostic::new("E0003", span, "a float needs digits after the point").fix1(
                FixKind::Mechanical,
                "add a zero",
                span.at_end(),
                "0",
            ));
        }
        digits(i);
    }
    if matches!(bytes.get(*i), Some(b'e') | Some(b'E')) {
        is_float = true;
        *i += 1;
        if matches!(bytes.get(*i), Some(b'+') | Some(b'-')) {
            *i += 1;
        }
        if !bytes.get(*i).is_some_and(|b| b.is_ascii_digit()) {
            return Err(Diagnostic::new("E0003", Span::new(start, *i), "exponent needs digits"));
        }
        digits(i);
    }
    let span = Span::new(start, *i);
    if bytes.get(*i).is_some_and(|b| b.is_ascii_alphabetic() || *b == b'_') {
        let mut j = *i;
        while j < bytes.len() && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'_') {
            j += 1;
        }
        return Err(Diagnostic::new("E0003", Span::new(start, j), "number literal followed by letters")
            .note("units on floats are written in brackets: 9.81[m/s^2]", None));
    }
    let clean: String = text[start..*i].chars().filter(|c| *c != '_').collect();
    if is_float {
        let v: f64 = clean.parse().map_err(|_| Diagnostic::new("E0003", span, "invalid float literal"))?;
        if !v.is_finite() {
            return Err(Diagnostic::new("E0003", span, "float literal is too large to represent"));
        }
        Ok(Token { tok: Tok::Float(v), span })
    } else {
        let v: i64 = clean.parse().map_err(|_| {
            let d = Diagnostic::new("E0003", span, "integer literal does not fit in i64");
            // `-9223372036854775808` is `-` applied to a literal one too big (round fifteen's
            // machine wanted the least i64 among its test values).
            if clean == "9223372036854775808" {
                d.note("the least i64 is `-9223372036854775807 - 1`, or `0x8000_0000_0000_0000`", None)
            } else {
                d.note("an i64 is from -9223372036854775807 - 1 to 9223372036854775807", None)
            }
        })?;
        Ok(Token { tok: Tok::Int(v), span })
    }
}
