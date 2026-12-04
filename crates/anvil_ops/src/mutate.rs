//! `anvil mutate FILE`: does anything notice when the code is wrong? Each mutant changes one
//! thing in one function or constant of FILE (an operator, a literal, a call statement), and is run against
//! the tests and goldens of FILE and of every project file that imports it that run the mutated
//! statement; the others go as they did. A mutant nothing notices "survives": a test is missing,
//! or asserts too little. Some survivors change nothing a
//! program can see (`a < b` for `a <= b` in a min); `allow mutants "why"` before the function or
//! one statement says so, and is reported as stale when nothing in it survives. A sample fn
//! is not mutated, nor a function only tests use, and every golden of a program (its cases too)
//! runs against each mutant. A mutant every run passes is killed when a run now takes more than
//! its approved usage, as `verify` would report: one that only makes code slower is noticed too.

use crate::golden::{self, Input, Output};
use crate::project::Project;
use crate::{Files, Report, EXIT_FAILED, EXIT_OK};
use anvil_front::ast::{self, BinOp, Else, ExprKind, InterpPart, Item, StmtKind, UnOp};
use anvil_front::ir::Program;
use anvil_front::span::SourceFile;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Instant;

/// One change to the source: replace `start..end` with `text`.
struct Mutant {
    start: usize,
    end: usize,
    text: String,
    /// What was there and what it became, as the report shows them.
    from: String,
    to: String,
    function: String,
    /// The line of the statement it is in, as `Stmt::Line` has it. `EVERYWHERE` for a constant,
    /// which any run may read.
    line: usize,
    /// The variable whose starting value it is in, if any.
    starting: Option<String>,
    /// The column it starts at, as the report gives it.
    column: usize,
}

/// A statement's `allow mutants`: what it excuses, and the column it names, if any.
struct Excuse {
    start: usize,
    end: usize,
    column: Option<usize>,
}

impl Excuse {
    fn covers(&self, m: &Mutant) -> bool {
        self.start <= m.start && m.end <= self.end && self.column.is_none_or(|c| c == m.column)
    }
}

const EVERYWHERE: usize = 0;

/// The operator each one is mutated to: the one a slip of the hand or of thought gives.
fn swap(op: BinOp) -> Option<BinOp> {
    Some(match op {
        BinOp::Add => BinOp::Sub,
        BinOp::Sub => BinOp::Add,
        BinOp::Mul => BinOp::Div,
        BinOp::Div => BinOp::Mul,
        BinOp::Rem => BinOp::Div,
        BinOp::Eq => BinOp::Ne,
        BinOp::Ne => BinOp::Eq,
        BinOp::Lt => BinOp::Le,
        BinOp::Le => BinOp::Lt,
        BinOp::Gt => BinOp::Ge,
        BinOp::Ge => BinOp::Gt,
        BinOp::And => BinOp::Or,
        BinOp::Or => BinOp::And,
        BinOp::BitAnd => BinOp::BitOr,
        BinOp::BitOr => BinOp::BitAnd,
        BinOp::Shl => BinOp::Shr,
        BinOp::Shr => BinOp::Shl,
        BinOp::Caret => return None,
    })
}

/// Collects the mutants of the functions in a file, in source order.
struct Sites<'a> {
    src: &'a SourceFile,
    text: &'a str,
    function: String,
    line: usize,
    out: Vec<Mutant>,
    /// The statements' `allow mutants`, one for each.
    excused: Vec<Excuse>,
    /// The variable whose starting value is being visited.
    starting: Option<String>,
}

impl Sites<'_> {
    fn add(&mut self, start: usize, end: usize, text: String, from: &str, to: &str) {
        let function = self.function.clone();
        let starting = self.starting.clone();
        let column = self.src.line_col(start).1;
        self.out.push(Mutant {
            start,
            end,
            text,
            from: from.into(),
            to: to.into(),
            function,
            line: self.line,
            starting,
            column,
        });
    }

    fn block(&mut self, b: &ast::Block) {
        let around = self.line;
        for s in &b.stmts {
            self.line = self.src.line_col(s.span.start).0;
            self.stmt(s);
        }
        // An `else if` is on no line of its own: it runs as part of the `if` it follows.
        self.line = around;
    }

    fn stmt(&mut self, s: &ast::Stmt) {
        for a in &s.allows {
            self.excused.push(Excuse { start: s.span.start, end: s.span.end, column: a.at.as_ref().map(|(c, _)| *c) });
        }
        match &s.kind {
            StmtKind::Let { init, otherwise, name, mutable, .. } => {
                self.starting = mutable.then(|| name.name.clone());
                self.expr(init);
                self.starting = None;
                if let Some(other) = otherwise {
                    self.block(&other.body);
                }
            }
            StmtKind::LetParts { init, otherwise, .. } => {
                self.expr(init);
                if let Some(other) = otherwise {
                    self.block(&other.body);
                }
            }
            StmtKind::Assign { target, value, otherwise } => {
                self.expr(target);
                self.expr(value);
                if let Some(other) = otherwise {
                    self.block(&other.body);
                }
            }
            // A panic marks what must not happen, which needs no test (as `unreached` says), so
            // nothing in it is changed: leaving it out would only make a survivor no test can kill.
            StmtKind::Expr(e) if matches!(&e.kind, ExprKind::Call { callee, .. } if callee.name == "panic") => {}
            StmtKind::Expr(e) => {
                // A call made for what it does: leave it out.
                if matches!(e.kind, ExprKind::Call { .. } | ExprKind::Method { .. }) {
                    let what = self.text[s.span.start..s.span.end].trim().to_string();
                    let shown = if what.chars().count() > 40 {
                        format!("{}...", what.chars().take(37).collect::<String>())
                    } else {
                        what
                    };
                    self.add(s.span.start, s.span.end, String::new(), &shown, "(left out)");
                }
                self.expr(e);
            }
            StmtKind::If { cond, then, else_ } => {
                self.negate(cond);
                self.expr(cond);
                self.block(then);
                match else_.as_deref() {
                    None => {}
                    Some(Else::Block(b)) => self.block(b),
                    Some(Else::If(st)) => self.stmt(st),
                }
            }
            StmtKind::While { cond, body } => {
                self.negate(cond);
                self.expr(cond);
                self.block(body);
            }
            StmtKind::For { start, end, body, .. } => {
                self.expr(start);
                self.expr(end);
                self.block(body);
            }
            StmtKind::ForEach { iter, body, .. } => {
                self.expr(iter);
                self.block(body);
            }
            StmtKind::Match { scrutinee, arms, .. } => {
                self.expr(scrutinee);
                for a in arms {
                    self.block(&a.body);
                }
            }
            StmtKind::Return(v) => {
                if let Some(e) = v {
                    self.expr(e);
                }
            }
            StmtKind::Break | StmtKind::Continue => {}
        }
    }

    /// A condition with no operator of its own (`if fold`, `while more(xs)`) becomes its negation;
    /// one with an operator is mutated there already (round fourteen's `if fold` had nothing to
    /// mutate, so no test was shown to need it).
    fn negate(&mut self, cond: &ast::Expr) {
        if matches!(
            cond.kind,
            ExprKind::Name(_)
                | ExprKind::Field(..)
                | ExprKind::Call { .. }
                | ExprKind::Method { .. }
                | ExprKind::Index(..)
        ) {
            let text = self.text[cond.span.start..cond.span.end].to_string();
            self.add(cond.span.start, cond.span.end, format!("!{text}"), &text, &format!("!{text}"));
        }
    }

    fn expr(&mut self, e: &ast::Expr) {
        match &e.kind {
            ExprKind::Int(v) => {
                if let Some(n) = v.checked_add(1) {
                    self.add(
                        e.span.start,
                        e.span.end,
                        n.to_string(),
                        &self.text[e.span.start..e.span.end],
                        &n.to_string(),
                    );
                }
            }
            ExprKind::Bool(b) => {
                let (from, to) = if *b { ("true", "false") } else { ("false", "true") };
                self.add(e.span.start, e.span.end, to.into(), from, to);
            }
            ExprKind::Float(..) | ExprKind::Str(_) | ExprKind::Bytes(_) | ExprKind::Name(_) | ExprKind::Result => {}
            ExprKind::Field(x, _) | ExprKind::Try(x) | ExprKind::Paren(x) => self.expr(x),
            ExprKind::If(c, a, b) => {
                self.negate(c);
                self.expr(c);
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Call { args, .. } => {
                for a in args {
                    self.expr(&a.value);
                }
            }
            ExprKind::Method { receiver, args, .. } => {
                self.expr(receiver);
                for a in args {
                    self.expr(&a.value);
                }
            }
            ExprKind::Index(a, b) => {
                self.expr(a);
                self.expr(b);
            }
            ExprKind::Slice(a, b, c) => {
                self.expr(a);
                self.expr(b);
                self.expr(c);
            }
            ExprKind::Array(xs) | ExprKind::Tuple(xs) => {
                for x in xs {
                    self.expr(x);
                }
            }
            ExprKind::MapLit(pairs) => {
                for (k, v) in pairs {
                    self.expr(k);
                    self.expr(v);
                }
            }
            ExprKind::Interp(parts) => {
                for p in parts {
                    if let InterpPart::Expr(x) = p {
                        self.expr(x);
                    }
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for (_, x) in fields {
                    self.expr(x);
                }
            }
            ExprKind::Unary(op, x) => {
                // `!c`, `-n` and `~n` become `c`, `n` and `n`.
                let sign = match op {
                    UnOp::Not => "!",
                    UnOp::Neg => "-",
                    UnOp::BitNot => "~",
                };
                let inner = self.text[x.span.start..x.span.end].to_string();
                self.add(e.span.start, e.span.end, inner.clone(), &format!("{sign}{inner}"), &inner);
                self.expr(x);
            }
            ExprKind::Binary(op, a, b) => {
                self.expr(a);
                if let Some(to) = swap(*op) {
                    let between = &self.text[a.span.end..b.span.start];
                    if let Some(at) = between.find(op.text()) {
                        let start = a.span.end + at;
                        self.add(start, start + op.text().len(), to.text().into(), op.text(), to.text());
                    }
                }
                self.expr(b);
            }
            // A function literal's mutants belong to the function it is written in.
            ExprKind::Lambda(d) => self.block(&d.body),
        }
    }
}

/// The mutants of a file, and what excuses some of them.
struct Found {
    list: Vec<Mutant>,
    /// The functions that allow mutants to survive, with the offset of their names.
    allowed: Vec<(String, usize)>,
    /// The statements that do.
    excused: Vec<Excuse>,
    /// The functions left alone because only tests use them (of those in `only`).
    helpers: Vec<String>,
    /// Each constant an allow on another covers (the allow sits before the first of their run),
    /// with that other's name: said beside each mutant it lets survive, since round seventeen's
    /// allow for a hash's start also let a real mutant of the next constant through unseen.
    covered_by: HashMap<String, String>,
}

/// The words of a piece of source: every name it could use, and more (locals, fields, words in
/// strings and comments), so a function it might call is never missed.
fn words(text: &str) -> HashSet<&str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).collect()
}

/// The functions of a file that only its tests use: neither `pub`, nor `main`, nor a method, nor
/// used by anything the program runs (a constant, or a function those use), but used by a test or
/// a sample fn. They are test code living in the program file (an oracle, an assert helper, what a
/// sample fn builds with): a mutant there changes what a test checks with, not what the program
/// does. A function nothing uses is not one; its mutants say that nothing runs it.
///
/// Only a file with a `main` or `pub` items says what its program is: in one without, what the
/// tests call is the code under test, and nothing is a helper.
pub(crate) fn test_helpers(src: &SourceFile, file: &ast::File) -> Vec<String> {
    let surface = file.items.iter().any(|i| match i {
        Item::Fn(d) => d.public || d.export.is_some() || d.name.name == "main",
        Item::Const(c) => c.public,
        Item::Struct(s) => s.public,
        Item::Enum(e) => e.public,
        _ => false,
    });
    if !surface {
        return Vec::new();
    }
    // Each item: its name if a function that is not a root, and the words of its text.
    let mut program: Vec<(Option<&str>, HashSet<&str>)> = Vec::new();
    let mut tests: Vec<HashSet<&str>> = Vec::new();
    for item in &file.items {
        match item {
            Item::Fn(d) if d.sample.is_some() => tests.push(words(src.slice(d.span))),
            Item::Fn(d) => {
                let root = d.public
                    || d.receiver.is_some()
                    || d.external.is_some()
                    || d.export.is_some()
                    || d.name.name == "main";
                program.push(((!root).then_some(d.name.name.as_str()), words(src.slice(d.span))));
            }
            Item::Const(c) => program.push((None, words(src.slice(c.span)))),
            Item::Test(t) => tests.push(words(src.slice(t.span))),
            _ => {}
        }
    }
    // What the program runs: the roots, and every function their text names, until nothing is added.
    let mut runs: Vec<bool> = program.iter().map(|(name, _)| name.is_none()).collect();
    loop {
        let named: Vec<usize> = (0..program.len())
            .filter(|&k| !runs[k])
            .filter(|&k| {
                let name = program[k].0.unwrap();
                (0..program.len()).any(|j| runs[j] && program[j].1.contains(name))
            })
            .collect();
        if named.is_empty() {
            break;
        }
        named.into_iter().for_each(|k| runs[k] = true);
    }
    // Of the rest, those a test or sample fn uses, and what those use in turn.
    let mut helpers: Vec<&str> = Vec::new();
    loop {
        let before = helpers.len();
        for k in (0..program.len()).filter(|&k| !runs[k]) {
            let name = program[k].0.unwrap();
            let used = tests.iter().any(|w| w.contains(name))
                || (0..program.len())
                    .any(|j| j != k && helpers.contains(&program[j].0.unwrap_or("")) && program[j].1.contains(name));
            if used && !helpers.contains(&name) {
                helpers.push(name);
            }
        }
        if helpers.len() == before {
            break;
        }
    }
    helpers.into_iter().map(String::from).collect()
}

/// The mutants of the file's functions and constants (of those in `only`), and the functions left
/// alone as test helpers.
fn mutants(src: &SourceFile, file: &ast::File, only: Option<&[String]>) -> Found {
    let mut sites = Sites {
        src,
        text: &src.text,
        function: String::new(),
        line: EVERYWHERE,
        out: Vec::new(),
        excused: Vec::new(),
        starting: None,
    };
    let mut allowed = Vec::new();
    let helpers = test_helpers(src, file);
    let mut left_alone = Vec::new();
    // An `allow mutants` before the first of a run of constants (no blank line between them, as
    // one doc comment covers them) covers the run: tags that only need to differ come in runs.
    // (where the run starts, where its allow's const is, that const's name)
    let mut run: Option<(usize, usize, String)> = None;
    let mut covered_by = HashMap::new();
    for item in &file.items {
        if let Item::Const(c) = item {
            let starts = crate::proj::first_of_const_run(&src.text, c.name.span.start);
            if c.allows.iter().any(|a| a.lint.name == "mutants") {
                run = Some((starts, c.name.span.start, c.name.name.clone()));
            } else if run.as_ref().is_some_and(|(s, ..)| *s != starts) {
                run = None;
            }
            if only.is_none_or(|o| o.contains(&c.name.name)) {
                if let Some((_, at, owner)) = &run {
                    allowed.push((c.name.name.clone(), *at));
                    if *owner != c.name.name {
                        covered_by.insert(c.name.name.clone(), owner.clone());
                    }
                }
                sites.function = c.name.name.clone();
                sites.line = EVERYWHERE;
                sites.expr(&c.value);
            }
        }
        let Item::Fn(d) = item else { continue };
        // A sample fn makes test inputs: a mutant there makes other valid inputs, which no test
        // can tell from the real ones.
        if d.external.is_some() || d.sample.is_some() {
            continue;
        }
        let name = match &d.receiver {
            Some(r) => format!("{}.{}", r.ty.name, d.name.name),
            None => d.name.name.clone(),
        };
        if only.is_some_and(|o| !o.contains(&name)) {
            continue;
        }
        if d.receiver.is_none() && helpers.contains(&name) {
            left_alone.push(name);
            continue;
        }
        if d.allows.iter().any(|a| a.lint.name == "mutants") {
            allowed.push((name.clone(), d.name.span.start));
        }
        sites.function = name;
        sites.block(&d.body);
    }
    sites.out.sort_by_key(|m| (m.start, m.end));
    Found { list: sites.out, allowed, excused: sites.excused, helpers: left_alone, covered_by }
}

/// The spans of the values of `let` and `var` statements in `file` that no path reads, by what
/// the compiler found (`Program::dead_inits`, with the program's lines).
fn dead_values(src: &SourceFile, file: &ast::File, program: &Program, name: &str) -> Vec<(usize, usize)> {
    let mut found: HashSet<(String, usize)> = HashSet::new();
    for (local, id) in &program.dead_inits {
        if let Some(line) = program.lines.get(*id).and_then(|l| l.strip_prefix(name)?.strip_prefix(':')?.parse().ok()) {
            found.insert((local.clone(), line));
        }
    }
    fn block(b: &ast::Block, src: &SourceFile, found: &HashSet<(String, usize)>, out: &mut Vec<(usize, usize)>) {
        for s in &b.stmts {
            match &s.kind {
                StmtKind::Let { name, init, otherwise, .. } => {
                    if found.contains(&(name.name.clone(), src.line_col(s.span.start).0)) {
                        out.push((init.span.start, init.span.end));
                    }
                    if let Some(o) = otherwise {
                        block(&o.body, src, found, out);
                    }
                }
                StmtKind::If { then, else_, .. } => {
                    block(then, src, found, out);
                    let mut rest = else_.as_deref();
                    while let Some(e) = rest {
                        match e {
                            Else::Block(b) => {
                                block(b, src, found, out);
                                rest = None;
                            }
                            Else::If(st) => match &st.kind {
                                StmtKind::If { then, else_, .. } => {
                                    block(then, src, found, out);
                                    rest = else_.as_deref();
                                }
                                _ => rest = None,
                            },
                        }
                    }
                }
                StmtKind::While { body, .. } | StmtKind::For { body, .. } | StmtKind::ForEach { body, .. } => {
                    block(body, src, found, out)
                }
                StmtKind::Match { arms, .. } => arms.iter().for_each(|a| block(&a.body, src, found, out)),
                StmtKind::Assign { otherwise: Some(o), .. } | StmtKind::LetParts { otherwise: Some(o), .. } => {
                    block(&o.body, src, found, out)
                }
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    if found.is_empty() {
        return out;
    }
    for item in &file.items {
        if let Item::Fn(d) = item {
            block(&d.body, src, &found, &mut out);
        }
    }
    out
}

/// One run of a program, as it went unchanged: a test, or one of its goldens (an index into
/// `Target::goldens`).
struct Run {
    test: Option<usize>,
    golden: Option<usize>,
    /// As its approved usage names it: `test "name"`, `main` or ``main `case` ``.
    name: String,
    /// What it took unchanged: steps, bytes allocated and bytes copied.
    counts: [u64; 3],
    /// What its approved usage allows, if the file has one that names it.
    approved: Option<[u64; 3]>,
    /// The lines of statements it ran (`file:line`). A run that does not run the mutated statement
    /// goes exactly as it did, so it cannot notice the mutant.
    lines: HashSet<String>,
}

impl Run {
    fn sees(&self, file: &str, line: usize) -> bool {
        line == EVERYWHERE || self.lines.contains(&format!("{file}:{line}"))
    }

    /// What a mutant may take here: ten times as many steps, so one that loops is noticed.
    fn budget(&self, max_steps: Option<u64>) -> u64 {
        max_steps.unwrap_or(self.counts[0].saturating_mul(10).saturating_add(10_000))
    }

    /// What `verify` would report of a run that passes but took `now`: more than its approved
    /// usage, and more than it took unchanged (growth the mutant did not cause is not its doing).
    fn grew(&self, now: [u64; 3]) -> Option<String> {
        let allowed = self.approved?;
        (0..3)
            .find(|&k| now[k] > allowed[k] && now[k] > self.counts[k])
            .map(|k| format!("{} {}, approved {}", now[k], crate::usage::UNITS[k], allowed[k]))
    }
}

/// A program run for the mutants: its approved goldens if it has a main (the first, then each
/// case, by name), and its runs, cheapest first.
struct Target {
    file: String,
    goldens: Vec<(String, Output, Input)>,
    runs: Vec<Run>,
    /// The program unchanged, compiled with its lines, to compare a survivor's values with.
    program: Program,
}

impl Target {
    /// How a golden is named in a verdict: `the golden of FILE`, with its case if it is one.
    fn golden_name(&self, at: usize) -> String {
        match golden::case_of(&self.goldens[at].0, &self.file) {
            Some(case) => format!("the golden of {}, case `{case}`", self.file),
            None => format!("the golden of {}", self.file),
        }
    }
}

/// What the golden runs that passed took, by their index in `Target::runs`, or what noticed.
type Judged = Result<Vec<(usize, [u64; 3])>, String>;

/// What the runs of a program that can see the mutant say: `Err` with what noticed (the first
/// that does), or `Ok` with what each golden run that passed took, for `over_usage`.
fn judge(
    project: &Project,
    target: &Target,
    program: &Program,
    file: &str,
    line: usize,
    max_steps: Option<u64>,
) -> Result<Judged, String> {
    let seeing: Vec<&Run> = target.runs.iter().filter(|r| r.sees(file, line)).collect();
    let tests: Vec<(usize, u64)> = seeing.iter().filter_map(|r| r.test.map(|t| (t, r.budget(max_steps)))).collect();
    if !tests.is_empty() {
        let mut ffi = crate::c_functions(program)?;
        let root = project.root.clone();
        let p = program.clone();
        let noticed = anvil_interp::run_on_big_stack(move || {
            tests.into_iter().find_map(|(t, steps)| {
                let r = crate::testing::run_one(&p, t, crate::PROPERTY_CASES, 0, Some(steps), None, &mut ffi, &root);
                r.failure.map(|_| (r.name, r.stopped))
            })
        });
        if let Some((name, stopped)) = noticed {
            let how = if stopped { " (it ran out of steps)" } else { "" };
            return Ok(Err(format!("test \"{name}\" in {}{how}", target.file)));
        }
    }
    // A golden run is counted as it runs, so what it took is kept.
    let mut took = Vec::new();
    for (k, run) in target.runs.iter().enumerate().filter(|(_, r)| r.sees(file, line)) {
        let Some(at) = run.golden else { continue };
        let (_, want, input) = &target.goldens[at];
        match golden::interpret(program.clone(), Some(run.budget(max_steps)), &project.root, input) {
            Err(_) => return Ok(Err(format!("{} (it ran out of steps)", target.golden_name(at)))),
            Ok((got, c)) => {
                if golden::difference(want, &got).is_some() {
                    return Ok(Err(target.golden_name(at)));
                }
                took.push((k, [c.steps, c.bytes, c.copied]));
            }
        }
    }
    Ok(Ok(took))
}

/// For a mutant every run passes: the first run that now takes more than its approved usage,
/// which verify would report, so a mutant that only makes code slower or hungrier is noticed.
/// Only such a would-be survivor's tests are run again to be counted, so counting costs little.
fn over_usage(
    project: &Project,
    target: &Target,
    program: Program,
    file: &str,
    line: usize,
    golden_took: Vec<(usize, [u64; 3])>,
    max_steps: Option<u64>,
) -> Result<Option<String>, String> {
    let said = |k: usize, what: String| {
        Some(format!("the approved usage of {} in {} ({what})", target.runs[k].name, target.file))
    };
    for (k, now) in golden_took {
        if let Some(what) = target.runs[k].grew(now) {
            return Ok(said(k, what));
        }
    }
    let counted: Vec<(usize, usize, u64)> = target
        .runs
        .iter()
        .enumerate()
        .filter(|(_, r)| r.approved.is_some() && r.sees(file, line))
        .filter_map(|(k, r)| r.test.map(|t| (k, t, r.budget(max_steps))))
        .collect();
    if counted.is_empty() {
        return Ok(None);
    }
    let mut ffi = crate::c_functions(&program)?;
    let root = project.root.clone();
    let took: Vec<(usize, [u64; 3])> = anvil_interp::run_on_big_stack(move || {
        counted
            .into_iter()
            .map(|(k, t, steps)| {
                let mut rec = anvil_interp::Recorder::new(&program);
                let r = crate::testing::run_one(
                    &program,
                    t,
                    crate::PROPERTY_CASES,
                    0,
                    Some(steps),
                    Some(&mut rec),
                    &mut ffi,
                    &root,
                );
                (k, r.usage)
            })
            .collect()
    });
    Ok(took.into_iter().find_map(|(k, now)| target.runs[k].grew(now).and_then(|what| said(k, what))))
}

/// `compile`, with the lines of statements kept, to see which each run runs.
fn compile_lines(files: Files, file: &str) -> Result<Program, String> {
    let src = files.load(file).map_err(|r| r.json["error"].as_str().unwrap_or("").to_string())?;
    match anvil_front::compile_lines(&src, &files.loader()) {
        (_, Ok(p)) => Ok(p),
        (_, Err(d)) => Err(format!("{} error(s), the first {}: {}", d.len(), d[0].code, d[0].message)),
    }
}

fn compile(files: Files, file: &str) -> Result<Program, String> {
    let src = files.load(file).map_err(|r| r.json["error"].as_str().unwrap_or("").to_string())?;
    match anvil_front::compile_with(&src, &files.loader()) {
        (_, Ok(p)) => Ok(p),
        (_, Err(d)) => Err(format!("{} error(s), the first {}: {}", d.len(), d[0].code, d[0].message)),
    }
}

/// The baseline of one program: its tests and golden must pass unchanged, and say what each run
/// takes and reaches.
fn baseline(project: &Project, file: &str, program: Program) -> Result<Target, String> {
    let original = program.clone();
    let mut goldens = Vec::new();
    if program.main.is_some() {
        for name in golden::names(project, file) {
            if let Some(want) = golden::read(project, &name)? {
                let input = golden::read_input(project, &name)?;
                goldens.push((name, want, input));
            }
        }
    }
    let mut ffi = crate::c_functions(&program)?;
    let root = project.root.clone();
    let p = program.clone();
    let ran = anvil_interp::run_on_big_stack(move || {
        let mut out = Vec::new();
        for t in 0..p.tests.len() {
            let mut rec = anvil_interp::Recorder::new(&p);
            let r = crate::testing::run_one(&p, t, crate::PROPERTY_CASES, 0, None, Some(&mut rec), &mut ffi, &root);
            let run = Run {
                test: Some(t),
                golden: None,
                name: format!("test \"{}\"", r.name),
                counts: r.usage,
                approved: None,
                lines: golden::lines_run(&p, &rec),
            };
            out.push((r.failure.map(|_| r.name), run));
        }
        out
    });
    let mut runs = Vec::new();
    for (failed, run) in ran {
        if let Some(name) = failed {
            return Err(format!("test \"{name}\" in {file} fails before any change; fix it first"));
        }
        runs.push(run);
    }
    for (at, (name, want, input)) in goldens.iter().enumerate() {
        let (got, counts, lines) = golden::interpret_reaching(program.clone(), None, &project.root, input)?;
        if golden::difference(want, &got).is_some() {
            let which = golden::case_of(name, file).map(|c| format!(", case `{c}`,")).unwrap_or_default();
            return Err(format!("{file}{which} does not match its golden before any change; fix it first"));
        }
        let run_name = match golden::case_of(name, file) {
            Some(case) => format!("main `{case}`"),
            None => "main".to_string(),
        };
        let counts = [counts.steps, counts.bytes, counts.copied];
        runs.push(Run { test: None, golden: Some(at), name: run_name, counts, approved: None, lines });
    }
    // What verify would hold each run to.
    if let Some(approved) = crate::usage::approved(project, file)? {
        for run in &mut runs {
            run.approved = approved.iter().find(|u| u.run == run.name).map(|u| u.counts);
        }
    }
    runs.sort_by_key(|r| r.counts[0]);
    Ok(Target { file: file.to_string(), goldens, runs, program: original })
}

/// What became of one mutant.
#[derive(Clone)]
struct Verdict {
    status: &'static str,
    by: Option<String>,
    /// Killed only because a run took more than its approved usage.
    by_usage: bool,
    /// Whether any run runs the statement it is in.
    reached: bool,
    /// Runs that run it and have no approved usage, so taking more steps there goes unnoticed.
    unmeasured: usize,
    /// For a survivor nothing excuses: where its values first differ from the original's.
    differs: Option<Differs>,
}

/// Runs one mutant against the targets that can see it.
fn try_mutant(
    project: &Project,
    src: &SourceFile,
    file: &str,
    m: &Mutant,
    targets: &[Target],
    max_steps: Option<u64>,
    explain: bool,
) -> Result<Verdict, String> {
    let mut changed = String::with_capacity(src.text.len());
    changed.push_str(&src.text[..m.start]);
    changed.push_str(&m.text);
    changed.push_str(&src.text[m.end..]);
    // In canonical layout, so a left-out line is not a layout error.
    if let Ok(t) = anvil_front::fmt::format(&SourceFile::new(file.to_string(), changed.clone())) {
        changed = t;
    }
    let reached = targets.iter().any(|t| t.runs.iter().any(|r| r.sees(file, m.line)));
    let unmeasured =
        targets.iter().flat_map(|t| t.runs.iter()).filter(|r| r.sees(file, m.line) && r.approved.is_none()).count();
    let open: HashMap<String, String> = [(file.to_string(), changed)].into();
    let files = Files { root: &project.root, open: Some(&open) };
    let mut passed = Vec::new();
    for t in targets {
        // Whether the file still compiles is always asked; another program only if it can tell.
        if t.file != file && !t.runs.iter().any(|r| r.sees(file, m.line)) {
            continue;
        }
        let program = match compile(files, &t.file) {
            Ok(p) => p,
            Err(_) if t.file == file => {
                return Ok(Verdict { status: "invalid", by: None, by_usage: false, reached, unmeasured, differs: None })
            }
            // It compiles alone but breaks an importer: that importer noticed.
            Err(e) => {
                return Ok(Verdict {
                    status: "killed",
                    by: Some(format!("{} no longer compiles ({e})", t.file)),
                    by_usage: false,
                    reached,
                    unmeasured,
                    differs: None,
                })
            }
        };
        match judge(project, t, &program, file, m.line, max_steps)? {
            Err(by) => {
                return Ok(Verdict {
                    status: "killed",
                    by: Some(by),
                    by_usage: false,
                    reached,
                    unmeasured,
                    differs: None,
                })
            }
            Ok(took) => passed.push((t, program, took)),
        }
    }
    // Nothing failed anywhere; only then is what the runs took asked.
    for (t, program, took) in passed {
        if let Some(by) = over_usage(project, t, program, file, m.line, took, max_steps)? {
            return Ok(Verdict { status: "killed", by: Some(by), by_usage: true, reached, unmeasured, differs: None });
        }
    }
    let differs = if explain { Some(differs(project, file, m, files, targets, max_steps)?) } else { None };
    Ok(Verdict { status: "survived", by: None, by_usage: false, reached, unmeasured, differs })
}

/// Values kept of one test's run, at most: past them, a difference is not looked for.
const VALUES_KEPT: usize = 4_000_000;

/// Tests a survivor's values are compared in, at most.
const TESTS_COMPARED: usize = 16;

/// Paths that part join again where this many values in a row agree, at the same places (or both
/// runs end)...
const REJOINED: usize = 2;

/// ...within this many values of where each parted.
const REJOIN_WITHIN: usize = 256;

/// Where a surviving mutant's values first differ from the original's, in the tests that run its
/// statement: that tells "no test looks" (they differ, and here is an input where they do) from
/// "nothing can look" (they never differ on any input the tests give).
#[derive(Clone)]
enum Differs {
    /// Never, in the values the tests computed: `here` of them on the mutant's own line.
    Never {
        here: usize,
        tests: usize,
    },
    First(Box<First>),
}

/// The first difference, and the first after it on another line, if any.
#[derive(Clone)]
struct First {
    test: String,
    /// The case of a property test and its inputs.
    case: Option<(u64, String)>,
    at: Point,
    /// The first difference elsewhere: None when nothing computed elsewhere differed.
    then: Option<Point>,
    /// The first difference is what the mutant's statement returns: it leaves for the caller.
    returned: bool,
}

/// Where the two runs first differ.
#[derive(Clone)]
enum Point {
    /// The same place, computing a different value.
    Value(Shown),
    /// Different places: the paths part, each going on to the line of its next value (None where
    /// its run ended).
    Parted { original: Option<String>, mutant: Option<String> },
}

/// One value of the mutant's run beside the original's, where they differ.
#[derive(Clone)]
struct Shown {
    line: String,
    what: anvil_interp::values::What,
    mutant: String,
    original: String,
}

/// The values one test computes on `program`, keeping the text of the entries in `show`.
fn values_of(
    project: &Project,
    program: &Program,
    test: usize,
    steps: u64,
    show: &[usize],
) -> Result<anvil_interp::values::Values, String> {
    let mut ffi = crate::c_functions(program)?;
    let root = project.root.clone();
    let p = program.clone();
    let show = show.to_vec();
    Ok(anvil_interp::run_on_big_stack(move || {
        let mut rec = anvil_interp::Recorder::new(&p);
        rec.values = Some(anvil_interp::values::Values::new(VALUES_KEPT, &show));
        crate::testing::run_one(&p, test, crate::PROPERTY_CASES, 0, Some(steps), Some(&mut rec), &mut ffi, &root);
        rec.values.take().expect("set above")
    }))
}

/// Where the mutant's values first differ from the original's, in the tests of each target that
/// run its statement; `files` holds the mutant.
fn differs(
    project: &Project,
    file: &str,
    m: &Mutant,
    files: Files,
    targets: &[Target],
    max_steps: Option<u64>,
) -> Result<Differs, String> {
    use anvil_interp::values::{Seen, NO_LINE};
    let key = format!("{file}:{}", m.line);
    // The lines of `program` that are the mutant's statement's.
    let own = |program: &Program| -> HashSet<u32> {
        program.lines.iter().enumerate().filter(|(_, l)| **l == key).map(|(k, _)| k as u32).collect()
    };
    // A left-out statement takes its lines with it: the mutant's lines after it are numbered as
    // the original's, so the two runs' places can be compared.
    let lines_in = |f: Files| f.load(file).map(|s| s.text.lines().count() as i64).unwrap_or(0);
    let shift = lines_in(Files::disk(&project.root)) - lines_in(files);
    let place = |program: &Program, line: u32, mutated: bool| -> String {
        if line == NO_LINE {
            return "a line unknown".to_string();
        }
        let at = program.lines[line as usize].clone();
        match at.strip_prefix(&format!("{file}:")).and_then(|l| l.parse::<i64>().ok()) {
            Some(l) if mutated && l > m.line as i64 => format!("{file}:{}", l + shift),
            _ => at,
        }
    };
    let (mut here, mut tests) = (0, 0);
    for t in targets {
        let seeing: Vec<(usize, u64)> = t
            .runs
            .iter()
            .filter(|r| r.sees(file, m.line))
            .filter_map(|r| r.test.map(|k| (k, r.budget(max_steps))))
            .collect();
        if seeing.is_empty() {
            continue;
        }
        let mutant = compile_lines(files, &t.file)?;
        let mine = own(&t.program);
        // The same value of the same kind at the same place.
        let same = |a: &Seen, b: &Seen| {
            a.hash == b.hash && a.what == b.what && place(&t.program, a.line, false) == place(&mutant, b.line, true)
        };
        for (test, steps) in seeing {
            if tests == TESTS_COMPARED {
                break;
            }
            tests += 1;
            let a = values_of(project, &t.program, test, steps, &[])?;
            let b = values_of(project, &mutant, test, steps, &[])?;
            here += a.seen.iter().filter(|s| mine.contains(&s.line)).count();
            let n = a.seen.len().min(b.seen.len());
            let first = (0..n).find(|&k| !same(&a.seen[k], &b.seen[k]));
            let first = match first {
                Some(k) => k,
                // One stopped early (it may have been cut short at the limit): what both kept agrees.
                None if a.seen.len() == b.seen.len() || a.full || b.full => continue,
                None => n,
            };
            // Each point: the same place with two values, or two places.
            let parted = |ka: Option<usize>, kb: Option<usize>| -> bool {
                match (ka, kb) {
                    (Some(x), Some(y)) => {
                        place(&t.program, a.seen[x].line, false) != place(&mutant, b.seen[y].line, true)
                            || a.seen[x].what != b.seen[y].what
                    }
                    _ => true,
                }
            };
            // Where paths that parted at (i, j) join again: the nearest positions from which
            // REJOINED values agree (or both runs end), within REJOIN_WITHIN values of each.
            let rejoin = |i: usize, j: usize| -> Option<(usize, usize)> {
                let (na, nb) = (a.seen.len(), b.seen.len());
                for total in 1..=2 * REJOIN_WITHIN {
                    for p in total.saturating_sub(REJOIN_WITHIN)..=total.min(REJOIN_WITHIN) {
                        let (x, y) = (i + p, j + (total - p));
                        if x > na || y > nb {
                            continue;
                        }
                        let w = REJOINED.min(na - x).min(nb - y);
                        let ends = na - x == w && nb - y == w;
                        if (w == REJOINED || ends) && (0..w).all(|k| same(&a.seen[x + k], &b.seen[y + k])) {
                            return Some((x, y));
                        }
                    }
                }
                None
            };
            // After the first difference, the first that matters: values that differ on the
            // mutant's own line are its doing, and paths that part and join again lose what the
            // one computed apart. None when nothing else differs.
            let (na, nb) = (a.seen.len(), b.seen.len());
            let (mut i, mut j) = (first, first);
            let elsewhere = loop {
                while i < na && j < nb && same(&a.seen[i], &b.seen[j]) {
                    i += 1;
                    j += 1;
                }
                if (i == na && j == nb) || ((i == na || j == nb) && (a.full || b.full)) {
                    break None;
                }
                if !parted((i < na).then_some(i), (j < nb).then_some(j)) {
                    // What the statement returns leaves it: the caller may look.
                    if mine.contains(&a.seen[i].line) && a.seen[i].what != anvil_interp::values::What::Return {
                        i += 1;
                        j += 1;
                        continue;
                    }
                    break Some((Some(i), Some(j)));
                }
                match rejoin(i, j) {
                    Some((x, y)) => (i, j) = (x, y),
                    None => break Some(((i < na).then_some(i), (j < nb).then_some(j))),
                }
            };
            let at_ab = (a.seen.get(first).map(|_| first), b.seen.get(first).map(|_| first));
            let returned = elsewhere == Some(at_ab);
            let elsewhere = elsewhere.filter(|_| !returned);
            let then_ab = elsewhere;
            // The values at points where the places agree, as text.
            let (mut show_a, mut show_b) = (Vec::new(), Vec::new());
            for (ka, kb) in std::iter::once(at_ab).chain(then_ab) {
                if !parted(ka, kb) {
                    show_a.extend(ka);
                    show_b.extend(kb);
                }
            }
            let (a2, b2) = if show_a.is_empty() {
                (None, None)
            } else {
                (
                    Some(values_of(project, &t.program, test, steps, &show_a)?),
                    Some(values_of(project, &mutant, test, steps, &show_b)?),
                )
            };
            let text = |v: &Option<anvil_interp::values::Values>, k: usize| -> String {
                v.as_ref().and_then(|v| v.shown.get(&k).cloned().flatten()).unwrap_or_default()
            };
            let point = |(ka, kb): (Option<usize>, Option<usize>)| -> Point {
                match (ka, kb) {
                    (Some(x), Some(y)) if !parted(ka, kb) => {
                        let (mutant, original) = around_difference(&text(&b2, y), &text(&a2, x));
                        Point::Value(Shown {
                            line: place(&t.program, a.seen[x].line, false),
                            what: a.seen[x].what,
                            mutant,
                            original,
                        })
                    }
                    _ => Point::Parted {
                        original: ka.map(|x| place(&t.program, a.seen[x].line, false)),
                        mutant: kb.map(|y| place(&mutant, b.seen[y].line, true)),
                    },
                }
            };
            let at = point(at_ab);
            let then = then_ab.map(point);
            let case = a.case_at(first).map(|(c, inputs)| (c, inputs.to_string()));
            let test_name = format!("test \"{}\" in {}", t.program.tests[test].name, t.file);
            return Ok(Differs::First(Box::new(First { test: test_name, case, at, then, returned })));
        }
    }
    Ok(Differs::Never { here, tests })
}

impl Differs {
    /// What the report says of it, after the survivor's line.
    fn said(&self) -> String {
        use anvil_interp::values::What;
        let is = |what: What| match what {
            What::Value => "the value is",
            What::Condition => "the condition is",
            What::Return => "it returns",
            What::Case(_) => "the case is",
        };
        let to = |at: &Option<String>| at.clone().unwrap_or_else(|| "the end of the test".to_string());
        match self {
            Differs::Never { tests: 0, .. } => String::new(),
            Differs::Never { here: 0, tests } => format!(
                "; no value the {tests} test(s) running it computed differed from the original's: give an input \
                 that tells them apart, or, if none can, allow it, saying why"
            ),
            Differs::Never { here, tests } => format!(
                "; its value never differed from the original's: the {tests} test(s) running it computed it {here} \
                 time(s), always alike: give an input that tells them apart, or, if none can, allow it, saying why"
            ),
            Differs::First(f) => {
                let case = match &f.case {
                    Some((c, inputs)) => format!(", case {}, for all: {inputs}", c + 1),
                    None => String::new(),
                };
                let at = match &f.at {
                    Point::Value(s) => {
                        format!("at {}, {} {} where the original's is {}", s.line, is(s.what), s.mutant, s.original)
                    }
                    Point::Parted { original, mutant } => format!(
                        "there the paths part: the original goes on to {}, the mutant to {}",
                        to(original),
                        to(mutant)
                    ),
                };
                match &f.then {
                    None if f.returned => format!(
                        "; it differs first in {}{case}: {at}, which its caller is given: a test that asserts on \
                         that would notice",
                        f.test
                    ),
                    None if matches!(f.at, Point::Parted { .. }) => format!(
                        "; it differs first in {}{case}: {at}; but they join again and nothing computed after \
                         differs, so the difference is lost before anything can see it: if it always is, allow it, \
                         saying why",
                        f.test
                    ),
                    None => format!(
                        "; it differs first in {}{case}: {at}; but nothing computed elsewhere differed, so the \
                         difference is lost before anything can see it: if it always is, allow it, saying why",
                        f.test
                    ),
                    Some(Point::Value(t)) => format!(
                        "; it differs first in {}{case}: {at}; and then at {}, where {} {} for the original's {}: \
                         a test that asserts on that would notice",
                        f.test,
                        t.line,
                        is(t.what),
                        t.mutant,
                        t.original
                    ),
                    Some(Point::Parted { .. }) if matches!(f.at, Point::Parted { .. }) => format!(
                        "; it differs first in {}{case}: {at}, and they do not join again: a test that asserts on \
                         what either path computes would notice",
                        f.test
                    ),
                    Some(Point::Parted { original, mutant }) => format!(
                        "; it differs first in {}{case}: {at}; and then the paths part: the original goes on to {}, \
                         the mutant to {}: a test that asserts on what either path computes would notice",
                        f.test,
                        to(original),
                        to(mutant)
                    ),
                }
            }
        }
    }

    fn json(&self) -> serde_json::Value {
        let point = |p: &Point| match p {
            Point::Value(s) => json!({ "line": s.line, "mutant": s.mutant, "original": s.original }),
            Point::Parted { original, mutant } => {
                json!({ "parted": true, "original_goes_to": original, "mutant_goes_to": mutant })
            }
        };
        match self {
            Differs::Never { here, tests } => json!({ "never": true, "tests": tests, "computed_here": here }),
            Differs::First(f) => json!({
                "never": false,
                "test": f.test,
                "case": f.case.as_ref().map(|(c, _)| c + 1),
                "inputs": f.case.as_ref().map(|(_, i)| i),
                "at": point(&f.at),
                "then": f.then.as_ref().map(point),
            }),
        }
    }
}

/// Workers for the mutants: `ANVIL_THREADS` or the machine's cores, at most 8 (each may hold what
/// its runs allocate), and one when C functions are involved, which may not expect threads.
fn workers(programs: &[Program], mutants: usize) -> usize {
    if programs.iter().any(|p| p.funcs.iter().any(|f| f.external.is_some())) {
        return 1;
    }
    let wanted = std::env::var("ANVIL_THREADS").ok().and_then(|v| v.parse::<usize>().ok());
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    wanted.unwrap_or(cores).clamp(1, 8).min(mutants.max(1))
}

pub fn mutate(root: &Path, file: &str, only: Option<&str>, max_steps: Option<u64>) -> Report {
    let project = match Project::discover(root) {
        Ok(p) => p,
        Err(e) => return Report::usage(format!("{e}; mutate reruns a project's tests and goldens")),
    };
    let file = file.replace('\\', "/");
    let disk = Files::disk(&project.root);
    let src = match disk.load(&file) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let ast = match anvil_front::parse(&src) {
        Ok(a) => a,
        Err(d) => return crate::diagnostics(std::slice::from_ref(&src), &d),
    };
    let only: Option<Vec<String>> = only.map(|o| o.split(',').map(|s| s.trim().to_string()).collect());
    let Found { list, allowed, excused, helpers, covered_by } = mutants(&src, &ast, only.as_deref());
    // A name the file does not declare is a mistake; one with nothing to change is said and passed.
    let mut nothing = Vec::new();
    if let Some(names) = &only {
        let known: Vec<String> = mutants(&src, &ast, None).list.into_iter().map(|m| m.function).collect();
        let declared: Vec<String> = ast
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Fn(d) => Some(match &d.receiver {
                    Some(r) => format!("{}.{}", r.ty.name, d.name.name),
                    None => d.name.name.clone(),
                }),
                Item::Const(c) => Some(c.name.name.clone()),
                _ => None,
            })
            .collect();
        if let Some(missing) = names.iter().find(|n| !declared.contains(n)) {
            return Report::usage(format!("{file} declares no function or constant `{missing}`"));
        }
        nothing = names.iter().filter(|n| !known.contains(n) && !helpers.contains(n)).cloned().collect();
    }
    // The file itself, then every project file whose program includes it.
    let mut targets = Vec::new();
    let mut names = vec![file.clone()];
    for f in &project.files {
        if *f == file {
            continue;
        }
        if let Ok(p) = compile(disk, f) {
            if p.modules.contains(&file) {
                names.push(f.clone());
            }
        }
    }
    let mut programs: Vec<Program> = Vec::new();
    // How long the unchanged runs take, for an estimate up front (round fourteen's compressor
    // waited 40 minutes for 222 mutants with nothing to say how long).
    let started = Instant::now();
    for f in &names {
        let program = match compile_lines(disk, f) {
            Ok(p) => p,
            Err(e) => return Report::usage(format!("{f} does not compile before any change ({e}); fix it first")),
        };
        programs.push(program.clone());
        match baseline(&project, f, program) {
            Ok(t) => targets.push(t),
            Err(e) => return Report::usage(e),
        }
    }
    // A value no path reads (every path writes the local first) cannot be told from another.
    let dead = dead_values(&src, &ast, &programs[0], &file);
    let before = list.len();
    let list: Vec<Mutant> =
        list.into_iter().filter(|m| !dead.iter().any(|(s, e)| *s <= m.start && m.end <= *e)).collect();
    let unread = before - list.len();
    // Survivors an allow excuses are not survivors, in the running count either.
    let excuses = |m: &Mutant| excused.iter().any(|x| x.covers(m)) || allowed.iter().any(|(f, _)| *f == m.function);
    // Mutants run side by side and report as they end; their results keep source order.
    let threads = workers(&programs, list.len());
    drop(programs);
    let total = list.len();
    let show = crate::PROGRESS.load(Ordering::Relaxed);
    // No time is promised before any mutant ran: a mutant is checked before it runs, and one that
    // loops runs to its step limit, so round seventeen's "at most about 65 s" took 11 minutes. The
    // pace measured as they end says how long is left.
    if show {
        let once = started.elapsed().as_secs_f64();
        eprintln!(
            "mutate: {total} mutant(s) of {file}, against {}, on {threads} thread(s); the unchanged runs took \
             {once:.1} s (each mutant runs only those that reach its line, cheapest first, until one \
             notices; one that loops runs to its step limit); every 15 s a line says how long is left",
            names.join(", "),
        );
    }
    // They run in an order shuffled by a fixed seed, so the pace so far is a fair sample: in source
    // order round eighteen's 426 mutants said 65 s left after the cheap ones and took 9 minutes.
    // Each verdict keeps its place, so what is reported does not change.
    let mut order: Vec<usize> = (0..total).collect();
    let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
    for i in (1..total).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        order.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    let next = AtomicUsize::new(0);
    let began = Instant::now();
    let finished = Mutex::new((vec![None; total], 0usize, 0usize, Instant::now()));
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(&k) = order.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let m = &list[k];
                    let v = try_mutant(&project, &src, &file, m, &targets, max_steps, !excuses(m));
                    let mut f = finished.lock().expect("a mutant's worker crashed");
                    f.1 += 1;
                    // Survivors are counted here and listed once, at the end, on stdout.
                    if matches!(&v, Ok(r) if r.status == "survived") && !excuses(m) {
                        f.2 += 1;
                    }
                    if show && f.3.elapsed().as_secs() >= 15 {
                        f.3 = Instant::now();
                        let left = began.elapsed().as_secs_f64() * (total - f.1) as f64 / f.1 as f64;
                        eprintln!(
                            "mutate: {} of {total} done, {} survived; about {} left at this pace (they run in a \
                         shuffled order, so the pace is a fair sample)",
                            f.1,
                            f.2,
                            duration(left)
                        );
                    }
                    f.0[k] = Some(v);
                }
            });
        }
    });
    let verdicts = finished.into_inner().expect("a mutant's worker crashed").0;
    // A mutant that only makes code slower is noticed by the approved usage; without one it is not.
    let measured = targets.iter().any(|t| t.file == file && t.runs.iter().any(|r| r.approved.is_some()));
    let mut results = Vec::new();
    let mut text = String::new();
    let (mut killed, mut survived, mut invalid, mut allowed_to_survive, mut by_usage) = (0, 0, 0, 0, 0);
    let mut survivors_in: HashMap<&str, usize> = HashMap::new();
    let mut useful = vec![false; excused.len()];
    // Kills that only usage made (the mutant just took more steps), by allowed statement and by
    // allowed function: an allow made stale that way may still have a true reason.
    let mut slower_in_span = vec![0usize; excused.len()];
    let mut slower_in_fn: HashMap<&str, usize> = HashMap::new();
    // What killed the mutants an allow covers, so a stale one says which test made it so.
    let mut killers_in_span: Vec<Vec<String>> = vec![Vec::new(); excused.len()];
    let mut killers_in_fn: HashMap<&str, Vec<String>> = HashMap::new();
    let mut allowed_lines = String::new();
    // Survivors by kind, the likeliest test gaps first: a value that differed and was lost, one that
    // never differed (a placeholder, or an input no test gives), then code no test reaches.
    let mut by_kind: [Vec<String>; 3] = Default::default();
    for (m, v) in list.iter().zip(verdicts) {
        let v = match v.expect("every mutant ran") {
            Ok(v) => v,
            Err(e) => return Report::error(e),
        };
        let (l, c) = src.line_col(m.start);
        let mut result = json!({
            "at": format!("{l}:{c}"), "function": m.function, "from": m.from, "to": m.to,
        });
        let mut status = v.status;
        if status == "survived" {
            let on_it: Vec<usize> = (0..excused.len()).filter(|k| excused[*k].covers(m)).collect();
            on_it.iter().for_each(|k| useful[*k] = true);
            if !on_it.is_empty() {
                status = "allowed";
            } else {
                *survivors_in.entry(m.function.as_str()).or_default() += 1;
                if allowed.iter().any(|(f, _)| *f == m.function) {
                    status = "allowed";
                }
            }
        }
        match status {
            "killed" => {
                killed += 1;
                by_usage += usize::from(v.by_usage);
                if let Some(by) = &v.by {
                    let add = |list: &mut Vec<String>| {
                        if !list.contains(by) {
                            list.push(by.clone());
                        }
                    };
                    for (k, x) in excused.iter().enumerate() {
                        if x.covers(m) {
                            add(&mut killers_in_span[k]);
                        }
                    }
                    if allowed.iter().any(|(f, _)| *f == m.function) {
                        add(killers_in_fn.entry(m.function.as_str()).or_default());
                    }
                }
                if v.by_usage {
                    for (k, x) in excused.iter().enumerate() {
                        if x.covers(m) {
                            slower_in_span[k] += 1;
                        }
                    }
                    *slower_in_fn.entry(m.function.as_str()).or_default() += 1;
                }
            }
            "invalid" => invalid += 1,
            "allowed" => {
                allowed_to_survive += 1;
                let by = match covered_by.get(&m.function) {
                    Some(owner) => format!(
                        " (by the allow on `{owner}`, which covers its run of constants; a blank line after \
                         `{owner}` ends the run)"
                    ),
                    None => String::new(),
                };
                allowed_lines
                    .push_str(&format!("{file}:{l}:{c} allowed: `{}` to `{}` in `{}`{by}\n", m.from, m.to, m.function));
            }
            _ => {
                survived += 1;
                let mut why =
                    if v.reached { "no test or golden noticed" } else { "no test or golden runs this statement" }
                        .to_string();
                if let (Some(var), true) = (&m.starting, v.reached) {
                    why.push_str(&format!(
                        "; it is the starting value of `{var}`: if every input writes `{var}` before reading it, no \
                         test can tell (allow it, saying so); otherwise a test is missing"
                    ));
                }
                // Usage notices a mutant that only makes code slower, but not in a run it has no numbers for.
                if v.unmeasured > 0 && measured {
                    why.push_str(&format!(
                        "; {} run(s) reaching it have no approved usage yet, so one that only makes them slower \
                         is noticed once `anvil usage approve {file}` approves them",
                        v.unmeasured
                    ));
                }
                if let Some(d) = &v.differs {
                    why.push_str(&d.said());
                }
                let kind = match (&v.differs, v.reached) {
                    (_, false) => 2,
                    (Some(Differs::Never { .. }), _) => 1,
                    _ => 0,
                };
                result["kind"] = json!(SURVIVOR_KINDS[kind].0);
                by_kind[kind]
                    .push(format!("{file}:{l}:{c} survived: `{}` to `{}` in `{}`; {why}\n", m.from, m.to, m.function));
            }
        }
        result["status"] = json!(status);
        result["reached"] = json!(v.reached);
        if let Some(b) = v.by {
            result["by"] = json!(b);
            result["by_usage"] = json!(v.by_usage);
        }
        if let (Some(d), "survived") = (&v.differs, status) {
            result["differs"] = d.json();
        }
        results.push(result);
    }
    // A header for each kind only when they are of more than one kind.
    let kinds = by_kind.iter().filter(|k| !k.is_empty()).count();
    for (k, lines) in by_kind.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
        if kinds > 1 {
            text.push_str(&format!("{file}: {} survivor(s) {}:\n", lines.len(), SURVIVOR_KINDS[k].1));
        }
        lines.iter().for_each(|line| text.push_str(line));
    }
    text.push_str(&allowed_lines);
    // How a stale allow's mutants were killed, when usage did some of it.
    let slower = |n: usize| {
        if n == 0 {
            String::new()
        } else {
            format!(
                " ({n} only by usage: they change nothing but the steps taken, so the allow's reason may still \
                 hold; a test's steps keep them killed)"
            )
        }
    };
    // Who killed them: the test (or golden) to look at, to judge whether it or the allow is wrong.
    // Round sixteen's vm read a stale allow that named nothing, and had to find its own new test.
    let by = |list: Option<&Vec<String>>| match list.map(|l| l.as_slice()).unwrap_or(&[]) {
        [] => String::new(),
        [one] => format!(" (by {one})"),
        [one, two] => format!(" (by {one} and {two})"),
        [one, two, rest @ ..] => format!(" (by {one}, {two} and {} more)", rest.len()),
    };
    let check = "or, if its reason still holds, see whether that test checks more than it means to";
    // An allow that excuses nothing is stale, like the lints' (only for functions mutated here).
    // One allow covers a run of constants: it is stale when every mutant of all of them is killed.
    let mut stale = Vec::new();
    let mut groups: Vec<(usize, Vec<&String>)> = Vec::new();
    for (f, offset) in &allowed {
        match groups.iter_mut().find(|(o, _)| o == offset) {
            Some((_, names)) => names.push(f),
            None => groups.push((*offset, vec![f])),
        }
    }
    for (offset, names) in &groups {
        let mutated = names.iter().any(|f| list.iter().any(|m| m.function == **f));
        if mutated && names.iter().all(|f| !survivors_in.contains_key(f.as_str())) {
            let (l, c) = src.line_col(*offset);
            let slow = names.iter().map(|f| slower_in_fn.get(f.as_str()).copied().unwrap_or(0)).sum();
            let how = slower(slow);
            let mut killed_by: Vec<String> = Vec::new();
            for f in names {
                for k in killers_in_fn.get(f.as_str()).into_iter().flatten() {
                    if !killed_by.contains(k) {
                        killed_by.push(k.clone());
                    }
                }
            }
            let who = by(Some(&killed_by));
            let what = match names.as_slice() {
                [one] => format!("`{one}`"),
                [first @ .., last] => format!(
                    "the run of constants {} and `{last}`",
                    first.iter().map(|f| format!("`{f}`")).collect::<Vec<_>>().join(", ")
                ),
                [] => unreachable!("a group has a name"),
            };
            text.push_str(&format!(
                "{file}:{l}:{c} stale: every mutant of {what} is killed{who}{how}, so its `allow mutants` is \
                 stale: remove it, {check}\n"
            ));
            let f = names[0];
            stale.push(json!({ "function": f, "at": format!("{l}:{c}"), "killed_by": killed_by }));
        }
    }
    for (k, (x, _)) in excused.iter().zip(&useful).enumerate().filter(|(_, (_, u))| !**u) {
        let (l, c) = src.line_col(x.start);
        let how = slower(slower_in_span[k]);
        let who = by(Some(&killers_in_span[k]));
        match x.column {
            None => text.push_str(&format!(
                "{file}:{l}:{c} stale: every mutant of this statement is killed{who}{how}, so its `allow mutants` is \
                 stale: remove it, {check}\n"
            )),
            // A column no mutant starts at is a slip, or what was there has moved.
            Some(col) if !list.iter().any(|m| x.covers(m)) => {
                let mut cols: Vec<usize> =
                    list.iter().filter(|m| x.start <= m.start && m.end <= x.end).map(|m| m.column).collect();
                cols.sort_unstable();
                cols.dedup();
                let these = if cols.is_empty() {
                    "none".to_string()
                } else {
                    cols.iter().map(|c| c.to_string()).collect::<Vec<_>>().join(", ")
                };
                text.push_str(&format!(
                    "{file}:{l}:{c} stale: no mutant of this statement starts at column {col} (its mutants start at: \
                     {these}), so its `allow mutants at {col}` excuses nothing: correct the column or remove it\n"
                ));
            }
            Some(col) => text.push_str(&format!(
                "{file}:{l}:{c} stale: every mutant at column {col} of this statement is killed{who}{how}, so its \
                 `allow mutants at {col}` is stale: remove it, {check}\n"
            )),
        }
        stale.push(json!({ "function": "", "at": format!("{l}:{c}"), "killed_by": killers_in_span[k] }));
    }
    for n in &nothing {
        text.push_str(&format!("{file}: `{n}` has nothing to mutate (a sample fn, or no operator, literal or call)\n"));
    }
    if unread > 0 {
        text.push_str(&format!(
            "{file}: {unread} mutant(s) of values no path reads left out (every path writes the variable first)\n"
        ));
    }
    if !helpers.is_empty() {
        let shown: Vec<String> = helpers.iter().map(|h| format!("`{h}`")).collect();
        text.push_str(&format!("{file}: left alone, as only tests use them: {}\n", shown.join(", ")));
    }
    if survived > 0 && !measured {
        text.push_str(&format!(
            "{file}: has no approved usage, so a mutant that only makes it slower survives; `anvil usage approve {file}`\n"
        ));
    }
    let valid = killed + survived + allowed_to_survive;
    let score = if valid == 0 { 100 } else { killed * 100 / valid };
    let usage_note = if by_usage > 0 { format!(" ({by_usage} by usage)") } else { String::new() };
    text.push_str(&format!(
        "{file}: {} mutant(s): {killed} killed{usage_note}, {survived} survived, {allowed_to_survive} allowed to survive, \
         {invalid} did not compile; {score}% killed (run against {})\n",
        list.len(),
        names.join(", ")
    ));
    let passed = survived == 0 && stale.is_empty();
    let json = json!({
        "ok": passed, "file": file, "mutants": results, "killed": killed, "survived": survived,
        "allowed": allowed_to_survive, "invalid": invalid, "score": score, "against": names, "stale_allows": stale,
        "nothing_to_mutate": nothing, "killed_by_usage": by_usage, "test_helpers": helpers, "unread_values": unread,
        "survivor_kinds": SURVIVOR_KINDS.iter().zip(&by_kind).map(|((k, _), l)| (k.to_string(), json!(l.len()))).collect::<serde_json::Map<_, _>>(),
    });
    let exit = if passed { EXIT_OK } else { EXIT_FAILED };
    Report { json, stdout: text, stderr: String::new(), exit, failed: !passed }
}

/// The kinds survivors are listed by, with what each means: the likeliest test gaps first.
const SURVIVOR_KINDS: [(&str, &str); 3] = [
    ("lost", "whose value differed, but no test or golden looked at it: a test that asserts on it would kill them"),
    (
        "never_differed",
        "whose value never differed in any test: give an input that tells them apart, or allow a placeholder",
    ),
    ("unreached", "that no test or golden runs"),
];

/// Two long texts of values cut to the part around where they first differ, `...` marking what is
/// left out (round thirteen read a survivor's struct cut off before its differing field).
/// Seconds as a person reads them: `40 s`, `12 min`, `2.5 h`.
fn duration(secs: f64) -> String {
    if secs < 90.0 {
        format!("{secs:.0} s")
    } else if secs < 5400.0 {
        format!("{:.0} min", secs / 60.0)
    } else {
        format!("{:.1} h", secs / 3600.0)
    }
}

fn around_difference(a: &str, b: &str) -> (String, String) {
    let (ac, bc): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    if ac.len() <= anvil_interp::SHOWN_CHARS && bc.len() <= anvil_interp::SHOWN_CHARS {
        return (a.to_string(), b.to_string());
    }
    let at = ac.iter().zip(&bc).position(|(x, y)| x != y).unwrap_or(ac.len().min(bc.len()));
    let cut = |cs: &[char]| {
        let from = at.saturating_sub(60);
        let to = (at + 100).min(cs.len());
        let mut out = String::new();
        if from > 0 {
            out.push_str("...");
        }
        out.extend(&cs[from.min(to)..to]);
        if to < cs.len() {
            out.push_str("...");
        }
        out
    };
    (cut(&ac), cut(&bc))
}

#[cfg(test)]
mod tests {
    use super::around_difference;

    #[test]
    fn long_values_are_cut_around_where_they_differ() {
        let head = format!("Matcher {{ nfa: Nfa {{ kind: [0, 5], {} }}", "x".repeat(300));
        let (a, b) = around_difference(&format!("{head}, found: 1 }}"), &format!("{head}, found: 0 }}"));
        assert!(a.starts_with("...") && a.ends_with("found: 1 }"), "{a}");
        assert!(b.ends_with("found: 0 }"), "{b}");
        // Short values are left whole.
        assert_eq!(around_difference("P { x: 1 }", "P { x: 2 }"), ("P { x: 1 }".to_string(), "P { x: 2 }".to_string()));
    }
}
