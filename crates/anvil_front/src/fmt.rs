//! The canonical layout. `format` prints a file from its syntax tree, so there is one layout per
//! program: four-space indents, one statement per line, `{` at the end of the line that opens it,
//! one blank line between items and at most one between statements. Literals, strings and
//! units are copied from the source (minus spaces inside units), so `1_000` and `2.5e-3` keep
//! their spelling. Comments are kept: on their own line before an item, statement, field,
//! variant or arm, or at the end of the line one ends on. A comment anywhere else (inside an
//! expression or a signature) cannot be placed, and that is an error, never a silent drop.

use crate::ast::*;
use crate::diag::{Diagnostic, FixKind};
use crate::lexer::{self, Tok};
use crate::span::{SourceFile, Span};
use std::cell::RefCell;
use std::collections::BTreeSet;

const INDENT: &str = "    ";
/// Lines longer than this split a statement's list value, one element per line, and keep a
/// match arm with one statement from staying on one line.
const WIDTH: usize = 100;

/// The file in canonical layout, or why it cannot be formatted: its first syntax error, or a
/// comment that has no place in the layout (E0111).
pub fn format(src: &SourceFile) -> Result<String, Diagnostic> {
    let file = crate::parse(src).map_err(|mut d| d.remove(0))?;
    format_file(src, &file)
}

/// E0110 when `src` is not in canonical layout, with the whole-file replacement as a mechanical
/// fix; E0111 when it cannot be formatted. Only meaningful for a file that parses.
pub fn check_layout(src: &SourceFile, file: &File) -> Option<Diagnostic> {
    let formatted = match format_file(src, file) {
        Ok(f) => f,
        Err(d) => return Some(d),
    };
    if formatted == src.text {
        return None;
    }
    // Point at the first line that differs.
    let (mut offset, mut line) = (0, 1);
    for (a, b) in src.text.split_inclusive('\n').zip(formatted.split_inclusive('\n')) {
        if a != b {
            break;
        }
        offset += a.len();
        line += 1;
    }
    let end = src.text[offset..].find('\n').map_or(src.text.len(), |n| offset + n);
    let span = Span::new(offset, end.max(offset));
    let whole = Span::new(0, src.text.len());
    // What the line is laid out as, so the rule shows without reading the whole formatted file.
    let wanted = formatted[formatted.len().min(offset)..].lines().next().unwrap_or("").trim_end().to_string();
    // The fix comes first: a new file's first check meets this more than anything, and `anvil fmt`
    // is all it needs (round twelve read the line to find that out).
    let mut d = Diagnostic::new(
        "E0110",
        span,
        format!("not in canonical layout: `anvil fmt` lays it out; the first difference is on line {line}"),
    );
    let here = &src.text[offset..end];
    if src.text[offset..].split_inclusive('\n').next().is_some_and(|l| l.ends_with("\r\n")) {
        d = d.note("its lines end in CRLF; Anvil files end each line in LF alone", None);
    } else if here == wanted && end == src.text.len() {
        // The line reads as it should: what differs is the line break after it.
        d = d.note("the file does not end with a line break; every line ends in LF", None);
    } else if here.trim_end() == wanted && here != wanted {
        d = d.note("the line ends in spaces; no line does", None);
    } else if !wanted.trim().is_empty() {
        d = d.note(format!("laid out, line {line} reads: {}", wanted.trim_start()), None);
        // Only when the line itself differs: a CRLF line is reported as that alone.
        if wanted.trim_start().starts_with("import ") {
            // The names as written (the import may run over several lines) against as laid out.
            let names = |text: &str| -> Vec<String> {
                let inner = text.split_once('{').map_or("", |(_, r)| r.split_once('}').map_or(r, |(n, _)| n));
                inner.split(',').map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).collect()
            };
            let (written, laid) = (names(&src.text[offset..]), names(&wanted));
            if written != laid {
                d = d.note("imported names are listed in byte order: capitals before lowercase", None);
            } else {
                d = d.note("an import is written on one line, however long", None);
            }
        }
    }
    Some(d.note("the rest of the file checks: this is reported last", None).fix1(
        FixKind::Mechanical,
        "format the file (anvil fmt)",
        whole,
        formatted,
    ))
}

pub fn format_file(src: &SourceFile, file: &File) -> Result<String, Diagnostic> {
    let mut p = Printer {
        text: &src.text,
        comments: lexer::comments(&src.text),
        used: RefCell::new(Vec::new()),
        wrapped: RefCell::new(BTreeSet::new()),
        out: String::new(),
        depth: 0,
    };
    p.used = RefCell::new(vec![false; p.comments.len()]);
    p.items(&file.items);
    if let Some(i) = p.used.borrow().iter().position(|u| !u) {
        let span = p.comments[i];
        if let Some(d) = doc_after_allows(src, file, span) {
            return Err(d);
        }
        return Err(Diagnostic::new(
            "E0111",
            span,
            "this comment is inside a statement or signature, where the layout has no place for it",
        )
        .note("put it on its own line before the statement, or at the end of the line the statement ends on", None));
    }
    // The layout must keep every token: a formatter that drops source text says so instead.
    let (Ok(was), Ok(now)) = (lexer::lex(&src.text), lexer::lex(&p.out)) else { return Ok(p.out) };
    // Counted, not in order: the layout puts an import's names in order, and that is all it moves.
    let (was, now) = (token_words(&was), token_words(&now));
    let mut left: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (w, _) in &now {
        *left.entry(w.as_str()).or_default() += 1;
    }
    // The parentheses the layout puts around a function type returned are its own.
    let wrapped = p.wrapped.borrow().len();
    for paren in [format!("{:?}", Tok::LParen), format!("{:?}", Tok::RParen)] {
        if let Some(n) = left.get_mut(paren.as_str()) {
            *n = n.saturating_sub(wrapped);
        }
    }
    let lost = was.iter().find(|(w, _)| match left.get_mut(w.as_str()) {
        Some(n) if *n > 0 => {
            *n -= 1;
            false
        }
        _ => true,
    });
    let added = left.values().any(|&n| n > 0);
    if lost.is_some() || added {
        let span = lost.or(was.last()).map_or(Span::new(0, 0), |w| w.1);
        return Err(Diagnostic::new(
            "E0111",
            span,
            "the layout has no place for this, so formatting would drop it; this is a bug in anvil fmt",
        )
        .note("write the code another way around it, and report the file", None));
    }
    Ok(p.out)
}

/// Each token as text without its position, leaving out a comma that ends a list (the layout may
/// add or remove one), with the span it came from.
fn token_words(toks: &[lexer::Token]) -> Vec<(String, Span)> {
    fn word(t: &Tok) -> String {
        match t {
            Tok::Interp(parts) => parts
                .iter()
                .map(|p| match p {
                    lexer::LexPart::Lit(s) => format!("{s:?}"),
                    lexer::LexPart::Code(code) => code.iter().map(|c| word(&c.tok)).collect::<Vec<_>>().join(" "),
                })
                .collect::<Vec<_>>()
                .join(" | "),
            t => format!("{t:?}"),
        }
    }
    let mut out = Vec::new();
    for (i, t) in toks.iter().enumerate() {
        let closes = matches!(toks.get(i + 1).map(|n| &n.tok), Some(Tok::RParen | Tok::RBracket | Tok::RBrace));
        if !(t.tok == Tok::Comma && closes) {
            out.push((word(&t.tok), t.span));
        }
    }
    out
}

/// A comment between a function's `allow` lines and the function: its doc, which goes above them.
/// The fix moves every comment line there above the first `allow`.
fn doc_after_allows(src: &SourceFile, file: &File, comment: Span) -> Option<Diagnostic> {
    let f = file.items.iter().find_map(|item| match item {
        Item::Fn(f) => {
            f.allows.last().filter(|a| a.span.end <= comment.start && comment.end <= f.span.start).map(|_| f)
        }
        _ => None,
    })?;
    let first = f.allows.first()?.span;
    let region = Span::new(first.start, f.span.start);
    let text = &src.text[region.start..region.end];
    let (docs, rest): (Vec<&str>, Vec<&str>) =
        text.split_inclusive('\n').partition(|l| l.trim_start().starts_with("//"));
    Some(
        Diagnostic::new(
            "E0111",
            comment,
            "a doc comment goes above the function's `allow` lines, not between them and `fn`",
        )
        .note("the doc of a function is the comment lines right above it and its `allow` lines", None)
        .fix1(
            FixKind::Mechanical,
            "move the comment above the `allow` lines",
            region,
            format!("{}{}", docs.concat(), rest.concat()),
        ),
    )
}

struct Printer<'a> {
    text: &'a str,
    comments: Vec<Span>,
    /// Which comments are printed; shared with the printers of function literals' bodies.
    used: RefCell<Vec<bool>>,
    /// Where a returned function type written without parentheses starts: the layout adds them
    /// (`-> (fn(i64) -> i64)`), so they are not source text it would have lost or made up. Shared
    /// like `used`.
    wrapped: RefCell<BTreeSet<usize>>,
    out: String,
    depth: usize,
}

/// Something printed as one entry of a list (an item, statement, field, variant or arm).
trait Entry {
    fn span(&self) -> Span;
}

impl Printer<'_> {
    fn line(&mut self, text: &str) {
        for _ in 0..self.depth {
            self.out.push_str(INDENT);
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn blank(&mut self) {
        if !self.out.is_empty() && !self.out.ends_with("\n\n") && !self.out.ends_with("{\n") {
            self.out.push('\n');
        }
    }

    /// Whether the source has an empty line between offsets a and b.
    fn blank_between(&self, a: usize, b: usize) -> bool {
        let gap = &self.text[a.min(b)..b];
        let parts: Vec<&str> = gap.split('\n').collect();
        parts.len() >= 3 && parts[1..parts.len() - 1].iter().any(|p| p.trim().is_empty())
    }

    fn comment_text(&self, i: usize) -> &str {
        self.text[self.comments[i].start..self.comments[i].end].trim_end()
    }

    /// Prints the unused comments that start in `from..to` on their own lines; returns where the
    /// last one ended (or `from`).
    fn own_line_comments(&mut self, from: usize, to: usize, first: bool) -> usize {
        let mut prev = from;
        let mut first = first;
        for i in 0..self.comments.len() {
            let c = self.comments[i];
            if self.used.borrow()[i] || c.start < from || c.start >= to {
                continue;
            }
            if !first && self.blank_between(prev, c.start) {
                self.blank();
            }
            let t = self.comment_text(i).to_string();
            self.line(&t);
            self.used.borrow_mut()[i] = true;
            prev = c.end;
            first = false;
        }
        prev
    }

    /// The unused comment starting after `end` on the same source line, appended to the last line.
    fn trailing_comment(&mut self, end: usize) -> usize {
        let line_end = self.text[end..].find('\n').map_or(self.text.len(), |n| end + n);
        for i in 0..self.comments.len() {
            let c = self.comments[i];
            if !self.used.borrow()[i] && c.start >= end && c.start < line_end {
                let t = self.comment_text(i).to_string();
                self.out.pop();
                self.out.push(' ');
                self.out.push_str(&t);
                self.out.push('\n');
                self.used.borrow_mut()[i] = true;
                return c.end;
            }
        }
        end
    }

    /// A list of entries between `open` (just after `{`, or 0) and `close` (the `}`, or the end
    /// of the file), with the comments around them. `gap(prev, next)` says whether a blank line
    /// must separate two entries; otherwise the source's blank lines (at most one) are kept.
    fn entries<E: Entry>(
        &mut self,
        list: &[E],
        open: usize,
        close: usize,
        gap: impl Fn(&E, &E) -> bool,
        mut print: impl FnMut(&mut Self, &E),
    ) {
        let mut prev = open;
        for (n, e) in list.iter().enumerate() {
            let start = e.span().start;
            let forced = n > 0 && gap(&list[n - 1], e);
            if forced {
                self.blank();
            }
            let had_comments = self
                .comments
                .iter()
                .zip(self.used.borrow().iter())
                .any(|(c, u)| !u && c.start >= prev && c.start < start);
            let after = self.own_line_comments(prev, start, n == 0 && !forced);
            if n > 0 && !forced && !had_comments && self.blank_between(prev, start) {
                self.blank();
            }
            if had_comments && self.blank_between(after, start) {
                self.blank();
            }
            print(self, e);
            prev = self.trailing_comment(e.span().end);
        }
        self.own_line_comments(prev, close, list.is_empty());
    }

    // ---- items ----

    fn items(&mut self, items: &[Item]) {
        let together = |a: &Item, b: &Item| {
            matches!(
                (a, b),
                (Item::Unit(_), Item::Unit(_)) | (Item::Const(_), Item::Const(_)) | (Item::Import(_), Item::Import(_))
            )
        };
        self.entries(items, 0, self.text.len(), |a, b| !together(a, b), |p, item| p.item(item));
    }

    fn item(&mut self, item: &Item) {
        match item {
            Item::Import(i) => {
                // Names in a canonical order, so two imports of the same names read alike.
                let mut names: Vec<&str> = i.names.iter().map(|n| n.name.as_str()).collect();
                names.sort();
                self.line(&format!("import {}.{{{}}};", i.module(), names.join(", ")));
            }
            Item::Unit(u) => {
                let line = match &u.def {
                    Some(d) => format!("{}unit {} = {};", vis(u.public), u.name.name, self.squash(d.span)),
                    None => format!("{}unit {};", vis(u.public), u.name.name),
                };
                self.line(&line);
            }
            Item::Const(c) => {
                for a in &c.allows {
                    self.allow(a);
                }
                let line = format!(
                    "{}const {}: {} = {};",
                    vis(c.public),
                    c.name.name,
                    self.squash(c.ty.span),
                    self.expr(&c.value)
                );
                self.line(&line);
            }
            Item::Struct(s) => {
                let head = format!("{}struct {}{}", vis(s.public), s.name.name, type_params(&s.type_params));
                self.fields_block(&head, &s.fields, s.span);
            }
            Item::Enum(e) => {
                let open = self.after_brace(e.name.span.end);
                let head = format!("{}enum {}{}", vis(e.public), e.name.name, type_params(&e.type_params));
                if e.variants.is_empty() && !self.has_comments(open, e.span.end) {
                    self.line(&format!("{head} {{}}"));
                    return;
                }
                self.line(&format!("{head} {{"));
                self.depth += 1;
                let close = e.span.end - 1;
                self.entries(
                    &e.variants,
                    open,
                    close,
                    |_, _| false,
                    |p, v| {
                        let text = if v.fields.is_empty() {
                            format!("{},", v.name.name)
                        } else {
                            format!("{}({}),", v.name.name, p.field_list(&v.fields))
                        };
                        p.line(&text);
                    },
                );
                self.depth -= 1;
                self.line("}");
            }
            Item::Fn(f) => self.func(f),
            Item::Layout(l) => {
                let head = format!("{}{} {}", vis(l.public), if l.bits { "bits" } else { "layout" }, l.name.name);
                let open = self.after_brace(l.name.span.end);
                let close = l.span.end - 1;
                if l.fields.is_empty() && !self.has_comments(open, close) {
                    self.line(&format!("{head} {{}}"));
                    return;
                }
                self.line(&format!("{head} {{"));
                self.depth += 1;
                self.entries(
                    &l.fields,
                    open,
                    close,
                    |_, _| false,
                    |p, f| {
                        let line = format!("{}: {} at {},", f.name.name, p.slice(f.width_span), p.slice(f.offset_span));
                        p.line(&line);
                    },
                );
                self.depth -= 1;
                self.line("}");
            }
            Item::Interface(i) => {
                let head = format!("{}interface {}", vis(i.public), i.name.name);
                let open = self.after_brace(i.name.span.end);
                if i.methods.is_empty() && !self.has_comments(open, i.span.end) {
                    self.line(&format!("{head} {{}}"));
                    return;
                }
                self.line(&format!("{head} {{"));
                self.depth += 1;
                self.entries(
                    &i.methods,
                    open,
                    i.span.end - 1,
                    |_, _| false,
                    |p, m| {
                        let t = format!("{};", p.signature(m));
                        p.line(&t);
                    },
                );
                self.depth -= 1;
                self.line("}");
            }
            Item::Test(t) => {
                let inputs = if t.inputs.is_empty() {
                    String::new()
                } else {
                    let ps: Vec<String> = t
                        .inputs
                        .iter()
                        .zip(&t.ranges)
                        .map(|(p, r)| match r {
                            Some((lo, hi)) => {
                                format!("{}: {} in {}..{}", p.name.name, self.ty(&p.ty), self.expr(lo), self.expr(hi))
                            }
                            None => format!("{}: {}", p.name.name, self.ty(&p.ty)),
                        })
                        .collect();
                    format!(" for all {}", ps.join(", "))
                };
                let head = format!("test {}{inputs}{}", self.slice(t.name_span), uses(&t.uses));
                self.block(&head, &t.body, "");
            }
        }
    }

    /// `struct Name { field: T, ... }`, one field per line.
    fn fields_block(&mut self, head: &str, fields: &[(Ident, TypeExpr)], span: Span) {
        let open = self.after_brace(span.start);
        let close = span.end - 1;
        if fields.is_empty() && !self.has_comments(open, close) {
            self.line(&format!("{head} {{}}"));
            return;
        }
        self.line(&format!("{head} {{"));
        self.depth += 1;
        let entries: Vec<Field> = fields.iter().map(|(n, t)| Field(n.clone(), t.clone())).collect();
        self.entries(
            &entries,
            open,
            close,
            |_, _| false,
            |p, f| {
                let t = p.ty(&f.1);
                p.line(&format!("{}: {t},", f.0.name));
            },
        );
        self.depth -= 1;
        self.line("}");
    }

    /// `allow LINT [at COL] "reason"`, each further piece of the reason on a line of its own,
    /// one level in.
    fn allow(&mut self, a: &AllowDecl) {
        let at = a.at.as_ref().map(|(c, _)| format!(" at {c}")).unwrap_or_default();
        let line = format!("allow {}{at} {}", a.lint.name, self.slice(a.pieces[0]));
        self.line(&line);
        self.depth += 1;
        for p in &a.pieces[1..] {
            let piece = self.slice(*p).to_string();
            self.line(&piece);
        }
        self.depth -= 1;
    }

    fn func(&mut self, f: &FnDecl) {
        for a in &f.allows {
            self.allow(a);
        }
        let external = match &f.external {
            Some(e) => match &e.source {
                Some((_, span)) => format!("extern {} ", self.slice(*span)),
                None => "extern ".to_string(),
            },
            None => String::new(),
        };
        let sample = if f.sample.is_some() { "sample " } else { "" };
        let sealed = if f.sealed.is_some() { "sealed " } else { "" };
        let export = if f.export.is_some() { "export " } else { "" };
        let lead = format!("{}{sample}{sealed}{external}{export}", vis(f.public));
        let (open, params, close) = self.signature_parts(f);
        let mut head = format!("{lead}{open}{}{close}", params.join(", "));
        // Over WIDTH, a signature of two or more parameters takes one per line, as a call does.
        let end = if f.external.is_some() { 1 } else { 2 };
        if self.depth * INDENT.len() + head.len() + end > WIDTH && params.len() > 1 {
            self.line(&format!("{lead}{open}"));
            self.depth += 1;
            for p in &params {
                self.line(&format!("{p},"));
            }
            self.depth -= 1;
            head = close;
        }
        if f.external.is_some() {
            self.line(&format!("{head};"));
            return;
        }
        if f.requires.is_empty() && f.ensures.is_empty() && f.steps.is_none() && f.allocs.is_none() {
            self.block(&head, &f.body, "");
            return;
        }
        self.line(&head);
        self.depth += 1;
        for e in &f.requires {
            let t = format!("requires {}", self.expr(e));
            self.line(&t);
        }
        for e in &f.ensures {
            let t = format!("ensures {}", self.expr(e));
            self.line(&t);
        }
        if let Some(e) = &f.steps {
            let t = format!("steps {}", self.expr(e));
            self.line(&t);
        }
        if let Some(e) = &f.allocs {
            let t = format!("allocs {}", self.expr(e));
            self.line(&t);
        }
        self.depth -= 1;
        self.block("", &f.body, "");
    }

    /// `fn name[T](params) -> R uses ... noalloc`; a method's `fn Type[T].name[U](self, ...)`.
    fn signature(&self, f: &FnDecl) -> String {
        let (open, params, close) = self.signature_parts(f);
        format!("{open}{}{close}", params.join(", "))
    }

    /// A signature as what opens its parameters (`fn name[T](`), each parameter, and what closes
    /// them (`) -> R uses ... noalloc`).
    fn signature_parts(&self, f: &FnDecl) -> (String, Vec<String>, String) {
        let params: Vec<String> = f
            .params
            .iter()
            .map(|p| {
                if p.name.name == "self" {
                    "self".to_string()
                } else {
                    let var = if p.var.is_some() { "var " } else { "" };
                    format!("{var}{}: {}", p.name.name, self.ty(&p.ty))
                }
            })
            .collect();
        let (owner, own_params) = match &f.receiver {
            Some(r) => {
                (format!("{}{}.", r.ty.name, type_params(&r.type_params)), &f.type_params[r.type_params.len()..])
            }
            None => (String::new(), &f.type_params[..]),
        };
        let open = format!("fn {owner}{}{}(", f.name.name, type_params(own_params));
        let mut close = ")".to_string();
        if let Some(r) = &f.ret {
            close.push_str(&format!(" -> {}", self.ret_ty(r)));
        }
        close.push_str(&uses(&f.uses));
        if f.noalloc.is_some() {
            close.push_str(" noalloc");
        }
        (open, params, close)
    }

    /// `head {`, the statements, `}` + `tail`; an empty block without comments is `head {}`.
    /// An empty head puts `{` on a line of its own (after contracts).
    fn block(&mut self, head: &str, b: &Block, tail: &str) {
        let open = b.span.start + 1;
        let close = b.span.end - 1;
        let lead = if head.is_empty() { String::new() } else { format!("{head} ") };
        if b.stmts.is_empty() && !self.has_comments(open, close) {
            self.line(&format!("{lead}{{}}{tail}"));
            return;
        }
        self.line(&format!("{lead}{{"));
        self.depth += 1;
        self.entries(&b.stmts, open, close, |_, _| false, |p, s| p.stmt(s));
        self.depth -= 1;
        self.line(&format!("}}{tail}"));
    }

    // ---- statements ----

    fn stmt(&mut self, s: &Stmt) {
        for a in &s.allows {
            self.allow(a);
        }
        let with_else = match &s.kind {
            StmtKind::Let { mutable, name, ty, init, otherwise: Some(other), .. } => {
                let kw = if *mutable { "var" } else { "let" };
                Some((format!("{kw} {}: {} = ", name.name, self.ty(ty)), init, other))
            }
            StmtKind::LetParts { mutable, names, ty, init, otherwise: Some(other), .. } => {
                let kw = if *mutable { "var" } else { "let" };
                Some((format!("{kw} ({}): {} = ", parts_of(names), self.ty(ty)), init, other))
            }
            StmtKind::Assign { target, value, otherwise: Some(other) } => {
                Some((format!("{} = ", self.expr(target)), value, other))
            }
            _ => None,
        };
        if let Some((lead, init, other)) = with_else {
            let why = other.binding.as_ref().map_or(String::new(), |w| format!(" {}", w.name));
            let value = self.expr(init);
            let head = format!("{lead}{value} else{why}");
            // Over WIDTH, a list value takes one element per line, as in any other statement.
            if self.depth * INDENT.len() + head.len() + 2 > WIDTH && !value.contains('\n') {
                if let Some((open, items, close)) = self.list_parts(init) {
                    self.line(&format!("{lead}{open}"));
                    self.depth += 1;
                    for i in items {
                        self.line(&format!("{i},"));
                    }
                    self.depth -= 1;
                    self.block(&format!("{close} else{why}"), &other.body, ";");
                    return;
                }
            }
            self.block(&head, &other.body, ";");
            return;
        }
        if let Some(t) = self.simple(s) {
            match self.wrapped(s) {
                // A function literal's body already has its lines: the statement is not split.
                Some((head, items, close)) if self.depth * INDENT.len() + t.len() > WIDTH && !t.contains('\n') => {
                    self.line(&head);
                    self.depth += 1;
                    for i in items {
                        self.line(&format!("{i},"));
                    }
                    self.depth -= 1;
                    self.line(&close);
                }
                _ => self.line(&t),
            }
            return;
        }
        match &s.kind {
            StmtKind::If { .. } => self.if_chain(s, ""),
            StmtKind::While { cond, body } => {
                let head = self.cond_head("while ", cond);
                self.block(&head, body, "");
            }
            StmtKind::For { var, start, end, body, reversed } => {
                let head = if *reversed {
                    format!("for {} in ({}..{}).reversed()", var.name, self.expr(start), self.expr(end))
                } else {
                    format!("for {} in {}..{}", var.name, self.expr(start), self.expr(end))
                };
                self.block(&head, body, "");
            }
            StmtKind::ForEach { var, parts, iter, body } => {
                let names = if parts.is_empty() {
                    var.name.clone()
                } else {
                    format!("({})", parts.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", "))
                };
                let head = format!("for {names} in {}", self.expr(iter));
                self.block(&head, body, "");
            }
            StmtKind::Match { scrutinee, arms, span_end } => {
                let head = format!("match {}", self.expr(scrutinee));
                let open = self.after_brace(scrutinee.span.end);
                let close = span_end.start;
                if arms.is_empty() && !self.has_comments(open, close) {
                    self.line(&format!("{head} {{}}"));
                    return;
                }
                self.line(&format!("{head} {{"));
                self.depth += 1;
                self.entries(arms, open, close, |_, _| false, |p, a| p.arm(a));
                self.depth -= 1;
                self.line("}");
            }
            _ => unreachable!("simple statements are handled above"),
        }
    }

    /// A statement that is one line and contains no block, or None.
    fn simple(&self, s: &Stmt) -> Option<String> {
        Some(match &s.kind {
            StmtKind::Let { mutable, name, ty, init, .. } => {
                let kw = if *mutable { "var" } else { "let" };
                format!("{kw} {}: {} = {};", name.name, self.ty(ty), self.expr(init))
            }
            StmtKind::LetParts { mutable, names, ty, init, .. } => {
                let kw = if *mutable { "var" } else { "let" };
                format!("{kw} ({}): {} = {};", parts_of(names), self.ty(ty), self.expr(init))
            }
            StmtKind::Assign { target, value, otherwise: None } => {
                format!("{} = {};", self.expr(target), self.expr(value))
            }
            StmtKind::Expr(e) => format!("{};", self.expr(e)),
            StmtKind::Return(None) => "return;".into(),
            StmtKind::Return(Some(e)) => format!("return {};", self.expr(e)),
            StmtKind::Break => "break;".into(),
            StmtKind::Continue => "continue;".into(),
            _ => return None,
        })
    }

    /// A simple statement whose value is a list of two or more (array, call arguments, struct fields), split into
    /// the line that opens the list, one line per element and the line that closes it. Used when
    /// the statement is longer than WIDTH; any other long statement stays on one line.
    fn wrapped(&self, s: &Stmt) -> Option<(String, Vec<String>, String)> {
        let (prefix, value) = match &s.kind {
            StmtKind::Let { mutable, name, ty, init, .. } => {
                let kw = if *mutable { "var" } else { "let" };
                (format!("{kw} {}: {} = ", name.name, self.ty(ty)), init)
            }
            StmtKind::LetParts { mutable, names, ty, init, .. } => {
                let kw = if *mutable { "var" } else { "let" };
                (format!("{kw} ({}): {} = ", parts_of(names), self.ty(ty)), init)
            }
            StmtKind::Assign { target, value, otherwise: None } => (format!("{} = ", self.expr(target)), value),
            StmtKind::Return(Some(e)) => ("return ".to_string(), e),
            StmtKind::Expr(e) => (String::new(), e),
            _ => return None,
        };
        let (value, tail) = match &value.kind {
            ExprKind::Try(inner) => (&**inner, "?;"),
            _ => (value, ";"),
        };
        let (open, items, close) = self.ending_list(value)?;
        Some((format!("{prefix}{open}"), items, format!("{close}{tail}")))
    }

    /// A value that is a list of two or more (array, call arguments, map entries, struct fields):
    /// what opens it, its elements and what closes it; None for any other value.
    fn list_parts(&self, value: &Expr) -> Option<(String, Vec<String>, String)> {
        // A call of one argument that is itself such a list opens with it: `Ok(Table {` ... `})`.
        let through = |opener: String, arg: &Arg| -> Option<(String, Vec<String>, String)> {
            let (open, items, close) = self.list_parts(&arg.value)?;
            let named = arg.name.as_ref().map(|n| format!("{}: ", n.name)).unwrap_or_default();
            Some((format!("{opener}{named}{open}"), items, format!("{close})")))
        };
        Some(match &value.kind {
            ExprKind::Array(items) if items.len() > 1 => {
                ("[".to_string(), items.iter().map(|i| self.expr(i)).collect(), "]".to_string())
            }
            ExprKind::Tuple(parts) => ("(".to_string(), parts.iter().map(|i| self.expr(i)).collect(), ")".to_string()),
            ExprKind::Call { callee, args } if args.len() > 1 => {
                (format!("{}(", callee.name), self.arg_list(args), ")".to_string())
            }
            ExprKind::Call { callee, args } if args.len() == 1 => {
                return through(format!("{}(", callee.name), &args[0])
            }
            ExprKind::Method { receiver, method, args } if args.len() > 1 => {
                (format!("{}.{}(", self.expr(receiver), method.name), self.arg_list(args), ")".to_string())
            }
            ExprKind::Method { receiver, method, args } if args.len() == 1 => {
                return through(format!("{}.{}(", self.expr(receiver), method.name), &args[0])
            }
            ExprKind::MapLit(entries) if entries.len() > 1 => {
                ("[".to_string(), self.entry_list(entries), "]".to_string())
            }
            ExprKind::StructLit { name, fields } if fields.len() > 1 => {
                let fs = fields.iter().map(|(f, v)| format!("{}: {}", f.name, self.expr(v))).collect();
                (format!("{} {{", name.name), fs, "}".to_string())
            }
            _ => return None,
        })
    }

    /// `list_parts` of a statement's whole value or a condition, which may also be an operator
    /// ending in such a list: `out + hunk_text(...)`, `ok && same(...)` open it after what comes
    /// before it. Only there: a list inside a call keeps the layout it had.
    fn ending_list(&self, value: &Expr) -> Option<(String, Vec<String>, String)> {
        match &value.kind {
            ExprKind::Binary(op, l, r) => {
                let (open, items, close) = self.list_parts(r)?;
                Some((format!("{} {} {open}", self.expr(l), op.text()), items, close))
            }
            _ => self.list_parts(value),
        }
    }

    /// The head of an `if` or a `while`, to go before ` {`: over WIDTH, a condition that ends in a
    /// list (a call's arguments, say) opens it on the head's line and takes one element per line,
    /// as a statement's value does, and what is returned closes it.
    fn cond_head(&mut self, keyword: &str, cond: &Expr) -> String {
        let head = format!("{keyword}{}", self.expr(cond));
        if self.depth * INDENT.len() + head.len() + 2 <= WIDTH || head.contains('\n') {
            return head;
        }
        match self.ending_list(cond) {
            Some((open, items, close)) => {
                self.line(&format!("{keyword}{open}"));
                self.depth += 1;
                for i in items {
                    self.line(&format!("{i},"));
                }
                self.depth -= 1;
                close
            }
            None => head,
        }
    }

    /// `if c { } else if c { } else { }`, starting with `prefix` (`} else ` for later links).
    fn if_chain(&mut self, s: &Stmt, prefix: &str) {
        let StmtKind::If { cond, then, else_ } = &s.kind else { unreachable!() };
        let head = self.cond_head(&format!("{prefix}if "), cond);
        match else_.as_deref() {
            None => self.block(&head, then, ""),
            Some(e) => {
                self.block_open(&head, then);
                match e {
                    Else::Block(b) => self.block("} else", b, ""),
                    Else::If(next) => self.if_chain(next, "} else "),
                }
            }
        }
    }

    /// Like `block`, but leaves the closing `}` to the `else` that follows.
    fn block_open(&mut self, head: &str, b: &Block) {
        let open = b.span.start + 1;
        let close = b.span.end - 1;
        self.line(&format!("{head} {{"));
        self.depth += 1;
        self.entries(&b.stmts, open, close, |_, _| false, |p, s| p.stmt(s));
        self.depth -= 1;
    }

    fn arm(&mut self, a: &Arm) {
        let pattern = |variant: &Ident, fields: &Option<Vec<PatField>>| match fields {
            Some(fields) => {
                let fs: Vec<String> = fields
                    .iter()
                    .map(|f| match &f.binding {
                        Some(b) => format!("{}: {}", f.field.name, b.name),
                        None => f.field.name.clone(),
                    })
                    .collect();
                format!("{}({})", variant.name, fs.join(", "))
            }
            None => variant.name.clone(),
        };
        let mut pat = pattern(&a.variant, &a.fields);
        for v in &a.also {
            pat = format!("{pat} | {}", pattern(&v.variant, &v.fields));
        }
        let head = format!("{pat} =>");
        let inner = Span::new(a.body.span.start + 1, a.body.span.end - 1);
        if let ([only], false) = (a.body.stmts.as_slice(), self.has_comments(inner.start, inner.end)) {
            // A statement with an `allow` before it keeps its lines: one line has no room for it.
            if let (Some(t), true) = (self.simple(only), only.allows.is_empty()) {
                let one = format!("{head} {{ {t} }}");
                if self.depth * INDENT.len() + one.len() <= WIDTH && !one.contains('\n') {
                    self.line(&one);
                    return;
                }
            }
        }
        self.block(&head, &a.body, "");
    }

    // ---- expressions and types ----

    fn expr(&self, e: &Expr) -> String {
        match &e.kind {
            ExprKind::Int(_) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Interp(_) => {
                self.slice(e.span).to_string()
            }
            ExprKind::Float(_, None) => self.slice(e.span).to_string(),
            ExprKind::Float(_, Some(_)) => self.squash(e.span),
            ExprKind::Bool(b) => b.to_string(),
            ExprKind::Name(n) => n.name.clone(),
            ExprKind::Result => "result".into(),
            ExprKind::If(c, a, b) => {
                let otherwise = match &b.kind {
                    ExprKind::If(..) => self.expr(b),
                    _ => format!("{{ {} }}", self.expr(b)),
                };
                format!("if {} {{ {} }} else {otherwise}", self.expr(c), self.expr(a))
            }
            ExprKind::Field(base, f) => format!("{}.{}", self.expr(base), f.name),
            ExprKind::Call { callee, args } => format!("{}({})", callee.name, self.args(args)),
            ExprKind::Method { receiver, method, args } => {
                format!("{}.{}({})", self.expr(receiver), method.name, self.args(args))
            }
            ExprKind::Index(base, i) => format!("{}[{}]", self.expr(base), self.expr(i)),
            ExprKind::Slice(base, from, to) => format!("{}[{}..{}]", self.expr(base), self.expr(from), self.expr(to)),
            ExprKind::MapLit(entries) if entries.is_empty() => "[:]".into(),
            ExprKind::MapLit(entries) => format!("[{}]", self.entry_list(entries).join(", ")),
            ExprKind::Array(items) => {
                let items: Vec<String> = items.iter().map(|i| self.expr(i)).collect();
                format!("[{}]", items.join(", "))
            }
            ExprKind::Try(inner) => format!("{}?", self.expr(inner)),
            ExprKind::Tuple(parts) => {
                let ps: Vec<String> = parts.iter().map(|p| self.expr(p)).collect();
                format!("({})", ps.join(", "))
            }
            ExprKind::StructLit { name, fields } if fields.is_empty() => format!("{} {{}}", name.name),
            ExprKind::StructLit { name, fields } => {
                let fs: Vec<String> = fields.iter().map(|(f, v)| format!("{}: {}", f.name, self.expr(v))).collect();
                format!("{} {{ {} }}", name.name, fs.join(", "))
            }
            ExprKind::Unary(UnOp::Neg, x) => format!("-{}", self.expr(x)),
            ExprKind::Unary(UnOp::Not, x) => format!("!{}", self.expr(x)),
            ExprKind::Unary(UnOp::BitNot, x) => format!("~{}", self.expr(x)),
            ExprKind::Binary(op, l, r) => format!("{} {} {}", self.expr(l), op.text(), self.expr(r)),
            ExprKind::Paren(x) => format!("({})", self.expr(x)),
            ExprKind::Lambda(f) => self.lambda(f),
        }
    }

    /// `fn(x: i64) -> i64 {`, the body's lines one level deeper than the line it starts on, and
    /// `}` at that line's level: the text goes on the current line as one expression.
    fn lambda(&self, f: &FnDecl) -> String {
        let params: Vec<String> = f.params.iter().map(|p| format!("{}: {}", p.name.name, self.ty(&p.ty))).collect();
        let mut head = format!("fn({})", params.join(", "));
        if let Some(r) = &f.ret {
            head.push_str(&format!(" -> {}", self.ret_ty(r)));
        }
        head.push_str(&uses(&f.uses));
        if f.noalloc.is_some() {
            head.push_str(" noalloc");
        }
        let (open, close) = (f.body.span.start + 1, f.body.span.end - 1);
        if f.body.stmts.is_empty() && !self.has_comments(open, close) {
            return format!("{head} {{}}");
        }
        let mut inner = Printer {
            text: self.text,
            comments: self.comments.clone(),
            used: RefCell::new(self.used.take()),
            wrapped: RefCell::new(self.wrapped.take()),
            out: String::new(),
            depth: self.depth + 1,
        };
        inner.entries(&f.body.stmts, open, close, |_, _| false, |p, s| p.stmt(s));
        self.used.replace(inner.used.into_inner());
        self.wrapped.replace(inner.wrapped.into_inner());
        format!("{head} {{\n{}{}}}", inner.out, INDENT.repeat(self.depth))
    }

    fn args(&self, args: &[Arg]) -> String {
        self.arg_list(args).join(", ")
    }

    fn entry_list(&self, entries: &[(Expr, Expr)]) -> Vec<String> {
        entries.iter().map(|(k, v)| format!("{}: {}", self.expr(k), self.expr(v))).collect()
    }

    fn arg_list(&self, args: &[Arg]) -> Vec<String> {
        args.iter()
            .map(|a| match &a.name {
                Some(n) => format!("{}: {}", n.name, self.expr(&a.value)),
                None => self.expr(&a.value),
            })
            .collect()
    }

    /// A return type: a function type there is in parentheses, so `uses` after it is the outer
    /// function's.
    fn ret_ty(&self, t: &TypeExpr) -> String {
        match &t.kind {
            TypeKind::Fn { .. } => {
                // Written in parentheses already, whether the type's span takes them in or not.
                let wrapped =
                    self.text[..t.span.start].trim_end().ends_with('(') || self.text[t.span.start..].starts_with('(');
                if !wrapped {
                    self.wrapped.borrow_mut().insert(t.span.start);
                }
                format!("({})", self.ty(t))
            }
            _ => self.ty(t),
        }
    }

    fn ty(&self, t: &TypeExpr) -> String {
        match &t.kind {
            TypeKind::Fn { params, ret, uses: effects, noalloc } => {
                let ps: Vec<String> = params.iter().map(|p| self.ty(p)).collect();
                let mut s = format!("fn({})", ps.join(", "));
                if let Some(r) = ret {
                    s.push_str(&format!(" -> {}", self.ret_ty(r)));
                }
                s.push_str(&uses(effects));
                if noalloc.is_some() {
                    s.push_str(" noalloc");
                }
                s
            }
            TypeKind::Array(inner) => format!("[{}]", self.ty(inner)),
            TypeKind::Tuple(parts) => {
                let ps: Vec<String> = parts.iter().map(|p| self.ty(p)).collect();
                format!("({})", ps.join(", "))
            }
            TypeKind::Named { name, args, .. } if !args.is_empty() => {
                let a: Vec<String> = args.iter().map(|a| self.ty(a)).collect();
                format!("{}[{}]", name.name, a.join(", "))
            }
            TypeKind::Named { unit: Some(_), .. } => self.squash(t.span),
            TypeKind::Named { name, .. } => name.name.clone(),
        }
    }

    fn field_list(&self, fields: &[(Ident, TypeExpr)]) -> String {
        let f: Vec<String> = fields.iter().map(|(n, t)| format!("{}: {}", n.name, self.ty(t))).collect();
        f.join(", ")
    }

    // ---- source text ----

    fn slice(&self, s: Span) -> &str {
        &self.text[s.start..s.end]
    }

    /// The source of `s` without spaces: units and unit literals (`9.81[m/s^2]`).
    fn squash(&self, s: Span) -> String {
        self.slice(s).chars().filter(|c| !c.is_whitespace()).collect()
    }

    /// The offset just after the first `{` at or after `from`.
    fn after_brace(&self, from: usize) -> usize {
        let mut i = from;
        let bytes = self.text.as_bytes();
        while i < bytes.len() && bytes[i] != b'{' {
            i += 1;
        }
        (i + 1).min(bytes.len())
    }

    fn has_comments(&self, from: usize, to: usize) -> bool {
        self.comments.iter().any(|c| c.start >= from && c.start < to)
    }
}

/// `[T: ordered + text, U]`, or nothing.
fn type_params(params: &[TypeParamDecl]) -> String {
    if params.is_empty() {
        return String::new();
    }
    let ps: Vec<String> = params
        .iter()
        .map(|p| {
            let cs: Vec<&str> = p.constraints.iter().map(|c| c.name.as_str()).collect();
            if cs.is_empty() {
                p.name.name.clone()
            } else {
                format!("{}: {}", p.name.name, cs.join(" + "))
            }
        })
        .collect();
    format!("[{}]", ps.join(", "))
}

fn vis(public: bool) -> &'static str {
    if public {
        "pub "
    } else {
        ""
    }
}

/// ` uses io`, or nothing.
fn uses(names: &[Ident]) -> String {
    if names.is_empty() {
        return String::new();
    }
    // Effects in one order (io, fs, clock, random); names that are not effects keep theirs, last.
    let mut n: Vec<&str> = names.iter().map(|u| u.name.as_str()).collect();
    n.sort_by_key(|u| crate::check::EFFECTS.iter().position(|e| e == u).unwrap_or(crate::check::EFFECTS.len()));
    format!(" uses {}", n.join(", "))
}

struct Field(Ident, TypeExpr);

impl Entry for Field {
    fn span(&self) -> Span {
        self.0.span.to(self.1.span)
    }
}

impl Entry for Item {
    fn span(&self) -> Span {
        match self {
            Item::Import(i) => i.span,
            Item::Unit(u) => u.span,
            Item::Const(c) => match c.allows.first() {
                Some(a) => a.span.to(c.span),
                None => c.span,
            },
            Item::Struct(s) => s.span,
            Item::Enum(e) => e.span,
            Item::Fn(f) => match f.allows.first() {
                Some(a) => a.span.to(f.span),
                None => f.span,
            },
            Item::Interface(i) => i.span,
            Item::Test(t) => t.span,
            Item::Layout(l) => l.span,
        }
    }
}

impl Entry for LayoutField {
    fn span(&self) -> Span {
        self.name.span.to(self.offset_span)
    }
}

impl Entry for FnDecl {
    fn span(&self) -> Span {
        self.span
    }
}

impl Entry for Stmt {
    fn span(&self) -> Span {
        match self.allows.first() {
            Some(a) => a.span.to(self.span),
            None => self.span,
        }
    }
}

impl Entry for Arm {
    fn span(&self) -> Span {
        self.span
    }
}

impl Entry for VariantDecl {
    fn span(&self) -> Span {
        self.span
    }
}

/// The names a `let (a, b)` binds, as written between its parentheses.
fn parts_of(names: &[Ident]) -> String {
    names.iter().map(|n| n.name.as_str()).collect::<Vec<_>>().join(", ")
}
