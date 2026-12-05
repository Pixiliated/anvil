//! Typed IR produced by the checker. Names are resolved, call arguments are in parameter order,
//! and every operation that can fail carries its finished panic message, so the interpreter and
//! the native backend cannot disagree about what a failure says.

use crate::span::Span;
use crate::units::Unit;
use std::fmt;

pub type LocalId = usize;
pub type FuncId = usize;
/// An index into Program::branches.
pub type BranchId = usize;
pub type StructId = usize;
pub type EnumId = usize;

#[derive(Clone, Debug, PartialEq)]
pub enum Ty {
    Void,
    I64,
    F64(Unit),
    Bool,
    Str,
    /// Immutable bytes, any values 0..=255 (str is bytes that are UTF-8).
    Bytes,
    Struct(StructId),
    /// `[T]`: a growable array with value semantics (copied on write).
    Array(Box<Ty>),
    /// `Map[K, V]`: keys (i64, str, bytes or tuples of them) in ascending order, each with one value;
    /// a value like arrays.
    Map(Box<Ty>, Box<Ty>),
    Enum(EnumId),
    /// A function value: a named function or a function literal with what it captured.
    Fn(Box<FnTy>),
    /// A type parameter (`T`) while a generic body is checked against its constraints. Only
    /// concrete instantiations reach the backends.
    Param(String),
    /// Produced after an error so one mistake does not cascade; never reaches a backend.
    Error,
}

/// The type of a function value: what it takes and gives, what it may do, and whether it
/// promises not to allocate.
#[derive(Clone, Debug, PartialEq)]
pub struct FnTy {
    pub params: Vec<Ty>,
    pub ret: Ty,
    pub effects: Effects,
    pub noalloc: bool,
}

impl FnTy {
    /// Whether a value of this type can stand where `want` is expected: the same parameters and
    /// result, no effect `want` does not allow, and noalloc when `want` is.
    pub fn fits(&self, want: &FnTy) -> bool {
        self.params == want.params
            && self.ret == want.ret
            && self.effects.within(want.effects)
            && (self.noalloc || !want.noalloc)
    }
}

/// The effects a function or test may have, declared with `uses` (see SPEC, Effects).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    Io,
    Fs,
    Clock,
    Random,
    /// Raw memory, atomics and I/O ports (SPEC, "Hardware"). A `sealed fn` uses it inside a
    /// signature that does not carry it.
    Hw,
}

/// Every effect, in the order `uses` lists them.
pub const ALL_EFFECTS: [Effect; 5] = [Effect::Io, Effect::Fs, Effect::Clock, Effect::Random, Effect::Hw];

impl Effect {
    pub fn name(self) -> &'static str {
        match self {
            Effect::Io => "io",
            Effect::Fs => "fs",
            Effect::Clock => "clock",
            Effect::Random => "random",
            Effect::Hw => "hw",
        }
    }
    pub fn from_name(name: &str) -> Option<Effect> {
        ALL_EFFECTS.into_iter().find(|e| e.name() == name)
    }
    /// What performing it is called in messages: "performs io".
    pub fn doing(self) -> &'static str {
        match self {
            Effect::Io => "performs io",
            Effect::Fs => "reads or writes files",
            Effect::Clock => "reads the clock",
            Effect::Random => "draws random numbers",
            Effect::Hw => "touches hardware",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Effects(u8);

impl Effects {
    pub fn has(self, e: Effect) -> bool {
        self.0 & (1 << e as u8) != 0
    }
    pub fn add(&mut self, e: Effect) {
        self.0 |= 1 << e as u8;
    }
    pub fn is_pure(self) -> bool {
        self.0 == 0
    }
    /// Whether every effect here is also in `other`.
    pub fn within(self, other: Effects) -> bool {
        self.0 & !other.0 == 0
    }
    pub fn iter(self) -> impl Iterator<Item = Effect> {
        ALL_EFFECTS.into_iter().filter(move |e| self.has(*e))
    }
}

/// A function written in C: its symbol, and the index into `Program::c_files` of the file that
/// defines it (None: the C runtime, such as libm's `cos`).
#[derive(Clone, Debug)]
pub struct ExternFn {
    pub symbol: String,
    pub file: Option<usize>,
}

/// A C file that extern functions name, with its text as read (so editors' unsaved text works).
#[derive(Clone, Debug)]
pub struct CFile {
    /// Its path, relative in the same way as the program's file names.
    pub name: String,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct StructDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

impl StructDef {
    /// A tuple, `(i64, str)`, whose fields are its parts `0`, `1`, ...: no declared struct's name
    /// starts with a parenthesis.
    pub fn is_tuple(&self) -> bool {
        self.name.starts_with('(')
    }
}

/// A user enum, or one instantiation of the built-in `Option[T]` / `Result[T, E]`.
#[derive(Clone, Debug)]
pub struct EnumDef {
    /// As shown to users: `Shape`, `Option[i64]`.
    pub name: String,
    pub variants: Vec<VariantDef>,
}

#[derive(Clone, Debug)]
pub struct VariantDef {
    pub name: String,
    pub fields: Vec<(String, Ty)>,
}

/// Variant order of the built-in enums: the success variant is always 0, the failure 1.
/// The most numbers and texts a map key holds (a tuple key's parts, nested ones counted through):
/// the runtime keeps a key's shape, which parts are text, in one word.
pub const MAX_KEY_PARTS: usize = 32;
pub const OPTION_SOME: usize = 0;
pub const OPTION_NONE: usize = 1;
pub const RESULT_OK: usize = 0;
pub const RESULT_ERR: usize = 1;

/// The variants of the built-in `FileError`, in order (see SPEC, Input and files).
pub const FILE_ERRORS: [&str; 6] = ["NotFound", "IsDirectory", "Denied", "NotText", "Failed", "NotDirectory"];
pub const FILE_NOT_FOUND: usize = 0;
pub const FILE_IS_DIRECTORY: usize = 1;
pub const FILE_DENIED: usize = 2;
pub const FILE_NOT_TEXT: usize = 3;
pub const FILE_FAILED: usize = 4;
pub const FILE_NOT_DIRECTORY: usize = 5;

#[derive(Clone, Debug)]
pub struct Local {
    pub name: String,
    pub ty: Ty,
}

/// A runtime check (requires, ensures) with its complete panic message.
#[derive(Clone, Debug)]
pub struct Check {
    pub expr: Expr,
    pub message: String,
}

#[derive(Clone, Debug)]
pub struct Func {
    pub name: String,
    /// The name in the declaration.
    pub span: Span,
    /// `allow LINT "reason"` lines, as (lint, reason).
    pub allows: Vec<(String, String)>,
    /// `sample fn`: it makes valid values of the struct or enum it returns, and whatever generates
    /// values of that type (property tests, the contract lint, `cost`) calls it on generated
    /// arguments instead of making up the fields.
    pub sample: bool,
    /// Index into `Program::modules` of the file that declares it (`span` is in that file).
    pub module: usize,
    /// An instance of a generic function (named `max[i64]`); `span` is the generic's.
    pub instance: bool,
    pub params: Vec<LocalId>,
    pub ret: Ty,
    pub effects: Effects,
    /// Implemented in C: the body is empty, and calls go to the C function.
    pub external: Option<ExternFn>,
    pub requires: Vec<Check>,
    pub ensures: Vec<Check>,
    /// `steps EXPR`: how many steps a call may take (an i64 of the parameters), with the text
    /// the contract lint reports; checked by verify on generated arguments, never at run time.
    pub steps: Option<Check>,
    /// `allocs EXPR`: how many bytes a call may allocate (by the model `profile` and `cost` count
    /// with), checked the same way as `steps`.
    pub allocs: Option<Check>,
    /// Bound to the return value while ensures clauses run.
    pub result_local: Option<LocalId>,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
    /// A function literal: its first n params are the values it captured, given when the
    /// closure is made; the rest are its own. None for a declared function.
    pub captures: Option<usize>,
}

/// The panic of a function that reaches the end of its body without returning its value. The
/// checker proves no program can (a `while true` with no `break` never ends), so only a mutant
/// makes it happen; both backends say it alike.
pub fn end_without_return(func: &str) -> String {
    format!("`{func}` reached the end of its body without a return")
}

#[derive(Clone, Debug)]
pub struct Test {
    pub name: String,
    /// The generated inputs of a property test (`for all`), as locals; empty for a plain test.
    pub inputs: Vec<LocalId>,
    /// For each input, the range `lo..hi` an `i64` is drawn from, when the test gives one.
    pub ranges: Vec<Option<(i64, i64)>>,
    pub effects: Effects,
    pub locals: Vec<Local>,
    pub body: Vec<Stmt>,
}

#[derive(Clone, Debug)]
pub struct Program {
    pub structs: Vec<StructDef>,
    pub enums: Vec<EnumDef>,
    pub funcs: Vec<Func>,
    pub tests: Vec<Test>,
    pub main: Option<FuncId>,
    /// The root's `export fn`s in the order written: functions C and assembly call by their names.
    pub exported: Vec<FuncId>,
    /// What the program uses that only a hosted build has, where it is used, once each: a
    /// freestanding build reports each as E0807 (`freestanding_errors`).
    pub host_only: Vec<HostUse>,
    /// The program's files: the root first, then each imported module. Functions from a module
    /// are named `module.name`.
    pub modules: Vec<String>,
    /// Every generic function, instantiated or not, so coverage can see the ones never called.
    pub generic_fns: Vec<GenericFn>,
    /// Every branch of every function, for the `unreached` lint; Stmt::Reached counts a run.
    pub branches: Vec<Branch>,
    /// The C files extern functions are defined in.
    pub c_files: Vec<CFile>,
    /// By call site (`file:line:col`): the arguments read there whose copies cost anything,
    /// and whether each moves; `profile` names them where a copy came from that call.
    pub handed: std::collections::BTreeMap<String, Vec<Handed>>,
    /// `file:line` of each source line a statement is on, when compiled with its lines
    /// (`compile_lines`); empty otherwise.
    pub lines: Vec<String>,
    /// `let` and `var` statements whose literal value no path reads, as (local name, index in
    /// `lines`): every path writes the local before reading it. Found only with `lines`;
    /// `mutate` leaves such a value alone, as changing it changes nothing.
    pub dead_inits: Vec<(String, usize)>,
    /// Each function's `var` parameters, as the locals that hold them in its body: what it owns
    /// when it starts (see `owned`).
    pub owned_params: Vec<(FuncId, Vec<LocalId>)>,
    /// What `noalloc` code may do only where a value is owned, to be proven by `owned::unowned`.
    pub owned_sites: Vec<OwnedSite>,
}

/// A place in a `noalloc` function that must not copy: a write to an element, or a value handed
/// to a `var` parameter, each needing the value to be owned there (SPEC, "Owned parameters").
#[derive(Clone, Debug)]
pub struct OwnedSite {
    pub func: FuncId,
    /// The statement's site (`Stmt::Assign`'s), or the call's (`ExprKind::Call`'s).
    pub site: String,
    pub what: OwnedUse,
    /// Where to report it: a file of the program and a span in it.
    pub file: usize,
    pub span: crate::span::Span,
}

#[derive(Clone, Debug)]
pub enum OwnedUse {
    /// `local[...] = v`, by the local's name.
    Write(String),
    /// The `index`-th argument of the call, for the callee's parameter of that name.
    Hand { callee: String, param: String, index: usize },
}

/// A use of something only a hosted build has: command-line arguments, environment variables,
/// standard input or files (docs/SPEC.md, "Freestanding builds").
#[derive(Clone, Debug, PartialEq)]
pub struct HostUse {
    /// The file it is in, as `Diagnostic::file` counts them, and where.
    pub file: usize,
    pub span: Span,
    /// The function it is in (an instance's, in a generic function); None in a test, which a
    /// freestanding build leaves out, as it does every function its entries do not reach.
    pub func: Option<FuncId>,
    /// What is used, as an error names it: "`args`".
    pub what: String,
    /// What it needs that a freestanding build has none of: "a command line".
    pub needs: &'static str,
    /// Its kind, as the freestanding build's list of host-only runtime functions names it:
    /// "args", "env", "stdin" or "files".
    pub feature: &'static str,
    /// In an instance of a generic function, which instance and where it is used.
    pub instance: Option<String>,
}

/// An argument read from a variable or a place in one (see `moves`).
#[derive(Clone, Debug, PartialEq)]
pub struct Handed {
    /// The value as written: a variable, or a place in one (`bag.items`, `rows[i]`).
    pub what: String,
    /// Why the read does not move the value; None when it moves.
    pub kept: Option<&'static str>,
    /// When it is kept because it is read again later: where, when the program was compiled with
    /// its lines.
    pub again: Option<Again>,
}

/// The next statement that reads a value an argument left shared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Again {
    /// Its line, an index in `Program::lines`.
    pub line: usize,
    /// Read when the loop around the call comes round again (perhaps the call itself).
    pub next_round: bool,
}

/// A block of a function that runs only sometimes: an `if` or `else` block, a match arm or a
/// loop body. An instance shares its generic's branches.
#[derive(Clone, Debug)]
pub struct Branch {
    /// The module it is written in, and its block (which starts at its `{`).
    pub module: usize,
    pub at: Span,
    /// The name of the declared function it is in; a function literal's branches belong to the
    /// function it is written in.
    pub owner: Span,
    pub kind: BranchKind,
}

#[derive(Clone, Debug, PartialEq)]
pub enum BranchKind {
    Then,
    Else,
    /// The arm of this variant.
    Arm(String),
    Loop,
    /// The two values of an `if` that gives a value.
    ThenValue,
    ElseValue,
    /// The `else` block of a `let ... else`, which runs on this variant (`None` or `Err`).
    LetElse(String),
}

impl BranchKind {
    /// What the lint calls it.
    pub fn describe(&self) -> String {
        match self {
            BranchKind::Then => "the `if` block (its condition is never true)".into(),
            BranchKind::Else => "the `else` block".into(),
            BranchKind::Arm(v) => format!("the `{v}` arm"),
            BranchKind::Loop => "the loop body".into(),
            BranchKind::ThenValue => "the first value of the `if` expression (its condition is never true)".into(),
            BranchKind::ElseValue => "the `else` value of the `if` expression (its condition is always true)".into(),
            BranchKind::LetElse(v) => format!("the `else` block of the `let ... else` (the value is never {v})"),
        }
    }
}

#[derive(Clone, Debug)]
pub struct GenericFn {
    pub name: String,
    pub module: usize,
    pub span: Span,
    pub allows: Vec<(String, String)>,
}

/// One step from a local to the place being assigned or mutated.
#[derive(Clone, Debug)]
pub enum Step {
    Field(usize),
    /// Bounds-checked; `site` is the source location named by the panic.
    Index {
        index: Expr,
        site: String,
    },
}

#[derive(Clone, Debug)]
pub struct Arm {
    pub variant: usize,
    /// The other variants this arm handles, each with the field it binds to each of `bindings`'
    /// locals, in the same order.
    pub also: Vec<(usize, Vec<usize>)>,
    /// (field index in the variant, local bound to it)
    pub bindings: Vec<(usize, LocalId)>,
    pub body: Vec<Stmt>,
}

impl Arm {
    /// Whether this arm handles variant `tag`.
    pub fn handles(&self, tag: usize) -> bool {
        self.variant == tag || self.also.iter().any(|(v, _)| *v == tag)
    }

    /// Each variant this arm handles, first its own, with (field index in that variant, local
    /// bound to it) for what it binds.
    pub fn variants(&self) -> Vec<(usize, Vec<(usize, LocalId)>)> {
        let mut out = vec![(self.variant, self.bindings.clone())];
        for (v, fields) in &self.also {
            out.push((*v, fields.iter().zip(&self.bindings).map(|(f, (_, l))| (*f, *l)).collect()));
        }
        out
    }

    /// What variant `tag` binds in this arm: (field index, local).
    pub fn bound(&self, tag: usize) -> Vec<(usize, LocalId)> {
        self.variants().into_iter().find(|(v, _)| *v == tag).map(|(_, b)| b).unwrap_or_default()
    }
}

/// Evaluation order, shared by both backends: the right-hand value first, then the index
/// expressions of the place from left to right, then bounds checks as the place is reached.
#[derive(Clone, Debug)]
pub enum Stmt {
    Let(LocalId, Expr),
    /// Assign to a local or a place inside it; the site is the statement's (`file:line:col`),
    /// named by `profile` for a copy the assignment makes.
    Assign(LocalId, Vec<Step>, Expr, String),
    Expr(Expr),
    If(Expr, Vec<Stmt>, Vec<Stmt>),
    While(Expr, Vec<Stmt>),
    /// `for i in start..end`, end exclusive, both evaluated once.
    For(LocalId, Expr, Expr, Vec<Stmt>),
    /// `for x in array`: iterates a snapshot held in the hidden local `held`. A snapshot nothing
    /// else holds hands each element out, leaving its place empty.
    ForEach {
        var: LocalId,
        held: LocalId,
        iter: Expr,
        body: Vec<Stmt>,
    },
    /// The scrutinee is stored in the hidden local `held`; exactly one arm per variant.
    Match {
        held: LocalId,
        scrutinee: Expr,
        arms: Vec<Arm>,
    },
    Return(Option<Expr>),
    Break,
    Continue,
    /// Counts a run of a branch for coverage, at the start of its block; does nothing else, and
    /// is not a step.
    Reached(BranchId),
    /// Lets go of what a local holds, as nothing reads it again (see `moves`); not a step.
    Drop(LocalId),
    /// The next statement is on this line (an index in `Program::lines`), which `profile` counts
    /// by; does nothing else, and is not a step.
    Line(usize),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// Bit operations on i64. `Shr` keeps the sign; `UShr` (`unsigned_shr`) fills with zeros.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BitOp {
    And,
    Or,
    Xor,
    Shl,
    Shr,
    UShr,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FOp {
    Add,
    Sub,
    Mul,
    Div,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Clone, Debug)]
pub enum Builtin {
    /// Prints each argument (unit-carrying floats with their unit) then a newline.
    Print,
    /// The text, or bytes as they are, with no newline.
    PrintRaw,
    /// `PrintRaw` to stderr (round fifteen's machine could not echo a token that is not UTF-8).
    EPrintRaw,
    Assert {
        message: String,
    },
    /// `assert(a == b)` and the like; args are the two sides. When it fails, numbers, booleans and
    /// text are shown in the panic (see `failed_sides`); a test also says what other values were,
    /// beside the panic, as only the interpreter can write them.
    AssertCmp {
        message: String,
        op: CmpOp,
    },
    /// `assert(a && b && ...)`: each arg is the assert of one part (Assert or AssertCmp), run in
    /// order until one fails, so the false part is named with its sides. One statement, as the
    /// `&&` was: it takes no more steps.
    AssertAll,
    /// Stops the program with the message and the site.
    Panic {
        site: String,
    },
    /// All that is left of stdin, as bytes.
    ReadStdin,
    Sqrt,
    AbsI64 {
        message: String,
    },
    AbsF64,
    ToF64,
    ToI64 {
        message: String,
    },
    /// Length of a str (bytes), an array (elements) or a map (keys).
    Len,
    /// `m.get(k)`: Option of the value; args are the map and the key.
    MapGet,
    MapHas,
    /// All keys in ascending order, or the values in the same order.
    MapKeys,
    MapValues,
    /// `s.find_from(t: x, at: i)`: the first `x` at or after byte `i`, an Option of its byte offset;
    /// panics naming `site` when `i` is outside 0..=len.
    StrFindFrom {
        site: String,
    },
    /// `b.word_at(i)`: the eight bytes from `i` as a little-endian i64; panics naming `site` when
    /// they are not all there.
    BytesWordAt {
        site: String,
    },
    /// str methods; args are the receiver and the other str. Find gives an Option of the byte offset.
    StrContains,
    StrFind,
    StrStartsWith,
    StrEndsWith,
    /// Splits at every occurrence of a non-empty separator; panics with `message` if it is empty.
    StrSplit {
        message: String,
    },
    /// Nanoseconds on the run's clock (see `clock_ns` in SPEC): real, or virtual in tests.
    ClockNs,
    /// A uniformly random i64 in 0..n; unless n > 0, panics naming `site`.
    RandomBelow {
        site: String,
    },
    /// A uniformly random f64 in [0, 1), a multiple of 2^-53.
    RandomF64,
    /// Restarts the random sequence from a seed.
    RandomSeed,
    /// The program's command-line arguments as `[str]`.
    Args,
    /// The next line of stdin without its line ending: Option[str]; panics with `message` on
    /// text that is not UTF-8.
    ReadLine {
        message: String,
    },
    /// The whole file as text: Result[str, FileError]. Args: the path.
    ReadFile,
    /// Replaces a file's contents: Result[i64, FileError], Ok of the bytes written. Args: the
    /// path and the text.
    WriteFile,
    /// The str without leading and trailing spaces, tabs, `\r` and `\n` (`trim_text`).
    StrTrim,
    /// `parse_i64_text` and `parse_f64_text` as an Option.
    StrParseI64,
    StrParseF64,
    /// i64 arithmetic that wraps around instead of panicking; args: the receiver and the other.
    WrappingAdd,
    WrappingSub,
    WrappingMul,
    /// The high 64 bits of the exact 128-bit product of the receiver and the other; with
    /// `WrappingMul`'s low 64 bits it is the whole product.
    MulHi,
    /// i64 arithmetic that stops at i64::MIN or i64::MAX instead of panicking, for bounds; args:
    /// the receiver and the other.
    SaturatingAdd,
    SaturatingSub,
    SaturatingMul,
    /// The receiver plus, minus, times or divided by the other as `Some`, or `None` where the
    /// operator would panic (overflow, or a zero divisor); `CheckedNeg` takes no other.
    CheckedAdd,
    CheckedSub,
    CheckedMul,
    CheckedDiv,
    CheckedNeg,
    /// The receiver to the power of the other, stopping at the ends of i64; a negative exponent
    /// panics naming `site` (`pow_message`).
    SaturatingPow {
        site: String,
    },
    /// `bytes_of([i64])`; panics naming `site` on a value outside 0..=255 (`byte_message`).
    BytesOf {
        site: String,
    },
    /// `x.to_byte()`: the one byte `x` as bytes; panics naming `site` outside 0..=255
    /// (`to_byte_message`). Appended (`out = out + x.to_byte()`), it is written onto the end.
    ToByte {
        site: String,
    },
    /// `ws.word_bytes(n)`: the first `n` bytes of the words of an `[i64]`, each word little-endian;
    /// panics naming `site` (`word_bytes_message`) unless 0 <= n <= 8 * len.
    ArrWordBytes {
        site: String,
    },
    /// `a + b` on arrays: a's elements, then b's. Appends to `a` in place when it holds the only
    /// reference (a value handed over), as `s + t` does on text; `site` names it for copies.
    ArrConcat {
        site: String,
    },
    /// The whole file: Result[bytes, FileError]. Args: the path.
    ReadBytes,
    /// Like WriteFile, with bytes. Args: the path and the data.
    WriteBytes,
    /// `s.to_bytes()`: the str's UTF-8 bytes.
    StrToBytes,
    /// `b.to_str()`: Some when the bytes are UTF-8.
    BytesToStr,
    /// `b.hex()`: two lowercase hex digits per byte (`hex_text`).
    BytesHex,
    /// `b.to_array()`: each byte as an i64.
    BytesToArray,
    /// `s.replace(old: a, new: b)`: every `a`, left to right, as `b`; panics with `message` when
    /// `a` is empty.
    StrReplace {
        message: String,
    },
    /// ASCII letters only (`case_text`); other characters stay.
    StrUpper,
    StrLower,
    /// `s.chars()`: each character as a str of its own.
    StrChars,
    /// `xs.join(sep)` on [str].
    ArrJoin,
    /// `x.fixed(n)`: `n` digits after the point (`fixed_text`); panics with `message` unless n is
    /// in 0..=17.
    FloatFixed {
        message: String,
    },
    /// `xs.sorted()` on [i64], [f64] or [str]: ascending and stable; floats panic with `message`
    /// on NaN.
    ArrSorted {
        message: String,
    },
    /// `xs.reversed()`
    ArrReversed,
    /// `x.bit_len()`: the bits it takes to write an i64 taken as unsigned, so 0 for 0 and 64 for
    /// a negative.
    BitLen,
    /// `a.leading_zeros()`, `a.trailing_zeros()`: zero bits above the highest set bit, or below the
    /// lowest; 64 for 0.
    LeadingZeros,
    TrailingZeros,
    /// `a.count_ones()`: the set bits of `a` taken as unsigned (round fifteen's sudoku counted a
    /// cell's candidates with a table).
    CountOnes,
    /// `x.swap_bytes()`: the eight bytes in the other order, so `b.word_at(i).swap_bytes()` reads
    /// them big-endian, as text orders them.
    SwapBytes,
    /// `a.unsigned_lt(b)`: `<` with both taken as unsigned 64-bit numbers.
    UnsignedLt,
    /// Like Print, to stderr.
    EPrint,
    /// Ends the program with the code; panics naming `site` outside 0..=255, or in a test.
    Exit {
        site: String,
    },
    /// The environment variable's value: Option[str]. `ANVIL_` names are the runtime's: None.
    Env,
    /// The names in a directory, sorted: Result[[str], FileError].
    ListDir,
    /// `xs.parallel_map(f)`: the same as calling the pure `f` on each element in order, computed
    /// on worker threads; args: the array and the function value.
    ParallelMap,
    /// The value of an argument for a `var` parameter, made one nothing else holds: each array in
    /// it (it is an array, or a struct of arrays, numbers and such structs) copied first if it is
    /// shared, as a write to it would be, counted at `site` (the call's). Args: the value.
    Owned {
        site: String,
    },
    /// A hardware intrinsic: raw memory, atomics or an I/O port (SPEC, "Hardware"); args as
    /// `op.params()`, every one an i64. Arguments out of range panic naming `call` (the intrinsic,
    /// or the layout accessor it is, `Desc.set_len`) and `site` (`HwCheck`).
    Hw {
        op: HwOp,
        call: String,
        site: String,
    },
    /// A `bits` field of an i64 (SPEC, "Layouts"): `width` bits from bit `offset`, zero-extended;
    /// args: the word. With `with`, the word with those bits replaced; args: the word and the value,
    /// which must fit in the width (`HwCheck::Fits`, naming `call` and `site`).
    BitField {
        offset: u8,
        width: u8,
        with: bool,
        call: String,
        site: String,
    },
}

/// The hardware intrinsics. Widths are in bits. Loads give the value zero-extended; stores and
/// port writes take a value that fits in the width taken as unsigned. Memory is little-endian and
/// plain loads and stores may be unaligned; the atomics work on 8 aligned bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwOp {
    Load(u8),
    Store(u8),
    /// Acquire.
    AtomicLoad,
    /// Release.
    AtomicStore,
    /// Compare and swap, sequentially consistent: the value before; it was swapped when that
    /// equals `expected`.
    Cas,
    /// Wrapping add, sequentially consistent: the value before.
    FetchAdd,
    /// A sequentially consistent fence.
    Fence,
    /// The spin-wait hint.
    Pause,
    PortIn(u8),
    PortOut(u8),
    /// Zeroed raw memory of its own, page-aligned, that lives until the program ends: memory to
    /// test hardware code with, in the interpreter (where it is the only raw memory) and natively.
    RawRegion,
}

/// What an intrinsic's argument must be, checked before it runs, the same in every backend.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HwCheck {
    /// Fits in this many bits, taken as unsigned.
    Fits(u8),
    /// An I/O port: 0..=65535.
    Port,
    /// A multiple of 8.
    Aligned,
    /// A raw region's size: 1..=RAW_REGION_MOST.
    Size,
}

/// The largest raw region, in bytes (4 GiB).
pub const RAW_REGION_MOST: i64 = 1 << 32;

impl HwOp {
    pub const ALL: [HwOp; 21] = [
        HwOp::Load(8),
        HwOp::Load(16),
        HwOp::Load(32),
        HwOp::Load(64),
        HwOp::Store(8),
        HwOp::Store(16),
        HwOp::Store(32),
        HwOp::Store(64),
        HwOp::AtomicLoad,
        HwOp::AtomicStore,
        HwOp::Cas,
        HwOp::FetchAdd,
        HwOp::Fence,
        HwOp::Pause,
        HwOp::PortIn(8),
        HwOp::PortIn(16),
        HwOp::PortIn(32),
        HwOp::PortOut(8),
        HwOp::PortOut(16),
        HwOp::PortOut(32),
        HwOp::RawRegion,
    ];

    pub fn name(self) -> &'static str {
        match self {
            HwOp::Load(8) => "load8",
            HwOp::Load(16) => "load16",
            HwOp::Load(32) => "load32",
            HwOp::Load(_) => "load64",
            HwOp::Store(8) => "store8",
            HwOp::Store(16) => "store16",
            HwOp::Store(32) => "store32",
            HwOp::Store(_) => "store64",
            HwOp::AtomicLoad => "atomic_load",
            HwOp::AtomicStore => "atomic_store",
            HwOp::Cas => "cas",
            HwOp::FetchAdd => "fetch_add",
            HwOp::Fence => "fence",
            HwOp::Pause => "pause",
            HwOp::PortIn(8) => "port_in8",
            HwOp::PortIn(16) => "port_in16",
            HwOp::PortIn(_) => "port_in32",
            HwOp::PortOut(8) => "port_out8",
            HwOp::PortOut(16) => "port_out16",
            HwOp::PortOut(_) => "port_out32",
            HwOp::RawRegion => "raw_region",
        }
    }

    pub fn from_name(name: &str) -> Option<HwOp> {
        HwOp::ALL.into_iter().find(|op| op.name() == name)
    }

    /// Its parameters' names: one is positional, more are named, as with any call.
    pub fn params(self) -> &'static [&'static str] {
        match self {
            HwOp::Load(_) | HwOp::AtomicLoad => &["at"],
            HwOp::Store(_) | HwOp::AtomicStore => &["at", "value"],
            HwOp::Cas => &["at", "expected", "new"],
            HwOp::FetchAdd => &["at", "delta"],
            HwOp::Fence | HwOp::Pause => &[],
            HwOp::PortIn(_) => &["port"],
            HwOp::PortOut(_) => &["port", "value"],
            HwOp::RawRegion => &["bytes"],
        }
    }

    /// Whether it gives an i64 (the others give nothing).
    pub fn gives(self) -> bool {
        matches!(
            self,
            HwOp::Load(_) | HwOp::AtomicLoad | HwOp::Cas | HwOp::FetchAdd | HwOp::PortIn(_) | HwOp::RawRegion
        )
    }

    /// What each argument must be, by its index.
    pub fn checks(self) -> Vec<(usize, HwCheck)> {
        match self {
            HwOp::Store(w) if w < 64 => vec![(1, HwCheck::Fits(w))],
            HwOp::AtomicLoad | HwOp::AtomicStore | HwOp::Cas | HwOp::FetchAdd => vec![(0, HwCheck::Aligned)],
            HwOp::PortIn(_) => vec![(0, HwCheck::Port)],
            HwOp::PortOut(w) => vec![(0, HwCheck::Port), (1, HwCheck::Fits(w))],
            HwOp::RawRegion => vec![(0, HwCheck::Size)],
            _ => Vec::new(),
        }
    }

    /// The bytes it reads or writes at its address, for the interpreter's raw memory.
    pub fn bytes(self) -> u64 {
        match self {
            HwOp::Load(w) | HwOp::Store(w) => w as u64 / 8,
            HwOp::AtomicLoad | HwOp::AtomicStore | HwOp::Cas | HwOp::FetchAdd => 8,
            _ => 0,
        }
    }
}

impl HwCheck {
    /// Whether `v` passes.
    pub fn passes(self, v: i64) -> bool {
        match self {
            HwCheck::Fits(w) => (v as u64) >> w == 0,
            HwCheck::Port => (0..=65535).contains(&v),
            HwCheck::Aligned => v & 7 == 0,
            HwCheck::Size => (1..=RAW_REGION_MOST).contains(&v),
        }
    }

    /// The panic of `name` (an intrinsic, or the accessor it is) on a value that fails, as the text
    /// before the value and the text after: the native backends pass both to the runtime, which
    /// writes the value between them.
    pub fn message_parts(self, name: &str, site: &str) -> (String, String) {
        match self {
            HwCheck::Fits(w) => (
                format!("{name} of "),
                format!(", which does not fit in {w} bits (0..={}), at {site}", u64::MAX >> (64 - w as u32)),
            ),
            HwCheck::Port => (format!("{name} of port "), format!(", which is not a port (0..=65535), at {site}")),
            HwCheck::Aligned => (format!("{name} at "), format!(", which is not a multiple of 8, at {site}")),
            HwCheck::Size => {
                (format!("{name} of "), format!(" bytes, which is not in 1..={RAW_REGION_MOST}, at {site}"))
            }
        }
    }

    pub fn message(self, name: &str, v: i64, site: &str) -> String {
        let (before, after) = self.message_parts(name, site);
        format!("{before}{v}{after}")
    }
}

/// The interpreter's panic at an address no raw region holds (natively, whatever the hardware
/// does there).
pub fn raw_memory_message(name: &str, at: i64, site: &str) -> String {
    format!("{name} at {:#x}, which is not raw memory (raw_region makes it), at {site}", at as u64)
}

/// `width` bits from bit `offset` of `word`, zero-extended (a `bits` field).
pub fn bit_field(word: i64, offset: u8, width: u8) -> i64 {
    let mask = u64::MAX >> (64 - width as u32);
    (((word as u64) >> offset) & mask) as i64
}

/// `word` with `width` bits from bit `offset` replaced by `value`, which fits in them.
pub fn with_bit_field(word: i64, offset: u8, width: u8, value: i64) -> i64 {
    let mask = (u64::MAX >> (64 - width as u32)) << offset;
    (((word as u64) & !mask) | ((value as u64) << offset)) as i64
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub ty: Ty,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    /// `if c { a } else { b }`; each branch counts a run of its own for coverage, when it has an id.
    Cond {
        cond: Box<Expr>,
        then: Box<Expr>,
        otherwise: Box<Expr>,
        then_branch: Option<BranchId>,
        else_branch: Option<BranchId>,
    },
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    /// A `b"..."` literal.
    BytesLit(Vec<u8>),
    Local(LocalId),
    /// The last read of a local's value (marked by `moves::mark`): the value is taken and the
    /// local left empty, so whoever receives it may hold the only reference and change it in
    /// place. Nothing reads the local again before it is next written.
    Move(LocalId),
    /// The last read of a place inside a local (`s.items`, `rows[i]`; marked by `moves::mark`):
    /// the value is taken and the place left empty, until the statement writes the place again
    /// or for good when the local is dead. Arrays on the way are made unique first, as for a
    /// write to the place.
    Take {
        local: LocalId,
        path: Vec<Step>,
    },
    Field(Box<Expr>, usize),
    /// A call with its arguments in parameter order, and its site (`file:line:col`), named by
    /// `profile` as where a copy in the callee came from.
    Call(FuncId, Vec<Expr>, String),
    /// A declared function as a value.
    FnRef(FuncId),
    /// A function literal as a value: `func` with the captured values, in the order of its
    /// first params.
    Closure {
        func: FuncId,
        captures: Vec<Expr>,
    },
    /// Calls a function value with arguments in parameter order (the value is evaluated first);
    /// the site as for `Call`.
    CallValue(Box<Expr>, Vec<Expr>, String),
    StructLit(StructId, Vec<Expr>),
    ArrayLit(Vec<Expr>),
    /// Construct `variant` of an enum; `fields` are that variant's fields in order.
    Variant {
        enum_id: EnumId,
        variant: usize,
        fields: Vec<Expr>,
    },
    Index {
        base: Box<Expr>,
        index: Box<Expr>,
        site: String,
        /// The index cannot change a local (see `mutates`), so when it is evaluated cannot be seen.
        plain: bool,
    },
    /// `xs[from..to]` of an array or a str (byte offsets on character boundaries): a new value.
    Slice {
        base: Box<Expr>,
        from: Box<Expr>,
        to: Box<Expr>,
        site: String,
    },
    /// Entries evaluated in order, key then value; a repeated key panics with `duplicate`.
    MapLit {
        entries: Vec<(Expr, Expr)>,
        duplicate: String,
    },
    /// `m.set(key: k, value: v)` on the map at a place: replaces or inserts. `at` is its site,
    /// named by `profile` for a copy it makes (as for push, pop and remove). With `get`, it is
    /// `m.get_or_set(key: k, value: v)`: a value already there is kept, and the value the map then
    /// holds for `k` is the result (`v` is evaluated either way).
    MapSet {
        local: LocalId,
        path: Vec<Step>,
        key: Box<Expr>,
        value: Box<Expr>,
        at: String,
        get: bool,
    },
    /// `m.remove(k)` on the map at a place; panics with `missing` if the key is absent.
    MapRemove {
        local: LocalId,
        path: Vec<Step>,
        key: Box<Expr>,
        missing: String,
        at: String,
    },
    /// Concatenation of the text of each part (str, i64, f64 with its unit, bool).
    Interp(Vec<Expr>),
    /// `a + b` on str or bytes; the site (`file:line:col`) names a copy it makes (`concat_appends`).
    StrConcat(Box<Expr>, Box<Expr>, String),
    /// `xs.push(v)` on the array at a place.
    Push {
        local: LocalId,
        path: Vec<Step>,
        value: Box<Expr>,
        at: String,
    },
    /// `xs.pop()`: removes and returns the last element; panics with `message` when empty.
    Pop {
        local: LocalId,
        path: Vec<Step>,
        message: String,
        at: String,
    },
    /// `xs.truncate(n)`: keeps the first `len` elements; panics with `message` unless
    /// `0 <= len <= xs.len()`.
    Truncate {
        local: LocalId,
        path: Vec<Step>,
        len: Box<Expr>,
        message: String,
        at: String,
    },
    /// `e?` on Option/Result: the success payload, or return the failure from the function.
    /// The value is first stored in the hidden local `held`; `ret_enum` is the function's return type.
    Try {
        held: LocalId,
        inner: Box<Expr>,
        ret_enum: EnumId,
    },
    /// Checked integer arithmetic. `overflow` and `div_zero` are the panic messages.
    IArith {
        op: IOp,
        l: Box<Expr>,
        r: Box<Expr>,
        overflow: String,
        div_zero: String,
    },
    FArith(FOp, Box<Expr>, Box<Expr>),
    Cmp(CmpOp, Box<Expr>, Box<Expr>),
    And(Box<Expr>, Box<Expr>),
    Or(Box<Expr>, Box<Expr>),
    Not(Box<Expr>),
    INeg {
        e: Box<Expr>,
        overflow: String,
    },
    FNeg(Box<Expr>),
    /// A bit operation on two i64s; a shift panics naming `site` unless its amount is in 0..=63
    /// (`shift_message`). Bits shifted out are dropped.
    Bits {
        op: BitOp,
        l: Box<Expr>,
        r: Box<Expr>,
        site: String,
    },
    /// `~x`
    BitNot(Box<Expr>),
    Builtin(Builtin, Vec<Expr>),
}

/// Whether evaluating `e` reads or writes local `l` anywhere (function literals' bodies are
/// functions of their own; what they captured is read where the literal is).
pub fn uses_local(e: &Expr, l: LocalId) -> bool {
    named_local(e) == Some(l) || children(e).into_iter().any(|c| uses_local(c, l))
}

/// The local `e` itself names: read (`Local`, `Move`, `Take`), changed in place (push, pop, set,
/// remove) or holding a value (`?`). The locals its children name are theirs.
pub fn named_local(e: &Expr) -> Option<LocalId> {
    match &e.kind {
        ExprKind::Local(l)
        | ExprKind::Move(l)
        | ExprKind::Take { local: l, .. }
        | ExprKind::Push { local: l, .. }
        | ExprKind::Pop { local: l, .. }
        | ExprKind::Truncate { local: l, .. }
        | ExprKind::MapSet { local: l, .. }
        | ExprKind::MapRemove { local: l, .. }
        | ExprKind::Try { held: l, .. } => Some(*l),
        _ => None,
    }
}

// The expressions evaluated as part of `e` (index expressions of places included), in no
// particular order; function literals' bodies are functions of their own and are left out.
macro_rules! children_fn {
    ($name:ident $(, $m:tt)?) => {
        pub fn $name(e: & $($m)? Expr) -> Vec<& $($m)? Expr> {
            let mut out = Vec::new();
            match & $($m)? e.kind {
                ExprKind::Int(_)
                | ExprKind::Float(_)
                | ExprKind::Bool(_)
                | ExprKind::Str(_)
                | ExprKind::BytesLit(_)
                | ExprKind::FnRef(_)
                | ExprKind::Local(_)
                | ExprKind::Move(_) => {}
                ExprKind::Push { path, value, .. }
                | ExprKind::MapRemove { path, key: value, .. }
                | ExprKind::Truncate { path, len: value, .. } => {
                    for s in path {
                        if let Step::Index { index, .. } = s {
                            out.push(index);
                        }
                    }
                    out.push(& $($m)? **value);
                }
                ExprKind::Pop { path, .. } | ExprKind::Take { path, .. } => {
                    for s in path {
                        if let Step::Index { index, .. } = s {
                            out.push(index);
                        }
                    }
                }
                ExprKind::MapSet { path, key, value, .. } => {
                    for s in path {
                        if let Step::Index { index, .. } = s {
                            out.push(index);
                        }
                    }
                    out.push(& $($m)? **key);
                    out.push(& $($m)? **value);
                }
                ExprKind::Slice { base, from, to, .. } => {
                    out.push(& $($m)? **base);
                    out.push(& $($m)? **from);
                    out.push(& $($m)? **to);
                }
                ExprKind::MapLit { entries, .. } => {
                    for (k, v) in entries {
                        out.push(k);
                        out.push(v);
                    }
                }
                ExprKind::CallValue(callee, es, _) => {
                    out.push(& $($m)? **callee);
                    for x in es {
                        out.push(x);
                    }
                }
                ExprKind::Cond { cond, then, otherwise, .. } => {
                    out.push(& $($m)? **cond);
                    out.push(& $($m)? **then);
                    out.push(& $($m)? **otherwise);
                }
                ExprKind::Bits { l: a, r: b, .. }
                | ExprKind::IArith { l: a, r: b, .. }
                | ExprKind::FArith(_, a, b)
                | ExprKind::Cmp(_, a, b)
                | ExprKind::And(a, b)
                | ExprKind::Or(a, b)
                | ExprKind::StrConcat(a, b, _)
                | ExprKind::Index { base: a, index: b, .. } => {
                    out.push(& $($m)? **a);
                    out.push(& $($m)? **b);
                }
                ExprKind::BitNot(x)
                | ExprKind::Field(x, _)
                | ExprKind::Not(x)
                | ExprKind::FNeg(x)
                | ExprKind::INeg { e: x, .. }
                | ExprKind::Try { inner: x, .. } => out.push(& $($m)? **x),
                ExprKind::Closure { captures: es, .. }
                | ExprKind::Call(_, es, _)
                | ExprKind::StructLit(_, es)
                | ExprKind::ArrayLit(es)
                | ExprKind::Interp(es)
                | ExprKind::Builtin(_, es)
                | ExprKind::Variant { fields: es, .. } => {
                    for x in es {
                        out.push(x);
                    }
                }
            }
            out
        }
    };
}
children_fn!(children);
children_fn!(children_mut, mut);

/// The functions reachable from `roots` through calls and function values: what a build of those
/// entries holds. Contracts count as their function's own code.
pub fn reachable(program: &Program, roots: impl IntoIterator<Item = FuncId>) -> Vec<bool> {
    fn expr(e: &Expr, out: &mut Vec<FuncId>) {
        match &e.kind {
            ExprKind::Call(f, ..) | ExprKind::FnRef(f) | ExprKind::Closure { func: f, .. } => out.push(*f),
            _ => {}
        }
        for c in children(e) {
            expr(c, out);
        }
    }
    fn steps(path: &[Step], out: &mut Vec<FuncId>) {
        for s in path {
            if let Step::Index { index, .. } = s {
                expr(index, out);
            }
        }
    }
    fn stmts(body: &[Stmt], out: &mut Vec<FuncId>) {
        for s in body {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, out),
                Stmt::Assign(_, path, e, _) => {
                    steps(path, out);
                    expr(e, out);
                }
                Stmt::If(c, a, b) => {
                    expr(c, out);
                    stmts(a, out);
                    stmts(b, out);
                }
                Stmt::While(c, body) => {
                    expr(c, out);
                    stmts(body, out);
                }
                Stmt::For(_, from, to, body) => {
                    expr(from, out);
                    expr(to, out);
                    stmts(body, out);
                }
                Stmt::ForEach { iter, body, .. } => {
                    expr(iter, out);
                    stmts(body, out);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    expr(scrutinee, out);
                    for a in arms {
                        stmts(&a.body, out);
                    }
                }
                Stmt::Return(None)
                | Stmt::Break
                | Stmt::Continue
                | Stmt::Reached(_)
                | Stmt::Drop(_)
                | Stmt::Line(_) => {}
            }
        }
    }
    let mut seen = vec![false; program.funcs.len()];
    let mut todo: Vec<FuncId> = roots.into_iter().collect();
    while let Some(f) = todo.pop() {
        if std::mem::replace(&mut seen[f], true) {
            continue;
        }
        let func = &program.funcs[f];
        let mut out = Vec::new();
        stmts(&func.body, &mut out);
        for c in func.requires.iter().chain(&func.ensures) {
            expr(&c.expr, &mut out);
        }
        todo.extend(out.into_iter().filter(|g| !seen[*g]));
    }
    seen
}

/// Whether an extern's file is assembly (`.S`, run through the C preprocessor, or `.s`): only a
/// freestanding build links it (SPEC, "Assembly").
pub fn is_assembly(file: &str) -> bool {
    file.ends_with(".S") || file.ends_with(".s")
}

/// The panic of a call, in a hosted run, of an extern written in assembly: the interpreter's, and
/// the body hosted builds give such a function (`Program::hosted`).
pub fn assembly_message(name: &str) -> String {
    format!("`{name}` is written in assembly, which only a freestanding build runs")
}

impl Program {
    /// Whether `f` is an extern whose file is assembly.
    pub fn in_assembly(&self, f: &Func) -> bool {
        matches!(&f.external, Some(ExternFn { file: Some(i), .. }) if is_assembly(&self.c_files[*i].name))
    }

    /// The program a hosted build compiles: each extern written in assembly becomes a function that
    /// panics as the interpreter does when it is called (`assembly_message`), so nothing links the
    /// assembly, which may be a kernel's and cannot run under an operating system. None when there
    /// is no such extern.
    pub fn hosted(&self) -> Option<Program> {
        if !self.funcs.iter().any(|f| self.in_assembly(f)) {
            return None;
        }
        let mut p = self.clone();
        for f in &mut p.funcs {
            if !self.in_assembly(f) {
                continue;
            }
            f.external = None;
            let message = assembly_message(&f.name);
            let fail = Expr { kind: ExprKind::Bool(false), ty: Ty::Bool };
            f.body = vec![Stmt::Expr(Expr {
                kind: ExprKind::Builtin(Builtin::Assert { message }, vec![fail]),
                ty: Ty::Void,
            })];
            let zero = match f.ret {
                Ty::I64 => Some(ExprKind::Int(0)),
                Ty::F64(_) => Some(ExprKind::Float(0.0)),
                _ => None,
            };
            if let Some(kind) = zero {
                f.body.push(Stmt::Return(Some(Expr { kind, ty: f.ret.clone() })));
            }
        }
        Some(p)
    }
}

/// Whether `program` holds an f64 anywhere: a value, a local, a field, a variant's field or a
/// function's type. A freestanding build of one that does not leaves floating point out of its
/// runtime (ANVIL_NO_FLOATS), so it compiles where the C compiler may use none
/// (`-mgeneral-regs-only`, as a kernel is built).
pub fn uses_floats(program: &Program) -> bool {
    program.structs.iter().any(|s| s.fields.iter().any(|(_, t)| has_f64(t)))
        || program.enums.iter().any(|e| e.variants.iter().any(|v| v.fields.iter().any(|(_, t)| has_f64(t))))
        || program.funcs.iter().any(func_uses_floats)
}

/// Whether `t` is an f64, or an array, map or function type that holds one.
fn has_f64(t: &Ty) -> bool {
    match t {
        Ty::F64(_) => true,
        Ty::Array(e) => has_f64(e),
        Ty::Map(k, v) => has_f64(k) || has_f64(v),
        Ty::Fn(f) => f.params.iter().any(has_f64) || has_f64(&f.ret),
        _ => false,
    }
}

/// Whether `f` holds an f64: its result, a parameter or local, or any value it works out (the
/// `float` lint of kernel modules).
pub fn func_uses_floats(f: &Func) -> bool {
    let mut found = has_f64(&f.ret) || f.locals.iter().any(|l| has_f64(&l.ty));
    each_expr(f, &mut |e| found |= has_f64(&e.ty));
    found
}

/// The first raw hardware intrinsic `f` calls itself, by name: a load, store, atomic, fence,
/// pause or port, not a layout's accessor and not `raw_region` (the `hardware` lint).
pub fn raw_intrinsic(f: &Func) -> Option<&'static str> {
    let mut found = None;
    each_expr(f, &mut |e| {
        if let ExprKind::Builtin(Builtin::Hw { op, call, .. }, _) = &e.kind {
            if found.is_none() && *op != HwOp::RawRegion && call == op.name() {
                found = Some(op.name());
            }
        }
    });
    found
}

/// The functions each function calls by name, once each, in the order first called.
pub fn callees(program: &Program) -> Vec<Vec<FuncId>> {
    program
        .funcs
        .iter()
        .map(|f| {
            let mut out: Vec<FuncId> = Vec::new();
            each_expr(f, &mut |e| {
                if let ExprKind::Call(g, ..) = &e.kind {
                    if !out.contains(g) {
                        out.push(*g);
                    }
                }
            });
            out
        })
        .collect()
}

/// A shortest chain of calls from `f` back to itself (`[f, g, f]`), when there is one (the
/// `recursion` lint): calls of function values are not followed.
pub fn cycle_through(callees: &[Vec<FuncId>], f: FuncId) -> Option<Vec<FuncId>> {
    let mut from: Vec<Option<FuncId>> = vec![None; callees.len()];
    let mut queue = std::collections::VecDeque::from([f]);
    let mut seen = vec![false; callees.len()];
    seen[f] = true;
    while let Some(g) = queue.pop_front() {
        for &h in &callees[g] {
            if h == f {
                let mut chain = vec![g];
                let mut at = g;
                while at != f {
                    at = from[at].expect("a chain back to the start");
                    chain.push(at);
                }
                chain.reverse();
                chain.push(f);
                return Some(chain);
            }
            if !std::mem::replace(&mut seen[h], true) {
                from[h] = Some(g);
                queue.push_back(h);
            }
        }
    }
    None
}

/// Every expression of `func` (its body and contracts), each before its parts.
fn each_expr(func: &Func, visit: &mut dyn FnMut(&Expr)) {
    fn expr(e: &Expr, visit: &mut dyn FnMut(&Expr)) {
        visit(e);
        for c in children(e) {
            expr(c, visit);
        }
    }
    fn stmts(body: &[Stmt], visit: &mut dyn FnMut(&Expr)) {
        for s in body {
            match s {
                Stmt::Let(_, e) | Stmt::Expr(e) | Stmt::Return(Some(e)) => expr(e, visit),
                Stmt::Assign(_, path, e, _) => {
                    for step in path {
                        if let Step::Index { index, .. } = step {
                            expr(index, visit);
                        }
                    }
                    expr(e, visit);
                }
                Stmt::If(c, a, b) => {
                    expr(c, visit);
                    stmts(a, visit);
                    stmts(b, visit);
                }
                Stmt::While(c, body) => {
                    expr(c, visit);
                    stmts(body, visit);
                }
                Stmt::For(_, from, to, body) => {
                    expr(from, visit);
                    expr(to, visit);
                    stmts(body, visit);
                }
                Stmt::ForEach { iter, body, .. } => {
                    expr(iter, visit);
                    stmts(body, visit);
                }
                Stmt::Match { scrutinee, arms, .. } => {
                    expr(scrutinee, visit);
                    for a in arms {
                        stmts(&a.body, visit);
                    }
                }
                Stmt::Return(None)
                | Stmt::Break
                | Stmt::Continue
                | Stmt::Reached(_)
                | Stmt::Drop(_)
                | Stmt::Line(_) => {}
            }
        }
    }
    stmts(&func.body, visit);
    for c in func.requires.iter().chain(&func.ensures) {
        expr(&c.expr, visit);
    }
}

/// Which functions touch hardware, themselves or through what they call: those that declare or
/// use `hw`, so every `sealed fn`, whose signature does not say so, and its callers. A function
/// that calls a function value counts with them when a function that touches hardware is used as
/// a value anywhere. Whatever runs a function again, or on made-up arguments (summing calls into
/// a loop, `cost`, the contract lint), asks this, not the signature: a sealed function's looks pure.
pub fn touching_hw(program: &Program) -> Vec<bool> {
    let n = program.funcs.len();
    let mut touch = vec![false; n];
    let mut callees: Vec<Vec<FuncId>> = vec![Vec::new(); n];
    let mut as_values: Vec<FuncId> = Vec::new();
    let mut calls_values = vec![false; n];
    for (id, f) in program.funcs.iter().enumerate() {
        touch[id] = f.effects.has(Effect::Hw);
        each_expr(f, &mut |e| match &e.kind {
            ExprKind::Builtin(Builtin::Hw { .. }, _) => touch[id] = true,
            ExprKind::Builtin(Builtin::ParallelMap, _) | ExprKind::CallValue(..) => calls_values[id] = true,
            ExprKind::Call(g, ..) => callees[id].push(*g),
            ExprKind::FnRef(g) | ExprKind::Closure { func: g, .. } => {
                callees[id].push(*g);
                as_values.push(*g);
            }
            _ => {}
        });
    }
    loop {
        let mut changed = false;
        let valued = as_values.iter().any(|g| touch[*g]);
        for id in 0..n {
            if !touch[id] && (callees[id].iter().any(|g| touch[*g]) || (valued && calls_values[id])) {
                touch[id] = true;
                changed = true;
            }
        }
        if !changed {
            return touch;
        }
    }
}

/// `l = l + a + b + ...` on a str or bytes local, where no part reads `l`: the parts to append,
/// in order. Both backends append them in place when `l` holds the only reference to its text,
/// which grows into room that doubles, so building text this way is linear, not quadratic.
pub fn append_parts(l: LocalId, e: &Expr) -> Option<Vec<&Expr>> {
    let mut parts = Vec::new();
    let mut cur = e;
    loop {
        match &cur.kind {
            ExprKind::StrConcat(left, right, _) => {
                parts.push(&**right);
                cur = left;
            }
            ExprKind::Local(x) if *x == l && !parts.is_empty() => break,
            _ => return None,
        }
    }
    parts.reverse();
    if parts.iter().any(|p| uses_local(p, l)) {
        return None;
    }
    Some(parts)
}

/// Whether `a + b` (a StrConcat) appends `b` to the text of `a` instead of copying both: when
/// `a` is a value handed over (a move or a take, see `moves`), what a call returned, or itself
/// such an append, so it may be the only reference. Then `return s + x`, `f(s) + x` and
/// `p.name = p.name + x` grow the text in place like `s = s + x` (`append_parts`) does; both
/// backends use this rule.
pub fn concat_appends(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::StrConcat(left, _, _) => {
            matches!(
                left.kind,
                ExprKind::Move(_) | ExprKind::Take { .. } | ExprKind::Call(..) | ExprKind::CallValue(..)
            ) || concat_appends(left)
        }
        _ => false,
    }
}

/// Whether an argument of a call is evaluated after the others: a value handed over by plain
/// steps, which does nothing and cannot panic. So `f(w: next, at: next.now)` reads `next.now`
/// first and can then hand `next` over. Both backends use this rule.
pub fn arg_comes_last(e: &Expr) -> bool {
    match &e.kind {
        ExprKind::Move(_) => true,
        ExprKind::Take { path, .. } => path.iter().all(|s| matches!(s, Step::Field(_))),
        // Handed to a `var` parameter: what is moved comes last as it would unwrapped.
        ExprKind::Builtin(Builtin::Owned { .. }, inner) => arg_comes_last(&inner[0]),
        _ => false,
    }
}

/// The room text of `len` bytes has to grow into when it is appended to in place: a power of two
/// above it, at least 16. Mirrors `text_room` in the C runtime.
pub fn text_room(len: u64) -> u64 {
    (len + 1).next_power_of_two().max(16)
}

// ---- shared runtime semantics: both backends must use these ----

pub const PANIC_EXIT_CODE: i32 = 101;

pub fn overflow_message(op: &str, site: &str) -> String {
    format!("integer overflow in `{op}` at {site}")
}
/// Whether a panic is integer overflow (of `+`, `-`, `*`, `/`, negation or `abs`).
pub fn is_overflow(message: &str) -> bool {
    message.starts_with("integer overflow in `")
}
pub fn div_zero_message(site: &str) -> String {
    format!("division by zero at {site}")
}
pub fn main_exit_message(code: i64) -> String {
    format!("main returned {code}, outside the exit code range 0..=255")
}
/// Mirrors anvil_panic_index in the C runtime.
pub fn index_message(index: i64, len: i64, site: &str) -> String {
    format!("index {index} out of bounds for length {len} at {site}")
}
pub fn pop_message(site: &str) -> String {
    format!("pop from an empty array at {site}")
}
pub fn truncate_message(site: &str) -> String {
    format!("truncate to a length outside 0..=len() at {site}")
}
/// Mirrors the bounds check of anvil_arr_slice and anvil_str_slice in the C runtime.
pub fn slice_message(from: i64, to: i64, len: i64, site: &str) -> String {
    format!("slice {from}..{to} out of bounds for length {len} at {site}")
}
/// Mirrors the character check of anvil_str_slice.
pub fn slice_char_message(from: i64, to: i64, site: &str) -> String {
    format!("slice {from}..{to} splits a character at {site}")
}
pub fn find_from_message(at: i64, len: i64, site: &str) -> String {
    format!("find from {at} out of bounds for length {len} at {site}")
}
pub fn word_at_message(at: i64, len: i64, site: &str) -> String {
    format!("word at {at} out of bounds for length {len} at {site}")
}
pub fn word_bytes_message(n: i64, words: i64, site: &str) -> String {
    format!("word_bytes of {n} bytes out of bounds for {words} words at {site}")
}
pub fn split_message(site: &str) -> String {
    format!("split with an empty separator at {site}")
}
pub fn duplicate_key_message(site: &str) -> String {
    format!("duplicate key in the map literal at {site}")
}
pub fn exit_message(code: i64, site: &str) -> String {
    format!("exit({code}) is outside the exit code range 0..=255 at {site}")
}
pub fn exit_in_test_message(code: i64, site: &str) -> String {
    format!("exit({code}) in a test at {site}; a test ends by returning")
}

/// Names `env` never reads: the runtime's own settings.
pub const RESERVED_ENV_PREFIX: &str = "ANVIL_";

pub fn replace_message(site: &str) -> String {
    format!("replace with an empty `old` at {site}")
}
pub fn fixed_message(site: &str) -> String {
    format!("fixed takes 0..=17 digits at {site}")
}
pub fn sorted_message(site: &str) -> String {
    format!("sorted found nan, which has no order, at {site}")
}

/// `to_upper` and `to_lower`: ASCII letters change, every other character stays. Mirrors
/// anvil_str_case.
pub fn case_text(s: &str, upper: bool) -> String {
    if upper {
        s.to_ascii_uppercase()
    } else {
        s.to_ascii_lowercase()
    }
}

/// `x.fixed(n)`: the value rounded to n digits after the point, the nearest such decimal (ties
/// to even, as the exact binary value decides); `nan`, `inf` and `-inf` as in print. Mirrors
/// anvil_f64_fixed.
pub fn fixed_text(v: f64, n: usize) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    format!("{v:.n$}")
}

/// Mirrors anvil_check_shift in the C runtime.
pub fn shift_message(n: i64, site: &str) -> String {
    format!("shift by {n} at {site}; shifts take 0..=63")
}

/// Mirrors anvil_saturating_pow in the C runtime.
pub fn pow_message(n: i64, site: &str) -> String {
    format!("saturating_pow by {n} at {site}; exponents take 0 or more")
}

/// `base` to the power of `n` (0 or more), stopping at i64::MIN or i64::MAX; mirrors
/// anvil_saturating_pow in the C runtime.
pub fn saturating_pow(base: i64, n: i64) -> i64 {
    match u32::try_from(n) {
        Ok(n) => base.saturating_pow(n),
        // More than u32::MAX: 0, 1 and -1 stay where they are; anything else is past the ends.
        Err(_) if base == 0 || base == 1 => base,
        Err(_) if base == -1 => {
            if n % 2 == 0 {
                1
            } else {
                -1
            }
        }
        Err(_) => {
            if base < 0 && n % 2 == 1 {
                i64::MIN
            } else {
                i64::MAX
            }
        }
    }
}

/// Mirrors anvil_bytes_of in the C runtime.
pub fn byte_message(v: i64, site: &str) -> String {
    format!("bytes_of got {v}, which is not a byte (0..=255), at {site}")
}
pub fn to_byte_message(v: i64, site: &str) -> String {
    format!("to_byte of {v}, which is not a byte (0..=255), at {site}")
}

/// Mirrors anvil_bytes_hex.
pub fn hex_text(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Mirrors anvil_read_line in the C runtime.
pub fn read_line_message(site: &str) -> String {
    format!("read_line read text that is not UTF-8 at {site}")
}

/// What `trim` removes from both ends: space, tab, `\r` and `\n`. Mirrors anvil_str_trim.
pub fn trim_text(s: &str) -> &str {
    s.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'))
}

/// `parse_i64`: an optional `-` and one or more ASCII digits, nothing else, in range. Mirrors
/// anvil_str_parse_i64.
pub fn parse_i64_text(s: &str) -> Option<i64> {
    let digits = s.strip_prefix('-').unwrap_or(s);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `parse_f64`: an optional `-`, digits, optionally `.` and digits, optionally `e` or `E`, an
/// optional sign and digits; the nearest double, which must be finite. Mirrors
/// anvil_str_parse_f64 (strtod, also correctly rounded).
pub fn parse_f64_text(s: &str) -> Option<f64> {
    if !float_syntax(s.as_bytes()) {
        return None;
    }
    s.parse::<f64>().ok().filter(|v| v.is_finite())
}

fn float_syntax(b: &[u8]) -> bool {
    let mut i = usize::from(b.first() == Some(&b'-'));
    let digits = |i: &mut usize| {
        let start = *i;
        while *i < b.len() && b[*i].is_ascii_digit() {
            *i += 1;
        }
        *i > start
    };
    if !digits(&mut i) {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        if !digits(&mut i) {
            return false;
        }
    }
    if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
        i += 1;
        if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
            i += 1;
        }
        if !digits(&mut i) {
            return false;
        }
    }
    i == b.len()
}

/// The key under which a run that keeps writes in memory stores a file: the path as written,
/// with `\` read as `/`. Mirrors fs_key in the C runtime.
/// The FNV-1a hash of a file's bytes, as goldens show what a program wrote. Mirrors fnv64 in the
/// C runtime.
pub fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3))
}

pub fn memory_file_key(path: &str) -> String {
    path.replace('\\', "/")
}

/// Mirrors anvil_random_below in the C runtime.
pub fn random_below_message(n: i64, site: &str) -> String {
    format!("random_below({n}) needs a bound above 0 at {site}")
}

/// The one random sequence of every run (SplitMix64; mirrored by the C runtime). It starts from
/// seed 0, so a program that never calls `random_seed` draws the same numbers every time.
#[derive(Clone, Debug, Default)]
pub struct Random(u64);

impl Random {
    pub fn seeded(seed: i64) -> Random {
        Random(seed as u64)
    }
    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// Uniform in 0..n for n > 0: draws below 2^64 mod n are rejected, so no value is favoured.
    pub fn below(&mut self, n: i64) -> i64 {
        let n = n as u64;
        let reject = n.wrapping_neg() % n;
        loop {
            let x = self.next_u64();
            if x >= reject {
                return (x % n) as i64;
            }
        }
    }
    pub fn unit_f64(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }
}

/// The virtual clock of tests and goldens: the n-th read (from 0) gives n milliseconds.
pub const VIRTUAL_TICK_NS: i64 = 1_000_000;

/// What a failed `assert(a == b)` says: the assertion and each side, as `print` writes it; text is
/// quoted, and when it is long, cut to where the sides first differ. The C runtime words it the
/// same (`anvil_panic_sides`).
pub fn failed_sides(message: &str, left: &str, right: &str, text: bool) -> String {
    /// Text up to this long is shown whole; longer, this much before the first difference and this
    /// much in all.
    const WHOLE: usize = 300;
    const BEFORE: usize = 40;
    const SHOWN: usize = 200;
    fn quoted(s: &str) -> String {
        let mut out = String::from("\"");
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }
    if !text {
        return format!("{message}\n  left:  {left}\n  right: {right}");
    }
    if left.len().max(right.len()) <= WHOLE {
        return format!("{message}\n  left:  {}\n  right: {}", quoted(left), quoted(right));
    }
    let same = left.bytes().zip(right.bytes()).take_while(|(a, b)| a == b).count();
    let part = |s: &str| {
        let mut from = same.saturating_sub(BEFORE).min(s.len());
        while !s.is_char_boundary(from) {
            from -= 1;
        }
        let mut to = (from + SHOWN).min(s.len());
        while !s.is_char_boundary(to) {
            to -= 1;
        }
        let (open, close) = (if from > 0 { "..." } else { "" }, if to < s.len() { "..." } else { "" });
        format!("{open}{}{close}", quoted(&s[from..to]))
    };
    format!(
        "{message}\n  left:  {}\n  right: {}\n  first difference at byte {same}, of {} and {} bytes",
        part(left),
        part(right),
        left.len(),
        right.len()
    )
}

/// Whether evaluating `e` can change a local (only push and pop do).
pub fn mutates(e: &Expr) -> bool {
    let any = |es: &[Expr]| es.iter().any(mutates);
    match &e.kind {
        ExprKind::Push { .. }
        | ExprKind::Pop { .. }
        | ExprKind::Truncate { .. }
        | ExprKind::MapSet { .. }
        | ExprKind::MapRemove { .. } => true,
        ExprKind::Slice { base, from, to, .. } => mutates(base) || mutates(from) || mutates(to),
        ExprKind::MapLit { entries, .. } => entries.iter().any(|(k, v)| mutates(k) || mutates(v)),
        ExprKind::Int(_)
        | ExprKind::Float(_)
        | ExprKind::Bool(_)
        | ExprKind::Str(_)
        | ExprKind::BytesLit(_)
        | ExprKind::Local(_)
        | ExprKind::FnRef(_) => false,
        // A move empties a local, and a take a place, that nothing read after it in its statement
        // names.
        ExprKind::Move(_) | ExprKind::Take { .. } => false,
        ExprKind::CallValue(callee, es, _) => mutates(callee) || any(es),
        ExprKind::Bits { l, r, .. } => mutates(l) || mutates(r),
        ExprKind::BitNot(x) => mutates(x),
        ExprKind::Closure { captures: es, .. } => any(es),
        ExprKind::Field(x, _) | ExprKind::Not(x) | ExprKind::FNeg(x) | ExprKind::INeg { e: x, .. } => mutates(x),
        ExprKind::Try { inner, .. } => mutates(inner),
        ExprKind::Index { base, index, .. } => mutates(base) || mutates(index),
        ExprKind::IArith { l, r, .. }
        | ExprKind::FArith(_, l, r)
        | ExprKind::Cmp(_, l, r)
        | ExprKind::And(l, r)
        | ExprKind::Or(l, r)
        | ExprKind::StrConcat(l, r, _) => mutates(l) || mutates(r),
        ExprKind::Cond { cond, then, otherwise, .. } => mutates(cond) || mutates(then) || mutates(otherwise),
        ExprKind::Call(_, es, _)
        | ExprKind::StructLit(_, es)
        | ExprKind::ArrayLit(es)
        | ExprKind::Interp(es)
        | ExprKind::Builtin(_, es)
        | ExprKind::Variant { fields: es, .. } => any(es),
    }
}

pub fn missing_key_message(site: &str) -> String {
    format!("remove of a key the map does not have at {site}")
}

/// i64 -> f64 range limits for to_i64: values must lie in [-2^63, 2^63).
pub const TO_I64_MIN: f64 = -9223372036854775808.0;
pub const TO_I64_MAX_EXCLUSIVE: f64 = 9223372036854775808.0;

/// Anvil's float text: shortest round-trip digits; positional when the decimal exponent is in
/// [-5, 17), scientific otherwise; always contains a `.`. Mirrors anvil_format_f64 in the C runtime.
pub fn format_f64(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v < 0.0 { "-inf".into() } else { "inf".into() };
    }
    let mut sci = String::new();
    for prec in 1..=17usize {
        sci = format!("{:.*e}", prec - 1, v);
        if sci.parse::<f64>().unwrap() == v {
            break;
        }
    }
    let (mant, exp) = sci.split_once('e').unwrap();
    let exp10: i32 = exp.parse().unwrap();
    let neg = mant.starts_with('-');
    let mut digits: Vec<u8> = mant.bytes().filter(|b| b.is_ascii_digit()).collect();
    while digits.len() > 1 && *digits.last().unwrap() == b'0' {
        digits.pop();
    }
    let nd = digits.len() as i32;
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if (-5..17).contains(&exp10) {
        if exp10 < 0 {
            out.push_str("0.");
            for _ in 0..(-exp10 - 1) {
                out.push('0');
            }
            out.push_str(std::str::from_utf8(&digits).unwrap());
        } else {
            let mut i = 0;
            while i <= exp10 {
                out.push(if i < nd { digits[i as usize] as char } else { '0' });
                i += 1;
            }
            out.push('.');
            if i >= nd {
                out.push('0');
            }
            while i < nd {
                out.push(digits[i as usize] as char);
                i += 1;
            }
        }
    } else {
        out.push(digits[0] as char);
        out.push('.');
        if nd == 1 {
            out.push('0');
        }
        out.push_str(std::str::from_utf8(&digits[1..]).unwrap());
        out.push_str(&format!("e{exp10}"));
    }
    out
}

pub struct TyDisplay<'a> {
    pub ty: &'a Ty,
    pub structs: &'a [StructDef],
    pub enums: &'a [EnumDef],
}

impl fmt::Display for TyDisplay<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.ty {
            Ty::Void => write!(f, "nothing"),
            Ty::I64 => write!(f, "i64"),
            Ty::F64(u) if u.is_dimensionless() => write!(f, "f64"),
            Ty::F64(u) => write!(f, "f64[{u}]"),
            Ty::Bool => write!(f, "bool"),
            Ty::Str => write!(f, "str"),
            Ty::Bytes => write!(f, "bytes"),
            Ty::Struct(id) => write!(f, "{}", self.structs[*id].name),
            Ty::Array(t) => write!(f, "[{}]", TyDisplay { ty: t, structs: self.structs, enums: self.enums }),
            Ty::Map(k, v) => write!(
                f,
                "Map[{}, {}]",
                TyDisplay { ty: k, structs: self.structs, enums: self.enums },
                TyDisplay { ty: v, structs: self.structs, enums: self.enums }
            ),
            Ty::Enum(id) => write!(f, "{}", self.enums[*id].name),
            Ty::Fn(t) => {
                let shown = |ty| TyDisplay { ty, structs: self.structs, enums: self.enums }.to_string();
                let params: Vec<String> = t.params.iter().map(shown).collect();
                write!(f, "fn({})", params.join(", "))?;
                match &t.ret {
                    Ty::Void => {}
                    Ty::Fn(_) => write!(f, " -> ({})", shown(&t.ret))?,
                    r => write!(f, " -> {}", shown(r))?,
                }
                let effects: Vec<&str> = t.effects.iter().map(Effect::name).collect();
                if !effects.is_empty() {
                    write!(f, " uses {}", effects.join(", "))?;
                }
                if t.noalloc {
                    write!(f, " noalloc")?;
                }
                Ok(())
            }
            Ty::Param(name) => write!(f, "{name}"),
            Ty::Error => write!(f, "<error>"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::format_f64;

    #[test]
    fn float_text() {
        let cases = [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (3.5, "3.5"),
            (0.1, "0.1"),
            (100.0, "100.0"),
            (1e16, "10000000000000000.0"),
            (1e17, "1.0e17"),
            (1.5e-5, "0.000015"),
            (1.5e-6, "1.5e-6"),
            (123456.789, "123456.789"),
            (f64::MAX, "1.7976931348623157e308"),
            (5e-324, "5.0e-324"),
            (2.0f64.sqrt(), "1.4142135623730951"),
        ];
        for (v, s) in cases {
            assert_eq!(format_f64(v), s, "formatting {v:e}");
        }
    }
}
