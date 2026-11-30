//! A release build's functions made smaller before the C is written: what can never run, and what
//! nothing reads, taken out.
//!
//! The C compiler would take these out itself, but it decides whether to optimize a function by
//! its size as written: past a limit (MSVC's warning C4883) it gives up, and a function that was
//! quick becomes one whose every call probes a stack frame of hundreds of kilobytes. Most of what
//! makes a large Anvil function large is releasing locals that are null where they are released
//! (moved on, or zero on a path after a `return`), each release a test of the pointer and the
//! code under it. Here:
//!
//! 1. A block parameter every branch gives the same value is that value.
//! 2. A branch on a constant goes where the constant sends it.
//! 3. Blocks no run reaches go.
//! 4. Instructions with no effect whose results nothing reads go.

use cranelift_codegen::ir::{Function, Inst, InstructionData, Opcode, Value};
use cranelift_codegen::isa::TargetIsa;
use cranelift_codegen::Context;
use std::collections::HashMap;

/// `func` with what can never run and what nothing reads taken out.
pub(crate) fn tidy(func: Function, isa: &dyn TargetIsa) -> Result<Function, String> {
    let mut ctx = Context::for_function(func);
    let wrong = |e: cranelift_codegen::CodegenError| match e {
        cranelift_codegen::CodegenError::Verifier(v) => v.to_string(),
        e => e.to_string(),
    };
    // Twice at most: a branch folded can leave a parameter given one value, and so a branch on it.
    for _ in 0..2 {
        // Unreachable blocks first: taking out a parameter edits only the branches a run reaches.
        ctx.flowgraph();
        ctx.eliminate_unreachable_code(isa).map_err(wrong)?;
        ctx.flowgraph();
        ctx.remove_constant_phis(isa).map_err(wrong)?;
        let folded = fold_branches(&mut ctx.func);
        ctx.flowgraph();
        ctx.eliminate_unreachable_code(isa).map_err(wrong)?;
        drop_unread(&mut ctx.func);
        if !folded {
            break;
        }
    }
    cranelift_codegen::verify_function(&ctx.func, isa).map_err(|e| e.to_string())?;
    Ok(ctx.func)
}

/// The constant `v` is, when an `iconst` makes it.
fn constant(f: &Function, v: Value) -> Option<i64> {
    let v = f.dfg.resolve_aliases(v);
    let inst = f.dfg.value_def(v).inst()?;
    match f.dfg.insts[inst] {
        InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } => Some(imm.bits()),
        _ => None,
    }
}

/// Turns each branch on a constant into a jump to where it goes; whether any was.
fn fold_branches(f: &mut Function) -> bool {
    let insts: Vec<Inst> = f.layout.blocks().flat_map(|b| f.layout.block_insts(b).collect::<Vec<_>>()).collect();
    let mut folded = false;
    for inst in insts {
        let to = match f.dfg.insts[inst] {
            InstructionData::Brif { arg, blocks: [then, otherwise], .. } => match constant(f, arg) {
                Some(0) => otherwise,
                Some(_) => then,
                None => continue,
            },
            InstructionData::BranchTable { arg, table, .. } => match constant(f, arg) {
                Some(k) => {
                    let jt = &f.dfg.jump_tables[table];
                    let entries = jt.as_slice();
                    // The index as the table reads it: 32 bits, unsigned.
                    match usize::try_from(k as u32).ok().and_then(|k| entries.get(k)) {
                        Some(call) => *call,
                        None => jt.default_block(),
                    }
                }
                None => continue,
            },
            _ => continue,
        };
        f.dfg.insts[inst] = InstructionData::Jump { opcode: Opcode::Jump, destination: to };
        folded = true;
    }
    folded
}

/// Whether an instruction of `op` does nothing but make its results.
fn pure(op: Opcode) -> bool {
    !(op.is_call()
        || op.is_branch()
        || op.is_terminator()
        || op.can_load()
        || op.can_store()
        || op.can_trap()
        || op.other_side_effects()
        || op.is_return())
}

/// Takes out the instructions with no effect whose results nothing reads, and so on for what only
/// they read.
fn drop_unread(f: &mut Function) {
    let mut uses: HashMap<Value, usize> = HashMap::new();
    let count = |f: &Function, inst: Inst, uses: &mut HashMap<Value, usize>| {
        for a in f.dfg.inst_values(inst) {
            *uses.entry(f.dfg.resolve_aliases(a)).or_insert(0) += 1;
        }
    };
    let insts: Vec<Inst> = f.layout.blocks().flat_map(|b| f.layout.block_insts(b).collect::<Vec<_>>()).collect();
    for &inst in &insts {
        count(f, inst, &mut uses);
    }
    let mut todo: Vec<Inst> = insts.iter().rev().copied().collect();
    while let Some(inst) = todo.pop() {
        if f.layout.inst_block(inst).is_none() || !pure(f.dfg.insts[inst].opcode()) {
            continue;
        }
        let results = f.dfg.inst_results(inst);
        if results.is_empty() || results.iter().any(|r| uses.get(r).copied().unwrap_or(0) > 0) {
            continue;
        }
        let args: Vec<Value> = f.dfg.inst_values(inst).map(|a| f.dfg.resolve_aliases(a)).collect();
        f.layout.remove_inst(inst);
        for a in args {
            let n = uses.get_mut(&a).expect("a value read is counted");
            *n -= 1;
            if *n == 0 {
                if let Some(d) = f.dfg.value_def(a).inst() {
                    todo.push(d);
                }
            }
        }
    }
}
