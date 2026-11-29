//! What numbers an integer can be, so that a release build can leave out overflow checks that could
//! never fail.
//!
//! Every `i64` local gets a range holding each value any of its assignments can give it (`of_locals`).
//! `Known::ranges` narrows that at one point of a function, from a comparison just passed or an index
//! just checked. A sum whose operands' ranges cannot take it past an `i64` needs no check. Ranges only
//! ever say less than is true: an expression not understood can be anything.

use anvil_front::ir::*;
use std::collections::{HashMap, HashSet};

/// The lowest and highest a number can be, in a type that holds any sum or product of two `i64`s.
pub(crate) type Range = (i128, i128);

pub(crate) const ANY: Range = (i64::MIN as i128, i64::MAX as i128);

/// No array or text is longer than this: there is not the address space for it.
pub(crate) const LONGEST: i128 = 1 << 57;

pub(crate) fn narrow(a: Range, b: Range) -> Range {
    (a.0.max(b.0), a.1.min(b.1))
}

pub(crate) fn either(a: Range, b: Range) -> Range {
    (a.0.min(b.0), a.1.max(b.1))
}

/// What `a op b` can be before anything checks whether that fits.
pub(crate) fn arith(op: IOp, a: Range, b: Range) -> Range {
    match op {
        IOp::Add => (a.0 + b.0, a.1 + b.1),
        IOp::Sub => (a.0 - b.1, a.1 - b.0),
        IOp::Mul => {
            let corners = [a.0 * b.0, a.0 * b.1, a.1 * b.0, a.1 * b.1];
            (*corners.iter().min().unwrap(), *corners.iter().max().unwrap())
        }
        IOp::Div | IOp::Rem => unreachable!("division has no overflow to leave out but one"),
    }
}

pub(crate) fn fits(r: Range) -> bool {
    r.0 >= ANY.0 && r.1 <= ANY.1
}

/// The smallest number of the form 2^n - 1 that is not below `x`, which is not negative.
fn ones(x: i128) -> i128 {
    let mut m = 0;
    while m < x {
        m = m * 2 + 1;
    }
    m
}

/// What `e` can be, given what `local` says of each local. A checked operation that would not fit stops
/// the program, so any value it does give is an `i64`.
pub(crate) fn eval(e: &Expr, local: &dyn Fn(LocalId) -> Range) -> Range {
    let of = |x: &Expr| eval(x, local);
    match &e.kind {
        ExprKind::Int(v) => (*v as i128, *v as i128),
        ExprKind::Local(l) | ExprKind::Move(l) => local(*l),
        ExprKind::Builtin(Builtin::Len, _) => (0, LONGEST),
        ExprKind::Builtin(Builtin::BitLen | Builtin::LeadingZeros | Builtin::TrailingZeros | Builtin::CountOnes, _) => {
            (0, 64)
        }
        ExprKind::Index { base, .. } if base.ty == Ty::Bytes => (0, 255),
        ExprKind::IArith { op: op @ (IOp::Add | IOp::Sub | IOp::Mul), l, r, .. } => {
            narrow(arith(*op, of(l), of(r)), ANY)
        }
        ExprKind::IArith { op: IOp::Div, l, r, .. } if of(r).0 >= 1 => {
            let a = of(l);
            (a.0.min(0), a.1.max(0))
        }
        ExprKind::IArith { op: IOp::Rem, l, r, .. } if of(r).0 >= 1 => {
            let (a, most) = (of(l), of(r).1 - 1);
            if a.0 < 0 {
                (-most, most)
            } else {
                (0, most.min(a.1))
            }
        }
        // Whatever the divisor (0 stops the program), a quotient is no larger than what is divided,
        // and a remainder no larger either, with its sign: both round toward zero.
        ExprKind::IArith { op: IOp::Div, l, .. } => {
            let a = of(l);
            narrow((a.0.min(-a.1).min(0), a.1.max(-a.0).max(0)), ANY)
        }
        ExprKind::IArith { op: IOp::Rem, l, .. } => {
            let a = of(l);
            (a.0.min(0), a.1.max(0))
        }
        ExprKind::Bits { op, l, r, .. } => {
            let (a, b) = (of(l), of(r));
            match op {
                BitOp::And if a.0 >= 0 && b.0 >= 0 => (0, a.1.min(b.1)),
                BitOp::And if a.0 >= 0 => (0, a.1),
                BitOp::And if b.0 >= 0 => (0, b.1),
                BitOp::Or | BitOp::Xor if a.0 >= 0 && b.0 >= 0 => (0, ones(a.1.max(b.1))),
                BitOp::Shr | BitOp::UShr if a.0 >= 0 => (0, a.1),
                BitOp::UShr if b.0 >= 1 => (0, (1 << (64 - b.0.min(63))) - 1),
                _ => ANY,
            }
        }
        ExprKind::Cond { then, otherwise, .. } => either(of(then), of(otherwise)),
        _ => ANY,
    }
}

enum Def<'e> {
    /// An assignment, with the locals that were surely good indices of some array or text when it
    /// ran: each was 0 or more and below a length, or the program would have stopped first.
    Value(&'e Expr, Vec<LocalId>),
    /// The counter of `for l in start..end`.
    Counter(&'e Expr, &'e Expr),
}

#[derive(Default)]
struct Found<'e> {
    defs: Vec<(LocalId, Def<'e>)>,
    /// Given a value some other way, so it can be anything.
    opaque: HashSet<LocalId>,
}

fn exprs<'e>(e: &'e Expr, found: &mut Found<'e>) {
    if let ExprKind::Try { held, .. } = &e.kind {
        found.opaque.insert(*held);
    }
    for c in children(e) {
        exprs(c, found);
    }
}

/// The locals evaluating `e` surely indexes an array or text with: not those right of `&&` or
/// `||`, or in one branch of an `if`, which it may skip.
fn indexed(e: &Expr, out: &mut HashSet<LocalId>) {
    let index = |i: &Expr, out: &mut HashSet<LocalId>| {
        if let ExprKind::Local(l) | ExprKind::Move(l) = i.kind {
            out.insert(l);
        }
    };
    match &e.kind {
        ExprKind::And(l, _) | ExprKind::Or(l, _) => return indexed(l, out),
        ExprKind::Cond { cond, .. } => return indexed(cond, out),
        ExprKind::Index { index: i, .. } => index(i, out),
        ExprKind::Take { path, .. } => {
            for step in path {
                if let Step::Index { index: i, .. } = step {
                    index(i, out);
                }
            }
        }
        _ => {}
    }
    for c in children(e) {
        indexed(c, out);
    }
}

/// The locals a test `c` surely indexed with when it holds: both sides of a `&&` ran then.
fn indexed_when_true(c: &Expr, out: &mut HashSet<LocalId>) {
    match &c.kind {
        ExprKind::And(l, r) => {
            indexed_when_true(l, out);
            indexed_when_true(r, out);
        }
        _ => indexed(c, out),
    }
}

/// Every local the statements of `b` can give a value to, in what they hold too.
fn given(b: &[Stmt], out: &mut HashSet<LocalId>) {
    fn held(e: &Expr, out: &mut HashSet<LocalId>) {
        if let ExprKind::Try { held: h, .. } = &e.kind {
            out.insert(*h);
        }
        for c in children(e) {
            held(c, out);
        }
    }
    let mut roots = Vec::new();
    self::roots(b, &mut roots);
    for e in roots {
        held(e, out);
    }
    for s in b {
        match s {
            Stmt::Let(l, _) => {
                out.insert(*l);
            }
            Stmt::Assign(l, path, _, _) if path.is_empty() => {
                out.insert(*l);
            }
            Stmt::If(_, t, f) => {
                given(t, out);
                given(f, out);
            }
            Stmt::While(_, body) => given(body, out),
            Stmt::For(l, _, _, body) => {
                out.insert(*l);
                given(body, out);
            }
            Stmt::ForEach { var, held, body, .. } => {
                out.extend([*var, *held]);
                given(body, out);
            }
            Stmt::Match { held, arms, .. } => {
                out.insert(*held);
                for arm in arms {
                    out.extend(arm.bindings.iter().map(|(_, l)| *l));
                    given(&arm.body, out);
                }
            }
            _ => {}
        }
    }
}

/// The assignments of `b`, each with what was surely a good index when it ran: `checked` on the way
/// in, what `b` indexes with on the way out (a local leaves it when it is given a new value).
fn block<'e>(b: &'e [Stmt], found: &mut Found<'e>, checked: &mut HashSet<LocalId>) {
    // What holds inside a statement that may run its parts any number of times, or skip them:
    // what held before it, less what it changes.
    let inside = |s: &Stmt, checked: &HashSet<LocalId>| {
        let mut changed = HashSet::new();
        given(std::slice::from_ref(s), &mut changed);
        checked.difference(&changed).copied().collect::<HashSet<LocalId>>()
    };
    for s in b {
        match s {
            Stmt::Let(l, e) => {
                indexed(e, checked);
                found.defs.push((*l, Def::Value(e, checked.iter().copied().collect())));
                exprs(e, found);
                checked.remove(l);
            }
            Stmt::Assign(l, path, e, _) => {
                for step in path {
                    if let Step::Index { index, .. } = step {
                        indexed(index, checked);
                        if let ExprKind::Local(i) | ExprKind::Move(i) = index.kind {
                            checked.insert(i);
                        }
                    }
                }
                indexed(e, checked);
                if path.is_empty() {
                    found.defs.push((*l, Def::Value(e, checked.iter().copied().collect())));
                    checked.remove(l);
                }
                for step in path {
                    if let Step::Index { index, .. } = step {
                        exprs(index, found);
                    }
                }
                exprs(e, found);
            }
            Stmt::Expr(e) | Stmt::Return(Some(e)) => {
                indexed(e, checked);
                exprs(e, found);
            }
            Stmt::If(c, t, f) => {
                indexed(c, checked);
                exprs(c, found);
                let after = inside(s, checked);
                let mut holds = checked.clone();
                indexed_when_true(c, &mut holds);
                block(t, found, &mut holds);
                block(f, found, &mut checked.clone());
                *checked = after;
            }
            Stmt::While(c, body) => {
                exprs(c, found);
                let mut round = inside(s, checked);
                let after = round.clone();
                indexed_when_true(c, &mut round);
                block(body, found, &mut round);
                *checked = after;
            }
            Stmt::For(l, start, end, body) => {
                found.defs.push((*l, Def::Counter(start, end)));
                indexed(start, checked);
                indexed(end, checked);
                exprs(start, found);
                exprs(end, found);
                let after = inside(s, checked);
                block(body, found, &mut after.clone());
                *checked = after;
            }
            Stmt::ForEach { var, held, iter, body } => {
                found.opaque.extend([*var, *held]);
                indexed(iter, checked);
                exprs(iter, found);
                let after = inside(s, checked);
                block(body, found, &mut after.clone());
                *checked = after;
            }
            Stmt::Match { held, scrutinee, arms } => {
                found.opaque.insert(*held);
                indexed(scrutinee, checked);
                exprs(scrutinee, found);
                let after = inside(s, checked);
                for arm in arms {
                    found.opaque.extend(arm.bindings.iter().map(|(_, l)| *l));
                    block(&arm.body, found, &mut after.clone());
                }
                *checked = after;
            }
            Stmt::Drop(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => {}
        }
    }
}

/// A range for each `i64` local of `f` that holds whatever any assignment to it gives it. Starting from
/// "anything" and applying the assignments only ever narrows, and each step is still true of every
/// run, so stopping after a few is safe: more would only say more. `seeds` are what the caller
/// knows of parameters the body never assigns (a small-argument version's bound): those hold.
pub(crate) fn of_locals(types: &[Ty], f: &Func, seeds: &HashMap<LocalId, Range>) -> HashMap<LocalId, Range> {
    let mut found = Found::default();
    found.opaque.extend(f.params.iter().copied());
    found.opaque.extend(f.result_local);
    block(&f.body, &mut found, &mut HashSet::new());
    let assigned: HashSet<LocalId> = found.defs.iter().map(|(l, _)| *l).collect();
    let seeds: HashMap<LocalId, Range> =
        seeds.iter().filter(|(l, _)| f.params.contains(l) && !assigned.contains(l)).map(|(l, r)| (*l, *r)).collect();
    let tracked = |l: LocalId| types[l] == Ty::I64 && !found.opaque.contains(&l);
    let mut ranges: HashMap<LocalId, Range> = seeds.clone();
    for _ in 0..3 {
        let mut next: HashMap<LocalId, Range> = seeds.clone();
        let look = |l: LocalId| ranges.get(&l).copied().unwrap_or(ANY);
        for (l, def) in &found.defs {
            if !tracked(*l) {
                continue;
            }
            let r = match def {
                Def::Value(e, checked) => {
                    let good = |l: LocalId| {
                        let r = look(l);
                        if checked.contains(&l) {
                            narrow(r, (0, LONGEST))
                        } else {
                            r
                        }
                    };
                    eval(e, &good)
                }
                Def::Counter(start, end) => {
                    let (first, limit) = (eval(start, &look), eval(end, &look));
                    (first.0, first.0.max(limit.1 - 1))
                }
            };
            next.entry(*l).and_modify(|x| *x = either(*x, r)).or_insert(r);
        }
        ranges = next;
    }
    ranges
}

/// Every expression of `b` at the top of a statement, in order.
fn roots<'e>(b: &'e [Stmt], out: &mut Vec<&'e Expr>) {
    for s in b {
        match s {
            Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => out.push(e),
            Stmt::Assign(_, path, e, _) => {
                for step in path {
                    if let Step::Index { index, .. } = step {
                        out.push(index);
                    }
                }
                out.push(e);
            }
            Stmt::If(c, t, f) => {
                out.push(c);
                roots(t, out);
                roots(f, out);
            }
            Stmt::While(c, body) => {
                out.push(c);
                roots(body, out);
            }
            Stmt::For(_, start, end, body) => {
                out.extend([start, end]);
                roots(body, out);
            }
            Stmt::ForEach { iter, body, .. } => {
                out.push(iter);
                roots(body, out);
            }
            Stmt::Match { scrutinee, arms, .. } => {
                out.push(scrutinee);
                for arm in arms {
                    roots(&arm.body, out);
                }
            }
            Stmt::Drop(_) | Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => {}
        }
    }
}

/// How many of the `+`, `-` and `*` of `i64`s in `e` fit by what `local` says, and how many
/// expressions there are.
fn fitting(e: &Expr, local: &dyn Fn(LocalId) -> Range, count: &mut (usize, usize)) {
    count.1 += 1;
    if let ExprKind::IArith { op: op @ (IOp::Add | IOp::Sub | IOp::Mul), l, r, .. } = &e.kind {
        if fits(arith(*op, eval(l, local), eval(r, local))) {
            count.0 += 1;
        }
    }
    for c in children(e) {
        fitting(c, local, count);
    }
}

/// The bounds tried for a small-argument version, widest first.
const SMALL_BOUNDS: [i128; 3] = [1 << 31, 1 << 24, 1 << 16];

/// Functions larger than this many expressions get no small-argument version: the code would
/// double for what is rarely a helper called in a loop.
const SMALL_LARGEST: usize = 400;

/// For a release build: the bound B such that, when every `i64` parameter of `f` is within -B..=B,
/// more of its arithmetic surely fits than otherwise, and by the most (the widest B on a tie), with
/// how many more; none when no bound proves anything more. A version of `f` assuming it then runs those calls
/// with no overflow check where none could fail, as `1 / (i + j) * (i + j + 1)` from a loop
/// over an array's indices.
pub(crate) fn small_bound(types: &[Ty], f: &Func) -> Option<(i128, usize)> {
    let params: Vec<LocalId> = f.params.iter().copied().filter(|p| types[*p] == Ty::I64).collect();
    if params.is_empty() {
        return None;
    }
    let mut exprs = Vec::new();
    roots(&f.body, &mut exprs);
    let count = |seeds: &HashMap<LocalId, Range>| {
        let ranges = of_locals(types, f, seeds);
        let look = |l: LocalId| ranges.get(&l).copied().unwrap_or(ANY);
        let mut n = (0, 0);
        for e in &exprs {
            fitting(e, &look, &mut n);
        }
        n
    };
    let (plain, size) = count(&HashMap::new());
    if size > SMALL_LARGEST {
        return None;
    }
    let mut best: Option<(usize, i128)> = None;
    for bound in SMALL_BOUNDS {
        let seeds = params.iter().map(|p| (*p, (-bound, bound))).collect();
        let gain = count(&seeds).0 - plain;
        if gain > 0 && best.is_none_or(|(g, _)| gain > g) {
            best = Some((gain, bound));
        }
    }
    best.map(|(g, b)| (b, g))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arith(op: IOp, l: Expr, r: Expr) -> Expr {
        let (l, r) = (Box::new(l), Box::new(r));
        Expr { kind: ExprKind::IArith { op, l, r, overflow: String::new(), div_zero: String::new() }, ty: Ty::I64 }
    }

    fn local(l: LocalId) -> Expr {
        Expr { kind: ExprKind::Local(l), ty: Ty::I64 }
    }

    /// Every quotient and remainder of numbers in their ranges lies in what `eval` says, whatever
    /// the divisor's sign: the ranges are the true ones, and none says more than holds.
    #[test]
    fn quotients_and_remainders_lie_in_their_ranges() {
        let spans = [(-9, 9), (0, 9), (-9, -1), (3, 7), (-7, -3), (0, 0)];
        for op in [IOp::Div, IOp::Rem] {
            for a in spans {
                for b in spans {
                    let ranges = [a, b];
                    let got = eval(&arith(op, local(0), local(1)), &|l| ranges[l]);
                    for x in a.0..=a.1 {
                        for y in b.0..=b.1 {
                            if y == 0 {
                                continue;
                            }
                            let (x, y) = (x as i64, y as i64);
                            let v = if op == IOp::Div { x / y } else { x % y } as i128;
                            assert!(got.0 <= v && v <= got.1, "{x} {op:?} {y} = {v} is not in {got:?}");
                        }
                    }
                }
            }
        }
        // The widest: the program stops on the one quotient that does not fit, so it is any i64.
        assert_eq!(eval(&arith(IOp::Div, local(0), local(1)), &|_| ANY), ANY);
        let some = eval(&arith(IOp::Div, local(0), local(1)), &|l| if l == 0 { (0, LONGEST) } else { ANY });
        assert_eq!(some, (-LONGEST, LONGEST));
    }
}
