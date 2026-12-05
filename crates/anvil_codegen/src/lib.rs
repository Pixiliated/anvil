//! Native backend: typed IR to an x86_64 object file with Cranelift, then to an executable.
//!
//! Every value is flattened into scalars: i64 -> I64, f64 -> F64, bool -> I8, structs -> their
//! fields in order, enums -> a tag then the fields of every variant (unused ones zero). str,
//! arrays and maps are one pointer to a reference-counted object in the C runtime (runtime/);
//! a map is an array of (key, value) elements, in key order whenever anything walks them.
//!
//! `==` on arrays, structs, enums and maps is structural: structs and enums compare inline (the
//! unused fields of an enum are zero on both sides), arrays and maps call a generated helper.
//!
//! Ownership rules for heap pointers:
//! - `expr` returns owned values: each pointer carries one reference that the caller consumes
//!   (stores it in a local or in memory, passes it to a call, returns it) or releases.
//! - Every local owns its pointers. Locals start null, a store releases the old value, and all
//!   locals are released when the function returns.
//! - Arrays are copied on write: before a change, anvil_arr_unique gives the storage one owner.
//! - The common cases of reference counting and array growth are inline, with the runtime called
//!   on a cold path. An object's length, capacity and storage pointer are in the `header` alias
//!   region, its reference count in `counts` and everything else in `trusted`'s, so writing
//!   elements or counts does not make the optimizer read an array's length and storage again.
//! - Array elements are stored as 8-byte slots, one per scalar, so an element of type T is
//!   `8 * flat_len(T)` bytes, except that a `bool` element is one byte (`elem_bytes`).

mod c;
pub mod ffi;
mod free;
pub mod link;
mod passthrough;
mod range;
mod tidy;
mod unique;

pub use free::{
    build_exe_freestanding, compile_and_link, freestanding, link_embedded, undefined_symbols, Freestanding, Linked,
    Target, HOST_ONLY, REQUIRED_FLAGS, REQUIRED_FLAGS_MSVC,
};

use anvil_front::ir::*;
use cranelift_codegen::inline::{Inline, InlineCommand};
use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::function::FunctionParameters;
use cranelift_codegen::ir::{
    types, AbiParam, AliasRegionData, Block, BlockArg, ExternalName, FuncRef, Function, GlobalValueData, Inst,
    InstBuilder, JumpTableData, MemFlagsData, Opcode, Signature, StackSlotData, StackSlotKind, TrapCode, Type,
    UserExternalName, UserFuncName, Value,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_codegen::Context;
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{default_libcall_names, DataDescription, DataId, FuncId as ClFuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

/// Compiles and links `program` into a native executable at `out`. With `asm`, also returns the
/// disassembly of every function, so generated code can be inspected from a terminal.
pub fn build_exe(program: &Program, out: &Path, work_dir: &Path, asm: bool) -> Result<String, String> {
    let (object, listing) = compile_object(program, asm)?;
    let objects = link::compile_c(&program.c_files, work_dir)?;
    link::link_exe(&object, &objects, out, work_dir, None)?;
    Ok(listing)
}

/// Like `build_exe`, through C and the platform's optimizing C compiler: slower to build, faster
/// to run, the same program (see `c`).
pub fn build_exe_release(program: &Program, out: &Path, work_dir: &Path) -> Result<(), String> {
    let (object, _) = release_object(program, work_dir, false)?;
    let objects = link::compile_c(&program.c_files, work_dir)?;
    link::link_exe(&object, &objects, out, work_dir, None)
}

/// The object file of the program's C, and what the compiler could not prove.
fn release_object(program: &Program, work_dir: &Path, lines: bool) -> Result<(Vec<u8>, Vec<Unproved>), String> {
    let Compiled { code: source, notes, .. } = compile(program, false, Entry::Main, true, lines)?;
    std::fs::create_dir_all(work_dir).map_err(|e| format!("cannot create {}: {e}", work_dir.display()))?;
    let dir = work_dir.join("release");
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::write(dir.join("program.c"), &source).map_err(|e| format!("cannot write the C program: {e}"))?;
    let obj = if cfg!(windows) { "program.obj" } else { "program.o" };
    let (mut cmd, name) = link::c_compiler()?;
    cmd.current_dir(&dir).args(c::RELEASE_FLAGS);
    if cfg!(windows) {
        cmd.args(["/c", "program.c", &format!("/Fo{obj}")]);
    } else {
        cmd.args(["-c", "program.c", "-o", obj]);
    }
    link::run_compiler(&mut cmd, &name, "the release build's C")?;
    let object = std::fs::read(dir.join(obj)).map_err(|e| format!("cannot read the release object: {e}"))?;
    Ok((object, notes))
}

/// The C the release backend writes for `program`.
pub fn c_source(program: &Program) -> Result<String, String> {
    let source = compile(program, false, Entry::Main, true, false)?.code;
    String::from_utf8(source).map_err(|e| e.to_string())
}

/// An array the compiler could not prove has one owner where a loop writes to it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Unproved {
    pub function: String,
    pub at: String,
    pub local: String,
    /// Whether the write is in a branch of the loop, which no write before it can stand for.
    pub branch: bool,
}

/// An executable as `build_exe` makes it, and what looking at its running needs.
pub struct Built {
    /// Its symbols by address, ascending.
    pub symbols: Vec<(u64, String)>,
    pub notes: Vec<Unproved>,
}

/// Like `build_exe`, also returning the executable's symbols and what the compiler could not prove.
/// A program compiled with its lines (`compile_lines`) stores the line of each statement it starts
/// in `anvil_hot_line`, which sampling reads beside the address (`anvil hot`).
pub fn build_exe_with_symbols(program: &Program, out: &Path, work_dir: &Path, release: bool) -> Result<Built, String> {
    let lines = !program.lines.is_empty();
    let (object, mut notes) = if release {
        release_object(program, work_dir, lines)?
    } else {
        let c = compile(program, false, Entry::Main, false, lines)?;
        (c.code, c.notes)
    };
    let objects = link::compile_c(&program.c_files, work_dir)?;
    let map = work_dir.join("program.map");
    link::link_exe(&object, &objects, out, work_dir, Some(&map))?;
    notes.sort();
    notes.dedup_by(|a, b| a.function == b.function && a.local == b.local);
    Ok(Built { symbols: link::symbols(out, &map)?, notes })
}

/// Builds the program's plain tests (property tests run in the interpreter) into one
/// executable: `exe N` runs test N, its index in `program.tests`, and exits 0 when it passes or
/// panics like any program. Returns the indices of the tests it contains.
pub fn build_test_exe(program: &Program, out: &Path, work_dir: &Path) -> Result<Vec<usize>, String> {
    let mut p = program.clone();
    p.main = None;
    let mut entries = Vec::new();
    for (i, t) in program.tests.iter().enumerate().filter(|(_, t)| t.inputs.is_empty()) {
        p.funcs.push(Func {
            name: format!("test{i}"),
            span: Default::default(),
            allows: Vec::new(),
            sample: false,
            module: 0,
            instance: false,
            params: Vec::new(),
            ret: Ty::Void,
            effects: t.effects,
            external: None,
            requires: Vec::new(),
            ensures: Vec::new(),
            steps: None,
            allocs: None,
            result_local: None,
            locals: t.locals.clone(),
            body: t.body.clone(),
            captures: None,
        });
        entries.push((i, p.funcs.len() - 1));
    }
    let object = compile(&p, false, Entry::Tests(&entries), false, false)?.code;
    let objects = link::compile_c(&program.c_files, work_dir)?;
    link::link_exe(&object, &objects, out, work_dir, None)?;
    Ok(entries.iter().map(|(i, _)| *i).collect())
}

/// What the executable's C `main` runs.
enum Entry<'e> {
    /// The program's main, if it has one.
    Main,
    /// Main, and each `export fn` as a C function of its own name (freestanding builds only: a
    /// hosted executable exporting `write`, say, would take the C library's place).
    Freestanding,
    /// (test index, FuncId of its body), chosen by the first argument.
    Tests(&'e [(usize, FuncId)]),
}

const I: Type = types::I64;

/// A `match` on an enum of this many variants or more goes through a jump table (a C `switch` in
/// release builds) rather than comparing the tag with each in turn: round fifteen's stack machine
/// dispatched 23 instruction kinds, and wrote a tree of `if`s by hand to beat the chain.
const JUMP_TABLE_VARIANTS: usize = 4;

/// The alias region of the store of a statement's line, which the release backend makes volatile.
pub(crate) const LINE_REGION: u32 = 3;

/// (name, params, returns) of every runtime function.
const RUNTIME: &[(&str, &[Type], &[Type])] = &[
    ("anvil_retain", &[I], &[]),
    ("anvil_release", &[I], &[]),
    ("anvil_str_concat", &[I, I], &[I]),
    ("anvil_str_alloc", &[I], &[I]),
    ("anvil_str_fill", &[I, I, I], &[I]),
    ("anvil_str_append", &[I, I], &[I]),
    ("anvil_str_append_borrowed", &[I, I], &[I]),
    ("anvil_arr_reserve", &[I, I], &[I]),
    ("anvil_arr_filled", &[I, I, I], &[I]),
    ("anvil_split_find", &[I, I, I], &[I]),
    ("anvil_str_piece", &[I, I, I], &[I]),
    ("anvil_str_split_views", &[I, I, I, I], &[I]),
    ("anvil_str_split_views_range", &[I, I, I, I, I, I], &[I]),
    ("anvil_str_parse_i64_range", &[I, I, I], &[I]),
    ("anvil_copy_bytes", &[I, I, I], &[]),
    ("anvil_str_cmp", &[I, I], &[I]),
    ("anvil_str_from_i64", &[I], &[I]),
    ("anvil_str_from_f64", &[types::F64], &[I]),
    ("anvil_str_from_bool", &[I], &[I]),
    ("anvil_print_line", &[I, I], &[]),
    ("anvil_print_raw", &[I], &[]),
    ("anvil_eprint_raw", &[I], &[]),
    ("anvil_panic_at", &[I, I], &[]),
    ("anvil_panic_sides", &[I, I, I, I], &[]),
    ("anvil_str_find_from", &[I, I, I, I], &[I]),
    ("anvil_str_append_i64", &[I, I], &[I]),
    ("anvil_byte", &[I, I], &[I]),
    ("anvil_bytes_append_byte", &[I, I, I], &[I]),
    ("anvil_panic_word_at", &[I, I, I], &[]),
    ("anvil_read_stdin", &[], &[I]),
    ("anvil_print_i64", &[I, I], &[]),
    ("anvil_print_bool", &[I, I], &[]),
    ("anvil_print_f64", &[types::F64, I, I], &[]),
    ("anvil_exit_now", &[I, I], &[]),
    ("anvil_env", &[I], &[I]),
    ("anvil_list_dir", &[I, I], &[I]),
    ("anvil_clock_ns", &[], &[I]),
    ("anvil_random_below", &[I, I], &[I]),
    ("anvil_random_f64", &[], &[types::F64]),
    ("anvil_random_seed", &[I], &[]),
    ("anvil_args", &[I], &[I]),
    ("anvil_read_line", &[I], &[I]),
    ("anvil_read_file", &[I], &[I]),
    ("anvil_write_file", &[I, I], &[I]),
    ("anvil_file_error", &[], &[I]),
    ("anvil_str_trim", &[I], &[I]),
    ("anvil_str_parse_i64", &[I], &[I]),
    ("anvil_str_parse_f64", &[I], &[types::F64]),
    ("anvil_parse_ok", &[], &[I]),
    ("anvil_fn_new", &[I, I], &[I]),
    ("anvil_read_bytes", &[I], &[I]),
    ("anvil_bytes_of", &[I, I], &[I]),
    ("anvil_word_bytes", &[I, I, I], &[I]),
    ("anvil_bytes_to_str", &[I], &[I]),
    ("anvil_bytes_hex", &[I], &[I]),
    ("anvil_bytes_to_array", &[I, I], &[I]),
    ("anvil_bytes_slice", &[I, I, I, I], &[I]),
    ("anvil_bytes_append_slice", &[I, I, I, I, I], &[I]),
    ("anvil_str_append_slice", &[I, I, I, I, I], &[I]),
    ("anvil_check_shift", &[I, I], &[I]),
    ("anvil_saturating_pow", &[I, I, I], &[I]),
    ("anvil_str_replace", &[I, I, I, I], &[I]),
    ("anvil_str_case", &[I, I], &[I]),
    ("anvil_str_chars", &[I, I], &[I]),
    ("anvil_arr_join", &[I, I], &[I]),
    ("anvil_f64_fixed", &[types::F64, I, I], &[I]),
    ("anvil_arr_reversed", &[I], &[I]),
    ("anvil_arr_concat", &[I, I], &[I]),
    ("anvil_arr_sorted", &[I, I, I], &[I]),
    ("anvil_parallel_map", &[I, I, I, I], &[I]),
    ("anvil_parallel_at", &[I], &[I]),
    ("anvil_panic", &[I], &[]),
    ("anvil_panic_index", &[I, I, I], &[]),
    ("anvil_arr_new", &[I, I], &[I]),
    ("anvil_arr_unique", &[I], &[I]),
    ("anvil_arr_push_slot", &[I], &[I]),
    ("anvil_arr_slice", &[I, I, I, I], &[I]),
    ("anvil_str_slice", &[I, I, I, I], &[I]),
    ("anvil_str_find", &[I, I], &[I]),
    ("anvil_str_starts", &[I, I], &[I]),
    ("anvil_str_ends", &[I, I], &[I]),
    ("anvil_str_split", &[I, I, I, I], &[I]),
    ("anvil_str_eq", &[I, I], &[I]),
    ("anvil_arr_sorted_by", &[I, I], &[I]),
    ("anvil_map_find_i64", &[I, I], &[I]),
    ("anvil_map_find_str", &[I, I], &[I]),
    ("anvil_map_find_key", &[I, I], &[I]),
    ("anvil_map_find_slice", &[I, I, I, I], &[I]),
    ("anvil_text_range", &[I, I, I, I, I], &[]),
    ("anvil_map_new", &[I, I, I], &[I]),
    ("anvil_map_insert_slot", &[I, I, I], &[I]),
    ("anvil_map_remove_slot", &[I, I], &[]),
    ("anvil_map_settle", &[I], &[]),
    ("anvil_test_index", &[], &[I]),
    ("anvil_no_test", &[I], &[]),
    ("anvil_exit", &[I], &[]),
    ("anvil_check_exit", &[I], &[]),
    ("anvil_panic_value", &[I, I, I], &[]),
    // The hardware intrinsics (anvil_hw.h), which the release backend writes inline.
    ("anvil_hw_load8", &[I], &[I]),
    ("anvil_hw_load16", &[I], &[I]),
    ("anvil_hw_load32", &[I], &[I]),
    ("anvil_hw_load64", &[I], &[I]),
    ("anvil_hw_store8", &[I, I], &[]),
    ("anvil_hw_store16", &[I, I], &[]),
    ("anvil_hw_store32", &[I, I], &[]),
    ("anvil_hw_store64", &[I, I], &[]),
    ("anvil_hw_atomic_load", &[I], &[I]),
    ("anvil_hw_atomic_store", &[I, I], &[]),
    ("anvil_hw_cas", &[I, I, I], &[I]),
    ("anvil_hw_fetch_add", &[I, I], &[I]),
    ("anvil_hw_fence", &[], &[]),
    ("anvil_hw_pause", &[], &[]),
    ("anvil_port_in", &[I, I], &[I]),
    ("anvil_port_out", &[I, I, I], &[]),
    ("anvil_raw_region", &[I], &[I]),
];

/// The function the C runtime's `main` runs: the program's main, or a test chosen by argv.
pub(crate) const ENTRY: &str = "anvil_program";

/// Object layout shared with the C runtime (runtime/anvil_platform.h).
const OBJ_RC: i32 = 0;
const OBJ_KIND: i32 = 8;
const OBJ_LEN: i32 = 16;
/// The kind of growable text (the runtime's KIND_TEXT): only it is appended to in place.
const KIND_TEXT: i64 = 3;
const STR_BYTES: i32 = 24;
/// The longest literal text `==` compares inline, word by word, rather than in the runtime.
const TEXT_INLINE_EQ: usize = 32;
const ARR_CAP: i32 = 24;
const ARR_DATA: i32 = 40;
const SLOT: i64 = 8;
/// A function value: rc, kind, the layout of its captures (at 16), its code (at 24), then the
/// captured values. The code takes the object itself first, then the call's arguments.
const FN_CODE: i32 = 24;
const FN_ENV: i64 = 32;
const KIND_FN: i64 = 2;
const KIND_ARR: i64 = 1;

struct Backend {
    /// Which functions always return an array or map with one reference (see `unique`).
    fresh: Vec<bool>,
    notes: Vec<Unproved>,
    module: ObjectModule,
    funcs: Vec<ClFuncId>,
    runtime: HashMap<&'static str, ClFuncId>,
    strings: HashMap<Vec<u8>, DataId>,
    type_infos: HashMap<String, DataId>,
    /// `==` helpers for arrays and maps by type name, and those declared but not yet generated.
    eq_helpers: HashMap<String, ClFuncId>,
    pending_eq: Vec<(ClFuncId, Ty)>,
    /// `<`, `<=`, `>` and `>=` helpers for arrays, by operator and type; those not yet generated.
    ord_helpers: HashMap<String, ClFuncId>,
    pending_ord: Vec<(ClFuncId, CmpOp, Ty)>,
    /// For `sorted` on tuples and arrays: whether one element, at an address, comes before another.
    less_helpers: HashMap<String, ClFuncId>,
    pending_less: Vec<(ClFuncId, Ty)>,
    /// A declared function's value code: a thunk taking (closure, args) that calls it; those
    /// declared but not yet generated. Static function objects by their code.
    thunks: HashMap<FuncId, ClFuncId>,
    pending_thunks: Vec<(FuncId, ClFuncId)>,
    fn_objects: HashMap<ClFuncId, DataId>,
    /// The static empty array of each element type (see `empty_array`).
    empty_arrays: HashMap<String, DataId>,
    /// Static arrays of constants by element type and bytes (see `constant_array`).
    constant_arrays: HashMap<String, DataId>,
    /// parallel_map's workers by (element, result) type, and those declared but not yet generated.
    workers: HashMap<String, ClFuncId>,
    pending_workers: Vec<(ClFuncId, Ty, Ty)>,
    /// For a release build: what is written out as C instead of compiled here.
    c: Option<c::CProgram>,
    /// For each function, which parameters it is handed borrowed (see `borrowed_params`).
    borrowed: Vec<Vec<bool>>,
    /// In a release build, the two versions of each function that has a small-argument one: that
    /// version, the whole function as written, and the bound (see `range::small_bound`). The
    /// function itself only picks one, by whether every `i64` argument is within the bound, so
    /// the C compiler can inline the choice into a caller's loop.
    small: HashMap<usize, (ClFuncId, ClFuncId, i128)>,
    /// In a release build, for each function that sums calls of itself into a loop (see
    /// `Summing`): a copy as written, which the loop calls when its sums could differ.
    summed: HashMap<usize, ClFuncId>,
    /// With the program's lines: `anvil_hot_line`, which each statement sets to its line's index.
    hot_line: Option<DataId>,
    /// For each function, the parameters it calls as function values and never sets (see
    /// `called_params`): a call handing one a function literal can call a copy that knows it.
    called: Vec<Vec<bool>>,
    /// Those copies by function and (parameter, function literal) pairs, and those declared but
    /// not yet generated.
    specials: HashMap<(FuncId, Literals), ClFuncId>,
    pending_specials: Vec<(FuncId, Literals, ClFuncId)>,
}

/// The function literals a copy of a function knows: (parameter index, the literal).
type Literals = Vec<(usize, FuncId)>;

pub fn compile_object(program: &Program, asm: bool) -> Result<(Vec<u8>, String), String> {
    let c = compile(program, asm, Entry::Main, false, false)?;
    Ok((c.code, c.listing))
}

/// What `compile` makes: the object file, or with `release` the C program's text; with `asm`, the
/// listing; what went unproved; and, for C, the imported functions the program calls.
struct Compiled {
    code: Vec<u8>,
    listing: String,
    notes: Vec<Unproved>,
    imports: BTreeSet<String>,
}

/// With `lines`, each statement stores its line for sampling.
fn compile(program: &Program, asm: bool, entry: Entry, release: bool, lines: bool) -> Result<Compiled, String> {
    // A hosted build links no assembly: a call of an extern written in it panics, as in the
    // interpreter; only a freestanding build calls it.
    let hosted = if matches!(entry, Entry::Freestanding) { None } else { program.hosted() };
    let program = hosted.as_ref().unwrap_or(program);
    let mut listing = String::new();
    let mut flags = settings::builder();
    let set = |f: &mut settings::Builder, k: &str, v: &str| f.set(k, v).map_err(|e| format!("cranelift flag {k}: {e}"));
    set(&mut flags, "opt_level", "speed")?;
    set(&mut flags, "enable_multi_ret_implicit_sret", "true")?;
    set(&mut flags, "enable_verifier", "true")?;
    // ELF and Mach-O executables are position independent (PIE); Windows links at a fixed base.
    if !cfg!(windows) {
        set(&mut flags, "is_pic", "true")?;
    }
    let isa = cranelift_codegen::isa::lookup_by_name(link::TARGET)
        .map_err(|e| e.to_string())?
        .finish(settings::Flags::new(flags))
        .map_err(|e| e.to_string())?;
    let builder = ObjectBuilder::new(isa, "anvil_program", default_libcall_names()).map_err(|e| e.to_string())?;
    let mut be = Backend {
        fresh: unique::fresh_functions(program),
        notes: Vec::new(),
        module: ObjectModule::new(builder),
        funcs: Vec::new(),
        runtime: HashMap::new(),
        strings: HashMap::new(),
        type_infos: HashMap::new(),
        eq_helpers: HashMap::new(),
        pending_eq: Vec::new(),
        ord_helpers: HashMap::new(),
        pending_ord: Vec::new(),
        less_helpers: HashMap::new(),
        pending_less: Vec::new(),
        thunks: HashMap::new(),
        pending_thunks: Vec::new(),
        fn_objects: HashMap::new(),
        empty_arrays: HashMap::new(),
        constant_arrays: HashMap::new(),
        workers: HashMap::new(),
        pending_workers: Vec::new(),
        c: release.then(c::CProgram::default),
        borrowed: borrowed_params(program),
        small: HashMap::new(),
        summed: HashMap::new(),
        hot_line: None,
        called: called_params(program),
        specials: HashMap::new(),
        pending_specials: Vec::new(),
    };
    if lines {
        let id = be.module.declare_data("anvil_hot_line", Linkage::Import, true, false).map_err(|e| e.to_string())?;
        be.hot_line = Some(id);
    }
    // What gets code: every function, but in a freestanding build only what main and the exports
    // reach (anvil_front::freestanding_errors judges the same functions), so a helper nothing calls
    // cannot make it need what it lacks, and an embedder links no code that never runs.
    let kept = match entry {
        Entry::Freestanding => {
            anvil_front::ir::reachable(program, program.main.into_iter().chain(program.exported.iter().copied()))
        }
        _ => vec![true; program.funcs.len()],
    };

    for (name, params, rets) in RUNTIME {
        let mut sig = be.module.make_signature();
        sig.params.extend(params.iter().map(|t| AbiParam::new(*t)));
        sig.returns.extend(rets.iter().map(|t| AbiParam::new(*t)));
        let id = be.module.declare_function(name, Linkage::Import, &sig).map_err(|e| e.to_string())?;
        be.runtime.insert(name, id);
    }
    for (i, f) in program.funcs.iter().enumerate() {
        let sig = be.func_signature(program, f);
        let id = match &f.external {
            // C's symbol; i64 and f64 pass as C's int64_t and double in the platform's C convention.
            Some(x) => be
                .module
                .declare_function(&x.symbol, Linkage::Import, &sig)
                .map_err(|e| format!("extern `{}` is declared twice with different signatures: {e}", x.symbol))?,
            None => {
                // Two modules may each have a private `helper`, so the index makes the symbol unique.
                let name = format!("anv{i}_{}", symbol_part(&f.name));
                be.module.declare_function(&name, Linkage::Local, &sig).map_err(|e| e.to_string())?
            }
        };
        be.funcs.push(id);
    }
    if release {
        let hw = anvil_front::ir::touching_hw(program);
        for (i, f) in program.funcs.iter().enumerate() {
            if f.external.is_some() || f.captures.is_some() || !kept[i] {
                continue;
            }
            let types: Vec<Ty> = f.locals.iter().map(|l| l.ty.clone()).collect();
            // A copy doubles the code for the checks it leaves out: worth it while the function is
            // small for each (Fibonacci's 13 words leave out 2), never for a parser's step of
            // structs that leaves out one `i + 1`.
            let bound = range::small_bound(&types, f)
                .filter(|(_, gain)| code_words(program, f) <= SMALL_WORDS_PER_CHECK * gain)
                .map(|(b, _)| b);
            if let Some(bound) = bound {
                let sig = be.func_signature(program, f);
                let name = format!("anv{i}_{}_small", symbol_part(&f.name));
                let small = be.module.declare_function(&name, Linkage::Local, &sig).map_err(|e| e.to_string())?;
                let name = format!("anv{i}_{}_whole", symbol_part(&f.name));
                let whole = be.module.declare_function(&name, Linkage::Local, &sig).map_err(|e| e.to_string())?;
                be.small.insert(i, (small, whole, bound));
                if let Some(c) = &mut be.c {
                    c.inline.insert(be.funcs[i].as_u32());
                    c.never_inline.insert(whole.as_u32());
                }
            }
            if !hw[i] && sums_itself(i, f) {
                let sig = be.func_signature(program, f);
                let name = format!("anv{i}_{}_plain", symbol_part(&f.name));
                let plain = be.module.declare_function(&name, Linkage::Local, &sig).map_err(|e| e.to_string())?;
                be.summed.insert(i, plain);
                if let Some(c) = &mut be.c {
                    c.never_inline.insert(plain.as_u32());
                    c.summed.push(f.name.clone());
                }
            }
        }
    }

    let mut fbc = FunctionBuilderContext::new();
    // Every function's code first, so that calls can be replaced by the code of what they call.
    let mut bodies = HashMap::new();
    for (i, f) in program.funcs.iter().enumerate().filter(|(i, f)| f.external.is_none() && kept[*i]) {
        let mut ctx = Context::new();
        ctx.func.signature = be.func_signature(program, f);
        ctx.func.name = UserFuncName::user(0, be.funcs[i].as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            Gen::new(&mut be, program, b, &f.locals).function(f);
        }
        bodies.insert(be.funcs[i].as_u32(), ctx.func);
    }
    let mut versions: Vec<(usize, ClFuncId, Option<i128>)> =
        be.small.iter().flat_map(|(i, (small, whole, b))| [(*i, *small, Some(*b)), (*i, *whole, None)]).collect();
    versions.sort_by_key(|v| (v.0, v.1.as_u32()));
    for (i, id, bound) in versions {
        let f = &program.funcs[i];
        let mut ctx = Context::new();
        ctx.func.signature = be.func_signature(program, f);
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            let mut g = Gen::new(&mut be, program, b, &f.locals);
            g.assume_small = bound;
            g.version = true;
            g.function(f);
        }
        bodies.insert(id.as_u32(), ctx.func);
    }
    let mut plains: Vec<(usize, ClFuncId)> = be.summed.iter().map(|(i, id)| (*i, *id)).collect();
    plains.sort_by_key(|p| p.0);
    for (i, id) in plains {
        let f = &program.funcs[i];
        let mut ctx = Context::new();
        ctx.func.signature = be.func_signature(program, f);
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            let mut g = Gen::new(&mut be, program, b, &f.locals);
            g.version = true;
            g.plain = true;
            g.function(f);
        }
        bodies.insert(id.as_u32(), ctx.func);
    }
    // A copy can ask for more (`map` handing its literal on to a helper), so until none is left.
    while let Some((i, known, id)) = be.pending_specials.pop() {
        let f = &program.funcs[i];
        let mut ctx = Context::new();
        ctx.func.signature = be.func_signature(program, f);
        ctx.func.name = UserFuncName::user(0, id.as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            let mut g = Gen::new(&mut be, program, b, &f.locals);
            g.version = true;
            g.known_fns = known.iter().map(|(k, lit)| (f.params[*k], *lit)).collect();
            g.function(f);
        }
        bodies.insert(id.as_u32(), ctx.func);
    }
    share_names(&mut bodies);
    if let Some(c) = &mut be.c {
        // What the C writes for each call: only the words a function reads and changes. Every call
        // of a function changed here is in `bodies`; these are called from outside them as declared.
        let mut fixed: HashSet<u32> = be.thunks.keys().map(|f| be.funcs[*f].as_u32()).collect();
        // A static function object's code is called through the object, as declared.
        fixed.extend(be.fn_objects.keys().map(|code| code.as_u32()));
        fixed.extend(program.main.map(|m| be.funcs[m].as_u32()));
        if let Entry::Tests(tests) = entry {
            fixed.extend(tests.iter().map(|(_, f)| be.funcs[*f].as_u32()));
        }
        let taken = passthrough::take_out(&mut bodies, &fixed);
        c.passed_through = taken.results;
        c.unread_params = taken.params;
    }
    let (mut seen, mut order) = (HashSet::new(), Vec::new());
    for (i, _) in program.funcs.iter().enumerate().filter(|(i, f)| f.external.is_none() && kept[*i]) {
        callees_first(be.funcs[i].as_u32(), &bodies, &mut seen, &mut order);
    }
    let mut inlined = HashMap::new();
    let names: HashMap<u32, &str> = program
        .funcs
        .iter()
        .enumerate()
        .filter(|(_, f)| f.external.is_none())
        .map(|(i, f)| (be.funcs[i].as_u32(), f.name.as_str()))
        .chain(
            be.small
                .iter()
                .flat_map(|(i, (a, b, _))| [(a.as_u32(), &program.funcs[*i]), (b.as_u32(), &program.funcs[*i])])
                .map(|(id, f)| (id, f.name.as_str())),
        )
        .chain(be.specials.iter().map(|((i, _), id)| (id.as_u32(), program.funcs[*i].name.as_str())))
        .chain(be.summed.iter().map(|(i, id)| (id.as_u32(), program.funcs[*i].name.as_str())))
        .collect();
    for id in order {
        let mut ctx = Context::new();
        ctx.set_disasm(asm);
        ctx.func = bodies.remove(&id).unwrap();
        // The C compiler inlines for itself, and better; it is given what can run (see tidy.rs).
        if let Some(c) = &mut be.c {
            cranelift_codegen::verify_function(&ctx.func, be.module.isa())
                .map_err(|e| format!("the IR of `{}` is wrong: {e}", names[&id]))?;
            let func = tidy::tidy(ctx.func, be.module.isa())
                .map_err(|e| format!("tidying the IR of `{}` failed: {e}", names[&id]))?;
            c.functions.push((ClFuncId::from_u32(id), func));
            continue;
        }
        ctx.inline(SmallCallees { bodies: &inlined })
            .map_err(|e| format!("codegen of `{}` failed: {e:?}", names[&id]))?;
        if ctx.func.dfg.num_insts() <= INLINE_LARGEST {
            inlined.insert(id, ctx.func.clone());
        }
        let decl = ClFuncId::from_u32(id);
        be.module.define_function(decl, &mut ctx).map_err(|e| format!("codegen of `{}` failed: {e:?}", names[&id]))?;
        if asm {
            let code = ctx.compiled_code().and_then(|c| c.vcode.clone()).unwrap_or_default();
            listing.push_str(&format!("; fn {}\n{code}\n", names[&id]));
        }
    }
    while let Some((id, elem, ret)) = be.pending_workers.pop() {
        let mut ctx = Context::new();
        ctx.func.signature = be.worker_signature();
        ctx.func.name = UserFuncName::user(4, id.as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            Gen::new(&mut be, program, b, &[]).worker_function(&elem, &ret);
        }
        be.define(id, &mut ctx).map_err(|e| {
            format!("codegen of parallel_map for {} -> {} failed: {e:?}", show(program, &elem), show(program, &ret))
        })?;
    }
    while let Some((fid, id)) = be.pending_thunks.pop() {
        let mut ctx = Context::new();
        ctx.func.signature = be.value_signature(program, &program.funcs[fid]);
        ctx.func.name = UserFuncName::user(3, id.as_u32());
        {
            let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
            Gen::new(&mut be, program, b, &[]).thunk_function(fid);
        }
        be.define(id, &mut ctx)
            .map_err(|e| format!("codegen of the value of `{}` failed: {e:?}", program.funcs[fid].name))?;
    }
    // Helpers can ask for more (an array of arrays, an order that tests equality), so generate
    // until none is pending.
    loop {
        if let Some((id, ty)) = be.pending_eq.pop() {
            let mut ctx = Context::new();
            ctx.func.signature = be.eq_signature();
            ctx.func.name = UserFuncName::user(2, id.as_u32());
            {
                let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
                Gen::new(&mut be, program, b, &[]).eq_function(&ty);
            }
            be.define(id, &mut ctx).map_err(|e| format!("codegen of == for {} failed: {e:?}", show(program, &ty)))?;
        } else if let Some((id, op, ty)) = be.pending_ord.pop() {
            let mut ctx = Context::new();
            ctx.func.signature = be.eq_signature();
            ctx.func.name = UserFuncName::user(2, id.as_u32());
            {
                let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
                Gen::new(&mut be, program, b, &[]).ord_function(op, &ty);
            }
            be.define(id, &mut ctx)
                .map_err(|e| format!("codegen of {op:?} for {} failed: {e:?}", show(program, &ty)))?;
        } else if let Some((id, ty)) = be.pending_less.pop() {
            let mut ctx = Context::new();
            ctx.func.signature = be.eq_signature();
            ctx.func.name = UserFuncName::user(2, id.as_u32());
            {
                let b = FunctionBuilder::new(&mut ctx.func, &mut fbc);
                Gen::new(&mut be, program, b, &[]).less_function(&ty);
            }
            be.define(id, &mut ctx)
                .map_err(|e| format!("codegen of sorted for {} failed: {e:?}", show(program, &ty)))?;
        } else {
            break;
        }
    }
    match entry {
        Entry::Main | Entry::Freestanding => {
            if let Some(main) = program.main {
                be.c_main(program, main, &mut fbc)?;
            }
            if matches!(entry, Entry::Freestanding) {
                for &fid in &program.exported {
                    be.c_export(program, fid, &mut fbc)?;
                }
            }
        }
        Entry::Tests(tests) => be.c_test_main(tests, &mut fbc)?,
    }
    let notes = std::mem::take(&mut be.notes);
    if let Some(c) = be.c.take() {
        let imports = c::called_imports(be.module.declarations(), &c);
        let code = c::emit(be.module.declarations(), &c)?.into_bytes();
        return Ok(Compiled { code, listing, notes, imports });
    }
    let product = be.module.finish();
    Ok(Compiled { code: product.emit().map_err(|e| e.to_string())?, listing, notes, imports: BTreeSet::new() })
}

/// A call is replaced by the callee's code when that code has at most this many instructions.
const INLINE_LARGEST: usize = 150;
/// A function this large takes no more code from what it calls.
const INLINE_CALLER_LARGEST: usize = 30_000;

/// Gives every function the same table of external names. Cranelift's inliner copies a callee's
/// references to data symbols as they are, so they must mean the same thing in the caller.
fn share_names(bodies: &mut HashMap<u32, Function>) {
    let all: BTreeSet<(u32, u32)> =
        bodies.values().flat_map(|f| f.params.user_named_funcs().values().map(|n| (n.namespace, n.index))).collect();
    let table: Vec<UserExternalName> =
        all.into_iter().map(|(namespace, index)| UserExternalName { namespace, index }).collect();
    for f in bodies.values_mut() {
        let old = f.params.user_named_funcs().clone();
        f.params = FunctionParameters::new();
        for name in &table {
            f.params.ensure_user_func_name(name.clone());
        }
        let renamed = |params: &mut FunctionParameters, name: &mut ExternalName| {
            if let ExternalName::User(r) = name {
                *r = params.ensure_user_func_name(old[*r].clone());
            }
        };
        for data in f.stencil.dfg.ext_funcs.values_mut() {
            renamed(&mut f.params, &mut data.name);
        }
        for gv in f.stencil.global_values.values_mut() {
            if let GlobalValueData::Symbol { name, .. } = gv {
                renamed(&mut f.params, name);
            }
        }
    }
}

/// The order to compile functions in so each comes after what it calls (cycles aside): what it
/// takes in has then already taken in its own callees.
fn callees_first(id: u32, bodies: &HashMap<u32, Function>, seen: &mut HashSet<u32>, order: &mut Vec<u32>) {
    if !seen.insert(id) {
        return;
    }
    let f = &bodies[&id];
    for (_, data) in f.dfg.ext_funcs.iter() {
        if let Some(callee) = user_function(f, &data.name) {
            if bodies.contains_key(&callee) {
                callees_first(callee, bodies, seen, order);
            }
        }
    }
    order.push(id);
}

/// The module's id of a function a call names.
fn user_function(f: &Function, name: &ExternalName) -> Option<u32> {
    let ExternalName::User(user) = name else { return None };
    let user = &f.params.user_named_funcs()[*user];
    (user.namespace == 0).then_some(user.index)
}

/// Inlines calls to functions in `bodies`, which holds the small ones already compiled.
struct SmallCallees<'a> {
    bodies: &'a HashMap<u32, Function>,
}

impl Inline for SmallCallees<'_> {
    fn inline(&mut self, caller: &Function, _: Inst, _: Opcode, callee: FuncRef, _: &[Value]) -> InlineCommand<'_> {
        let name = &caller.dfg.ext_funcs[callee].name;
        match user_function(caller, name).and_then(|id| self.bodies.get(&id)) {
            Some(body) if caller.dfg.num_insts() < INLINE_CALLER_LARGEST => {
                InlineCommand::Inline { callee: Cow::Borrowed(body), visit_callee: false }
            }
            _ => InlineCommand::KeepCall,
        }
    }
}

/// A map key written as a slice, found without being made (`Gen::slice_key`): the text, which
/// the key holds a reference to when `owned`, the checked range, and the slice's site.
struct SliceKey {
    text: Value,
    owned: bool,
    from: Value,
    to: Value,
    is_str: bool,
    site: Value,
}

/// One flattened scalar; `heap` marks a pointer to a reference-counted object.
#[derive(Clone, Copy, Debug)]
struct Scalar {
    ty: Type,
    heap: bool,
}

fn flat(program: &Program, ty: &Ty, out: &mut Vec<Scalar>) {
    match ty {
        Ty::Void => {}
        Ty::I64 => out.push(Scalar { ty: I, heap: false }),
        Ty::F64(_) => out.push(Scalar { ty: types::F64, heap: false }),
        Ty::Bool => out.push(Scalar { ty: types::I8, heap: false }),
        Ty::Str | Ty::Bytes | Ty::Array(_) | Ty::Map(..) | Ty::Fn(_) => out.push(Scalar { ty: I, heap: true }),
        Ty::Struct(id) => {
            for (_, t) in &program.structs[*id].fields {
                flat(program, t, out);
            }
        }
        Ty::Enum(id) => {
            out.push(Scalar { ty: I, heap: false });
            for t in enum_slots(program, *id).0 {
                flat(program, &t, out);
            }
        }
        Ty::Param(_) | Ty::Error => unreachable!("{ty:?} reached the backend"),
    }
}

/// The one-scalar types a value of `ty` flattens to, in order: an enum's tag is an i64.
fn leaves(program: &Program, ty: &Ty, out: &mut Vec<Ty>) {
    match ty {
        Ty::Void => {}
        Ty::Struct(id) => {
            for (_, t) in &program.structs[*id].fields {
                leaves(program, t, out);
            }
        }
        Ty::Enum(id) => {
            out.push(Ty::I64);
            out.extend(enum_slots(program, *id).0);
        }
        t => out.push(t.clone()),
    }
}

/// The slots an enum's variants keep their fields in, after the tag, and where each variant's
/// fields start among them. Each variant's fields are laid out one after another from the first
/// place where every slot they cover holds the same type, so variants share slots: an enum of
/// instructions that each carry one i64 is a tag and one slot, not a slot per variant. A slot
/// holds one type whichever variant is in it, so what releases, retains and compares a value by
/// its layout reads every slot as the type it is (only the tag says which fields mean anything;
/// the others' slots are zero or the variant's own values).
fn enum_slots(program: &Program, eid: EnumId) -> (Vec<Ty>, Vec<usize>) {
    let mut slots: Vec<Ty> = Vec::new();
    let mut starts = Vec::new();
    for v in &program.enums[eid].variants {
        let mut own = Vec::new();
        for (_, t) in &v.fields {
            leaves(program, t, &mut own);
        }
        let fits = |at: usize| own.iter().enumerate().all(|(i, t)| slots.get(at + i).is_none_or(|s| s == t));
        let at = (0..).find(|at| fits(*at)).expect("past the end every place fits");
        for (i, t) in own.iter().enumerate() {
            if at + i == slots.len() {
                slots.push(t.clone());
            }
        }
        starts.push(at);
    }
    (slots, starts)
}

fn layout(program: &Program, ty: &Ty) -> Vec<Scalar> {
    let mut v = Vec::new();
    flat(program, ty, &mut v);
    v
}

fn flat_len(program: &Program, ty: &Ty) -> usize {
    layout(program, ty).len()
}

/// The bytes one element of type `ty` takes in an array: a `bool` one byte, as it is loaded and
/// stored, so `[bool]` is as dense as bytes; anything else 8 per scalar slot. (A map's pairs and a
/// struct's fields keep 8-byte slots.)
fn elem_bytes(program: &Program, ty: &Ty) -> i64 {
    if *ty == Ty::Bool {
        1
    } else {
        flat_len(program, ty) as i64 * SLOT
    }
}

/// Scalar range of field `idx` inside a flattened struct.
fn field_range(program: &Program, sid: StructId, idx: usize) -> (usize, usize) {
    let fields = &program.structs[sid].fields;
    let start: usize = fields[..idx].iter().map(|(_, t)| flat_len(program, t)).sum();
    (start, flat_len(program, &fields[idx].1))
}

/// Scalar range of `field` of `variant` inside a flattened enum (scalar 0 is the tag).
fn variant_field_range(program: &Program, eid: EnumId, variant: usize, field: usize) -> (usize, usize) {
    let start = enum_slots(program, eid).1[variant];
    let fields = &program.enums[eid].variants[variant].fields;
    let within: usize = fields[..field].iter().map(|(_, t)| flat_len(program, t)).sum();
    (1 + start + within, flat_len(program, &fields[field].1))
}

/// `x % d == 0` (either way round, or `!=`) with `d` a constant other than 0, 1, -1 and the
/// least i64: the `x` and `|d|` of a test that `x` is a multiple of `d`, which can never panic.
fn divides<'e>(l: &'e Expr, r: &'e Expr) -> Option<(&'e Expr, u64)> {
    let zero = |e: &Expr| matches!(e.kind, ExprKind::Int(0));
    let rem = if zero(r) {
        l
    } else if zero(l) {
        r
    } else {
        return None;
    };
    let ExprKind::IArith { op: IOp::Rem, l: x, r: d, .. } = &rem.kind else { return None };
    // `-7` is a negated literal, which cannot overflow: a multiple of -7 is one of 7.
    let d = match &d.kind {
        ExprKind::Int(d) => *d,
        ExprKind::INeg { e, .. } => match e.kind {
            ExprKind::Int(d) if d > 0 => d,
            _ => return None,
        },
        _ => return None,
    };
    (d != i64::MIN && d.unsigned_abs() >= 2).then(|| (&**x, d.unsigned_abs()))
}

/// The inverse of odd `d` modulo 2^64: each step doubles the bits that are right, from the
/// three `d` itself gets right (`d * d` is 1 modulo 8).
fn odd_inverse(d: u64) -> u64 {
    let mut inv = d;
    for _ in 0..5 {
        inv = inv.wrapping_mul(2u64.wrapping_sub(d.wrapping_mul(inv)));
    }
    debug_assert_eq!(d.wrapping_mul(inv), 1);
    inv
}

/// `l` itself, or `base + l` or `l + base` with `base` the same in every round (see `settled`).
fn lane_index(e: &Expr, l: LocalId) -> bool {
    let is_l = |x: &Expr| matches!(x.kind, ExprKind::Local(y) if y == l);
    match &e.kind {
        ExprKind::Local(x) => *x == l,
        ExprKind::IArith { op: IOp::Add, l: a, r: b, .. } => (is_l(a) && settled(b, l)) || (is_l(b) && settled(a, l)),
        _ => false,
    }
}

/// Whether two expressions of the kinds `settled` and `lane_index` take are written alike, so
/// give the same value in a round: what they would say on a panic does not count.
fn same_value(a: &Expr, b: &Expr) -> bool {
    match (&a.kind, &b.kind) {
        (ExprKind::Int(x), ExprKind::Int(y)) => x == y,
        (ExprKind::Float(x), ExprKind::Float(y)) => x.to_bits() == y.to_bits(),
        (ExprKind::Local(x), ExprKind::Local(y)) => x == y,
        (ExprKind::IArith { op: p, l: a1, r: a2, .. }, ExprKind::IArith { op: q, l: b1, r: b2, .. }) => {
            p == q && same_value(a1, b1) && same_value(a2, b2)
        }
        (ExprKind::FArith(p, a1, a2), ExprKind::FArith(q, b1, b2)) => {
            p == q && same_value(a1, b1) && same_value(a2, b2)
        }
        (ExprKind::FNeg(x), ExprKind::FNeg(y)) => same_value(x, y),
        (ExprKind::Field(x, i), ExprKind::Field(y, j)) => i == j && same_value(x, y),
        _ => false,
    }
}

/// Whether local `n`, given a split, is only indexed in `stmts` (the rest of its block) with each
/// piece only parsed by `parse_i64` or measured by `len`, and only measured whole by `len`: then it
/// can hold where the pieces lie instead of the pieces (`Gen::split_views`). Anything else that
/// names it (a loop over it, a call, a capture, a write, a move) keeps the pieces.
fn views_only(n: LocalId, stmts: &[Stmt]) -> bool {
    fn element(e: &Expr, n: LocalId) -> Option<&Expr> {
        match &e.kind {
            ExprKind::Index { base, index, .. } => {
                matches!(base.kind, ExprKind::Local(l) | ExprKind::Move(l) if l == n).then_some(&**index)
            }
            ExprKind::Take { local, path } if *local == n => match path.as_slice() {
                [Step::Index { index, .. }] => Some(index),
                _ => None,
            },
            _ => None,
        }
    }
    fn expr(e: &Expr, n: LocalId) -> bool {
        match &e.kind {
            ExprKind::Builtin(Builtin::StrParseI64 | Builtin::Len, args) if element(&args[0], n).is_some() => {
                expr(element(&args[0], n).unwrap(), n)
            }
            ExprKind::Builtin(Builtin::Len, args) if matches!(args[0].kind, ExprKind::Local(l) | ExprKind::Move(l) if l == n) => {
                true
            }
            ExprKind::Local(l) | ExprKind::Move(l) => *l != n,
            ExprKind::Take { local, .. }
            | ExprKind::Push { local, .. }
            | ExprKind::Pop { local, .. }
            | ExprKind::Truncate { local, .. }
                if *local == n =>
            {
                false
            }
            _ => children(e).into_iter().all(|c| expr(c, n)),
        }
    }
    fn path(p: &[Step], n: LocalId) -> bool {
        p.iter().all(|s| match s {
            Step::Index { index, .. } => expr(index, n),
            Step::Field(_) => true,
        })
    }
    stmts.iter().all(|s| match s {
        Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, n),
        Stmt::Assign(l, p, e, _) => *l != n && path(p, n) && expr(e, n),
        Stmt::If(c, t, f) => expr(c, n) && views_only(n, t) && views_only(n, f),
        Stmt::While(c, b) => expr(c, n) && views_only(n, b),
        Stmt::For(_, a, b, body) => expr(a, n) && expr(b, n) && views_only(n, body),
        Stmt::ForEach { iter, body, .. } => expr(iter, n) && views_only(n, body),
        Stmt::Match { scrutinee, arms, .. } => expr(scrutinee, n) && arms.iter().all(|a| views_only(n, &a.body)),
        Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Drop(_) | Stmt::Line(_) => true,
    })
}

/// The local `e` names whole (`Local` or `Move`), or `usize::MAX`.
fn local_named(e: &Expr) -> LocalId {
    match e.kind {
        ExprKind::Local(l) | ExprKind::Move(l) => l,
        _ => usize::MAX,
    }
}

/// Whether a split loop's variable `v` is only measured by `len`, parsed by `parse_i64`, or split
/// by a literal into a local that becomes a split view (`views_only`) in `body`: then the round
/// needs no text of its own, only where the piece lies in the loop's text (`Gen::line_view`).
fn line_view_only(v: LocalId, body: &[Stmt]) -> bool {
    fn names(e: &Expr, v: LocalId) -> bool {
        local_named(e) == v
    }
    fn expr(e: &Expr, v: LocalId) -> bool {
        match &e.kind {
            ExprKind::Builtin(Builtin::Len | Builtin::StrParseI64, args) if names(&args[0], v) => true,
            ExprKind::Local(l) | ExprKind::Move(l) => *l != v,
            ExprKind::Take { local, .. } if *local == v => false,
            _ => children(e).into_iter().all(|c| expr(c, v)),
        }
    }
    fn block(stmts: &[Stmt], v: LocalId) -> bool {
        stmts.iter().enumerate().all(|(k, s)| match s {
            Stmt::Let(f, e) => match &e.kind {
                ExprKind::Builtin(Builtin::StrSplit { .. }, args) if names(&args[0], v) => {
                    matches!(&args[1].kind, ExprKind::Str(sep) if !sep.is_empty()) && views_only(*f, &stmts[k + 1..])
                }
                _ => expr(e, v),
            },
            Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, v),
            Stmt::Assign(l, p, e, _) => {
                *l != v
                    && p.iter().all(|s| match s {
                        Step::Index { index, .. } => expr(index, v),
                        Step::Field(_) => true,
                    })
                    && expr(e, v)
            }
            Stmt::If(c, t, f) => expr(c, v) && block(t, v) && block(f, v),
            Stmt::While(c, b) => expr(c, v) && block(b, v),
            Stmt::For(_, a, b, body) => expr(a, v) && expr(b, v) && block(body, v),
            Stmt::ForEach { iter, body, .. } => expr(iter, v) && block(body, v),
            Stmt::Match { scrutinee, arms, .. } => expr(scrutinee, v) && arms.iter().all(|a| block(&a.body, v)),
            Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Drop(_) | Stmt::Line(_) => {
                true
            }
        })
    }
    block(body, v)
}

/// `text.split(sep)` with `sep` a literal that is not empty (an empty one panics, as the split
/// before the loop does): the text and the separator.
fn split_by_literal(e: &Expr) -> Option<(&Expr, &str)> {
    let ExprKind::Builtin(Builtin::StrSplit { .. }, args) = &e.kind else { return None };
    let ExprKind::Str(sep) = &args[1].kind else { return None };
    (!sep.is_empty()).then_some((&args[0], sep.as_str()))
}

/// A loop over at most this many constants is unrolled, when its body has at most `UNROLL_BODY`
/// statements in all.
const UNROLL_MOST: usize = 4;
const UNROLL_BODY: usize = 12;

/// The variable of a loop inside another that is written out too, and its constants as bits.
type Written = (LocalId, Vec<u64>);

/// Whether a `for` over `iter` is written out once for each constant (see `Gen::emit_one`).
fn written_out(iter: &Expr, body: &[Stmt]) -> bool {
    constant_elements(iter).is_some_and(|(n, _)| n <= UNROLL_MOST) && statements(body) <= UNROLL_BODY
}

/// The `let`s in the body of a loop over constants whose value has a division or remainder and
/// reads only numbers that nothing in the body changes, nor the loop's variable: each copy of the
/// body written out works out the same value (the Game of Life's row `(r + dr + side) % side`, the
/// same for each `dc`). A `let` in a loop inside that is written out too may read that loop's
/// variable: it is then the same in each copy for each of that loop's constants (the column
/// `(c + dc + side) % side`, the same for each `dr`), and those variables come with it.
fn same_in_every_copy<'s>(program: &Program, var: LocalId, body: &'s [Stmt]) -> Vec<(&'s Stmt, Vec<Written>)> {
    fn steady(e: &Expr, still: &dyn Fn(LocalId) -> bool, inner: &[Written], used: &mut Vec<LocalId>) -> bool {
        match &e.kind {
            // An inner loop's variable is a number set each copy: its last read is still a read.
            ExprKind::Local(l) | ExprKind::Move(l) if inner.iter().any(|(v, _)| v == l) => {
                if !used.contains(l) {
                    used.push(*l);
                }
                true
            }
            ExprKind::Local(l) => still(*l),
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) => true,
            ExprKind::IArith { l, r, .. } | ExprKind::FArith(_, l, r) | ExprKind::Cmp(_, l, r) => {
                steady(l, still, inner, used) && steady(r, still, inner, used)
            }
            ExprKind::Bits { l, r, .. } => steady(l, still, inner, used) && steady(r, still, inner, used),
            ExprKind::INeg { e, .. } | ExprKind::FNeg(e) | ExprKind::Not(e) => steady(e, still, inner, used),
            _ => false,
        }
    }
    fn divides(e: &Expr) -> bool {
        matches!(e.kind, ExprKind::IArith { op: IOp::Div | IOp::Rem, .. }) || children(e).into_iter().any(divides)
    }
    fn lets<'s>(stmts: &'s [Stmt], inner: &mut Vec<Written>, out: &mut Vec<(&'s Stmt, Vec<Written>)>) {
        for st in stmts {
            match st {
                Stmt::Let(..) => out.push((st, inner.clone())),
                Stmt::If(_, t, f) => {
                    lets(t, inner, out);
                    lets(f, inner, out);
                }
                Stmt::Match { arms, .. } => arms.iter().for_each(|a| lets(&a.body, inner, out)),
                Stmt::ForEach { var, iter, body, .. } if written_out(iter, body) => {
                    let (len, bytes) = constant_elements(iter).unwrap();
                    let size = bytes.len() / len;
                    let values = (0..len)
                        .map(|k| {
                            let mut word = [0u8; 8];
                            word[..size].copy_from_slice(&bytes[k * size..(k + 1) * size]);
                            u64::from_le_bytes(word)
                        })
                        .collect();
                    inner.push((*var, values));
                    lets(body, inner, out);
                    inner.pop();
                }
                _ => {}
            }
        }
    }
    let mut changed = unique::Changes::default();
    for st in body {
        changed.merge(unique::changes(program, st));
    }
    let still = |l: LocalId| l != var && !changed.touched.contains(&l);
    let mut all = Vec::new();
    lets(body, &mut Vec::new(), &mut all);
    all.into_iter()
        .filter_map(|(st, inner)| {
            let Stmt::Let(_, e) = st else { return None };
            let mut used = Vec::new();
            let fits =
                matches!(e.ty, Ty::I64 | Ty::F64(_) | Ty::Bool) && divides(e) && steady(e, &still, &inner, &mut used);
            fits.then(|| (st, inner.into_iter().filter(|(v, _)| used.contains(v)).collect()))
        })
        .collect()
}

/// How many statements `stmts` hold, counting those inside others.
fn statements(stmts: &[Stmt]) -> usize {
    stmts
        .iter()
        .map(|s| {
            1 + match s {
                Stmt::If(_, a, b) => statements(a) + statements(b),
                Stmt::While(_, b) | Stmt::For(_, _, _, b) | Stmt::ForEach { body: b, .. } => statements(b),
                Stmt::Match { arms, .. } => arms.iter().map(|a| statements(&a.body)).sum(),
                _ => 0,
            }
        })
        .sum()
}

/// Rounds a summing loop with no bound on its arguments runs before it gives the call to the copy
/// as written, which recurses for real. A 64 MiB stack holds about a million of the smallest
/// calls, so past this the recursion is as deep as one a stack could hold, and the copy does what
/// an unsummed build does: gives the same total, or runs out of stack. Without it a runaway
/// recursion summed until its sum overflowed (2^63 rounds). A small-argument version needs no
/// count: its arguments leave the bound first (2^31 rounds at most, once, since the copy calls
/// itself), and counting there made Fibonacci 1.4x as slow.
const SUMMED_ROUNDS: i64 = 1 << 20;

/// Functions with more statements than this are not summed into a loop: their body is written
/// out twice (the first round, then the loop's).
const SUMMED_LARGEST: usize = 40;

/// For a release build: whether function `fid` sums calls of itself into a loop (see `Summing`).
/// It must be pure, so working a call out again from its arguments changes nothing anyone can
/// see (and touch no hardware, which the caller checks: a sealed function's signature looks pure); hold only numbers and flags, so leaving a round frees nothing; return an `i64`, with no
/// contract to check at each call's end; and return `e + fid(args)` somewhere outside a loop.
fn sums_itself(fid: FuncId, f: &Func) -> bool {
    f.external.is_none()
        && f.captures.is_none()
        && f.ret == Ty::I64
        && f.effects.is_pure()
        && f.requires.is_empty()
        && f.ensures.is_empty()
        && f.result_local.is_none()
        && f.locals.iter().all(|l| matches!(l.ty, Ty::I64 | Ty::Bool | Ty::F64(_)))
        && statements(&f.body) <= SUMMED_LARGEST
        && returns_sum_of_itself(&f.body, fid)
}

/// Whether a `return e + fid(args)` stands in `stmts` outside any loop.
fn returns_sum_of_itself(stmts: &[Stmt], fid: FuncId) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Return(Some(e)) => sum_of_itself(e, fid).is_some(),
        Stmt::If(_, a, b) => returns_sum_of_itself(a, fid) || returns_sum_of_itself(b, fid),
        _ => false,
    })
}

/// Whether `stmts` are only `if`s whose test cannot fail or change anything (`plain_test`) and
/// whose branch returns: working them out again changes nothing, and costs only the tests.
fn returning_tests(stmts: &[Stmt]) -> bool {
    stmts.iter().all(|s| match s {
        Stmt::Line(_) | Stmt::Reached(_) => true,
        Stmt::If(c, then, other) => {
            plain_test(c)
                && other.is_empty()
                && matches!(
                    then.iter().rev().find(|t| !matches!(t, Stmt::Line(_) | Stmt::Reached(_))),
                    Some(Stmt::Return(_))
                )
        }
        _ => false,
    })
}

/// `e + fid(args)`: `e` and the arguments.
fn sum_of_itself(e: &Expr, fid: FuncId) -> Option<(&Expr, &[Expr])> {
    let ExprKind::IArith { op: IOp::Add, l, r, .. } = &e.kind else { return None };
    match &r.kind {
        ExprKind::Call(callee, args, _) if *callee == fid => Some((l, args)),
        _ => None,
    }
}

/// An array literal of number and flag constants (`[-1, 0, 1]`): how many, and their bytes as the
/// array holds them.
fn constant_elements(e: &Expr) -> Option<(usize, Vec<u8>)> {
    let ExprKind::ArrayLit(es) = &e.kind else { return None };
    if es.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for x in es {
        match &x.kind {
            ExprKind::Int(v) => out.extend(v.to_le_bytes()),
            ExprKind::INeg { e, .. } => match e.kind {
                ExprKind::Int(v) if v != i64::MIN => out.extend((-v).to_le_bytes()),
                _ => return None,
            },
            ExprKind::Float(v) => out.extend(v.to_bits().to_le_bytes()),
            ExprKind::FNeg(e) => match e.kind {
                ExprKind::Float(v) => out.extend((-v).to_bits().to_le_bytes()),
                _ => return None,
            },
            ExprKind::Bool(b) => out.push(*b as u8),
            _ => return None,
        }
    }
    Some((es.len(), out))
}

/// `n = n + k` with `k` a number above 0, alone in a branch (beside the marks of where it is): the
/// local and the sum.
/// What a statement leaves known of the local it gives a value to (see `Gen::carried`).
#[derive(Default)]
struct Carried {
    /// How short of an array's end it is.
    short: Vec<((unique::Key, LocalId), i64)>,
    /// Pairs of locals the first of which is below the second.
    below: Vec<(LocalId, LocalId)>,
    /// The range it is in.
    ranges: Vec<(LocalId, range::Range)>,
}

/// An index as a local and a constant added to it: `i`, `i + 2`, `2 + i` or `i - 1`.
fn index_form(e: &Expr) -> Option<(LocalId, i64)> {
    let local = |x: &Expr| unique::local_of(x).filter(|_| x.ty == Ty::I64);
    match &e.kind {
        ExprKind::Local(_) | ExprKind::Move(_) => Some((local(e)?, 0)),
        ExprKind::IArith { op: IOp::Add, l, r, .. } => match (&l.kind, &r.kind) {
            (_, ExprKind::Int(c)) => Some((local(l)?, *c)),
            (ExprKind::Int(c), _) => Some((local(r)?, *c)),
            _ => None,
        },
        ExprKind::IArith { op: IOp::Sub, l, r, .. } => match r.kind {
            ExprKind::Int(c) if c != i64::MIN => Some((local(l)?, -c)),
            _ => None,
        },
        _ => None,
    }
}

/// A value given to a local as `a * l + b` of another local `l` (`a` 1 or more): `l`, `l + b`,
/// `l - b`, `a * l` or `a * l + b`.
fn scaled_form(e: &Expr) -> Option<(LocalId, i64, i64)> {
    if let Some((l, b)) = index_form(e) {
        return Some((l, 1, b));
    }
    let times = |e: &Expr| -> Option<(LocalId, i64)> {
        let ExprKind::IArith { op: IOp::Mul, l, r, .. } = &e.kind else { return None };
        let (a, x) = match (&l.kind, &r.kind) {
            (ExprKind::Int(a), _) => (*a, r),
            (_, ExprKind::Int(a)) => (*a, l),
            _ => return None,
        };
        let x = unique::local_of(x).filter(|_| x.ty == Ty::I64)?;
        (a >= 1).then_some((x, a))
    };
    if let Some((l, a)) = times(e) {
        return Some((l, a, 0));
    }
    let ExprKind::IArith { op: IOp::Add, l, r, .. } = &e.kind else { return None };
    match (&l.kind, &r.kind) {
        (_, ExprKind::Int(b)) => times(l).map(|(x, a)| (x, a, *b)),
        (ExprKind::Int(b), _) => times(r).map(|(x, a)| (x, a, *b)),
        _ => None,
    }
}

fn counted_step(t: &[Stmt]) -> Option<(LocalId, &Expr)> {
    let mut real = t.iter().filter(|s| !matches!(s, Stmt::Line(_) | Stmt::Reached(_)));
    let (Some(Stmt::Assign(n, path, add, _)), None) = (real.next(), real.next()) else { return None };
    let ExprKind::IArith { op: IOp::Add | IOp::Sub, l, r, .. } = &add.kind else { return None };
    (path.is_empty()
        && matches!(l.kind, ExprKind::Local(x) | ExprKind::Move(x) if x == *n)
        && matches!(r.kind, ExprKind::Int(k) if k > 0))
    .then_some((*n, add))
}

/// Whether `stmts`, a loop's body (`nested`: a loop's inside it), can leave the loop before its
/// last round or a round before its end: a `break` or `continue` of that loop, or a `return`.
fn leaves_round(stmts: &[Stmt], nested: bool) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Break | Stmt::Continue => !nested,
        Stmt::Return(_) => true,
        Stmt::If(_, t, e) => leaves_round(t, nested) || leaves_round(e, nested),
        Stmt::While(_, b) | Stmt::For(_, _, _, b) | Stmt::ForEach { body: b, .. } => leaves_round(b, true),
        Stmt::Match { arms, .. } => arms.iter().any(|a| leaves_round(&a.body, nested)),
        _ => false,
    })
}

/// Whether `e` is a test that cannot fail or change anything: comparisons of `i64`, `f64` and
/// `bool` locals (read, or read for the last time) and literals, joined by `&&`, `||` and `!`.
fn plain_test(e: &Expr) -> bool {
    let scalar = |x: &Expr| {
        matches!(x.ty, Ty::I64 | Ty::F64(_) | Ty::Bool)
            && matches!(
                x.kind,
                ExprKind::Local(_) | ExprKind::Move(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_)
            )
    };
    match &e.kind {
        ExprKind::Cmp(_, a, b) => scalar(a) && scalar(b),
        ExprKind::And(a, b) | ExprKind::Or(a, b) => plain_test(a) && plain_test(b),
        ExprKind::Not(a) => plain_test(a),
        _ => e.ty == Ty::Bool && scalar(e),
    }
}

/// Whether `e` reads nothing but locals other than `l` and literals, with arithmetic: in a loop
/// over `l` that only sets array elements, the same in every round, and free to work out once a
/// pair of rounds.
fn settled(e: &Expr, l: LocalId) -> bool {
    match &e.kind {
        ExprKind::Int(_) | ExprKind::Float(_) => true,
        ExprKind::Local(x) => *x != l,
        ExprKind::IArith { op: IOp::Add | IOp::Sub | IOp::Mul, l: a, r: b, .. } | ExprKind::FArith(_, a, b) => {
            settled(a, l) && settled(b, l)
        }
        ExprKind::FNeg(a) | ExprKind::Field(a, _) => settled(a, l),
        _ => false,
    }
}

/// A name as part of a symbol: letters, digits and `_` (literals are named `main/fn#2`).
fn symbol_part(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect()
}

fn show(program: &Program, ty: &Ty) -> String {
    TyDisplay { ty, structs: &program.structs, enums: &program.enums }.to_string()
}

impl Backend {
    /// Compiles a finished function, or keeps it for the C of a release build.
    fn define(&mut self, id: ClFuncId, ctx: &mut Context) -> Result<(), Box<cranelift_module::ModuleError>> {
        if let Some(c) = &mut self.c {
            c.functions.push((id, ctx.func.clone()));
            return Ok(());
        }
        self.module.define_function(id, ctx).map_err(Box::new)
    }

    fn define_data(&mut self, id: DataId, desc: &DataDescription) {
        self.module.define_data(id, desc).expect("define data");
        if let Some(c) = &mut self.c {
            c.data.push((id, desc.clone()));
        }
    }

    fn signature<'t>(&self, program: &Program, params: impl Iterator<Item = &'t Ty>, ret: &Ty) -> Signature {
        let mut sig = self.module.make_signature();
        for t in params {
            sig.params.extend(layout(program, t).iter().map(|s| AbiParam::new(s.ty)));
        }
        sig.returns.extend(layout(program, ret).iter().map(|s| AbiParam::new(s.ty)));
        sig
    }

    /// How `f` is called directly. A function literal takes its closure first and reads its
    /// captured values from it; the rest is its own parameters.
    fn func_signature(&self, program: &Program, f: &Func) -> Signature {
        match f.captures {
            Some(_) => self.value_signature(program, f),
            None => self.signature(program, f.params.iter().map(|p| &f.locals[*p].ty), &f.ret),
        }
    }

    /// How a function value is called: (the closure, then the arguments).
    fn value_signature(&self, program: &Program, f: &Func) -> Signature {
        let own = &f.params[f.captures.unwrap_or(0)..];
        let mut sig = self.signature(program, own.iter().map(|p| &f.locals[*p].ty), &f.ret);
        sig.params.insert(0, AbiParam::new(I));
        sig
    }

    /// The value code of a declared function: a thunk, generated once all functions are.
    fn thunk(&mut self, program: &Program, fid: FuncId) -> ClFuncId {
        if let Some(id) = self.thunks.get(&fid) {
            return *id;
        }
        let sig = self.value_signature(program, &program.funcs[fid]);
        let name = format!("anv{fid}_{}_value", symbol_part(&program.funcs[fid].name));
        let id = self.module.declare_function(&name, Linkage::Local, &sig).expect("declare thunk");
        self.thunks.insert(fid, id);
        self.pending_thunks.push((fid, id));
        id
    }

    /// The copy of `fid` that knows which function literal each of the `known` parameters holds,
    /// and calls it directly: generated once all functions are.
    fn special(&mut self, program: &Program, fid: FuncId, known: Vec<(usize, FuncId)>) -> ClFuncId {
        let key = (fid, known);
        if let Some(id) = self.specials.get(&key) {
            return *id;
        }
        let f = &program.funcs[fid];
        let sig = self.func_signature(program, f);
        let tag: String = key.1.iter().map(|(k, lit)| format!("_{k}f{lit}")).collect();
        let name = format!("anv{fid}_{}_with{tag}", symbol_part(&f.name));
        let id = self.module.declare_function(&name, Linkage::Local, &sig).expect("declare a copy");
        self.pending_specials.push((key.0, key.1.clone(), id));
        self.specials.insert(key, id);
        id
    }

    /// A static function object (refcount -1, never freed) with no captures, running `code`.
    fn fn_object(&mut self, code: ClFuncId) -> DataId {
        if let Some(id) = self.fn_objects.get(&code) {
            return *id;
        }
        let name = format!("anvil_fn_{}", self.fn_objects.len());
        let id = self.module.declare_data(&name, Linkage::Local, true, false).expect("declare function object");
        let mut bytes = Vec::new();
        bytes.extend((-1i64).to_le_bytes());
        bytes.extend(KIND_FN.to_le_bytes());
        bytes.extend([0u8; 16]);
        let mut desc = DataDescription::new();
        desc.set_align(8);
        desc.define(bytes.into_boxed_slice());
        let f = self.module.declare_func_in_data(code, &mut desc);
        desc.write_function_addr(FN_CODE as u32, f);
        self.define_data(id, &desc);
        self.fn_objects.insert(code, id);
        id
    }

    /// The static empty array of `elem`s (refcount -1, never freed): what `[]` gives, so an empty
    /// array is not made and freed each time (a binary tree's leaves are half its nodes). A write
    /// to one copies it first, as to any array another holds: `[]` is not fresh (`is_fresh`).
    fn empty_array(&mut self, program: &Program, elem: &Ty) -> DataId {
        let key = format!("{elem:?}");
        if let Some(id) = self.empty_arrays.get(&key) {
            return *id;
        }
        let ti = self.type_info(program, elem);
        let name = format!("anvil_empty_{}", self.empty_arrays.len());
        let id = self.module.declare_data(&name, Linkage::Local, true, false).expect("declare empty array");
        let mut bytes = Vec::new();
        bytes.extend((-1i64).to_le_bytes());
        bytes.extend(KIND_ARR.to_le_bytes());
        bytes.extend([0u8; 32]);
        let mut desc = DataDescription::new();
        desc.set_align(8);
        desc.define(bytes.into_boxed_slice());
        let gv = self.module.declare_data_in_data(ti, &mut desc);
        desc.write_data_addr(32, gv, 0);
        self.define_data(id, &desc);
        self.empty_arrays.insert(key, id);
        id
    }

    /// A static array (refcount -1, never freed) of `len` elements of `elem` given as `bytes`,
    /// which follow its header as a small array's do: what a loop over `[-1, 0, 1]` goes over,
    /// so no array is made and freed each time the loop starts.
    fn constant_array(&mut self, program: &Program, elem: &Ty, len: usize, bytes: &[u8]) -> DataId {
        let key = format!("{elem:?} {bytes:?}");
        if let Some(id) = self.constant_arrays.get(&key) {
            return *id;
        }
        let ti = self.type_info(program, elem);
        let name = format!("anvil_const_{}", self.constant_arrays.len());
        let id = self.module.declare_data(&name, Linkage::Local, true, false).expect("declare constant array");
        let mut data = Vec::new();
        data.extend((-1i64).to_le_bytes());
        data.extend(KIND_ARR.to_le_bytes());
        data.extend((len as i64).to_le_bytes());
        data.extend((len as i64).to_le_bytes());
        data.extend([0u8; 16]);
        data.extend(bytes);
        data.resize(data.len().div_ceil(8) * 8, 0);
        let mut desc = DataDescription::new();
        desc.set_align(8);
        desc.define(data.into_boxed_slice());
        let gv = self.module.declare_data_in_data(ti, &mut desc);
        desc.write_data_addr(32, gv, 0);
        let me = self.module.declare_data_in_data(id, &mut desc);
        desc.write_data_addr(ARR_DATA as u32, me, 48);
        self.define_data(id, &desc);
        self.constant_arrays.insert(key, id);
        id
    }

    /// A static str object: refcount -1 (never freed), kind 0, length, bytes.
    fn string(&mut self, s: &str) -> DataId {
        self.bytes_data(s.as_bytes())
    }

    /// Static text or bytes: count -1 (never freed), kind, length, the bytes and a NUL.
    fn bytes_data(&mut self, s: &[u8]) -> DataId {
        if let Some(id) = self.strings.get(s) {
            return *id;
        }
        let name = format!("anvil_str_{}", self.strings.len());
        let id = self.module.declare_data(&name, Linkage::Local, false, false).expect("declare string");
        let mut bytes = Vec::new();
        bytes.extend((-1i64).to_le_bytes());
        bytes.extend(0i64.to_le_bytes());
        bytes.extend((s.len() as i64).to_le_bytes());
        bytes.extend(s);
        bytes.push(0);
        let mut desc = DataDescription::new();
        desc.set_align(8);
        desc.define(bytes.into_boxed_slice());
        self.define_data(id, &desc);
        self.strings.insert(s.to_vec(), id);
        id
    }

    /// A parallel_map worker: (the function, its share of the input, the output, the share's first index).
    fn worker_signature(&self) -> Signature {
        let mut sig = self.module.make_signature();
        sig.params.extend([AbiParam::new(I); 4]);
        sig
    }

    fn eq_signature(&self) -> Signature {
        let mut sig = self.module.make_signature();
        sig.params.extend([AbiParam::new(I), AbiParam::new(I)]);
        sig.returns.push(AbiParam::new(types::I8));
        sig
    }

    /// Keys use the type itself, not its name: two modules may each declare a `Shape`.
    fn type_info(&mut self, program: &Program, elem: &Ty) -> DataId {
        self.layout_info(format!("{elem:?}"), layout(program, elem), elem_bytes(program, elem))
    }

    /// The element of a map: its key slot, then the value's.
    fn pair_info(&mut self, program: &Program, k: &Ty, v: &Ty) -> DataId {
        let mut lay = layout(program, k);
        lay.extend(layout(program, v));
        let size = lay.len() as i64 * SLOT;
        self.layout_info(format!("({k:?}, {v:?})"), lay, size)
    }

    /// Element layout for the runtime: element size in bytes, then the byte offsets of heap pointers.
    fn layout_info(&mut self, key: String, lay: Vec<Scalar>, size: i64) -> DataId {
        if let Some(id) = self.type_infos.get(&key) {
            return *id;
        }
        let ptrs: Vec<i64> = lay.iter().enumerate().filter(|(_, s)| s.heap).map(|(k, _)| k as i64 * SLOT).collect();
        let mut bytes = Vec::new();
        bytes.extend(size.to_le_bytes());
        bytes.extend((ptrs.len() as i64).to_le_bytes());
        for p in ptrs {
            bytes.extend(p.to_le_bytes());
        }
        let name = format!("anvil_ti_{}", self.type_infos.len());
        let id = self.module.declare_data(&name, Linkage::Local, false, false).expect("declare type info");
        let mut desc = DataDescription::new();
        desc.set_align(8);
        desc.define(bytes.into_boxed_slice());
        self.define_data(id, &desc);
        self.type_infos.insert(key, id);
        id
    }

    /// The C entry point of a test executable: runs the test named by its index in argv[1].
    fn c_test_main(&mut self, tests: &[(usize, FuncId)], fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let sig = self.module.make_signature();
        let id = self.module.declare_function(ENTRY, Linkage::Export, &sig).map_err(|e| e.to_string())?;
        let mut ctx = Context::new();
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(1, id.as_u32());
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
            let entry = b.create_block();
            b.switch_to_block(entry);
            b.seal_block(entry);
            let index_of = self.module.declare_func_in_func(self.runtime["anvil_test_index"], b.func);
            let call = b.ins().call(index_of, &[]);
            let index = b.inst_results(call)[0];
            let done = b.create_block();
            for (i, fid) in tests {
                let run = b.create_block();
                let next = b.create_block();
                let hit = b.ins().icmp_imm_s(IntCC::Equal, index, *i as i64);
                b.ins().brif(hit, run, &[], next, &[]);
                b.switch_to_block(run);
                b.seal_block(run);
                let f = self.module.declare_func_in_func(self.funcs[*fid], b.func);
                b.ins().call(f, &[]);
                b.ins().jump(done, &[]);
                b.switch_to_block(next);
                b.seal_block(next);
            }
            let none = self.module.declare_func_in_func(self.runtime["anvil_no_test"], b.func);
            b.ins().call(none, &[index]);
            b.ins().jump(done, &[]);
            b.switch_to_block(done);
            b.seal_block(done);
            let exit = self.module.declare_func_in_func(self.runtime["anvil_exit"], b.func);
            let zero = b.ins().iconst(I, 0);
            b.ins().call(exit, &[zero]);
            b.ins().return_(&[]);
            b.finalize(self.module.isa().frontend_config());
        }
        self.define(id, &mut ctx).map_err(|e| format!("codegen of the test main failed: {e:?}"))
    }

    /// An `export fn` under its own name with C's linkage: it calls the function, whose signature
    /// (i64 and f64 in, one or none out) is already C's.
    fn c_export(&mut self, program: &Program, fid: FuncId, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let f = &program.funcs[fid];
        let sig = self.func_signature(program, f);
        let id = self.module.declare_function(&f.name, Linkage::Export, &sig).map_err(|e| e.to_string())?;
        let mut ctx = Context::new();
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(1, id.as_u32());
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            b.seal_block(entry);
            let args = b.block_params(entry).to_vec();
            let callee = self.module.declare_func_in_func(self.funcs[fid], b.func);
            let call = b.ins().call(callee, &args);
            let results = b.inst_results(call).to_vec();
            b.ins().return_(&results);
            b.finalize(self.module.isa().frontend_config());
        }
        self.define(id, &mut ctx).map_err(|e| format!("codegen of export `{}` failed: {e:?}", f.name))
    }

    /// The program's entry: calls anv_main, validates the exit code, flushes and exits. The C
    /// runtime's `main` calls it (on a thread with a large stack outside Windows).
    fn c_main(&mut self, program: &Program, main: FuncId, fbc: &mut FunctionBuilderContext) -> Result<(), String> {
        let sig = self.module.make_signature();
        let id = self.module.declare_function(ENTRY, Linkage::Export, &sig).map_err(|e| e.to_string())?;
        let mut ctx = Context::new();
        ctx.func.signature = sig;
        ctx.func.name = UserFuncName::user(1, id.as_u32());
        {
            let mut b = FunctionBuilder::new(&mut ctx.func, fbc);
            let entry = b.create_block();
            b.switch_to_block(entry);
            b.seal_block(entry);
            let f = self.module.declare_func_in_func(self.funcs[main], b.func);
            let call = b.ins().call(f, &[]);
            let code = match program.funcs[main].ret {
                Ty::I64 => {
                    let code = b.inst_results(call)[0];
                    let check = self.module.declare_func_in_func(self.runtime["anvil_check_exit"], b.func);
                    b.ins().call(check, &[code]);
                    code
                }
                _ => b.ins().iconst(I, 0),
            };
            let exit = self.module.declare_func_in_func(self.runtime["anvil_exit"], b.func);
            b.ins().call(exit, &[code]);
            b.ins().return_(&[]);
            b.finalize(self.module.isa().frontend_config());
        }
        self.define(id, &mut ctx).map_err(|e| format!("codegen of main failed: {e:?}"))
    }
}

/// Where a place lives: scalars `start..` of a local's variables, or memory inside an array.
enum Loc {
    Vars(LocalId, usize, Ty),
    Mem(Value, Ty),
}

struct Gen<'a, 'b> {
    be: &'a mut Backend,
    program: &'a Program,
    b: FunctionBuilder<'b>,
    /// Flattened variables for each local, and their layout.
    vars: Vec<Vec<Variable>>,
    layouts: Vec<Vec<Scalar>>,
    func_refs: HashMap<FuncId, FuncRef>,
    rt_refs: HashMap<&'static str, FuncRef>,
    /// (continue target, break target) for enclosing loops.
    loops: Vec<(Block, Block)>,
    /// How many `if` and `match` statements the statement being emitted is inside, and that count
    /// where each loop being emitted starts: a write deeper than its loop is in a branch of it.
    in_if: u32,
    loop_ifs: Vec<u32>,
    /// Tests of `if`s in the loops being generated whose arrays were given one owner before the
    /// loop when the test held (`unique::written_when`): inside such an `if`, they need no check.
    owned_when: Vec<(*const Expr, Vec<unique::Key>)>,
    exit: Block,
    /// One zero of each type, made in the entry block (see `function`).
    zeros: Vec<(Type, Value)>,
    local_types: Vec<Ty>,
    /// Flags for loads and stores of runtime objects: aligned and never trapping.
    trusted: MemFlagsData,
    header: MemFlagsData,
    counts: MemFlagsData,
    /// For the store of a statement's line (see `Backend::hot_line`).
    line_flags: MemFlagsData,
    /// In a loop that was cleared before it started: the index expressions known to be in bounds
    /// and free of overflow, and each array's storage, which the loop cannot move.
    cleared: HashSet<*const Expr>,
    /// Calls a test before their loop showed get small arguments every round: they call the
    /// small-argument version itself, with no choice made each round (see `SmallCall`).
    direct_small: HashSet<*const Expr>,
    /// Locals whose one `let` runs at most once (it is in no loop): nothing is there to release.
    fresh_lets: HashSet<LocalId>,
    /// The hidden locals of `?`, each emptied as soon as its value is taken: nothing to release.
    try_held: HashSet<LocalId>,
    /// Locals holding split views (see `views_only`): (text, from, to) an element, not texts.
    views: HashSet<LocalId>,
    /// Split loops' variables made no text (see `line_view_only`): the loop's `held` local, which
    /// holds the text, and where the round's piece starts and ends.
    line_views: HashMap<LocalId, (LocalId, Variable, Variable)>,
    /// How many loops the statement being written is in, for the release build's notes.
    loops_in: usize,
    storage: HashMap<unique::Key, Variable>,
    /// What a release build knows each `i64` local can be anywhere (see range::of_locals).
    ranges: HashMap<LocalId, range::Range>,
    /// Where a release build keeps the length and storage of arrays (see unique::held_arrays).
    held: HashMap<unique::Key, (Variable, Option<Variable>)>,
    /// Pushes that are a loop body's only use of their array (see `unique::sole_push`): whether
    /// the array, made ready before the loop, is owned once with room for every round, and if so
    /// its length and storage, kept here (see `reserve_pushes`).
    fast_pushes: HashMap<*const Expr, (Variable, Variable, Variable)>,
    /// Whether the test being learned from changes no local: a push or pop in it, after its
    /// comparison with a length, could leave that length behind.
    plain_learning: bool,
    /// The function being generated, and its locals' names, for `Unproved`.
    function: String,
    local_names: Vec<String>,
    /// What is known at this point of the function (see `unique`).
    known: unique::Known,
    /// Length and storage of arrays that keep them for the whole of a loop being generated.
    /// Above 0 inside a part of an expression that may not run: a check there proves nothing later.
    branching: u32,
    /// The parameters of the function being generated that it is handed borrowed: it neither
    /// releases them at its end nor on a `Drop`.
    borrowed_here: Vec<LocalId>,
    /// Generating a function's small-argument version: every `i64` parameter is within this.
    assume_small: Option<i128>,
    /// Generating one of the versions of a function that has them, not the choice between them.
    version: bool,
    /// Generating the copy of a function that sums calls of itself as written, with no loop. Its
    /// calls of itself go to itself, so recursing for real does not start a loop at each level.
    plain: bool,
    /// The function being generated, when it is one of the program's.
    own: Option<FuncId>,
    /// Generating a function that sums calls of itself into a loop: what its returns need.
    summing: Option<Summing>,
    /// Generating a copy for function literals (see `Backend::special`): the parameters known to
    /// hold one, and which.
    known_fns: HashMap<LocalId, FuncId>,
    /// In a loop written out once for each constant: the `let`s whose division or remainder
    /// gives every copy the same value, by the constants of the loops inside it that they read,
    /// with whether a copy has worked it out yet and the value (see `same_in_every_copy`); the
    /// variables of those loops each `let` reads; and the constant of each loop being written out.
    once: HashMap<(*const Stmt, Vec<u64>), (Variable, Variable)>,
    once_reads: HashMap<*const Stmt, Vec<LocalId>>,
    written: Vec<(LocalId, u64)>,
}

/// A value a caller made for a call and lets go of after it: its layout and its values.
type Owned = (Vec<Scalar>, Vec<Value>);

/// A function that returns `e + f(args)`, `f` being itself (see `sums_itself`), runs that call as
/// the next round of a loop, its arguments now the parameters, and keeps the sum of every `e` so
/// far in `acc`. Each running sum must be 0 or more, the last with the value the last call
/// returns: then each is at most the total, and each sum the calls would have made, from the last
/// call back, is the total less one of them, so lies between the total less the largest `i64`
/// and the total. They all fit, and give the same total. Adding to a sum of 0 or more overflows
/// only past the largest `i64`, which wraps below 0. On any doubt the round goes to
/// `fallback`, which works the whole call out again with the copy as written (the function is
/// pure, so nothing anyone sees happens twice) and gives what it gives, or panics where it
/// panics. What comes before the first `return` that can sum is also written out for the call
/// as given, its sum known to be 0, so a call that returns there does nothing more (see
/// `summed_body`).
#[derive(Clone)]
struct Summing {
    fid: FuncId,
    params: Vec<LocalId>,
    acc: Variable,
    /// Rounds so far: past `SUMMED_ROUNDS` the call goes to `fallback`.
    rounds: Variable,
    header: Block,
    fallback: Block,
    first: bool,
}

fn args(vals: &[Value]) -> Vec<BlockArg> {
    vals.iter().map(|v| BlockArg::Value(*v)).collect()
}

impl<'a, 'b> Gen<'a, 'b> {
    fn new(be: &'a mut Backend, program: &'a Program, mut b: FunctionBuilder<'b>, locals: &[Local]) -> Gen<'a, 'b> {
        let mut vars = Vec::new();
        let mut layouts = Vec::new();
        for l in locals {
            let lay = layout(program, &l.ty);
            vars.push(lay.iter().map(|s| b.declare_var(s.ty)).collect());
            layouts.push(lay);
        }
        let exit = b.create_block();
        let local_types = locals.iter().map(|l| l.ty.clone()).collect();
        // A store with no region counts as touching every region, so elements have one too.
        let mut region = |user_id, description| {
            let data = AliasRegionData { user_id, description: Cow::Borrowed(description) };
            MemFlagsData::trusted().with_alias_region(Some(b.func.dfg.alias_regions.insert(data)))
        };
        let trusted = region(0, "elements");
        let header = region(1, "object headers");
        let counts = region(2, "reference counts");
        // The release backend writes stores to this region as volatile (see `c`).
        let line_flags = region(LINE_REGION, "the line sampling reads");
        Gen {
            be,
            program,
            b,
            vars,
            layouts,
            func_refs: HashMap::new(),
            rt_refs: HashMap::new(),
            loops: Vec::new(),
            in_if: 0,
            loop_ifs: Vec::new(),
            owned_when: Vec::new(),
            exit,
            zeros: Vec::new(),
            local_types,
            trusted,
            header,
            counts,
            line_flags,
            function: String::new(),
            cleared: HashSet::new(),
            direct_small: HashSet::new(),
            fresh_lets: HashSet::new(),
            try_held: HashSet::new(),
            views: HashSet::new(),
            line_views: HashMap::new(),
            loops_in: 0,
            storage: HashMap::new(),
            ranges: HashMap::new(),
            held: HashMap::new(),
            fast_pushes: HashMap::new(),
            plain_learning: false,
            local_names: locals.iter().map(|l| l.name.clone()).collect(),
            known: unique::Known::default(),
            branching: 0,
            borrowed_here: Vec::new(),
            assume_small: None,
            version: false,
            plain: false,
            own: None,
            summing: None,
            known_fns: HashMap::new(),
            once: HashMap::new(),
            once_reads: HashMap::new(),
            written: Vec::new(),
        }
    }

    /// A declared function's value code: takes (closure, args) with the arguments owned, as every
    /// function value does, and calls the function; what it hands over borrowed, it releases.
    fn thunk_function(mut self, fid: FuncId) {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        // The closure (a static object) is not needed.
        let params = self.b.block_params(entry)[1..].to_vec();
        let f = &self.program.funcs[fid];
        let callee = self.func_ref(fid);
        let call = self.b.ins().call(callee, &params);
        let results = self.b.inst_results(call).to_vec();
        let mut at = 0;
        for (k, p) in f.params.iter().enumerate() {
            let lay = self.layout(&f.locals[*p].ty);
            if self.be.borrowed[fid][k] {
                self.release(&lay, &params[at..at + lay.len()]);
            }
            at += lay.len();
        }
        self.b.ins().return_(&results);
        self.b.finalize(self.be.module.isa().frontend_config());
    }

    fn rt(&mut self, name: &'static str) -> FuncRef {
        if let Some(r) = self.rt_refs.get(name) {
            return *r;
        }
        let r = self.be.module.declare_func_in_func(self.be.runtime[name], self.b.func);
        self.rt_refs.insert(name, r);
        r
    }

    /// Calls a runtime function; returns its result, if any.
    /// A call's arguments in their order, those handed over evaluated last (`arg_comes_last`).
    fn call_args(&mut self, args: &[Expr]) -> Vec<Value> {
        let mut vals = vec![Vec::new(); args.len()];
        for last in [false, true] {
            for (a, v) in args.iter().zip(vals.iter_mut()) {
                if arg_comes_last(a) == last {
                    *v = self.expr(a);
                }
            }
        }
        vals.concat()
    }

    /// A direct call's arguments, as `call_args` evaluates them, and those it must release after
    /// the call: each the callee borrows (see `borrowed_params`) that was not a local, or a field
    /// of one, passed as it is. A local is passed without a reference of its own only when no
    /// argument can change a local or empty one, so nothing else in the call can let go of what it
    /// holds. A field needs no count for the same reason: its struct holds it. Under
    /// `parallel_map` the count is a shared value's, which every worker would write atomically
    /// (round eighteen's `check(text: index.text, ...)`: 24 to 33 s of processor time against 4).
    fn direct_args(&mut self, fid: FuncId, args: &[Expr]) -> (Vec<Value>, Vec<Owned>) {
        let borrows = self.be.borrowed[fid].clone();
        if !borrows.iter().any(|b| *b) {
            return (self.call_args(args), Vec::new());
        }
        // A parameter this function borrows is its caller's to keep alive, whatever the call does,
        // and a move of it, or a take of a place in it, hands nothing over.
        let here = self.borrowed_here.clone();
        let mine = |a: &Expr| matches!(a.kind, ExprKind::Local(l) | ExprKind::Move(l) | ExprKind::Take { local: l, .. } if here.contains(&l));
        let program = self.program;
        let quiet = !args.iter().any(|a| mutates(a) || (hands_over(program, a) && !mine(a)));
        let mut vals = vec![Vec::new(); args.len()];
        let mut owned = Vec::new();
        for last in [false, true] {
            for (k, a) in args.iter().enumerate() {
                if arg_comes_last(a) != last {
                    continue;
                }
                vals[k] = if !borrows[k] {
                    self.expr(a)
                } else if mine(a) || quiet && (local_place(a) || self.borrowed_element(a)) {
                    self.borrow(a).0
                } else {
                    let v = self.expr(a);
                    owned.push((self.layout(&a.ty), v.clone()));
                    v
                };
            }
        }
        (vals.concat(), owned)
    }

    fn call_rt(&mut self, name: &'static str, vals: &[Value]) -> Option<Value> {
        let f = self.rt(name);
        let call = self.b.ins().call(f, vals);
        self.b.inst_results(call).first().copied()
    }

    fn func_ref(&mut self, fid: FuncId) -> FuncRef {
        if let Some(r) = self.func_refs.get(&fid) {
            return *r;
        }
        let r = self.be.module.declare_func_in_func(self.be.funcs[fid], self.b.func);
        self.func_refs.insert(fid, r);
        r
    }

    fn layout(&self, ty: &Ty) -> Vec<Scalar> {
        layout(self.program, ty)
    }

    /// Pointer to a static str object.
    fn str_obj(&mut self, s: &str) -> Value {
        let data = self.be.string(s);
        let gv = self.be.module.declare_data_in_func(data, self.b.func);
        self.b.ins().symbol_value(I, gv)
    }

    fn retain(&mut self, lay: &[Scalar], vals: &[Value]) {
        for (s, v) in lay.iter().zip(vals) {
            if s.heap {
                self.retain_one(*v);
            }
        }
    }

    /// One more reference to `v`, which may be null. Static objects, with a negative count, and
    /// freed ones, with 0, are for the runtime.
    fn retain_one(&mut self, v: Value) {
        let (check, count, cold, done) =
            (self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.set_cold_block(cold);
        self.b.ins().brif(v, check, &[], done, &[]);
        self.b.switch_to_block(check);
        self.b.seal_block(check);
        let rc = self.b.ins().load(I, self.counts, v, OBJ_RC);
        let live = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, rc, 0);
        // A literal's text (static, count -1) keeps no count: no call for it either.
        let other = self.b.create_block();
        self.b.ins().brif(live, count, &[], other, &[]);
        self.b.switch_to_block(other);
        self.b.seal_block(other);
        let fixed = self.b.ins().icmp_imm_s(IntCC::Equal, rc, -1);
        self.b.ins().brif(fixed, done, &[], cold, &[]);
        self.b.switch_to_block(count);
        self.b.seal_block(count);
        let more = self.b.ins().iadd_imm_s(rc, 1);
        self.b.ins().store(self.counts, more, v, OBJ_RC);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(cold);
        self.b.seal_block(cold);
        self.call_rt("anvil_retain", &[v]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.seal_block(done);
    }

    /// Gives up a reference to `v`, which may be null. Unless others remain, the runtime decides:
    /// the last one frees the object, and static objects stay.
    fn release_one(&mut self, v: Value) {
        let (check, count, cold, done) =
            (self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.ins().brif(v, check, &[], done, &[]);
        self.b.switch_to_block(check);
        self.b.seal_block(check);
        let rc = self.b.ins().load(I, self.counts, v, OBJ_RC);
        let others = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, rc, 1);
        // A literal's text (static, count -1) is never freed: no call for it.
        let other = self.b.create_block();
        self.b.ins().brif(others, count, &[], other, &[]);
        self.b.switch_to_block(other);
        self.b.seal_block(other);
        let fixed = self.b.ins().icmp_imm_s(IntCC::Equal, rc, -1);
        self.b.ins().brif(fixed, done, &[], cold, &[]);
        self.b.switch_to_block(count);
        self.b.seal_block(count);
        let fewer = self.b.ins().iadd_imm_s(rc, -1);
        self.b.ins().store(self.counts, fewer, v, OBJ_RC);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(cold);
        self.b.seal_block(cold);
        self.call_rt("anvil_release", &[v]);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.seal_block(done);
    }

    fn release(&mut self, lay: &[Scalar], vals: &[Value]) {
        for (s, v) in lay.iter().zip(vals) {
            if s.heap {
                self.release_one(*v);
            }
        }
    }

    /// The slot of a new last element of uniquely owned array `arr` with `size`-byte elements.
    fn push_slot(&mut self, arr: Value, size: i64) -> Value {
        let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
        let cap = self.b.ins().load(I, self.header, arr, ARR_CAP);
        let room = self.b.ins().icmp(IntCC::SignedLessThan, len, cap);
        let (fits, grow, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        let slot = self.b.append_block_param(done, I);
        self.b.set_cold_block(grow);
        self.b.ins().brif(room, fits, &[], grow, &[]);
        self.b.switch_to_block(fits);
        self.b.seal_block(fits);
        let more = self.b.ins().iadd_imm_s(len, 1);
        self.b.ins().store(self.header, more, arr, OBJ_LEN);
        let at = self.elem_at(arr, len, size);
        self.b.ins().jump(done, &args(&[at]));
        self.b.switch_to_block(grow);
        self.b.seal_block(grow);
        let at = self.call_rt("anvil_arr_push_slot", &[arr]).unwrap();
        self.b.ins().jump(done, &args(&[at]));
        self.b.switch_to_block(done);
        self.b.seal_block(done);
        slot
    }

    /// `cur + t`, text or bytes `t`, the append taking `cur`: when `cur` is growable text only
    /// this holds, with room past its end (the runtime's text_room: the smallest power of two
    /// above its length, 16 at least), t's bytes are copied onto it here; otherwise the runtime
    /// appends. `owned` says whether t's reference is the append's to give up: a borrowed piece
    /// (an element of a held array, a local, a literal) costs no count either way.
    fn append_text(&mut self, cur: Value, t: Value, owned: bool) -> Value {
        let len = self.b.ins().load(I, self.header, cur, OBJ_LEN);
        let n = self.b.ins().load(I, self.header, t, OBJ_LEN);
        let end = self.b.ins().iadd(len, n);
        let rc = self.b.ins().load(I, self.counts, cur, OBJ_RC);
        let kind = self.b.ins().load(I, self.header, cur, OBJ_KIND);
        let only = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
        let growable = self.b.ins().icmp_imm_s(IntCC::Equal, kind, KIND_TEXT);
        let lz = self.b.ins().clz(len);
        let width = self.b.ins().iconst(I, 64);
        let bits = self.b.ins().isub(width, lz);
        let one = self.b.ins().iconst(I, 1);
        let pow = self.b.ins().ishl(one, bits);
        let least = self.b.ins().iconst(I, 16);
        let small = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThan, len, 16);
        let room = self.b.ins().select(small, least, pow);
        let fits = self.b.ins().icmp(IntCC::UnsignedLessThan, end, room);
        let ok = self.b.ins().band(only, growable);
        let ok = self.b.ins().band(ok, fits);
        let (here, call, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        let out = self.b.append_block_param(done, I);
        self.b.set_cold_block(call);
        self.b.ins().brif(ok, here, &[], call, &[]);
        self.b.switch_to_block(here);
        self.b.seal_block(here);
        let at = self.b.ins().iadd(cur, len);
        let to = self.b.ins().iadd_imm_s(at, STR_BYTES as i64);
        let from = self.b.ins().iadd_imm_s(t, STR_BYTES as i64);
        self.call_rt("anvil_copy_bytes", &[to, from, n]);
        self.b.ins().store(self.header, end, cur, OBJ_LEN);
        let last = self.b.ins().iadd(cur, end);
        let zero = self.b.ins().iconst(types::I8, 0);
        self.b.ins().store(self.trusted, zero, last, STR_BYTES);
        if owned {
            self.release_one(t);
        }
        self.b.ins().jump(done, &args(&[cur]));
        self.b.switch_to_block(call);
        self.b.seal_block(call);
        let name = if owned { "anvil_str_append" } else { "anvil_str_append_borrowed" };
        let r = self.call_rt(name, &[cur, t]).unwrap();
        self.b.ins().jump(done, &args(&[r]));
        self.b.switch_to_block(done);
        self.b.seal_block(done);
        out
    }

    /// Whether a call of `fid` returning `ty` is std.list's `filled` of elements that are one plain
    /// scalar each (a number or a flag), which the runtime makes at once.
    fn fills_scalars(&self, fid: FuncId, ty: &Ty) -> bool {
        let Ty::Array(elem) = ty else { return false };
        let lay = self.layout(elem);
        self.program.funcs[fid].name.starts_with("std.list.filled[") && lay.len() == 1 && !lay[0].heap
    }

    /// A text or bytes piece to append, borrowed when it can be: a literal is static.
    fn text_piece(&mut self, e: &Expr) -> (Value, bool) {
        if let ExprKind::Str(s) = &e.kind {
            return (self.str_obj(s), false);
        }
        let (vals, owned) = self.borrow(e);
        (vals[0], owned)
    }

    fn zero(&mut self, s: Scalar) -> Value {
        self.zero_of(s.ty)
    }

    /// The zero of `ty` made in the entry block, or a new one for a type it has none of.
    fn zero_of(&mut self, ty: Type) -> Value {
        if let Some(&(_, z)) = self.zeros.iter().find(|(t, _)| *t == ty) {
            return z;
        }
        if ty == types::F64 {
            self.b.ins().f64const(0.0)
        } else {
            self.b.ins().iconst(ty, 0)
        }
    }

    /// Branches to a cold panic block when `fail` is nonzero; continues in a fresh block otherwise.
    fn panic_if(&mut self, fail: Value, message: &str) {
        let panic = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(panic);
        self.b.ins().brif(fail, panic, &[], cont, &[]);
        self.b.switch_to_block(panic);
        self.b.seal_block(panic);
        let m = self.str_obj(message);
        self.call_rt("anvil_panic", &[m]);
        self.b.ins().trap(TrapCode::user(1).unwrap());
        self.b.switch_to_block(cont);
        self.b.seal_block(cont);
    }

    /// Like `panic_if`, with a value in the message: the runtime writes it between the two texts.
    fn panic_value_if(&mut self, fail: Value, before: &str, v: Value, after: &str) {
        let panic = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(panic);
        self.b.ins().brif(fail, panic, &[], cont, &[]);
        self.b.switch_to_block(panic);
        self.b.seal_block(panic);
        let (before, after) = (self.str_obj(before), self.str_obj(after));
        self.call_rt("anvil_panic_value", &[before, v, after]);
        self.b.ins().trap(TrapCode::user(1).unwrap());
        self.b.switch_to_block(cont);
        self.b.seal_block(cont);
    }

    /// A hardware intrinsic: its arguments in order, their checks (`HwCheck`), then a call to the
    /// runtime. Cranelift cannot see into the call, so it never merges or drops an access; the
    /// release backend writes the memory ones inline as volatile and atomic C (anvil_hw.h).
    fn hw(&mut self, op: HwOp, call: &str, site: &str, bargs: &[Expr]) -> Vec<Value> {
        let mut vals: Vec<Value> = bargs.iter().map(|a| self.expr(a)[0]).collect();
        for (i, check) in op.checks() {
            let v = vals[i];
            let fail = match check {
                HwCheck::Fits(w) => {
                    self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, v, (u64::MAX >> (64 - w as u32)) as i64)
                }
                HwCheck::Port => self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, v, 65535),
                HwCheck::Aligned => {
                    let low = self.b.ins().band_imm_u(v, 7);
                    self.b.ins().icmp_imm_u(IntCC::NotEqual, low, 0)
                }
                HwCheck::Size => {
                    let less = self.b.ins().iadd_imm_s(v, -1);
                    self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThanOrEqual, less, RAW_REGION_MOST)
                }
            };
            let (before, after) = check.message_parts(call, site);
            self.panic_value_if(fail, &before, v, &after);
        }
        let name = match op {
            HwOp::Load(8) => "anvil_hw_load8",
            HwOp::Load(16) => "anvil_hw_load16",
            HwOp::Load(32) => "anvil_hw_load32",
            HwOp::Load(_) => "anvil_hw_load64",
            HwOp::Store(8) => "anvil_hw_store8",
            HwOp::Store(16) => "anvil_hw_store16",
            HwOp::Store(32) => "anvil_hw_store32",
            HwOp::Store(_) => "anvil_hw_store64",
            HwOp::AtomicLoad => "anvil_hw_atomic_load",
            HwOp::AtomicStore => "anvil_hw_atomic_store",
            HwOp::Cas => "anvil_hw_cas",
            HwOp::FetchAdd => "anvil_hw_fetch_add",
            HwOp::Fence => "anvil_hw_fence",
            HwOp::Pause => "anvil_hw_pause",
            HwOp::PortIn(_) => "anvil_port_in",
            HwOp::PortOut(_) => "anvil_port_out",
            HwOp::RawRegion => "anvil_raw_region",
        };
        // The ports take their width after the port.
        if let HwOp::PortIn(w) | HwOp::PortOut(w) = op {
            let bits = self.b.ins().iconst(I, w as i64);
            vals.insert(1, bits);
        }
        self.call_rt(name, &vals).into_iter().collect()
    }

    /// A `bits` field: shifts and masks (`ir::bit_field`), or the word with the field replaced
    /// once the value is checked to fit (`ir::with_bit_field`).
    fn bit_field(&mut self, offset: u8, width: u8, with: bool, call: &str, site: &str, bargs: &[Expr]) -> Value {
        let word = self.expr(&bargs[0])[0];
        let mask = u64::MAX >> (64 - width as u32);
        if !with {
            let down = self.b.ins().ushr_imm_u(word, offset as i64);
            return if width == 64 { down } else { self.b.ins().band_imm_u(down, mask as i64) };
        }
        let v = self.expr(&bargs[1])[0];
        if width < 64 {
            let fail = self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, v, mask as i64);
            let (before, after) = HwCheck::Fits(width).message_parts(call, site);
            self.panic_value_if(fail, &before, v, &after);
        }
        let kept = self.b.ins().band_imm_u(word, !(mask << offset) as i64);
        let moved = self.b.ins().ishl_imm_u(v, offset as i64);
        self.b.ins().bor(kept, moved)
    }

    fn function(mut self, f: &Func) {
        self.function = f.name.clone();
        let fid = self.program.funcs.iter().position(|g| std::ptr::eq(g, f));
        self.own = fid;
        if let Some(fid) = fid {
            self.borrowed_here =
                f.params.iter().zip(&self.be.borrowed[fid]).filter(|(_, b)| **b).map(|(p, _)| *p).collect();
        }
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        // A local is set to null at its start, where it is dropped and where it is moved from:
        // the same zero at each, so where it is null from every side a block takes no parameter
        // for it. A local kept to the end is null on most ways there; given a new zero at each,
        // every local passed through every join, which in a function of many struct locals was
        // most of what it did.
        let mut tys = vec![I, types::I8, types::F64];
        for s in self.layouts.iter().flatten() {
            if !tys.contains(&s.ty) {
                tys.push(s.ty);
            }
        }
        for ty in tys {
            let z = if ty == types::F64 { self.b.ins().f64const(0.0) } else { self.b.ins().iconst(ty, 0) };
            self.zeros.push((ty, z));
        }
        let params: Vec<Value> = self.b.block_params(entry).to_vec();
        let mut i = 0;
        let n = f.captures.unwrap_or(0);
        if f.captures.is_some() {
            // The closure is borrowed: each captured value is copied out with a reference of
            // its own, which the function releases at its end like any parameter's; or, when the
            // function only reads it (see `borrowed_params`), with none, since the closure holds
            // it for the call. Under `parallel_map` that is a shared value's count every worker
            // would write for every element.
            let env = self.b.ins().iadd_imm_s(params[0], FN_ENV);
            let mut slot = 0;
            for p in &f.params[..n] {
                let lay = self.layouts[*p].clone();
                let base = self.b.ins().iadd_imm_s(env, slot * SLOT);
                let vals = self.load(base, &lay);
                if !self.borrowed_here.contains(p) {
                    self.retain(&lay, &vals);
                }
                for (v, x) in self.vars[*p].clone().into_iter().zip(vals) {
                    self.b.def_var(v, x);
                }
                slot += lay.len() as i64;
            }
            i = 1;
        }
        for p in &f.params[n..] {
            for v in self.vars[*p].clone() {
                self.b.def_var(v, params[i]);
                i += 1;
            }
        }
        // A function with versions only picks one: the one that knows every argument is small,
        // and needs fewer checks, or the whole function.
        let versions = fid.and_then(|i| self.be.small.get(&i)).copied().filter(|_| !self.version);
        if let Some((small, whole, bound)) = versions {
            let mut all = self.b.ins().iconst(types::I8, 1);
            for p in f.params.iter().filter(|p| self.local_types[**p] == Ty::I64) {
                // -bound <= v <= bound as one unsigned comparison: v + bound <= 2 * bound.
                let v = self.b.use_var(self.vars[*p][0]);
                let shifted = self.b.ins().iadd_imm_s(v, bound as i64);
                let within = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThanOrEqual, shifted, (2 * bound) as i64);
                all = self.b.ins().band(all, within);
            }
            let (fast, slow) = (self.b.create_block(), self.b.create_block());
            self.b.ins().brif(all, fast, &[], slow, &[]);
            for (block, version) in [(fast, small), (slow, whole)] {
                self.b.switch_to_block(block);
                self.b.seal_block(block);
                let callee = self.be.module.declare_func_in_func(version, self.b.func);
                let call = self.b.ins().call(callee, &params);
                let results = self.b.inst_results(call).to_vec();
                self.b.ins().return_(&results);
            }
            self.b.seal_all_blocks();
            let config = self.be.module.isa().frontend_config();
            self.b.finalize(config);
            return;
        }
        // Every other local starts null, so releasing it before its first store is a no-op.
        for l in 0..self.vars.len() {
            if f.params.contains(&l) {
                continue;
            }
            for (k, s) in self.layouts[l].clone().into_iter().enumerate() {
                let z = self.zero(s);
                self.b.def_var(self.vars[l][k], z);
            }
        }
        // A body that sums calls of itself runs its statements in rounds: every let may repeat.
        let summing = fid.is_some_and(|i| self.be.summed.contains_key(&i));
        self.fresh_lets = if summing { HashSet::new() } else { lets_run_once(&f.body, &f.params) };
        if self.be.c.is_some() {
            self.hold_arrays(f);
            let seeds: HashMap<LocalId, range::Range> = match self.assume_small {
                Some(b) => {
                    f.params.iter().filter(|p| self.local_types[**p] == Ty::I64).map(|p| (*p, (-b, b))).collect()
                }
                None => HashMap::new(),
            };
            self.ranges = range::of_locals(&self.local_types, f, &seeds);
        }
        for c in &f.requires {
            let ok = self.expr(&c.expr)[0];
            let fail = self.b.ins().icmp_imm_s(IntCC::Equal, ok, 0);
            self.panic_if(fail, &c.message);
        }
        for s in self.layout(&f.ret) {
            self.b.append_block_param(self.exit, s.ty);
        }
        let plain = fid.filter(|_| !self.plain).and_then(|i| self.be.summed.get(&i).map(|p| (i, *p)));
        match plain {
            Some((i, plain)) => self.summed_body(f, i, plain, &params),
            None => self.body_to_end(f),
        }
        self.b.switch_to_block(self.exit);
        let results: Vec<Value> = self.b.block_params(self.exit).to_vec();
        if let Some(r) = f.result_local {
            for (v, x) in self.vars[r].clone().into_iter().zip(&results) {
                self.b.def_var(v, *x);
            }
        }
        for c in &f.ensures {
            let ok = self.expr(&c.expr)[0];
            let fail = self.b.ins().icmp_imm_s(IntCC::Equal, ok, 0);
            self.panic_if(fail, &c.message);
        }
        // `result` aliases the return values, which the caller now owns; a borrowed parameter
        // is the caller's to release.
        for l in 0..self.vars.len() {
            if Some(l) == f.result_local || self.borrowed_here.contains(&l) || self.try_held.contains(&l) {
                continue;
            }
            self.release_local(l);
        }
        self.b.ins().return_(&results);
        self.b.seal_all_blocks();
        let config = self.be.module.isa().frontend_config();
        self.b.finalize(config);
    }

    /// The body, and what follows its last statement.
    fn body_to_end(&mut self, f: &Func) {
        self.block(&f.body);
        if f.ret == Ty::Void {
            self.b.ins().jump(self.exit, &[]);
        } else {
            // The checker proved every path returns, so only a mutant gets here: a panic that says
            // so, as in the interpreter.
            let m = self.str_obj(&anvil_front::ir::end_without_return(&f.name));
            self.call_rt("anvil_panic", &[m]);
            self.b.ins().trap(TrapCode::user(2).unwrap());
        }
    }

    /// The body of function `fid` summing calls of itself into a loop (see `Summing`). The
    /// statements before the first that can sum are written out twice: first for the call as
    /// given, nothing summed (a call that returns there returns at once, as Fibonacci's leaves
    /// do, half of all its calls), then at the top of the loop's rounds. If they are only tests
    /// that return (see `returning_tests`), the first goes on to the top of the rounds, which
    /// tests again what the C compiler then knows: it lays the loop out as one tested at its end,
    /// so a call that returns after one round takes no jump (Fibonacci 1.4x as fast as going on
    /// to the rest, where MSVC writes out the first round again and tests at the top). Then the
    /// call of `plain`, the copy as written, with the arguments this call was given.
    fn summed_body(&mut self, f: &Func, fid: FuncId, plain: ClFuncId, given: &[Value]) {
        let acc = self.b.declare_var(I);
        let rounds = self.b.declare_var(I);
        let zero = self.b.ins().iconst(I, 0);
        self.b.def_var(acc, zero);
        self.b.def_var(rounds, zero);
        let (header, rest, fallback) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        let split = f.body.iter().position(|st| returns_sum_of_itself(std::slice::from_ref(st), fid));
        let (before, after) = f.body.split_at(split.expect("checked by sums_itself"));
        let start = self.known.clone();
        let mut s = Summing { fid, params: f.params.clone(), acc, rounds, header, fallback, first: true };
        self.summing = Some(s.clone());
        self.block(before);
        self.b.ins().jump(if returning_tests(before) { header } else { rest }, &[]);
        // The rest, then the top of the rounds after it, so the C reads as a loop tested at its
        // end and a call that returns at once there takes no jump back (MSVC keeps the order).
        // The same statements from the same facts: both ways into the rest know the same.
        self.b.switch_to_block(rest);
        s.first = false;
        self.summing = Some(s);
        self.block(after);
        let m = self.str_obj(&anvil_front::ir::end_without_return(&f.name));
        self.call_rt("anvil_panic", &[m]);
        self.b.ins().trap(TrapCode::user(2).unwrap());
        self.b.switch_to_block(header);
        self.known = start;
        self.block(before);
        self.b.ins().jump(rest, &[]);
        self.summing = None;
        self.b.switch_to_block(fallback);
        let callee = self.be.module.declare_func_in_func(plain, self.b.func);
        let call = self.b.ins().call(callee, given);
        let results = self.b.inst_results(call).to_vec();
        self.b.ins().jump(self.exit, &args(&results));
    }

    /// A `return e` in a function summing calls of itself (see `Summing`). `e + f(args)` outside
    /// any loop adds `e` to the sum and goes on to the next round with `args` if the sum is 0 or
    /// more (a sum that overflowed from two such numbers is below 0). In a small-argument version
    /// the next round needs small arguments too, so ones not surely small are tested, and any
    /// out of bounds go to the fallback as well (rare: the version was chosen for small ones).
    /// Any other `e` is the last value, added the same way, or as it is where nothing can have
    /// been summed.
    fn summed_return(&mut self, s: Summing, e: &Expr) {
        let looping = sum_of_itself(e, s.fid).filter(|_| self.loops.is_empty());
        if let Some((part, next_args)) = looping {
            let bound = self.assume_small.filter(|_| !self.surely_small(s.fid, next_args));
            let v = self.expr(part)[0];
            let (vals, owned) = self.direct_args(s.fid, next_args);
            assert!(owned.is_empty(), "a summing function holds only numbers and flags");
            let a = self.b.use_var(s.acc);
            let sum = self.b.ins().iadd(a, v);
            let mut bad = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, sum, 0);
            // Rounds are counted where nothing else ends a runaway loop: in a small-argument version
            // the arguments leave the bound first, and a count there made Fibonacci 1.4x as slow.
            let counted = self.assume_small.is_none().then(|| {
                let r = self.b.use_var(s.rounds);
                let rounds = self.b.ins().iadd_imm_s(r, 1);
                let past = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, rounds, SUMMED_ROUNDS);
                (rounds, past)
            });
            if let Some((_, past)) = counted {
                bad = self.b.ins().bor(bad, past);
            }
            if let Some(bound) = bound {
                // -bound <= x <= bound as the choice between versions tests it: x + bound <= 2 * bound.
                let ints: Vec<Value> = s
                    .params
                    .iter()
                    .flat_map(|p| self.vars[*p].iter().map(move |_| *p))
                    .zip(&vals)
                    .filter(|(p, _)| self.local_types[*p] == Ty::I64)
                    .map(|(_, v)| *v)
                    .collect();
                for x in ints {
                    let shifted = self.b.ins().iadd_imm_s(x, bound as i64);
                    let out = self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, shifted, (2 * bound) as i64);
                    bad = self.b.ins().bor(bad, out);
                }
            }
            let go = self.b.create_block();
            self.b.ins().brif(bad, s.fallback, &[], go, &[]);
            self.b.switch_to_block(go);
            self.b.seal_block(go);
            self.b.def_var(s.acc, sum);
            if let Some((rounds, _)) = counted {
                self.b.def_var(s.rounds, rounds);
            }
            let vars: Vec<Variable> = s.params.iter().flat_map(|p| self.vars[*p].clone()).collect();
            for (var, val) in vars.into_iter().zip(vals) {
                self.b.def_var(var, val);
            }
            self.b.ins().jump(s.header, &[]);
            return;
        }
        let v = self.expr(e)[0];
        if s.first {
            self.b.ins().jump(self.exit, &[BlockArg::Value(v)]);
            return;
        }
        let a = self.b.use_var(s.acc);
        let sum = self.b.ins().iadd(a, v);
        let bad = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, sum, 0);
        let done = self.b.create_block();
        self.b.ins().brif(bad, s.fallback, &[], done, &[]);
        self.b.switch_to_block(done);
        self.b.seal_block(done);
        self.b.ins().jump(self.exit, &[BlockArg::Value(sum)]);
    }

    /// What `e` can be at this point of the function.
    fn range(&self, e: &Expr) -> range::Range {
        range::eval(e, &|l| {
            let anywhere = self.ranges.get(&l).copied().unwrap_or(range::ANY);
            self.known.ranges.get(&l).map_or(anywhere, |here| range::narrow(anywhere, *here))
        })
    }

    /// Whether `l op r` is sure to fit, in a release build, so that it needs no check.
    fn surely_fits(&self, op: IOp, l: &Expr, r: &Expr) -> bool {
        self.be.c.is_some() && range::fits(range::arith(op, self.range(l), self.range(r)))
    }

    /// Whether `l op r` is sure to fit as it is below a product already worked out, in a release
    /// build: `a * b`, both 0 or more and at most `x` and `y` whose product fitted, is at most
    /// `x * y`; and `a * b + c`, `c` 0 or more, is below it when `a` is below `x` and `c` below `y`
    /// (or `b` below `y` and `c` below `x`). A grid's place `r * side + c` inside its `side * side`.
    fn within_product(&self, op: IOp, l: &Expr, r: &Expr) -> bool {
        if self.be.c.is_none() || self.known.products.is_empty() {
            return false;
        }
        let below = |x: LocalId, y: LocalId| self.known.below.contains(&(x, y));
        let at_most = |x: LocalId, y: LocalId| x == y || below(x, y);
        // By its range, or as something 0 or more is below it.
        let at_least_0 = |x: LocalId| {
            self.local_range(x).0 >= 0 || self.known.below.iter().any(|&(y, z)| z == x && self.local_range(y).0 >= 0)
        };
        let factors = |e: &Expr| match &e.kind {
            ExprKind::IArith { op: IOp::Mul, l, r, .. } => Some((unique::local_of(l)?, unique::local_of(r)?)),
            _ => None,
        };
        let mut products = self.known.products.iter().flat_map(|&(x, y)| [(x, y), (y, x)]);
        match op {
            IOp::Mul => {
                let (Some(a), Some(b)) = (unique::local_of(l), unique::local_of(r)) else { return false };
                at_least_0(a) && at_least_0(b) && products.any(|(x, y)| at_most(a, x) && at_most(b, y))
            }
            IOp::Add => {
                let ((a, b), c) = match (factors(l), factors(r)) {
                    (Some(f), _) => (f, r),
                    (None, Some(f)) => (f, l),
                    _ => return false,
                };
                let Some(c) = unique::local_of(c) else { return false };
                at_least_0(a)
                    && at_least_0(b)
                    && at_least_0(c)
                    && products.any(|(x, y)| {
                        (below(a, x) && at_most(b, y) && below(c, y)) || (at_most(a, x) && below(b, y) && below(c, x))
                    })
            }
            _ => false,
        }
    }

    /// `l * r` has just been worked out without overflowing: while neither local changes, what is
    /// at most each is no more than it (see `within_product`).
    fn learn_product(&mut self, l: &Expr, r: &Expr) {
        if let (Some(a), Some(b), 0, true) =
            (unique::local_of(l), unique::local_of(r), self.branching, self.be.c.is_some())
        {
            self.known.products.insert((a.min(b), a.max(b)));
        }
    }

    /// Records that `e`, if it is a local, lies within `r` from here on.
    fn narrow_local(&mut self, e: &Expr, r: range::Range) {
        if let ExprKind::Local(l) = e.kind {
            if self.local_types[l] == Ty::I64 {
                let was = self.known.ranges.get(&l).copied().unwrap_or(range::ANY);
                self.known.ranges.insert(l, range::narrow(was, r));
            }
        }
    }

    /// What `c` having just come out false says (see `learn`): `if n < 2 { return n; }` leaves
    /// `n >= 2` for what follows.
    fn learn_not(&mut self, c: &Expr) {
        if self.be.c.is_none() {
            return;
        }
        match &c.kind {
            ExprKind::Or(a, b) => {
                self.learn_not(a);
                self.learn_not(b);
            }
            ExprKind::Not(x) => self.learn(x),
            ExprKind::Cmp(op, l, r) if l.ty == Ty::I64 => {
                let flipped = match op {
                    CmpOp::Lt => CmpOp::Ge,
                    CmpOp::Le => CmpOp::Gt,
                    CmpOp::Gt => CmpOp::Le,
                    CmpOp::Ge => CmpOp::Lt,
                    CmpOp::Eq => CmpOp::Ne,
                    CmpOp::Ne => CmpOp::Eq,
                };
                let opposite = Expr { kind: ExprKind::Cmp(flipped, l.clone(), r.clone()), ty: Ty::Bool };
                self.learn(&opposite);
            }
            _ => {}
        }
    }

    /// What `c` having just come out true says about the locals it compares, in a release build.
    fn learn(&mut self, c: &Expr) {
        if self.be.c.is_none() {
            return;
        }
        match &c.kind {
            ExprKind::And(a, b) => {
                self.learn(a);
                self.learn(b);
            }
            ExprKind::Not(x) => self.learn_not(x),
            ExprKind::Cmp(op, l, r) if l.ty == Ty::I64 => {
                self.learn_short(*op, l, r);
                if let (Some(a), Some(b)) = (unique::local_of(l), unique::local_of(r)) {
                    match op {
                        CmpOp::Lt => self.known.below.insert((a, b)),
                        CmpOp::Gt => self.known.below.insert((b, a)),
                        _ => false,
                    };
                }
                let (a, b) = (self.range(l), self.range(r));
                let (lowest, highest) = (range::ANY.0, range::ANY.1);
                match op {
                    CmpOp::Lt => {
                        self.narrow_local(l, (lowest, b.1 - 1));
                        self.narrow_local(r, (a.0 + 1, highest));
                    }
                    CmpOp::Le => {
                        self.narrow_local(l, (lowest, b.1));
                        self.narrow_local(r, (a.0, highest));
                    }
                    CmpOp::Gt => {
                        self.narrow_local(l, (b.0 + 1, highest));
                        self.narrow_local(r, (lowest, a.1 - 1));
                    }
                    CmpOp::Ge => {
                        self.narrow_local(l, (b.0, highest));
                        self.narrow_local(r, (lowest, a.1));
                    }
                    CmpOp::Eq => {
                        self.narrow_local(l, b);
                        self.narrow_local(r, a);
                    }
                    CmpOp::Ne => {}
                }
            }
            _ => {}
        }
    }

    /// What test `c` coming out as `holds` says (see `learn` and `learn_not`).
    fn learn_test(&mut self, c: &Expr, holds: bool) {
        self.plain_learning = !mutates(c);
        if holds {
            self.learn(c);
        } else {
            self.learn_not(c);
        }
        self.plain_learning = false;
    }

    /// `l + c < n` (or `n > l + c`) just held, `n` an array's length or a local holding no more:
    /// `l` is `c` short of that array's end.
    fn learn_short(&mut self, op: CmpOp, l: &Expr, r: &Expr) {
        let (low, high) = match op {
            CmpOp::Lt => (l, r),
            CmpOp::Gt => (r, l),
            _ => return,
        };
        if !self.plain_learning {
            return;
        }
        let (Some((i, c)), Some(key)) = (index_form(low), self.length_key(high)) else { return };
        let at = self.known.short_of.entry((key, i)).or_insert(c);
        *at = (*at).max(c);
    }

    /// Which array `e` is the length of, or a local holding that length or less is.
    fn length_key(&self, e: &Expr) -> Option<unique::Key> {
        match &e.kind {
            ExprKind::Builtin(Builtin::Len, args) if matches!(args[0].ty, Ty::Array(_)) => {
                unique::key_of(self.program, &args[0])
            }
            ExprKind::Local(n) | ExprKind::Move(n) => self.known.lengths.get(n).copied(),
            _ => None,
        }
    }

    /// The range local `l` is in here.
    fn local_range(&self, l: LocalId) -> range::Range {
        let anywhere = self.ranges.get(&l).copied().unwrap_or(range::ANY);
        self.known.ranges.get(&l).map_or(anywhere, |here| range::narrow(anywhere, *here))
    }

    /// Whether `l + j` is a good index of `key` by what tests against its length showed: 0 or more
    /// by `l`'s range, and below the length as `l` is `j` or more short of its end, or below
    /// a local that is `j - 1` or more short of it.
    fn short_enough(&self, key: unique::Key, (l, j): (LocalId, i64)) -> bool {
        if self.be.c.is_none() || self.local_range(l).0 + (j as i128) < 0 {
            return false;
        }
        let short = |x: LocalId| self.known.short_of.get(&(key, x)).copied();
        short(l).is_some_and(|c| c >= j)
            || self.known.below.iter().any(|&(a, b)| a == l && short(b).is_some_and(|c| c >= j - 1))
    }

    /// What follows from `s` for the locals it gives a value to, in a release build, worked out
    /// before it runs: `m = l + b` is `b` less short of each end than `l` was, and above what `l`
    /// was above; `m = a * l + b`, `b` 1 or more and `l` not below 0, is above `l`. A counted step
    /// `if c { n = n + k; }` may add `k` or nothing. And the local is in the range of what it is
    /// given, worked out from what is known here.
    fn carried(&self, s: &Stmt) -> Carried {
        let none = Carried::default();
        if self.be.c.is_none() {
            return none;
        }
        // The local given a value, the local it comes from, and `a`, `b` at most and `b` at least.
        let given = match s {
            Stmt::Let(m, e) => Some((*m, e)),
            Stmt::Assign(m, path, e, _) if path.is_empty() => Some((*m, e)),
            _ => None,
        };
        if let Some((m, e)) = given.filter(|(m, _)| self.local_types[*m] == Ty::I64) {
            let r = self.range(e);
            let mut out = self.carried_from(s, m);
            out.ranges.push((m, r));
            return out;
        }
        if let Stmt::If(_, t, e) = s {
            if let (Some((n, add)), true) = (counted_step(t), e.is_empty()) {
                let ExprKind::IArith { op, r, .. } = &add.kind else { return none };
                let ExprKind::Int(k) = r.kind else { return none };
                let k = (if *op == IOp::Add { k } else { -k }) as i128;
                let was = self.local_range(n);
                let mut out = self.carried_from(s, n);
                out.ranges.push((n, (was.0 + k.min(0), was.1 + k.max(0))));
                return out;
            }
        }
        none
    }

    /// The facts of `carried` about how short of an end `m` is and what it is above.
    fn carried_from(&self, s: &Stmt, m: LocalId) -> Carried {
        let none = Carried::default();
        let (l, a, most, least) = match s {
            Stmt::Let(_, e) | Stmt::Assign(_, _, e, _) => {
                let Some((l, a, b)) = scaled_form(e) else { return none };
                (l, a, b, b)
            }
            Stmt::If(_, t, _) => {
                let Some((_, add)) = counted_step(t) else { return none };
                let ExprKind::IArith { op, r, .. } = &add.kind else { return none };
                let ExprKind::Int(k) = r.kind else { return none };
                let k = if *op == IOp::Add { k } else { -k };
                (m, 1, k.max(0), k.min(0))
            }
            _ => return none,
        };
        let (mut short, mut below) = (Vec::new(), Vec::new());
        if a == 1 {
            for (&(key, x), &c) in &self.known.short_of {
                if x == l {
                    if let Some(c) = c.checked_sub(most) {
                        short.push(((key, m), c));
                    }
                }
            }
            if least >= 0 {
                below.extend(self.known.below.iter().filter(|&&(x, y)| y == l && x != m).map(|&(x, _)| (x, m)));
            }
        }
        if l != m && least >= 1 && self.local_range(l).0 >= 0 {
            below.push((l, m));
        }
        Carried { short, below, ranges: Vec::new() }
    }

    /// Gives each array the function can keep the length and storage of its places, filled for
    /// parameters and by `store_local` for the rest.
    fn hold_arrays(&mut self, f: &Func) {
        for (key, storage) in unique::held_arrays(self.program, &self.local_types, f) {
            let zero = self.b.ins().iconst(I, 0);
            let len = self.b.declare_var(I);
            self.b.def_var(len, zero);
            let data = storage.then(|| {
                let data = self.b.declare_var(I);
                self.b.def_var(data, zero);
                data
            });
            self.held.insert(key, (len, data));
            if f.params.contains(&key.0) {
                self.refresh_held(key);
            }
        }
    }

    /// Reads the length and storage of the array `key` now holds, if they are kept.
    fn refresh_held(&mut self, key: unique::Key) {
        let Some(&(len, data)) = self.held.get(&key) else { return };
        let arr = self.b.use_var(self.vars[key.0][key.1]);
        let n = self.b.ins().load(I, self.header, arr, OBJ_LEN);
        self.b.def_var(len, n);
        if let Some(data) = data {
            let at = self.b.ins().load(I, self.header, arr, ARR_DATA);
            self.b.def_var(data, at);
        }
    }

    fn refresh_held_at(&mut self, loc: &Loc) {
        if let Loc::Vars(l, start, _) = loc {
            self.refresh_held((*l, *start));
        }
    }

    /// The length of `arr`, which `key` says which local holds if that is known.
    fn len_of(&mut self, arr: Value, key: Option<unique::Key>) -> Value {
        match key.and_then(|k| self.held.get(&k).copied()) {
            Some((len, _)) => self.b.use_var(len),
            None => self.b.ins().load(I, self.header, arr, OBJ_LEN),
        }
    }

    /// Continues codegen in a block nothing jumps to, after an unconditional transfer. Every
    /// local in it is the entry's zero: what it holds there cannot matter, and a block with no
    /// way in would otherwise give each local it reads a zero of its own, so that the join it
    /// falls through to (the end of the `if` whose branch returned) sees two values of every
    /// local and takes each as a parameter, and so does every join after it.
    fn dead_block(&mut self) {
        let dead = self.b.create_block();
        self.b.switch_to_block(dead);
        for l in 0..self.vars.len() {
            for (k, s) in self.layouts[l].clone().into_iter().enumerate() {
                let z = self.zero(s);
                self.b.def_var(self.vars[l][k], z);
            }
        }
    }

    /// Stores the fields an arm binds for variant `variant` of enum `eid`, held in `held`.
    fn bind_fields(&mut self, held: LocalId, eid: EnumId, variant: usize, binds: &[(usize, LocalId)]) {
        for (field, local) in binds {
            let (start, n) = variant_field_range(self.program, eid, variant, *field);
            let vals = self.use_local(held)[start..start + n].to_vec();
            let lay = self.layouts[held][start..start + n].to_vec();
            self.retain(&lay, &vals);
            self.store_local(*local, 0, &vals);
        }
    }

    fn block(&mut self, stmts: &[Stmt]) {
        for (k, s) in stmts.iter().enumerate() {
            if let Stmt::Let(l, e) = s {
                if matches!(e.kind, ExprKind::Builtin(Builtin::StrSplit { .. }, _)) && views_only(*l, &stmts[k + 1..]) {
                    self.views.insert(*l);
                }
            }
            self.stmt(s);
        }
    }

    /// `text.split(sep)` for a local only indexed, its pieces only parsed or measured (`views_only`):
    /// an array of (text, from, to), the text counted once an element, so no piece is made, copied
    /// or freed (C++ reads fields where they lie, and so does this).
    fn split_views(&mut self, e: &Expr) -> Value {
        let ExprKind::Builtin(Builtin::StrSplit { message }, args) = &e.kind else { unreachable!("a split") };
        let lay = vec![Scalar { ty: I, heap: true }, Scalar { ty: I, heap: false }, Scalar { ty: I, heap: false }];
        let info = self.be.layout_info("split view".into(), lay, 3 * SLOT);
        // Of a line view: views of the loop's text itself, within the line.
        if let Some((text, from, to)) = self.line_view(&args[0]) {
            let sep = self.expr(&args[1])[0];
            let ti = self.data_ptr(info);
            let m = self.str_obj(message);
            let out = self.call_rt("anvil_str_split_views_range", &[text, from, to, sep, ti, m]).unwrap();
            self.release_one(sep);
            return out;
        }
        let s = self.expr(&args[0])[0];
        let sep = self.expr(&args[1])[0];
        let ti = self.data_ptr(info);
        let m = self.str_obj(message);
        let out = self.call_rt("anvil_str_split_views", &[s, sep, ti, m]).unwrap();
        self.release_one(s);
        self.release_one(sep);
        out
    }

    /// The element `e` reads of a split view, if it reads one: its view, index and site, and
    /// whether this read is the view's last (a move of it).
    fn view_element<'e>(&self, e: &'e Expr) -> Option<(LocalId, &'e Expr, &'e str, bool)> {
        match &e.kind {
            ExprKind::Index { base, index, site, .. } => match base.kind {
                ExprKind::Local(l) if self.views.contains(&l) => Some((l, &**index, site.as_str(), false)),
                ExprKind::Move(l) if self.views.contains(&l) => Some((l, &**index, site.as_str(), true)),
                _ => None,
            },
            ExprKind::Take { local, path } if self.views.contains(local) => match path.as_slice() {
                [Step::Index { index, site }] => Some((*local, index, site.as_str(), false)),
                _ => None,
            },
            _ => None,
        }
    }

    /// `len()` or `parse_i64()` of a split view's element: its range, read where it lies.
    fn view_builtin(&mut self, bi: &Builtin, view: (LocalId, &Expr, &str, bool), ty: &Ty) -> Vec<Value> {
        let (l, index, site, moved) = view;
        let arr = self.b.use_var(self.vars[l][0]);
        let i = self.expr(index)[0];
        self.bounds_check(arr, i, site, None, None, None);
        let data = self.b.ins().load(I, self.header, arr, ARR_DATA);
        let offset = self.b.ins().imul_imm_s(i, 3 * SLOT);
        let at = self.b.ins().iadd(data, offset);
        let text = self.b.ins().load(I, self.trusted, at, 0);
        let from = self.b.ins().load(I, self.trusted, at, SLOT as i32);
        let to = self.b.ins().load(I, self.trusted, at, 2 * SLOT as i32);
        let (v, ok) = match bi {
            Builtin::Len => (self.b.ins().isub(to, from), None),
            _ => {
                let v = self.call_rt("anvil_str_parse_i64_range", &[text, from, to]).unwrap();
                let ok = self.call_rt("anvil_parse_ok", &[]).unwrap();
                (v, Some(self.b.ins().icmp_imm_s(IntCC::NotEqual, ok, 0)))
            }
        };
        // The local's last read hands its array over, as a move does: let go of it here.
        if moved {
            self.release_one(arr);
            let zero = self.zero_of(I);
            self.b.def_var(self.vars[l][0], zero);
        }
        match ok {
            None => vec![v],
            Some(ok) => {
                let Ty::Enum(eid) = ty else { unreachable!("parse_i64 gives an option") };
                self.option(*eid, ok, |_| vec![v])
            }
        }
    }

    /// Releases what local `l` holds, reading only its words that hold references: a number it
    /// holds is not carried to where it is released (the end of the function, most often), which
    /// every way there would otherwise pass along.
    fn release_local(&mut self, l: LocalId) {
        for (k, s) in self.layouts[l].clone().into_iter().enumerate() {
            if s.heap {
                let v = self.b.use_var(self.vars[l][k]);
                self.release_one(v);
            }
        }
    }

    fn use_local(&mut self, l: LocalId) -> Vec<Value> {
        self.vars[l].clone().into_iter().map(|v| self.b.use_var(v)).collect()
    }

    /// Stores owned `vals` into all of local `l`, which surely holds nothing: nothing is released.
    fn store_fresh(&mut self, l: LocalId, vals: &[Value]) {
        for (k, x) in vals.iter().enumerate() {
            self.b.def_var(self.vars[l][k], *x);
            self.refresh_held((l, k));
        }
    }

    /// Empties local `l`, whose values were handed on: nothing is released.
    fn empty_local(&mut self, l: LocalId) {
        for (k, s) in self.layouts[l].clone().into_iter().enumerate() {
            let z = self.zero(s);
            self.b.def_var(self.vars[l][k], z);
            self.refresh_held((l, k));
        }
    }

    /// Stores owned `vals` into scalars `start..` of local `l`, releasing what was there.
    fn store_local(&mut self, l: LocalId, start: usize, vals: &[Value]) {
        for (k, x) in vals.iter().enumerate() {
            let var = self.vars[l][start + k];
            if self.layouts[l][start + k].heap {
                let old = self.b.use_var(var);
                self.release_one(old);
            }
            self.b.def_var(var, *x);
            self.refresh_held((l, start + k));
        }
    }

    fn load(&mut self, addr: Value, lay: &[Scalar]) -> Vec<Value> {
        lay.iter()
            .enumerate()
            .map(|(k, s)| self.b.ins().load(s.ty, self.trusted, addr, (k as i64 * SLOT) as i32))
            .collect()
    }

    fn store(&mut self, addr: Value, vals: &[Value]) {
        for (k, v) in vals.iter().enumerate() {
            self.b.ins().store(self.trusted, *v, addr, (k as i64 * SLOT) as i32);
        }
    }

    /// Address of element `index` of array `arr`, after a bounds check that panics at `site`,
    /// unless what is known already proves it. `key` says which local holds the array, if one does,
    /// and the index comes with the local it is, if it is one.
    fn elem_addr(
        &mut self,
        arr: Value,
        (index, named): (Value, Option<(LocalId, i64)>),
        elem: &Ty,
        site: &str,
        key: Option<unique::Key>,
        holder: Option<unique::Key>,
    ) -> Value {
        self.bounds_check(arr, index, site, key, named, holder);
        let data = match holder.and_then(|k| self.held.get(&k)).and_then(|h| h.1) {
            Some(data) => self.b.use_var(data),
            None => self.b.ins().load(I, self.header, arr, ARR_DATA),
        };
        let size = elem_bytes(self.program, elem);
        let offset = self.b.ins().imul_imm_s(index, size);
        self.b.ins().iadd(data, offset)
    }

    /// Panics at `site` unless `index` is in bounds of `arr`, which needs no code if already proved.
    /// `formed` is the index as a local and a number added to it, if it is one.
    fn bounds_check(
        &mut self,
        arr: Value,
        index: Value,
        site: &str,
        key: Option<unique::Key>,
        formed: Option<(LocalId, i64)>,
        holder: Option<unique::Key>,
    ) {
        let named = formed.filter(|f| f.1 == 0).map(|f| f.0);
        let fact = key.zip(named);
        if fact.is_some_and(|f| self.known.in_bounds.contains(&f)) {
            return;
        }
        if let (Some(k), Some(f)) = (key, formed) {
            if self.short_enough(k, f) {
                if let Some(c) = self.be.c.as_mut() {
                    c.short_checks += 1;
                }
                return;
            }
        }
        let len = self.len_of(arr, holder);
        // Unsigned comparison also catches negative indices.
        let oob = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, index, len);
        let panic = self.b.create_block();
        let cont = self.b.create_block();
        self.b.set_cold_block(panic);
        self.b.ins().brif(oob, panic, &[], cont, &[]);
        self.b.switch_to_block(panic);
        self.b.seal_block(panic);
        let s = self.str_obj(site);
        self.call_rt("anvil_panic_index", &[index, len, s]);
        self.b.ins().trap(TrapCode::user(1).unwrap());
        self.b.switch_to_block(cont);
        self.b.seal_block(cont);
        if let (Some(f), 0) = (fact, self.branching) {
            self.known.in_bounds.insert(f);
        }
        if let (Some(k), Some((l, j)), 0, true) = (key, formed, self.branching, self.be.c.is_some()) {
            let at = self.known.short_of.entry((k, l)).or_insert(j);
            *at = (*at).max(j);
        }
        if let (Some(i), 0, true) = (named, self.branching, self.be.c.is_some()) {
            let was = self.known.ranges.get(&i).copied().unwrap_or(range::ANY);
            self.known.ranges.insert(i, range::narrow(was, (0, range::LONGEST)));
        }
    }

    fn stmt(&mut self, s: &Stmt) {
        let looping = matches!(s, Stmt::While(..) | Stmt::For(..) | Stmt::ForEach { .. });
        self.loops_in += usize::from(looping);
        self.stmt_in(s);
        self.loops_in -= usize::from(looping);
    }

    /// Notes an integer operator in a loop for the release build's code: whether it kept its check.
    fn note_check(&mut self, e: &Expr, checked: bool) {
        let ExprKind::IArith { overflow, .. } = &e.kind else { return };
        if self.loops_in == 0 {
            return;
        }
        let Some(c) = self.be.c.as_mut() else { return };
        // The message names the operator and the place: "integer overflow in `*` at f.anv:3:9".
        let Some((op, site)) = overflow.strip_prefix("integer overflow in `").and_then(|r| r.split_once("` at "))
        else {
            return;
        };
        let key = (op.to_string(), site.to_string());
        if checked {
            c.checked_in_loops.insert(key);
        } else {
            c.unchecked.insert(key);
        }
    }

    fn stmt_in(&mut self, s: &Stmt) {
        if let (Stmt::Line(id), Some(data)) = (s, self.be.hot_line) {
            let gv = self.be.module.declare_data_in_func(data, self.b.func);
            let at = self.b.ins().symbol_value(I, gv);
            let line = self.b.ins().iconst(I, *id as i64);
            self.b.ins().store(self.line_flags, line, at, 0);
        }
        if let Stmt::Line(_) | Stmt::Reached(_) = s {
            return;
        }
        let changes = unique::changes(self.program, s);
        // `i = i + 1` reads `i` before changing it, so what is known of it holds for that read. A loop
        // is different: a later round reads what an earlier one left.
        let ranges =
            (!matches!(s, Stmt::While(..) | Stmt::For(..) | Stmt::ForEach { .. })).then(|| self.known.ranges.clone());
        let carried = self.carried(s);
        self.known.forget(&changes);
        if let Some(ranges) = ranges {
            self.known.ranges = ranges;
        }
        self.emit(s);
        // Each branch of an `if` kept what it knows of how short of an end its locals are as it
        // gave them values, and the two met after it: that holds of the locals it changed too. Not
        // of a counted step: it may be a select whose branch was never walked, and `carried` has it.
        let walked = match s {
            Stmt::If(_, t, e) => !(e.is_empty() && counted_step(t).is_some()),
            _ => false,
        };
        let kept = walked.then(|| (self.known.short_of.clone(), self.known.below.clone()));
        self.known.forget(&changes);
        if let Some((short_of, below)) = kept {
            (self.known.short_of, self.known.below) = (short_of, below);
        }
        for (k, c) in carried.short {
            let at = self.known.short_of.entry(k).or_insert(c);
            *at = (*at).max(c);
        }
        self.known.below.extend(carried.below);
        for (m, r) in carried.ranges {
            let was = self.known.ranges.get(&m).copied().unwrap_or(range::ANY);
            self.known.ranges.insert(m, range::narrow(was, r));
        }
        if let Stmt::Let(l, e) = s {
            if unique::is_fresh(e, &self.be.fresh) {
                self.known.unique.insert((*l, 0));
            }
            if let ExprKind::Builtin(Builtin::Len, len_args) = &e.kind {
                if let Some(key) = unique::key_of(self.program, &len_args[0]) {
                    self.known.lengths.insert(*l, key);
                }
            }
        }
        if let Stmt::Assign(l, path, e, _) = s {
            if path.is_empty() && unique::is_fresh(e, &self.be.fresh) {
                self.known.unique.insert((*l, 0));
            }
        }
    }

    /// The arrays to give one owner before loop `s` with this `body`: those it is sure to write and
    /// nothing in it shares or replaces.
    fn owned_by_loop(&self, s: &Stmt, body: &[Stmt]) -> Vec<(unique::Key, Ty)> {
        let changes = unique::changes(self.program, s);
        let mut keys = unique::surely_written(self.program, &self.local_types, body);
        keys.retain(|(key, _)| !changes.touched.contains(&key.0) && !self.known.unique.contains(key));
        keys
    }

    /// The arrays loop `s` writes under a test it never changes, with that test (see
    /// `unique::written_when`), less those it already gives one owner.
    fn owned_when_loop<'e>(
        &self,
        s: &Stmt,
        body: &'e [Stmt],
        sure: &[(unique::Key, Ty)],
    ) -> Vec<(&'e Expr, Vec<(unique::Key, Ty)>)> {
        let changes = unique::changes(self.program, s);
        let mut found = unique::written_when(self.program, &self.local_types, body, &changes.touched);
        for (_, keys) in found.iter_mut() {
            keys.retain(|(key, _)| {
                !changes.touched.contains(&key.0)
                    && !self.known.unique.contains(key)
                    && !sure.iter().any(|(k, _)| k == key)
            });
        }
        found.retain(|(_, keys)| !keys.is_empty());
        found
    }

    /// For each test, gives its arrays one owner when the loop is going to run (`runs`) and the test
    /// holds; the loop's `if` of that test then knows it (`owned_when`), until `done_when`.
    fn own_when_before_loop(&mut self, when: &[(&Expr, Vec<(unique::Key, Ty)>)], runs: Value) {
        let (first, go) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(runs, first, &[], go, &[]);
        self.b.switch_to_block(first);
        self.b.seal_block(first);
        let known = self.known.clone();
        for (c, keys) in when {
            let holds = self.expr(c)[0];
            self.known = known.clone();
            let (yes, next) = (self.b.create_block(), self.b.create_block());
            self.b.ins().brif(holds, yes, &[], next, &[]);
            self.b.switch_to_block(yes);
            self.b.seal_block(yes);
            for ((l, start), ty) in keys {
                self.own(&Loc::Vars(*l, *start, ty.clone()));
            }
            self.b.ins().jump(next, &[]);
            self.b.switch_to_block(next);
            self.b.seal_block(next);
        }
        self.known = known;
        self.b.ins().jump(go, &[]);
        self.b.switch_to_block(go);
        self.b.seal_block(go);
        for (c, keys) in when {
            self.owned_when.push((*c as *const Expr, keys.iter().map(|(k, _)| *k).collect()));
        }
    }

    fn done_when(&mut self, when: &[(&Expr, Vec<(unique::Key, Ty)>)]) {
        let n = self.owned_when.len() - when.len();
        self.owned_when.truncate(n);
    }

    /// Gives `keys` one owner if the loop is going to run, which `runs` says; the loop knows it.
    fn own_before_loop(&mut self, keys: Vec<(unique::Key, Ty)>, runs: Value) {
        let (first, go) = (self.b.create_block(), self.b.create_block());
        self.b.ins().brif(runs, first, &[], go, &[]);
        self.b.switch_to_block(first);
        self.b.seal_block(first);
        for ((l, start), ty) in keys {
            self.own(&Loc::Vars(l, start, ty));
            self.known.unique.insert((l, start));
        }
        self.b.ins().jump(go, &[]);
        self.b.switch_to_block(go);
        self.b.seal_block(go);
    }

    /// What holds for the body of `for l in start..end`: a counter from a number not below 0 stays
    /// so; ending at an array's length, it is a good index of that array throughout.
    fn counter_facts(&mut self, s: &Stmt) {
        let Stmt::For(l, start, end, body) = s else { unreachable!() };
        let ExprKind::Int(from) = start.kind else { return };
        let mut in_body = unique::Changes::default();
        for b in body {
            in_body.merge(unique::changes(self.program, b));
        }
        if from < 0 || in_body.touched.contains(l) {
            return;
        }
        self.known.counters.insert(*l);
        // Its end read for the last time is still the number the loop stops at.
        if let Some(n) = unique::local_of(end) {
            if !in_body.touched.contains(&n) {
                self.known.below.insert((*l, n));
            }
        }
        let key = match &end.kind {
            ExprKind::Builtin(Builtin::Len, len_args) => unique::key_of(self.program, &len_args[0]),
            ExprKind::Local(n) => self.known.lengths.get(n).copied(),
            _ => None,
        };
        if let Some(key) = key {
            if !in_body.touched.contains(&key.0) && !in_body.shrunk.contains(&key.0) {
                self.known.in_bounds.insert((key, *l));
            }
        }
    }

    fn emit(&mut self, s: &Stmt) {
        let branches = matches!(s, Stmt::If(..) | Stmt::Match { .. });
        self.in_if += u32::from(branches);
        self.emit_one(s);
        self.in_if -= u32::from(branches);
    }

    fn emit_one(&mut self, s: &Stmt) {
        match s {
            Stmt::Let(l, e) if self.views.contains(l) => {
                let arr = self.split_views(e);
                self.store_local(*l, 0, &[arr]);
            }
            // The same value as an earlier copy of the loop worked out: taken, not worked out again.
            // The first copy to reach it works it out, so a panic comes where it came before.
            Stmt::Let(l, e) if self.once_for(s).is_some() => {
                let (have, value) = self.once_for(s).unwrap();
                let (work, take, join) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                let done = self.b.use_var(have);
                self.b.ins().brif(done, take, &[], work, &[]);
                self.b.switch_to_block(work);
                self.b.seal_block(work);
                let v = self.expr(e)[0];
                self.b.def_var(value, v);
                let one = self.b.ins().iconst(types::I8, 1);
                self.b.def_var(have, one);
                self.b.ins().jump(join, &[]);
                self.b.switch_to_block(take);
                self.b.seal_block(take);
                self.b.ins().jump(join, &[]);
                self.b.switch_to_block(join);
                self.b.seal_block(join);
                let v = self.b.use_var(value);
                self.store_local(*l, 0, &[v]);
            }
            Stmt::Let(l, e) => {
                let vals = self.expr(e);
                if self.fresh_lets.contains(l) {
                    self.store_fresh(*l, &vals);
                } else {
                    self.store_local(*l, 0, &vals);
                }
            }
            // `s = s + a + b`: appended in place (see ir::append_parts); each append consumes the
            // local's reference and gives back the text's new one.
            Stmt::Assign(l, path, e, _) if path.is_empty() && append_parts(*l, e).is_some() => {
                let var = self.vars[*l][0];
                for part in append_parts(*l, e).unwrap() {
                    // Nothing in a part reads the local (see append_parts), so each piece of an
                    // interpolation can go onto its end as it is made.
                    let pieces = match &part.kind {
                        ExprKind::Interp(pieces) => pieces.iter().collect(),
                        _ => vec![part],
                    };
                    for piece in pieces {
                        let cur = self.b.use_var(var);
                        let next = self.append_piece(cur, piece);
                        self.b.def_var(var, next);
                        self.refresh_held((*l, 0));
                    }
                }
            }
            Stmt::Assign(l, path, e, _) => {
                let vals = self.expr(e);
                let indices = self.indices(path);
                let loc = self.locate(*l, path, &indices);
                self.write(loc, &vals);
            }
            Stmt::Expr(e) => {
                let vals = self.expr(e);
                let lay = self.layout(&e.ty);
                self.release(&lay, &vals);
            }
            // `if c { n = n + k; }`: n + (c ? k : 0), with no branch on `c`, which a count over
            // data nothing predicts (a filter's `count`) mispredicts half the time; `n - k`
            // likewise (a merge's step back). Adding or taking 0 never overflows, so the check
            // fails exactly when the branch's would.
            Stmt::If(c, t, e) if e.is_empty() && counted_step(t).is_some() => {
                let (n, add) = counted_step(t).unwrap();
                let ExprKind::IArith { op, l, r, overflow, .. } = &add.kind else { unreachable!("a sum") };
                let ExprKind::Int(k) = r.kind else { unreachable!("a number") };
                let holds = self.expr(c)[0];
                let (k, zero) = (self.b.ins().iconst(I, k), self.b.ins().iconst(I, 0));
                let step = self.b.ins().select(holds, k, zero);
                let was = self.use_local(n)[0];
                let up = *op == IOp::Add;
                let sum = if up { self.b.ins().iadd(was, step) } else { self.b.ins().isub(was, step) };
                if self.surely_fits(*op, l, r) {
                    self.note_check(add, false);
                } else {
                    self.note_check(add, true);
                    let cc = if up { IntCC::SignedLessThan } else { IntCC::SignedGreaterThan };
                    let wrapped = self.b.ins().icmp(cc, sum, was);
                    self.panic_if(wrapped, overflow);
                }
                self.b.def_var(self.vars[n][0], sum);
            }
            Stmt::If(c, t, e) => {
                let then_b = self.b.create_block();
                let else_b = self.b.create_block();
                let merge = self.b.create_block();
                self.branch_on(c, then_b, else_b);
                let known = self.known.clone();
                self.b.switch_to_block(then_b);
                self.b.seal_block(then_b);
                self.learn_test(c, true);
                // A test whose arrays were given one owner before the loop: here it holds.
                let owned: Vec<unique::Key> = self
                    .owned_when
                    .iter()
                    .filter(|(at, _)| std::ptr::eq(*at, c))
                    .flat_map(|(_, keys)| keys.iter().copied())
                    .collect();
                self.known.unique.extend(owned);
                self.block(t);
                self.b.ins().jump(merge, &[]);
                let after_then = std::mem::replace(&mut self.known, known);
                self.b.switch_to_block(else_b);
                self.b.seal_block(else_b);
                self.learn_test(c, false);
                self.block(e);
                self.b.ins().jump(merge, &[]);
                self.b.switch_to_block(merge);
                self.b.seal_block(merge);
                // A block that ends by leaving says nothing about what follows the `if`.
                if unique::leaves(e) {
                    self.known = after_then;
                } else if !unique::leaves(t) {
                    self.known.meet(&after_then);
                }
            }
            Stmt::While(c, body) => {
                // What the loop's body or condition learns need not hold when they have not run.
                let known = self.known.clone();
                let keys = if unique::repeats(c) { self.owned_by_loop(s, body) } else { Vec::new() };
                let when = if unique::repeats(c) { self.owned_when_loop(s, body, &keys) } else { Vec::new() };
                if !keys.is_empty() || !when.is_empty() {
                    let runs = self.expr(c)[0];
                    // What that evaluation learned is about this moment, not each round's.
                    self.known = known.clone();
                    if !when.is_empty() {
                        self.own_when_before_loop(&when, runs);
                    }
                    if !keys.is_empty() {
                        self.own_before_loop(keys, runs);
                    }
                }
                let plan = if self.be.c.is_some() {
                    unique::counted_while(self.program, &self.local_types, c, body).filter(|p| !p.accesses.is_empty())
                } else {
                    None
                };
                match plan {
                    Some(p) => self.counted_while_or_checked(c, body, &p),
                    None => self.while_loop(c, body),
                }
                self.done_when(&when);
                self.known = known;
            }
            Stmt::For(l, start, end, body) => {
                let s0 = self.expr(start)[0];
                let e0 = self.expr(end)[0];
                let limit = self.b.declare_var(I);
                self.b.def_var(limit, e0);
                let known = self.known.clone();
                let keys = self.owned_by_loop(s, body);
                let when = self.owned_when_loop(s, body, &keys);
                if !keys.is_empty() || !when.is_empty() {
                    let runs = self.b.ins().icmp(IntCC::SignedLessThan, s0, e0);
                    if !when.is_empty() {
                        self.own_when_before_loop(&when, runs);
                    }
                    if !keys.is_empty() {
                        self.own_before_loop(keys, runs);
                    }
                }
                let rounds = self.b.ins().isub(e0, s0);
                self.reserve_pushes(*l, body, rounds);
                self.counter_facts(s);
                let plan = if self.be.c.is_some() {
                    unique::clearable(self.program, &self.local_types, *l, body)
                } else {
                    Vec::new()
                };
                let small = &self.be.small;
                let calls = if self.be.c.is_some() {
                    unique::small_calls(self.program, *l, body, &|f| small.contains_key(&f))
                } else {
                    Vec::new()
                };
                if plan.is_empty() && calls.is_empty() {
                    self.counted_loop(s0, limit, body, |g, i| {
                        g.b.def_var(g.vars[*l][0], i);
                    });
                } else {
                    self.cleared_or_checked(*l, s0, limit, body, &plan, &calls);
                }
                self.done_when(&when);
                self.known = known;
            }
            Stmt::ForEach { var, held, iter, body } if split_by_literal(iter).is_some() => {
                let (text, sep) = split_by_literal(iter).unwrap();
                self.split_loop(*var, *held, text, sep, body);
            }
            // A few constants with a short body: the body once for each, the variable a constant
            // (Rust unrolls `for dr in [-1, 0, 1]`, so a neighbour count folds each offset in).
            Stmt::ForEach { var, held, iter, body } if written_out(iter, body) => {
                let (len, bytes) = constant_elements(iter).unwrap();
                let Ty::Array(elem) = &iter.ty else { unreachable!("for over {:?}", iter.ty) };
                let id = self.be.constant_array(self.program, elem, len, &bytes);
                let arr = self.data_ptr(id);
                self.store_local(*held, 0, &[arr]);
                let size = elem_bytes(self.program, elem) as usize;
                let exit = self.b.create_block();
                // A `continue` reaches the next copy from inside this one, so each copy starts
                // from what was known before the loop, which nothing in it changes.
                let start = self.known.clone();
                let (outer_once, outer_reads) = (self.once.clone(), self.once_reads.clone());
                for (st, reads) in same_in_every_copy(self.program, *var, body) {
                    // A loop around this one already shares it more widely.
                    if self.once_reads.contains_key(&(st as *const Stmt)) {
                        continue;
                    }
                    // One flag and value for each choice of the constants it reads.
                    let mut combos: Vec<Vec<u64>> = vec![Vec::new()];
                    for (_, values) in &reads {
                        combos = combos
                            .iter()
                            .flat_map(|c| values.iter().map(move |v| [c.clone(), vec![*v]].concat()))
                            .collect();
                    }
                    let Stmt::Let(l, _) = st else { unreachable!("a let") };
                    let ty = self.layouts[*l][0].ty;
                    for combo in combos {
                        let have = self.b.declare_var(types::I8);
                        let zero = self.b.ins().iconst(types::I8, 0);
                        self.b.def_var(have, zero);
                        let value = self.b.declare_var(ty);
                        let blank =
                            if ty == types::F64 { self.b.ins().f64const(0.0) } else { self.b.ins().iconst(ty, 0) };
                        self.b.def_var(value, blank);
                        self.once.insert((st as *const Stmt, combo), (have, value));
                    }
                    self.once_reads.insert(st as *const Stmt, reads.into_iter().map(|(v, _)| v).collect());
                    if let Some(c) = self.be.c.as_mut() {
                        c.once_lets += 1;
                    }
                }
                for k in 0..len {
                    let raw = &bytes[k * size..(k + 1) * size];
                    let v = match **elem {
                        Ty::Bool => self.b.ins().iconst(types::I8, raw[0] as i64),
                        Ty::F64(_) => self.b.ins().f64const(f64::from_le_bytes(raw.try_into().unwrap())),
                        _ => self.b.ins().iconst(I, i64::from_le_bytes(raw.try_into().unwrap())),
                    };
                    self.known = start.clone();
                    self.store_local(*var, 0, &[v]);
                    if **elem == Ty::I64 {
                        let n = i64::from_le_bytes(raw.try_into().unwrap()) as i128;
                        self.known.ranges.insert(*var, (n, n));
                    }
                    let next = self.b.create_block();
                    let mut word = [0u8; 8];
                    word[..size].copy_from_slice(raw);
                    self.written.push((*var, u64::from_le_bytes(word)));
                    self.loops.push((next, exit));
                    self.loop_ifs.push(self.in_if);
                    self.block(body);
                    self.loop_ifs.pop();
                    self.loops.pop();
                    self.written.pop();
                    self.b.ins().jump(next, &[]);
                    self.b.switch_to_block(next);
                    self.b.seal_block(next);
                }
                self.b.ins().jump(exit, &[]);
                self.b.switch_to_block(exit);
                self.b.seal_block(exit);
                self.known = start;
                self.once = outer_once;
                self.once_reads = outer_reads;
            }
            Stmt::ForEach { var, held, iter, body } => {
                // A literal of constants is only read here: one static array, made once.
                let arr = match (constant_elements(iter), &iter.ty) {
                    (Some((len, bytes)), Ty::Array(elem)) => {
                        let id = self.be.constant_array(self.program, elem, len, &bytes);
                        vec![self.data_ptr(id)]
                    }
                    _ => self.expr(iter),
                };
                self.store_local(*held, 0, &arr);
                let arr = arr[0];
                let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
                let limit = self.b.declare_var(I);
                self.b.def_var(limit, len);
                self.reserve_pushes(*var, body, len);
                let zero = self.b.ins().iconst(I, 0);
                let Ty::Array(elem) = &iter.ty else { unreachable!("for over {:?}", iter.ty) };
                let elem = (**elem).clone();
                let held = *held;
                let var = *var;
                let known = self.known.clone();
                let keys = self.owned_by_loop(s, body);
                let when = self.owned_when_loop(s, body, &keys);
                if !keys.is_empty() || !when.is_empty() {
                    let runs = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, len, 0);
                    if !when.is_empty() {
                        self.own_when_before_loop(&when, runs);
                    }
                    if !keys.is_empty() {
                        self.own_before_loop(keys, runs);
                    }
                }
                self.counted_loop(zero, limit, body, |g, i| {
                    // The snapshot in `held` is never written, so i < len is still in bounds.
                    let arr = g.b.use_var(g.vars[held][0]);
                    let data = g.b.ins().load(I, g.header, arr, ARR_DATA);
                    let size = elem_bytes(g.program, &elem);
                    let offset = g.b.ins().imul_imm_s(i, size);
                    let addr = g.b.ins().iadd(data, offset);
                    let lay = g.layout(&elem);
                    let vals = g.load(addr, &lay);
                    // An array nothing else holds hands its elements out, so they stay unshared.
                    if lay.iter().any(|s| s.heap) {
                        let rc = g.b.ins().load(I, g.counts, arr, OBJ_RC);
                        let alone = g.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
                        let (take, share, go) = (g.b.create_block(), g.b.create_block(), g.b.create_block());
                        g.b.ins().brif(alone, take, &[], share, &[]);
                        g.b.switch_to_block(take);
                        g.b.seal_block(take);
                        let mut left = vals.clone();
                        for (k, s) in lay.iter().enumerate() {
                            if s.heap {
                                left[k] = g.zero(*s);
                            }
                        }
                        g.store(addr, &left);
                        g.b.ins().jump(go, &[]);
                        g.b.switch_to_block(share);
                        g.b.seal_block(share);
                        g.retain(&lay, &vals);
                        g.b.ins().jump(go, &[]);
                        g.b.switch_to_block(go);
                        g.b.seal_block(go);
                    }
                    g.store_local(var, 0, &vals);
                });
                self.done_when(&when);
                self.known = known;
            }
            Stmt::Match { held, scrutinee, arms } => {
                let vals = self.expr(scrutinee);
                self.store_local(*held, 0, &vals);
                let Ty::Enum(eid) = scrutinee.ty else { unreachable!("match on {:?}", scrutinee.ty) };
                let tag = self.b.use_var(self.vars[*held][0]);
                let merge = self.b.create_block();
                let known = self.known.clone();
                let mut after_arms: Option<unique::Known> = None;
                let variant_count = self.program.enums[eid].variants.len();
                if variant_count >= JUMP_TABLE_VARIANTS {
                    // One block per variant, from the table: it binds the variant's fields and goes
                    // to the body of its arm.
                    let entries: Vec<Block> = (0..variant_count).map(|_| self.b.create_block()).collect();
                    let missing = self.b.create_block();
                    let bits = self.b.func.dfg.value_type(tag).bits();
                    let index = match bits {
                        32 => tag,
                        b if b < 32 => self.b.ins().uextend(types::I32, tag),
                        _ => self.b.ins().ireduce(types::I32, tag),
                    };
                    let none: &[BlockArg] = &[];
                    let default = self.b.func.dfg.block_call(missing, none);
                    let calls: Vec<_> = entries.iter().map(|e| self.b.func.dfg.block_call(*e, none)).collect();
                    let table = self.b.create_jump_table(JumpTableData::new(default, &calls));
                    self.b.ins().br_table(index, table);
                    for e in &entries {
                        self.b.seal_block(*e);
                    }
                    self.b.switch_to_block(missing);
                    self.b.seal_block(missing);
                    self.b.ins().trap(TrapCode::user(1).unwrap());
                    let mut filled = vec![false; variant_count];
                    for arm in arms {
                        self.known = known.clone();
                        let body = self.b.create_block();
                        for (v, binds) in arm.variants() {
                            filled[v] = true;
                            self.b.switch_to_block(entries[v]);
                            self.bind_fields(*held, eid, v, &binds);
                            self.b.ins().jump(body, &[]);
                        }
                        self.b.switch_to_block(body);
                        self.b.seal_block(body);
                        self.block(&arm.body);
                        self.b.ins().jump(merge, &[]);
                        let mut here = std::mem::take(&mut self.known);
                        if !unique::leaves(&arm.body) {
                            if let Some(before) = &after_arms {
                                here.meet(before);
                            }
                            after_arms = Some(here);
                        }
                    }
                    // A match lists every variant, so none is left; were one left, it would trap.
                    for (v, done) in filled.iter().enumerate() {
                        if !done {
                            self.b.switch_to_block(entries[v]);
                            self.b.ins().trap(TrapCode::user(1).unwrap());
                        }
                    }
                    self.known = after_arms.unwrap_or(known);
                    self.b.switch_to_block(merge);
                    self.b.seal_block(merge);
                    return;
                }
                for (k, arm) in arms.iter().enumerate() {
                    self.known = known.clone();
                    let last = k + 1 == arms.len();
                    let next = if last { None } else { Some(self.b.create_block()) };
                    let variants = arm.variants();
                    if arm.bindings.is_empty() || variants.len() == 1 {
                        if let Some(next) = next {
                            let this = self.b.create_block();
                            for (v, _) in &arm.also {
                                let other = self.b.create_block();
                                let hit = self.b.ins().icmp_imm_s(IntCC::Equal, tag, *v as i64);
                                self.b.ins().brif(hit, this, &[], other, &[]);
                                self.b.switch_to_block(other);
                                self.b.seal_block(other);
                            }
                            let hit = self.b.ins().icmp_imm_s(IntCC::Equal, tag, arm.variant as i64);
                            self.b.ins().brif(hit, this, &[], next, &[]);
                            self.b.switch_to_block(this);
                            self.b.seal_block(this);
                        }
                        self.bind_fields(*held, eid, arm.variant, &arm.bindings);
                    } else {
                        // Each variant keeps the fields it binds in its own place: bind them in a
                        // block of its own, then run the one body.
                        let body = self.b.create_block();
                        for (j, (v, binds)) in variants.iter().enumerate() {
                            let final_one = j + 1 == variants.len();
                            if final_one && last {
                                self.bind_fields(*held, eid, *v, binds);
                                self.b.ins().jump(body, &[]);
                                continue;
                            }
                            let here = self.b.create_block();
                            let miss = match next {
                                Some(next) if final_one => next,
                                _ => self.b.create_block(),
                            };
                            let hit = self.b.ins().icmp_imm_s(IntCC::Equal, tag, *v as i64);
                            self.b.ins().brif(hit, here, &[], miss, &[]);
                            self.b.switch_to_block(here);
                            self.b.seal_block(here);
                            self.bind_fields(*held, eid, *v, binds);
                            self.b.ins().jump(body, &[]);
                            if !final_one {
                                self.b.switch_to_block(miss);
                                self.b.seal_block(miss);
                            }
                        }
                        self.b.switch_to_block(body);
                        self.b.seal_block(body);
                    }
                    self.block(&arm.body);
                    self.b.ins().jump(merge, &[]);
                    let mut here = std::mem::take(&mut self.known);
                    if !unique::leaves(&arm.body) {
                        if let Some(before) = &after_arms {
                            here.meet(before);
                        }
                        after_arms = Some(here);
                    }
                    if let Some(next) = next {
                        self.b.switch_to_block(next);
                        self.b.seal_block(next);
                    }
                }
                self.known = after_arms.unwrap_or(known);
                self.b.switch_to_block(merge);
                self.b.seal_block(merge);
            }
            Stmt::Return(v) => {
                match (self.summing.clone(), v) {
                    (Some(s), Some(e)) => self.summed_return(s, e),
                    _ => {
                        let vals = match v {
                            Some(e) => self.expr(e),
                            None => Vec::new(),
                        };
                        self.b.ins().jump(self.exit, &args(&vals));
                    }
                }
                self.dead_block();
            }
            Stmt::Break => {
                let (_, brk) = *self.loops.last().unwrap();
                self.b.ins().jump(brk, &[]);
                self.dead_block();
            }
            Stmt::Continue => {
                let (cont, _) = *self.loops.last().unwrap();
                self.b.ins().jump(cont, &[]);
                self.dead_block();
            }
            // Coverage and lines are measured in the interpreter.
            Stmt::Reached(_) | Stmt::Line(_) => {}
            // Left null, as a move leaves it: the function's exit releases every local.
            Stmt::Drop(l) if self.borrowed_here.contains(l) => {}
            Stmt::Drop(l) => {
                self.known.unique.retain(|(local, _)| local != l);
                self.release_local(*l);
                for (k, s) in self.layouts[*l].clone().into_iter().enumerate() {
                    if s.heap {
                        let z = self.zero(s);
                        self.b.def_var(self.vars[*l][k], z);
                    }
                }
            }
        }
    }

    /// `for i in start..limit` with `bind` run at the top of each iteration.
    fn counted_loop(&mut self, start: Value, limit: Variable, body: &[Stmt], bind: impl FnOnce(&mut Self, Value)) {
        let counter = self.b.declare_var(I);
        self.b.def_var(counter, start);
        let header = self.b.create_block();
        let body_b = self.b.create_block();
        let step = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(header, &[]);
        self.b.switch_to_block(header);
        let i = self.b.use_var(counter);
        let lim = self.b.use_var(limit);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, i, lim);
        self.b.ins().brif(more, body_b, &[], exit, &[]);
        self.b.switch_to_block(body_b);
        self.b.seal_block(body_b);
        let i = self.b.use_var(counter);
        bind(self, i);
        self.loops.push((step, exit));
        self.loop_ifs.push(self.in_if);
        self.block(body);
        self.loop_ifs.pop();
        self.loops.pop();
        self.b.ins().jump(step, &[]);
        self.b.switch_to_block(step);
        self.b.seal_block(step);
        // i < limit <= i64::MAX, so this cannot overflow.
        let i = self.b.use_var(counter);
        let next = self.b.ins().iadd_imm_s(i, 1);
        self.b.def_var(counter, next);
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);
        self.b.switch_to_block(exit);
        self.b.seal_block(exit);
    }

    /// Goes on when `ok`, and otherwise to `other`.
    fn require(&mut self, ok: Value, other: Block) {
        let next = self.b.create_block();
        self.b.ins().brif(ok, next, &[], other, &[]);
        self.b.switch_to_block(next);
        self.b.seal_block(next);
    }

    /// `e`, a straight line in `counter`, with the counter at `at`; each overflow is added to `bad`.
    fn at_round(&mut self, e: &Expr, counter: LocalId, at: Value, bad: &mut Value) -> Value {
        match &e.kind {
            ExprKind::Local(l) if *l == counter => at,
            ExprKind::IArith { op, l, r, .. } => {
                let a = self.at_round(l, counter, at, bad);
                let c = self.at_round(r, counter, at, bad);
                let (v, of) = match op {
                    IOp::Add => self.b.ins().sadd_overflow(a, c),
                    IOp::Sub => self.b.ins().ssub_overflow(a, c),
                    IOp::Mul => self.b.ins().smul_overflow(a, c),
                    _ => unreachable!("not a straight line"),
                };
                *bad = self.b.ins().bor(*bad, of);
                v
            }
            _ => self.expr(e)[0],
        }
    }

    fn while_loop(&mut self, c: &Expr, body: &[Stmt]) {
        let header = self.b.create_block();
        let body_b = self.b.create_block();
        let exit = self.b.create_block();
        self.b.ins().jump(header, &[]);
        self.b.switch_to_block(header);
        self.branch_on(c, body_b, exit);
        self.b.switch_to_block(body_b);
        self.b.seal_block(body_b);
        self.learn_test(c, true);
        self.loops.push((header, exit));
        self.loop_ifs.push(self.in_if);
        self.block(body);
        self.loop_ifs.pop();
        self.loops.pop();
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);
        self.b.switch_to_block(exit);
        self.b.seal_block(exit);
    }

    /// `for piece in text.split(sep)`, `sep` a literal: each piece is made as its round starts, not
    /// all of them before the first (an array of a million lines made and let go of, and the
    /// lines made far from where the next round's go). `held`, which would hold the pieces, holds
    /// the text instead: a change to the text's local in the body copies it, as it would have
    /// left the pieces, and `held` is let go of after the loop, or on a `return`, as ever.
    fn split_loop(&mut self, var: LocalId, held: LocalId, text: &Expr, sep: &str, body: &[Stmt]) {
        let t = self.expr(text)[0];
        let slot = self.vars[held][0];
        let old = self.b.use_var(slot);
        self.release_one(old);
        self.b.def_var(slot, t);
        let sep_obj = self.str_obj(sep);
        let pos = self.b.declare_var(I);
        let zero = self.b.ins().iconst(I, 0);
        self.b.def_var(pos, zero);
        // A line only measured, parsed or split into views is no text of its own: the round keeps
        // where it lies in the text `held` holds.
        let viewed = line_view_only(var, body);
        let (piece_from, piece_to) = (self.b.declare_var(I), self.b.declare_var(I));
        if viewed {
            self.b.def_var(piece_from, zero);
            self.b.def_var(piece_to, zero);
            self.line_views.insert(var, (held, piece_from, piece_to));
        }
        let known = self.known.clone();
        let (header, more, body_b, exit) =
            (self.b.create_block(), self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.ins().jump(header, &[]);
        self.b.switch_to_block(header);
        let from = self.b.use_var(pos);
        let done = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, from, 0);
        self.b.ins().brif(done, exit, &[], more, &[]);
        self.b.switch_to_block(more);
        self.b.seal_block(more);
        let t = self.b.use_var(slot);
        let at = self.call_rt("anvil_split_find", &[t, sep_obj, from]).unwrap();
        let len = self.b.ins().load(I, self.header, t, OBJ_LEN);
        let none = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, at, 0);
        let end = self.b.ins().select(none, len, at);
        let piece = if viewed {
            self.b.def_var(piece_from, from);
            self.b.def_var(piece_to, end);
            self.b.ins().iconst(I, 0)
        } else {
            self.call_rt("anvil_str_piece", &[t, from, end]).unwrap()
        };
        let after = self.b.ins().iadd_imm_s(at, sep.len() as i64);
        let last = self.b.ins().iconst(I, -1);
        let next = self.b.ins().select(none, last, after);
        self.b.def_var(pos, next);
        self.store_local(var, 0, &[piece]);
        self.b.ins().jump(body_b, &[]);
        self.b.switch_to_block(body_b);
        self.b.seal_block(body_b);
        self.loops.push((header, exit));
        self.loop_ifs.push(self.in_if);
        self.block(body);
        self.loop_ifs.pop();
        self.loops.pop();
        self.line_views.remove(&var);
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);
        self.b.switch_to_block(exit);
        self.b.seal_block(exit);
        self.known = known;
    }

    /// The text, start and end of a line view `e` reads (`Local` or `Move` of a split loop's
    /// variable that made no text), if it reads one.
    fn line_view(&mut self, e: &Expr) -> Option<(Value, Value, Value)> {
        let (ExprKind::Local(l) | ExprKind::Move(l)) = e.kind else { return None };
        let (held, from, to) = *self.line_views.get(&l)?;
        let text = self.b.use_var(self.vars[held][0]);
        Some((text, self.b.use_var(from), self.b.use_var(to)))
    }

    /// Room for `rounds` more elements in an array the loop's body pushes onto once a round, made
    /// before the loop: it grows once instead of doubling its way there, copying as it goes (5
    /// million pushes of numbers: 40 MB copied and as much fresh memory touched). Only when every
    /// round surely runs and pushes, so the room made is room the loop fills; the runtime makes
    /// none for an array others hold. `counter` is the loop's own variable, never the array.
    fn reserve_pushes(&mut self, counter: LocalId, body: &[Stmt], rounds: Value) {
        if leaves_round(body, false) {
            return;
        }
        let mut pushed: Vec<LocalId> = Vec::new();
        for st in body {
            if let Stmt::Expr(Expr { kind: ExprKind::Push { local, path, .. }, .. }) = st {
                if path.is_empty() && *local != counter {
                    pushed.push(*local);
                }
            }
        }
        pushed.sort();
        pushed.dedup();
        for l in pushed {
            // The local's reference goes to the runtime, which hands back the array to push to.
            let arr = self.use_local(l)[0];
            let room = self.call_rt("anvil_arr_reserve", &[arr, rounds]).unwrap();
            self.b.def_var(self.vars[l][0], room);
            if let Some(push) = unique::sole_push(body, l) {
                self.fast_push(push, room, rounds);
            }
        }
    }

    /// For a push that is its loop's only use of its array, once before the loop: whether the
    /// array the runtime made ready is there, owned once, with room for every round. If so, each
    /// round's push writes at a length kept in a variable and stores the next one, never reading
    /// it back; read back, the length waits on the store before it each round, as a C compiler
    /// cannot tell the element written is not it (a pipeline whose rounds wait on fresh memory
    /// showed no gain from this alone).
    fn fast_push(&mut self, push: &Expr, arr: Value, rounds: Value) {
        let (look, join) = (self.b.create_block(), self.b.create_block());
        let ok_in = self.b.append_block_param(join, types::I8);
        let len_in = self.b.append_block_param(join, I);
        let data_in = self.b.append_block_param(join, I);
        let none = self.b.ins().iconst(I, 0);
        let no = self.b.ins().iconst(types::I8, 0);
        self.b.ins().brif(arr, look, &[], join, &args(&[no, none, none]));
        self.b.switch_to_block(look);
        self.b.seal_block(look);
        let rc = self.b.ins().load(I, self.header, arr, OBJ_RC);
        let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
        let cap = self.b.ins().load(I, self.header, arr, ARR_CAP);
        let data = self.b.ins().load(I, self.header, arr, ARR_DATA);
        let once = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
        // Unsigned: rounds below 0 (none, or more than 2^63, worked out wrapping) are never room.
        let room = self.b.ins().isub(cap, len);
        let enough = self.b.ins().icmp(IntCC::UnsignedGreaterThanOrEqual, room, rounds);
        let ok = self.b.ins().band(once, enough);
        self.b.ins().jump(join, &args(&[ok, len, data]));
        self.b.switch_to_block(join);
        self.b.seal_block(join);
        let vars = (self.b.declare_var(types::I8), self.b.declare_var(I), self.b.declare_var(I));
        self.b.def_var(vars.0, ok_in);
        self.b.def_var(vars.1, len_in);
        self.b.def_var(vars.2, data_in);
        self.fast_pushes.insert(push as *const Expr, vars);
        if let Some(c) = self.be.c.as_mut() {
            c.kept_lengths += 1;
        }
    }

    /// Branches to `yes` or `no` on `c`, with `&&`, `||` and `!` as jumps and no truth value made
    /// between them: a C compiler does not always see through one (a Mandelbrot loop's
    /// `while i < 100 && zr * zr + zi * zi <= 4.0` ran 6% slower testing the value it made).
    fn branch_on(&mut self, c: &Expr, yes: Block, no: Block) {
        match &c.kind {
            ExprKind::And(l, r) | ExprKind::Or(l, r) => {
                let rhs = self.b.create_block();
                if matches!(c.kind, ExprKind::And(..)) {
                    self.branch_on(l, rhs, no);
                } else {
                    self.branch_on(l, yes, rhs);
                }
                self.b.switch_to_block(rhs);
                self.b.seal_block(rhs);
                // As when it makes a value: the right side runs only some of the time.
                self.branching += 1;
                self.branch_on(r, yes, no);
                self.branching -= 1;
            }
            ExprKind::Not(x) => self.branch_on(x, no, yes),
            _ => {
                let v = self.expr(c)[0];
                self.b.ins().brif(v, yes, &[], no, &[]);
            }
        }
    }

    /// `while_loop`, cleared if a test now shows nothing could fail (see `cleared_or_checked`).
    fn counted_while_or_checked(&mut self, c: &Expr, body: &[Stmt], p: &unique::CountedWhile) {
        let (checked, done) = (self.b.create_block(), self.b.create_block());
        let first = self.b.use_var(self.vars[p.counter][0]);
        let mut bad = self.b.ins().iconst(types::I8, 0);
        let limit = self.at_round(p.limit, p.counter, first, &mut bad);
        let fine = self.b.ins().icmp_imm_s(IntCC::Equal, bad, 0);
        self.require(fine, checked);
        let runs = self.b.ins().icmp(IntCC::SignedLessThan, first, limit);
        self.require(runs, checked);
        // The counter's last value: below the limit, a whole number of steps from the first.
        let top = self.b.ins().iadd_imm_s(limit, -1);
        let (span, of) = self.b.ins().ssub_overflow(top, first);
        let fine = self.b.ins().icmp_imm_s(IntCC::Equal, of, 0);
        self.require(fine, checked);
        let step = self.b.ins().iconst(I, p.step);
        let rounds = self.b.ins().sdiv(span, step);
        let whole = self.b.ins().imul(rounds, step);
        let last = self.b.ins().iadd(first, whole);
        let (_, of) = self.b.ins().sadd_overflow(last, step);
        let fine = self.b.ins().icmp_imm_s(IntCC::Equal, of, 0);
        self.require(fine, checked);
        self.clear_tests(p.counter, first, last, rounds, &p.accesses, checked);
        let facts = self.known.clone();
        self.hold_cleared(&p.accesses);
        self.cleared.insert(p.advance as *const Expr);
        self.while_loop(c, body);
        self.cleared.clear();
        self.storage.clear();
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(checked);
        self.b.seal_block(checked);
        self.known = facts;
        self.while_loop(c, body);
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.seal_block(done);
    }

    /// Runs the loop with no bounds or overflow checks on `plan`'s accesses if a test now shows
    /// none could fail, and as written otherwise: a loop that would stop part way still does, at
    /// the same round, with the same message. Each index is a straight line, so if its parts and
    /// its value are fine at the first and last rounds, they are at every round between.
    fn cleared_or_checked(
        &mut self,
        l: LocalId,
        s0: Value,
        limit: Variable,
        body: &[Stmt],
        plan: &[unique::Access],
        calls: &[unique::SmallCall],
    ) {
        let (checked, done) = (self.b.create_block(), self.b.create_block());
        let e0 = self.b.use_var(limit);
        let runs = self.b.ins().icmp(IntCC::SignedLessThan, s0, e0);
        self.require(runs, checked);
        let last = self.b.ins().iadd_imm_s(e0, -1);
        // The rounds after the first, for locals that step (see `unique::steppers`).
        let rounds = if plan.iter().any(|a| a.stepper.is_some()) {
            let (rounds, of) = self.b.ins().ssub_overflow(last, s0);
            let fine = self.b.ins().icmp_imm_s(IntCC::Equal, of, 0);
            self.require(fine, checked);
            rounds
        } else {
            last
        };
        self.clear_tests(l, s0, last, rounds, plan, checked);
        self.small_tests(l, s0, last, calls, checked);
        let facts = self.known.clone();
        let direct = self.direct_small.clone();
        self.direct_small.extend(calls.iter().map(|c| c.call as *const Expr));
        self.hold_cleared(plan);
        if self.vectorizable(l, body) {
            self.vector_loop(l, s0, last, limit, body);
        } else {
            self.counted_loop(s0, limit, body, |g, i| {
                g.b.def_var(g.vars[l][0], i);
            });
        }
        self.cleared.clear();
        self.storage.clear();
        self.direct_small = direct;
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(checked);
        self.b.seal_block(checked);
        self.known = facts;
        self.counted_loop(s0, limit, body, |g, i| {
            g.b.def_var(g.vars[l][0], i);
        });
        self.b.ins().jump(done, &[]);
        self.b.switch_to_block(done);
        self.b.seal_block(done);
    }

    /// The flag and value a `let` worked out once shares in the copy being written out: by the
    /// constants of the loops inside whose variables it reads (see `same_in_every_copy`).
    fn once_for(&self, s: &Stmt) -> Option<(Variable, Variable)> {
        let reads = self.once_reads.get(&(s as *const Stmt))?;
        let mut key = Vec::new();
        for v in reads {
            key.push(self.written.iter().rev().find(|(w, _)| w == v)?.1);
        }
        self.once.get(&(s as *const Stmt, key)).copied()
    }

    /// Whether a cleared loop over `l` can run two rounds at once: each of its statements sets an
    /// element of an `[f64]` at `[base + l]` (or `[l]`), every index cleared, to `+ - * /` and
    /// negation of elements at such places and of values no round changes. An array is set once
    /// a round and read only where it is set, so no round reads what another writes, and each
    /// lane does what its round would, in the same order: the results are the same bits.
    fn vectorizable(&self, l: LocalId, body: &[Stmt]) -> bool {
        let mut written: Vec<(LocalId, &Expr)> = Vec::new();
        let mut values = Vec::new();
        for s in body {
            match s {
                // Coverage counts and lines do nothing in a release build.
                Stmt::Line(_) | Stmt::Reached(_) => {}
                Stmt::Assign(arr, path, value, _) => {
                    let [Step::Index { index, .. }] = path.as_slice() else { return false };
                    let floats = matches!(&self.local_types[*arr], Ty::Array(e) if matches!(**e, Ty::F64(_)));
                    if !floats
                        || !lane_index(index, l)
                        || !self.is_cleared(index)
                        || !self.storage.contains_key(&(*arr, 0))
                        || written.iter().any(|(a, _)| a == arr)
                    {
                        return false;
                    }
                    written.push((*arr, index));
                    values.push(value);
                }
                _ => return false,
            }
        }
        !written.is_empty() && values.iter().all(|v| self.vector_value(v, l, &written))
    }

    /// Whether `e` can be worked out for two rounds at once (see `vectorizable`).
    fn vector_value(&self, e: &Expr, l: LocalId, written: &[(LocalId, &Expr)]) -> bool {
        match &e.kind {
            ExprKind::FArith(_, a, b) => self.vector_value(a, l, written) && self.vector_value(b, l, written),
            ExprKind::FNeg(a) => self.vector_value(a, l, written),
            ExprKind::Index { base, index, .. } => {
                let ExprKind::Local(arr) = base.kind else { return false };
                let floats = matches!(&base.ty, Ty::Array(e) if matches!(**e, Ty::F64(_)));
                let same_place = written.iter().all(|(a, at)| *a != arr || same_value(at, index));
                floats
                    && lane_index(index, l)
                    && self.is_cleared(index)
                    && self.storage.contains_key(&(arr, 0))
                    && same_place
            }
            _ => matches!(e.ty, Ty::F64(_)) && settled(e, l),
        }
    }

    /// A cleared loop over `l` eight rounds at a time while eight are left, then two at a time
    /// (see `vectorizable`), then the round left over, if any, as usual. Eight at once keeps more
    /// loads on their way and pays the count once for four pairs: matmul 1.13x Rust's time with
    /// pairs alone, 0.86x with four. Each statement's four pairs are worked out before any is
    /// stored, so the loads go ahead of the stores; a later statement reads what an earlier one
    /// stored, as in a round, and no round reads what another writes.
    fn vector_loop(&mut self, l: LocalId, s0: Value, last: Value, limit: Variable, body: &[Stmt]) {
        let at = self.b.declare_var(I);
        self.b.def_var(at, s0);
        // Eight left while the counter is below `last - 6`; none if that is below the smallest.
        let six = self.b.ins().iconst(I, 6);
        let (eight_below, of) = self.b.ins().ssub_overflow(last, six);
        let least = self.b.ins().iconst(I, i64::MIN);
        let eight_below = self.b.ins().select(of, least, eight_below);
        let (head8, work8, head) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        self.b.ins().jump(head8, &[]);
        self.b.switch_to_block(head8);
        let j = self.b.use_var(at);
        let eight_left = self.b.ins().icmp(IntCC::SignedLessThan, j, eight_below);
        self.b.ins().brif(eight_left, work8, &[], head, &[]);
        self.b.switch_to_block(work8);
        self.b.seal_block(work8);
        let j = self.b.use_var(at);
        for s in body {
            if let Stmt::Assign(arr, path, value, _) = s {
                let [Step::Index { index, .. }] = path.as_slice() else { unreachable!("checked by vectorizable") };
                let Ty::Array(elem) = self.local_types[*arr].clone() else { unreachable!("an [f64]") };
                let mut out = Vec::new();
                for k in 0..4 {
                    let jk = self.b.ins().iadd_imm_s(j, 2 * k);
                    self.b.def_var(self.vars[l][0], jk);
                    let v = self.vector_expr(value);
                    let i = self.unchecked(index);
                    out.push((v, self.cleared_addr((*arr, 0), i, &elem)));
                }
                for (v, addr) in out {
                    self.b.ins().store(self.trusted, v, addr, 0);
                }
            }
        }
        let next = self.b.ins().iadd_imm_s(j, 8);
        self.b.def_var(at, next);
        self.b.ins().jump(head8, &[]);
        self.b.seal_block(head8);
        let (work, rest) = (self.b.create_block(), self.b.create_block());
        self.b.switch_to_block(head);
        let j = self.b.use_var(at);
        let two_left = self.b.ins().icmp(IntCC::SignedLessThan, j, last);
        self.b.ins().brif(two_left, work, &[], rest, &[]);
        self.b.switch_to_block(work);
        self.b.seal_block(work);
        let j = self.b.use_var(at);
        self.b.def_var(self.vars[l][0], j);
        for s in body {
            if let Stmt::Assign(arr, path, value, _) = s {
                let [Step::Index { index, .. }] = path.as_slice() else { unreachable!("checked by vectorizable") };
                let v = self.vector_expr(value);
                let i = self.unchecked(index);
                let Ty::Array(elem) = self.local_types[*arr].clone() else { unreachable!("an [f64]") };
                let addr = self.cleared_addr((*arr, 0), i, &elem);
                self.b.ins().store(self.trusted, v, addr, 0);
            }
        }
        let next = self.b.ins().iadd_imm_s(j, 2);
        self.b.def_var(at, next);
        self.b.ins().jump(head, &[]);
        self.b.seal_block(head);
        self.b.switch_to_block(rest);
        self.b.seal_block(rest);
        let from = self.b.use_var(at);
        self.counted_loop(from, limit, body, |g, i| {
            g.b.def_var(g.vars[l][0], i);
        });
    }

    /// `e` for two rounds at once, as two f64s: elements are read two at a time, and a value no
    /// round changes is the same in both.
    fn vector_expr(&mut self, e: &Expr) -> Value {
        match &e.kind {
            ExprKind::FArith(op, a, b) => {
                let (x, y) = (self.vector_expr(a), self.vector_expr(b));
                match op {
                    FOp::Add => self.b.ins().fadd(x, y),
                    FOp::Sub => self.b.ins().fsub(x, y),
                    FOp::Mul => self.b.ins().fmul(x, y),
                    FOp::Div => self.b.ins().fdiv(x, y),
                }
            }
            ExprKind::FNeg(a) => {
                let x = self.vector_expr(a);
                self.b.ins().fneg(x)
            }
            ExprKind::Index { base, index, .. } => {
                let ExprKind::Local(arr) = base.kind else { unreachable!("checked by vector_value") };
                let i = self.unchecked(index);
                let Ty::Array(elem) = &base.ty else { unreachable!("an [f64]") };
                let addr = self.cleared_addr((arr, 0), i, elem);
                self.b.ins().load(types::F64X2, self.trusted, addr, 0)
            }
            _ => {
                let x = self.expr(e)[0];
                self.b.ins().splat(types::F64X2, x)
            }
        }
    }

    /// Tests each access at the counter's first and last values, going to `checked` on any doubt.
    /// An access straight in a stepper is tested at the stepper's value now and at that value
    /// moved one step for each round after the first (`rounds`), and one more if a step of it may
    /// come first in a round: as far as the rounds can take it.
    fn clear_tests(
        &mut self,
        l: LocalId,
        s0: Value,
        last: Value,
        rounds: Value,
        plan: &[unique::Access],
        checked: Block,
    ) {
        let mut seen = HashSet::new();
        for a in plan {
            if !seen.insert((a.key, format!("{:?}", a.line.kind), a.write, a.stepper)) {
                continue;
            }
            let arr = self.b.use_var(self.vars[a.key.0][a.key.1]);
            let set = self.b.ins().icmp_imm_s(IntCC::NotEqual, arr, 0);
            self.require(set, checked);
            let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
            let mut bad = self.b.ins().iconst(types::I8, 0);
            let (first, end) = match a.stepper {
                None => (self.at_round(&a.line, l, s0, &mut bad), self.at_round(&a.line, l, last, &mut bad)),
                Some((s, dir, after)) => {
                    let from = self.b.use_var(self.vars[s][0]);
                    let (steps, of) = if after {
                        let one = self.b.ins().iconst(I, 1);
                        self.b.ins().sadd_overflow(rounds, one)
                    } else {
                        let none = self.b.ins().iconst(types::I8, 0);
                        (rounds, none)
                    };
                    bad = self.b.ins().bor(bad, of);
                    let (to, of) = if dir > 0 {
                        self.b.ins().sadd_overflow(from, steps)
                    } else {
                        self.b.ins().ssub_overflow(from, steps)
                    };
                    bad = self.b.ins().bor(bad, of);
                    (self.at_round(&a.line, s, from, &mut bad), self.at_round(&a.line, s, to, &mut bad))
                }
            };
            let fine = self.b.ins().icmp_imm_s(IntCC::Equal, bad, 0);
            self.require(fine, checked);
            let low = self.b.ins().icmp(IntCC::UnsignedLessThan, first, len);
            self.require(low, checked);
            let high = self.b.ins().icmp(IntCC::UnsignedLessThan, end, len);
            self.require(high, checked);
            if a.write {
                let rc = self.b.ins().load(I, self.counts, arr, OBJ_RC);
                let alone = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
                self.require(alone, checked);
            }
        }
    }

    /// The arguments of a call of `fid` that are function literals (or parameters known to hold
    /// one) going to parameters it only calls: the call can go to a copy that calls them directly.
    fn known_args(&self, fid: FuncId, args: &[Expr]) -> Vec<(usize, FuncId)> {
        let called = &self.be.called[fid];
        args.iter()
            .enumerate()
            .filter(|(k, _)| called[*k])
            .filter_map(|(k, a)| match &a.kind {
                ExprKind::Closure { func, .. } => Some((k, *func)),
                ExprKind::Local(l) | ExprKind::Move(l) => self.known_fns.get(l).map(|lit| (k, *lit)),
                _ => None,
            })
            .collect()
    }

    /// Whether a call of `fid` with these arguments can call its small-argument version itself:
    /// what is known here puts every `i64` argument within the bound (inside `fib`'s small version,
    /// past `if n < 2 { return n; }`, `n - 1` and `n - 2` are).
    fn surely_small(&self, fid: FuncId, args: &[Expr]) -> bool {
        let Some((_, _, bound)) = self.be.small.get(&fid) else { return false };
        args.iter().filter(|a| a.ty == Ty::I64).all(|a| {
            let (lo, hi) = self.range(a);
            -*bound <= lo && hi <= *bound
        })
    }

    /// Goes to `checked` unless every `i64` argument of each call is within its function's small
    /// bound at the first and the last round, which, each being a straight line in the counter,
    /// puts it within at every round: `-bound <= v <= bound` as the dispatcher tests it.
    fn small_tests(&mut self, l: LocalId, s0: Value, last: Value, calls: &[unique::SmallCall], checked: Block) {
        for c in calls {
            let bound = self.be.small[&c.fid].2 as i64;
            for line in &c.lines {
                let mut bad = self.b.ins().iconst(types::I8, 0);
                let first = self.at_round(line, l, s0, &mut bad);
                let end = self.at_round(line, l, last, &mut bad);
                let fine = self.b.ins().icmp_imm_s(IntCC::Equal, bad, 0);
                self.require(fine, checked);
                for v in [first, end] {
                    let shifted = self.b.ins().iadd_imm_s(v, bound);
                    let within = self.b.ins().icmp_imm_u(IntCC::UnsignedLessThanOrEqual, shifted, 2 * bound);
                    self.require(within, checked);
                }
            }
        }
    }

    /// Enters a cleared loop: its accesses need no tests, and its arrays' storage cannot move.
    fn hold_cleared(&mut self, plan: &[unique::Access]) {
        let c = self.be.c.as_mut().expect("only a release build clears loops");
        c.cleared_loops += 1;
        let mut sites: Vec<String> = Vec::new();
        for a in plan {
            if !sites.iter().any(|s| s == a.site) {
                sites.push(a.site.to_string());
            }
        }
        c.cleared_at.push(sites);
        for a in plan {
            self.cleared.insert(a.index as *const Expr);
            if a.write {
                self.known.unique.insert(a.key);
            }
            if a.elem.is_some() && !self.storage.contains_key(&a.key) {
                let arr = self.b.use_var(self.vars[a.key.0][a.key.1]);
                let data = self.b.ins().load(I, self.header, arr, ARR_DATA);
                let var = self.b.declare_var(I);
                self.b.def_var(var, data);
                self.storage.insert(a.key, var);
            }
        }
    }

    fn is_cleared(&self, index: &Expr) -> bool {
        self.cleared.contains(&(index as *const Expr))
    }

    /// A cleared index: what `expr` gives, with nothing checked. A local given as the index is 0 or
    /// more from here on, as after the check it was cleared of: the test before the loop showed
    /// it in bounds here (so `ib - 1` in a merge's step back still needs no test of its own).
    fn unchecked(&mut self, e: &Expr) -> Value {
        let v = self.unchecked_line(e);
        if let (ExprKind::Local(i) | ExprKind::Move(i), 0, true) = (&e.kind, self.branching, self.be.c.is_some()) {
            let was = self.known.ranges.get(i).copied().unwrap_or(range::ANY);
            self.known.ranges.insert(*i, range::narrow(was, (0, range::LONGEST)));
        }
        v
    }

    fn unchecked_line(&mut self, e: &Expr) -> Value {
        match &e.kind {
            ExprKind::IArith { op, l, r, .. } => {
                let (a, c) = (self.unchecked_line(l), self.unchecked_line(r));
                match op {
                    IOp::Add => self.b.ins().iadd(a, c),
                    IOp::Sub => self.b.ins().isub(a, c),
                    IOp::Mul => self.b.ins().imul(a, c),
                    _ => unreachable!("not a straight line"),
                }
            }
            _ => self.expr(e)[0],
        }
    }

    /// Where element `index` of an array a cleared loop holds is.
    fn cleared_addr(&mut self, key: unique::Key, index: Value, elem: &Ty) -> Value {
        let data = self.b.use_var(self.storage[&key]);
        let size = elem_bytes(self.program, elem);
        let offset = self.b.ins().imul_imm_s(index, size);
        self.b.ins().iadd(data, offset)
    }

    /// The index values of a place, evaluated left to right.
    fn indices(&mut self, path: &[Step]) -> Vec<Value> {
        let mut out = Vec::new();
        for step in path {
            if let Step::Index { index, .. } = step {
                let v = if self.is_cleared(index) { self.unchecked(index) } else { self.expr(index)[0] };
                out.push(v);
            }
        }
        out
    }

    /// Walks `path` from local `l` for writing: arrays on the way are made unique first.
    fn locate(&mut self, l: LocalId, path: &[Step], indices: &[Value]) -> Loc {
        let mut loc = Loc::Vars(l, 0, self.local_types[l].clone());
        let mut next_index = indices.iter();
        for step in path {
            loc = match step {
                Step::Field(i) => {
                    let ty = match &loc {
                        Loc::Vars(_, _, t) | Loc::Mem(_, t) => t.clone(),
                    };
                    let Ty::Struct(sid) = ty else { unreachable!("field of {ty:?}") };
                    let (start, _) = field_range(self.program, sid, *i);
                    let fty = self.program.structs[sid].fields[*i].1.clone();
                    match loc {
                        Loc::Vars(l, s, _) => Loc::Vars(l, s + start, fty),
                        Loc::Mem(addr, _) => Loc::Mem(self.b.ins().iadd_imm_s(addr, start as i64 * SLOT), fty),
                    }
                }
                Step::Index { site, index: index_expr } => {
                    let index = *next_index.next().unwrap();
                    let arr = self.unique_at(&loc, site);
                    let (Loc::Vars(_, _, Ty::Array(elem)) | Loc::Mem(_, Ty::Array(elem))) = &loc else {
                        unreachable!("index into a non-array place")
                    };
                    let elem = (**elem).clone();
                    let key = if let Loc::Vars(l, start, _) = &loc { Some((*l, *start)) } else { None };
                    let named = index_form(index_expr);
                    let addr = match key {
                        Some(k) if self.is_cleared(index_expr) => self.cleared_addr(k, index, &elem),
                        _ => self.elem_addr(arr, (index, named), &elem, site, key, key),
                    };
                    Loc::Mem(addr, elem)
                }
            };
        }
        loc
    }

    /// Makes the array stored at `loc` unique (copying it if shared), stores it back, returns it.
    fn unique_at(&mut self, loc: &Loc, site: &str) -> Value {
        if let Loc::Vars(l, start, _) = loc {
            if self.known.unique.contains(&(*l, *start)) {
                return self.b.use_var(self.vars[*l][*start]);
            }
            if !self.loops.is_empty() {
                let note = Unproved {
                    function: self.function.clone(),
                    at: site.to_string(),
                    local: self.local_names[*l].clone(),
                    branch: self.branching > 0 || self.loop_ifs.last().is_some_and(|at| self.in_if > *at),
                };
                self.be.notes.push(note);
            }
            if self.branching == 0 {
                self.known.unique.insert((*l, *start));
            }
        }
        self.own(loc)
    }

    /// Gives the array stored at `loc` one owner, copying it if shared, and returns it.
    fn own(&mut self, loc: &Loc) -> Value {
        let p = match loc {
            Loc::Vars(l, start, _) => self.b.use_var(self.vars[*l][*start]),
            Loc::Mem(addr, _) => self.b.ins().load(I, self.trusted, *addr, 0),
        };
        let rc = self.b.ins().load(I, self.counts, p, OBJ_RC);
        let alone = self.b.ins().icmp_imm_s(IntCC::Equal, rc, 1);
        let (copy, done) = (self.b.create_block(), self.b.create_block());
        let unique = self.b.append_block_param(done, I);
        self.b.set_cold_block(copy);
        self.b.ins().brif(alone, done, &args(&[p]), copy, &[]);
        self.b.switch_to_block(copy);
        self.b.seal_block(copy);
        let q = self.call_rt("anvil_arr_unique", &[p]).unwrap();
        match loc {
            Loc::Vars(l, start, _) => {
                self.b.def_var(self.vars[*l][*start], q);
                self.refresh_held((*l, *start));
            }
            Loc::Mem(addr, _) => {
                self.b.ins().store(self.trusted, q, *addr, 0);
            }
        }
        self.b.ins().jump(done, &args(&[q]));
        self.b.switch_to_block(done);
        self.b.seal_block(done);
        unique
    }

    /// Stores owned `vals` at `loc`, releasing the old value.
    fn write(&mut self, loc: Loc, vals: &[Value]) {
        match loc {
            Loc::Vars(l, start, _) => self.store_local(l, start, vals),
            Loc::Mem(addr, ty) => {
                let lay = self.layout(&ty);
                let old = self.load(addr, &lay);
                self.release(&lay, &old);
                self.store(addr, vals);
            }
        }
    }

    /// Values of `e` without taking a reference when they can be read straight from a local.
    /// Returns (values, owned); owned values must be consumed or released by the caller.
    fn borrow(&mut self, e: &Expr) -> (Vec<Value>, bool) {
        match &e.kind {
            ExprKind::Local(l) => (self.use_local(*l), false),
            // A borrowed parameter's last read takes nothing: the caller holds the reference.
            ExprKind::Move(l) if self.borrowed_here.contains(l) => (self.use_local(*l), false),
            // The last read of a place in a borrowed value takes nothing from it: it is read as
            // the same place is when it is not the last read, fields and elements, so no array on
            // the way is made unique (a borrowed one cannot be).
            ExprKind::Take { local, path } if self.borrowed_here.contains(local) => {
                let read = self.place_read(*local, path);
                self.borrow(&read)
            }
            // The last read: the reference is taken from the local, which is left null.
            ExprKind::Move(l) => {
                let vals = self.use_local(*l);
                for (k, s) in self.layouts[*l].clone().into_iter().enumerate() {
                    if s.heap {
                        let z = self.zero(s);
                        self.b.def_var(self.vars[*l][k], z);
                    }
                }
                (vals, true)
            }
            // The last read of a place: its references are taken and the place left null,
            // reached as a write to it would be (arrays on the way made unique).
            ExprKind::Take { local, path } => {
                let indices = self.indices(path);
                let lay = self.layout(&e.ty);
                let vals = match self.locate(*local, path, &indices) {
                    Loc::Vars(l, start, _) => {
                        let vals: Vec<Value> =
                            (0..lay.len()).map(|k| self.b.use_var(self.vars[l][start + k])).collect();
                        for (k, s) in lay.iter().enumerate() {
                            if s.heap {
                                let z = self.zero(*s);
                                self.b.def_var(self.vars[l][start + k], z);
                            }
                        }
                        vals
                    }
                    Loc::Mem(addr, _) => {
                        let vals = self.load(addr, &lay);
                        let mut left = vals.clone();
                        for (k, s) in lay.iter().enumerate() {
                            if s.heap {
                                left[k] = self.zero(*s);
                            }
                        }
                        self.store(addr, &left);
                        vals
                    }
                };
                (vals, true)
            }
            // An element of an array a local holds: the array keeps it alive, and `plain` says the
            // index cannot change the array.
            ExprKind::Index { base, index, site, plain: true } if self.is_borrowed_index(e) => {
                (self.element(base, index, &e.ty, site), false)
            }
            ExprKind::Field(base, idx) => {
                let (vals, owned) = self.borrow(base);
                let Ty::Struct(sid) = base.ty else { unreachable!() };
                let (s, n) = field_range(self.program, sid, *idx);
                if owned {
                    // Drop the other fields of the temporary struct.
                    let lay = self.layout(&base.ty);
                    let rest: Vec<(Scalar, Value)> = lay
                        .iter()
                        .zip(&vals)
                        .enumerate()
                        .filter(|(k, _)| *k < s || *k >= s + n)
                        .map(|(_, (sc, v))| (*sc, *v))
                        .collect();
                    let (rl, rv): (Vec<Scalar>, Vec<Value>) = rest.into_iter().unzip();
                    self.release(&rl, &rv);
                }
                (vals[s..s + n].to_vec(), owned)
            }
            _ => (self.expr(e), true),
        }
    }

    /// Text or bytes as `borrow` reads them; a literal is static, so it is never owned.
    fn borrow_text(&mut self, e: &Expr) -> (Value, bool) {
        if let ExprKind::Str(s) = &e.kind {
            return (self.str_obj(s), false);
        }
        let (vals, owned) = self.borrow(e);
        (vals[0], owned)
    }

    /// Whether text `x` (which may be null, as an unused field of a variant is) is the literal `s`:
    /// its length, then its bytes in loads of 8, 4, 2 and 1 compared with the literal's (I8 1 or 0).
    fn text_is(&mut self, x: Value, s: &[u8]) -> Value {
        let (check, bytes, merge) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
        let out = self.b.append_block_param(merge, types::I8);
        let no = self.b.ins().iconst(types::I8, 0);
        self.b.ins().brif(x, check, &[], merge, &args(&[no]));
        self.b.switch_to_block(check);
        self.b.seal_block(check);
        let len = self.b.ins().load(I, self.header, x, OBJ_LEN);
        let same_len = self.b.ins().icmp_imm_s(IntCC::Equal, len, s.len() as i64);
        if s.is_empty() {
            self.b.ins().jump(merge, &args(&[same_len]));
        } else {
            self.b.ins().brif(same_len, bytes, &[], merge, &args(&[no]));
            self.b.switch_to_block(bytes);
            self.b.seal_block(bytes);
            let mut acc: Option<Value> = None;
            let mut at = 0;
            while at < s.len() {
                let n = [8, 4, 2, 1].into_iter().find(|n| at + n <= s.len()).unwrap();
                let mut word = [0u8; 8];
                word[..n].copy_from_slice(&s[at..at + n]);
                let want = i64::from_le_bytes(word);
                let offset = STR_BYTES + at as i32;
                let got = match n {
                    8 => self.b.ins().load(I, self.trusted, x, offset),
                    4 => self.b.ins().uload32(self.trusted, x, offset),
                    2 => self.b.ins().uload16(I, self.trusted, x, offset),
                    _ => self.b.ins().uload8(I, self.trusted, x, offset),
                };
                let eq = self.b.ins().icmp_imm_s(IntCC::Equal, got, want);
                acc = Some(match acc {
                    Some(a) => self.b.ins().band(a, eq),
                    None => eq,
                });
                at += n;
            }
            self.b.ins().jump(merge, &args(&[acc.unwrap()]));
        }
        self.b.switch_to_block(merge);
        self.b.seal_block(merge);
        out
    }

    /// An element `borrow` reads in place, of an array a local holds (`check(t.kids[0])`): with no
    /// argument changing anything, the array keeps it alive through the call, which only reads it.
    fn borrowed_element(&self, e: &Expr) -> bool {
        matches!(e.kind, ExprKind::Index { plain: true, .. }) && self.is_borrowed_index(e)
    }

    fn is_borrowed_index(&self, e: &Expr) -> bool {
        let ExprKind::Index { base, .. } = &e.kind else { return false };
        base.ty != Ty::Bytes && !matches!(e.ty, Ty::Fn(_)) && self.reads_in_place(base)
    }

    /// Whether `base` is an array reached from a local through fields and index-free reads alone,
    /// so reading from it needs no reference of its own.
    fn reads_in_place(&self, base: &Expr) -> bool {
        match &base.kind {
            ExprKind::Local(_) => true,
            ExprKind::Field(b, _) => self.reads_in_place(b),
            ExprKind::Index { base: b, plain: true, .. } => self.reads_in_place(b),
            _ => false,
        }
    }

    /// The values of `base[index]`, borrowed from the array.
    fn element(&mut self, base: &Expr, index: &Expr, ty: &Ty, site: &str) -> Vec<Value> {
        let key = unique::key_of(self.program, base);
        let lay = self.layout(ty);
        if let Some(k) = key.filter(|_| self.is_cleared(index)) {
            let i = self.unchecked(index);
            let addr = self.cleared_addr(k, i, ty);
            return self.load(addr, &lay);
        }
        let arr = self.borrow(base).0[0];
        let i = self.expr(index)[0];
        let named = index_form(index);
        let addr = self.elem_addr(arr, (i, named), ty, site, key, key);
        self.load(addr, &lay)
    }

    fn expr(&mut self, e: &Expr) -> Vec<Value> {
        match &e.kind {
            ExprKind::Index { plain: true, .. } if self.is_borrowed_index(e) => {
                let (vals, _) = self.borrow(e);
                let lay = self.layout(&e.ty);
                self.retain(&lay, &vals);
                vals
            }
            ExprKind::Int(v) => vec![self.b.ins().iconst(I, *v)],
            ExprKind::Float(v) => vec![self.b.ins().f64const(*v)],
            ExprKind::Bool(v) => vec![self.b.ins().iconst(types::I8, *v as i64)],
            // Static strings are never freed, so the pointer needs no reference.
            ExprKind::Str(s) => vec![self.str_obj(s)],
            // Bytes and text share one layout, so a bytes literal is static data like a string's.
            ExprKind::BytesLit(b) => {
                let data = self.be.bytes_data(b);
                let gv = self.be.module.declare_data_in_func(data, self.b.func);
                vec![self.b.ins().symbol_value(I, gv)]
            }
            ExprKind::Local(_) | ExprKind::Move(_) | ExprKind::Take { .. } | ExprKind::Field(..) => {
                let (vals, owned) = self.borrow(e);
                if !owned {
                    let lay = self.layout(&e.ty);
                    self.retain(&lay, &vals);
                }
                vals
            }
            // `filled(x: v, n: n)` of plain numbers or flags: made at once by the runtime, a large
            // array of zeros from memory the system zeroes (see anvil_arr_filled), not pushed.
            ExprKind::Call(fid, call_args, _) if self.fills_scalars(*fid, &e.ty) => {
                let Ty::Array(elem) = &e.ty else { unreachable!("filled makes an array") };
                let x = self.expr(&call_args[0])[0];
                let n = self.expr(&call_args[1])[0];
                let bits = match self.b.func.dfg.value_type(x) {
                    types::F64 => self.b.ins().bitcast(I, MemFlagsData::new(), x),
                    t if t == I => x,
                    _ => self.b.ins().uextend(I, x),
                };
                let ti = self.be.type_info(self.program, elem);
                let gv = self.be.module.declare_data_in_func(ti, self.b.func);
                let ti = self.b.ins().symbol_value(I, gv);
                vec![self.call_rt("anvil_arr_filled", &[ti, n, bits]).unwrap()]
            }
            ExprKind::Call(fid, call_args, _) => {
                let known = self.known_args(*fid, call_args);
                let (vals, owned) = self.direct_args(*fid, call_args);
                let f = if !known.is_empty() {
                    let id = self.be.special(self.program, *fid, known);
                    self.be.module.declare_func_in_func(id, self.b.func)
                } else if self.plain && self.own == Some(*fid) {
                    let plain = self.be.summed[fid];
                    self.be.module.declare_func_in_func(plain, self.b.func)
                } else if self.direct_small.contains(&(e as *const Expr)) || self.surely_small(*fid, call_args) {
                    let small = self.be.small[fid].0;
                    self.be.module.declare_func_in_func(small, self.b.func)
                } else {
                    self.func_ref(*fid)
                };
                let call = self.b.ins().call(f, &vals);
                let results = self.b.inst_results(call).to_vec();
                for (lay, vals) in owned {
                    self.release(&lay, &vals);
                }
                results
            }
            ExprKind::FnRef(fid) => {
                let code = self.be.thunk(self.program, *fid);
                let obj = self.be.fn_object(code);
                vec![self.data_ptr(obj)]
            }
            ExprKind::Closure { func, captures } if captures.is_empty() => {
                let obj = self.be.fn_object(self.be.funcs[*func]);
                vec![self.data_ptr(obj)]
            }
            ExprKind::Closure { func, captures } => {
                // The captured values move into the new object, after its header.
                let mut lay = Vec::new();
                let mut vals = Vec::new();
                for c in captures {
                    lay.extend(self.layout(&c.ty));
                    vals.extend(self.expr(c));
                }
                let key = format!("captures {:?}", captures.iter().map(|c| &c.ty).collect::<Vec<_>>());
                let size = lay.len() as i64 * SLOT;
                let info = self.be.layout_info(key, lay, size);
                let ti = self.data_ptr(info);
                let f = self.func_ref(*func);
                let code = self.b.ins().func_addr(I, f);
                let obj = self.call_rt("anvil_fn_new", &[ti, code]).unwrap();
                let env = self.b.ins().iadd_imm_s(obj, FN_ENV);
                self.store(env, &vals);
                vec![obj]
            }
            ExprKind::CallValue(callee, call_args, _) => {
                // The function value lives through the call, for a closure borrows what it
                // captured: an argument that hands a reference over may be its last one.
                let program = self.program;
                let (c, owned) = if call_args.iter().any(|a| mutates(a) || hands_over(program, a)) {
                    (self.expr(callee), true)
                } else {
                    self.borrow(callee)
                };
                let mut vals = vec![c[0]];
                vals.extend(self.call_args(call_args));
                let known = match &callee.kind {
                    ExprKind::Local(l) | ExprKind::Move(l) => self.known_fns.get(l).copied(),
                    _ => None,
                };
                let call = if let Some(lit) = known {
                    // The literal's code takes its closure first, as every function value's does.
                    let f = self.func_ref(lit);
                    self.b.ins().call(f, &vals)
                } else {
                    let Ty::Fn(ft) = &callee.ty else { unreachable!() };
                    let mut sig = self.be.signature(self.program, ft.params.iter(), &ft.ret);
                    sig.params.insert(0, AbiParam::new(I));
                    let sig = self.b.import_signature(sig);
                    let code = self.b.ins().load(I, self.trusted, c[0], FN_CODE);
                    self.b.ins().call_indirect(sig, code, &vals)
                };
                let results = self.b.inst_results(call).to_vec();
                if owned {
                    self.release_one(c[0]);
                }
                results
            }
            ExprKind::StructLit(_, fields) => {
                let mut vals = Vec::new();
                for f in fields {
                    vals.extend(self.expr(f));
                }
                vals
            }
            ExprKind::ArrayLit(elems) if elems.is_empty() => {
                let Ty::Array(elem) = &e.ty else { unreachable!() };
                let empty = self.be.empty_array(self.program, elem);
                vec![self.data_ptr(empty)]
            }
            ExprKind::ArrayLit(elems) => {
                let Ty::Array(elem) = &e.ty else { unreachable!() };
                let ti = self.be.type_info(self.program, elem);
                let gv = self.be.module.declare_data_in_func(ti, self.b.func);
                let ti = self.b.ins().symbol_value(I, gv);
                let cap = self.b.ins().iconst(I, elems.len() as i64);
                let arr = self.call_rt("anvil_arr_new", &[ti, cap]).unwrap();
                let size = elem_bytes(self.program, elem);
                for x in elems {
                    let vals = self.expr(x);
                    let slot = self.push_slot(arr, size);
                    self.store(slot, &vals);
                }
                vec![arr]
            }
            ExprKind::Variant { enum_id, variant, fields } => {
                let mut given = Vec::new();
                for f in fields {
                    given.extend(self.expr(f));
                }
                self.enum_value(*enum_id, *variant, &given)
            }
            ExprKind::Index { base, index, site, .. } if base.ty == Ty::Bytes => {
                let plain = !mutates(index);
                let key = if plain { unique::key_of(self.program, base) } else { None };
                let (b, owned) = if plain { self.borrow(base) } else { (self.expr(base), true) };
                let cleared = plain && self.is_cleared(index);
                let i = if cleared { self.unchecked(index) } else { self.expr(index)[0] };
                let named = index_form(index);
                if !cleared {
                    self.bounds_check(b[0], i, site, key, named, key);
                }
                let at = self.b.ins().iadd(b[0], i);
                let v = self.b.ins().uload8(I, self.trusted, at, STR_BYTES);
                if owned {
                    self.release_one(b[0]);
                }
                vec![v]
            }
            ExprKind::Bits { op, l, r, site } => {
                let a = self.expr(l)[0];
                let n = self.expr(r)[0];
                if matches!(op, BitOp::Shl | BitOp::Shr | BitOp::UShr) {
                    let outside = self.b.ins().icmp_imm_u(IntCC::UnsignedGreaterThan, n, 63);
                    let (bad, fine) = (self.b.create_block(), self.b.create_block());
                    self.b.set_cold_block(bad);
                    self.b.ins().brif(outside, bad, &[], fine, &[]);
                    self.b.switch_to_block(bad);
                    self.b.seal_block(bad);
                    let s = self.str_obj(site);
                    self.call_rt("anvil_check_shift", &[n, s]);
                    self.b.ins().trap(TrapCode::user(1).unwrap());
                    self.b.switch_to_block(fine);
                    self.b.seal_block(fine);
                }
                vec![match op {
                    BitOp::And => self.b.ins().band(a, n),
                    BitOp::Or => self.b.ins().bor(a, n),
                    BitOp::Xor => self.b.ins().bxor(a, n),
                    BitOp::Shl => self.b.ins().ishl(a, n),
                    BitOp::Shr => self.b.ins().sshr(a, n),
                    BitOp::UShr => self.b.ins().ushr(a, n),
                }]
            }
            ExprKind::BitNot(x) => {
                let v = self.expr(x)[0];
                vec![self.b.ins().bnot(v)]
            }
            ExprKind::Index { base, index, site, .. } => {
                // A borrowed array could be changed in place by a pop in the index expression.
                let (arr, owned) = if mutates(index) { (self.expr(base), true) } else { self.borrow(base) };
                let lay = self.layout(&e.ty);
                let cleared = unique::key_of(self.program, base).filter(|_| self.is_cleared(index));
                let i = if cleared.is_some() { self.unchecked(index) } else { self.expr(index)[0] };
                let addr = match cleared {
                    Some(k) => self.cleared_addr(k, i, &e.ty),
                    // What is known of the array holds unless the index changes it; its last read
                    // takes the reference but leaves the array as it was.
                    None => self.elem_addr(
                        arr[0],
                        (i, index_form(index)),
                        &e.ty,
                        site,
                        match base.kind {
                            ExprKind::Move(l) => Some((l, 0)),
                            _ => unique::key_of(self.program, base),
                        }
                        .filter(|_| !mutates(index)),
                        unique::key_of(self.program, base),
                    ),
                };
                let vals = self.load(addr, &lay);
                self.retain(&lay, &vals);
                if owned {
                    self.release_one(arr[0]);
                }
                vals
            }
            ExprKind::Slice { base, from, to, site } => {
                let (vals, owned) =
                    if mutates(from) || mutates(to) { (self.expr(base), true) } else { self.borrow(base) };
                let f = self.expr(from)[0];
                let t = self.expr(to)[0];
                let s = self.str_obj(site);
                let name = match base.ty {
                    Ty::Str => "anvil_str_slice",
                    Ty::Bytes => "anvil_bytes_slice",
                    _ => "anvil_arr_slice",
                };
                let out = self.call_rt(name, &[vals[0], f, t, s]).unwrap();
                if owned {
                    self.release_one(vals[0]);
                }
                vec![out]
            }
            ExprKind::MapLit { entries, duplicate } => {
                let Ty::Map(kt, vt) = &e.ty else { unreachable!() };
                let info = self.be.pair_info(self.program, kt, vt);
                let ti = self.data_ptr(info);
                let cap = self.b.ins().iconst(I, entries.len() as i64);
                let shape = self.key_shape(kt);
                let shape = self.b.ins().iconst(I, shape);
                let m = self.call_rt("anvil_map_new", &[ti, cap, shape]).unwrap();
                let koff = self.key_size(kt);
                for (k, v) in entries {
                    let key = self.expr(k);
                    let vals = self.expr(v);
                    let (at, karg) = self.map_find(m, kt, &key);
                    let found = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, at, 0);
                    self.panic_if(found, duplicate);
                    let pos = self.b.ins().bnot(at);
                    let slot = self.call_rt("anvil_map_insert_slot", &[m, pos, karg]).unwrap();
                    self.store(slot, &key);
                    let vslot = self.b.ins().iadd_imm_s(slot, koff);
                    self.store(vslot, &vals);
                }
                vec![m]
            }
            ExprKind::MapSet { local, path, key, value, at: site, get } => {
                let sk = self.slice_key(key, Some(value));
                let k = if sk.is_some() { Vec::new() } else { self.expr(key) };
                let vals = self.expr(value);
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let m = self.unique_at(&loc, site);
                let (at, karg) = match &sk {
                    Some(sk) => (self.find_slice(m, sk), m),
                    None => self.map_find(m, &key.ty, &k),
                };
                let size = self.pair_size(&key.ty, &value.ty);
                let koff = self.key_size(&key.ty);
                let found = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, at, 0);
                let replace = self.b.create_block();
                let insert = self.b.create_block();
                let merge = self.b.create_block();
                let vlay = self.layout(&value.ty);
                // With `get`, the value the map then holds, with a reference of its own.
                let result: Vec<Value> = if *get {
                    vlay.iter().map(|s| self.b.append_block_param(merge, s.ty)).collect()
                } else {
                    Vec::new()
                };
                self.b.ins().brif(found, replace, &[], insert, &[]);
                self.b.switch_to_block(replace);
                self.b.seal_block(replace);
                let addr = self.elem_at(m, at, size);
                let vaddr = self.b.ins().iadd_imm_s(addr, koff);
                let old = self.load(vaddr, &vlay);
                if *get {
                    // What is there stays; the new value is dropped and the old one given.
                    self.release(&vlay, &vals);
                    self.retain(&vlay, &old);
                } else {
                    self.release(&vlay, &old);
                    self.store(vaddr, &vals);
                }
                // The map keeps its own key; the new one is dropped (a slice key was never made).
                let klay = self.layout(&key.ty);
                self.release(&klay, &k);
                self.b.ins().jump(merge, &args(if *get { &old } else { &[] }));
                self.b.switch_to_block(insert);
                self.b.seal_block(insert);
                let pos = self.b.ins().bnot(at);
                let (k, karg) = match &sk {
                    Some(sk) => {
                        let made = self.make_slice_key(sk);
                        (vec![made], made)
                    }
                    None => (k, karg),
                };
                let slot = self.call_rt("anvil_map_insert_slot", &[m, pos, karg]).unwrap();
                self.store(slot, &k);
                let vslot = self.b.ins().iadd_imm_s(slot, koff);
                self.store(vslot, &vals);
                if *get {
                    self.retain(&vlay, &vals);
                }
                self.b.ins().jump(merge, &args(if *get { &vals } else { &[] }));
                self.b.switch_to_block(merge);
                self.b.seal_block(merge);
                if let Some(sk) = sk {
                    self.end_slice_key(sk);
                }
                result
            }
            ExprKind::MapRemove { local, path, key, missing, at: site } => {
                let sk = self.slice_key(key, None);
                let k = if sk.is_some() { Vec::new() } else { self.expr(key) };
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let (Loc::Vars(_, _, Ty::Map(_, vt)) | Loc::Mem(_, Ty::Map(_, vt))) = &loc else {
                    unreachable!("remove on a non-map place")
                };
                let vt = (**vt).clone();
                let m = self.unique_at(&loc, site);
                let at = match sk {
                    Some(sk) => {
                        let at = self.find_slice(m, &sk);
                        self.end_slice_key(sk);
                        at
                    }
                    None => self.map_find(m, &key.ty, &k).0,
                };
                let klay = self.layout(&key.ty);
                self.release(&klay, &k);
                let absent = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, at, 0);
                self.panic_if(absent, missing);
                let size = self.pair_size(&key.ty, &vt);
                let addr = self.elem_at(m, at, size);
                let mut lay = klay;
                lay.extend(self.layout(&vt));
                let old = self.load(addr, &lay);
                self.release(&lay, &old);
                self.call_rt("anvil_map_remove_slot", &[m, at]);
                Vec::new()
            }
            // Each part's text in order, then one result of their total length.
            ExprKind::Interp(parts) => {
                let texts: Vec<Value> = parts.iter().map(|p| self.text(p)).collect();
                if let [only] = texts[..] {
                    return vec![only];
                }
                let mut total = self.b.ins().iconst(I, 0);
                for t in &texts {
                    let len = self.b.ins().load(I, self.header, *t, OBJ_LEN);
                    total = self.b.ins().iadd(total, len);
                }
                let out = self.call_rt("anvil_str_alloc", &[total]).unwrap();
                let mut at = self.b.ins().iconst(I, 0);
                for t in texts {
                    at = self.call_rt("anvil_str_fill", &[out, at, t]).unwrap();
                }
                vec![out]
            }
            // `out + s[from..to]` appended in place: the range is copied onto the end with no
            // slice of its own (jsonfmt in round twelve made one per string it wrote).
            ExprKind::StrConcat(l, r, _) if concat_appends(e) && text_slice(r) => {
                let a = self.expr(l)[0];
                vec![self.append_slice(a, r)]
            }
            // A value handed over (see ir::concat_appends): appended to in place when it is the
            // only reference with room; the append takes both references.
            ExprKind::StrConcat(l, r, _) if concat_appends(e) => {
                let a = self.expr(l)[0];
                let (c, owned) = self.text_piece(r);
                vec![self.append_text(a, c, owned)]
            }
            ExprKind::StrConcat(l, r, _) => {
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                let joined = self.call_rt("anvil_str_concat", &[a, c]).unwrap();
                self.release_one(a);
                self.release_one(c);
                vec![joined]
            }
            ExprKind::Push { local, path, value, at: site } if self.fast_pushes.contains_key(&(e as *const Expr)) => {
                // The loop's only use of the array (see `fast_push`): owned once with room for
                // every round, it takes the element at the length kept, else as any push.
                let (ok, len_var, data_var) = self.fast_pushes[&(e as *const Expr)];
                let vals = self.expr(value);
                let size = elem_bytes(self.program, &value.ty);
                let (fast, slow, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                let ready = self.b.use_var(ok);
                self.b.ins().brif(ready, fast, &[], slow, &[]);
                self.branching += 1;
                self.b.switch_to_block(fast);
                self.b.seal_block(fast);
                let len = self.b.use_var(len_var);
                let data = self.b.use_var(data_var);
                let offset = self.b.ins().imul_imm_s(len, size);
                let slot = self.b.ins().iadd(data, offset);
                self.store(slot, &vals);
                let more = self.b.ins().iadd_imm_s(len, 1);
                self.b.def_var(len_var, more);
                let arr = self.b.use_var(self.vars[*local][0]);
                self.b.ins().store(self.header, more, arr, OBJ_LEN);
                self.refresh_held((*local, 0));
                self.b.ins().jump(done, &[]);
                self.b.switch_to_block(slow);
                self.b.seal_block(slow);
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let arr = self.unique_at(&loc, site);
                let slot = self.push_slot(arr, size);
                self.store(slot, &vals);
                self.refresh_held_at(&loc);
                self.b.ins().jump(done, &[]);
                self.branching -= 1;
                self.b.switch_to_block(done);
                self.b.seal_block(done);
                Vec::new()
            }
            ExprKind::Push { local, path, value, at: site } => {
                let vals = self.expr(value);
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let arr = self.unique_at(&loc, site);
                let slot = self.push_slot(arr, elem_bytes(self.program, &value.ty));
                self.store(slot, &vals);
                self.refresh_held_at(&loc);
                Vec::new()
            }
            ExprKind::Pop { local, path, message, at: site } => {
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let arr = self.unique_at(&loc, site);
                let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
                let empty = self.b.ins().icmp_imm_s(IntCC::Equal, len, 0);
                self.panic_if(empty, message);
                // The element's references move from the array to the result.
                let last = self.b.ins().iadd_imm_s(len, -1);
                self.b.ins().store(self.header, last, arr, OBJ_LEN);
                self.refresh_held_at(&loc);
                let slot = self.elem_at(arr, last, elem_bytes(self.program, &e.ty));
                let lay = self.layout(&e.ty);
                self.load(slot, &lay)
            }
            ExprKind::Truncate { local, path, len: keep, message, at: site } => {
                let n = self.expr(keep)[0];
                let indices = self.indices(path);
                let loc = self.locate(*local, path, &indices);
                let (Loc::Vars(_, _, Ty::Array(elem)) | Loc::Mem(_, Ty::Array(elem))) = &loc else {
                    unreachable!("truncate of a non-array place")
                };
                let elem = (**elem).clone();
                let arr = self.unique_at(&loc, site);
                let len = self.b.ins().load(I, self.header, arr, OBJ_LEN);
                // Unsigned, a negative n is past any length.
                let outside = self.b.ins().icmp(IntCC::UnsignedGreaterThan, n, len);
                self.panic_if(outside, message);
                // The elements cut off give up what they hold, last first, as pops would.
                let lay = self.layout(&elem);
                if lay.iter().any(|s| s.heap) {
                    let size = elem_bytes(self.program, &elem);
                    let (head, body, done) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                    let i = self.b.append_block_param(head, I);
                    self.b.ins().jump(head, &args(&[len]));
                    self.b.switch_to_block(head);
                    let more = self.b.ins().icmp(IntCC::SignedGreaterThan, i, n);
                    self.b.ins().brif(more, body, &[], done, &[]);
                    self.b.switch_to_block(body);
                    self.b.seal_block(body);
                    let last = self.b.ins().iadd_imm_s(i, -1);
                    let slot = self.elem_at(arr, last, size);
                    let old = self.load(slot, &lay);
                    self.release(&lay, &old);
                    self.b.ins().jump(head, &args(&[last]));
                    self.b.seal_block(head);
                    self.b.switch_to_block(done);
                    self.b.seal_block(done);
                }
                self.b.ins().store(self.header, n, arr, OBJ_LEN);
                self.refresh_held_at(&loc);
                Vec::new()
            }
            ExprKind::Try { held, inner, ret_enum } => {
                let vals = self.expr(inner);
                // Emptied after every use, below, so nothing is there to release.
                self.try_held.insert(*held);
                self.store_fresh(*held, &vals);
                let Ty::Enum(eid) = inner.ty else { unreachable!() };
                let tag = self.b.use_var(self.vars[*held][0]);
                let ok_b = self.b.create_block();
                let fail_b = self.b.create_block();
                self.b.ins().brif(tag, fail_b, &[], ok_b, &[]);
                // Failure: return the same variant (None, or Err with the same error) of the return type.
                self.b.switch_to_block(fail_b);
                self.b.seal_block(fail_b);
                let failure = 1;
                let mut payload = Vec::new();
                for field in 0..self.program.enums[eid].variants[failure].fields.len() {
                    let (start, n) = variant_field_range(self.program, eid, failure, field);
                    payload.extend(self.use_local(*held)[start..start + n].to_vec());
                }
                // The error is handed on, not shared: the hidden local is left empty.
                self.empty_local(*held);
                let ret = self.enum_value(*ret_enum, failure, &payload);
                self.b.ins().jump(self.exit, &args(&ret));
                self.b.switch_to_block(ok_b);
                self.b.seal_block(ok_b);
                let (start, n) = variant_field_range(self.program, eid, 0, 0);
                let vals = self.use_local(*held)[start..start + n].to_vec();
                self.empty_local(*held);
                vals
            }
            // A counter plus 1 is at most its limit, and minus a number at least its start less it.
            ExprKind::IArith { .. } if self.is_cleared(e) => {
                self.note_check(e, false);
                vec![self.unchecked(e)]
            }
            ExprKind::IArith { op: op @ (IOp::Add | IOp::Sub | IOp::Mul), l, r, .. } if self.surely_fits(*op, l, r) => {
                self.note_check(e, false);
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                // What a small-argument version proves is only so for small arguments: not counted.
                if self.assume_small.is_none() {
                    self.be.c.as_mut().expect("only a release build knows ranges").proved_sums += 1;
                }
                if *op == IOp::Mul {
                    self.learn_product(l, r);
                }
                vec![match op {
                    IOp::Add => self.b.ins().iadd(a, c),
                    IOp::Sub => self.b.ins().isub(a, c),
                    _ => self.b.ins().imul(a, c),
                }]
            }
            ExprKind::IArith { op: op @ (IOp::Add | IOp::Mul), l, r, .. } if self.within_product(*op, l, r) => {
                self.note_check(e, false);
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                if self.assume_small.is_none() {
                    self.be.c.as_mut().expect("only a release build knows products").within_products += 1;
                }
                if *op == IOp::Mul {
                    self.learn_product(l, r);
                    vec![self.b.ins().imul(a, c)]
                } else {
                    vec![self.b.ins().iadd(a, c)]
                }
            }
            ExprKind::IArith { op: op @ (IOp::Add | IOp::Sub), l, r, .. }
                if unique::local_of(l).is_some_and(|i| self.known.counters.contains(&i))
                    && matches!((&r.kind, op), (ExprKind::Int(1), IOp::Add) | (ExprKind::Int(0..), IOp::Sub)) =>
            {
                self.note_check(e, false);
                let a = self.expr(l)[0];
                let ExprKind::Int(c) = r.kind else { unreachable!() };
                let c = if *op == IOp::Add { c } else { -c };
                vec![self.b.ins().iadd_imm_s(a, c)]
            }
            // With a number on the right, overflow shows in how the result compares with the left,
            // which takes one compare-and-branch.
            ExprKind::IArith { op: op @ (IOp::Add | IOp::Sub), l, r, overflow, .. } if matches!(r.kind, ExprKind::Int(c) if c != i64::MIN) =>
            {
                self.note_check(e, true);
                let a = self.expr(l)[0];
                let ExprKind::Int(c) = r.kind else { unreachable!() };
                let c = if *op == IOp::Add { c } else { -c };
                let v = self.b.ins().iadd_imm_s(a, c);
                let cc = if c >= 0 { IntCC::SignedLessThan } else { IntCC::SignedGreaterThan };
                let wrapped = self.b.ins().icmp(cc, v, a);
                self.panic_if(wrapped, overflow);
                vec![v]
            }
            ExprKind::IArith { op, l, r, overflow, div_zero } => {
                if matches!(op, IOp::Add | IOp::Sub | IOp::Mul) {
                    self.note_check(e, true);
                }
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                let v = match op {
                    IOp::Add | IOp::Sub | IOp::Mul => {
                        let (v, of) = match op {
                            IOp::Add => self.b.ins().sadd_overflow(a, c),
                            IOp::Sub => self.b.ins().ssub_overflow(a, c),
                            _ => self.b.ins().smul_overflow(a, c),
                        };
                        self.panic_if(of, overflow);
                        if *op == IOp::Mul {
                            self.learn_product(l, r);
                        }
                        v
                    }
                    IOp::Div | IOp::Rem => {
                        let zero = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                        self.panic_if(zero, div_zero);
                        let is_min = self.b.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                        let is_m1 = self.b.ins().icmp_imm_s(IntCC::Equal, c, -1);
                        let both = self.b.ins().band(is_min, is_m1);
                        self.panic_if(both, overflow);
                        if *op == IOp::Div {
                            self.b.ins().sdiv(a, c)
                        } else {
                            self.b.ins().srem(a, c)
                        }
                    }
                };
                vec![v]
            }
            ExprKind::FArith(op, l, r) => {
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                vec![match op {
                    FOp::Add => self.b.ins().fadd(a, c),
                    FOp::Sub => self.b.ins().fsub(a, c),
                    FOp::Mul => self.b.ins().fmul(a, c),
                    FOp::Div => self.b.ins().fdiv(a, c),
                }]
            }
            // A tuple's or an array's order: the first pair of parts that differs decides.
            ExprKind::Cmp(op, l, r)
                if matches!(l.ty, Ty::Struct(_) | Ty::Array(_)) && !matches!(op, CmpOp::Eq | CmpOp::Ne) =>
            {
                let a = self.expr(l);
                let c = self.expr(r);
                let v = self.order_value(*op, &l.ty, &a, &c);
                let lay = self.layout(&l.ty);
                self.release(&lay, &a);
                self.release(&lay, &c);
                vec![v]
            }
            ExprKind::Cmp(op, l, r) if matches!(l.ty, Ty::Array(_) | Ty::Struct(_) | Ty::Enum(_) | Ty::Map(..)) => {
                let a = self.expr(l);
                let c = self.expr(r);
                let same = self.eq(&l.ty, &a, &c);
                let lay = self.layout(&l.ty);
                self.release(&lay, &a);
                self.release(&lay, &c);
                vec![if *op == CmpOp::Ne { self.b.ins().bxor_imm_u(same, 1) } else { same }]
            }
            // Text compared: read where it is held, without a count of its own when nothing on the
            // right can change or hand over what the left reads, and against a short literal the
            // length and then the bytes word by word, with no call (a checker's `kind == "let"`).
            ExprKind::Cmp(op, l, r) if matches!(l.ty, Ty::Str | Ty::Bytes) => {
                let static_left = matches!(l.kind, ExprKind::Str(_));
                let (a, a_owned) = if !static_left && (mutates(r) || hands_over(self.program, r)) {
                    (self.expr(l)[0], true)
                } else {
                    let (v, owned) = self.borrow_text(l);
                    (v, owned)
                };
                let (c, c_owned) = self.borrow_text(r);
                let literal = match (&l.kind, &r.kind) {
                    (_, ExprKind::Str(s)) => Some((a, s.as_bytes())),
                    (ExprKind::Str(s), _) => Some((c, s.as_bytes())),
                    _ => None,
                };
                let v = match (op, literal) {
                    (CmpOp::Eq | CmpOp::Ne, Some((x, s))) if s.len() <= TEXT_INLINE_EQ => {
                        let same = self.text_is(x, s);
                        if *op == CmpOp::Ne {
                            self.b.ins().bxor_imm_u(same, 1)
                        } else {
                            same
                        }
                    }
                    (CmpOp::Eq | CmpOp::Ne, _) => {
                        let same = self.call_rt("anvil_str_eq", &[a, c]).unwrap();
                        let cc = if *op == CmpOp::Eq { IntCC::NotEqual } else { IntCC::Equal };
                        self.b.ins().icmp_imm_s(cc, same, 0)
                    }
                    _ => self.scalar_cmp(*op, &l.ty, a, c),
                };
                if a_owned {
                    self.release_one(a);
                }
                if c_owned {
                    self.release_one(c);
                }
                vec![v]
            }
            ExprKind::Cmp(op @ (CmpOp::Eq | CmpOp::Ne), l, r) if divides(l, r).is_some() => {
                let (x, d) = divides(l, r).unwrap();
                let x = self.expr(x)[0];
                let whole = self.divisible(x, d);
                if let Some(c) = self.be.c.as_mut() {
                    c.multiples += 1;
                }
                vec![if *op == CmpOp::Ne { self.b.ins().bxor_imm_u(whole, 1) } else { whole }]
            }
            ExprKind::Cmp(op, l, r) => {
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                let v = self.scalar_cmp(*op, &l.ty, a, c);
                if matches!(l.ty, Ty::Bytes | Ty::Str) {
                    self.release_one(a);
                    self.release_one(c);
                }
                vec![v]
            }
            ExprKind::Cond { cond, then, otherwise, .. } => {
                let c = self.expr(cond)[0];
                let (yes, no, merge) = (self.b.create_block(), self.b.create_block(), self.b.create_block());
                let lay = self.layout(&e.ty);
                let out: Vec<Value> = lay.iter().map(|s| self.b.append_block_param(merge, s.ty)).collect();
                self.b.ins().brif(c, yes, &[], no, &[]);
                self.branching += 1;
                for (block, branch) in [(yes, then), (no, otherwise)] {
                    self.b.switch_to_block(block);
                    self.b.seal_block(block);
                    let v = self.expr(branch);
                    self.b.ins().jump(merge, &args(&v));
                }
                self.branching -= 1;
                self.b.switch_to_block(merge);
                self.b.seal_block(merge);
                out
            }
            // A right side that only compares numbers and flags already at hand cannot fail or
            // change anything, so working it out when the left decides alone is the same: both
            // sides and one `&` or `|`, with no branch on data nothing predicts (a sort's
            // `ka < kb || (ka == kb && ia > ib)`).
            ExprKind::And(l, r) | ExprKind::Or(l, r) if plain_test(r) => {
                let a = self.expr(l)[0];
                let c = self.expr(r)[0];
                vec![if matches!(e.kind, ExprKind::And(..)) { self.b.ins().band(a, c) } else { self.b.ins().bor(a, c) }]
            }
            ExprKind::And(l, r) | ExprKind::Or(l, r) => {
                let is_and = matches!(e.kind, ExprKind::And(..));
                let a = self.expr(l)[0];
                let rhs = self.b.create_block();
                let merge = self.b.create_block();
                let res = self.b.append_block_param(merge, types::I8);
                if is_and {
                    self.b.ins().brif(a, rhs, &[], merge, &args(&[a]));
                } else {
                    self.b.ins().brif(a, merge, &args(&[a]), rhs, &[]);
                }
                self.b.switch_to_block(rhs);
                self.b.seal_block(rhs);
                self.branching += 1;
                let c = self.expr(r)[0];
                self.branching -= 1;
                self.b.ins().jump(merge, &args(&[c]));
                self.b.switch_to_block(merge);
                self.b.seal_block(merge);
                vec![res]
            }
            ExprKind::Not(x) => {
                let v = self.expr(x)[0];
                vec![self.b.ins().bxor_imm_u(v, 1)]
            }
            ExprKind::INeg { e: x, overflow } => {
                let v = self.expr(x)[0];
                let is_min = self.b.ins().icmp_imm_s(IntCC::Equal, v, i64::MIN);
                self.panic_if(is_min, overflow);
                vec![self.b.ins().ineg(v)]
            }
            ExprKind::FNeg(x) => {
                let v = self.expr(x)[0];
                vec![self.b.ins().fneg(v)]
            }
            ExprKind::Builtin(bi, bargs) => self.builtin(bi, bargs, &e.ty),
        }
    }

    /// Pointer to a type info (or any data object).
    fn data_ptr(&mut self, data: DataId) -> Value {
        let gv = self.be.module.declare_data_in_func(data, self.b.func);
        self.b.ins().symbol_value(I, gv)
    }

    /// Bytes per element of a map with keys `k` and values `v`: the key's slots, then the value's.
    fn pair_size(&self, k: &Ty, v: &Ty) -> i64 {
        (flat_len(self.program, k) + flat_len(self.program, v)) as i64 * SLOT
    }

    /// Bytes of a map element's key, which its value follows.
    fn key_size(&self, k: &Ty) -> i64 {
        flat_len(self.program, k) as i64 * SLOT
    }

    /// The runtime's shape of a map key (see AnvMap in the runtime): bit i set when slot i holds a
    /// str or bytes pointer, and the number of slots less one from bit 32 on. The checker allows
    /// only keys of numbers and texts, at most MAX_KEY_PARTS of them.
    fn key_shape(&self, kt: &Ty) -> i64 {
        let lay = self.layout(kt);
        assert!(
            !lay.is_empty() && lay.len() <= MAX_KEY_PARTS && lay.iter().all(|s| s.ty == I),
            "map key {kt:?} has no runtime shape"
        );
        let text = lay.iter().enumerate().filter(|(_, s)| s.heap).fold(0i64, |m, (i, _)| m | 1 << i);
        ((lay.len() as i64 - 1) << 32) | text
    }

    /// Address of element `i` (in bounds) of an array or map with `size`-byte elements.
    fn elem_at(&mut self, arr: Value, i: Value, size: i64) -> Value {
        let data = self.b.ins().load(I, self.header, arr, ARR_DATA);
        let offset = self.b.ins().imul_imm_s(i, size);
        self.b.ins().iadd(data, offset)
    }

    /// Index of `key` in map `m`, or -(where it would go) - 1; and the key as
    /// `anvil_map_insert_slot` takes it: its one slot, or the address of its slots (a tuple's).
    fn map_find(&mut self, m: Value, kt: &Ty, key: &[Value]) -> (Value, Value) {
        if let [one] = key {
            // Bytes are kept as text is, and compared and hashed byte by byte alike.
            let name = if matches!(*kt, Ty::Str | Ty::Bytes) { "anvil_map_find_str" } else { "anvil_map_find_i64" };
            return (self.call_rt(name, &[m, *one]).unwrap(), *one);
        }
        let bytes = (key.len() as i64 * SLOT) as u32;
        let slot = self.b.create_sized_stack_slot(StackSlotData::new(StackSlotKind::ExplicitSlot, bytes, 3));
        let addr = self.b.ins().stack_addr(I, slot, 0);
        self.store(addr, key);
        (self.call_rt("anvil_map_find_key", &[m, addr]).unwrap(), addr)
    }

    /// The read of place `path` in local `l` as an expression: its fields and elements, from the
    /// local itself.
    fn place_read(&self, l: LocalId, path: &[Step]) -> Expr {
        let mut e = Expr { kind: ExprKind::Local(l), ty: self.local_types[l].clone() };
        for step in path {
            e = match step {
                Step::Field(i) => {
                    let Ty::Struct(sid) = e.ty else { unreachable!("field of {:?}", e.ty) };
                    let ty = self.program.structs[sid].fields[*i].1.clone();
                    Expr { kind: ExprKind::Field(Box::new(e), *i), ty }
                }
                Step::Index { index, site } => {
                    let Ty::Array(elem) = &e.ty else { unreachable!("element of {:?}", e.ty) };
                    let ty = (**elem).clone();
                    let plain = !mutates(index);
                    let kind = ExprKind::Index {
                        base: Box::new(e),
                        index: Box::new(index.clone()),
                        site: site.clone(),
                        plain,
                    };
                    Expr { kind, ty }
                }
            };
        }
        e
    }

    /// A map key written as a slice of a text, `data[a..b]`: the text and the range, checked
    /// where the slice would be made, so the key is found without making it (round eighteen's
    /// window program spent 14% of its time making keys to look up). `later` is what the
    /// statement evaluates before the key is used: when it reads the text's local, which may move
    /// it, the key holds a reference of its own.
    fn slice_key(&mut self, key: &Expr, later: Option<&Expr>) -> Option<SliceKey> {
        let ExprKind::Slice { base, from, to, site } = &key.kind else { return None };
        if !matches!(base.ty, Ty::Str | Ty::Bytes) {
            return None;
        }
        let read_later = matches!(base.kind, ExprKind::Local(l) if later.is_some_and(|v| uses_local(v, l)));
        let (vals, owned) =
            if read_later || mutates(from) || mutates(to) { (self.expr(base), true) } else { self.borrow(base) };
        let from = self.expr(from)[0];
        let to = self.expr(to)[0];
        let site = self.str_obj(site);
        let is_str = base.ty == Ty::Str;
        let flag = self.b.ins().iconst(I, is_str as i64);
        self.call_rt("anvil_text_range", &[vals[0], from, to, flag, site]);
        Some(SliceKey { text: vals[0], owned, from, to, is_str, site })
    }

    fn find_slice(&mut self, m: Value, k: &SliceKey) -> Value {
        self.call_rt("anvil_map_find_slice", &[m, k.text, k.from, k.to]).unwrap()
    }

    /// The key itself, for a set that inserts it.
    fn make_slice_key(&mut self, k: &SliceKey) -> Value {
        let name = if k.is_str { "anvil_str_slice" } else { "anvil_bytes_slice" };
        self.call_rt(name, &[k.text, k.from, k.to, k.site]).unwrap()
    }

    fn end_slice_key(&mut self, k: SliceKey) {
        if k.owned {
            self.release_one(k.text);
        }
    }

    /// `Some(some())` when `found`, otherwise `None`, as values of Option enum `eid`.
    fn option(&mut self, eid: EnumId, found: Value, some: impl FnOnce(&mut Self) -> Vec<Value>) -> Vec<Value> {
        self.either(eid, found, (OPTION_SOME, some), (OPTION_NONE, |_: &mut Self| Vec::new()))
    }

    /// Variant `yes` of enum `eid` when `cond` holds, else variant `no`; each closure gives its
    /// variant's fields, computed in its own branch.
    fn either(
        &mut self,
        eid: EnumId,
        cond: Value,
        (yes_variant, yes_fields): (usize, impl FnOnce(&mut Self) -> Vec<Value>),
        (no_variant, no_fields): (usize, impl FnOnce(&mut Self) -> Vec<Value>),
    ) -> Vec<Value> {
        let lay = self.layout(&Ty::Enum(eid));
        let yes = self.b.create_block();
        let no = self.b.create_block();
        let merge = self.b.create_block();
        let out: Vec<Value> = lay.iter().map(|s| self.b.append_block_param(merge, s.ty)).collect();
        self.b.ins().brif(cond, yes, &[], no, &[]);
        self.b.switch_to_block(yes);
        self.b.seal_block(yes);
        let vals = yes_fields(self);
        let v = self.enum_value(eid, yes_variant, &vals);
        self.b.ins().jump(merge, &args(&v));
        self.b.switch_to_block(no);
        self.b.seal_block(no);
        let vals = no_fields(self);
        let v = self.enum_value(eid, no_variant, &vals);
        self.b.ins().jump(merge, &args(&v));
        self.b.switch_to_block(merge);
        self.b.seal_block(merge);
        out
    }

    /// `a == b` for two values of `ty` (I8 1 or 0). Floats compare as IEEE values.
    fn eq(&mut self, ty: &Ty, a: &[Value], b: &[Value]) -> Value {
        match ty {
            Ty::I64 | Ty::Bool => self.b.ins().icmp(IntCC::Equal, a[0], b[0]),
            Ty::F64(_) => self.b.ins().fcmp(FloatCC::Equal, a[0], b[0]),
            Ty::Str | Ty::Bytes => {
                let r = self.call_rt("anvil_str_eq", &[a[0], b[0]]).unwrap();
                self.b.ins().icmp_imm_s(IntCC::NotEqual, r, 0)
            }
            Ty::Array(_) | Ty::Map(..) => {
                let f = self.eq_helper(ty);
                let call = self.b.ins().call(f, &[a[0], b[0]]);
                self.b.inst_results(call)[0]
            }
            Ty::Struct(sid) => {
                let parts: Vec<Ty> = self.program.structs[*sid].fields.iter().map(|(_, t)| t.clone()).collect();
                let mut acc = self.b.ins().iconst(types::I8, 1);
                self.eq_parts(&parts, a, b, 0, &mut acc);
                acc
            }
            // Every variant's fields, each read from its slots: the slots of variants not in the
            // value hold zeros or the fields of the one that is, as the types the slots have, so
            // with equal tags all of it is equal exactly when that variant's fields are.
            Ty::Enum(eid) => {
                let variants = self.program.enums[*eid].variants.clone();
                let mut acc = self.b.ins().icmp(IntCC::Equal, a[0], b[0]);
                for (k, v) in variants.iter().enumerate() {
                    let parts: Vec<Ty> = v.fields.iter().map(|(_, t)| t.clone()).collect();
                    let start = 1 + enum_slots(self.program, *eid).1[k];
                    self.eq_parts(&parts, a, b, start, &mut acc);
                }
                acc
            }
            Ty::Void | Ty::Fn(_) | Ty::Param(_) | Ty::Error => unreachable!("== on {ty:?}"),
        }
    }

    /// `a op c` (`<`, `<=`, `>` or `>=`) on two tuples, flattened to their numbers and text: each
    /// pair in turn is tested for a difference (`!=`, so a NaN differs from itself), and the first
    /// that differs decides; when none does, the tuples are equal.
    fn tuple_order(&mut self, op: CmpOp, ty: &Ty, a: &[Value], c: &[Value]) -> Value {
        fn leaves(program: &Program, ty: &Ty, out: &mut Vec<Ty>) {
            match ty {
                Ty::Struct(sid) => program.structs[*sid].fields.iter().for_each(|(_, t)| leaves(program, t, out)),
                t => out.push(t.clone()),
            }
        }
        let mut parts = Vec::new();
        leaves(self.program, ty, &mut parts);
        // Numbers and flags only: no branch. From the last part back, each is before when it is
        // strictly so or equal with the rest before; a NaN is neither, so it decides `false` as
        // the first difference would. Not a select ("the rest when equal, else strictly before",
        // the same answer): MSVC makes that a branch, which data nothing predicts mispredicts
        // (routes 4% slower); and-then-or it makes a conditional move.
        if parts.iter().all(|t| matches!(t, Ty::I64 | Ty::F64(_) | Ty::Bool)) {
            let strict = match op {
                CmpOp::Lt | CmpOp::Le => CmpOp::Lt,
                CmpOp::Gt | CmpOp::Ge => CmpOp::Gt,
                CmpOp::Eq | CmpOp::Ne => unreachable!("tuples are equal by `eq`"),
            };
            let last = parts.len() - 1;
            let mut acc = self.scalar_cmp(op, &parts[last], a[last], c[last]);
            for k in (0..last).rev() {
                let before = self.scalar_cmp(strict, &parts[k], a[k], c[k]);
                let same = self.scalar_cmp(CmpOp::Eq, &parts[k], a[k], c[k]);
                let rest = self.b.ins().band(same, acc);
                acc = self.b.ins().bor(before, rest);
            }
            return acc;
        }
        let done = self.b.create_block();
        let out = self.b.append_block_param(done, types::I8);
        for (k, t) in parts.iter().enumerate() {
            let (x, y) = (a[k], c[k]);
            let (decide, next) = (self.b.create_block(), self.b.create_block());
            let (differ, order) = match t {
                Ty::Str | Ty::Bytes => {
                    let order = self.call_rt("anvil_str_cmp", &[x, y]).unwrap();
                    (self.b.ins().icmp_imm_s(IntCC::NotEqual, order, 0), Some(order))
                }
                Ty::F64(_) => (self.b.ins().fcmp(FloatCC::NotEqual, x, y), None),
                Ty::Array(_) => {
                    let same = self.eq(t, &[x], &[y]);
                    (self.b.ins().icmp_imm_s(IntCC::Equal, same, 0), None)
                }
                _ => (self.b.ins().icmp(IntCC::NotEqual, x, y), None),
            };
            self.b.ins().brif(differ, decide, &[], next, &[]);
            self.b.switch_to_block(decide);
            self.b.seal_block(decide);
            let v = match order {
                // The order is already known: its sign is the answer.
                Some(order) => {
                    let zero = self.b.ins().iconst(I, 0);
                    self.scalar_cmp(op, &Ty::I64, order, zero)
                }
                None => self.order_value(op, t, &[x], &[y]),
            };
            self.b.ins().jump(done, &args(&[v]));
            self.b.switch_to_block(next);
            self.b.seal_block(next);
        }
        let equal = self.b.ins().iconst(types::I8, matches!(op, CmpOp::Le | CmpOp::Ge) as i64);
        self.b.ins().jump(done, &args(&[equal]));
        self.b.switch_to_block(done);
        self.b.seal_block(done);
        out
    }

    /// `a op c` on two values of an ordered type, flattened.
    fn order_value(&mut self, op: CmpOp, ty: &Ty, a: &[Value], c: &[Value]) -> Value {
        match ty {
            Ty::Struct(_) => self.tuple_order(op, ty, a, c),
            Ty::Array(_) => {
                let f = self.ord_helper(op, ty);
                let call = self.b.ins().call(f, &[a[0], c[0]]);
                self.b.inst_results(call)[0]
            }
            Ty::Str | Ty::Bytes => {
                let order = self.call_rt("anvil_str_cmp", &[a[0], c[0]]).unwrap();
                let zero = self.b.ins().iconst(I, 0);
                self.scalar_cmp(op, &Ty::I64, order, zero)
            }
            _ => self.scalar_cmp(op, ty, a[0], c[0]),
        }
    }

    /// The generated helper saying whether the element of type `ty` at one address comes before
    /// the one at another, for `sorted`; declared on first use.
    fn less_helper(&mut self, ty: &Ty) -> FuncRef {
        let key = format!("{ty:?}");
        let id = match self.be.less_helpers.get(&key) {
            Some(id) => *id,
            None => {
                let sig = self.be.eq_signature();
                let name = format!("anvil_less_{}", self.be.less_helpers.len());
                let id = self.be.module.declare_function(&name, Linkage::Local, &sig).expect("declare less helper");
                self.be.less_helpers.insert(key, id);
                self.be.pending_less.push((id, ty.clone()));
                id
            }
        };
        self.be.module.declare_func_in_func(id, self.b.func)
    }

    /// The body of a `sorted` helper: the two elements, read where they are, compared with `<`.
    fn less_function(mut self, ty: &Ty) {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        let (pa, pc) = (self.b.block_params(entry)[0], self.b.block_params(entry)[1]);
        let lay = self.layout(ty);
        let a = self.load(pa, &lay);
        let c = self.load(pc, &lay);
        let less = self.order_value(CmpOp::Lt, ty, &a, &c);
        self.b.ins().return_(&[less]);
        self.b.seal_all_blocks();
        let config = self.be.module.isa().frontend_config();
        self.b.finalize(config);
    }

    /// The generated helper for `op` on an array type, declared on first use.
    fn ord_helper(&mut self, op: CmpOp, ty: &Ty) -> FuncRef {
        let key = format!("{op:?} {ty:?}");
        let id = match self.be.ord_helpers.get(&key) {
            Some(id) => *id,
            None => {
                let sig = self.be.eq_signature();
                let name = format!("anvil_ord_{}", self.be.ord_helpers.len());
                let id = self.be.module.declare_function(&name, Linkage::Local, &sig).expect("declare order helper");
                self.be.ord_helpers.insert(key, id);
                self.be.pending_ord.push((id, op, ty.clone()));
                id
            }
        };
        self.be.module.declare_func_in_func(id, self.b.func)
    }

    /// `a op c` on two arrays: the first pair of elements that differs (`!=`, so a NaN differs from
    /// itself) decides; when one is the start of the other, the shorter comes first.
    fn ord_function(mut self, op: CmpOp, ty: &Ty) {
        let Ty::Array(elem) = ty else { unreachable!("order helper for {ty:?}") };
        let elem = (**elem).clone();
        let size = elem_bytes(self.program, &elem);
        let lay = self.layout(&elem);
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        let (a, c) = (self.b.block_params(entry)[0], self.b.block_params(entry)[1]);
        let la = self.b.ins().load(I, self.header, a, OBJ_LEN);
        let lc = self.b.ins().load(I, self.header, c, OBJ_LEN);
        let shorter = self.b.ins().icmp(IntCC::SignedLessThan, la, lc);
        let n = self.b.ins().select(shorter, la, lc);
        let header = self.b.create_block();
        let body = self.b.create_block();
        let decide = self.b.create_block();
        let step = self.b.create_block();
        let lengths = self.b.create_block();
        let counter = self.b.declare_var(I);
        let zero = self.b.ins().iconst(I, 0);
        self.b.def_var(counter, zero);
        self.b.ins().jump(header, &[]);
        self.b.switch_to_block(header);
        let i = self.b.use_var(counter);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, i, n);
        self.b.ins().brif(more, body, &[], lengths, &[]);
        self.b.switch_to_block(body);
        self.b.seal_block(body);
        let i = self.b.use_var(counter);
        let pa = self.elem_at(a, i, size);
        let pc = self.elem_at(c, i, size);
        let va = self.load(pa, &lay);
        let vc = self.load(pc, &lay);
        let same = self.eq(&elem, &va, &vc);
        self.b.ins().brif(same, step, &[], decide, &[]);
        self.b.switch_to_block(decide);
        self.b.seal_block(decide);
        let v = self.order_value(op, &elem, &va, &vc);
        self.b.ins().return_(&[v]);
        self.b.switch_to_block(step);
        self.b.seal_block(step);
        let i = self.b.use_var(counter);
        let next = self.b.ins().iadd_imm_s(i, 1);
        self.b.def_var(counter, next);
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);
        self.b.switch_to_block(lengths);
        self.b.seal_block(lengths);
        let v = self.scalar_cmp(op, &Ty::I64, la, lc);
        self.b.ins().return_(&[v]);
        self.b.seal_all_blocks();
        let config = self.be.module.isa().frontend_config();
        self.b.finalize(config);
    }

    /// ANDs into `acc` the equality of consecutive `parts` of two flattened values, from `start`.
    fn eq_parts(&mut self, parts: &[Ty], a: &[Value], b: &[Value], start: usize, acc: &mut Value) {
        let mut at = start;
        for t in parts {
            let n = flat_len(self.program, t);
            let same = self.eq(t, &a[at..at + n], &b[at..at + n]);
            *acc = self.b.ins().band(*acc, same);
            at += n;
        }
    }

    /// The generated `==` helper for an array or map type, declared on first use.
    fn eq_helper(&mut self, ty: &Ty) -> FuncRef {
        let key = format!("{ty:?}");
        let id = match self.be.eq_helpers.get(&key) {
            Some(id) => *id,
            None => {
                let sig = self.be.eq_signature();
                let name = format!("anvil_eq_{}", self.be.eq_helpers.len());
                let id = self.be.module.declare_function(&name, Linkage::Local, &sig).expect("declare == helper");
                self.be.eq_helpers.insert(key, id);
                self.be.pending_eq.push((id, ty.clone()));
                id
            }
        };
        self.be.module.declare_func_in_func(id, self.b.func)
    }

    /// The worker of parallel_map for `elem` -> `ret`, declared now and generated after the functions.
    fn worker(&mut self, elem: &Ty, ret: &Ty) -> FuncRef {
        let key = format!("{elem:?} -> {ret:?}");
        let id = match self.be.workers.get(&key) {
            Some(id) => *id,
            None => {
                let sig = self.be.worker_signature();
                let name = format!("anvil_worker_{}", self.be.workers.len());
                let id = self.be.module.declare_function(&name, Linkage::Local, &sig).expect("declare worker");
                self.be.workers.insert(key, id);
                self.be.pending_workers.push((id, elem.clone(), ret.clone()));
                id
            }
        };
        self.be.module.declare_func_in_func(id, self.b.func)
    }

    /// The body of a worker: the function on each element of its share, in order, each result
    /// stored at its index in the output; it stops when the runtime says an earlier element panicked.
    fn worker_function(mut self, elem: &Ty, ret: &Ty) {
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        let p = self.b.block_params(entry).to_vec();
        let (f, input, out, base) = (p[0], p[1], p[2], p[3]);
        let lay = self.layout(elem);
        let ret_size = elem_bytes(self.program, ret);
        let mut sig = self.be.signature(self.program, std::iter::once(elem), ret);
        sig.params.insert(0, AbiParam::new(I));
        let sig = self.b.import_signature(sig);
        let limit = self.b.declare_var(I);
        let n = self.b.ins().load(I, self.header, input, OBJ_LEN);
        self.b.def_var(limit, n);
        let zero = self.b.ins().iconst(I, 0);
        self.counted_loop(zero, limit, &[], |g, j| {
            let go = g.call_rt("anvil_parallel_at", &[j]).unwrap();
            let work = g.b.create_block();
            let stop = g.b.create_block();
            g.b.ins().brif(go, work, &[], stop, &[]);
            g.b.switch_to_block(stop);
            g.b.seal_block(stop);
            g.b.ins().return_(&[]);
            g.b.switch_to_block(work);
            g.b.seal_block(work);
            let addr = g.elem_at(input, j, elem_bytes(g.program, elem));
            let vals = g.load(addr, &lay);
            g.retain(&lay, &vals);
            let code = g.b.ins().load(I, g.trusted, f, FN_CODE);
            let mut args = vec![f];
            args.extend(vals);
            let call = g.b.ins().call_indirect(sig, code, &args);
            let results = g.b.inst_results(call).to_vec();
            let i = g.b.ins().iadd(base, j);
            let dst = g.elem_at(out, i, ret_size);
            g.store(dst, &results);
        });
        self.b.ins().return_(&[]);
        self.b.seal_all_blocks();
        let config = self.be.module.isa().frontend_config();
        self.b.finalize(config);
    }

    /// The body of an `==` helper: same object, else same length and every element equal.
    fn eq_function(mut self, ty: &Ty) {
        let parts: Vec<Ty> = match ty {
            Ty::Array(elem) => vec![(**elem).clone()],
            Ty::Map(k, v) => vec![(**k).clone(), (**v).clone()],
            _ => unreachable!("== helper for {ty:?}"),
        };
        let size: i64 = match ty {
            Ty::Array(elem) => elem_bytes(self.program, elem),
            _ => parts.iter().map(|t| flat_len(self.program, t) as i64).sum::<i64>() * SLOT,
        };
        let lay: Vec<Scalar> = parts.iter().flat_map(|t| self.layout(t)).collect();
        let entry = self.b.create_block();
        self.b.append_block_params_for_function_params(entry);
        self.b.switch_to_block(entry);
        self.b.seal_block(entry);
        let (a, c) = (self.b.block_params(entry)[0], self.b.block_params(entry)[1]);
        let yes = self.b.create_block();
        let no = self.b.create_block();
        let not_same = self.b.create_block();
        let both = self.b.create_block();
        let same = self.b.ins().icmp(IntCC::Equal, a, c);
        self.b.ins().brif(same, yes, &[], not_same, &[]);
        // Different objects: a null one (an unused enum field) equals nothing else.
        self.b.switch_to_block(not_same);
        self.b.seal_block(not_same);
        let an = self.b.ins().icmp_imm_s(IntCC::Equal, a, 0);
        let cn = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
        let either = self.b.ins().bor(an, cn);
        self.b.ins().brif(either, no, &[], both, &[]);
        self.b.switch_to_block(both);
        self.b.seal_block(both);
        if let Ty::Map(..) = ty {
            self.call_rt("anvil_map_settle", &[a]);
            self.call_rt("anvil_map_settle", &[c]);
        }
        let la = self.b.ins().load(I, self.header, a, OBJ_LEN);
        let lc = self.b.ins().load(I, self.header, c, OBJ_LEN);
        let header = self.b.create_block();
        let body = self.b.create_block();
        let step = self.b.create_block();
        let counter = self.b.declare_var(I);
        let zero = self.b.ins().iconst(I, 0);
        self.b.def_var(counter, zero);
        let lens = self.b.ins().icmp(IntCC::NotEqual, la, lc);
        self.b.ins().brif(lens, no, &[], header, &[]);
        self.b.switch_to_block(header);
        let i = self.b.use_var(counter);
        let more = self.b.ins().icmp(IntCC::SignedLessThan, i, la);
        self.b.ins().brif(more, body, &[], yes, &[]);
        self.b.switch_to_block(body);
        self.b.seal_block(body);
        let i = self.b.use_var(counter);
        let pa = self.elem_at(a, i, size);
        let pc = self.elem_at(c, i, size);
        let va = self.load(pa, &lay);
        let vc = self.load(pc, &lay);
        let mut acc = self.b.ins().iconst(types::I8, 1);
        self.eq_parts(&parts, &va, &vc, 0, &mut acc);
        self.b.ins().brif(acc, step, &[], no, &[]);
        self.b.switch_to_block(step);
        self.b.seal_block(step);
        let i = self.b.use_var(counter);
        let next = self.b.ins().iadd_imm_s(i, 1);
        self.b.def_var(counter, next);
        self.b.ins().jump(header, &[]);
        self.b.seal_block(header);
        self.b.switch_to_block(yes);
        self.b.seal_block(yes);
        let t = self.b.ins().iconst(types::I8, 1);
        self.b.ins().return_(&[t]);
        self.b.switch_to_block(no);
        self.b.seal_block(no);
        let f = self.b.ins().iconst(types::I8, 0);
        self.b.ins().return_(&[f]);
        self.b.seal_all_blocks();
        let config = self.be.module.isa().frontend_config();
        self.b.finalize(config);
    }

    /// Flattened enum value: the tag, `given` for the variant's fields, zero everywhere else.
    fn enum_value(&mut self, eid: EnumId, variant: usize, given: &[Value]) -> Vec<Value> {
        let lay = self.layout(&Ty::Enum(eid));
        let start = 1 + enum_slots(self.program, eid).1[variant];
        let mut vals = vec![self.b.ins().iconst(I, variant as i64)];
        for (k, s) in lay.iter().enumerate().skip(1) {
            let v = match k.checked_sub(start).and_then(|i| given.get(i)) {
                Some(v) => *v,
                None => self.zero(*s),
            };
            vals.push(v);
        }
        vals
    }

    /// Whether `x` is a multiple of `d` (2 or more), with no division: `d` is `odd << s`, and a
    /// multiple of both is a multiple of their product. A multiple of 2^s has its low s bits 0.
    /// The multiples of the odd part, -A..=A times it with A = (2^63 - 1) / odd, are the only
    /// numbers its inverse modulo 2^64 takes to -A..=A (the inverse is a one-to-one wrapping
    /// multiply), so adding A puts exactly them at 0..=2A, unsigned. MSVC worked the remainder
    /// out whole, two multiplies and shifts where one multiply does (a `keep` of `v % 7 != 0`).
    fn divisible(&mut self, x: Value, d: u64) -> Value {
        let s = d.trailing_zeros();
        let odd = d >> s;
        let mut whole = self.b.ins().iconst(types::I8, 1);
        if s > 0 {
            let low = self.b.ins().band_imm_u(x, ((1u64 << s) - 1) as i64);
            whole = self.b.ins().icmp_imm_s(IntCC::Equal, low, 0);
        }
        if odd > 1 {
            let reach = i64::MAX as u64 / odd;
            let times = self.b.ins().imul_imm_s(x, odd_inverse(odd) as i64);
            let moved = self.b.ins().iadd_imm_s(times, reach as i64);
            let bound = self.b.ins().iconst(I, (2 * reach) as i64);
            let within = self.b.ins().icmp(IntCC::UnsignedLessThanOrEqual, moved, bound);
            whole = if s > 0 { self.b.ins().band(whole, within) } else { within };
        }
        whole
    }

    /// An owned str holding the text of `e` (as print shows it).
    /// `a op c` on a number, a boolean, bytes or text, which it leaves as they are.
    fn scalar_cmp(&mut self, op: CmpOp, ty: &Ty, a: Value, c: Value) -> Value {
        let icc = match op {
            CmpOp::Eq => IntCC::Equal,
            CmpOp::Ne => IntCC::NotEqual,
            CmpOp::Lt => IntCC::SignedLessThan,
            CmpOp::Le => IntCC::SignedLessThanOrEqual,
            CmpOp::Gt => IntCC::SignedGreaterThan,
            CmpOp::Ge => IntCC::SignedGreaterThanOrEqual,
        };
        match ty {
            Ty::F64(_) => {
                let cc = match op {
                    CmpOp::Eq => FloatCC::Equal,
                    CmpOp::Ne => FloatCC::NotEqual,
                    CmpOp::Lt => FloatCC::LessThan,
                    CmpOp::Le => FloatCC::LessThanOrEqual,
                    CmpOp::Gt => FloatCC::GreaterThan,
                    CmpOp::Ge => FloatCC::GreaterThanOrEqual,
                };
                self.b.ins().fcmp(cc, a, c)
            }
            Ty::Bytes if matches!(op, CmpOp::Eq | CmpOp::Ne) => {
                let same = self.call_rt("anvil_str_eq", &[a, c]).unwrap();
                self.b.ins().icmp_imm_s(icc, same, 1)
            }
            // Natively bytes are text's objects, ordered byte by byte alike.
            Ty::Str | Ty::Bytes => {
                let order = self.call_rt("anvil_str_cmp", &[a, c]).unwrap();
                self.b.ins().icmp_imm_s(icc, order, 0)
            }
            _ => self.b.ins().icmp(icc, a, c),
        }
    }

    /// Appends `piece` to `cur`, which the append takes: text and bytes as they are, a number as its
    /// digits, anything else as its text.
    /// `cur + s[from..to]`, `cur` handed over and `s` text or bytes (`text_slice`): the range goes
    /// onto the end of `cur` with no slice of its own made.
    fn append_slice(&mut self, cur: Value, slice: &Expr) -> Value {
        let ExprKind::Slice { base, from, to, site } = &slice.kind else { unreachable!("not a slice") };
        let (vals, owned) = if mutates(from) || mutates(to) { (self.expr(base), true) } else { self.borrow(base) };
        let f = self.expr(from)[0];
        let t = self.expr(to)[0];
        let s = self.str_obj(site);
        let name = if base.ty == Ty::Str { "anvil_str_append_slice" } else { "anvil_bytes_append_slice" };
        let out = self.call_rt(name, &[cur, vals[0], f, t, s]).unwrap();
        if owned {
            self.release_one(vals[0]);
        }
        out
    }

    fn append_piece(&mut self, cur: Value, piece: &Expr) -> Value {
        if text_slice(piece) {
            return self.append_slice(cur, piece);
        }
        if piece.ty == Ty::I64 {
            let v = self.expr(piece)[0];
            return self.call_rt("anvil_str_append_i64", &[cur, v]).unwrap();
        }
        // One byte goes onto the end as it is, with no bytes of its own made for it.
        if let ExprKind::Builtin(Builtin::ToByte { site }, args) = &piece.kind {
            let v = self.expr(&args[0])[0];
            let s = self.str_obj(site);
            return self.call_rt("anvil_bytes_append_byte", &[cur, v, s]).unwrap();
        }
        let (t, owned) =
            if matches!(piece.ty, Ty::Str | Ty::Bytes) { self.text_piece(piece) } else { (self.text(piece), true) };
        self.append_text(cur, t, owned)
    }

    fn text(&mut self, e: &Expr) -> Value {
        let v = self.expr(e);
        self.text_of(&e.ty, &v)
    }

    /// `v` of type `ty` as `print` writes it: owned text, `v` itself for text.
    fn text_of(&mut self, ty: &Ty, v: &[Value]) -> Value {
        match ty {
            Ty::Str => v[0],
            Ty::I64 => self.call_rt("anvil_str_from_i64", v).unwrap(),
            Ty::Bool => {
                let wide = self.b.ins().uextend(I, v[0]);
                self.call_rt("anvil_str_from_bool", &[wide]).unwrap()
            }
            Ty::F64(u) => {
                let digits = self.call_rt("anvil_str_from_f64", v).unwrap();
                if u.is_dimensionless() {
                    return digits;
                }
                let unit = self.str_obj(&format!(" {u}"));
                let joined = self.call_rt("anvil_str_concat", &[digits, unit]).unwrap();
                self.release_one(digits);
                joined
            }
            t => unreachable!("text of {t:?}"),
        }
    }

    fn builtin(&mut self, bi: &Builtin, bargs: &[Expr], ty: &Ty) -> Vec<Value> {
        match bi {
            Builtin::StrContains | Builtin::StrFind | Builtin::StrStartsWith | Builtin::StrEndsWith => {
                let s = self.expr(&bargs[0])[0];
                let t = self.expr(&bargs[1])[0];
                let name = match bi {
                    Builtin::StrStartsWith => "anvil_str_starts",
                    Builtin::StrEndsWith => "anvil_str_ends",
                    _ => "anvil_str_find",
                };
                let r = self.call_rt(name, &[s, t]).unwrap();
                self.release_one(s);
                self.release_one(t);
                return match bi {
                    Builtin::StrFind => {
                        let Ty::Enum(eid) = ty else { unreachable!() };
                        let found = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, r, 0);
                        self.option(*eid, found, |_| vec![r])
                    }
                    Builtin::StrContains => vec![self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, r, 0)],
                    _ => vec![self.b.ins().icmp_imm_s(IntCC::NotEqual, r, 0)],
                };
            }
            Builtin::StrSplit { message } => {
                let s = self.expr(&bargs[0])[0];
                let sep = self.expr(&bargs[1])[0];
                let info = self.be.type_info(self.program, &Ty::Str);
                let ti = self.data_ptr(info);
                let m = self.str_obj(message);
                let out = self.call_rt("anvil_str_split", &[s, sep, ti, m]).unwrap();
                self.release_one(s);
                self.release_one(sep);
                return vec![out];
            }
            Builtin::MapHas | Builtin::MapGet => {
                let (vals, owned) =
                    if mutates(&bargs[1]) { (self.expr(&bargs[0]), true) } else { self.borrow(&bargs[0]) };
                let m = vals[0];
                let Ty::Map(kt, vt) = &bargs[0].ty else { unreachable!() };
                let (kt, vt) = ((**kt).clone(), (**vt).clone());
                let at = match self.slice_key(&bargs[1], None) {
                    Some(sk) => {
                        let at = self.find_slice(m, &sk);
                        self.end_slice_key(sk);
                        at
                    }
                    None => {
                        let key = self.expr(&bargs[1]);
                        let at = self.map_find(m, &kt, &key).0;
                        let klay = self.layout(&kt);
                        self.release(&klay, &key);
                        at
                    }
                };
                let found = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, at, 0);
                let out = if let Builtin::MapHas = bi {
                    vec![found]
                } else {
                    let Ty::Enum(eid) = ty else { unreachable!() };
                    let size = self.pair_size(&kt, &vt);
                    let koff = self.key_size(&kt);
                    self.option(*eid, found, |g| {
                        let addr = g.elem_at(m, at, size);
                        let vaddr = g.b.ins().iadd_imm_s(addr, koff);
                        let vlay = g.layout(&vt);
                        let v = g.load(vaddr, &vlay);
                        g.retain(&vlay, &v);
                        v
                    })
                };
                if owned {
                    self.release_one(m);
                }
                return out;
            }
            Builtin::MapKeys | Builtin::MapValues => {
                let (vals, owned) = self.borrow(&bargs[0]);
                let m = vals[0];
                let Ty::Map(kt, vt) = &bargs[0].ty else { unreachable!() };
                let (part, offset) =
                    if let Builtin::MapKeys = bi { ((**kt).clone(), 0) } else { ((**vt).clone(), self.key_size(kt)) };
                let size = self.pair_size(kt, vt);
                self.call_rt("anvil_map_settle", &[m]);
                let part_size = elem_bytes(self.program, &part);
                let info = self.be.type_info(self.program, &part);
                let ti = self.data_ptr(info);
                let len = self.b.ins().load(I, self.header, m, OBJ_LEN);
                let out = self.call_rt("anvil_arr_new", &[ti, len]).unwrap();
                let limit = self.b.declare_var(I);
                self.b.def_var(limit, len);
                let zero = self.b.ins().iconst(I, 0);
                let lay = self.layout(&part);
                self.counted_loop(zero, limit, &[], |g, i| {
                    let addr = g.elem_at(m, i, size);
                    let addr = g.b.ins().iadd_imm_s(addr, offset);
                    let v = g.load(addr, &lay);
                    g.retain(&lay, &v);
                    let slot = g.push_slot(out, part_size);
                    g.store(slot, &v);
                });
                if owned {
                    self.release_one(m);
                }
                return vec![out];
            }
            Builtin::Print | Builtin::EPrint => {
                // Numbers and bools are written without building a str: print never allocates.
                let stream = self.b.ins().iconst(I, matches!(bi, Builtin::EPrint) as i64);
                match &bargs[0].ty {
                    Ty::I64 => {
                        let v = self.expr(&bargs[0]);
                        self.call_rt("anvil_print_i64", &[v[0], stream]);
                    }
                    Ty::Bool => {
                        let v = self.expr(&bargs[0]);
                        let wide = self.b.ins().uextend(I, v[0]);
                        self.call_rt("anvil_print_bool", &[wide, stream]);
                    }
                    Ty::F64(u) => {
                        let v = self.expr(&bargs[0]);
                        let unit = if u.is_dimensionless() { String::new() } else { format!(" {u}") };
                        let unit = self.str_obj(&unit);
                        self.call_rt("anvil_print_f64", &[v[0], unit, stream]);
                    }
                    _ => {
                        let (t, owned) = self.borrow(&bargs[0]);
                        self.call_rt("anvil_print_line", &[t[0], stream]);
                        if owned {
                            self.release_one(t[0]);
                        }
                    }
                }
                return Vec::new();
            }
            Builtin::Args => {
                let info = self.be.type_info(self.program, &Ty::Str);
                let ti = self.data_ptr(info);
                return vec![self.call_rt("anvil_args", &[ti]).unwrap()];
            }
            Builtin::ReadLine { message } => {
                let Ty::Enum(eid) = ty else { unreachable!() };
                let m = self.str_obj(message);
                let line = self.call_rt("anvil_read_line", &[m]).unwrap();
                let got = self.b.ins().icmp_imm_s(IntCC::NotEqual, line, 0);
                return self.option(*eid, got, |_| vec![line]);
            }
            Builtin::PrintRaw | Builtin::EPrintRaw => {
                let (t, owned) = self.borrow(&bargs[0]);
                let f = if matches!(bi, Builtin::PrintRaw) { "anvil_print_raw" } else { "anvil_eprint_raw" };
                self.call_rt(f, &[t[0]]);
                if owned {
                    self.release_one(t[0]);
                }
                return Vec::new();
            }
            Builtin::Panic { site } => {
                let (m, _) = self.borrow(&bargs[0]);
                let s = self.str_obj(site);
                self.call_rt("anvil_panic_at", &[m[0], s]);
                return Vec::new();
            }
            Builtin::ReadStdin => return vec![self.call_rt("anvil_read_stdin", &[]).unwrap()],
            Builtin::Exit { site } => {
                let code = self.expr(&bargs[0])[0];
                let s = self.str_obj(site);
                self.call_rt("anvil_exit_now", &[code, s]);
                return Vec::new();
            }
            Builtin::Env => {
                let Ty::Enum(eid) = ty else { unreachable!() };
                let name = self.expr(&bargs[0])[0];
                let v = self.call_rt("anvil_env", &[name]).unwrap();
                self.release_one(name);
                let got = self.b.ins().icmp_imm_s(IntCC::NotEqual, v, 0);
                return self.option(*eid, got, |_| vec![v]);
            }
            Builtin::ListDir => {
                let Ty::Enum(eid) = ty else { unreachable!() };
                let path = self.expr(&bargs[0])[0];
                let info = self.be.type_info(self.program, &Ty::Str);
                let ti = self.data_ptr(info);
                let r = self.call_rt("anvil_list_dir", &[path, ti]).unwrap();
                self.release_one(path);
                let ok = self.b.ins().icmp_imm_s(IntCC::NotEqual, r, 0);
                return self.either(
                    *eid,
                    ok,
                    (RESULT_OK, |_: &mut Self| vec![r]),
                    (RESULT_ERR, |g: &mut Self| vec![g.call_rt("anvil_file_error", &[]).unwrap()]),
                );
            }
            Builtin::ReadFile | Builtin::ReadBytes | Builtin::WriteFile | Builtin::WriteBytes => {
                // The runtime answers a str (null on failure) or the bytes written (-1); the
                // FileError variant of a failure is asked for after.
                let Ty::Enum(eid) = ty else { unreachable!() };
                let path = self.expr(&bargs[0])[0];
                let (r, ok) = if let Builtin::ReadFile | Builtin::ReadBytes = bi {
                    let name = if let Builtin::ReadFile = bi { "anvil_read_file" } else { "anvil_read_bytes" };
                    let r = self.call_rt(name, &[path]).unwrap();
                    (r, self.b.ins().icmp_imm_s(IntCC::NotEqual, r, 0))
                } else {
                    let text = self.expr(&bargs[1])[0];
                    let r = self.call_rt("anvil_write_file", &[path, text]).unwrap();
                    self.release_one(text);
                    (r, self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, r, 0))
                };
                self.release_one(path);
                return self.either(
                    *eid,
                    ok,
                    (RESULT_OK, |_: &mut Self| vec![r]),
                    (RESULT_ERR, |g: &mut Self| vec![g.call_rt("anvil_file_error", &[]).unwrap()]),
                );
            }
            Builtin::StrParseI64 | Builtin::Len if self.line_views.contains_key(&local_named(&bargs[0])) => {
                let (text, from, to) = self.line_view(&bargs[0]).expect("a line view");
                if let Builtin::Len = bi {
                    return vec![self.b.ins().isub(to, from)];
                }
                let Ty::Enum(eid) = ty else { unreachable!("parse_i64 gives an option") };
                let v = self.call_rt("anvil_str_parse_i64_range", &[text, from, to]).unwrap();
                let ok = self.call_rt("anvil_parse_ok", &[]).unwrap();
                let ok = self.b.ins().icmp_imm_s(IntCC::NotEqual, ok, 0);
                return self.option(*eid, ok, |_| vec![v]);
            }
            Builtin::StrParseI64 | Builtin::Len if self.view_element(&bargs[0]).is_some() => {
                let view = self.view_element(&bargs[0]).unwrap();
                return self.view_builtin(bi, view, ty);
            }
            Builtin::StrTrim | Builtin::StrParseI64 | Builtin::StrParseF64 => {
                // Read where it is, as `len` reads: a piece of a held array takes no count.
                let (vals, owned) = self.borrow(&bargs[0]);
                let s = vals[0];
                let out = match bi {
                    Builtin::StrTrim => vec![self.call_rt("anvil_str_trim", &[s]).unwrap()],
                    _ => {
                        let Ty::Enum(eid) = ty else { unreachable!() };
                        let name =
                            if let Builtin::StrParseI64 = bi { "anvil_str_parse_i64" } else { "anvil_str_parse_f64" };
                        let v = self.call_rt(name, &[s]).unwrap();
                        let ok = self.call_rt("anvil_parse_ok", &[]).unwrap();
                        let ok = self.b.ins().icmp_imm_s(IntCC::NotEqual, ok, 0);
                        self.option(*eid, ok, |_| vec![v])
                    }
                };
                if owned {
                    self.release_one(s);
                }
                return out;
            }
            Builtin::SaturatingAdd | Builtin::SaturatingSub | Builtin::SaturatingMul => {
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                let (sum, of) = match bi {
                    Builtin::SaturatingAdd => self.b.ins().sadd_overflow(a, c),
                    Builtin::SaturatingSub => self.b.ins().ssub_overflow(a, c),
                    _ => self.b.ins().smul_overflow(a, c),
                };
                // Past which end: a sum goes the way of `c`, a difference the other way, and a
                // product is negative when the signs differ.
                let negative = match bi {
                    Builtin::SaturatingAdd => self.b.ins().icmp_imm_s(IntCC::SignedLessThan, c, 0),
                    Builtin::SaturatingSub => self.b.ins().icmp_imm_s(IntCC::SignedGreaterThan, c, 0),
                    _ => {
                        let signs = self.b.ins().bxor(a, c);
                        self.b.ins().icmp_imm_s(IntCC::SignedLessThan, signs, 0)
                    }
                };
                let min = self.b.ins().iconst(types::I64, i64::MIN);
                let max = self.b.ins().iconst(types::I64, i64::MAX);
                let end = self.b.ins().select(negative, min, max);
                return vec![self.b.ins().select(of, end, sum)];
            }
            Builtin::CheckedAdd | Builtin::CheckedSub | Builtin::CheckedMul => {
                let Ty::Enum(eid) = ty else { unreachable!("checked arithmetic gives an Option") };
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                let (v, of) = match bi {
                    Builtin::CheckedAdd => self.b.ins().sadd_overflow(a, c),
                    Builtin::CheckedSub => self.b.ins().ssub_overflow(a, c),
                    _ => self.b.ins().smul_overflow(a, c),
                };
                let fits = self.b.ins().icmp_imm_s(IntCC::Equal, of, 0);
                return self.option(*eid, fits, |_| vec![v]);
            }
            Builtin::CheckedDiv => {
                let Ty::Enum(eid) = ty else { unreachable!("checked arithmetic gives an Option") };
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                // Some unless the divisor is 0 or the quotient is MIN / -1; it is only computed then.
                let zero = self.b.ins().icmp_imm_s(IntCC::Equal, c, 0);
                let at_min = self.b.ins().icmp_imm_s(IntCC::Equal, a, i64::MIN);
                let minus_one = self.b.ins().icmp_imm_s(IntCC::Equal, c, -1);
                let past = self.b.ins().band(at_min, minus_one);
                let bad = self.b.ins().bor(zero, past);
                let fine = self.b.ins().icmp_imm_s(IntCC::Equal, bad, 0);
                return self.option(*eid, fine, |g| vec![g.b.ins().sdiv(a, c)]);
            }
            Builtin::CheckedNeg => {
                let Ty::Enum(eid) = ty else { unreachable!("checked arithmetic gives an Option") };
                let a = self.expr(&bargs[0])[0];
                let fits = self.b.ins().icmp_imm_s(IntCC::NotEqual, a, i64::MIN);
                return self.option(*eid, fits, |g| vec![g.b.ins().ineg(a)]);
            }
            Builtin::SaturatingPow { site } => {
                let a = self.expr(&bargs[0])[0];
                let n = self.expr(&bargs[1])[0];
                let s = self.str_obj(site);
                return vec![self.call_rt("anvil_saturating_pow", &[a, n, s]).unwrap()];
            }
            Builtin::WrappingAdd | Builtin::WrappingSub | Builtin::WrappingMul | Builtin::MulHi => {
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                return vec![match bi {
                    Builtin::WrappingAdd => self.b.ins().iadd(a, c),
                    Builtin::WrappingSub => self.b.ins().isub(a, c),
                    Builtin::MulHi => self.b.ins().smulhi(a, c),
                    _ => self.b.ins().imul(a, c),
                }];
            }
            Builtin::BytesWordAt { site } => {
                let (b, owned) = self.borrow(&bargs[0]);
                let at = self.expr(&bargs[1])[0];
                let len = self.len_of(b[0], unique::key_of(self.program, &bargs[0]));
                let room = self.b.ins().iadd_imm_s(len, -8);
                let short = self.b.ins().icmp_imm_s(IntCC::SignedLessThan, room, 0);
                let past = self.b.ins().icmp(IntCC::UnsignedGreaterThan, at, room);
                let bad = self.b.ins().bor(short, past);
                let (panic, fine) = (self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(panic);
                self.b.ins().brif(bad, panic, &[], fine, &[]);
                self.b.switch_to_block(panic);
                self.b.seal_block(panic);
                let where_ = self.str_obj(site);
                self.call_rt("anvil_panic_word_at", &[at, len, where_]);
                self.b.ins().trap(TrapCode::user(1).unwrap());
                self.b.switch_to_block(fine);
                self.b.seal_block(fine);
                if self.branching == 0 {
                    self.narrow_local(&bargs[1], (0, range::LONGEST));
                }
                let addr = self.b.ins().iadd(b[0], at);
                // Not on an eight-byte boundary, which a plain load would promise.
                let word = self.b.ins().load(I, MemFlagsData::new().with_notrap(), addr, STR_BYTES);
                if owned {
                    self.release_one(b[0]);
                }
                return vec![word];
            }
            Builtin::StrFindFrom { site } => {
                let s = self.expr(&bargs[0])[0];
                let t = self.expr(&bargs[1])[0];
                let at = self.expr(&bargs[2])[0];
                let where_ = self.str_obj(site);
                let r = self.call_rt("anvil_str_find_from", &[s, t, at, where_]).unwrap();
                self.release_one(s);
                self.release_one(t);
                let Ty::Enum(eid) = ty else { unreachable!() };
                let found = self.b.ins().icmp_imm_s(IntCC::SignedGreaterThanOrEqual, r, 0);
                return self.option(*eid, found, |_| vec![r]);
            }
            Builtin::AssertAll => {
                for part in bargs {
                    self.expr(part);
                }
                return Vec::new();
            }
            Builtin::AssertCmp { message, op } if matches!(bargs[0].ty, Ty::Bytes) => {
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                let holds = self.scalar_cmp(*op, &Ty::Bytes, a, c);
                self.release_one(a);
                self.release_one(c);
                let fail = self.b.ins().icmp_imm_s(IntCC::Equal, holds, 0);
                self.panic_if(fail, message);
                return Vec::new();
            }
            // Only the interpreter can write these, and it does so beside the panic.
            Builtin::AssertCmp { message, op } if !matches!(bargs[0].ty, Ty::I64 | Ty::F64(_) | Ty::Bool | Ty::Str) => {
                let ty = &bargs[0].ty;
                let a = self.expr(&bargs[0]);
                let c = self.expr(&bargs[1]);
                let same = self.eq(ty, &a, &c);
                let lay = self.layout(ty);
                self.release(&lay, &a);
                self.release(&lay, &c);
                let fail =
                    self.b.ins().icmp_imm_s(if *op == CmpOp::Eq { IntCC::Equal } else { IntCC::NotEqual }, same, 0);
                self.panic_if(fail, message);
                return Vec::new();
            }
            Builtin::AssertCmp { message, op } => {
                let ty = &bargs[0].ty;
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                let holds = self.scalar_cmp(*op, ty, a, c);
                let (fail, cont) = (self.b.create_block(), self.b.create_block());
                self.b.set_cold_block(fail);
                self.b.ins().brif(holds, cont, &[], fail, &[]);
                self.b.switch_to_block(fail);
                self.b.seal_block(fail);
                let (left, right) = (self.text_of(ty, &[a]), self.text_of(ty, &[c]));
                let m = self.str_obj(message);
                let is_text = self.b.ins().iconst(I, (*ty == Ty::Str) as i64);
                self.call_rt("anvil_panic_sides", &[m, left, right, is_text]);
                self.b.ins().trap(TrapCode::user(1).unwrap());
                self.b.switch_to_block(cont);
                self.b.seal_block(cont);
                if *ty == Ty::Str {
                    self.release_one(a);
                    self.release_one(c);
                }
                return Vec::new();
            }
            Builtin::BitLen => {
                let a = self.expr(&bargs[0])[0];
                let zeros = self.b.ins().clz(a);
                let all = self.b.ins().iconst(I, 64);
                return vec![self.b.ins().isub(all, zeros)];
            }
            Builtin::LeadingZeros => {
                let a = self.expr(&bargs[0])[0];
                return vec![self.b.ins().clz(a)];
            }
            Builtin::SwapBytes => {
                let a = self.expr(&bargs[0])[0];
                return vec![self.b.ins().bswap(a)];
            }
            Builtin::UnsignedLt => {
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                return vec![self.b.ins().icmp(IntCC::UnsignedLessThan, a, c)];
            }
            Builtin::TrailingZeros => {
                let a = self.expr(&bargs[0])[0];
                return vec![self.b.ins().ctz(a)];
            }
            Builtin::CountOnes => {
                let a = self.expr(&bargs[0])[0];
                return vec![self.b.ins().popcnt(a)];
            }
            Builtin::ToByte { site } => {
                let x = self.expr(&bargs[0])[0];
                let s = self.str_obj(site);
                return vec![self.call_rt("anvil_byte", &[x, s]).unwrap()];
            }
            Builtin::BytesOf { site } => {
                let xs = self.expr(&bargs[0])[0];
                let s = self.str_obj(site);
                let out = self.call_rt("anvil_bytes_of", &[xs, s]).unwrap();
                self.release_one(xs);
                return vec![out];
            }
            Builtin::ArrWordBytes { site } => {
                let ws = self.expr(&bargs[0])[0];
                let n = self.expr(&bargs[1])[0];
                let s = self.str_obj(site);
                let out = self.call_rt("anvil_word_bytes", &[ws, n, s]).unwrap();
                self.release_one(ws);
                return vec![out];
            }
            // A str object is valid bytes as it is.
            Builtin::StrToBytes => return self.expr(&bargs[0]),
            Builtin::StrReplace { message } => {
                let s = self.expr(&bargs[0])[0];
                let old = self.expr(&bargs[1])[0];
                let new = self.expr(&bargs[2])[0];
                let m = self.str_obj(message);
                let out = self.call_rt("anvil_str_replace", &[s, old, new, m]).unwrap();
                for v in [s, old, new] {
                    self.release_one(v);
                }
                return vec![out];
            }
            Builtin::StrUpper | Builtin::StrLower | Builtin::StrChars | Builtin::ArrReversed => {
                let x = self.expr(&bargs[0])[0];
                let out = match bi {
                    Builtin::StrChars => {
                        let info = self.be.type_info(self.program, &Ty::Str);
                        let ti = self.data_ptr(info);
                        self.call_rt("anvil_str_chars", &[x, ti]).unwrap()
                    }
                    Builtin::ArrReversed => self.call_rt("anvil_arr_reversed", &[x]).unwrap(),
                    _ => {
                        let upper = self.b.ins().iconst(I, matches!(bi, Builtin::StrUpper) as i64);
                        self.call_rt("anvil_str_case", &[x, upper]).unwrap()
                    }
                };
                self.release_one(x);
                return vec![out];
            }
            // Each worker gets its own copies of the function and of its share of xs (see anvil_host.c).
            Builtin::ParallelMap => {
                let xs = self.expr(&bargs[0])[0];
                let f = self.expr(&bargs[1])[0];
                let (Ty::Array(elem), Ty::Array(ret)) = (&bargs[0].ty, ty) else { unreachable!() };
                let worker = self.worker(elem, ret);
                let work = self.b.ins().func_addr(I, worker);
                let info = self.be.type_info(self.program, ret);
                let ti = self.data_ptr(info);
                let out = self.call_rt("anvil_parallel_map", &[xs, f, ti, work]).unwrap();
                self.release_one(xs);
                self.release_one(f);
                return vec![out];
            }
            // The runtime takes both references, appending in place when the left one is the only one.
            Builtin::ArrConcat { .. } => {
                let a = self.expr(&bargs[0])[0];
                let c = self.expr(&bargs[1])[0];
                return vec![self.call_rt("anvil_arr_concat", &[a, c]).unwrap()];
            }
            Builtin::ArrJoin => {
                let xs = self.expr(&bargs[0])[0];
                let sep = self.expr(&bargs[1])[0];
                let out = self.call_rt("anvil_arr_join", &[xs, sep]).unwrap();
                self.release_one(xs);
                self.release_one(sep);
                return vec![out];
            }
            Builtin::FloatFixed { message } => {
                let v = self.expr(&bargs[0])[0];
                let n = self.expr(&bargs[1])[0];
                let m = self.str_obj(message);
                return vec![self.call_rt("anvil_f64_fixed", &[v, n, m]).unwrap()];
            }
            Builtin::ArrSorted { message } => {
                let xs = self.expr(&bargs[0])[0];
                let Ty::Array(elem) = &bargs[0].ty else { unreachable!() };
                if !matches!(**elem, Ty::I64 | Ty::F64(_) | Ty::Str | Ty::Bytes) {
                    // Tuples and arrays: a merge sort calling the order of the element type.
                    // The runtime takes the reference, sorting in place when it is the only one.
                    let less = self.less_helper(elem);
                    let less = self.b.ins().func_addr(I, less);
                    return vec![self.call_rt("anvil_arr_sorted_by", &[xs, less]).unwrap()];
                }
                let kind = match **elem {
                    Ty::I64 => 0,
                    Ty::F64(_) => 1,
                    _ => 2,
                };
                let kind = self.b.ins().iconst(I, kind);
                let m = self.str_obj(message);
                // The runtime takes the reference, sorting in place when it is the only one.
                return vec![self.call_rt("anvil_arr_sorted", &[xs, kind, m]).unwrap()];
            }
            Builtin::BytesToStr => {
                let Ty::Enum(eid) = ty else { unreachable!() };
                let bs = self.expr(&bargs[0])[0];
                let s = self.call_rt("anvil_bytes_to_str", &[bs]).unwrap();
                self.release_one(bs);
                let ok = self.b.ins().icmp_imm_s(IntCC::NotEqual, s, 0);
                return self.option(*eid, ok, |_| vec![s]);
            }
            Builtin::BytesHex => {
                let bs = self.expr(&bargs[0])[0];
                let s = self.call_rt("anvil_bytes_hex", &[bs]).unwrap();
                self.release_one(bs);
                return vec![s];
            }
            Builtin::BytesToArray => {
                let bs = self.expr(&bargs[0])[0];
                let info = self.be.type_info(self.program, &Ty::I64);
                let ti = self.data_ptr(info);
                let out = self.call_rt("anvil_bytes_to_array", &[bs, ti]).unwrap();
                self.release_one(bs);
                return vec![out];
            }
            Builtin::ClockNs => return vec![self.call_rt("anvil_clock_ns", &[]).unwrap()],
            Builtin::Hw { op, call, site } => return self.hw(*op, call, site, bargs),
            // Each array of a value handed to a `var` parameter given one owner (copied if shared).
            Builtin::Owned { .. } => {
                let vals = self.expr(&bargs[0]);
                let slots = layout(self.program, &bargs[0].ty);
                return vals
                    .into_iter()
                    .zip(slots)
                    .map(|(v, s)| if s.heap { self.call_rt("anvil_arr_unique", &[v]).unwrap() } else { v })
                    .collect();
            }
            Builtin::BitField { offset, width, with, call, site } => {
                return vec![self.bit_field(*offset, *width, *with, call, site, bargs)]
            }
            Builtin::RandomF64 => return vec![self.call_rt("anvil_random_f64", &[]).unwrap()],
            Builtin::Len => {
                // str and arrays both keep their length at the same offset.
                let (vals, owned) = self.borrow(&bargs[0]);
                let len = self.len_of(vals[0], unique::key_of(self.program, &bargs[0]));
                if owned {
                    self.release_one(vals[0]);
                }
                return vec![len];
            }
            _ => {}
        }
        let x = self.expr(&bargs[0])[0];
        match bi {
            Builtin::Print
            | Builtin::Len
            | Builtin::StrContains
            | Builtin::StrFind
            | Builtin::StrStartsWith
            | Builtin::StrEndsWith
            | Builtin::StrSplit { .. }
            | Builtin::MapHas
            | Builtin::MapGet
            | Builtin::MapKeys
            | Builtin::MapValues
            | Builtin::ClockNs
            | Builtin::RandomF64
            | Builtin::Args
            | Builtin::ReadLine { .. }
            | Builtin::ReadFile
            | Builtin::WriteFile
            | Builtin::StrTrim
            | Builtin::StrParseI64
            | Builtin::StrParseF64
            | Builtin::WrappingAdd
            | Builtin::WrappingSub
            | Builtin::WrappingMul
            | Builtin::MulHi
            | Builtin::SaturatingAdd
            | Builtin::SaturatingSub
            | Builtin::SaturatingMul
            | Builtin::SaturatingPow { .. }
            | Builtin::CheckedAdd
            | Builtin::CheckedSub
            | Builtin::CheckedMul
            | Builtin::CheckedDiv
            | Builtin::CheckedNeg
            | Builtin::BitLen
            | Builtin::SwapBytes
            | Builtin::UnsignedLt
            | Builtin::LeadingZeros
            | Builtin::TrailingZeros
            | Builtin::CountOnes
            | Builtin::AssertCmp { .. }
            | Builtin::AssertAll
            | Builtin::StrFindFrom { .. }
            | Builtin::BytesWordAt { .. }
            | Builtin::BytesOf { .. }
            | Builtin::ToByte { .. }
            | Builtin::ArrWordBytes { .. }
            | Builtin::ReadBytes
            | Builtin::WriteBytes
            | Builtin::StrToBytes
            | Builtin::BytesToStr
            | Builtin::BytesHex
            | Builtin::BytesToArray
            | Builtin::StrReplace { .. }
            | Builtin::StrUpper
            | Builtin::StrLower
            | Builtin::StrChars
            | Builtin::ArrJoin
            | Builtin::ArrConcat { .. }
            | Builtin::FloatFixed { .. }
            | Builtin::ArrSorted { .. }
            | Builtin::ArrReversed
            | Builtin::EPrint
            | Builtin::PrintRaw
            | Builtin::EPrintRaw
            | Builtin::Panic { .. }
            | Builtin::ReadStdin
            | Builtin::Exit { .. }
            | Builtin::Env
            | Builtin::ListDir
            | Builtin::ParallelMap
            | Builtin::Hw { .. }
            | Builtin::BitField { .. }
            | Builtin::Owned { .. } => unreachable!(),
            Builtin::RandomBelow { site } => {
                let site = self.str_obj(site);
                vec![self.call_rt("anvil_random_below", &[x, site]).unwrap()]
            }
            Builtin::RandomSeed => {
                self.call_rt("anvil_random_seed", &[x]);
                Vec::new()
            }
            Builtin::Assert { message } => {
                let fail = self.b.ins().icmp_imm_s(IntCC::Equal, x, 0);
                self.panic_if(fail, message);
                Vec::new()
            }
            Builtin::Sqrt => vec![self.b.ins().sqrt(x)],
            Builtin::AbsI64 { message } => {
                let is_min = self.b.ins().icmp_imm_s(IntCC::Equal, x, i64::MIN);
                self.panic_if(is_min, message);
                vec![self.b.ins().iabs(x)]
            }
            Builtin::AbsF64 => vec![self.b.ins().fabs(x)],
            Builtin::ToF64 => vec![self.b.ins().fcvt_from_sint(types::F64, x)],
            Builtin::ToI64 { message } => {
                // Ordered comparisons are false for NaN, so NaN fails too.
                let lo = self.b.ins().f64const(TO_I64_MIN);
                let hi = self.b.ins().f64const(TO_I64_MAX_EXCLUSIVE);
                let ge = self.b.ins().fcmp(FloatCC::GreaterThanOrEqual, x, lo);
                let lt = self.b.ins().fcmp(FloatCC::LessThan, x, hi);
                let ok = self.b.ins().band(ge, lt);
                let fail = self.b.ins().icmp_imm_s(IntCC::Equal, ok, 0);
                self.panic_if(fail, message);
                vec![self.b.ins().fcvt_to_sint(types::I64, x)]
            }
        }
    }
}

/// Whether `e` is a slice of text or bytes, which an append can copy from in place.
fn text_slice(e: &Expr) -> bool {
    matches!(&e.kind, ExprKind::Slice { base, .. } if matches!(base.ty, Ty::Str | Ty::Bytes))
}

/// Whether evaluating `e` hands a reference over: a move or a take, anywhere in it, of a value
/// that holds one. A number's last read (`a` in `count(text: t, from: a, to: a + 8)`) is a move
/// that lets go of nothing, so it leaves the other arguments free to be passed with no count.
fn hands_over(program: &Program, e: &Expr) -> bool {
    let heap = || layout(program, &e.ty).iter().any(|s| s.heap);
    matches!(e.kind, ExprKind::Move(_) | ExprKind::Take { .. }) && heap()
        || children(e).into_iter().any(|c| hands_over(program, c))
}

/// A local, or a field of one (`index.text`, `a.b.c`): what `Gen::borrow` reads with no count.
fn local_place(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Local(_) => true,
        ExprKind::Field(base, _) => local_place(base),
        _ => false,
    }
}

/// For each function, the parameters holding function values that it calls, or hands on to a
/// parameter another function calls, and never sets: a function of the program's own, not a
/// literal. A copy of it handed a literal there calls the literal's code directly (or hands it on
/// to a copy of its own), which the C compiler can inline into the loop that calls it.
fn called_params(program: &Program) -> Vec<Vec<bool>> {
    fn calls(e: &Expr, p: LocalId, called: &[Vec<bool>]) -> bool {
        let names_p = |x: &Expr| matches!(x.kind, ExprKind::Local(l) | ExprKind::Move(l) if l == p);
        match &e.kind {
            ExprKind::CallValue(callee, _, _) if names_p(callee) => return true,
            ExprKind::Call(fid, args, _) if args.iter().zip(&called[*fid]).any(|(a, c)| *c && names_p(a)) => {
                return true;
            }
            _ => {}
        }
        children(e).into_iter().any(|c| calls(c, p, called))
    }
    /// Whether `stmts` call `p` (`.0`) and set it (`.1`).
    fn scan(stmts: &[Stmt], p: LocalId, known: &[Vec<bool>]) -> (bool, bool) {
        let (mut called, mut set) = (false, false);
        let mut expr = |e: &Expr| called |= calls(e, p, known);
        let mut blocks: Vec<&[Stmt]> = Vec::new();
        for s in stmts {
            match s {
                Stmt::Let(l, e) => {
                    set |= *l == p;
                    expr(e);
                }
                Stmt::Assign(l, path, e, _) => {
                    set |= *l == p;
                    for step in path {
                        if let Step::Index { index, .. } = step {
                            expr(index);
                        }
                    }
                    expr(e);
                }
                Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e),
                Stmt::If(c, a, b) => {
                    expr(c);
                    blocks.push(a);
                    blocks.push(b);
                }
                Stmt::While(c, b) => {
                    expr(c);
                    blocks.push(b);
                }
                Stmt::For(l, a, b, inner) => {
                    set |= *l == p;
                    expr(a);
                    expr(b);
                    blocks.push(inner);
                }
                Stmt::ForEach { var, held, iter, body } => {
                    set |= *var == p || *held == p;
                    expr(iter);
                    blocks.push(body);
                }
                Stmt::Match { held, scrutinee, arms } => {
                    set |= *held == p || arms.iter().any(|a| a.bindings.iter().any(|(_, l)| *l == p));
                    expr(scrutinee);
                    for a in arms {
                        blocks.push(&a.body);
                    }
                }
                Stmt::Return(None)
                | Stmt::Break
                | Stmt::Continue
                | Stmt::Reached(_)
                | Stmt::Line(_)
                | Stmt::Drop(_) => {}
            }
        }
        for b in blocks {
            let (c, w) = scan(b, p, known);
            called |= c;
            set |= w;
        }
        (called, set)
    }
    // None first; then, until nothing changes, those called or handed on to one found so far.
    let mut called: Vec<Vec<bool>> = program.funcs.iter().map(|f| vec![false; f.params.len()]).collect();
    loop {
        let mut changed = false;
        for (fid, f) in program.funcs.iter().enumerate() {
            if f.external.is_some() || f.captures.is_some() {
                continue;
            }
            for (k, p) in f.params.iter().enumerate() {
                if called[fid][k] || !matches!(f.locals[*p].ty, Ty::Fn(_)) {
                    continue;
                }
                if let (true, false) = scan(&f.body, *p, &called) {
                    called[fid][k] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            return called;
        }
    }
}

/// For each function, the parameters it can be handed borrowed: those holding references that it
/// only reads, never taking a place of, changing in place, holding or assigning, and never handing
/// over (`kept`) where the value is kept: an argument, a `let`, a return, a field of a new value.
/// Its caller keeps the value alive for the call, and a small reader (`byte_at(b, i)`) loses a
/// retain, a release and the branches around them; a parameter handed on stays owned, so what
/// takes it can still write it in place. A function literal is called only as a value, and owns
/// its parameters as every value does; what it captured it can borrow the same way, since the
/// closure holds those for the call (a call through a function value keeps it alive).
/// The locals of a body with exactly one `let`, in no loop: that store runs at most once, while
/// the local still holds nothing (locals start empty, and none is named before its `let`).
fn lets_run_once(body: &[Stmt], params: &[LocalId]) -> HashSet<LocalId> {
    fn walk(stmts: &[Stmt], in_loop: bool, lets: &mut HashMap<LocalId, usize>, looped: &mut HashSet<LocalId>) {
        for s in stmts {
            let mut exprs: Vec<&Expr> = Vec::new();
            let mut named: Vec<LocalId> = Vec::new();
            match s {
                Stmt::Let(l, e) => {
                    *lets.entry(*l).or_default() += 1;
                    named.push(*l);
                    exprs.push(e);
                }
                Stmt::Assign(l, path, e, _) => {
                    named.push(*l);
                    exprs.push(e);
                    for step in path {
                        if let Step::Index { index, .. } = step {
                            exprs.push(index);
                        }
                    }
                }
                Stmt::Expr(e) | Stmt::Return(Some(e)) => exprs.push(e),
                Stmt::If(c, t, e) => {
                    exprs.push(c);
                    walk(t, in_loop, lets, looped);
                    walk(e, in_loop, lets, looped);
                }
                Stmt::While(c, b) => {
                    mention(c, looped);
                    walk(b, true, lets, looped);
                }
                Stmt::For(l, a, z, b) => {
                    looped.insert(*l);
                    mention(a, looped);
                    mention(z, looped);
                    walk(b, true, lets, looped);
                }
                Stmt::ForEach { var, held, iter, body } => {
                    looped.extend([*var, *held]);
                    mention(iter, looped);
                    walk(body, true, lets, looped);
                }
                Stmt::Match { held, scrutinee, arms } => {
                    named.push(*held);
                    exprs.push(scrutinee);
                    for a in arms {
                        named.extend(a.bindings.iter().map(|(_, l)| *l));
                        walk(&a.body, in_loop, lets, looped);
                    }
                }
                Stmt::Drop(l) => named.push(*l),
                Stmt::Return(None) | Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) => {}
            }
            if in_loop {
                looped.extend(named);
                for e in exprs {
                    mention(e, looped);
                }
            }
        }
    }
    fn mention(e: &Expr, out: &mut HashSet<LocalId>) {
        out.extend(named_local(e));
        for c in children(e) {
            mention(c, out);
        }
    }
    let (mut lets, mut looped) = (HashMap::new(), HashSet::new());
    walk(body, false, &mut lets, &mut looped);
    lets.into_iter().filter(|(l, n)| *n == 1 && !looped.contains(l) && !params.contains(l)).map(|(l, _)| l).collect()
}

/// The most code, in machine words of what its expressions give (see `code_words`), a function may
/// have for each overflow check its small-argument version leaves out. The tests' and benchmarks'
/// versioned functions have 46 at most; a parser's steps of structs have over a hundred.
const SMALL_WORDS_PER_CHECK: usize = 64;

/// How much code a body is, near enough: each expression counted by the machine words of its
/// value (a `Result` of two structs is many), so a copy of it costs what it says.
fn code_words(program: &Program, f: &Func) -> usize {
    fn words(program: &Program, e: &Expr) -> usize {
        layout(program, &e.ty).len().max(1) + children(e).into_iter().map(|c| words(program, c)).sum::<usize>()
    }
    fn walk(program: &Program, stmts: &[Stmt]) -> usize {
        let mut n = 0;
        for s in stmts {
            n += match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => words(program, e),
                Stmt::Assign(_, _, e, _) => words(program, e),
                Stmt::If(c, t, e) => words(program, c) + walk(program, t) + walk(program, e),
                Stmt::While(c, b) => words(program, c) + walk(program, b),
                Stmt::For(_, a, z, b) => words(program, a) + words(program, z) + walk(program, b),
                Stmt::ForEach { iter, body, .. } => words(program, iter) + walk(program, body),
                Stmt::Match { scrutinee, arms, .. } => {
                    words(program, scrutinee) + arms.iter().map(|a| walk(program, &a.body)).sum::<usize>()
                }
                _ => 0,
            };
        }
        n
    }
    walk(program, &f.body)
}

fn borrowed_params(program: &Program) -> Vec<Vec<bool>> {
    // Every candidate first; then, until nothing changes, those that hand themselves over where
    // the receiving parameter is not borrowed. A parameter passed on to one that is borrowed
    // stays borrowed, so `scan(b)` calling `byte_at(b, i)` passes `b` through with no count.
    let mut borrowed: Vec<Vec<bool>> = program
        .funcs
        .iter()
        .map(|f| {
            f.params
                .iter()
                .enumerate()
                .map(|(k, p)| {
                    f.external.is_none()
                        && f.captures.is_none_or(|n| k < n)
                        && layout(program, &f.locals[*p].ty).iter().any(|s| s.heap)
                })
                .collect()
        })
        .collect();
    loop {
        let mut changed = false;
        for (fid, f) in program.funcs.iter().enumerate() {
            for (k, p) in f.params.iter().enumerate() {
                if !borrowed[fid][k] {
                    continue;
                }
                let ok = only_read_stmts(program, &borrowed, &f.body, *p)
                    && f.requires
                        .iter()
                        .chain(&f.ensures)
                        .chain(&f.steps)
                        .chain(&f.allocs)
                        .all(|c| only_read(program, &borrowed, &c.expr, *p, false));
                if !ok {
                    borrowed[fid][k] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            return borrowed;
        }
    }
}

/// Whether `e` reads local `p` and nothing more; `kept` when `e`'s value is kept by what it is
/// part of, so a move of `p` there would hand it over.
fn only_read(program: &Program, borrowed: &[Vec<bool>], e: &Expr, p: LocalId, kept: bool) -> bool {
    match &e.kind {
        ExprKind::Move(l) if *l == p => return !kept,
        // The last read of a place in `p` (`index.starts[q]` as a closure's last use of
        // `index`): read as the same place is when it is not the last read (see `Gen::borrow`).
        ExprKind::Take { local, path } if *local == p => {
            return !kept
                && path.iter().all(|s| match s {
                    Step::Field(_) => true,
                    Step::Index { index, .. } => only_read(program, borrowed, index, p, false),
                });
        }
        ExprKind::Local(_) => return true,
        _ if named_local(e) == Some(p) => return false,
        _ => {}
    }
    let heap = || layout(program, &e.ty).iter().any(|s| s.heap);
    let all = |es: &[Expr], kept: bool| es.iter().all(|x| only_read(program, borrowed, x, p, kept));
    match &e.kind {
        // An argument is kept unless the parameter it goes to is borrowed too.
        ExprKind::Call(fid, es, _) => {
            es.iter().zip(&borrowed[*fid]).all(|(x, b)| only_read(program, borrowed, x, p, !b))
        }
        ExprKind::StructLit(_, es)
        | ExprKind::ArrayLit(es)
        | ExprKind::Interp(es)
        | ExprKind::Closure { captures: es, .. }
        | ExprKind::Variant { fields: es, .. } => all(es, true),
        ExprKind::CallValue(callee, es, _) => only_read(program, borrowed, callee, p, false) && all(es, true),
        ExprKind::StrConcat(a, b, _) => {
            only_read(program, borrowed, a, p, true) && only_read(program, borrowed, b, p, true)
        }
        ExprKind::Try { inner, .. } => only_read(program, borrowed, inner, p, true),
        // What a field or an element holds is kept with it.
        ExprKind::Field(base, _) => only_read(program, borrowed, base, p, kept && heap()),
        ExprKind::Index { base, index, .. } => {
            only_read(program, borrowed, base, p, kept && heap()) && only_read(program, borrowed, index, p, false)
        }
        ExprKind::Cond { cond, then, otherwise, .. } => {
            only_read(program, borrowed, cond, p, false)
                && only_read(program, borrowed, then, p, kept)
                && only_read(program, borrowed, otherwise, p, kept)
        }
        // Pushed, set or made into a map: kept.
        ExprKind::Push { .. } | ExprKind::MapSet { .. } | ExprKind::MapLit { .. } => {
            children(e).into_iter().all(|c| only_read(program, borrowed, c, p, true))
        }
        _ => children(e).into_iter().all(|c| only_read(program, borrowed, c, p, false)),
    }
}

fn only_read_stmts(program: &Program, borrowed: &[Vec<bool>], stmts: &[Stmt], p: LocalId) -> bool {
    let read = |e: &Expr| only_read(program, borrowed, e, p, false);
    let kept = |e: &Expr| only_read(program, borrowed, e, p, true);
    let path_ok = |path: &[Step]| {
        path.iter().all(|s| match s {
            Step::Index { index, .. } => read(index),
            Step::Field(_) => true,
        })
    };
    let body = |b: &[Stmt]| only_read_stmts(program, borrowed, b, p);
    stmts.iter().all(|s| match s {
        Stmt::Let(l, e) => *l != p && kept(e),
        Stmt::Assign(l, path, e, _) => *l != p && path_ok(path) && kept(e),
        Stmt::Expr(e) => read(e),
        Stmt::Return(e) => e.as_ref().is_none_or(kept),
        Stmt::If(c, a, b) => read(c) && body(a) && body(b),
        Stmt::While(c, b) => read(c) && body(b),
        Stmt::For(l, a, b, inner) => *l != p && read(a) && read(b) && body(inner),
        // The loop and the match hold what they go over only to read it.
        Stmt::ForEach { var, held, iter, body: inner } => *var != p && *held != p && read(iter) && body(inner),
        Stmt::Match { held, scrutinee, arms } => {
            *held != p
                && read(scrutinee)
                && arms.iter().all(|a| a.bindings.iter().all(|(_, l)| *l != p) && body(&a.body))
        }
        Stmt::Break | Stmt::Continue | Stmt::Reached(_) | Stmt::Line(_) | Stmt::Drop(_) => true,
    })
}

#[cfg(test)]
mod tests {
    use super::borrowed_params;
    use anvil_front::span::SourceFile;

    /// Which of each named function's parameters are borrowed.
    fn borrowed(src: &str) -> Vec<(String, Vec<bool>)> {
        let p = anvil_front::compile(&SourceFile::new("t.anv", src.to_string())).unwrap_or_else(|d| panic!("{d:?}"));
        let b = borrowed_params(&p);
        p.funcs.iter().zip(b).filter(|(f, _)| !f.name.starts_with("std.")).map(|(f, b)| (f.name.clone(), b)).collect()
    }

    #[test]
    fn readers_borrow_and_what_is_handed_on_is_owned() {
        let src = "fn byte_at(b: bytes, i: i64) -> i64 {\n    if i < b.len() {\n        return b[i];\n    }\n    return -1;\n}\n\n\
                   // Passes `b` on to a parameter that borrows: borrows too.\n\
                   fn scan(b: bytes, from: i64) -> i64 {\n    var i: i64 = from;\n    while byte_at(b: b, i: i) == 32 {\n        i = i + 1;\n    }\n    return byte_at(b: b, i: i);\n}\n\n\
                   // Hands `xs` on to be written: owned.\n\
                   fn bumped(xs: [i64]) -> [i64] {\n    var c: [i64] = xs;\n    c[0] = 1;\n    return c;\n}\n\n\
                   // Returns its parameter: owned.\n\
                   fn same(s: str) -> str {\n    return s;\n}\n\n\
                   // Passes it on to one that owns it: owned.\n\
                   fn via(xs: [i64]) -> [i64] {\n    return bumped(xs);\n}\n\n\
                   fn main() uses io {\n    print(scan(b: b\"  x\", from: 0) + via([1])[0] + same(\"a\").len());\n}\n";
        let got = borrowed(src);
        let of = |name: &str| got.iter().find(|(n, _)| n == name).unwrap().1.clone();
        assert_eq!(of("byte_at"), [true, false], "an i64 is never borrowed: it holds no reference");
        assert_eq!(of("scan"), [true, false]);
        assert_eq!(of("bumped"), [false]);
        assert_eq!(of("same"), [false]);
        assert_eq!(of("via"), [false]);
    }

    #[test]
    fn a_function_end_takes_only_its_result() {
        // Struct locals moved on or dropped before each return, and an `if` whose branch returns:
        // every local is null wherever the end is reached from, so the end takes no word of any.
        // Before, each local was a parameter of the end and of every join on the way to it (a
        // checker's `resolve` passed a thousand words through each of its joins).
        let src = "struct Big {\n    a: [i64],\n    b: [i64],\n    c: [i64],\n}\n\n\
                   struct Got {\n    c: Big,\n    n: i64,\n}\n\n\
                   fn Big.step(self, x: i64) -> Got {\n    if x > 3 {\n        return Got { c: self, n: 1 };\n    }\n    var c: Big = self;\n    c.a.push(x);\n    return Got { c: c, n: 2 };\n}\n\n\
                   fn Big.run(self, x: i64) -> Got {\n    if x == 1 {\n        let g: Got = self.step(x);\n        return g.c.step(x + 1);\n    }\n    if x == 2 {\n        var c: Big = self;\n        let g: Got = c.step(x);\n        c = g.c;\n        let h: Got = c.step(x);\n        c = h.c;\n        return Got { c: c, n: h.n };\n    }\n    return Got { c: self, n: 0 };\n}\n\n\
                   fn main() uses io {\n    var b: Big = Big { a: [], b: [], c: [] };\n    for i in 0..5 {\n        b = b.run(i).c;\n    }\n    print(b.a.len());\n}\n";
        let p = anvil_front::compile(&SourceFile::new("t.anv", src.to_string())).unwrap_or_else(|d| panic!("{d:?}"));
        let c = super::c_source(&p).unwrap();
        // The definition, not the declaration before it.
        let body: Vec<&str> = c
            .lines()
            .skip_while(|l| !(l.contains("_Big_run(uint64_t a0") && l.ends_with('{')))
            .take_while(|l| *l != "}")
            .collect();
        let body = body.join("\n");
        let jumps: Vec<&str> = body.lines().filter(|l| l.contains("goto b0;")).collect();
        assert!(jumps.len() >= 2, "the returns go to the end:\n{body}");
        for j in jumps {
            // A Got is four words: Big's three references and the number (fewer, as `b` and `c`
            // come back as they came and leave the result: see passthrough.rs).
            let words = j.matches("uint64_t t").count();
            assert!((1..=4).contains(&words), "the end takes more than the result: {j}");
        }
    }

    #[test]
    fn a_call_passes_only_what_it_reads_and_changes() {
        // `St.bump` changes `n` and hands the rest back as it came, and `St.twice` only calls it:
        // each takes `n` alone and gives it back. Before, each took the four words of a St and
        // gave four back.
        let src = "struct St {\n    a: [i64],\n    b: str,\n    n: i64,\n    m: Map[str, i64],\n}\n\n\
                   fn St.bump(self) -> St {\n    var s: St = self;\n    s.n = s.n + 1;\n    return s;\n}\n\n\
                   fn St.twice(self) -> St {\n    return self.bump().bump();\n}\n\n\
                   fn main() uses io {\n    var s: St = St { a: [], b: \"x\", n: 0, m: [:] };\n    for _ in 0..3 {\n        s = s.twice();\n    }\n    print(\"{s.n} {s.b}\");\n}\n";
        let p = anvil_front::compile(&SourceFile::new("t.anv", src.to_string())).unwrap_or_else(|d| panic!("{d:?}"));
        let c = super::c_source(&p).unwrap();
        let proto = c.lines().find(|l| l.contains("_St_bump(") && l.ends_with(';')).expect("St.bump is declared");
        assert!(proto.contains("_St_bump(uint64_t a0);"), "St.bump passes more than n: {proto}");
        assert!(proto.starts_with("static uint64_t ") || proto.starts_with("ANV_INLINE uint64_t "), "{proto}");
        let twice = c.lines().find(|l| l.contains("_St_twice(") && l.ends_with(';')).expect("St.twice is declared");
        assert!(twice.contains("_St_twice(uint64_t a0);"), "St.twice passes more than n: {twice}");
    }

    #[test]
    fn the_c_releases_nothing_known_to_be_null() {
        // Locals moved on, and every local on a path after a return, are the zero of their type:
        // releasing one tests a constant. The C has none of those tests, nor the blocks after a
        // return, so the C compiler sees a function its own size (see tidy.rs).
        let src = "struct Big {\n    a: [i64],\n    b: [i64],\n    c: [i64],\n}\n\n\
                   struct Got {\n    c: Big,\n    n: i64,\n}\n\n\
                   fn Big.step(self, x: i64) -> Got {\n    if x > 3 {\n        return Got { c: self, n: 1 };\n    }\n    var c: Big = self;\n    c.a.push(x);\n    return Got { c: c, n: 2 };\n}\n\n\
                   fn main() uses io {\n    var b: Big = Big { a: [], b: [], c: [] };\n    for i in 0..5 {\n        let g: Got = b.step(i);\n        b = g.c;\n    }\n    print(b.a.len());\n}\n";
        let p = anvil_front::compile(&SourceFile::new("t.anv", src.to_string())).unwrap_or_else(|d| panic!("{d:?}"));
        let c = super::c_source(&p).unwrap();
        let zeros: Vec<String> =
            c.lines().filter_map(|l| l.trim().strip_suffix(" = ((uint64_t)0x0ull);").map(|v| v.to_string())).collect();
        for z in &zeros {
            assert!(!c.contains(&format!("if ({z}) ")), "a release tests {z}, which is zero:\n{c}");
        }
    }

    #[test]
    fn text_is_compared_with_a_short_literal_in_place() {
        // A checker's `if kind == "let"`: the text read from the field with no count of its own,
        // and compared by its length and words, with no call; a literal past the inline limit is
        // compared in the runtime, and an order still asks it. Before, each `==` counted the text,
        // called the runtime's three-way compare and let the count go again.
        let src = "struct Node {\n    kind: str,\n}\n\n\
                   fn which(e: Node) -> i64 {\n    if e.kind == \"let\" {\n        return 1;\n    }\n    if \"letparts\" != e.kind {\n        return 2;\n    }\n    return 3;\n}\n\n\
                   fn long(e: Node) -> bool {\n    return e.kind == \"a text longer than thirty-two bytes\";\n}\n\n\
                   fn before(e: Node) -> bool {\n    return e.kind < \"m\";\n}\n\n\
                   fn main() uses io {\n    let n: Node = Node { kind: \"let\" };\n    print(\"{which(n)} {long(n)} {before(n)}\");\n}\n";
        let p = anvil_front::compile(&SourceFile::new("t.anv", src.to_string())).unwrap_or_else(|d| panic!("{d:?}"));
        let c = super::c_source(&p).unwrap();
        let body_of = |name: &str| -> String {
            let body: Vec<&str> = c
                .lines()
                .skip_while(|l| !(l.contains(&format!("_{name}(uint64_t a0")) && l.ends_with('{')))
                .take_while(|l| *l != "}")
                .collect();
            body.join("\n")
        };
        let which = body_of("which");
        assert!(!which.is_empty(), "no `which` in:\n{c}");
        // The last read of `e.kind` takes the text out of `e`, so one release is left: of the text.
        for call in ["anvil_str_cmp", "anvil_str_eq", "anvil_retain"] {
            assert!(!which.contains(call), "`which` calls {call}:\n{which}");
        }
        let releases = which.matches("anvil_release(").count();
        assert!(releases <= 1, "`which` lets go of more than the text:\n{which}");
        assert!(body_of("long").contains("anvil_str_eq("), "a long literal is compared in the runtime");
        assert!(body_of("before").contains("anvil_str_cmp("), "an order is asked of the runtime");
    }
}
