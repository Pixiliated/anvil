//! Values written as Anvil source, for traces: `2.0[m]`, `"text"`, `[1, 2]`, `Some(3)`,
//! `Shape.Rect(width: 2.0[m], height: 3.0[m])`. Long arrays, strings and values are cut, and the
//! text says how much was left out.

use crate::Value;
use anvil_front::ir::{format_f64, Program, Ty};

/// Array elements shown before the rest is summarized.
pub const SHOWN_ITEMS: usize = 8;
/// String bytes shown before the rest is summarized.
pub const SHOWN_BYTES: usize = 80;
/// Characters of a whole value shown before the rest is summarized.
pub const SHOWN_CHARS: usize = 200;

/// `show` without its cut at SHOWN_CHARS, for text that is cut later around where two values part.
pub fn show_whole(v: &Value, ty: &Ty, program: &Program) -> String {
    let mut out = String::new();
    write(&mut out, v, ty, program);
    out
}

pub fn show(v: &Value, ty: &Ty, program: &Program) -> String {
    let mut out = String::new();
    write(&mut out, v, ty, program);
    if let Some((cut, _)) = out.char_indices().nth(SHOWN_CHARS) {
        let rest = out[cut..].chars().count();
        out.truncate(cut);
        out.push_str(&format!(" ... {rest} more chars"));
    }
    out
}

fn write(out: &mut String, v: &Value, ty: &Ty, program: &Program) {
    match (v, ty) {
        (Value::Void, _) => out.push_str("nothing"),
        (Value::I64(x), _) => out.push_str(&x.to_string()),
        (Value::F64(x), Ty::F64(u)) if !u.is_dimensionless() => out.push_str(&format!("{}[{u}]", format_f64(*x))),
        (Value::F64(x), _) => out.push_str(&format_f64(*x)),
        (Value::Bool(b), _) => out.push_str(&b.to_string()),
        // A function has no source text: its name (a literal's says where it is written).
        (Value::Fn(c), _) => {
            out.push_str("fn ");
            out.push_str(&program.funcs[c.func].name);
        }
        (Value::Str(s), _) => quote(out, s),
        (Value::Bytes(bs), _) => {
            out.push_str("bytes_of([");
            for (i, b) in bs.iter().take(SHOWN_ITEMS).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(&b.to_string());
            }
            if bs.len() > SHOWN_ITEMS {
                out.push_str(&format!(", ... {} more", bs.len() - SHOWN_ITEMS));
            }
            out.push_str("])");
        }
        (Value::Struct(fields), Ty::Struct(id)) if program.structs[*id].is_tuple() => {
            out.push('(');
            for (i, (value, (_, fty))) in fields.iter().zip(&program.structs[*id].fields).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(out, value, fty, program);
            }
            out.push(')');
        }
        (Value::Struct(fields), Ty::Struct(id)) => {
            let def = &program.structs[*id];
            out.push_str(source_name(&def.name));
            out.push_str(" { ");
            for (i, (value, (name, fty))) in fields.iter().zip(&def.fields).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                out.push_str(name);
                out.push_str(": ");
                write(out, value, fty, program);
            }
            out.push_str(" }");
        }
        (Value::Array(items), Ty::Array(elem)) => {
            out.push('[');
            for (i, item) in items.iter().take(SHOWN_ITEMS).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(out, item, elem, program);
            }
            if items.len() > SHOWN_ITEMS {
                out.push_str(&format!(", ... {} more", items.len() - SHOWN_ITEMS));
            }
            out.push(']');
        }
        (Value::Map(entries), Ty::Map(kt, vt)) => {
            if entries.is_empty() {
                out.push_str("[:]");
                return;
            }
            out.push('[');
            for (i, (k, v)) in entries.iter().take(SHOWN_ITEMS).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write(out, k, kt, program);
                out.push_str(": ");
                write(out, v, vt, program);
            }
            if entries.len() > SHOWN_ITEMS {
                out.push_str(&format!(", ... {} more", entries.len() - SHOWN_ITEMS));
            }
            out.push(']');
        }
        (Value::Enum(tag, fields), Ty::Enum(id)) => {
            let def = &program.enums[*id];
            let variant = &def.variants[*tag];
            // Option and Result constructors are written without a prefix.
            if !(def.name.starts_with("Option[") || def.name.starts_with("Result[")) {
                out.push_str(source_name(&def.name));
                out.push('.');
            }
            out.push_str(&variant.name);
            if fields.is_empty() {
                return;
            }
            out.push('(');
            let named = fields.len() > 1;
            for (i, (value, (name, fty))) in fields.iter().zip(&variant.fields).enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                if named {
                    out.push_str(name);
                    out.push_str(": ");
                }
                write(out, value, fty, program);
            }
            out.push(')');
        }
        (v, ty) => unreachable!("show {v:?} as {ty:?}"),
    }
}

/// A type's name as source writes it in a literal: `Pair` for the instance `Pair[i64, str]`.
fn source_name(name: &str) -> &str {
    name.split('[').next().unwrap_or(name)
}

fn quote(out: &mut String, s: &str) {
    let mut end = s.len().min(SHOWN_BYTES);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    out.push('"');
    for c in s[..end].chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c => out.push(c),
        }
    }
    out.push('"');
    if end < s.len() {
        out.push_str(&format!(" ... {} more bytes", s.len() - end));
    }
}

/// Bytes shown before and after where two values part.
const AROUND: usize = 12;

/// Where two unequal values of type `ty` first part, as a failed `assert` and `mutate` say it:
/// `field out, byte 12: b"...c\naz" and b"...c\naa"`, `element 9: 10 and 11`, `lengths 2 and 1`.
/// It goes into fields, elements, map entries and a variant's fields; text and bytes are shown
/// around the place they part, so it is never cut off before it.
pub fn difference(x: &Value, y: &Value, ty: &Ty, program: &Program) -> Option<String> {
    let mut at: Vec<String> = Vec::new();
    let (what, a, b) = part(x, y, ty, program, &mut at)?;
    let place = at.join(", ");
    Some(match (place.is_empty(), what.is_empty()) {
        (true, true) => format!("{a} and {b}"),
        (true, false) => format!("first difference at {what}: {a} and {b}"),
        (false, true) => format!("first difference at {place}: {a} and {b}"),
        (false, false) => format!("first difference at {place}, {what}: {a} and {b}"),
    })
}

/// The first place `x` and `y` part: what is there (`byte 12`, or empty for a whole value) and
/// each side written there; `at` gathers the fields and elements on the way.
fn part(x: &Value, y: &Value, ty: &Ty, program: &Program, at: &mut Vec<String>) -> Option<(String, String, String)> {
    if x == y {
        return None;
    }
    match (x, y, ty) {
        (Value::Struct(a), Value::Struct(b), Ty::Struct(id)) => {
            for (i, (name, fty)) in program.structs[*id].fields.iter().enumerate() {
                if a.get(i) != b.get(i) {
                    let what = if program.structs[*id].is_tuple() { "part" } else { "field" };
                    at.push(format!("{what} {name}"));
                    return part(&a[i], &b[i], fty, program, at);
                }
            }
            None
        }
        (Value::Enum(va, a), Value::Enum(vb, b), Ty::Enum(id)) if va == vb => {
            let variant = &program.enums[*id].variants[*va];
            for (i, (name, fty)) in variant.fields.iter().enumerate() {
                if a.get(i) != b.get(i) {
                    let label = if variant.fields.len() > 1 { format!(" field {name}") } else { String::new() };
                    at.push(format!("{}{label}", variant.name));
                    return part(&a[i], &b[i], fty, program, at);
                }
            }
            None
        }
        (Value::Array(a), Value::Array(b), Ty::Array(elem)) => match a.iter().zip(b.iter()).position(|(p, q)| p != q) {
            Some(i) => {
                at.push(format!("element {i}"));
                part(&a[i], &b[i], elem, program, at)
            }
            None => Some((String::new(), format!("lengths {}", a.len()), b.len().to_string())),
        },
        (Value::Map(a), Value::Map(b), Ty::Map(kt, vt)) => {
            for i in 0..a.len().max(b.len()) {
                match (a.get(i), b.get(i)) {
                    (Some((ka, va)), Some((kb, vb))) if ka == kb => {
                        if va != vb {
                            at.push(format!("key {}", show(ka, kt, program)));
                            return part(va, vb, vt, program, at);
                        }
                    }
                    (Some((ka, _)), Some((kb, _))) => {
                        return Some((
                            format!("entry {i}"),
                            format!("key {}", show(ka, kt, program)),
                            format!("key {}", show(kb, kt, program)),
                        ));
                    }
                    _ => return Some((String::new(), format!("lengths {}", a.len()), b.len().to_string())),
                }
            }
            None
        }
        (Value::Bytes(a), Value::Bytes(b), _) => {
            let i = a.iter().zip(b.iter()).position(|(p, q)| p != q).unwrap_or(a.len().min(b.len()));
            let what = if a.len() == b.len() {
                format!("byte {i}")
            } else {
                format!("byte {i} (of {} and {})", a.len(), b.len())
            };
            Some((what, bytes_window(a, i), bytes_window(b, i)))
        }
        (Value::Str(a), Value::Str(b), _) => {
            let (a, b) = (a.as_bytes(), b.as_bytes());
            let i = a.iter().zip(b.iter()).position(|(p, q)| p != q).unwrap_or(a.len().min(b.len()));
            if a.len() <= SHOWN_BYTES && b.len() <= SHOWN_BYTES {
                return Some((String::new(), show(x, ty, program), show(y, ty, program)));
            }
            let what = if a.len() == b.len() {
                format!("byte {i}")
            } else {
                format!("byte {i} (of {} and {})", a.len(), b.len())
            };
            Some((what, text_window(a, i), text_window(b, i)))
        }
        _ => Some((String::new(), show(x, ty, program), show(y, ty, program))),
    }
}

/// The bytes around offset `i`, as a bytes literal writes them, with `...` outside the quotes
/// where more comes before or after (a `.` inside them is a byte): `...b"ab\nc\xff"...`.
fn bytes_window(b: &[u8], i: usize) -> String {
    let from = i.saturating_sub(AROUND);
    let to = (i + AROUND).min(b.len());
    let mut out = String::new();
    if from > 0 {
        out.push_str("...");
    }
    out.push_str("b\"");
    for &c in &b[from..to] {
        match c {
            b'\n' => out.push_str("\\n"),
            b'\t' => out.push_str("\\t"),
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(c as char),
            _ => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push('"');
    if to < b.len() {
        out.push_str("...");
    }
    out
}

/// The text around byte `i`, on character boundaries, `...` outside the quotes: `..."ab\nc"...`.
fn text_window(s: &[u8], i: usize) -> String {
    let text = String::from_utf8_lossy(s);
    let (mut from, mut to) = (i.saturating_sub(AROUND), (i + AROUND).min(s.len()));
    while from > 0 && !text.is_char_boundary(from) {
        from -= 1;
    }
    while to < s.len() && !text.is_char_boundary(to) {
        to += 1;
    }
    let mut out = String::new();
    if from > 0 {
        out.push_str("...");
    }
    quote(&mut out, &text[from..to]);
    if to < s.len() {
        out.push_str("...");
    }
    out
}
