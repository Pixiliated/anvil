//! When an array needs no check that it has one owner.
//!
//! A write to an array first makes sure nothing else holds it. A local that passed that check, or
//! was given a new array, stays the only owner until something shares it, so later writes need no
//! check: nothing can get at an array without going through its one reference. Skipping the check
//! also leaves no call on the way through a loop, so the loop's values stay in registers.
//!
//! `changes` says which locals a statement might share or give a new value, and which arrays it
//! might shorten; `Gen::stmt` forgets what it knew about them around that statement.
//!
//! The same goes for indices. A local used as an index that has passed a bounds check stays good
//! until the local or the array changes, so a swap checks each index once, and a counter up to an
//! array's length never needs one.

use anvil_front::ir::*;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The local an expression reads through fields alone, if it does.
fn root(e: &Expr) -> Option<LocalId> {
    match &e.kind {
        ExprKind::Local(l) => Some(*l),
        ExprKind::Field(base, _) => root(base),
        _ => None,
    }
}

fn holds_heap(program: &Program, ty: &Ty) -> bool {
    crate::layout(program, ty).iter().any(|s| s.heap)
}

/// A scalar of a local that holds an array or bytes.
pub(crate) type Key = (LocalId, usize);

/// What is known at one point of a function.
#[derive(Clone, Default)]
pub(crate) struct Known {
    /// Arrays with one owner.
    pub unique: HashSet<Key>,
    /// Which locals are good indices of which arrays.
    pub in_bounds: HashSet<(Key, LocalId)>,
    /// Locals that hold an array's length, or less.
    pub lengths: HashMap<LocalId, Key>,
    /// Counters of `for` loops from a number not below 0, which nothing else changes.
    pub counters: HashSet<LocalId>,
    /// What locals are known to be here, beyond what any assignment to them gives (see `range`).
    pub ranges: HashMap<LocalId, crate::range::Range>,
    /// How far short of an array's end locals are: `(a, l) -> c` says `l + c` is below the length
    /// of `a`, so `l + j` is a good index of it for any `j` up to `c` that leaves it 0 or more.
    pub short_of: HashMap<(Key, LocalId), i64>,
    /// Pairs of locals the first of which is below the second.
    pub below: HashSet<(LocalId, LocalId)>,
    /// Pairs of locals whose product was worked out without overflowing, the lesser id first.
    pub products: HashSet<(LocalId, LocalId)>,
}

impl Known {
    pub fn forget(&mut self, changes: &Changes) {
        let gone = |l: &LocalId| changes.touched.contains(l);
        let cut = |l: &LocalId| gone(l) || changes.shrunk.contains(l);
        self.unique.retain(|(l, _)| !gone(l));
        self.in_bounds.retain(|((a, _), i)| !cut(a) && !gone(i));
        self.lengths.retain(|n, (a, _)| !gone(n) && !cut(a));
        self.counters.retain(|i| !gone(i));
        self.ranges.retain(|i, _| !gone(i));
        self.short_of.retain(|((a, _), i), _| !cut(a) && !gone(i));
        self.below.retain(|(a, b)| !gone(a) && !gone(b));
        self.products.retain(|(a, b)| !gone(a) && !gone(b));
    }

    /// Keeps what also holds in `other`: where two paths join.
    pub fn meet(&mut self, other: &Known) {
        self.unique.retain(|k| other.unique.contains(k));
        self.in_bounds.retain(|k| other.in_bounds.contains(k));
        self.lengths.retain(|n, a| other.lengths.get(n) == Some(a));
        self.counters.retain(|i| other.counters.contains(i));
        self.ranges.retain(|i, _| other.ranges.contains_key(i));
        for (i, r) in self.ranges.iter_mut() {
            *r = crate::range::either(*r, other.ranges[i]);
        }
        self.short_of.retain(|k, _| other.short_of.contains_key(k));
        for (k, c) in self.short_of.iter_mut() {
            *c = (*c).min(other.short_of[k]);
        }
        self.below.retain(|k| other.below.contains(k));
        self.products.retain(|k| other.products.contains(k));
    }
}

/// What a statement might do to locals.
#[derive(Default)]
pub(crate) struct Changes {
    /// Shared with something else, or given a new value.
    pub touched: HashSet<LocalId>,
    /// Holding an array that may get shorter.
    pub shrunk: HashSet<LocalId>,
}

impl Changes {
    pub fn merge(&mut self, other: Changes) {
        self.touched.extend(other.touched);
        self.shrunk.extend(other.shrunk);
    }
}

/// Which local's scalar an expression reads through fields alone, if it does.
pub(crate) fn key_of(program: &Program, e: &Expr) -> Option<Key> {
    match &e.kind {
        ExprKind::Local(l) => Some((*l, 0)),
        ExprKind::Field(base, i) => {
            let (l, start) = key_of(program, base)?;
            let Ty::Struct(sid) = base.ty else { return None };
            Some((l, start + crate::field_range(program, sid, *i).0))
        }
        _ => None,
    }
}

/// The number local an index or an operand is, if it is one (`Move` being its last read).
pub(crate) fn local_of(e: &Expr) -> Option<LocalId> {
    match e.kind {
        ExprKind::Local(l) | ExprKind::Move(l) => Some(l),
        _ => None,
    }
}

struct Walk<'a> {
    program: &'a Program,
    out: &'a mut HashSet<LocalId>,
    shrunk: Option<&'a mut HashSet<LocalId>>,
}

impl Walk<'_> {
    fn stmts(&mut self, stmts: &[Stmt]) {
        for s in stmts {
            self.stmt(s);
        }
    }

    fn path(&mut self, path: &[Step]) {
        for step in path {
            if let Step::Index { index, .. } = step {
                self.expr(index);
            }
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(l, e) => {
                self.out.insert(*l);
                self.expr(e);
            }
            Stmt::Assign(l, path, e, _) => {
                // A write through an index changes an element, not the array the local holds.
                if !path.iter().any(|step| matches!(step, Step::Index { .. })) {
                    self.out.insert(*l);
                }
                self.path(path);
                self.expr(e);
            }
            Stmt::Expr(e) => self.expr(e),
            Stmt::If(c, t, e) => {
                self.expr(c);
                self.stmts(t);
                self.stmts(e);
            }
            Stmt::While(c, body) => {
                self.expr(c);
                self.stmts(body);
            }
            Stmt::For(l, start, end, body) => {
                self.out.insert(*l);
                self.expr(start);
                self.expr(end);
                self.stmts(body);
            }
            Stmt::ForEach { var, held, iter, body } => {
                self.out.insert(*var);
                self.out.insert(*held);
                self.expr(iter);
                self.stmts(body);
            }
            Stmt::Match { held, scrutinee, arms } => {
                self.out.insert(*held);
                self.expr(scrutinee);
                for arm in arms {
                    for (_, local) in &arm.bindings {
                        self.out.insert(*local);
                    }
                    self.stmts(&arm.body);
                }
            }
            Stmt::Return(Some(e)) => self.expr(e),
            // Nothing reads a local after it is dropped until it is written, which counts by itself.
            Stmt::Drop(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => {}
        }
    }

    fn expr(&mut self, e: &Expr) {
        match &e.kind {
            ExprKind::Local(_) | ExprKind::Field(..) if root(e).is_some() => {
                // Reading a number from a struct leaves its arrays as they were.
                if holds_heap(self.program, &e.ty) {
                    self.out.insert(root(e).unwrap());
                }
            }
            // Read through a borrowed reference (see `plain`), which it does not keep.
            ExprKind::Index { base, index, plain: true, .. } if root(base).is_some() => self.expr(index),
            ExprKind::Builtin(Builtin::Len, args) if root(&args[0]).is_some() => {}
            ExprKind::Builtin(Builtin::MapHas | Builtin::MapGet, args)
                if root(&args[0]).is_some() && !mutates(&args[1]) =>
            {
                self.expr(&args[1])
            }
            ExprKind::Builtin(Builtin::MapKeys | Builtin::MapValues, args) if root(&args[0]).is_some() => {}
            // The last read: nothing reads the local again until it is written, as after a drop.
            ExprKind::Move(_) => {}
            // Takes an element, after the check a write makes: the array stays where it is.
            ExprKind::Take { path, .. } if path.iter().any(|step| matches!(step, Step::Index { .. })) => {
                for c in children(e) {
                    self.expr(c);
                }
            }
            // Changes the array the local holds in place, after a check of its own.
            ExprKind::Push { .. }
            | ExprKind::Pop { .. }
            | ExprKind::Truncate { .. }
            | ExprKind::MapSet { .. }
            | ExprKind::MapRemove { .. } => {
                if let (
                    ExprKind::Pop { local, path, .. }
                    | ExprKind::Truncate { local, path, .. }
                    | ExprKind::MapRemove { local, path, .. },
                    Some(shrunk),
                ) = (&e.kind, self.shrunk.as_deref_mut())
                {
                    if !path.iter().any(|step| matches!(step, Step::Index { .. })) {
                        shrunk.insert(*local);
                    }
                }
                for c in children(e) {
                    self.expr(c);
                }
            }
            _ => {
                if let Some(l) = named_local(e) {
                    self.out.insert(l);
                }
                for c in children(e) {
                    self.expr(c);
                }
            }
        }
    }
}

/// Whether `s` might leave the loop's round it is part of, other than by a panic.
fn might_leave(s: &Stmt) -> bool {
    fn expr(e: &Expr) -> bool {
        matches!(e.kind, ExprKind::Try { .. }) || children(e).into_iter().any(expr)
    }
    fn path(p: &[Step]) -> bool {
        p.iter().any(|step| matches!(step, Step::Index { index, .. } if expr(index)))
    }
    fn block(b: &[Stmt]) -> bool {
        b.iter().any(might_leave)
    }
    match s {
        Stmt::Return(_) | Stmt::Break | Stmt::Continue => true,
        Stmt::Let(_, e) | Stmt::Expr(e) => expr(e),
        Stmt::Assign(_, p, e, _) => path(p) || expr(e),
        Stmt::If(c, t, e) => expr(c) || block(t) || block(e),
        Stmt::While(c, b) => expr(c) || block(b),
        Stmt::For(_, start, end, b) => expr(start) || expr(end) || block(b),
        Stmt::ForEach { iter, body, .. } => expr(iter) || block(body),
        Stmt::Match { scrutinee, arms, .. } => expr(scrutinee) || arms.iter().any(|a| block(&a.body)),
        Stmt::Drop(_) | Stmt::Reached(_) | Stmt::Line(_) => false,
    }
}

/// The scalar of local `l` that `path` writes into, with the array's type, if it goes through an
/// array that fields alone reach.
fn written_array(program: &Program, types: &[Ty], l: LocalId, path: &[Step]) -> Option<(Key, Ty)> {
    let (mut ty, mut start) = (&types[l], 0);
    for step in path {
        match step {
            Step::Field(i) => {
                let Ty::Struct(sid) = ty else { unreachable!("field of {ty:?}") };
                start += crate::field_range(program, *sid, *i).0;
                ty = &program.structs[*sid].fields[*i].1;
            }
            Step::Index { .. } => break,
        }
    }
    matches!(ty, Ty::Array(_)).then(|| ((l, start), ty.clone()))
}

/// The arrays a round of a loop is sure to write, once it starts. The check for a second owner can
/// come before the loop, where any copy it makes is one the first round would have made anyway.
pub(crate) fn surely_written(program: &Program, types: &[Ty], body: &[Stmt]) -> Vec<(Key, Ty)> {
    let mut out = Vec::new();
    for s in body {
        if might_leave(s) {
            break;
        }
        let place = match s {
            Stmt::Assign(l, path, _, _) if path.iter().any(|step| matches!(step, Step::Index { .. })) => {
                Some((*l, path))
            }
            Stmt::Expr(Expr { kind: ExprKind::Push { local, path, .. }, .. }) => Some((*local, path)),
            _ => None,
        };
        if let Some((key, ty)) = place.and_then(|(l, path)| written_array(program, types, l, path)) {
            if !out.iter().any(|(k, _)| *k == key) {
                out.push((key, ty));
            }
        }
    }
    out
}

/// The arrays a round of a loop writes when a test the loop never changes holds, as round sixteen's
/// machine counted with `if counting { counts[at] = counts[at] + 1; }` at the start of each round:
/// each such test with what it writes. Checked before the loop when its test holds, an array's
/// copy is one the first round would have made, and the loop's writes need no check of their own.
pub(crate) fn written_when<'e>(
    program: &Program,
    types: &[Ty],
    body: &'e [Stmt],
    touched: &HashSet<LocalId>,
) -> Vec<(&'e Expr, Vec<(Key, Ty)>)> {
    let mut out = Vec::new();
    for s in body {
        if let Stmt::If(c, then, _) = s {
            if steady(c, touched) {
                let keys = surely_written(program, types, then);
                if !keys.is_empty() {
                    out.push((c, keys));
                }
            }
        }
        if might_leave(s) {
            break;
        }
    }
    out
}

/// Whether `e` can be worked out before a loop and give what it gives in every round: it reads
/// only locals the loop leaves alone, and can neither panic nor do anything else.
fn steady(e: &Expr, touched: &HashSet<LocalId>) -> bool {
    let ok = match &e.kind {
        ExprKind::Local(l) => !touched.contains(l),
        ExprKind::Field(..) => root(e).is_some_and(|l| !touched.contains(&l)),
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
        ExprKind::And(..) | ExprKind::Or(..) | ExprKind::Not(_) | ExprKind::BitNot(_) => true,
        ExprKind::FNeg(_) | ExprKind::FArith(..) => true,
        ExprKind::Cmp(_, l, _) => matches!(l.ty, Ty::I64 | Ty::F64(_) | Ty::Bool),
        _ => false,
    };
    ok && children(e).into_iter().all(|c| steady(c, touched))
}

/// Whether evaluating `e` again straight away gives the same value and does nothing else.
pub(crate) fn repeats(e: &Expr) -> bool {
    let plain = match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Local(_) | ExprKind::Field(..) => true,
        ExprKind::And(..)
        | ExprKind::Or(..)
        | ExprKind::Not(_)
        | ExprKind::BitNot(_)
        | ExprKind::FNeg(_)
        | ExprKind::FArith(..) => true,
        ExprKind::IArith { .. } | ExprKind::INeg { .. } | ExprKind::Bits { .. } => true,
        ExprKind::Cmp(_, l, _) => matches!(l.ty, Ty::I64 | Ty::F64(_) | Ty::Bool),
        ExprKind::Index { plain, .. } => *plain,
        ExprKind::Builtin(Builtin::Len, _) => true,
        _ => false,
    };
    plain && children(e).into_iter().all(repeats)
}

/// An array access in a loop's body that a test before the loop can clear.
pub(crate) struct Access<'e> {
    pub key: Key,
    /// The element's type; None for bytes, which live in their object.
    pub elem: Option<Ty>,
    pub index: &'e Expr,
    /// The index with each local that a `let` in the loop gives a straight line replaced by that
    /// line: what is tested at the first and last round.
    pub line: Expr,
    pub write: bool,
    /// Where it is (`file:line:col`), for the notes of a release build's code.
    pub site: &'e str,
    /// When the line is straight in a local that steps (see `steppers`) instead of the counter:
    /// that local, its direction (1 or -1), and whether a step of it may come before the access
    /// in the round, which puts it a step further on.
    pub stepper: Option<(LocalId, i64, bool)>,
}

/// `l + 1` or `l - 1`: the direction it steps `l`.
fn step_of(l: LocalId, e: &Expr) -> Option<i64> {
    let ExprKind::IArith { op, l: from, r: by, .. } = &e.kind else { return None };
    if local_of(from) != Some(l) || !matches!(by.kind, ExprKind::Int(1)) {
        return None;
    }
    match op {
        IOp::Add => Some(1),
        IOp::Sub => Some(-1),
        _ => None,
    }
}

/// Whether any of `stmts` reads or writes local `l`, or binds it (see `uses_local`).
pub fn stmts_use(stmts: &[Stmt], l: LocalId) -> bool {
    let path_uses = |path: &[Step]| path.iter().any(|s| matches!(s, Step::Index { index, .. } if uses_local(index, l)));
    stmts.iter().any(|s| match s {
        Stmt::Let(m, e) => *m == l || uses_local(e, l),
        Stmt::Assign(m, path, e, _) => *m == l || path_uses(path) || uses_local(e, l),
        Stmt::Expr(e) => uses_local(e, l),
        Stmt::If(c, t, f) => uses_local(c, l) || stmts_use(t, l) || stmts_use(f, l),
        Stmt::While(c, body) => uses_local(c, l) || stmts_use(body, l),
        Stmt::For(m, from, to, body) => *m == l || uses_local(from, l) || uses_local(to, l) || stmts_use(body, l),
        Stmt::ForEach { var, held, iter, body } => *var == l || *held == l || uses_local(iter, l) || stmts_use(body, l),
        Stmt::Match { held, scrutinee, arms } => {
            *held == l
                || uses_local(scrutinee, l)
                || arms.iter().any(|a| a.bindings.iter().any(|(_, b)| *b == l) || stmts_use(&a.body, l))
        }
        Stmt::Return(e) => e.as_ref().is_some_and(|e| uses_local(e, l)),
        Stmt::Drop(m) => *m == l,
        Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => false,
    })
}

/// The push onto local `l` that is a loop body's only mention of `l`: one statement of the body
/// itself (not inside an `if` or a loop), pushing onto `l` as a whole a value that does not read
/// it. Each round then pushes once and nothing else in it can see `l`'s length or storage.
pub fn sole_push(body: &[Stmt], l: LocalId) -> Option<&Expr> {
    let mut found = None;
    for s in body {
        match s {
            Stmt::Expr(e @ Expr { kind: ExprKind::Push { local, path, value, .. }, .. })
                if *local == l && path.is_empty() && !uses_local(value, l) && found.is_none() =>
            {
                found = Some(e);
            }
            s => {
                if stmts_use(std::slice::from_ref(s), l) {
                    return None;
                }
            }
        }
    }
    found
}

/// Whether a `continue` may end a round early.
fn continues(stmts: &[Stmt]) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Continue => true,
        Stmt::If(_, t, f) => continues(t) || continues(f),
        Stmt::Match { arms, .. } => arms.iter().any(|a| continues(&a.body)),
        _ => false,
    })
}

/// The `i64` locals besides the counter that a loop's body changes only by stepping them one
/// way by one (`if later { j = j + 1; }`), at most once a round whichever way the round goes,
/// with their direction. After r rounds such a local is within r steps of where it started, on
/// its side, so an index straight in it is in bounds at every round if it is at its value
/// before the loop and at that value moved as many steps as there are rounds: a merge's places
/// in its two runs, each taken one at a time.
fn steppers(program: &Program, types: &[Ty], body: &[Stmt], counter: LocalId) -> HashMap<LocalId, i64> {
    fn dirs(stmts: &[Stmt], out: &mut HashMap<LocalId, Option<i64>>) {
        for s in stmts {
            match s {
                Stmt::Assign(l, path, e, _) if path.is_empty() => {
                    let d = step_of(*l, e);
                    let was = *out.entry(*l).or_insert(d);
                    if was != d {
                        out.insert(*l, None);
                    }
                }
                Stmt::If(_, t, f) => {
                    dirs(t, out);
                    dirs(f, out);
                }
                _ => {}
            }
        }
    }
    // The most steps of `l` one round can take.
    fn most(stmts: &[Stmt], l: LocalId) -> usize {
        stmts
            .iter()
            .map(|s| match s {
                Stmt::Assign(t, path, _, _) if *t == l && path.is_empty() => 1,
                Stmt::If(_, t, f) => most(t, l).max(most(f, l)),
                _ => 0,
            })
            .sum()
    }
    // What the body does to locals besides the steps themselves.
    fn others(program: &Program, stmts: &[Stmt], steps: &HashSet<LocalId>, out: &mut HashSet<LocalId>) {
        for s in stmts {
            match s {
                Stmt::Assign(l, path, e, _) if path.is_empty() && steps.contains(l) => {
                    Walk { program, out: &mut *out, shrunk: None }.expr(e);
                }
                Stmt::If(c, t, f) => {
                    Walk { program, out: &mut *out, shrunk: None }.expr(c);
                    others(program, t, steps, out);
                    others(program, f, steps, out);
                }
                _ => out.extend(changes(program, s).touched),
            }
        }
    }
    let mut found = HashMap::new();
    dirs(body, &mut found);
    let steps: HashSet<LocalId> = found.iter().filter(|(_, d)| d.is_some()).map(|(l, _)| *l).collect();
    let mut touched = HashSet::new();
    others(program, body, &steps, &mut touched);
    found
        .into_iter()
        .filter_map(|(l, d)| Some((l, d?)))
        .filter(|(l, _)| *l != counter && types[*l] == Ty::I64 && !touched.contains(l) && most(body, *l) <= 1)
        .collect()
}

/// Locals a loop's body empties, or whose array it grows or shortens, however that shows.
fn not_held(body: &[Stmt]) -> HashSet<LocalId> {
    fn expr(e: &Expr, out: &mut HashSet<LocalId>) {
        match &e.kind {
            ExprKind::Move(l)
            | ExprKind::Take { local: l, .. }
            | ExprKind::Push { local: l, .. }
            | ExprKind::Pop { local: l, .. }
            | ExprKind::Truncate { local: l, .. }
            | ExprKind::MapSet { local: l, .. }
            | ExprKind::MapRemove { local: l, .. } => {
                out.insert(*l);
            }
            _ => {}
        }
        for c in children(e) {
            expr(c, out);
        }
    }
    // Drops on the way out of the round, before a `return` or `break`, leave no later round to
    // see the local gone (a search's `return Some(k)` drops what the function holds).
    fn leaving(rest: &[Stmt]) -> bool {
        rest.iter()
            .all(|s| matches!(s, Stmt::Drop(_) | Stmt::Line(_) | Stmt::Reached(_) | Stmt::Return(_) | Stmt::Break))
            && rest.iter().any(|s| matches!(s, Stmt::Return(_) | Stmt::Break))
    }
    fn block(b: &[Stmt], out: &mut HashSet<LocalId>) {
        for (k, s) in b.iter().enumerate() {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, out),
                Stmt::Assign(_, path, e, _) => {
                    for step in path {
                        if let Step::Index { index, .. } = step {
                            expr(index, out);
                        }
                    }
                    expr(e, out);
                }
                Stmt::If(c, t, f) => {
                    expr(c, out);
                    block(t, out);
                    block(f, out);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    expr(scrutinee, out);
                    for arm in arms {
                        block(&arm.body, out);
                    }
                }
                Stmt::Drop(_) if leaving(&b[k + 1..]) => {}
                Stmt::Drop(l) => {
                    out.insert(*l);
                }
                Stmt::While(..) | Stmt::For(..) | Stmt::ForEach { .. } => {
                    unreachable!("only innermost loops are asked about")
                }
                Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => {}
            }
        }
    }
    let mut out = HashSet::new();
    block(body, &mut out);
    out
}

/// Arrays and bytes a function indexes in a loop whose length and storage it can keep in locals: those
/// in locals that nothing treats as a map. A value is never changed in place while anything else holds
/// it, calls included, so what such a local holds changes its length or storage only where the local
/// is stored to, copied on a write, pushed to or popped from, and each of those reads them again. The value is whether there is a storage pointer to keep,
/// which bytes, living in their object, do not have.
pub(crate) fn held_arrays(program: &Program, types: &[Ty], f: &Func) -> BTreeMap<Key, bool> {
    #[derive(Default)]
    struct Found {
        wanted: BTreeMap<Key, bool>,
        grown: HashSet<LocalId>,
    }
    fn expr(program: &Program, e: &Expr, looping: bool, found: &mut Found) {
        match &e.kind {
            ExprKind::MapSet { local, .. } | ExprKind::MapRemove { local, .. } => {
                found.grown.insert(*local);
            }
            ExprKind::Builtin(Builtin::BytesWordAt { .. }, args) if looping => {
                if let Some(key) = key_of(program, &args[0]) {
                    found.wanted.insert(key, false);
                }
            }
            ExprKind::Index { base, .. } if looping => {
                if let (Some(key), Ty::Array(_) | Ty::Bytes) = (key_of(program, base), &base.ty) {
                    found.wanted.insert(key, base.ty != Ty::Bytes);
                }
            }
            _ => {}
        }
        for c in children(e) {
            expr(program, c, looping, found);
        }
    }
    fn block(program: &Program, types: &[Ty], b: &[Stmt], looping: bool, found: &mut Found) {
        for s in b {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(program, e, looping, found),
                Stmt::Assign(l, path, e, _) => {
                    let (mut ty, mut slot, mut first) = (&types[*l], 0, true);
                    for step in path {
                        match step {
                            Step::Field(i) if first => {
                                let Ty::Struct(sid) = ty else { unreachable!("field of {ty:?}") };
                                slot += crate::field_range(program, *sid, *i).0;
                                ty = &program.structs[*sid].fields[*i].1;
                            }
                            Step::Field(_) => {}
                            Step::Index { index, .. } => {
                                if first && looping && matches!(ty, Ty::Array(_)) {
                                    found.wanted.insert((*l, slot), true);
                                }
                                first = false;
                                expr(program, index, looping, found);
                            }
                        }
                    }
                    expr(program, e, looping, found);
                }
                Stmt::If(c, t, f) => {
                    expr(program, c, looping, found);
                    block(program, types, t, looping, found);
                    block(program, types, f, looping, found);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    expr(program, scrutinee, looping, found);
                    for arm in arms {
                        block(program, types, &arm.body, looping, found);
                    }
                }
                Stmt::While(c, body) => {
                    expr(program, c, true, found);
                    block(program, types, body, true, found);
                }
                Stmt::For(_, start, end, body) => {
                    expr(program, start, looping, found);
                    expr(program, end, looping, found);
                    block(program, types, body, true, found);
                }
                Stmt::ForEach { iter, body, .. } => {
                    expr(program, iter, looping, found);
                    block(program, types, body, true, found);
                }
                Stmt::Return(None)
                | Stmt::Drop(_)
                | Stmt::Break
                | Stmt::Continue
                | Stmt::Reached(_)
                | Stmt::Line(_) => {}
            }
        }
    }
    let mut found = Found::default();
    for c in f.requires.iter().chain(&f.ensures) {
        expr(program, &c.expr, false, &mut found);
    }
    block(program, types, &f.body, false, &mut found);
    found.wanted.retain(|key, _| !found.grown.contains(&key.0));
    found.wanted
}

fn is_innermost(body: &[Stmt]) -> bool {
    body.iter().all(|s| match s {
        Stmt::While(..) | Stmt::For(..) | Stmt::ForEach { .. } => false,
        Stmt::If(_, t, f) => is_innermost(t) && is_innermost(f),
        Stmt::Match { arms, .. } => arms.iter().all(|a| is_innermost(&a.body)),
        _ => true,
    })
}

/// Whether `e` is a straight line in `counter`: its value is a * counter + b for numbers the loop
/// does not change, and so are its parts, so each part lies between its values at the first and
/// the last round. Nothing in it can do anything but compute. `None` when it is not one; otherwise
/// whether it names the counter.
pub(crate) fn straight(e: &Expr, counter: LocalId, fixed: &dyn Fn(LocalId) -> bool) -> Option<bool> {
    match &e.kind {
        ExprKind::Int(_) => Some(false),
        ExprKind::Local(l) if *l == counter => Some(true),
        ExprKind::Local(l) => fixed(*l).then_some(false),
        ExprKind::Field(..) if e.ty == Ty::I64 => root(e).filter(|l| fixed(*l)).map(|_| false),
        ExprKind::Builtin(Builtin::Len, args) => root(&args[0]).filter(|l| fixed(*l)).map(|_| false),
        ExprKind::IArith { op, l, r, .. } => {
            let (a, b) = (straight(l, counter, fixed)?, straight(r, counter, fixed)?);
            match op {
                IOp::Add | IOp::Sub => Some(a || b),
                IOp::Mul if !(a && b) => Some(a || b),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `e` with each local in `lets` replaced by the line it holds.
fn expand(e: &Expr, lets: &HashMap<LocalId, Expr>) -> Expr {
    match &e.kind {
        // A let's last read is a move, which reads it all the same.
        ExprKind::Local(l) | ExprKind::Move(l) => lets.get(l).cloned().unwrap_or_else(|| e.clone()),
        ExprKind::IArith { op, l, r, overflow, div_zero } => Expr {
            kind: ExprKind::IArith {
                op: *op,
                l: Box::new(expand(l, lets)),
                r: Box::new(expand(r, lets)),
                overflow: overflow.clone(),
                div_zero: div_zero.clone(),
            },
            ty: e.ty.clone(),
        },
        _ => e.clone(),
    }
}

/// The locals a loop's body gives a straight line in its counter with a `let`, and gives nothing
/// else: `let up: i64 = 2 * (i - stride);` makes `h[up]` as clear as `h[2 * (i - stride)]`. Each
/// is held as its line, with the lets before it already replaced.
fn straight_lets(body: &[Stmt], counter: LocalId, fixed: &dyn Fn(LocalId) -> bool) -> HashMap<LocalId, Expr> {
    fn walk<'e>(b: &'e [Stmt], lets: &mut Vec<(LocalId, &'e Expr)>, assigned: &mut HashSet<LocalId>) {
        for s in b {
            match s {
                Stmt::Let(l, e) => lets.push((*l, e)),
                Stmt::Assign(l, _, _, _) => {
                    assigned.insert(*l);
                }
                Stmt::If(_, t, f) => {
                    walk(t, lets, assigned);
                    walk(f, lets, assigned);
                }
                Stmt::Match { arms, .. } => arms.iter().for_each(|a| walk(&a.body, lets, assigned)),
                _ => {}
            }
        }
    }
    let (mut found, mut assigned) = (Vec::new(), HashSet::new());
    walk(body, &mut found, &mut assigned);

    let mut out = HashMap::new();
    for (l, e) in &found {
        if e.ty != Ty::I64 || assigned.contains(l) || found.iter().filter(|(k, _)| k == l).count() > 1 {
            continue;
        }
        let line = expand(e, &out);
        if straight(&line, counter, fixed).is_some() {
            out.insert(*l, line);
        }
    }
    out
}

struct Find<'p, 'e, 'f> {
    program: &'p Program,
    types: &'p [Ty],
    counter: LocalId,
    fixed: &'f dyn Fn(LocalId) -> bool,
    lets: HashMap<LocalId, Expr>,
    out: Vec<Access<'e>>,
    steppers: HashMap<LocalId, i64>,
    /// The steppers a step of which may have come before this point in the round.
    stepped: HashSet<LocalId>,
}

impl<'e> Find<'_, 'e, '_> {
    fn add(&mut self, key: Option<Key>, array: &Ty, index: &'e Expr, write: bool, site: &'e str) {
        let elem = match array {
            Ty::Array(t) => Some((**t).clone()),
            Ty::Bytes => None,
            _ => return,
        };
        let Some(key) = key.filter(|k| (self.fixed)(k.0)) else { return };
        let line = expand(index, &self.lets);
        if straight(&line, self.counter, self.fixed).is_some() {
            self.out.push(Access { key, elem, index, line, write, site, stepper: None });
            return;
        }
        // Straight in one stepper, with the counter and every other stepper left out: a line
        // in two that step could be anywhere between.
        let (counter, fixed) = (self.counter, self.fixed);
        let others = |l: LocalId| l != counter && fixed(l);
        let mut steppers: Vec<(LocalId, i64)> = self.steppers.iter().map(|(l, d)| (*l, *d)).collect();
        steppers.sort();
        if let Some((s, dir)) = steppers.into_iter().find(|(s, _)| straight(&line, *s, &others) == Some(true)) {
            let after = self.stepped.contains(&s);
            self.out.push(Access { key, elem, index, line, write, site, stepper: Some((s, dir, after)) });
        }
    }

    fn expr(&mut self, e: &'e Expr) {
        if let ExprKind::Index { base, index, site, .. } = &e.kind {
            self.add(key_of(self.program, base), &base.ty, index, false, site);
        }
        for c in children(e) {
            self.expr(c);
        }
    }

    /// The first index of a place reached through fields alone; indices after it are read.
    fn place(&mut self, l: LocalId, path: &'e [Step]) {
        let (mut ty, mut start) = (self.types[l].clone(), 0);
        let mut first = true;
        for step in path {
            match step {
                Step::Field(i) if first => {
                    let Ty::Struct(sid) = ty else { return };
                    start += crate::field_range(self.program, sid, *i).0;
                    ty = self.program.structs[sid].fields[*i].1.clone();
                }
                Step::Field(_) => {}
                Step::Index { index, site } => {
                    if first {
                        self.add(Some((l, start)), &ty, index, true, site);
                        first = false;
                    }
                    self.expr(index);
                }
            }
        }
    }

    fn block(&mut self, b: &'e [Stmt]) {
        for s in b {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => self.expr(e),
                Stmt::Assign(l, path, e, _) => {
                    self.place(*l, path);
                    self.expr(e);
                    if path.is_empty() && self.steppers.contains_key(l) {
                        self.stepped.insert(*l);
                    }
                }
                Stmt::If(c, t, f) => {
                    self.expr(c);
                    let before = self.stepped.clone();
                    self.block(t);
                    let after_then = std::mem::replace(&mut self.stepped, before);
                    self.block(f);
                    self.stepped.extend(after_then);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    self.expr(scrutinee);
                    let before = self.stepped.clone();
                    let mut after = before.clone();
                    for arm in arms {
                        self.stepped = before.clone();
                        self.block(&arm.body);
                        after.extend(self.stepped.drain());
                    }
                    self.stepped = after;
                }
                _ => {}
            }
        }
    }
}

/// The accesses in the body of a `for` loop with no loop inside whose array stays put and whose
/// index is a straight line in the counter: if the first and last round of each are in bounds,
/// every round's is.
pub(crate) fn clearable<'e>(program: &Program, types: &[Ty], counter: LocalId, body: &'e [Stmt]) -> Vec<Access<'e>> {
    if !is_innermost(body) {
        return Vec::new();
    }
    let mut changed = Changes::default();
    for s in body {
        changed.merge(changes(program, s));
    }
    if changed.touched.contains(&counter) {
        return Vec::new();
    }
    let gone = not_held(body);
    let fixed = |l: LocalId| !changed.touched.contains(&l) && !changed.shrunk.contains(&l) && !gone.contains(&l);
    let lets = straight_lets(body, counter, &fixed);
    let steppers = steppers(program, types, body, counter);
    let mut find =
        Find { program, types, counter, fixed: &fixed, lets, out: Vec::new(), steppers, stepped: HashSet::new() };
    find.block(body);
    find.out
}

/// A call in a loop's body of a function with a small-argument version, each of whose `i64`
/// arguments is a straight line in the counter: if they are all small at the first and last
/// round, they are at every round, and the loop can call the small version itself.
pub(crate) struct SmallCall<'e> {
    pub call: &'e Expr,
    pub fid: FuncId,
    /// The `i64` arguments' lines, as `Access::line`.
    pub lines: Vec<Expr>,
}

/// The calls of `versioned` functions in the body of a `for` loop with no loop inside whose
/// `i64` arguments are straight lines in the counter (see `SmallCall`).
pub(crate) fn small_calls<'e>(
    program: &Program,
    counter: LocalId,
    body: &'e [Stmt],
    versioned: &dyn Fn(FuncId) -> bool,
) -> Vec<SmallCall<'e>> {
    fn expr<'e>(e: &'e Expr, found: &mut Vec<(&'e Expr, FuncId)>, versioned: &dyn Fn(FuncId) -> bool) {
        if let ExprKind::Call(fid, _, _) = &e.kind {
            if versioned(*fid) {
                found.push((e, *fid));
            }
        }
        for c in children(e) {
            expr(c, found, versioned);
        }
    }
    fn block<'e>(b: &'e [Stmt], found: &mut Vec<(&'e Expr, FuncId)>, versioned: &dyn Fn(FuncId) -> bool) {
        for s in b {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, found, versioned),
                Stmt::Assign(_, path, e, _) => {
                    for step in path {
                        if let Step::Index { index, .. } = step {
                            expr(index, found, versioned);
                        }
                    }
                    expr(e, found, versioned);
                }
                Stmt::If(c, t, f) => {
                    expr(c, found, versioned);
                    block(t, found, versioned);
                    block(f, found, versioned);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    expr(scrutinee, found, versioned);
                    for arm in arms {
                        block(&arm.body, found, versioned);
                    }
                }
                _ => {}
            }
        }
    }
    if !is_innermost(body) {
        return Vec::new();
    }
    let mut changed = Changes::default();
    for s in body {
        changed.merge(changes(program, s));
    }
    if changed.touched.contains(&counter) {
        return Vec::new();
    }
    let fixed = |l: LocalId| !changed.touched.contains(&l);
    let lets = straight_lets(body, counter, &fixed);
    let mut found = Vec::new();
    block(body, &mut found, versioned);
    let mut out = Vec::new();
    for (call, fid) in found {
        let ExprKind::Call(_, args, _) = &call.kind else { unreachable!("found as a call") };
        let lines: Vec<Expr> = args.iter().filter(|a| a.ty == Ty::I64).map(|a| expand(a, &lets)).collect();
        if lines.iter().all(|line| plain(line) && straight(line, counter, &fixed).is_some()) {
            out.push(SmallCall { call, fid, lines });
        }
    }
    out
}

/// Whether `e` is numbers and locals under `+ - *` alone: an array's length or a field may change
/// in a loop that does not assign its local (a push grows it), so a value is only tested before
/// the loop when it is made of locals the loop does not touch.
fn plain(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Local(_) => true,
        ExprKind::IArith { l, r, .. } => plain(l) && plain(r),
        _ => false,
    }
}

/// `while counter < limit [&& ...] { ...; counter = counter + step; }` with no loop inside, what
/// the counter's values allow to be tested before it starts.
pub(crate) struct CountedWhile<'e> {
    pub counter: LocalId,
    pub limit: &'e Expr,
    pub step: i64,
    /// `counter + step`: it cannot overflow once the last round is known not to.
    pub advance: &'e Expr,
    pub accesses: Vec<Access<'e>>,
}

/// The leftmost test of a chain of `&&`, and the others.
fn tests(e: &Expr) -> (&Expr, Vec<&Expr>) {
    match &e.kind {
        ExprKind::And(l, r) => {
            let (first, mut rest) = tests(l);
            rest.push(r);
            (first, rest)
        }
        _ => (e, Vec::new()),
    }
}

/// If the loop counts up by a fixed step to a limit it cannot change, as its first test and last
/// statement say. Its counter changes nowhere else, so every round's counter is one of
/// first, first + step, ... below the limit, whatever else the body does.
pub(crate) fn counted_while<'e>(
    program: &Program,
    types: &[Ty],
    cond: &'e Expr,
    body: &'e [Stmt],
) -> Option<CountedWhile<'e>> {
    if !is_innermost(body) {
        return None;
    }
    let (first, rest) = tests(cond);
    let ExprKind::Cmp(CmpOp::Lt, l, limit) = &first.kind else { return None };
    let counter = local_of(l).filter(|_| l.ty == Ty::I64)?;
    let last = body.iter().rposition(|s| !matches!(s, Stmt::Line(_) | Stmt::Reached(_)))?;
    let Stmt::Assign(target, path, advance, _) = &body[last] else { return None };
    if *target != counter || !path.is_empty() {
        return None;
    }
    let ExprKind::IArith { op: IOp::Add, l: from, r: by, .. } = &advance.kind else { return None };
    let ExprKind::Int(step) = by.kind else { return None };
    if local_of(from) != Some(counter) || step <= 0 {
        return None;
    }
    let mut changed = Changes::default();
    for s in body.iter().take(last) {
        changed.merge(changes(program, s));
    }
    for t in &rest {
        let mut c = Changes::default();
        Walk { program, out: &mut c.touched, shrunk: Some(&mut c.shrunk) }.expr(t);
        changed.merge(c);
    }
    if changed.touched.contains(&counter) {
        return None;
    }
    let gone = not_held(body);
    let fixed = |l: LocalId| !changed.touched.contains(&l) && !changed.shrunk.contains(&l) && !gone.contains(&l);
    if straight(limit, counter, &fixed) != Some(false) {
        return None;
    }
    let lets = straight_lets(body, counter, &fixed);
    // A `continue` skips the counter's step, so the rounds are not counted by it.
    let steppers = if continues(body) { HashMap::new() } else { steppers(program, types, body, counter) };
    let mut find =
        Find { program, types, counter, fixed: &fixed, lets, out: Vec::new(), steppers, stepped: HashSet::new() };
    for t in rest {
        find.expr(t);
    }
    find.block(body);
    Some(CountedWhile { counter, limit, step, advance, accesses: find.out })
}

/// Whether a block always ends by leaving it: what follows is not reached through its end.
pub(crate) fn leaves(stmts: &[Stmt]) -> bool {
    let last = stmts.iter().rev().find(|s| !matches!(s, Stmt::Line(_) | Stmt::Reached(_)));
    matches!(last, Some(Stmt::Return(_) | Stmt::Break | Stmt::Continue))
}

/// What `s` might do to locals.
pub(crate) fn changes(program: &Program, s: &Stmt) -> Changes {
    let mut c = Changes::default();
    Walk { program, out: &mut c.touched, shrunk: Some(&mut c.shrunk) }.stmt(s);
    c
}

/// Whether `e` always gives an array or map with one reference, the one it hands over.
/// `fresh` says which functions return such a value.
pub(crate) fn is_fresh(e: &Expr, fresh: &[bool]) -> bool {
    if !matches!(e.ty, Ty::Array(_) | Ty::Map(..)) {
        return false;
    }
    match &e.kind {
        // `[]` is the one static empty array of its type, which a write copies first.
        ExprKind::ArrayLit(es) => !es.is_empty(),
        ExprKind::MapLit { .. } | ExprKind::Slice { .. } => true,
        ExprKind::Call(f, _, _) => fresh[*f],
        ExprKind::Cond { then, otherwise, .. } => is_fresh(then, fresh) && is_fresh(otherwise, fresh),
        ExprKind::Builtin(b, _) => matches!(
            b,
            Builtin::MapKeys
                | Builtin::MapValues
                | Builtin::StrSplit { .. }
                | Builtin::StrChars
                | Builtin::ArrSorted { .. }
                | Builtin::ArrReversed
                | Builtin::BytesToArray
        ),
        _ => false,
    }
}

/// Every `return` value in `stmts`, and every value given to a whole local, as (local, value).
fn gather<'a>(stmts: &'a [Stmt], returns: &mut Vec<&'a Expr>, defs: &mut Vec<(LocalId, &'a Expr)>) {
    for s in stmts {
        match s {
            Stmt::Let(l, e) => defs.push((*l, e)),
            Stmt::Assign(l, path, e, _) if path.is_empty() => defs.push((*l, e)),
            Stmt::Return(Some(e)) => returns.push(e),
            Stmt::If(_, t, e) => {
                gather(t, returns, defs);
                gather(e, returns, defs);
            }
            Stmt::While(_, b) | Stmt::For(_, _, _, b) | Stmt::ForEach { body: b, .. } => gather(b, returns, defs),
            Stmt::Match { arms, .. } => {
                for arm in arms {
                    gather(&arm.body, returns, defs);
                }
            }
            _ => {}
        }
    }
}

/// The locals named in `stmts` other than by a definition or a `return` of the local itself: what
/// those two do is judged by `returns_fresh`.
fn other_uses(program: &Program, stmts: &[Stmt], out: &mut HashSet<LocalId>) {
    for s in stmts {
        match s {
            Stmt::Let(_, e) => Walk { program, out: &mut *out, shrunk: None }.expr(e),
            Stmt::Assign(_, path, e, _) if path.is_empty() => Walk { program, out: &mut *out, shrunk: None }.expr(e),
            Stmt::Return(Some(e)) if matches!(e.kind, ExprKind::Local(_) | ExprKind::Move(_)) => {}
            Stmt::If(c, t, e) => {
                Walk { program, out: &mut *out, shrunk: None }.expr(c);
                other_uses(program, t, out);
                other_uses(program, e, out);
            }
            Stmt::While(c, b) => {
                Walk { program, out: &mut *out, shrunk: None }.expr(c);
                other_uses(program, b, out);
            }
            Stmt::For(l, start, end, b) => {
                out.insert(*l);
                Walk { program, out: &mut *out, shrunk: None }.expr(start);
                Walk { program, out: &mut *out, shrunk: None }.expr(end);
                other_uses(program, b, out);
            }
            Stmt::ForEach { var, held, iter, body } => {
                out.insert(*var);
                out.insert(*held);
                Walk { program, out: &mut *out, shrunk: None }.expr(iter);
                other_uses(program, body, out);
            }
            Stmt::Match { held, scrutinee, arms } => {
                out.insert(*held);
                Walk { program, out: &mut *out, shrunk: None }.expr(scrutinee);
                for arm in arms {
                    for (_, local) in &arm.bindings {
                        out.insert(*local);
                    }
                    other_uses(program, &arm.body, out);
                }
            }
            s => Walk { program, out: &mut *out, shrunk: None }.stmt(s),
        }
    }
}

fn returns_fresh(program: &Program, f: &Func, fresh: &[bool]) -> bool {
    let (mut returns, mut defs) = (Vec::new(), Vec::new());
    gather(&f.body, &mut returns, &mut defs);
    let mut others = None;
    returns.iter().all(|e| {
        let l = match e.kind {
            ExprKind::Local(l) | ExprKind::Move(l) => l,
            _ => return is_fresh(e, fresh),
        };
        // A local that only ever held new arrays and that nothing else shared.
        let others = others.get_or_insert_with(|| {
            let mut out = HashSet::new();
            other_uses(program, &f.body, &mut out);
            out
        });
        !f.params.contains(&l)
            && !others.contains(&l)
            && defs.iter().filter(|(d, _)| *d == l).all(|(_, v)| is_fresh(v, fresh))
    })
}

/// For each function, whether it always returns an array or map with one reference. Starts by
/// assuming so and takes it back until nothing changes, so calls among them can count.
pub(crate) fn fresh_functions(program: &Program) -> Vec<bool> {
    let mut fresh: Vec<bool> = program
        .funcs
        .iter()
        .map(|f| {
            matches!(f.ret, Ty::Array(_) | Ty::Map(..))
                && f.external.is_none()
                && f.ensures.is_empty()
                && f.captures.is_none()
        })
        .collect();
    loop {
        let mut changed = false;
        for (i, f) in program.funcs.iter().enumerate() {
            if fresh[i] && !returns_fresh(program, f, &fresh) {
                fresh[i] = false;
                changed = true;
            }
        }
        if !changed {
            return fresh;
        }
    }
}
