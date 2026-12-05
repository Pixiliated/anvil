//! Owned values: where a `noalloc` function writes an element, or hands a value to a `var`
//! parameter, the value must be one nothing else holds, or the write or the handing over copies it
//! (SPEC, "Owned parameters"). This proves it, on the IR once moves are marked, or names the
//! places it cannot.
//!
//! A function owns its `var` parameters when it starts: each call made them unique
//! (`Builtin::Owned`). A local is owned after it takes an owned value: an owned local's last read
//! (`Move`), a place reached by fields from one (`Take`), a value made owned, a call of a function
//! that gives back what it owns, or a struct of owned values. It stops being owned when what it
//! holds may be kept elsewhere: read, not for the last time, into a value that outlives the
//! statement (a `let`, an assignment, a `return`, a field or element written, a value stored in a
//! map or array, a captured one), or moved out. A read that only looks (an element, a length, a
//! number worked out from it, an argument of a call whose result holds no array) keeps nothing.
//! Writing an element keeps a local owned; giving a field a value that may be shared does not.
//!
//! Paths meet where branches join and loops come round: owned on every one. Only the first index
//! of a place is proven (`xs[i] = v`, `s.rows[i].n = v`): `xs[i][j] = v` needs the element unique
//! too, which nothing here tracks.

use crate::ir::*;
use std::collections::{BTreeSet, HashMap, HashSet};

type Owned = BTreeSet<LocalId>;

/// The `owned_sites` of `program` its writes and hand-overs cannot be proven to copy nothing at:
/// indices into the list.
pub fn unowned(program: &Program) -> Vec<usize> {
    let entry: HashMap<FuncId, Owned> =
        program.owned_params.iter().map(|(f, ls)| (*f, ls.iter().copied().collect())).collect();
    // Which functions give back what they own: none at first, then until nothing changes, so a
    // function calling itself is not taken to on its own say.
    let mut returns = vec![false; program.funcs.len()];
    let none = HashSet::new();
    loop {
        let mut changed = false;
        for (id, f) in program.funcs.iter().enumerate() {
            if returns[id] || f.external.is_some() || !holds(program, &f.ret) {
                continue;
            }
            let w = Walk::run(program, f, entry.get(&id), &returns, &none);
            if w.returned && w.returns_owned {
                returns[id] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut by_func: HashMap<FuncId, Vec<usize>> = HashMap::new();
    for (i, s) in program.owned_sites.iter().enumerate() {
        by_func.entry(s.func).or_default().push(i);
    }
    let mut out = Vec::new();
    for (f, sites) in by_func {
        let wanted: HashSet<(String, Option<usize>)> = sites.iter().map(|&i| key(&program.owned_sites[i])).collect();
        let w = Walk::run(program, &program.funcs[f], entry.get(&f), &returns, &wanted);
        out.extend(sites.into_iter().filter(|&i| w.failed.contains(&key(&program.owned_sites[i]))));
    }
    out.sort();
    out
}

/// A site's statement or call, and which argument for a hand-over.
fn key(s: &OwnedSite) -> (String, Option<usize>) {
    match &s.what {
        OwnedUse::Write(_) => (s.site.clone(), None),
        OwnedUse::Hand { index, .. } => (s.site.clone(), Some(*index)),
    }
}

/// Whether a value of type `t` holds an array, a map, text, a function or an enum: something a
/// reference reaches, which may be shared.
fn holds(program: &Program, t: &Ty) -> bool {
    match t {
        Ty::I64 | Ty::F64(_) | Ty::Bool | Ty::Void | Ty::Error => false,
        Ty::Struct(id) => program.structs[*id].fields.iter().any(|(_, f)| holds(program, f)),
        _ => true,
    }
}

fn join(a: Option<Owned>, b: Option<Owned>) -> Option<Owned> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(a.intersection(&b).copied().collect()),
    }
}

struct Walk<'p> {
    program: &'p Program,
    returns: &'p [bool],
    wanted: &'p HashSet<(String, Option<usize>)>,
    failed: HashSet<(String, Option<usize>)>,
    /// Whether a `return` with a value was met, and every one gave back an owned value.
    returned: bool,
    returns_owned: bool,
    /// What reaches each enclosing loop's end by `break`, and its next round by `continue`.
    loops: Vec<(Option<Owned>, Option<Owned>)>,
}

impl<'p> Walk<'p> {
    fn run(
        program: &'p Program,
        f: &Func,
        entry: Option<&Owned>,
        returns: &'p [bool],
        wanted: &'p HashSet<(String, Option<usize>)>,
    ) -> Walk<'p> {
        let mut w = Walk {
            program,
            returns,
            wanted,
            failed: HashSet::new(),
            returned: false,
            returns_owned: true,
            loops: Vec::new(),
        };
        w.stmts(&f.body, Some(entry.cloned().unwrap_or_default()));
        w
    }

    fn holds(&self, t: &Ty) -> bool {
        holds(self.program, t)
    }

    fn stmts(&mut self, body: &[Stmt], mut st: Option<Owned>) -> Option<Owned> {
        for s in body {
            let cur = st?;
            st = self.stmt(s, cur);
        }
        st
    }

    fn stmt(&mut self, s: &Stmt, mut st: Owned) -> Option<Owned> {
        match s {
            Stmt::Let(l, e) => {
                let owned = self.owned(e, &st);
                self.reads(e, &mut st, true);
                set(&mut st, *l, owned);
            }
            Stmt::Assign(l, path, e, site) => {
                for step in path {
                    if let Step::Index { index, .. } = step {
                        self.reads(index, &mut st, false);
                    }
                }
                let owned = self.owned(e, &st);
                self.reads(e, &mut st, true);
                let indices = path.iter().filter(|s| matches!(s, Step::Index { .. })).count();
                if path.is_empty() {
                    set(&mut st, *l, owned);
                } else {
                    let k = (site.clone(), None);
                    if self.wanted.contains(&k) && !(indices == 1 && st.contains(l)) {
                        self.failed.insert(k);
                    }
                    // A field given what may be shared is shared; a written element leaves the
                    // array as owned as it was.
                    if indices == 0 && !owned {
                        st.remove(l);
                    }
                }
            }
            Stmt::Expr(e) => self.reads(e, &mut st, false),
            Stmt::If(c, a, b) => {
                self.reads(c, &mut st, false);
                let then = self.stmts(a, Some(st.clone()));
                return join(then, self.stmts(b, Some(st)));
            }
            Stmt::While(c, body) => return self.looping(st, Some(c), &[], body),
            Stmt::For(l, from, to, body) => {
                self.reads(from, &mut st, false);
                self.reads(to, &mut st, false);
                return self.looping(st, None, &[*l], body);
            }
            Stmt::ForEach { var, held, iter, body } => {
                self.reads(iter, &mut st, true);
                st.remove(held);
                return self.looping(st, None, &[*var], body);
            }
            Stmt::Match { held, scrutinee, arms } => {
                self.reads(scrutinee, &mut st, true);
                st.remove(held);
                let mut out = None;
                for a in arms {
                    let mut arm = st.clone();
                    for (_, b) in &a.bindings {
                        arm.remove(b);
                    }
                    let end = self.stmts(&a.body, Some(arm));
                    out = join(out, end);
                }
                return out;
            }
            Stmt::Return(Some(e)) => {
                self.returned = true;
                if !self.owned(e, &st) {
                    self.returns_owned = false;
                }
                self.reads(e, &mut st, true);
                return None;
            }
            Stmt::Return(None) => return None,
            Stmt::Break => {
                let top = self.loops.last_mut().expect("break in a loop");
                top.0 = join(top.0.take(), Some(st));
                return None;
            }
            Stmt::Continue => {
                let top = self.loops.last_mut().expect("continue in a loop");
                top.1 = join(top.1.take(), Some(st));
                return None;
            }
            Stmt::Drop(l) => {
                st.remove(l);
            }
            Stmt::Reached(_) | Stmt::Line(_) => {}
        }
        Some(st)
    }

    /// A loop: what is owned at its head on every round, then what leaves it.
    fn looping(&mut self, entry: Owned, cond: Option<&Expr>, vars: &[LocalId], body: &[Stmt]) -> Option<Owned> {
        let mut head = entry;
        loop {
            let mut st = head.clone();
            if let Some(c) = cond {
                self.reads(c, &mut st, false);
            }
            for v in vars {
                st.remove(v);
            }
            self.loops.push((None, None));
            let end = self.stmts(body, Some(st.clone()));
            let (brk, cont) = self.loops.pop().expect("the loop pushed");
            let next = join(Some(head.clone()), join(end, cont)).expect("the head is reached");
            if next == head {
                return join(Some(st), brk);
            }
            head = next;
        }
    }

    /// Whether `e`'s value is owned: nothing else holds what it reaches.
    fn owned(&self, e: &Expr, st: &Owned) -> bool {
        match &e.kind {
            _ if !self.holds(&e.ty) => true,
            ExprKind::Move(m) => st.contains(m),
            ExprKind::Take { local, path } => st.contains(local) && path.iter().all(|s| matches!(s, Step::Field(_))),
            ExprKind::Builtin(Builtin::Owned { .. }, _) => true,
            ExprKind::Call(g, ..) => self.returns[*g],
            ExprKind::Cond { then, otherwise, .. } => self.owned(then, st) && self.owned(otherwise, st),
            ExprKind::StructLit(_, fields) => fields.iter().all(|x| self.owned(x, st)),
            _ => false,
        }
    }

    /// What reading `e` does to what is owned: a moved local holds nothing, and one read into a
    /// value that is kept (`keep`) may be shared. Hand-overs to `var` parameters are checked here.
    fn reads(&mut self, e: &Expr, st: &mut Owned, keep: bool) {
        let keep = keep && self.holds(&e.ty);
        match &e.kind {
            ExprKind::Move(m) => {
                st.remove(m);
            }
            // A place taken is left empty, the rest of the local as it was: the statement then
            // writes the place back (an assignment says what it holds), or nothing reads it again.
            ExprKind::Take { path, .. } => {
                for step in path {
                    if let Step::Index { index, .. } = step {
                        self.reads(index, st, false);
                    }
                }
            }
            ExprKind::Local(m) => {
                if keep {
                    st.remove(m);
                }
            }
            // An element is a value of its own: reading it keeps nothing of the array.
            ExprKind::Index { base, index, .. } => {
                self.reads(index, st, false);
                self.reads(base, st, false);
            }
            ExprKind::Call(_, args, site) => {
                for (i, a) in args.iter().enumerate() {
                    match &a.kind {
                        ExprKind::Builtin(Builtin::Owned { .. }, inner) => {
                            let k = (site.clone(), Some(i));
                            if self.wanted.contains(&k) && !self.owned(&inner[0], st) {
                                self.failed.insert(k);
                            }
                            // What is not handed over whole is copied for the callee: kept nowhere.
                            self.reads(&inner[0], st, false);
                        }
                        _ => self.reads(a, st, keep),
                    }
                }
            }
            // A value written into a place stays there.
            ExprKind::Push { .. }
            | ExprKind::Pop { .. }
            | ExprKind::Truncate { .. }
            | ExprKind::MapSet { .. }
            | ExprKind::MapRemove { .. } => {
                for c in children(e) {
                    self.reads(c, st, true);
                }
            }
            // `?` may leave the function with the error.
            ExprKind::Try { .. } => {
                self.returned = true;
                self.returns_owned = false;
                for c in children(e) {
                    self.reads(c, st, keep);
                }
            }
            _ => {
                for c in children(e) {
                    self.reads(c, st, keep);
                }
            }
        }
    }
}

fn set(st: &mut Owned, l: LocalId, owned: bool) {
    if owned {
        st.insert(l);
    } else {
        st.remove(&l);
    }
}
