//! Words handed back as they came, and words never read, taken out of the release build's calls.
//!
//! Anvil has no references to change a caller's value in place, so a function that updates a
//! struct takes it and gives it back (`c = c.err(d)`); with a struct flattened into words, a
//! call of a checker of 36 words passes 36 in and gives 36 back, when it changed one and read two.
//! Before the C is written, with every function's code at hand:
//!
//! 1. Each result that is always one of the function's parameters as it came in (through branches,
//!    and through calls of functions known to hand that parameter back) is dropped from the
//!    function, and every caller takes the argument it passed instead.
//! 2. Then each parameter the function no longer reads is dropped, with its argument at every call:
//!    an argument counts as read only where the callee reads that parameter, so a parameter only
//!    passed on to a call of the function itself, or to one that drops it, is not read.
//!
//! Only functions every call of which is a direct call in this code are changed: never main or a
//! test, a function behind a function value (its thunk or its literal's code calls it as declared),
//! or one whose address is taken.

use crate::user_function;
use cranelift_codegen::ir::{Block, BlockArg, Function, InstructionData, Opcode, Signature, Value, ValueList};
use std::collections::{BTreeMap, HashMap, HashSet};

/// What a value is known to be: not yet known (assumed anything until shown otherwise), one of the
/// function's parameters as it came in, or something else.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Known {
    Unknown,
    Param(usize),
    Other,
}

fn meet(a: Known, b: Known) -> Known {
    match (a, b) {
        (Known::Unknown, x) | (x, Known::Unknown) => x,
        (x, y) if x == y => x,
        _ => Known::Other,
    }
}

/// For each function changed here, what each result is: `Param(i)` for one handed back as it came.
type Summaries = HashMap<u32, Vec<Known>>;

/// How many results and parameters were taken out, for the C program's notes.
#[derive(Default)]
pub(crate) struct Taken {
    pub results: usize,
    pub params: usize,
}

/// The blocks each branch of `block` goes to.
fn successors(f: &Function, block: Block) -> Vec<Block> {
    let pool = &f.dfg.value_lists;
    let mut out = Vec::new();
    for inst in f.layout.block_insts(block) {
        match &f.dfg.insts[inst] {
            InstructionData::Jump { destination, .. } => out.push(destination.block(pool)),
            InstructionData::Brif { blocks, .. } => out.extend(blocks.iter().map(|b| b.block(pool))),
            InstructionData::BranchTable { table, .. } => {
                out.extend(f.dfg.jump_tables[*table].all_branches().iter().map(|b| b.block(pool)))
            }
            _ => {}
        }
    }
    out
}

/// The blocks a run of `f` can reach. A block after a `return` is reached from nowhere, and holds
/// every local as zero on its way to a join: its branches say nothing of what the join is given.
fn reachable(f: &Function) -> HashSet<Block> {
    let mut seen = HashSet::new();
    let mut todo: Vec<Block> = f.layout.entry_block().into_iter().collect();
    while let Some(b) = todo.pop() {
        if seen.insert(b) {
            todo.extend(successors(f, b));
        }
    }
    seen
}

/// The values every branch in `f` hands to each block parameter, as (parameter, argument) pairs:
/// the branches of the blocks in `from` only, when given.
fn edges(f: &Function, from: Option<&HashSet<Block>>) -> Vec<(Value, Value)> {
    let mut out = Vec::new();
    let pool = &f.dfg.value_lists;
    let mut add = |call: &cranelift_codegen::ir::BlockCall| {
        let params = f.dfg.block_params(call.block(pool));
        for (p, a) in params.iter().zip(call.args(pool)) {
            if let BlockArg::Value(v) = a {
                out.push((*p, f.dfg.resolve_aliases(v)));
            }
        }
    };
    for block in f.layout.blocks().filter(|b| from.is_none_or(|r| r.contains(b))) {
        for inst in f.layout.block_insts(block) {
            match &f.dfg.insts[inst] {
                InstructionData::Jump { destination, .. } => add(destination),
                InstructionData::Brif { blocks, .. } => {
                    for b in blocks {
                        add(b);
                    }
                }
                InstructionData::BranchTable { table, .. } => {
                    for b in f.dfg.jump_tables[*table].all_branches() {
                        add(b);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// What each result of `f` is, with what its callees are known to hand back (`sums`).
fn summary(f: &Function, sums: &Summaries) -> Vec<Known> {
    let entry = f.layout.entry_block().expect("a function has an entry");
    let mut known: HashMap<Value, Known> = HashMap::new();
    for (i, p) in f.dfg.block_params(entry).iter().enumerate() {
        known.insert(*p, Known::Param(i));
    }
    for block in f.layout.blocks().filter(|b| *b != entry) {
        for p in f.dfg.block_params(block) {
            known.insert(*p, Known::Unknown);
        }
    }
    let reached = reachable(f);
    let edges = edges(f, Some(&reached));
    // A value: a block parameter as worked out so far, a call's result as its callee hands back
    // its argument, anything else itself.
    fn value(f: &Function, sums: &Summaries, known: &HashMap<Value, Known>, v: Value) -> Known {
        let v = f.dfg.resolve_aliases(v);
        if let Some(k) = known.get(&v) {
            return *k;
        }
        let Some(inst) = f.dfg.value_def(v).inst() else { return Known::Other };
        let InstructionData::Call { func_ref, .. } = f.dfg.insts[inst] else { return Known::Other };
        let Some(callee) = user_function(f, &f.dfg.ext_funcs[func_ref].name) else { return Known::Other };
        let Some(sum) = sums.get(&callee) else { return Known::Other };
        let k = f.dfg.inst_results(inst).iter().position(|r| *r == v).expect("a result of its call");
        match sum[k] {
            Known::Param(i) => value(f, sums, known, f.dfg.inst_args(inst)[i]),
            other => other,
        }
    }
    loop {
        let mut changed = false;
        for (p, a) in &edges {
            let now = known[p];
            let next = meet(now, value(f, sums, &known, *a));
            if next != now {
                known.insert(*p, next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut out = vec![Known::Unknown; f.signature.returns.len()];
    for block in f.layout.blocks().filter(|b| reached.contains(b)) {
        for inst in f.layout.block_insts(block) {
            if f.dfg.insts[inst].opcode() == Opcode::Return {
                for (j, a) in f.dfg.inst_args(inst).iter().enumerate() {
                    out[j] = meet(out[j], value(f, sums, &known, *a));
                }
            }
        }
    }
    out
}

/// The functions whose every call is a direct call in `bodies`, less `fixed`.
fn changeable(bodies: &HashMap<u32, Function>, fixed: &HashSet<u32>) -> HashSet<u32> {
    let mut out: HashSet<u32> = bodies.keys().copied().filter(|id| !fixed.contains(id)).collect();
    for f in bodies.values() {
        for block in f.layout.blocks() {
            for inst in f.layout.block_insts(block) {
                if let InstructionData::FuncAddr { func_ref, .. } = f.dfg.insts[inst] {
                    if let Some(id) = user_function(f, &f.dfg.ext_funcs[func_ref].name) {
                        out.remove(&id);
                    }
                }
            }
        }
    }
    out
}

/// Gives every call in `f` of a function in `sigs` that function's signature: `fix` says, from a
/// call's arguments and results, its arguments now and what stands for each old result (the
/// argument that does, or none for the next of its results now).
fn rewrite_calls(
    f: &mut Function,
    sigs: &HashMap<u32, Signature>,
    mut fix: impl FnMut(u32, &[Value], &[Value]) -> (Vec<Value>, Vec<Option<Value>>),
) {
    let mut refs = HashMap::new();
    for (fr, data) in f.dfg.ext_funcs.iter() {
        if let Some(id) = user_function(f, &data.name) {
            if sigs.contains_key(&id) {
                refs.insert(fr, id);
            }
        }
    }
    for (fr, id) in &refs {
        let sr = f.dfg.signatures.push(sigs[id].clone());
        f.dfg.ext_funcs[*fr].signature = sr;
    }
    let calls: Vec<_> = f
        .layout
        .blocks()
        .flat_map(|b| f.layout.block_insts(b).collect::<Vec<_>>())
        .filter(|i| matches!(f.dfg.insts[*i], InstructionData::Call { func_ref, .. } if refs.contains_key(&func_ref)))
        .collect();
    for inst in calls {
        let InstructionData::Call { opcode, func_ref, .. } = f.dfg.insts[inst] else { unreachable!() };
        let id = refs[&func_ref];
        let args: Vec<Value> = f.dfg.inst_args(inst).to_vec();
        let old: Vec<Value> = f.dfg.inst_results(inst).to_vec();
        let (new_args, stand_ins) = fix(id, &args, &old);
        let list = ValueList::from_slice(&new_args, &mut f.dfg.value_lists);
        f.dfg.insts[inst] = InstructionData::Call { opcode, args: list, func_ref };
        f.dfg.detach_inst_results(inst);
        f.dfg.make_inst_results(inst, cranelift_codegen::ir::types::INVALID);
        let new: Vec<Value> = f.dfg.inst_results(inst).to_vec();
        // For each old result, the argument standing for it, or (none) the next new result.
        let mut next = new.into_iter();
        for (o, s) in old.iter().zip(stand_ins) {
            let to = s.unwrap_or_else(|| next.next().expect("a kept result"));
            f.dfg.change_to_alias(*o, to);
        }
    }
}

/// The values `f` reads: operands of every instruction but a branch's block arguments and a call's
/// arguments to a function in `read` (which says, for each, the parameters it reads), and those
/// only where the parameter they set is read. Every block counts, reached or not, so a value any
/// instruction names keeps being made.
fn read_values(f: &Function, read: &HashMap<u32, Vec<bool>>) -> HashSet<Value> {
    let mut live: HashSet<Value> = HashSet::new();
    for block in f.layout.blocks() {
        for inst in f.layout.block_insts(block) {
            let data = &f.dfg.insts[inst];
            if data.opcode().is_branch() {
                // A branch's condition or index is read; its block arguments as their parameters are.
                match data {
                    InstructionData::Brif { arg, .. } | InstructionData::BranchTable { arg, .. } => {
                        live.insert(f.dfg.resolve_aliases(*arg));
                    }
                    _ => {}
                }
                continue;
            }
            let wanted = match data {
                InstructionData::Call { func_ref, .. } => {
                    user_function(f, &f.dfg.ext_funcs[*func_ref].name).and_then(|id| read.get(&id))
                }
                _ => None,
            };
            for (k, a) in f.dfg.inst_args(inst).iter().enumerate() {
                if wanted.is_none_or(|w| w[k]) {
                    live.insert(f.dfg.resolve_aliases(*a));
                }
            }
        }
    }
    let edges = edges(f, None);
    loop {
        let mut changed = false;
        for (p, a) in &edges {
            if live.contains(p) && live.insert(*a) {
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    live
}

/// Takes out of `f` the parameters of its blocks (not the entry's) that `live` does not hold, with
/// the arguments branches hand them.
fn drop_unread_block_params(f: &mut Function, live: &HashSet<Value>) {
    let entry = f.layout.entry_block().unwrap();
    let mut unread: HashMap<cranelift_codegen::ir::Block, Vec<usize>> = HashMap::new();
    for block in f.layout.blocks().filter(|b| *b != entry) {
        let ps: Vec<usize> =
            f.dfg.block_params(block).iter().enumerate().filter(|(_, p)| !live.contains(p)).map(|(i, _)| i).collect();
        if !ps.is_empty() {
            unread.insert(block, ps);
        }
    }
    if unread.is_empty() {
        return;
    }
    let insts: Vec<_> = f.layout.blocks().flat_map(|b| f.layout.block_insts(b).collect::<Vec<_>>()).collect();
    let cut = |call: &mut cranelift_codegen::ir::BlockCall, pool: &mut cranelift_codegen::ir::ValueListPool| {
        if let Some(ps) = unread.get(&call.block(pool)) {
            for &i in ps.iter().rev() {
                call.remove(i, pool);
            }
        }
    };
    // The stencil's graph by its fields, so the instructions, lists and tables borrow apart.
    let dfg = &mut f.stencil.dfg;
    for inst in insts {
        let pool = &mut dfg.value_lists;
        match &mut dfg.insts[inst] {
            InstructionData::Jump { destination, .. } => cut(destination, pool),
            InstructionData::Brif { blocks, .. } => {
                for b in blocks.iter_mut() {
                    cut(b, pool);
                }
            }
            InstructionData::BranchTable { table, .. } => {
                for b in dfg.jump_tables[*table].all_branches_mut() {
                    cut(b, pool);
                }
            }
            _ => {}
        }
    }
    for (block, ps) in &unread {
        let params: Vec<Value> = f.dfg.block_params(*block).to_vec();
        for &i in ps.iter().rev() {
            f.dfg.remove_block_param(params[i]);
        }
    }
}

/// Takes passed-through results, then parameters no longer read, out of the functions in `bodies`
/// that are not `fixed` (see the module's doc).
pub(crate) fn take_out(bodies: &mut HashMap<u32, Function>, fixed: &HashSet<u32>) -> Taken {
    let mut taken = Taken::default();
    let ids = changeable(bodies, fixed);
    // What each changeable function hands back, assumed anything until its code says otherwise:
    // a function calling itself hands a parameter back if every way out does.
    let mut sums: Summaries =
        ids.iter().map(|id| (*id, vec![Known::Unknown; bodies[id].signature.returns.len()])).collect();
    let mut order: Vec<u32> = ids.iter().copied().collect();
    order.sort_unstable();
    loop {
        let mut changed = false;
        for id in &order {
            let s = summary(&bodies[id], &sums);
            if s != sums[id] {
                sums.insert(*id, s);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Results never shown to be anything stay (a function that never returns).
    let through: BTreeMap<u32, BTreeMap<usize, usize>> = sums
        .iter()
        .map(|(id, s)| {
            let m: BTreeMap<usize, usize> = s
                .iter()
                .enumerate()
                .filter_map(|(j, k)| if let Known::Param(i) = k { Some((j, *i)) } else { None })
                .collect();
            (*id, m)
        })
        .filter(|(_, m)| !m.is_empty())
        .collect();
    let mut sigs: HashMap<u32, Signature> = HashMap::new();
    for (id, m) in &through {
        let f = bodies.get_mut(id).unwrap();
        let mut sig = f.signature.clone();
        let mut j = 0;
        sig.returns.retain(|_| {
            j += 1;
            !m.contains_key(&(j - 1))
        });
        f.signature = sig.clone();
        sigs.insert(*id, sig);
        taken.results += m.len();
        let returns: Vec<_> = f
            .layout
            .blocks()
            .flat_map(|b| f.layout.block_insts(b).collect::<Vec<_>>())
            .filter(|i| f.dfg.insts[*i].opcode() == Opcode::Return)
            .collect();
        for inst in returns {
            let kept: Vec<Value> =
                f.dfg.inst_args(inst).iter().enumerate().filter(|(j, _)| !m.contains_key(j)).map(|(_, v)| *v).collect();
            let list = ValueList::from_slice(&kept, &mut f.dfg.value_lists);
            f.dfg.insts[inst] = InstructionData::MultiAry { opcode: Opcode::Return, args: list };
        }
    }
    for f in bodies.values_mut() {
        rewrite_calls(f, &sigs, |id, args, old| {
            let m = &through[&id];
            let stand_ins = (0..old.len()).map(|j| m.get(&j).map(|i| args[*i])).collect();
            (args.to_vec(), stand_ins)
        });
        f.dfg.resolve_all_aliases();
    }
    // The parameters each function reads, assumed none until its code says otherwise: a
    // parameter only handed to the same function's call of itself is not read.
    let mut read: HashMap<u32, Vec<bool>> =
        order.iter().map(|id| (*id, vec![false; bodies[id].signature.params.len()])).collect();
    loop {
        let mut changed = false;
        for id in &order {
            let f = &bodies[id];
            let live = read_values(f, &read);
            let entry = f.layout.entry_block().unwrap();
            let now: Vec<bool> = f.dfg.block_params(entry).iter().map(|p| live.contains(p)).collect();
            if now != read[id] {
                read.insert(*id, now);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    // Blocks' parameters no longer read go first, so nothing hands an entry parameter on; then the
    // entry parameters, and the arguments every call gives them.
    for f in bodies.values_mut() {
        let live = read_values(f, &read);
        drop_unread_block_params(f, &live);
    }
    let dead: HashMap<u32, Vec<usize>> = read
        .iter()
        .map(|(id, r)| (*id, r.iter().enumerate().filter(|(_, x)| !**x).map(|(i, _)| i).collect::<Vec<_>>()))
        .filter(|(_, d)| !d.is_empty())
        .collect();
    let mut sigs: HashMap<u32, Signature> = HashMap::new();
    for (id, unread) in &dead {
        let f = bodies.get_mut(id).unwrap();
        let entry = f.layout.entry_block().unwrap();
        let params: Vec<Value> = f.dfg.block_params(entry).to_vec();
        for &i in unread.iter().rev() {
            f.dfg.remove_block_param(params[i]);
            f.signature.params.remove(i);
        }
        taken.params += unread.len();
        sigs.insert(*id, f.signature.clone());
    }
    for f in bodies.values_mut() {
        rewrite_calls(f, &sigs, |id, args, old| {
            let unread = &dead[&id];
            let kept: Vec<Value> =
                args.iter().enumerate().filter(|(i, _)| !unread.contains(i)).map(|(_, v)| *v).collect();
            (kept, vec![None; old.len()])
        });
        f.dfg.resolve_all_aliases();
    }
    taken
}
