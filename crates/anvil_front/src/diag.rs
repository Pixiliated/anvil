//! Diagnostics: every error has a stable code, an exact location and, where one exists, typed fixes.
//! Fix kinds matter: `Mechanical` fixes are safe to apply without thought; `ChangesMeaning` fixes
//! compile but may hide the real bug, so an agent must reason before applying them.

use crate::span::{SourceFile, Span};
use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    Mechanical,
    ChangesMeaning,
}

#[derive(Clone, Debug)]
pub struct Edit {
    pub span: Span,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Fix {
    pub kind: FixKind,
    pub description: String,
    pub edits: Vec<Edit>,
}

#[derive(Clone, Debug)]
pub struct Diagnostic {
    pub code: &'static str,
    pub message: String,
    pub span: Span,
    pub notes: Vec<(String, Option<Span>)>,
    pub fixes: Vec<Fix>,
    /// Which file of the program the spans are in: 0 is the root, then each imported module.
    pub file: usize,
}

impl Diagnostic {
    pub fn new(code: &'static str, span: Span, message: impl Into<String>) -> Diagnostic {
        assert!(explain(code).is_some(), "diagnostic code {code} has no explanation");
        Diagnostic { code, message: message.into(), span, notes: Vec::new(), fixes: Vec::new(), file: 0 }
    }
    pub fn note(mut self, text: impl Into<String>, span: Option<Span>) -> Diagnostic {
        self.notes.push((text.into(), span));
        self
    }
    pub fn fix(mut self, kind: FixKind, description: impl Into<String>, edits: Vec<Edit>) -> Diagnostic {
        self.fixes.push(Fix { kind, description: description.into(), edits });
        self
    }
    pub fn fix1(
        self,
        kind: FixKind,
        description: impl Into<String>,
        span: Span,
        text: impl Into<String>,
    ) -> Diagnostic {
        self.fix(kind, description, vec![Edit { span, text: text.into() }])
    }
}

#[derive(Serialize)]
struct JsonPos {
    line: usize,
    col: usize,
    offset: usize,
}

#[derive(Serialize)]
struct JsonRange {
    start: JsonPos,
    end: JsonPos,
}

#[derive(Serialize)]
struct JsonEdit {
    range: JsonRange,
    text: String,
}

#[derive(Serialize)]
struct JsonFix {
    kind: FixKind,
    description: String,
    edits: Vec<JsonEdit>,
}

#[derive(Serialize)]
struct JsonNote {
    message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    range: Option<JsonRange>,
}

#[derive(Serialize)]
pub struct JsonDiagnostic {
    code: &'static str,
    severity: &'static str,
    message: String,
    file: String,
    range: JsonRange,
    source_text: String,
    notes: Vec<JsonNote>,
    fixes: Vec<JsonFix>,
}

fn range(src: &SourceFile, span: Span) -> JsonRange {
    let pos = |o: usize| {
        let (line, col) = src.line_col(o);
        JsonPos { line, col, offset: o }
    };
    JsonRange { start: pos(span.start), end: pos(span.end) }
}

pub fn to_json(src: &SourceFile, d: &Diagnostic) -> JsonDiagnostic {
    JsonDiagnostic {
        code: d.code,
        severity: "error",
        message: d.message.clone(),
        file: src.name.clone(),
        range: range(src, d.span),
        source_text: src.slice(d.span).to_string(),
        notes: d.notes.iter().map(|(m, s)| JsonNote { message: m.clone(), range: s.map(|s| range(src, s)) }).collect(),
        fixes: d
            .fixes
            .iter()
            .map(|f| JsonFix {
                kind: f.kind,
                description: f.description.clone(),
                edits: f.edits.iter().map(|e| JsonEdit { range: range(src, e.span), text: e.text.clone() }).collect(),
            })
            .collect(),
    }
}

/// Human-readable rendering with a source excerpt and caret underline.
pub fn render(src: &SourceFile, d: &Diagnostic) -> String {
    let mut out = String::new();
    let (line, col) = src.line_col(d.span.start);
    out.push_str(&format!("error[{}]: {}\n", d.code, d.message));
    out.push_str(&format!("  --> {}:{}:{}\n", src.name, line, col));
    let text = src.line_text(line);
    let gutter = line.to_string().len();
    let pad = " ".repeat(gutter);
    out.push_str(&format!("{pad} |\n{line} | {text}\n"));
    let (end_line, end_col) = src.line_col(d.span.end);
    let width = if end_line == line {
        (end_col.saturating_sub(col)).max(1)
    } else {
        text.chars().count().saturating_sub(col - 1).max(1)
    };
    out.push_str(&format!("{pad} | {}{}\n", " ".repeat(col - 1), "^".repeat(width)));
    for (note, span) in &d.notes {
        match span {
            Some(s) => out.push_str(&format!("{pad} = note: {note} ({})\n", src.site(*s))),
            None => out.push_str(&format!("{pad} = note: {note}\n")),
        }
    }
    for f in &d.fixes {
        let kind = match f.kind {
            FixKind::Mechanical => "fix",
            FixKind::ChangesMeaning => "fix (changes meaning, check intent first)",
        };
        out.push_str(&format!("{pad} = {kind}: {}\n", f.description));
    }
    out.push_str(&format!("{pad} = see: anvil explain {}\n", d.code));
    out
}

/// Long explanation for each code: `anvil explain CODE`. Every code the compiler emits must be here.
pub fn explain(code: &str) -> Option<&'static str> {
    Some(match code {
        "E0001" => "Unexpected character. Anvil source is ASCII outside string literals and comments.",
        "E0002" => {
            "A string, bytes or character literal that is unterminated or has an unknown escape. Strings end with \" \
                    on the same line; escapes are \\n \\r \\t \\\" \\\\ \\0 and \\xNN (\\x00 to \\x7f in a str, which is \
                    UTF-8; any byte in a bytes literal b\"...\")."
        }
        "E0003" => {
            "Invalid number literal. Integers are decimal digits (underscores allowed) and must fit in i64. \
                    Floats need digits on both sides of the point, as in 1.0 or 2.5e-3; there is no 1. or .5."
        }
        "E0004" => {
            "Bad interpolation in a string. \"x = {x}\" inserts the text of x; the part in braces is one \
                    expression on the same line, with no braces inside. Write {{ and }} for literal braces, or use a \
                    raw string (`{\"a\": 1}` between backticks), which has no interpolation."
        }
        "E0110" => {
            "Not in canonical layout. Anvil has one layout for every program, so a file that \
                    differs from what `anvil fmt` prints is an error. The fix (mechanical) is the formatted \
                    file; `anvil fmt` or `anvil fix` applies it."
        }
        "E0111" => {
            "A comment the formatter cannot place. Comments go on their own line before an item, \
                    statement, field, variant or match arm, or at the end of the line one ends on; a comment \
                    inside an expression or a signature has no place in the canonical layout."
        }
        "E0100" => "Syntax error: the parser expected something else here. The message names what it expected.",
        "E0200" => {
            "Unknown name. Variables, functions, types, units and fields must be declared before use \
                    (functions, structs and units may be declared anywhere in the file)."
        }
        "E0201" => {
            "Duplicate definition. Each function, struct, unit, field, parameter and test name is declared once."
        }
        "E0202" => {
            "Shadowing is not allowed. A name cannot be declared again while it is in scope, even in an \
                    inner block. Blocks side by side, such as match arms or two loops, can each use a name. \
                    Pick a new, more specific name."
        }
        "E0300" => {
            "Type mismatch. Anvil has no implicit conversions: i64 and f64 never mix, and integer literals \
                    are never floats. Convert explicitly with to_f64(x) or to_i64(x), or write 3.0 for a float. \
                    Text is built with interpolation, never by converting: \"{count} items\"."
        }
        "E0301" => {
            "Unit mismatch. f64 values carry units, written f64[m/s]. + - and comparisons need identical \
                    units; * and / combine them. To drop a unit, divide by a literal: x / 1.0[m]."
        }
        "E0302" => {
            "Operator not defined for these types. Arithmetic is defined for i64 and f64 (% only for i64), \
                    comparisons for i64, f64 and str, == and != also for bool, + also joins two str, two bytes or two arrays of one type, && || ! for bool. \
                    Enums are compared with match. There is no operator overloading."
        }
        "E0303" => "Wrong number of arguments.",
        "E0304" => {
            "Argument names. Calls to a function with two or more parameters name every argument, \
                    in parameter order: area(width: 2.0, height: 3.0). Calls with one parameter do not name it. \
                    Named arguments make swapped arguments impossible. A function value's parameters \
                    have no names (its type is fn(i64, i64) -> i64), so a call through one passes its \
                    arguments in order, unnamed."
        }
        "E0305" => "Struct literal fields. A struct literal lists every field exactly once, in declaration order.",
        "E0306" => "Unknown field.",
        "E0307" => {
            "Unknown or malformed type. Types are i64, f64 (optionally with a unit, f64[m]), bool, str, \
                    arrays [T], Option[T], Result[T, E] and declared structs and enums."
        }
        "E0308" => {
            "Recursive type. A struct or enum cannot contain itself by value, directly or through other \
                    types; hold the inner values in an array, [T], which stores them separately."
        }
        "E0310" => {
            "Assignment to an immutable binding. Declare it with var instead of let to make it mutable. \
                    Parameters are always immutable: copy one into a var first."
        }
        "E0311" => {
            "Invalid assignment target. Only variables, their fields and array elements (p.x, xs[i].y) \
                    can be assigned."
        }
        "E0320" => "Missing return. A function with a return type must end every path with return, panic or exit; a `while true` loop with no break of its own ends only by returning, so nothing is needed after it.",
        "E0321" => "Return value mismatch: a return value in a function without a return type, or the reverse.",
        "E0322" => "`result` is only valid inside ensures clauses, where it names the return value.",
        "E0323" => "Unreachable code. Nothing may follow return, break or continue in the same block.",
        "E0330" => {
            "Effect not declared. Functions are pure unless they declare their effects: uses io for \
                    print, uses clock for clock_ns, uses random for random_below, random_f64 and \
                    random_seed, uses hw for raw memory, atomics and I/O ports. Calling a function that \
                    has an effect needs it on the caller too, so a signature always says everything a call \
                    can do; a `sealed fn` is the one way to keep hw inside."
        }
        "E0331" => {
            "Effect declared but never used. Remove it, so callers can see what the function really \
                    does (a function that never reads the clock gives the same answer every time)."
        }
        "E0332" => {
            "Unknown effect. The effects are io, fs, clock, random and hw. Allocation is not an effect: \
                    write noalloc after the signature to promise that a function never allocates."
        }
        "E0333" => {
            "Allocation in a noalloc function. noalloc promises that the function never allocates, \
                    so it can run where allocation is too slow or must not fail. Interpolation, joining \
                    strings, array and map literals, slices, split, trim, keys, values, push, pop, set, remove, \
                    args, read_line, read_file and assigning to an array element may allocate; \
                    arithmetic, comparisons, fields, indexing, len, the str searches, parse_i64, \
                    parse_f64, get, has, print, write_file and the other built-ins never do. \
                    Move the allocation out (build the array before, pass it in), or drop the promise. \
                    Assigning to an element copies the array only when it is shared: a noalloc function \
                    may write through a `var` parameter, which its caller hands over unshared, and pass it \
                    on by its last read to other var parameters (`state = step(state: state)`); a read that \
                    keeps the value elsewhere (`let before = xs;`) shares it, and a write after is this error."
        }
        "E0335" => {
            "A sealed function that never touches hardware. `sealed fn` lets a function use raw \
                    memory, atomics and I/O ports (the effect hw) behind a signature that does not carry \
                    it, so its callers stay free of hw; `anvil verify` lists every one for review. One \
                    that uses none has nothing to seal: remove `sealed`."
        }
        "E0336" => {
            "A sealed function that declares uses hw. Sealing keeps the hardware inside the \
                    function, so callers need not declare hw; declaring it would make every caller \
                    declare it after all. Remove `hw` from the clause, or remove `sealed` to pass the \
                    effect on."
        }
        "E0334" => {
            "A noalloc function calls a function that does not promise noalloc. The promise covers \
                    everything the function calls, so its callees must make it too: add noalloc to the \
                    callee (it is then checked in turn), or drop the promise."
        }
        "E0340" => "Unused variable or parameter. Remove it, or prefix it with _ if it is unused on purpose.",
        "E0341" => {
            "var never reassigned. Use let; var is reserved for bindings that change. A var parameter \
                    that is never written is taken as a plain one: its caller need not hand it over."
        }
        "E0342" => {
            "A parameter that cannot be var. A var parameter is handed over unshared, so the function \
                    may change it in place: it holds an array, or a struct of arrays, numbers and such \
                    structs (a number is passed by value already), in a function that is not generic \
                    and not exported (C cannot hand over the only reference)."
        }
        "E0343" => {
            "A function with var parameters used as a value. A call hands each var parameter's \
                    argument over unshared, and a call through a function value cannot know to: call the \
                    function by name, or wrap it in a function literal that does."
        }
        "E0350" => "Invalid main. main takes no parameters and returns nothing or i64 (the exit code, 0..=255).",
        "E0351" => "Not a constant. A constant is an i64, f64, bool or str, made of literals, other constants and operators, and worked out when the program is checked: it cannot overflow, divide by zero or depend on itself. A value that needs a call, or an array or a map, is a function that returns it.",
        "E0352" => "A let with an else unwraps: `let x: T = e else { ... };` takes an Option[T] or a Result[T, E], `else why { ... }` naming a Result's error, and its else block must leave by return, break, continue, exit or panic, as nothing would be bound after it.",
        "E0360" => "sqrt of a unit with an odd exponent, which has no unit result (sqrt(f64[m]) is meaningless).",
        "E0370" => "break or continue outside a loop.",
        "E0380" => "Condition is not bool. Anvil has no truthiness: write x != 0, not x.",
        "E0390" => {
            "Contracts must be pure: requires and ensures cannot print, read the clock or draw random \
                    numbers, directly or through a call, so checking a contract never changes what a \
                    program does."
        }
        "E0391" => {
            "Comparison chain. a < b < c is not allowed; write a < b && b < c. To compare two comparisons, \
                    put each in parentheses: (a < b) == (b < c)."
        }
        "E0392" => {
            "Unused value. An expression statement must be a call; the value of a call that returns \
                    something cannot be dropped silently. Bind it: let _unused: T = f(...);"
        }
        "E0393" => {
            "`^` in an expression. In units `^` is a power (m/s^2), and in many languages it is exclusive or, so `x ^ 2` would be read both ways. Anvil writes exclusive or as a.xor(b), and a square as x * x."
        }
        "E0394" => {
            "A minus written against a number that a method is called on: `-1.unsigned_shr(n)`. The call binds \
                    tighter than `-`, so it means -(1.unsigned_shr(n)), which reads like (-1).unsigned_shr(n); write the \
                    parentheses for the one you mean."
        }
        "E0395" => {
            "A `+` or `-` beside a shift without parentheses: `i + tz >> 3`. The sum binds tighter, so it \
                    means (i + tz) >> 3, though it is often meant as i + (tz >> 3); `1 << n - 1` shifts by n - 1. \
                    Write the parentheses for the one you mean."
        }
        "E0400" => {
            "Match is not exhaustive. A match lists one arm per variant; there is no catch-all arm, so \
                    adding a variant to an enum makes every match that forgets it an error."
        }
        "E0401" => "Duplicate match arm. Each variant appears in one arm.",
        "E0402" => {
            "Match pattern fields. A pattern lists every field of its variant in declaration order: \
                    Rect(width, height) binds both; Rect(width: w, height: _) renames one and ignores the other. \
                    A variant without fields has no parentheses: Empty => { }. In an arm with several variants, \
                    every one binds the same names, each of one type: Key(name: _, end) | Index(n: _, end)."
        }
        "E0403" => "match works on enums (including Option and Result). Use if and else for other values.",
        "E0404" => {
            "Type cannot be inferred. None, Ok(x), Err(e) and [] need an expected type from context: a \
                    let with its type, a parameter, a field or a return. Some(x) takes its type from x."
        }
        "E0405" => {
            "Misused `?`. `e?` takes the success value of an Option or Result, or returns the failure \
                    from the function at once, so the function must return the same kind: Option for Option, \
                    Result with the same error type for Result. It may only be applied to the whole value of \
                    let, var, an assignment or return: let n: i64 = parse(text)?;"
        }
        "E0406" => {
            "Unknown method. Arrays have len(), push(x) and pop(); str has len(), contains, find, \
                    starts_with, ends_with and split; maps have len(), has, get, set, get_or_set, remove, keys and values. \
                    push, pop, set and remove change the value in place, so they need a var. Other types \
                    have no methods: write a function."
        }
        "E0407" => {
            "No text form. print and string interpolation take i64, f64, bool and str. Print structs \
                    field by field, arrays in a loop and enums with match."
        }
        "E0408" => "Map key type. Map keys are i64, str, bytes or tuples of them, which have one order every program agrees on (bytes and str byte by byte, tuples part by part, as `<` orders them), so iteration order is fixed. A tuple key holds at most 32 numbers and texts.",
        "E0410" => {
            "Assigning a captured variable. A function literal gets a copy of every value it reads from the function around it, made when the literal is evaluated, so assigning one would change only the copy. Return the new value from the literal instead, or pass it in and out."
        }
        "E0411" => {
            "Comparing functions. Two functions that compute the same thing are not equal values, so == and != are not defined on functions or on values that hold them. Compare what the functions return."
        }
        "E0412" => {
            "Not a value. A declared function is a value (`apply(f: double, x: 1)`), but a generic function has one copy per type and a built-in none at all. Pass a function literal that calls it: fn(xs: [i64]) -> i64 { return first(xs); }."
        }
        "E0413" => {
            "Calling something that is not a function. Only a local holding a function value can be called by its name; this local holds another type."
        }
        "E0416" => {
            "Parallel work that has effects. parallel_map runs the function on several threads at \
                    once, in no fixed order, so it must be pure: then its results are the same as a \
                    loop's every time. Print, read or write after parallel_map returns."
        }
        "E0415" => {
            "A method on a type this module does not declare. Methods are declared next to their type, in the module that declares the struct or enum, so a value's methods are found by its type wherever it goes. Built-in types and imported types take no new methods: write a function instead."
        }
        "E0414" => {
            "Generated functions. A property test generates values of its inputs' types, and a function is not a generated value. Write a plain test that passes the functions to check."
        }
        "E0417" => {
            "A sample fn that cannot make values. `sample fn` marks a function that makes valid values of a struct or enum of the program, called on generated arguments wherever values of that type are generated. So it returns such a type, it is pure, it is not generic or a method, its parameters hold no functions, and none holds the type it makes."
        }
        "E0418" => {
            "A layout or bits field that cannot be. A `layout` field is 8, 16, 32 or 64 bits wide at a byte offset from 0 to 4294967296; a `bits` field is 1 to 64 bits wide at a bit offset, and fits in the 64 bits of an i64. No two fields of one declaration share a bit: give each its own offset, or take a shared field apart with a `bits` declaration."
        }
        "E0419" => {
            "A layout or bits has no such field. `Desc.len(at)` reads a layout's field `len` and `Desc.set_len(at: a, value: v)` writes it, `Desc.size()` is its size in bytes; `Pte.frame(e)` takes a bits field out of an i64 and `Pte.with_frame(word: e, value: f)` puts one in. Check the spelling against the declaration."
        }
        "E0601" => {
            "Module not found. `import shapes.circle.{area};` reads shapes/circle.anv, a path relative to the directory of the file that imports it."
        }
        "E0602" => "The module has no item of that name. Check the spelling, or that the item is declared there.",
        "E0603" => {
            "Private item. Only items declared pub can be imported: write `pub fn`, `pub struct`, `pub enum` or `pub unit` in the module. A pub struct shows all its fields, a pub enum its variants."
        }
        "E0604" => "Unused import. Every imported name is used in the file; remove the ones that are not (mechanical).",
        "E0605" => {
            "Import cycle. Modules form a tree: if a imports b, b cannot import a, directly or through others. Move what both need into a third module that imports neither."
        }
        "E0606" => {
            "main in an imported module. Only the program's root file defines main; a module that is imported is a library. Run a module's tests with `anvil test module.anv`."
        }
        "E0607" => {
            "Private type in a pub item. A pub function, struct or enum cannot use a type its module keeps private, since importers could not name it. Make the type pub, or the item private."
        }
        "E0700" => {
            "Type parameter not inferable. Calls and literals never write type arguments; they are read from what is passed, so every parameter of a generic function appears in a parameter's type, and every parameter of a generic struct or enum in a field's."
        }
        "E0701" => {
            "Constraint not met. The generic declares what its type parameter must allow (`T: ordered`), and the type used here does not. ordered: i64, f64, str. text: i64, f64, bool, str. key: i64, str."
        }
        "E0702" => "Unknown constraint. The constraints are ordered (<, <=, >, >=), text (print, interpolation) and key (map keys).",
        "E0703" => {
            "Operation needs a constraint. A type parameter allows only ==, !=, copying and passing, unless declared otherwise: `T: ordered` for <, `T: text` to print it, `T: key` for map keys. The fix adds the constraint, which callers must then meet."
        }
        "E0704" => {
            "Endless instantiation. A generic that calls itself with a type built from its own \
                    parameter (f[T] calling f[[T]]) would need an instance for every depth. Recurse with the same types."
        }
        "E0800" => {
            "A type that cannot cross into C. Extern functions take and return i64 (C's int64_t) and \
                    f64 (C's double, with any unit), and cannot be generic. Pass text, arrays and structs \
                    as numbers, or keep that work in Anvil."
        }
        "E0801" => {
            "The C file of an extern cannot be used. extern \"lib/x.c\" fn ... names a .c file, or \
                    a .S or .s file of assembly, relative to the Anvil file's directory, as imports do; \
                    without a file the function comes from the C runtime (libm's cos, say)."
        }
        "E0802" => {
            "An extern function declared to perform io or use files. C writes past Anvil's output, \
                    which tests, goldens and tools capture, so its output would be lost or interleaved \
                    wrongly, and C writes to the disk where tests and goldens keep writes in memory. \
                    Return the values to Anvil and print them, or read and write the files, there. \
                    Externs may declare uses clock and uses random, but Anvil's virtual clock and seed \
                    do not reach into C."
        }
        "E0803" => {
            "An extern name the runtime reserves. The C runtime defines main and every symbol \
                    starting with anvil_; an extern of that name would replace part of it. Rename the \
                    C function."
        }
        "E0804" => {
            "A type that cannot cross from C. An export fn is called by C and assembly with \
                    i64 (C's int64_t) and f64 (C's double, with any unit) arguments and gives one of \
                    them back, or nothing, as an extern does the other way. Pass text, arrays and \
                    structs as numbers, or as an index into what the Anvil side keeps."
        }
        "E0805" => {
            "An export fn where none can be. Exports are written in the program's root file, so it \
                    lists everything the outside world can call, and are plain functions: C calls one \
                    name with its arguments, so neither a generic nor a method can be one. Export a \
                    function in the root that calls the generic, the method or the imported function."
        }
        "E0806" => {
            "An exported function's name that cannot be its C symbol: main, a name starting with \
                    anvil_ (the runtime's), memcpy, memset, memmove and memcmp (a freestanding build \
                    defines them), a C keyword, a name C keeps for itself (__x, _X), or the name of an \
                    extern function, whose C symbol it would be twice. Rename the function."
        }
        "E0807" => {
            "Something a freestanding build does not have (`anvil build --release --freestanding`, \
                    `anvil check --freestanding`): with no operating system beneath it there is no command \
                    line (`args`), no environment variables (`env`), no standard input (`read_line`, \
                    `read_stdin`) and no file system (`read_file`, `read_bytes`, `write_file`, \
                    `write_bytes`, `list_dir`). Only what main and the exports reach counts. Which \
                    replacement is right depends on the program: take the value from the embedder \
                    through an extern function, or leave that part to a hosted build."
        }
        "E0500" => {
            "Unknown lint in an allow. `allow LINT \"reason\"` names one of the lints that \
                    `anvil explain` lists after the error codes."
        }
        "E0501" => {
            "An allow needs a reason. Write why the lint does not apply to this function, so a \
                    reader can judge whether it still holds: allow untested \"prints only; the golden covers it\"."
        }
        "E0502" => "Duplicate allow. Each lint is allowed at most once per function.",
        _ => return None,
    })
}

/// Lints: checks `anvil verify` makes beyond type errors, each switched off for one function by
/// `allow LINT "reason"` before its `fn`. An allow that switches off nothing is a finding too.
pub const LINTS: &[(&str, &str)] = &[
    (
        "untested",
        "A function that no test and no golden-checked main ever runs. Add a test that calls it, or, \
         if a test cannot reach it, write `allow untested \"why\"` before its `fn`. An allow on a \
         function that does run is reported as stale.",
    ),
    (
        "unreached",
        "A branch of a function that does run, which no test and no golden-checked main takes: an \
         `if` block whose condition is never true, an `else` block, a match arm, or a loop body \
         that never runs. Add a test that takes it, or, if no test can, write \
         `allow unreached \"why\"` before the function's `fn`. Functions that never run are left \
         to `untested`, and main to its golden. An allow on a function whose branches all run is \
         reported as stale.",
    ),
    (
        "contract",
        "A function with a contract (requires or ensures) that breaks it. verify calls every pure \
         function of the file that has one on 100 generated arguments; for those its requires \
         accept, it must return and its ensures must hold (a call that overflows i64 counts as \
         one its requires excluded: the language refuses it). A failure is shrunk to small \
         arguments and reported with the panic. A requires that accepts none of them, or a call \
         that runs past a million steps, is a finding too: the contract went unchecked. A \
         `steps` or `allocs` bound is computed from the arguments first, and a call that takes \
         more steps or allocates more bytes is a finding; arguments whose steps bound is more than \
         a check may run are not run. A bounded \
         function is checked on arguments up to 40 long and measured as `anvil cost` does; steps \
         or bytes that grow faster than the bound (quadratic against linear) are a finding too. Fix the \
         function or its contract (a requires is how a function says which inputs it takes), \
         or write `allow contract \"why\"` before its `fn`; an allow on a function that keeps \
         its contract is reported as stale.",
    ),
    (
        "undocumented",
        "A pub item (function, method, struct, enum, interface, unit or constant) with no doc \
         comment: the `//` lines right above it (above its `allow` lines), with no blank line \
         between; one doc above a run of constants, one per line, covers each. outline, \
         std, completion, hover and the docs site show the doc with the signature, so whoever \
         uses the item reads it instead of the source. A doc line `// example: EXPR` is also a \
         test of the file: EXPR must be true. Write the doc; for a function that truly needs none, \
         `allow undocumented \"why\"` before its `fn` (stale once it has one).",
    ),
    (
        "mutants",
        "Applied by `anvil mutate`, not verify: a mutant of a function (one operator, literal or call \
         changed) that no test or golden notices. Add a test that tells them apart, or, when the \
         change makes no difference a program could see (`a < b` for `a <= b` where both give the \
         same answer), write `allow mutants \"why\"` before the function's `fn`. An allow on a \
         function none of whose mutants survive is reported as stale.",
    ),
    (
        "recursion",
        "A function of a kernel module (`[kernel] files` in anvil.toml) that can call itself, \
         directly or through others: a kernel's stacks are small and fixed, and a recursion's depth \
         is its input's. The finding names the chain of calls. Write it as a loop with a stack of \
         its own, or `allow recursion \"why\"` before its `fn` where the depth is bounded.",
    ),
    (
        "float",
        "A function of a kernel module that uses f64: its result, a parameter, a local or any value \
         it works out. A kernel is built with no floating point (-mgeneral-regs-only), so its entries \
         never save the FPU's state. Use i64, fixed-point where fractions are needed, or write \
         `allow float \"why\"` before its `fn`.",
    ),
    (
        "allocating",
        "A pub or exported function of a kernel module that does not promise noalloc: the kernel's \
         entry points run where allocation is too slow or must not fail. Add `noalloc` after the \
         signature (the checker then holds the function and everything it calls to it), or write \
         `allow allocating \"why\"` before its `fn`.",
    ),
    (
        "unbounded",
        "A pub or exported function of a kernel module with no `steps` bound: a kernel's entry points \
         must finish in bounded work, and the bound says how much, for its arguments. Add \
         `steps EXPR` after the signature (`verify` holds it to the bound on generated arguments and \
         on every call its tests make), or write `allow unbounded \"why\"` before its `fn`.",
    ),
    (
        "hardware",
        "A function that calls a raw hardware intrinsic (a load, store, atomic, fence, pause or port) \
         in a project file `[kernel] hardware` in anvil.toml does not list: raw access stays in the \
         few modules made for it. A layout's accessors and `raw_region` are not raw access. Move the \
         function to a hardware module, read the memory through a layout, or write \
         `allow hardware \"why\"` before its `fn`.",
    ),
];

pub fn lint(name: &str) -> Option<&'static str> {
    LINTS.iter().find(|(n, _)| *n == name).map(|(_, text)| *text)
}

pub const ALL_CODES: &[&str] = &[
    "E0001", "E0002", "E0003", "E0004", "E0100", "E0110", "E0111", "E0200", "E0201", "E0202", "E0300", "E0301",
    "E0302", "E0303", "E0304", "E0305", "E0306", "E0307", "E0308", "E0310", "E0311", "E0320", "E0321", "E0322",
    "E0323", "E0330", "E0331", "E0332", "E0333", "E0334", "E0335", "E0336", "E0340", "E0341", "E0342", "E0343",
    "E0350", "E0351", "E0352", "E0360", "E0370", "E0380", "E0390", "E0391", "E0392", "E0393", "E0394", "E0395",
    "E0400", "E0401", "E0402", "E0403", "E0404", "E0405", "E0406", "E0407", "E0408", "E0410", "E0411", "E0412",
    "E0413", "E0414", "E0415", "E0416", "E0417", "E0418", "E0419", "E0500", "E0501", "E0502", "E0601", "E0602",
    "E0603", "E0604", "E0605", "E0606", "E0607", "E0700", "E0701", "E0702", "E0703", "E0704", "E0800", "E0801",
    "E0802", "E0803", "E0804", "E0805", "E0806", "E0807",
];
