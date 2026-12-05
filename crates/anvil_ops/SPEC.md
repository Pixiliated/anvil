# Anvil language specification

Anvil is a small, compiled, general-purpose language designed to be written mostly by AI agents
and read by humans. Its rules aim at three things: one obvious way to write each thing, code
that can be understood one file at a time, and mistakes caught before the program runs. When a
rule costs typing but prevents a bug class, Anvil chooses the typing.

This document is the whole language. It is short on purpose: an agent should be able to keep
all of it in context.

## Files and items

A program is one `.anv` file, its root, and the modules it imports (see Modules). Imports
come first; the other top-level items follow in any order:

```
import shapes.{area, Shape};  // names from shapes.anv next to this file
unit m;                       // base unit
unit N = kg*m/s^2;            // unit alias
const MOST: i64 = 512;        // a constant (see Bindings)
struct Body { mass: f64[kg], pos: f64[m], }
enum Shape { Circle(radius: f64[m]), Empty, }
fn name(param: Type, ...) -> Ret uses io noalloc requires cond ensures cond { body }
fn first[T](xs: [T]) -> Option[T] { body }   // generic (see Generics)
fn Body.speed(self) -> f64[m/s] { body }     // a method (see Methods and interfaces)
interface Moving { fn speed(self) -> f64[m/s]; }
extern "lib/fast.c" fn mix(a: i64, b: i64) -> i64;   // written in C (see C functions)
sample fn dealt(picks: [i64]) -> Hand { body }  // makes valid values for generated inputs (see Tests)
sealed fn status(regs: i64) -> i64 { body }   // uses hw, its callers need not (see Hardware)
layout Desc { addr: 64 at 0, len: 32 at 8, }  // fields of raw memory (see Layouts)
bits Pte { present: 1 at 0, frame: 40 at 12, }  // fields of an i64 (see Layouts)
test "description" { body }
allow untested "reason"       // before a fn: switches one lint off for it (see Projects)
```

Comments start with `//` and run to the end of the line (see Doc comments below). Identifiers are ASCII letters, digits
and `_`, not starting with a digit. Keywords: `allow const fn import let pub var if else while for in
match return break continue struct enum unit test requires ensures uses noalloc extern export
interface self true false result`. `sample` starts a sample fn only before `fn` at the top level, and is a
name everywhere else, as `steps` and `allocs` are, and so are `sealed` (before `fn`), `layout` and `bits`
(before a name and `{`) and `at` in a layout; `result` may also name a struct's field or a
method (`acc.result()`), since only a value can be read as it. The names
`Some`, `None`, `Ok` and `Err` are reserved for the built-in enums.

## Modules

Every file is a module, and a file uses another's items only by importing them by name:

```
// main.anv
import lib.geometry.{Shape, area};

fn main() uses io {
    print("{area(Shape.Square(2.0))}");
}

// lib/geometry.anv
pub enum Shape {
    Square(side: f64),
}

pub fn area(s: Shape) -> f64 {
    var out: f64 = 0.0;
    match s {
        Square(side) => { out = side * side; }
    }
    return out;
}
```

- `import a.b.{x, y};` reads `a/b.anv` **relative to the importing file's directory**, so every
  file can also be checked, tested or run on its own. Names are listed; there are no wildcard
  imports. A module is read once however many files import it.
- Only items marked `pub` (`pub fn`, `pub struct`, `pub enum`, `pub unit`) can be imported. A
  pub struct shows all its fields, a pub enum all its variants. A pub item cannot use a type its
  module keeps private (E0607).
- Every imported name must be used (E0604, with a mechanical fix that removes it), and it cannot
  also be declared in the importing file. Imports form a tree: cycles are an error (E0605).
- Only the root file may define `main` (E0606). A module's tests run when it is the root:
  `anvil test lib/geometry.anv`.
- Private items of different modules may share a name. Errors and panics inside a module name
  its file. Functions from a module show as `lib.geometry.area` in traces and profiles.
- A base unit is the same unit in every module that declares or imports its name.

### The standard library

`import std.list.{map, sort_by};` imports from the standard library: modules written in Anvil
and built into the compiler, the same from every file (so `std` is not a name for a module of
your own). `anvil std` lists them with their pub items; `anvil std list` prints one's source.

| Module | Has |
|---|---|
| `std.expect` | `expect(o: option, why: text)` and `expect_ok(r: result, why: text)`: the value, or a panic with `why` |
| `std.heap` | `Heap[T: ordered]`, least first, with `add`, `least`, `remove_least`, `len`, `sorted`; `heap_of` (see Tuples) |
| `std.list` | `map`, `keep`, `fold`, `any`, `all`, `count`, `first_where`, `index_of`, `contains`, `sort_by` (stable), `sort_by_key`, `sort_order`, `min_by_key`, `max_by_key`, `sum`, `range`, `filled`, `concat`, `flatten`, `unique`, `chunks` |
| `std.set` | `Set[T: key]` with `has`, `add`, `remove`, `len`, `items`, `union`, `intersection`, `difference`; `set_of` |
| `std.text` | `pad_left`, `pad_right`, `repeat`, `lines`, `words` |
| `std.math` | `min`, `max`, `clamp`, `pow`, `gcd`, `sign`, `floor`, `ceil`, `round` (halves to even) |

The functions they take are pure (`fn(T) -> U`). Their functions show as `std.list.map` in
traces, and they have tests of their own like any module. The interpreter makes `filled` and
`range` in one go, counting the steps their loops take (3 and 2 an element), so a test that
makes a table of 100,000 zeros is quick to run without its usage changing (round fifteen's
machine's tests, 212 million steps, ran in 2.9 s instead of 102 s).

## Layout

Every program has one layout, the one `anvil fmt` prints, and a file in any other layout is an
error (E0110) whose mechanical fix is the formatted file. It is reported last, once the rest checks;
`test` and `run` then go on, and give it after what they print, while `check`, `build` and `verify`
refuse the file. Four-space indents; one statement
per line; `{` ends the line that opens a block, and an empty block is `{}`; struct fields and
enum variants one per line, each ending in `,`; one blank line between items (consecutive
`unit` lines may stay together) and at most one between statements. A function with contracts
puts each `requires` and `ensures` on its own indented line and `{` on the next. A match arm
whose body is one simple statement stays on one line (`Empty => { return 0; }`) if it fits in
100 columns. A statement longer than 100 columns whose value is an array, a call or a struct
literal with two or more elements puts one element per line, each ending in `,`, and so does one
whose value ends in such a list after an operator (`out = out + f(a: 1, b: 2);`), and an `if` or
`while` whose head would pass 100 columns and whose condition ends in one (`if ok && same(...) {`,
closing with `) {`); a list inside a call's argument stays on its line, but a call whose one
argument is such a list opens it on the call's line: `return Ok(Point {`, then a field per line,
then `});`. So does the value of a
`let ... else` whose first line would pass 100 columns, closing with `) else {`, and
a signature of two or more parameters, closing with `) -> T {`. Literals keep
their spelling (`1_000`, `2.5e-3`); units lose their spaces (`f64[m/s]`). The names an `import`
lists are in byte order, capitals first (`import shapes.{Shape, area};`). E0110 shows how its
first differing line is laid out.

Comments stay where they are: on their own line before an item, statement, field, variant or
arm, or at the end of the line one ends on (after one space). A comment anywhere else, inside
an expression or a signature, has no place in the layout and is an error (E0111).

## Types

| Type | Values |
|---|---|
| `i64` | 64-bit signed integers; overflow is a panic, never wraps |
| `f64` | IEEE 754 doubles, optionally with a unit: `f64[m/s]` |
| `bool` | `true`, `false` |
| `str` | immutable UTF-8 text: `"text"`, `"x = {x}"` |
| `bytes` | immutable bytes, each 0..=255 (see Bytes) |
| `[T]` | growable array of `T`: `[1, 2, 3]`, `[]` |
| `Map[K, V]` | keys of type `i64`, `str` or `bytes`, each with one value: `["a": 1]`, `[:]` |
| structs | declared with `struct` |
| tuples | `(A, B)`: two or more values of any types, read by place: `(1, "a")` (see Tuples) |
| enums | declared with `enum` |
| `Option[T]` | `Some(x)` or `None` |
| `Result[T, E]` | `Ok(x)` or `Err(e)` |
| `fn(T, U) -> R` | a function value (see Function values) |

There are **no implicit conversions**. `i64` and `f64` never mix; `3` is an `i64` and `3.0`
an `f64`. Convert with `to_f64(i)` and `to_i64(x)` (truncates toward zero; panics on NaN,
infinity or out-of-range).

Float literals need digits on both sides of the point (`1.0`, `2.5e-3`). Integer literals may
use `_` separators (`1_000_000`). `0xff` and `0b1010` write an integer's bits in hex or binary,
all 64 of them at most, so `0xffff_ffff_ffff_ffff` is -1 and `0x8000_0000_0000_0000` the
minimum. An integer literal takes methods: `6.xor(3)`.

**Everything is a value.** Assigning, passing or returning any value (including arrays and
structs holding arrays) gives the receiver its own copy; changing one copy never changes
another. Copies are cheap: storage is shared until one side is written.

A struct or enum cannot contain itself by value; put the inner values in an array
(`children: [Tree]`).

## Units

A float can carry a unit, checked at compile time and free at runtime.

```
unit m; unit s;
let d: f64[m] = 100.0[m];
let t: f64[s] = 9.58[s];
let v: f64[m/s] = d / t;      // * and / combine units
let a: f64[m/s^2] = v / t;
```

- `+`, `-` and comparisons need identical units. `*` and `/` combine them.
- A literal takes a unit in brackets: `9.81[m/s^2]`. A bare `1.0` is dimensionless.
- Unit syntax: names joined by `*` and `/`, exponents with `^` (`s^-1`, `m^2`), `1/s` for a
  pure inverse. Aliases expand to base units, so `N` and `kg*m/s^2` are the same type.
- To drop a unit, divide by a literal: `d / 1.0[m]` is a plain `f64` counting metres.
- `sqrt` halves exponents; `sqrt` of `f64[m]` is an error.

## Bindings

```
let name: Type = value;   // immutable
var name: Type = value;   // mutable; must be reassigned or changed somewhere
let (a, b): (A, B) = value;   // each name takes its part of a tuple (see Tuples)
```

Every binding states its type. No shadowing: a name cannot be declared while it is in scope, even
in an inner block. Blocks side by side, such as match arms or two loops, can each use a name.
Parameters, loop variables and match bindings are immutable. A
variable or parameter that is never read is an error unless its name starts with `_`.

Assignment (only `var` bindings): `name = value;`, `name.field = value;`,
`name[i] = value;`, and any chain of these: `shapes[2].points[0].x = 1.0;`.

### Constants

`const NAME: Type = value;` at the top level names a value of type `i64`, `f64`, `bool` or `str`.
The value is made of literals, other constants (in any order) and operators, and is worked out when
the program is checked, so it cannot overflow, divide by zero or depend on itself (E0351). Each use
of the name is that value, in any function, contract or test. `pub const` is imported like any other
item. A constant that nothing reads is an error (E0340), and no local may take its name (E0202).
A value that needs a call, or an array or a map, is a function that returns it. `anvil mutate`
mutates constants as it does the literals in functions, against every run; `allow mutants "why"`
before a constant is the only allow it takes, and before the first of a run of constants (lines
with no blank line between them, as one doc comment covers them) it covers the run: each mutant it
lets survive in a constant after the first says which allow covers it (a blank line ends a run).

### Moves

Values are values: passing, storing or returning one never lets a change show through
another name. Underneath, arrays, maps, text and closures are shared until written, and a
write to a shared one copies it first. The **last read** of a variable does not share: the
value **moves** to where it goes, so the receiver may hold the only reference and change it
in place. A read moves when its statement (`let`, an assignment, an expression statement,
`return`, the condition of an `if`, what a `match` or `for` is over) names the variable once and
nothing reads the variable again before it is next written, on any path through loops and
branches; what an `ensures` clause reads never moves. An argument of a call that is moved or taken
by fields is evaluated after the call's other arguments, so they may read it:
`xs = add(xs: xs, x: xs.len())` hands `xs` over.
An element of an array nothing else holds is handed to the variable of a `for` over it, so
`for x in xs` with `xs` read for the last time gives each `x` as the only reference.
So a functional update is as cheap as changing the value directly:

```
fn add(xs: [i64], x: i64) -> [i64] {
    var ys: [i64] = xs;   // moves: the caller's array, if it was handed over
    ys.push(x);           // in place
    return ys;
}

for i in 0..n {
    xs = add(xs: xs, x: i);   // linear: xs is handed over and given back
}
```

A variable also **lets go** of its value as soon as nothing can read it again: after the statement
that read it last, at the start of a branch that does not read it, after a loop that did. So what
it holds is not kept until the function ends, and a value a dead variable held is no longer shared
with it (a copy never read costs nothing). This is not a step, and only `ensures` clauses keep a
value longer. What a `match` or `?` was over goes too once the payload is out, and what a `for`
was over after its loop.

The last read of a **place** (a field or an element) moves the same way when nothing else in
the statement reads that place, a place around it or one inside it, and either the statement
writes the place again or the variable holding it is not read again and the place is reached
by fields alone. A place reached by fields alone also moves out of a variable that is read again,
when the statement is in no loop and nothing that comes after it names the variable whole or a
place that may hold this one (what comes before cannot run again after it, so an early
`if done { return w; }` does not stop it): `let cur: [i64] = w.cur;` moves although `w.cols` is
read later:

```
bag.items = add(xs: bag.items, x: 1);                  // the field is handed over and back
rows[i] = add(xs: rows[i], x: 1);                      // the element too (the same `i`)
b = Bag { items: add(xs: b.items, x: 1), n: b.n + 1 }; // each field of the old `b`
```

Indices are the same element only when they are the same variable or literal, or the same
variable plus or minus the same literal (`rows[d - 1]`): `rows[i]` read while `rows[j]` is
written is shared, as is `bag.items` read twice in the statement.

Keep a copy of `xs` (or read it after the call) and each call copies it, as value semantics
require. Moves change no result, only what is copied: `profile` shows the bytes copied per
function, and the byte model counts what both backends do.

### Owned parameters

```
struct Counters { hits: [i64], total: i64, }

fn bump(var c: Counters, i: i64) -> Counters noalloc {
    c.hits[i] = c.hits[i] + 1;   // in place: no copy, so noalloc allows it
    c.total = c.total + 1;
    return c;
}

c = bump(c: c, i: 3);            // c handed over, and given back
```

- **A `var` parameter** is handed over: the call gives the function a value nothing else holds,
  copying each array in it first if it is shared (as a write would), so the function may change
  it in place, and the caller pays for any copy. Its type is an array, or a struct of arrays,
  numbers and such structs (E0342); the function is not generic or exported (E0342), and cannot
  be a value (E0343). In the body the parameter is a `var`; its contracts read it as it came. One
  that is never written is E0341, fixed by taking it plainly.
- **noalloc** code may write an element of a value it **owns** (`c.hits[i] = v`, one index in the
  place), and hand an owned value to another function's var parameter, where neither copies.
  It owns its var parameters when it starts; a local takes over an owned value from the last read
  of an owned one (see Moves), from a field of one read for the last time, from a call of a
  function that gives back what it owns (each `return` an owned value), or a struct of owned
  values. A read that keeps the value elsewhere (`let before = c.hits;`, storing it, returning it
  while still read) shares it, and a write after it is E0333; reading an element, a length, or
  passing it to a function whose result holds no array keeps nothing. Paths through branches and
  loops must all own it. So hot state can be Anvil arrays: `state = step(state: state)` in a loop
  copies nothing.

## Functions

```
fn area(width: f64[m], height: f64[m]) -> f64[m^2] {
    return width * height;
}
```

- Every path of a function with a return type ends in `return`.
- **Named arguments:** a call to a function with two or more parameters names every argument,
  in parameter order: `area(width: 2.0[m], height: 3.0[m])`. A one-parameter call does not
  name its argument.
- A call that returns a value cannot be used as a statement; bind the value.
- Functions may be declared in any order and may recurse.
- Arguments are evaluated left to right.

### Function values

```
fn apply(f: fn(i64) -> i64, x: i64) -> i64 {
    return f(x);
}

fn adder(k: i64) -> (fn(i64) -> i64) {
    return fn(x: i64) -> i64 {
        return x + k;
    };
}

let a: i64 = apply(f: double, x: 21);          // a declared function as a value
let b: i64 = apply(f: adder(1), x: 41);        // a closure made by a function literal
```

- **A function type** is `fn(T, U) -> R uses io noalloc`: the parameter types, the result (none
  for a function that returns nothing), its effects and its promise. A function type written
  after `->` is in parentheses, so `uses` after it belongs to the outer function:
  `fn make() -> (fn(i64) -> i64) uses io`.
- **A declared function's name is a value** of its function type, from this file or imported.
  A generic function or a built-in is not (E0412): pass a literal that calls it.
- **A function literal** is `fn(x: i64) -> i64 { ... }`: parameters with names and types, a
  result, effects and `noalloc` like a declaration, and a body; no contracts. It can be written
  wherever a value can.
- **Captures are copies.** A literal's body may read the locals of the functions around it; each
  one it reads is copied into the closure when the literal is evaluated, so assigning the
  variable afterwards does not change the closure, and the body cannot assign it (E0410). Its
  own names must differ from the ones around it.
- **Calling a function value:** a local holding one is called by its name, with the arguments in
  order and unnamed, since a function type's parameters have no names (`f(x)`, E0304). To call
  one held in a field or an array element, bind it to a local first.
- **Effects and noalloc go with the type.** Calling a value of type `fn(str) uses io` needs
  `uses io`; a noalloc function may only call function values whose type is noalloc. A function
  that does less than a type allows fits it: a pure function can be passed for
  `fn(i64) uses io`, and a noalloc one for a type without the promise; one that does more cannot
  (E0300).
- Function values cannot be compared (E0411), printed or used as map keys, and a property test
  cannot generate them (E0414). Values holding them (a struct with a function field) cannot be
  compared either.
- A literal that captures values allocates its closure (E0333 in a noalloc function); one that
  captures nothing, and a declared function, do not. Traces show a function value by name:
  `fn double`, or `fn main/fn#2` for the second literal in `main` (named by place, not line, so
  an edit elsewhere keeps the name).

### Effects

Functions are pure unless they declare their effects, so a signature says everything a call can
do. There are five:

| Effect | Performed by |
|---|---|
| `io` | `print`, `print_raw`, `eprint`, `eprint_raw`, `exit`, `args`, `env`, `read_line`, `read_stdin` |
| `fs` | `read_file`, `write_file`, `read_bytes`, `write_bytes`, `list_dir` |
| `clock` | `clock_ns` |
| `random` | `random_below`, `random_f64`, `random_seed` |
| `hw` | the hardware intrinsics: raw memory, atomics and I/O ports (see Hardware) |

`fn main() uses io, random { ... }`: calling a function that has an effect needs the effect on
the caller too. Declaring an effect a function never uses is an error, so a function without
effects gives the same result for the same arguments. `uses` lists them in the order above. A
`sealed fn` is the one way to keep an effect inside: hw (see Hardware).

- **The clock** is monotonic: `clock_ns()` is nanoseconds since the program started, never the
  date. `anvil run` and built executables read the real clock. Tests, goldens, `trace`,
  `profile` and fuzzing read a **virtual clock** whose n-th read (from 0) gives n milliseconds,
  so they stay deterministic; an executable reads it when `ANVIL_CLOCK=virtual` is set (any other
  value is an error).
- **Random numbers** come from one sequence per run (SplitMix64), starting from seed 0 every run
  and every test, so a program that never calls `random_seed` draws the same numbers each time.
  `random_seed(n)` restarts the sequence; seed it from the clock for numbers that differ between
  runs. `random_below(n)` is uniform in `0..n` and panics unless `n > 0`; `random_f64()` is uniform
  in [0, 1), a multiple of 2^-53. The sequence is part of the language: both backends, and every
  version, draw the same numbers from the same seed.

**`noalloc`** after the effects promises that a function never allocates, so it can run where
allocation is too slow or must not fail. The checker holds it to that (E0333): interpolation,
joining strings or bytes, array and map literals, slices, `split`, `trim`, `keys`, `values`,
`push`, `pop`, `set`, `remove`, `args`, `read_line`, `read_file`, `read_bytes`, `bytes_of`,
`to_bytes`, `to_str`, `hex`, `to_array`, `replace`, `to_upper`, `to_lower`, `chars`, `join`,
`fixed`, `sorted`, `reversed`, `parallel_map`, `env`, `list_dir`, `raw_region` and assigning to an
array element may allocate (an element of an owned value does not: see Owned parameters);
arithmetic, bit operations, comparisons, struct fields, indexing, `len`, the str searches,
`parse_i64`, `parse_f64`, `get`, `has`, `print`, `write_file`, `write_bytes` and the other
built-ins (`eprint` and `exit` among them) never do. A
noalloc function may only call functions that are noalloc too (E0334). Allocation is not an
effect: most functions allocate, so it is the promise not to that a signature carries.

### Contracts

```
fn safe_div(n: i64, d: i64) -> i64
    requires d != 0
    ensures result * d + n % d == n
{
    return n / d;
}
```

`requires` clauses run on entry, `ensures` clauses before returning (including returns made by
`?`), with `result` naming the return value. A false clause is a panic naming the clause.
Contracts must be pure. All `requires` come before all `ensures`.

A last clause `steps EXPR` bounds the **work** of a call: an `i64` of the parameters (no
`result`), pure, such as `steps 2 * xs.len() + 3`. A step is what `profile` and `trace` count:
one statement or one loop iteration, callees included, so the bound is exact and the same on
every machine. It is a promise checked by `verify`, not at run time: native code does not count
steps, and both backends must agree. `verify` holds it on generated arguments and on every call
the file's tests make (see the `contract` lint). `steps` is a name everywhere else (`var steps: i64` is
fine); only after a signature, as the last clause, does it start one. The expression may call
pure functions (a bound that grows by a factor per level of a search is a helper that stops at
`i64::MAX`); a bound whose own arithmetic overflows counts that call as one that overflowed.

```
pub fn sum(xs: [i64]) -> i64
    steps 2 * xs.len() + 3
{
```

A clause `allocs EXPR` bounds the **memory** a call allocates, in bytes, the same way (after
`requires` and `ensures`, with `steps` in either order; `allocs` is a name everywhere else).
Bytes are counted by a fixed model, exact and the same on every machine, which tracks what the
native runtime copies:

| What | Bytes |
|---|---|
| a new str or bytes (concatenation, interpolation, a slice, `replace`, `join`, ...) | its length |
| a new array (a literal, a slice, `sorted`, `keys`, ...) | 8 per element |
| a new map | 16 per entry |
| `push`; `set` of a new key | 8; 16 |
| writing into an array or map shared with another value (value semantics copy it first; a variable, field or element read for the last time is not shared, see Moves) | 8 or 16 per element copied |
| a function literal that captures values | 8 per value |
| `split`, `chars`, `args`, `list_dir` | the array and each new str in it |
| appending to text that alone holds its room (`s = s + x`, or text handed over, see Building text) | x's length, and all of the text when its room doubles |
| appending to text without room of its own (shared, static, or never appended to) | all of the text and x: it is copied into new room first |

Literal text is static and costs nothing; Options, Results and structs are held inline, so only
what they hold counts. `s = "-" + s` in a loop copies all of `s` each round, so its bytes grow
with the square of the length: `cost` shows it, and `allocs` makes the fix stick.

A contract is also checked without any test: `verify` calls each pure function that has one on
generated arguments (the `contract` lint, under Projects).

**`anvil cost FILE`** measures bounds instead of guessing them, for steps and for bytes alike. Each pure function of the file
is called on 200 generated argument lists of growing size (arrays, maps and text up to 40
long, integers up to 400 and the edges of i64), and every call's steps are counted. The counts
are fitted as constant, or logarithmic, linear or quadratic in one size (`xs.len()`, an integer
parameter `n`, `abs(n)` when it may be negative, or the same of a field of a struct parameter:
`h.keys.len()`), logarithmic being `n.bit_len()` and quadratic including `n * (n + 1) / 2`, the sum
of copying everything so far once a round: the simplest form that fits about as tightly as the
best. Calls that `requires` excludes are tried again with arrays of one length and small numbers,
until half the calls have been measured.
`--only` takes a function's name, which for a generic means each of its instances, or one instance
(`--only 'push[i64, str]'`). Bounds are reported, not held to, while measuring, so a bound that does
not hold is shown with how far it is exceeded. It prints the growth, the most steps at each size, and the tightest
`steps` clause that holds for every call measured, ready to paste; a loose fit says the steps
depend on more than one size or grow faster than quadratic. A fit is chosen by the most at each
size, so it also says how much of the calls' spread its size explains (`explains_percent`: how
much tighter than the most it is over every call); below half, the size is likely not what the
steps grow with, and the most measured is named as the bound that holds. For a function with a bound, it
says how much of the bound the costliest call used, and whether the steps outgrow it. Its `requires` say which inputs the
function takes, so a requires is the fix when the function is right but its inputs are not
all good ones.

### Doc comments

The `//` lines right above an item, field or variant (above its `allow` lines, and the lines a
long reason goes on in), with no blank line between, are its **documentation**. `outline`, `std`, `type-at`, completion, hover and the
docs site show it with the signature, so whoever uses an item reads its doc, not its source.

```
// The greatest common divisor, never negative; gcd(0, 0) is 0.
// example: gcd(a: 84, b: -36) == 12
pub fn gcd(a: i64, b: i64) -> i64 {
```

A doc line `// example: EXPR` above a function is also a **test** of the file, named
`example 1 of gcd` (its place among the function's examples, so edits elsewhere keep the name): `EXPR` must be a pure bool expression that is true. It is checked like
any code (an error in it is reported at its place in the comment), runs with the file's tests
in both backends, and counts for coverage and mutation testing, so the examples a reader is
shown cannot go stale.

### C functions

```
extern fn atan2(y: f64, x: f64) -> f64 noalloc;          // from the C runtime (libm)
extern "c/geo.c" fn gcd(a: i64, b: i64) -> i64 noalloc;  // from a C file next to this one
```

- An `extern` declares a function written in C: a signature ending in `;`. With a file in quotes
  (relative to the Anvil file's directory, like imports) the C function is in that `.c` file;
  without one it comes from the C runtime.
- Only `i64` (C's `int64_t`) and `f64` (C's `double`, with any unit) cross, as parameters and as
  the result; an extern may return nothing (E0800). Externs cannot be generic or have contracts:
  wrap one in an Anvil function that checks its arguments.
- Anvil cannot see inside C, so an extern's effects and `noalloc` are what its declaration says,
  and the declaration is trusted. It may declare `uses clock` and `uses random`, but the virtual
  clock and the seed do not reach into C. It may not declare `uses io` or `uses fs` (E0802): C's
  output would bypass Anvil's, which tests, goldens and tools capture, and its writes would reach
  the disk where checked runs keep theirs in memory.
- They are called like any function (named arguments when there are two or more) and appear in
  traces and profiles. The C file is compiled with the platform's C compiler (MSVC's `cl.exe`, or
  `cc`) for `build`, and into a library the interpreter loads for `run`, `test` and goldens, with
  the same flags, so both backends call the same code; executables stay byte-identical. A C file
  that does not compile is an error with the compiler's message. `main` and names starting with
  `anvil_` are the runtime's (E0803).
- **Assembly.** An extern's file may be assembly, `.S` (run through the C preprocessor) or `.s`:
  `extern "boot/cpu.S" fn halt();`, the function a symbol of it called as C calls it. Only a
  freestanding build links assembly (a kernel's halts, loads descriptor tables, switches stacks,
  and could not run under an operating system): in `run`, tests, goldens and hosted builds a call
  of it panics, `` `halt` is written in assembly, which only a freestanding build runs``, and a
  program that never makes the call runs as if the file were not there. A freestanding build ships
  the files under `c/` and lists them in build.json's `asm_files`.

### Exported functions

```
// Called by the system-call entry stub with the caller's registers.
export fn syscall_entry(number: i64, a: i64, b: i64) -> i64 noalloc {
    return dispatch(number: number, a: a, b: b);
}
```

- An `export fn` is the mirror image of an extern: an Anvil function that C and assembly call by
  its own name, the C symbol `syscall_entry` above. It is how code outside a freestanding build
  (see `anvil build --freestanding`) reaches into it: a kernel's system-call and interrupt entries.
- Only `i64` and `f64` (with any unit) cross, as parameters and as the result, which may be
  nothing (E0804). An export may have effects, contracts, `noalloc` and `steps`, checked as any
  function's are; a panic in one ends the program as a panic in main does.
- Exports are written in the program's root file, which so lists everything the outside world can
  call, and are plain functions: not generic, not methods (E0805). An export's name is its C
  symbol, so it cannot be `main`, start with `anvil_`, be `memcpy`, `memset`, `memmove` or
  `memcmp` (a freestanding build defines them), a C keyword, a name C keeps for itself (`__x`,
  `_X`), or the name of an extern (E0806).
- Everywhere else an export is an ordinary function: the interpreter, tests and hosted builds call
  it like any other, and only a freestanding build gives it its C name (a hosted executable
  exporting `write`, say, would take the C library's place). build.json lists each export with its
  C signature; the embedder calls one after `anvil_init` and `anvil_context_init` on its core,
  before `main` runs or without it.

### Hardware

```
// A device's status register, read by callers that need not declare hw.
sealed fn status(regs: i64) -> i64 {
    return load32(regs + 0x10);
}
```

The **hardware intrinsics** reach raw memory, atomics and I/O ports, for kernels and drivers. Each
needs `uses hw` (E0330); every argument is an `i64`, and as in any call of two or more parameters,
theirs are named:

| Call | Meaning |
|---|---|
| `load8(at)`, `load16`, `load32`, `load64` | the 1, 2, 4 or 8 bytes at address `at`, little-endian, zero-extended |
| `store8(at: a, value: v)`, `store16`, `store32`, `store64` | writes them; `v` must fit in the width taken as unsigned (`store8` 0..=255, `store32` 0..=4294967295, `store64` any `i64`), else a panic |
| `atomic_load(at)` | the 8 bytes at `at`, an acquire |
| `atomic_store(at: a, value: v)` | writes them, a release |
| `cas(at: a, expected: e, new: n)` | writes `n` if the 8 bytes hold `e`; gives the value before either way, so it swapped when that is `e`; sequentially consistent |
| `fetch_add(at: a, delta: d)` | adds `d`, wrapping; gives the value before; sequentially consistent |
| `fence()` | a sequentially consistent fence |
| `pause()` | the spin-wait hint |
| `port_in8(port)`, `port_in16`, `port_in32` | reads an I/O port (0..=65535), zero-extended |
| `port_out8(port: p, value: v)`, `port_out16`, `port_out32` | writes one; `v` must fit in the width |
| `raw_region(bytes)` | zeroed raw memory of its own, 1 to 4294967296 bytes, aligned to 4096, kept until the program ends: its address. It allocates, so not in a `noalloc` function |

- Loads and stores are **volatile**: each happens, at its width and in program order, and none is
  merged, split or left out, so they can drive device registers. They may be unaligned. The atomics
  take an address that is a multiple of 8. Every check (a value's width, a port, an atomic's
  alignment, a region's size) runs before the access, the same on every backend:
  `store16 of 65536, which does not fit in 16 bits (0..=65535), at FILE:LINE:COL`.
- **Where raw memory is.** In the interpreter the only raw memory is what `raw_region` made, at the
  same addresses every run with an unused page after each region; any other address panics
  (`load64 at 0x..., which is not raw memory`). Native code reads and writes whatever is at the
  address. So code under test takes its memory from `raw_region` and its addresses from its
  callers, and the same code runs in a kernel on memory the kernel names. Addresses differ between
  backends: a program whose output should agree does not print them.
- **Ports.** `anvil run`, tests and hosted builds simulate them: each port holds the last value
  written to it (0 before), read back to the width read. A freestanding build calls the
  embedder's hooks `anvil_embed_port_in` and `anvil_embed_port_out` (build.json lists them when the
  program uses a port), which a kernel writes with `in` and `out`.
- **Sealed functions.** A `sealed fn` (or `pub sealed fn`) uses hw without declaring it: its callers
  do not get the effect, so the code above a driver's register layer stays free of hw, as safe code
  calls Rust's `unsafe` blocks. One that touches no hardware is an error (E0335), as is one that
  declares `uses hw` (E0336). `anvil verify` lists every sealed function, and `anvil review` gives
  them a section, to be read: a seal says no argument can make the function touch what it should
  not. What runs a function again or on made-up arguments (the contract lint, `cost`, a release
  build summing calls into a loop) counts a function that reaches a sealed one as touching
  hardware, whatever its signature says.
- Raw memory holds numbers, never Anvil values: an array, map or text cannot be stored there.
  Memory shared with other code is read with loads and checked before it is trusted.

### Layouts

```
// A ring descriptor in raw memory, and the bits of its flags.
layout Desc {
    addr: 64 at 0,
    len: 32 at 8,
    flags: 16 at 12,
    next: 16 at 14,
}

bits Flags {
    ready: 1 at 0,
    queue: 4 at 4,
}

fn ready(ring: i64, i: i64) -> bool uses hw {
    return Flags.ready(Desc.flags(ring + i * Desc.size())) == 1;
}
```

- **A layout** names fields of raw memory: each is 8, 16, 32 or 64 bits wide, at a byte offset from
  the address it is read at (`len: 32 at 8`), little-endian. It declares accessors called on its
  name: `Desc.len(at)` reads the field of the descriptor at `at`, `Desc.set_len(at: a, value: v)`
  writes it, and `Desc.size()` is the bytes up to the end of its furthest field (16 here). Reading
  and writing are the loads and stores of Hardware, so they use hw, are volatile, and a value that
  does not fit panics naming the accessor: `Desc.set_flags of 70000, which does not fit in 16 bits
  (0..=65535), at FILE:LINE:COL`. The field's address is the layout's plus its offset, wrapping.
- **A bits declaration** names fields of one `i64`: each 1 to 64 bits wide, at a bit offset
  (`queue: 4 at 4`), within the 64 bits. Its accessors are arithmetic, pure: `Flags.queue(x)` is
  those bits of `x`, zero-extended, and `Flags.with_queue(word: x, value: q)` is `x` with them
  replaced by `q`, which must fit (else a panic, as above). A page-table entry or a register's
  value is read whole, taken apart with bits, and put back the same way.
- Widths and offsets are literals, and no two fields share a bit (E0418). A layout's field cannot
  be named `size`, nor a field `set_x` (`with_x` for bits) beside a field `x` (E0201); calling a
  field neither has is E0419. Layouts and bits are named like types, can be `pub`, and are
  imported by name.

## Statements

```
if cond { } else if cond { } else { }
while cond { }
for i in start..end { }      // i64, end exclusive, both evaluated once
for i in (start..end).reversed() { }   // end - 1 down to start, both evaluated once
for x in array { }           // each element, in order
for (k, v) in pairs { }      // an array of tuples: each element's parts, in order
match value { Variant(field) => { } ... }
return value;  return;  break;  continue;
call(...);  array.push(x);
```

Conditions must be `bool`. Nothing may follow `return`, `break` or `continue` in a block.

A function that returns a value must end every path with `return`, `panic` or `exit` (E0320). A
`while true { }` with no `break` of its own (one in a loop inside it leaves that loop) ends only
by returning, so nothing is needed after it:

```
fn find(text: bytes, c: i64) -> i64 {
    var i: i64 = 0;
    while true {
        if i == text.len() {
            return -1;
        }
        if text[i] == c {
            return i;
        }
        i = i + 1;
    }
}
```

`for x in array` runs over the array as it was when the loop started; changing the array
inside the loop does not change which elements the loop visits. `(start..end).reversed()` visits
the numbers `start..end` would, last first, with no array made; a release build does not clear
its bounds checks as it does a loop counting up.

Bytes literals have no interpolation: braces in them are bytes. Write the text and convert it,
`"@@ -{a},{b} @@".to_bytes() + line`.

**`let x: T = e else { ... };`** (or `var`) unwraps: `e` is an `Option[T]` or a `Result[T, E]`, `x`
is the value in it, and otherwise the block runs, which must leave by `return`, `break`, `continue`,
`exit` or `panic` (E0352). `else why { ... }` names a Result's error in the block:

```
let at: i64 = text.find(":") else { return None; };
let n: i64 = parse(word) else why { return Err("line {line}: {why}"); };
```

An assignment unwraps the same way, into a variable, a field or an element that already holds
the value's type: `d = parse_digit(text[i]) else why { return Err(why); };`.

## Arrays

```
var xs: [i64] = [3, 1, 4];
xs.push(1);                  // append
let last: i64 = xs.pop();    // remove and return the last element
xs.truncate(2);              // keep the first 2 elements
xs[0] = 10;
let n: i64 = xs.len();
let grid: [[i64]] = [[1, 2], [3, 4]];
let mid: [i64] = xs[1..3];   // a copy of elements 1 and 2
let all: [i64] = xs + mid;   // xs's elements, then mid's
```

- Indexing is bounds-checked: `xs[i]` with `i < 0` or `i >= len` panics with the index, the
  length and the location. `pop` on an empty array panics, and so does `truncate(n)` unless
  `0 <= n <= xs.len()`.
- `push`, `pop` and `truncate` change the array in place, so they need a `var` (or a field or
  element of one). `xs.pop();` on its own drops the last element: `pop` is the one call whose value may go
  unused.
- `[]` needs an expected type from context (a typed `let`, a parameter, a field, a return);
  the right side of `xs + []` takes the left's.
- `a + b` joins two arrays of one type. Like `s = s + t` on text, `xs = xs + more(n)` appends to
  `xs` in place when nothing else holds it (it is read for the last time and handed over), so
  building an array this way is linear.
- **Slices** `xs[from..to]` copy elements `from` up to, not including, `to`. Both bounds are
  required; `from < 0`, `to > len` or `from > to` panics with the range, the length and the
  location. A slice is not a place: it cannot be assigned.
- `xs.reversed()` is a reversed copy. `xs.sorted()`, on `[i64]`, `[f64]`, `[str]` and `[bytes]`,
  is a sorted copy, ascending (str and bytes bytewise) and stable, so equal values keep their order (`0.0` and
  `-0.0` too); a NaN panics. On arrays of tuples and arrays of these (with no `f64` inside, which
  has a NaN no order places) it sorts as `<` orders them, part by part, a prefix first: a table of
  `(-count, word)` sorts by count, then word. To sort by anything else, write the sort with a
  function value.

### Parallel work

`xs.parallel_map(f)` is `[f(xs[0]), f(xs[1]), ...]`: the same array a loop calling `f` on each
element in order would build, with the work spread over the machine's processors.

```
let steps: [i64] = numbers.parallel_map(collatz);
let shouted: [str] = words.parallel_map(fn(w: str) -> str { return w.to_upper(); });
```

- `f` is a function value of type `fn(T) -> U` for `xs: [T]`, and must be **pure** (E0416): with
  no effects there is nothing the order of the work could change, so the result is the same on
  every run and every machine, and the same as the interpreter's (which runs the loop).
- If `f` panics on some elements, the program panics with the panic of the **first** of them,
  as the loop would: elements after it may have run, but nothing they did can be seen.
- Elements and results can be of any type, `f` can capture values, and `f` can itself use
  `parallel_map`. Native workers share what `f` captures and the elements of `xs`, copying
  nothing: while they run, those values cannot change (a worker that changes one changes its own
  copy, as value semantics says), so a large table captured once costs no more memory with 64
  workers than with one. While shared, such a value's reference count would be changed
  atomically, by every worker at once, so the workers leave it alone where they can: `f` borrows
  what it captured and only reads, and a captured value or a field of one (`index.text`) passed to
  a function that only reads that parameter goes with no count. Round eighteen's word search,
  which passed a captured `bytes` to a function per candidate, took 24 to 33 s of processor time
  on 12 workers before, against 4 s with the function's loop written in place; the same pattern
  now takes as long on 12 workers as on one. A captured value handed to a function that keeps it
  (returns it, stores it, changes its copy) still costs every worker that count. `anvil hot` runs
  one worker, so it does not show this.
- Native executables start at most one worker per processor (at most 64); the environment
  variable `ANVIL_THREADS` (1 to 64) sets the number instead. Anything else there is a runtime
  error. The workers are started by the first call and kept, so a call costs handing out the work
  (tens of microseconds), not starting threads: a `parallel_map` per round of a loop is fine when
  each round's work is worth more than that. (A `parallel_map` inside a worker starts threads of
  its own, about a millisecond.)

## Text

A **raw string** is written in backticks: `` `{"a": 1}\n` `` is exactly those characters, with no
escapes, no interpolation, and line breaks kept (a CRLF as `\n`); it cannot hold a backtick. Other
strings stay on one line, and hold no control character as itself but a tab: a carriage return
written there is an error (E0002) whose fix writes it `\r`, as any other is written `\xNN`.

`str` values are immutable. `+` joins two strings; `==`, `!=`, `<`, `<=`, `>`, `>=` compare
them byte by byte; `s.len()` is the length in bytes. Strings are not indexed by position, but
they slice by byte offsets: `s[from..to]`, with the bounds rules of arrays, and a panic if
either bound falls inside a character (`"héllo"[0..2]`).

| Method | Gives |
|---|---|
| `s.contains(t)` | `bool` |
| `s.starts_with(t)`, `s.ends_with(t)` | `bool` |
| `s.find(t)` | `Option[i64]`: the byte offset of the first `t` (`Some(0)` for `""`) |
| `s.find_from(t: x, at: i)` | the same, from byte `i` on, so a scan is one pass; panics when `i` is outside `0..=s.len()` |
| `s.split(sep)` | `[str]`: the pieces between occurrences of `sep`, left to right; `"a,,b"` gives `["a", "", "b"]`, `""` gives `[""]`; an empty `sep` panics |
| `s.trim()` | `str` without the spaces, tabs, `\r` and `\n` at either end |
| `s.parse_i64()` | `Option[i64]`: `Some` for an optional `-` and one or more ASCII digits in range (`"007"` is 7); nothing else, so no `+`, `_` or spaces |
| `s.replace(old: a, new: b)` | `str`: every `a`, left to right, as `b`; an empty `a` panics |
| `s.to_upper()`, `s.to_lower()` | `str` with the ASCII letters changed; other characters stay |
| `s.chars()` | `[str]`: each character as a str of its own |
| `xs.join(sep)` | on `[str]`: the parts with `sep` between them |
| `x.fixed(n)` | on `f64`: the nearest decimal with `n` digits after the point (0..=17, else a panic; ties go to even), without the unit: `3.14159.fixed(2)` is `"3.14"`; `nan`, `inf` and `-inf` as print writes them |
| `s.parse_f64()` | `Option[f64]`: `Some` for an optional `-`, digits, optionally `.` and digits, and optionally `e` or `E`, a sign and digits (`"-2.5e3"`), read as the nearest double, which must be finite; not `.5`, `1.`, `inf` or `nan`. Every float's text reads back as that float |

**Interpolation** is the one way to build text from values: `"{name} is {age} years old"`.
Each `{...}` holds one expression of type `i64`, `f64`, `bool` or `str` and inserts its text
(the same text `print` writes). The expression must close on the same line and contain no
braces; it may contain other strings (`"{greet("Ada")}"`). Write `{{` and `}}` for literal
braces. An integer, `true` or `false` alone in braces, `"a{2}"`, is an error (E0004): it writes
just what it says, so it is braces meant as text, and `anvil fix` doubles them (a float literal
may stay, as `{0.10}` writes `0.1`). Escapes: `\n \r \t \" \\ \0`, and `\xNN` for `\x00` to
`\x7f` (a str is UTF-8; other bytes are written in a bytes literal).

### Building text

`s = s + x`, or a chain `s = s + a + b + ...`, on a str or bytes local, when no part reads `s`
itself, **appends in place**: while `s` holds the only reference to its text, the text grows into
room that doubles (a power of two above its length, at least 16 bytes), so building text this way
takes time and memory linear in its length, in both backends. Text anything else shares (a copy
kept in another variable, an array or a struct, or a literal) is copied first, so no other value
ever changes; a part that reads `s` (`s = s + s`) is evaluated with the old text, as everywhere
else. Prepending (`s = x + s`), or interpolating `s` into itself, copies: build a list of parts
and `join` them instead.

Text **handed over** appends the same way: `a + b` where `a` is a variable, field or element read
for the last time (see Moves), what a call returned, or itself such an append, adds `b` to `a`'s
text. So `return s + "!"` in a function handed `s`, `p.name = p.name + x`, `f(s) + x` and
`s + a + b` on a moved `s` grow the text in place too. Only text made by an append has room; the first append to other
text copies it into room of its own. A slice appended this way (`out = out + line[from..to]`) is
copied onto the end straight from what it slices, with no text of its own made between, and is
checked as a slice is.

## Bytes

`bytes` are immutable bytes of any value, for binary data and hashing; `str` is bytes that are
UTF-8.

| Operation | Gives |
|---|---|
| `b"..."` | a bytes literal: any byte as `\xNN` (`b"\x00\xff"`), escapes `\n \r \t \" \\ \0`, no interpolation (braces are bytes) |
| `bytes_of(xs)` | the `[i64]` as bytes; panics on a value outside 0..=255 |
| `s.to_bytes()` | a `str`'s UTF-8 bytes |
| `b.len()`, `b[i]` | the length; byte `i` as an `i64` 0..=255 (bounds-checked) |
| `b[from..to]`, `a + b` | a slice; the two joined |
| `b + s` | with `s: str`: `s`'s UTF-8 bytes after `b`'s, so interpolation builds bytes: `out + "{n}\n"` |
| `x.to_byte()` | on `i64`: the one byte `x` as bytes; panics unless `0 <= x <= 255` |
| `a == b`, `a < b`, ... | same bytes; ordered byte by byte, a prefix first (see Equality) |
| `b.to_str()` | `Option[str]`: `Some` when the bytes are UTF-8 |
| `b.hex()` | two lowercase hex digits per byte: `"00ff"` |
| `b.to_array()` | each byte as an `i64` |
| `b.word_at(i)` | the eight bytes from `i` as a little-endian `i64`; panics unless all eight are there |
| `ws.word_bytes(n)` | on `[i64]`: the first `n` bytes of the words, each little-endian (`word_at` read back); panics unless `0 <= n <= 8 * ws.len()` |
| `read_bytes(path)` | `Result[bytes, FileError]`: the whole file, any bytes; needs `uses fs` |
| `write_bytes(path: p, data: d)` | like `write_file`; needs `uses fs` |

Bytes cannot be changed in place (E0310), but they are built in place as text is (see Building
text): `out = out + c.to_byte() + "{n}\n"` writes the byte and the digits straight onto the end of
`out` while nothing else holds it. `print_raw(b)` writes them to stdout as they are, any byte
values; `print` takes text, so show them there with `b.hex()`. Traces show them as
`bytes_of([104, 105])`, and property tests generate them.

## Maps

```
var ages: Map[str, i64] = ["ada": 36, "alan": 41];
ages.set(key: "grace", value: 85);   // insert, or replace the value
ages.remove("alan");                  // panics if the key is not there
let n: i64 = ages.len();
match ages.get("ada") {
    Some(value) => { print("ada is {value}"); }
    None => {}
}
for name in ages.keys() {
    print(name);
}
```

- Keys are `i64`, `str`, `bytes` or tuples of them (E0408), and a map always visits them **in
  ascending order** (`str` and `bytes` bytewise, so `"Z"` comes before `"a"`; tuples part by part,
  as `<` orders them). Bytes keys number lines that need not be text: `ids.set(key: line, value:
  ids.len())`. A tuple key groups by several columns at once: `var sums: Map[(i64, str), i64]`,
  `sums.set(key: (day, city), value: n)`, `for (day, city) in sums.keys()`. A tuple key holds at
  most 32 numbers and texts, nested tuples counted through. The order never depends on history,
  so two maps with the same entries are the same value.
- `m.get(k)` is an `Option` of the value; `m.has(k)` a `bool`; `m.keys()` and `m.values()`
  arrays in key order. There is no `for` over a map itself: loop over `keys()` or `values()`.
- `set` and `remove` change the map in place, so they need a `var`; `set` names its arguments
  like any call with two parameters.
- `m.get_or_set(key: k, value: v)` is the value `m` holds for `k`, after setting it to `v` when
  it held none: one lookup where `get` and then `set` take two. `v` is evaluated either way. It
  numbers names as they come: `let id: i64 = ids.get_or_set(key: name, value: ids.len());`.
- A literal `[k: v, ...]` that repeats a key panics. `[:]` needs an expected type.
- Maps are values like arrays: assigning or passing one gives an independent copy. So does reading
  a value out with `get` while the map still holds it: to change an array held in a map, take it
  out with `remove`, change it, and `set` it back, and nothing is copied.

## Tuples

```
fn split(s: str, at: i64) -> (str, str) {
    return (s[0..at], s[at..s.len()]);
}

let (head, tail): (str, str) = split(s: line, at: 5);   // each name takes a part, in order
let (at, ten): (i64, i64) = find(xs, x) else {           // of the tuple an Option or Result holds
    continue;
};
let p: (i64, str) = (3, "x");
let n: i64 = p.0;                                        // parts by place: p.0, p.1, p.0.1
(table, total) = step(table: table, k: k);               // several places assigned at once
let todo: Heap[(i64, i64, i64)] = heap_of([(0, 0, start)]); // ordered: distance, roads, place
```

- A tuple holds two or more values of any types, written `(a, b)`; its type is `(A, B)`. A function
  gives several results by returning one. `t.0` and `t.1` read its parts, and `t.0 = x` changes one
  in a `var`, as fields are read and changed.
- `let (a, b): (A, B) = value;` (or `var`) gives each name its part, in order; the binding states
  the tuple's type, as every binding states its type, and `_` takes no part. With `else`, as in a
  `let ... else`, the value is an Option or a Result of that tuple. `(a, b) = value;`
  assigns the parts to places, left to right, after the value is worked out, so `(a, b) = (b, a)`
  swaps them. Taking a tuple apart is a step for the value and one for each name.
- `for (k, v) in pairs` takes each element of an array of tuples apart, as `let (k, v)` would, with
  the types the array's elements give (a loop variable states none); `_` takes no part.
- Tuples compare with `==` and `!=`. When every part is ordered (i64, f64, str, bytes, or a tuple or
  an array of them) so is the tuple: the first pair of parts that differs decides, by `<` on them (a NaN
  differs from itself, so it decides `false`), and equal tuples are `<=` and `>=`. A tuple can be
  an `ordered` type argument, a key of `sort_by_key` or what a `Heap` holds: round sixteen's routes
  packed (distance, roads, place) into two numbers by hand for want of one.
- A tuple is stored as a struct is: its parts in registers when passed or returned, in place in
  an array. A function that returns `([i64], i64)` hands its array back without a copy, as moves
  hand any value back (see Moves).
- Tuples are no map keys and have no text form: print their parts.

## Generics

```
fn largest[T: ordered](xs: [T]) -> Option[T] { ... }
struct Pair[A, B] { first: A, second: B, }
enum Tree[T] { Leaf(value: T), Node(children: [Tree[T]]), }

let p: Pair[i64, str] = Pair { first: 1, second: "one" };
let top: Option[i64] = largest([4, 9, 2]);
let leaf: Tree[str] = Tree.Leaf("a");
```

- Functions, structs and enums take type parameters in brackets after their name. Written
  types give the arguments (`Pair[i64, str]`), but calls, literals and constructors never do:
  the arguments come from the values passed (or from the expected type). So every type
  parameter appears in a parameter's or a field's type (E0700).
- A type parameter allows copying, passing, storing and `==`. Anything more is a constraint
  declared with it, so the signature tells every caller what the body needs:

| Constraint | Types | Allows |
|---|---|---|
| `ordered` | i64, f64, str, bytes, tuples and arrays of them | `<`, `<=`, `>`, `>=` |
| `text` | i64, f64, bool, str | print, interpolation |
| `key` | i64, str, bytes, tuples of them | map keys |

  An interface is a constraint too (see Methods and interfaces). `T: ordered + text` combines
  them. An operation the constraints do not allow is E0703 (its
  fix adds the constraint); a call, literal or type whose arguments do not meet them is E0701,
  reported where it is used.
- A generic body is checked once, against its constraints. Each set of type arguments then
  gets its own copy (`max[i64]`, `Pair[i64, str]` in traces and errors), so generic code is as
  fast as code written for one type. A generic that calls itself with a larger type
  (`f[T]` calling `f[[T]]`) would need endless copies (E0704).
- Generics can be pub and imported like any item.

## Methods and interfaces

```
struct Circle { r: f64[m], }

fn Circle.area(self) -> f64[m^2] {
    return 3.0 * self.r * self.r;
}

fn Circle.scaled(self, by: f64) -> Circle {
    return Circle { r: self.r * by };
}

interface Shape {
    fn area(self) -> f64[m^2];
    fn scaled(self, by: f64) -> Self;
}

fn doubled_area[T: Shape](x: T) -> f64[m^2] {
    return x.scaled(2.0).area();
}

let a: f64[m^2] = Circle { r: 1.0[m] }.area();
```

- **A method** is a function declared on a struct or enum, `fn Type.name(self, ...)`, in the
  module that declares the type (E0415; built-in types take none). `self` is the value it is
  called on, immutable like any parameter, and may go unused. A generic type's methods name its
  parameters: `fn Stack[T].push(self, x: T) -> Stack[T]`; a method may have type parameters of
  its own after its name: `fn Circle.measure[U](self, f: fn(f64[m]) -> U) -> U`.
- **Calls** are `x.name(args)`: the arguments after `self` follow the rule for calls (one is
  unnamed, two or more are named). A value's methods are found by its type, so they need no
  import; another module's methods are callable when they are `pub` (E0603). A method cannot
  share a name with a field or variant of its type (E0201). Methods are plain functions:
  values are passed in, a changed value is returned (`s = s.push(1)`), and traces name them
  `Circle.area` (`Stack.push[i64]` for a generic type's).
- **An interface** lists method signatures, with `self` first and `Self` for the type that has
  them. It is a constraint on type parameters, alone or with others (`T: Shape + text`); a
  generic body may call its methods on values of `T`. A type meets it when it has every method
  with the same parameter and result types, `Self` being the type; its effects must be among
  the interface method's, and it must be `noalloc` where the interface's is (E0701 says what
  differs). Nothing declares that a type implements an interface: having the methods is enough.
- Interfaces are constraints, not types: a list of different shapes is an enum whose variants
  hold them. They can be `pub` and imported like types.

## Equality

`==` and `!=` work on any two values of the same type, except functions and values that hold
them (E0411). Arrays, structs, enums and maps are equal
when every part is: the same length, fields, variant and payload, keys and values. Floats
compare as IEEE values everywhere, so `[nan] != [nan]` and `[0.0] == [-0.0]`. Only `i64`, `f64`,
`str`, `bytes`, and tuples and arrays of them are ordered (see Tuples); `str` and `bytes` byte by byte, each byte a number from 0 to 255, a
prefix before what it begins (`b"ab" < b"b"`, `b"a" < b"ab"`, `b"\x7f" < b"\x80"`). An array is
ordered element by element as text is byte by byte: the first pair of elements that differs decides
(a NaN differs from itself, so it decides `false`), and an array that is the start of a longer one
comes first (`[1, 2] < [1, 2, 0]`, `["Zed"] < ["ann"]`), so a `[str]` of column values can be a
`sort_by_key` key or what a `Heap` holds (round seventeen's tally compared its keys by hand).

## Enums and match

```
enum Shape {
    Circle(radius: f64[m]),
    Rect(width: f64[m], height: f64[m]),
    Empty,
}

let s: Shape = Shape.Rect(width: 2.0[m], height: 3.0[m]);
match s {
    Circle(radius) => { print("circle {radius}"); }
    Rect(width, height: h) => { print("{width} by {h}"); }
    Empty => { }
}
```

- Variants have named fields, or none. Construct with `Enum.Variant(...)`, which follows the
  call rules: one field positional, two or more named in order. A variant without fields is
  written `Enum.Variant`.
- `match` is a statement, over any expression (`match stack.pop() { ... }`). It lists **every
  variant exactly once**; there is no catch-all arm,
  so adding a variant makes every match that forgets it an error. One arm can name several:
  `Red | Green => { ... }`. Each may list its fields as above, and every one binds the same names,
  each of one type: `Key(name: _, end) | Index(n: _, end) => { ... }` binds `end` from either.
  A variant named alone, `Circle => { ... }`, ignores its fields and binds nothing.
- A pattern lists every field of its variant in declaration order. `field` binds it under its
  own name, `field: name` binds it under another name, `field: _` ignores it. The only field of
  a variant takes any name: `Some(x)`, `Err(_)`.
- Enums have `==` (see Equality); read their fields with `match`.
- A value holds its variant's fields in place, as a struct does. Natively the variants share the
  room: fields of the same types, in the same order, use the same slots, so an enum whose
  variants each carry one `i64` takes a tag and one word, however many variants it has
  (`[Op]` of such instructions is 16 bytes an element, not 48: a machine running over 3 million
  of them ran 1.73x as fast).

## Option, Result and `?`

`Option[T]` has variants `Some(value: T)` and `None`. `Result[T, E]` has `Ok(value: T)` and
`Err(error: E)`. Their constructors are written without a prefix: `Some(3)`, `None`, `Ok(x)`,
`Err("bad")`. `Some(x)` takes its type from `x`; `None`, `Ok` and `Err` need an expected type
from context. Match on them like any enum: `Some(x) => { }`, `Err(why) => { }`.

Recoverable errors are values; there are no exceptions. `e?` unwraps a success and returns a
failure early:

```
fn total(texts: [str]) -> Result[i64, str] {
    var sum: i64 = 0;
    for t in texts {
        let n: i64 = parse(t)?;     // on Err, total returns that Err at once
        sum = sum + n;
    }
    return Ok(sum);
}
```

- `?` on an `Option` needs the function to return an `Option`; on a `Result[T, E]`, a
  `Result[_, E]` with the same error type.
- `?` applies to the whole value of a `let`, `var`, assignment or `return`, never inside a
  larger expression.

## Expressions

Precedence, lowest first: `||`, `&&`, comparisons (`== != < <= > >=`, not chainable), `|`,
`&`, `<< >>`, `+ -`, `* / %`, unary `- ! ~`, then postfix: field `.f`, index `[i]`, method
`.m()`, `?`. So `x & mask == 0` compares the masked value, as in C and Rust. A `+` or `-` beside
a shift needs parentheses (E0395): `i + tz >> 3` shifts the sum, though it reads as often the
other way; write `(i + tz) >> 3` or `i + (tz >> 3)`.

- `+ - * /` on `i64` (checked: overflow and division by zero panic) and `f64` (IEEE: division
  by zero gives inf or nan). `%` is `i64` only, with the sign of the dividend. `+` also joins
  two `str`, two `bytes` or two arrays of one type.
- `==` and `!=` on any two values of one type (see Equality). Ordering on `i64`, `f64`, `str`.
- `&&` and `||` short-circuit.
- **Bits** of `i64`: `a & b`, `a | b`, `~a`, `a << n` and `a >> n` (which keeps the sign);
  methods `a.xor(b)` and `a.unsigned_shr(n)` (which fills with zeros); `a.unsigned_lt(b)` is `<`
  with both taken as unsigned, and `x.swap_bytes()` puts the eight bytes in the other order, so
  `b.word_at(i).swap_bytes()` reads them big-endian: two such words compare, unsigned, as the
  text does. A shift amount outside
  0..=63 panics; bits shifted out are dropped. `^` is not an operator (E0393): it is a power in
  units, and `x ^ 2` would be read both ways.
- **Wrapping arithmetic**, for hashes and generators: `a.wrapping_add(b)`, `a.wrapping_sub(b)`
  and `a.wrapping_mul(b)` wrap around at the ends of i64 instead of panicking.
  `a.mul_hi(b)` is the high 64 bits of the exact 128-bit product, whose low 64 bits
  `a.wrapping_mul(b)` gives: for big numbers in limbs of 62 bits, or 10^18, with no division to
  split each product (the high word is 0 or -1, the sign, exactly when the product fits).
- **Saturating arithmetic**, for bounds: `a.saturating_add(b)`, `a.saturating_sub(b)`,
  `a.saturating_mul(b)` and `a.saturating_pow(n)` stop at the end of i64 they pass instead of
  panicking, so a `steps` bound that grows too fast for i64 is one expression:
  `steps 1000.saturating_mul(250.saturating_pow(depth))`. `saturating_pow` with `n` below 0 panics;
  `x.saturating_pow(0)` is 1.
- **Checked arithmetic**, for a program that reports overflow as a value: `a.checked_add(b)`,
  `a.checked_sub(b)`, `a.checked_mul(b)`, `a.checked_div(b)` and `a.checked_neg()` are
  `Option[i64]`: `Some` of the result, or `None` where the operator would panic (overflow, or a
  zero divisor; `MIN / -1` overflows). Testing a saturating result against a wrapping one is not
  the same: `69 * MIN` saturates and wraps to the same value.
- `a.leading_zeros()` and `a.trailing_zeros()` count the zero bits above the highest set bit and below
  the lowest, `a` taken as unsigned: 64 for 0; `a.count_ones()` counts its set bits (64 for -1). Each
  is one machine instruction.
- `a.bit_len()` is the number of bits it takes to write `a` taken as unsigned: 0 for 0, 8 for 255,
  64 for a negative. It is what a logarithmic `steps` bound is written with.
- `if c { a } else { b }` is a value, of the type both branches have, each branch one expression;
  only the chosen branch runs, and it counts as a branch for the `unreached` lint. `else if` chains.
  At the start of a statement `if` is the statement.
- A **character literal** is the number of one ASCII character, an i64: `'*'` is 42, `'\n'` is 10.
  The escapes are `\n \r \t \\ \'`. Compare it with the elements of `bytes`.
- Struct literal: `Body { mass: 1.0[kg], pos: 0.0[m] }`, every field once, in declaration
  order.
- Built-in types have built-in methods: `len()` on `str`, `bytes`, arrays and maps; `push(x)`,
  `pop()` and `truncate(n)` on arrays; the str methods (see Text); `get`, `has`, `set`, `remove`, `keys` and
  `values` on maps; the bit and wrapping methods on `i64`; the bytes methods (see Bytes).
  Structs and enums have the methods declared for them (see Methods and interfaces).
- No operator overloading, no implicit conversions, no truthiness.

**Evaluation order** is left to right. For an assignment or `push`, the value on the right is
evaluated first, then the index expressions of the target from left to right, then the
target's bounds are checked.

## Built-in functions

| Call | Meaning |
|---|---|
| `print(x)` | writes the text of `x` (`i64`, `f64`, `bool` or `str`), then a newline; needs `uses io` |
| `print_raw(text)` | writes the `str`, or `bytes` as they are, with no newline; needs `uses io` |
| `eprint_raw(text)` | the same, to stderr: an error message can show bytes that are not UTF-8 as they are |
| `eprint(x)` | the same as `print`, to stderr; needs `uses io` |
| `panic(message)` | stops the program with `panic: <message> (<where>)`. It ends a path like `return`, and a branch that ends in it needs no test |
| `exit(code)` | ends the program with the code (0..=255, else a panic); nothing after it runs, so it ends a function's path like `return`; in a test it is a failure; needs `uses io` |
| `env(name)` | `Option[str]`: the environment variable; names starting `ANVIL_` are the runtime's and read as `None`; needs `uses io` |
| `list_dir(path)` | `Result[[str], FileError]`: the names in the directory, sorted bytewise; needs `uses fs` |
| `assert(cond)` | panics if `cond` is false. A comparison of numbers, booleans or text also shows both sides, text quoted and, when long, cut to where the sides first differ. In a test, a comparison of anything else is written out beside the panic with where the two first part: `first difference at field out, byte 14: ...b".\n/\na"... and ...b".\n/\nb"...` (through fields, elements, map keys and variants, text and bytes shown around the place). `assert(a && b)` asserts each part in turn: the false one is named, with its sides, and `b` is not evaluated when `a` is false. A test that fails inside a function it called also says where in the test: `called from the test at FILE:LINE:COL`. What a test prints (`print` in a test that `uses io`) is shown after it, failed or passed, a line `  | ` each (`  ! ` for eprint), the first 40, and all of it in `--json` |
| `sqrt(x)` | square root of an `f64`, halving the unit |
| `abs(x)` | absolute value of `i64` (panics on `i64` minimum) or `f64` |
| `to_f64(i)` | `i64` to dimensionless `f64` |
| `to_i64(x)` | dimensionless `f64` to `i64`, truncating |
| `clock_ns()` | `i64` nanoseconds since the program started; needs `uses clock` |
| `random_below(n)` | uniform `i64` in `0..n`, panics unless `n > 0`; needs `uses random` |
| `random_f64()` | uniform `f64` in [0, 1); needs `uses random` |
| `random_seed(n)` | restarts the random sequence from seed `n`; needs `uses random` |
| `args()` | `[str]`: the program's command-line arguments, without its own name; needs `uses io` |
| `read_line()` | `Option[str]`: the next line of standard input without its `\n` or `\r\n`, `None` at the end; panics on text that is not UTF-8; needs `uses io`. For input that must be read byte for byte (a CR kept, any byte allowed), split `read_stdin()` yourself |
| `read_stdin()` | `bytes`: all that is left of standard input; needs `uses io` |
| `read_file(path)` | `Result[str, FileError]`: the whole file; needs `uses fs` |
| `write_file(path: p, text: t)` | `Result[i64, FileError]`: replaces the file's contents with `t`, creating it, `Ok` of the bytes written; needs `uses fs` |

Built-ins take positional arguments, except `write_file`, `write_bytes` and the hardware
intrinsics of two or more parameters (see Hardware): their arguments are named like any call's. To print several values, interpolate:
`print("{a} and {b}")`.

### Text of values

- `i64`: decimal. `bool`: `true`/`false`. `str`: as is.
- **Floats**: the shortest digits that read back as the same value. Positional when the
  decimal exponent is in [-5, 17), otherwise scientific. Always contains a `.`: `3.0`, `0.1`,
  `1.0e17`, `1.5e-6`, `nan`, `inf`, `-inf`, `-0.0`.
- A float with a unit is followed by a space and its canonical unit: `9.81 m/s^2`. Aliases
  print expanded (`kg*m/s^2`).

## Input and files

```
fn main() uses io, fs {
    for name in args() {
        match read_file(name) {
            Ok(value: text) => { print("{name}: {text.len()} bytes"); }
            Err(error: _) => { print("{name}: cannot read it"); }
        }
    }
}
```

- A program reads its **arguments** with `args()` and its **standard input** a line at a time
  with `read_line()`. Both are io: a run of a program gives it both. Arguments are text: what
  the system passes is read as UTF-8 (Windows passes UTF-16, which arrives as its UTF-8), so a
  value that must be any bytes comes in a file or on stdin, not as an argument.
- `read_file` and `write_file` take a path relative to the **working directory** (or absolute);
  `/` separates directories on every platform. Text is UTF-8 both ways and written byte for byte.
- A failure is a `FileError`, a built-in enum whose variants are, in order, `NotFound` (no such
  file, or no such directory to write it in), `IsDirectory`, `Denied`, `NotText` (the file is
  not UTF-8), `Failed` (anything else) and `NotDirectory` (`list_dir` of a file). An empty path
  is `NotFound`.
- **Checked runs** (tests, goldens, `trace` and `profile`) stay deterministic and never change
  the disk: the working directory is the root the command runs in (the project's root), files
  are read from it, and writes are kept in memory for the run, where later reads of the same
  path (with `\` read as `/`) find them, and `list_dir` of the directory written lists them. A write still fails as the disk would make it fail: the
  directory it goes in must exist, and a directory cannot be overwritten. Tests have no
  arguments, an empty stdin and an empty environment. Executables keep their writes in memory too when
  `ANVIL_FS=memory` is set (any other value is an error).
- `anvil run file.anv -- a b` gives main the arguments `a` and `b`; stdin is the command's own,
  or a file with `--input FILE` (over MCP: `args` and `input`, and stdin is empty without it).
  `trace` and `profile` take the same, with stdin empty unless `--input` is given, and an empty
  environment. A golden's arguments, environment and stdin are in `golden/<file>.in` (see
  Projects); `anvil run` and executables see the process's environment.

## Programs, panics and exit codes

`main` takes no parameters and returns nothing or `i64`. Its `i64` result is the exit code and
must be in 0..=255; `exit(code)` ends the program earlier. A panic writes `panic: <message>` to
stderr and exits with code 101. Running out of stack is a panic too, `stack overflow: calls nested
too deeply`; the interpreter allows 10,000 nested calls, and native code as many as 64 MiB of
stack holds, so a program should not count on either depth.
Panic messages name the source location: `index 3 out of bounds for length 3 at
main.anv:12:9`.

Output is byte-identical on every platform (`\n` line endings) and every run of a program
without `uses clock` that is given the same arguments, input and files: random numbers are
seeded (see Effects) and nothing else comes from the environment.

## Tests

`test "name" { ... }` blocks run with `anvil test file.anv`. A test passes if it finishes and
fails if it panics (`assert`, a contract, overflow, a bad index). `--json` gives each test's
steps (every case of a property test, its sample fns and any shrinking included), and when a
test takes a million steps or more the text names the slowest and its share of all.
`anvil profile file.anv --test NAME` (and `trace`) runs a property test on its cases as `test`
does, and counts all of them. Tests may declare effects, after the name: `test "reads a file" uses fs { }`; each
starts with the random sequence at seed 0, the virtual clock at 0, no arguments, an empty stdin
and no files written (see Input and files).

A **property test** names inputs after `for all` and runs on generated values of their types:

```
test "sort keeps the length" for all xs: [i64] {
    assert(sort(xs).len() == xs.len());
}
```

It runs 100 cases (`--cases N`), small inputs first. The inputs come from a generator seeded by
the test's name (and `--seed N`, default 0), so every run sees the same cases. Any type works:
integers include 0, -1 and the extremes (a test over one or two integers first runs every pair of
0, 1, -1, 2, MAX and MIN), floats are finite, text includes characters of two and
three bytes, and arrays, maps, structs and enums are built from their parts. A failing case is
shrunk while it still fails, and reported with its smallest inputs: `for all: xs: [-1]`.

An `i64` input can name its range: `for all year: i64 in 1..10000` (the end not included, the ends
numbers or constants) draws each case from anywhere in it, and its edge cases are the range's own
ends and their neighbours rather than MIN and MAX; a failing case shrinks toward the range's start.
Use it where the domain is wider than the small numbers below would reach: years, days, sizes.

The inputs stay small, so cases are quick: case k of n has a size of 1 + 30k/n, and an array holds
at most 8 elements (a map 6), text and bytes at most the size, and an integer is an edge value or
within ten times the size of 0; a nested value gets half its parent's size. Code that only runs
on longer inputs (the merge passes of a sort, a table that grows) needs a test of its own, or a
sample fn that builds a longer value from the generated ones; `unreached` says when none reaches
it. An input a test cannot use is best made valid by a sample fn rather than skipped: a test that
skips most of its cases checks little while still passing.

A struct or enum whose fields allow values the program never makes (a board of 64 squares, a
sorted hand) gets a **sample fn**: a function marked `sample` that makes valid values of it from
plain arguments.

```
// Boards a game can reach: a piece put on each square the moves name, in turn.
sample fn reached(moves: [i64]) -> Board {
    var b: Board = start();
    for m in moves {
        b.squares[(m % 64 + 64) % 64] = 1 + b.side;
        b.side = 1 - b.side;
    }
    return b;
}
```

Wherever a value of that type is generated (property tests, the `contract` lint, `anvil cost`),
its sample fn is called on generated arguments instead of its fields being made up, one of its
sample fns at random when it has several, so every value is one the program can make. A
failing case shrinks the arguments, so the smallest counterexample is still a valid value.
Parameters that must agree with each other (a list of words and where each ends in a text) are
made together: the `contract` lint makes a function's arguments as the tuple of its parameters'
types, so a sample fn returning that tuple (`sample fn split(parts: [str]) -> (str, [i64])`) makes
them all at once, agreeing (round seventeen's scheduler could not check a contract whose jobs index
into a text: none of 500 made apart agreed). A
sample fn returns a struct or enum of the program, or a tuple; it is pure, not generic and not a method,
and its parameters hold no functions and none holds the type it makes (E0417). It has no
`requires`: it must make a value from any arguments, so it brings them into range itself
(`(m % 64 + 64) % 64`), and the `contract` lint checks that it does, overflow included. A sample
fn that panics while making an input fails the test or the check that needed it, saying so. It
is an ordinary function otherwise, called like any other; a property test over its type runs it,
which also keeps it from being `untested`. `mutate` leaves it alone: a mutant there only makes
other valid values, which no test can tell from the right ones.

`anvil test --native` also builds the plain tests into one executable and runs each natively,
with the leak check; a test that passes, panics or prints differently there fails as "the
backends disagree". Property tests run in the interpreter, the reference.

## Performance

How a program holds its data can decide its speed more than the compiler does. A word counter written
the same way in Anvil and in Rust ran within about 10% of each other, while changing its design took
the Anvil one from 1.06 s to 0.70 s; agents who wrote a calculator, a ledger and a word counter this way
came within 1.6x, 1.1x and 1.2x of Rust, from 2.6x, 1.7x and 2.0x.

- Read the input once (`read_bytes`, `read_stdin`) and work on it in place, without making a `str` per
  line or field. Add spare bytes at the end so a read near it stays in range.
- Scan with `b.word_at(i)`, eight bytes at a time, finding the byte you want with masks and
  `trailing_zeros()`, rather than a byte at a time, where the runs to skip are long (lines, long
  fields); for fields of a few bytes, a byte at a time is as fast (a CSV sorter measured both).
- Keep each table slot to two numbers, packing fields into one `i64` with shifts and masks. Copy what
  must be compared into one flat array rather than reaching back into the input. An array of
  structs is itself flat: each element's fields are stored in place, one after another, so
  `[Span]` keeps a record's numbers together where three parallel arrays spread them apart.
- Pick the top few by walking the table once rather than sorting everything.
- Make a table of `n` zeros with `filled(x: 0, n: n)` from std.list.
- Order records by a number with `sort_order(keys)` from std.list: the indices that sort the keys,
  ties by index, by a radix sort that skips the bytes every key shares. Sorting indices with
  `sort_by_key` calls a function per comparison, and packing key and index into one `i64` for
  `sorted()` then searching for each was half of round eighteen's window program's time.
- Build output in one `str` with `s = s + ...`: interpolated numbers are written onto its end with no
  text of their own in between. Print it once.
- Build binary output in one `bytes` with `out = out + c.to_byte()` and, for numbers and text,
  `out = out + "{n}\n"`: each goes straight onto the end, as on a `str`. Print it in chunks with
  `print_raw(out); out = b"";`. Ten million numbers written so ran 2.6x as fast as through one
  `[i64]` element a byte and `bytes_of`, the slow way (a Huffman decoder ran 1.2x to 1.4x as fast
  for leaving it, by gathering eight bytes into an `i64` and appending `words.word_bytes(n)`).
- A `match` on an enum of four or more variants goes straight to its arm through a jump table (a
  `switch` in release builds); on fewer, it compares the tag with each in turn. Dispatch over an
  enum of instructions needs no hand-written tree of `if`s: a 10-kind interpreter loop ran 1.20x as
  fast as the chain of compares it replaced.
- A write to an array checks first that nothing else holds it. A loop that is sure to write an
  array in its first round checks once, before the loop, and its writes need no check; so does a
  loop that writes one under a test it never changes, near the start of a round (`if counting {
  counts[at] = counts[at] + 1; }`), checked before the loop when the test holds. Either way a copy
  is only one the first round would have made. A write the compiler cannot so place keeps its check
  on every round, and a call on the way through the loop (`anvil hot` lists them): round sixteen's
  machine ran 1.23x to 1.27x as fast when its count stopped being one.
- A call that passes an array, map, text or bytes touches its reference count going in and coming
  out, unless the function only reads that parameter and the argument is a local or a field of
  one, which then goes with no count. In the hottest loop, pass the integers the callee needs, or
  write its few lines in place: a word counter measured 1.07x for one such call.
- A `Map` keeps its elements in key order and, from 32 elements on, also a table finding a key by its
  hash, so a lookup costs a hash and a compare or two, not a search. A key written as a slice of the
  input, `ids.get_or_set(key: data[a..b], value: ids.len())`, is looked up in place: `get`, `has`
  and `remove` make no key, and `set` makes one only for a key the map does not hold (2 million
  lookups of 1000 names went from 1.44x to 1.11x Rust's time). Over hundreds of thousands of
  names the lookup itself is the cost, three reads that miss the cache (the table, the element,
  the key's text), where an open-addressing table of your own over the input's bytes (a hash and
  the name's start and length per slot) needs two: 2 million lookups of 100000 names took 1.47x
  Rust's time. Looking up each key while walking `m.keys()` finds each one place after the last,
  with no search (maps of 300,000 numbers and of 300,000 texts, each walked five times and every
  key looked up: 1.6x as fast). The table is kept
  at most three quarters full, so it stays small enough to keep in
  cache longer (lookups among 70,000 words 15-20% faster than half full at most).
- A release build does some of this for you. A `[bool]` holds a byte an element, as a byte array
  does (a sieve of 30 million flags ran 2.8x as fast), and `filled` of numbers or flags is made at
  once, a large array of zeros from memory the system zeroes as it is touched. `sorted()` on
  `[i64]` and `[f64]` sorts by the numbers' bits, the top byte first, then each of the 256
  buckets, which fits in cache, a byte a pass; in place when nothing else holds the array (5
  million numbers in 0.85x Rust's time). A small function of `i64`s gets a second version for
  arguments within a bound it picks, where its arithmetic cannot overflow and so is not checked;
  each call takes that one when its arguments are in bounds, and the choice is inlined into the
  caller (a spectral norm's `1 / ((i + j) * (i + j + 1) / 2 + i + 1)`: 2.5x as fast). A `for`
  loop whose calls of such a function take arguments that are straight lines in its counter
  (`a(i: i, j: j)`, `a(i: 2 * j - 7, j: i)`) tests once, before it starts, that they are within
  the bound at the first and last round, and then calls the small version itself, with no choice
  made each round (the spectral norm from 1.33x C++'s time to as fast). So does any call whose
  `i64` arguments what is known where it is made puts within the bound: inside `fib`'s small
  version, past `if n < 2 { return n; }`, `fib(n - 1)` and `fib(n - 2)` call it again directly
  (1.4x as fast). An `if` whose test came out false says so to what follows it, as one that came
  out true says to its block. A loop whose
  rounds set `[f64]` elements at `[base + i]` from elements at such places, with `+ - * /` and
  values the loop does not change, runs two rounds at once, each lane the same IEEE operation (a
  matrix multiplication 1.4x as fast, as fast as Rust's); eight at once while eight are left, as
  four pairs, each statement's four worked out before any is stored (1.3x as fast again, 0.86x
  Rust's time).
- A local given `text.split(sep)` that is only indexed, each piece only parsed by `parse_i64` or
  measured by `len`, and itself only measured by `len`, holds where the pieces lie instead of the
  pieces: none is made, copied or freed (a million rows of four numbers parsed 1.09x as fast, as
  C++ reads them where they lie). Anything else done with it keeps the pieces. So does the line
  of `for line in text.split(sep)` when it is only measured, parsed or split into such a local:
  the round keeps where the line lies in the text, and its fields are views of the text itself
  (comma-separated numbers 1.05x as fast again). A separator of one byte is found in one pass
  over the line, its places kept as found, the text's count raised in one step for all its
  pieces; an array whose elements others still hold drops a count each without a call; and while
  one thread is all that runs, objects come from its pool without a thread-local read
  (comma-separated numbers 1.2x as fast again, 1.2x C++'s time). `parse_i64`,
  `parse_f64` and `trim` read an element of a held array where it is, taking no count.
- `[]` is one static empty array of its type, never made or freed; a write to it copies it first,
  as to any array another holds (binary trees, whose leaves are half their nodes, 1.58x as fast).
- An element of an array a local holds, passed to a function that only reads that parameter
  (`size(t.kids[k])`), is passed with no count of its own when no argument of the call changes
  anything: a tree walked through its children counts nothing up or down (binary trees built and
  walked 1.06x to 1.16x as fast, run to run).
- `for piece in text.split(sep)` with a literal `sep` makes each piece as its round starts, not
  all of them before the first (a million lines parsed 1.1x as fast). Writing a number into text
  goes two digits at a time, and `parse_i64` tests for overflow only past 18 digits (the two made
  a million rows of numbers written and parsed 1.3x as fast), now eight digits a step as four
  pairs that do not wait on each other (numbers written 1.23x as fast again).
- Both backends write the common case of some runtime work into the program itself. `s = s + x`
  onto text only `s` holds, with room, copies x's bytes there, and an x that is an element of a
  held array, a local or a literal costs no reference count (word counts' text built 1.5x as
  fast). A `for` loop that pushes onto an array once a round, and cannot `break`, `continue` or
  `return`, gives it room for every round first, as `Vec::with_capacity` would. `&&`, `||` and `!`
  in an `if` or `while` test are jumps, with no truth value made between them (a Mandelbrot loop
  ran 6% faster, as fast as Rust's). That room is made for `[]` and for an array another local
  still holds too, by the copy the first push would make, so the array never grows by doubling.
  Where that push is the loop's only use of the array, a test before the loop that it is owned
  once with room for every round lets each push write at a length kept as it goes, never read
  back.
- `x % d == 0` and `x % d != 0`, with `d` a constant other than 0, 1, -1 and the least `i64`
  (`-7` included), test that `x` is a multiple of `d` with one multiply and a comparison, no
  division: a multiple of the odd part of `d` times its inverse modulo 2^64 lands in a range of
  its own, and a multiple of the power of two has its low bits 0 (a pipeline keeping `v % 7 != 0`
  1.06x as fast, 1.15x Rust's time).
- A function literal handed to a function that only calls that parameter (`map`, `keep`, `fold`
  and `count` in `std.list`, or your own) goes to a copy of the function that calls the literal's
  code directly, which the C compiler inlines into the loop; a parameter handed on to another
  such function, or to the function itself, stays known, and a function that only hands one on
  gets a copy too. `if c { n = n + k; }` with nothing else
  in the branch adds `c ? k : 0`, with no branch to mispredict on data nothing predicts, and
  `if c { n = n - k; }` takes it.
  `std.list.keep` works in place on an array handed over at its last use, as Rust's `filter`
  into a `Vec` does. Together: a pipeline of `map`, `keep`, `fold` and `count` 2.6x as fast,
  1.22x Rust's time and as fast as C++'s.
- `&&` and `||` whose right side only compares numbers and flags at hand work out both sides
  with no branch, and `<` on tuples of numbers is worked out whole, part by part, with no branch:
  comparisons of random keys mispredict half the time. `std.list.sort_by` sorts up to 16
  elements by insertion; more, in runs of 4 with no branch (neighbours swapped where the second
  is strictly before the first, in six steps, so equal ones keep their order), merged in pairs
  between two arrays, first within blocks of 4096 while they
  are in cache, each merge step taking a side with no branch (2 million records by a comparison:
  3.2x as fast, 1.22x Rust's time, 0.78x C++'s `stable_sort`). Two runs of the same length merge
  from both ends at once, the smallest forward and the largest back, so the processor works on
  two steps that wait on nothing of each other's; for a comparison that orders, the ends meet
  where the first run's elements end, and a pair whose ends do not meet merges again forward
  (records on an idle core 1.13x as fast, 1.17x Rust's time; on a busy one, no faster). With
  the runs of 4 and the merge's places cleared (below), records 1.2x as fast again, 0.92x
  Rust's time.
- `for d in [-1, 0, 1]`, a loop over an array literal of number or flag constants, goes over one
  static array, never made or freed; over at most four with a body of at most twelve statements,
  the body is written out once for each, the variable a constant (the Game of Life's neighbour
  count 1.7x as fast). In such a written-out loop, a `let` whose division or remainder reads
  only numbers the loop does not change, nor its variable, is worked out by the first copy that
  reaches it and taken by the rest (the row `(r + dr + side) % side`, the same for each `dc`:
  the Game of Life 1.36x as fast again). One in a loop inside that is written out too may read
  that loop's variable: it is worked out once for each of that loop's constants and shared by
  the outer copies (the column `(c + dc + side) % side`, the same for each `dr`: 1.37x as fast
  again, 0.78x Rust's time). A `for` loop that leaves with
  `return` or `break` has its bounds tested
  once before it, as one that runs to its end does (a search returning `Some(k)` 1.4x as fast, as
  fast as Rust's).
- A local given a number that was a good index when it got it is known to be one, at the top of
  the next round of its loop too, so a heap's `2 * i + 1` and `child + 1` there need no overflow
  check; nor do `r - 1` and `c + 1` of `r = at / side` and `c = at % side` for a checked `at`
  (Dijkstra over a grid 1.12x as fast, 1.19x Rust's time).
- A test that `l + c < n` (or `n > l + c`), `n` an array's length or a local given it, with
  nothing in the test changing anything, shows `xs[l + j]` good for each `j` up to `c` that
  `l`'s range keeps from taking `l + j` below 0, and a check that passed shows the same of its
  index: those are not checked again while `l` and the array's length stay as they were. `m = l +
  b` is `b` less short of the end than `l`; `m = a * l + b`, `b` 1 or more and `l` not below 0, is
  above `l`, and `l + j` is good when `l` is below a local `j - 1` short of the end. A counted
  step may add its step or nothing, and each branch of an `if` keeps what it knows, the two met
  after it. A release build only; the C notes how many checks were left out.
- std.heap's `remove_least` takes the place the least value left down to the bottom, each time to
  the lesser child, and lifts the last value back up from there: one comparison a level, and the
  walk down keeps no bounds check (shortest routes through a grid 1.11x as fast, 1.13x Rust's
  time).
- Once `h * w` of two locals has been worked out without overflowing, outside any `&&`, `||` or
  `if` arm that may not run, `r * k` fits for `r` and `k` 0 or more with `r` at most `h` and `k`
  at most `w` (either way round), and so does `r * k + c`, `c` 0 or more, when `r` is below `h`
  and `c` below `w`, or `k` below `w` and `c` below `h`: the place of a cell in a grid `r * side
  + c`. At most is the same local or one tested below it with `<` (or `>`); a range loop's
  counter is below its end while that end is not changed in the loop. Neither is checked for
  overflow while the locals stay as they were; each branch of an `if` keeps what it knows, the
  two met after it. A release build only; the C notes how many were left out (shortest routes
  through a grid 1.11x as fast, 1.08x Rust's time).
- A pure function of numbers and flags that returns a part plus a call of itself (`return
  fib(n - 1) + fib(n - 2);`, `return d + digits(n / 10);`) makes that call the next round of a
  loop, its arguments now the parameters, and keeps the sum of the parts: one call a round
  instead of two, and no stack for a chain of them. Each running sum must stay 0 or more, the
  last with the value the last call returns; then every sum the calls as written would make
  fits too, and the total is the same. If one does not, the call is worked out again as written,
  so it gives what the calls would, and an overflow panics where theirs does. A difference, a
  function that prints or one that holds an array keeps its calls (Fibonacci 1.5x as fast,
  1.1x-1.3x Rust's time). The release C lists such functions.
- `anvil bench` times programs against their Rust, C++, Python and Java versions (see Tooling): the
  Anvil repository's first twelve run in 0.94x Rust's time over all, 0.75x C++'s, 0.44x Java's and
  0.03x Python's (geometric means, on one fast core of one Windows machine).
- Measure with `anvil compare A.anv B.anv --release`, which charges CPU time on one core; a wall clock on a
  busy machine moves several times over. `anvil hot FILE --release` says where the time goes. Do not
  time a run by sending its output through a shell: PowerShell's `>` re-encodes what it writes, and
  made 0.4-second runs look like 13 to 20 seconds.

## Tooling

```
anvil check   file.anv [--freestanding]
                                       type-check; --freestanding also reports what a
                                       freestanding build does not have (E0807)
anvil run     file.anv [--max-steps N] [--input FILE] [-- ARGS...]
                                       interpret (the reference semantics)
anvil build   file.anv [-o out] [--asm] [--release]  (-o names the executable; its directory is
                                       made if missing; --asm prints the code to stdout)
                                       native executable via Cranelift, for the host:
                                       Windows x64 (MSVC), Linux or macOS (x86-64, ARM64);
                                       --release goes through C (see below); with
                                       --freestanding, -o names a directory for the C of
                                       a program that needs no C library (see below)
anvil test    file.anv [--native] [--cases N] [--seed N] [--max-steps N]
                                       run test blocks; `for all` tests on generated inputs
anvil fmt     [file.anv] [--check]     put the file (or every project file) in canonical
                                       layout; --check changes nothing
anvil fix     file.anv                 apply every mechanical fix until none is left
anvil fuzz    [--seed N] [--count N] [--release] [--freestanding]
                                       random programs on both backends (see below)
anvil trace   file.anv [--test NAME] [--only F,G] [--limit N] [--input FILE] [-- ARGS...]
                                       a run as a timeline: calls, returns, prints
anvil profile file.anv [--test NAME | --golden CASE] [--input FILE] [-- ARGS...]
                                       calls, steps and bytes per function and per line;
                                       where values were copied, and why they were shared
anvil cost file.anv [--only NAMES]     how each pure function's steps and bytes grow, and
                                       the steps and allocs bounds that fit
anvil outline file.anv                 items and signatures, without reading the whole file
anvil type-at file.anv LINE COL        type and declaration at a position
anvil refs    file.anv NAME            declaration and uses of NAME (fn, type, unit,
                                       Type.field, Enum.Variant, Enum.Variant.field), or
                                       of whatever is at LINE:COL (locals too)
anvil complete file.anv LINE COL       what can be written at a position
anvil lsp                              a language server on stdio for editors
anvil explain [CODE]                   long explanation of an error code or a lint
anvil spec    [TOPIC]                  print this document; with a topic, the sections
                                       whose heading holds it (`spec moves`), or else the
                                       lines that mention it, under their sections
anvil std     [MODULE]                 the standard library's modules and pub items, or
                                       one module's source
anvil docs    [--out DIR]              write a static site (default out/docs): this
                                       document, every error code and lint, the built-ins,
                                       the standard library
```

Every command takes `--json`. Every error has a stable code (`E0301`), an exact range and,
where one exists, fixes. A fix is `mechanical` (safe to apply without thought) or
`changes_meaning` (compiles, but may hide the real bug: understand the intent first);
`anvil fix` applies only mechanical ones (including the layout, last), and only in the file it
was given; errors in imported modules are reported with their own file. A syntax error stops
checking, but the parser goes on at the next item (`fn`, `struct`, `enum`, `unit`, `test`,
`allow`), so one run reports the first syntax error of every item. `type-at` and `refs` answer even for a file with
type errors, and follow imports: a declaration in a module is reported with its own file.
Where an item of the file has a syntax error, they leave that item out and answer from the rest
(items start at column 1 in canonical layout). `complete` takes the column the next character
would occupy: after `.` it lists the fields and methods of the receiver's type (map and array
methods with their element types filled in) or the variants of the enum named; elsewhere every
local and parameter in scope there, the file's items and the ones it imports, the built-ins, the
type names and the keywords, in that order. Only names starting with what is typed before the
column are listed. The item holding the column must parse up to it; a `.` or a name not yet
finished is fine. `--max-steps` stops a run after that many statements and loop iterations.
`test`, `verify` and `usage` stop each test (each case of a property test) after 100,000,000
unless it is given, and say so: a test that loops forever is named, not left hanging. The
interpreter takes simple steps at about ten million a second, fewer where they make or copy large
values, so a test of 50,000,000 steps takes several seconds, and `mutate` runs it once per mutant.

`anvil lsp` serves the Language Server Protocol on stdio. Each answer is the answer of a
command, on the editor's unsaved text: diagnostics are `check` (published to the file each is
in, imported modules included), hover and go-to-definition `type-at`, references `refs` at a
position, completion `complete` (after `.` too), formatting `fmt`, document symbols `outline`,
and code actions the fixes of the errors in range, mechanical ones preferred. Documents sync
whole; positions are UTF-32 when the editor offers it, otherwise UTF-16. Requests it does not
handle get an error, never silence.

`trace` and `profile` run `main`, or one test with `--test`, in the interpreter. A trace lists
each call with its arguments, each return value and each printed line, with the step and call
depth; values are written as Anvil source (`2.0[m]`, `Shape.Circle(1.5)`, `Some(3)`), cut
after 8 elements, 80 string bytes or 200 characters, saying how much was cut. `--only` keeps
the calls of the named functions (prints are always kept); `--limit` (default 1000) counts the
events left out. A profile gives, per function, its calls, its steps including callees and its
own steps, the bytes it allocated (by the model of `allocs`) and, of its own, those that copied
a value still shared when it changed (`copied`, `self_copied` in `--json`): the copies a move
would avoid (see Moves). It then lists where those copies were made, costliest first: each
site's line, function, bytes and times, and the calls that handed the shared values in, with
each argument read there from a variable or a place and why it was not moved (the statement
names it again, it is read again later, ...) or that it was (then something else holds the
value). Read again later, it names the line of the next statement that reads it: move that read
up, or copy only what it needs, and the call can take the value over. `--golden CASE` runs main
as that golden case does (its arguments, stdin and environment; `main` is the file's own golden
run), which is the command `usage` gives for a run that copied more than approved. When the call moved all it was handed, it also names the nearest call further up that did
not: that is what kept a second reference. A profile also lists the costliest lines, by the steps
and bytes of their own statements, callees not counted; `--json` has every line under `lines`. Both
count steps, never time, so they give the same answer everywhere; a panic or
the step limit ends the run and is reported, not treated as a failure of the command.

### Projects

A directory with `anvil.toml` is a project:

```toml
[project]
name = "orders"
files = ["src/*.anv", "tools/report.anv"]   # `*` matches within one directory

[golden]
dir = "golden"                              # optional; this is the default

[kernel]                                    # optional; the kernel lints (see Lints)
files = ["src/core/*.anv"]                  # kernel modules
hardware = ["src/core/mmio.anv"]            # the only files that may use raw intrinsics

[[bench]]                                   # for `anvil bench`; one per program timed
file = "bench/nbody.anv"                    # a project file; its versions in other languages beside it
args = ["1000000"]                          # its arguments when timed
```

Unknown keys, patterns that match nothing and files listed twice are errors. A file named
`testkit.anv` or `testkit_*.anv` holds helpers that tests share: what it makes `pub` needs no doc
comment and no approved API, though it is tested like any file. Project commands find `anvil.toml`
in the current directory or above:

```
anvil list                                  files: functions, tests, main, golden
anvil golden check [FILE] [--native] [--release] [--freestanding]
                                            compare output with approved goldens
anvil golden approve FILE                   approve a program's current output
anvil golden add FILE [CASE] [--stdin F | --stdin-text TEXT] [-- ARGS]
                                            write a case's input: its arguments and stdin
                                            (no CASE: the file's own golden run's)
anvil api [FILE]                            public APIs against their approved ones
anvil api approve FILE                      approve a file's current public API
anvil usage [FILE]                          each run's steps, bytes and copies against the
                                            approved ones; any growth fails
anvil usage approve [FILE]                  approve a file's usage (or every changed one)
anvil measure [FILE]                        run programs natively: heap bytes, peak, objects
                                            and time, beside the interpreter's counts
anvil hot FILE [--release] [-- ARGS]        run a program natively and sample where its time
                                            goes, by function and by what the runtime does
anvil compare A B [-- ARGS [-- ARGS_B]]     which of two programs runs faster, and whether
                                            that is more than the runs move on their own
anvil bench [FILE] [--quick] [--langs LIST] each [[bench]] program against its versions in
                                            Rust, C++, Python and Java; losing ground fails
anvil bench approve [FILE]                  approve each one's time over the other languages'
anvil verify [--native] [--approve-usage]   check, test and golden-check every file;
                                            store the findings in the record
anvil review [--native]                     verify, then write out/review.md for sign-off
anvil mutate FILE [--only NAMES]            change one thing at a time; report what no test
                                            or golden notices
anvil record query [KIND] [--open]          milestones, decisions, findings, runs
anvil record decide TITLE [BODY]            record a decision
anvil record status MILESTONE STATUS        open, active, done or dropped
anvil record import-roadmap [FILE]          milestones from docs/ROADMAP.md
anvil record export                         the record as Markdown
anvil watch [--native] [--runs N]           verify, and again after every change
```

A **golden** (`golden/<file>.out`) is a program's approved output: its exit code, its panic
message if any, the lines it wrote with eprint (`stderr: ...`, or `stderr-bytes: 62 ff 63` in hex
for a line that is not UTF-8, so it is compared byte for byte), each file it wrote, kept in memory
(`wrote: data/out.bin (1200 bytes, fnv 5bfbf4692c663c45)`: its length and FNV-1a hash, by path,
and for a file of at most 512 bytes its bytes too, to be read when it is approved: `text:` lines
for text that ends with a newline and has no control characters but tabs, else `bytes:` lines of
16 in hex with the printable ones beside them; bytes shown that are not the file the length and
hash name are an error), and every byte it printed, compared byte for byte (output that is not UTF-8 too: a difference is
named by its offset). A
program that reads arguments, the environment or stdin is given them by `golden/<file>.in`
(the file's path from the project root, so `golden/src/main.anv.in` for `src/main.anv`; `verify` and
`golden approve` report a file there that belongs to no program, and where it should be),
written by hand, or by `anvil golden add FILE CASE -- ARGS` (`--stdin F` gives the bytes of F as
its stdin, or `--stdin-text TEXT` the text itself, with nothing added; a case is not named `usage`
or `api`, which name the file's approved usage and API beside its goldens; with no CASE it writes the
file's own `golden/<file>.in` (`golden check` lists each case not approved yet on lines of its own,
with its arguments, its stdin's size and the first lines it prints now); an input already there is
never written over): a line `arg: VALUE` per argument (`arg-quoted: "> "` for one that is empty, has
spaces or tabs at an end, or control characters, which an editor could strip or a line could not
hold: in double quotes, with the escapes `\"`, `\\`, `\n`, `\r`, `\t` and `\u{1b}`; `golden add` writes
that form for those) and
`env: NAME=value` per variable, then
`---`, then the stdin byte for byte (with no stdin, the `---` line may be left out). Without one,
it runs with none of them. A program can
have more goldens, one per **case**: `golden/<file>.<case>.in` (the case named with letters,
digits, `_` and `-`, as in `golden/src/main.anv.no-args.in`) gives a run its input, and
`golden/<file>.<case>.out` holds what it did, so an error path is approved beside the main one.
An input may also say how many steps its run may take at most, as a multiple of another run of the
same file's: `steps-at-most: 2 x plain` (a case by name, or `main` for the file's own golden run;
the multiple any number above 0, `1.5` too). Once every golden matches, `golden check` (and so
`verify`) fails when a run takes more than that, saying how many steps each took: round
seventeen's routes were asked that a `via` question cost at most twice a plain one, and only a
timing said so once. Steps are the interpreter's, the same on every machine.
`golden approve` approves every case of the file (showing in full only what is new or changed, then a
count of each), `golden check` and `verify` check every approved one and name each that differs,
writing what it printed and its diff to out/golden, then name those not approved yet, whose
output is written there too (`--json` gives each case's result), and coverage counts what every case ran. `golden check --native` also builds each program and
requires the executable to match and to free every object. Only `golden approve` writes one,
after the output has been read. The **record** (`anvil_record.db`, not checked in) keeps
milestones, decisions, and every problem `verify` finds, with when it was first seen and when it
was resolved; a problem that comes back opens a new entry, so regressions keep their history.
What a run cannot judge stays as it was: while a file does not compile its other findings stay
open, and while a test fails so do `untested` and `unreached`, rather than resolving and coming
back as new.
A file's one finding of a check (usage, api) stays one entry while the numbers it gives move.
A golden or case with no approved output yet is run anyway, and what it prints now is written to
`out/golden/<file>.out` (`<file>.<case>.out`) to read before approving it.
When a program no longer matches its golden, `golden check` writes what it printed to
`out/golden/<file>.out` and a line diff to `out/golden/<file>.diff` (`.native.out` and
`.native.diff` for the executable).

A file's **public API** is approved the same way, in `golden/<file>.api`: one line per `pub`
item, sorted, with what other files must write to use it (a function's signature with its
parameter names, since calls name their arguments, and its contract; a struct's fields; an
enum's variants; an interface's methods; a unit). Docs are not part of it. `anvil api` prints
each file's API and how it differs from the approved one: an item **added**, **removed** or
**changed**; removed and changed items break the files that use them. A function whose only
change is in what it promises (`ensures`, `steps`, `allocs`, `noalloc`) is **promised** instead:
verify holds it to the promise, and no caller writes anything for it, so its users need no change. `verify` reports every
difference, naming the project files whose programs include the file when the change breaks
them (they need not compile any more), and a file with pub items but no approved API. `anvil
api approve FILE` stores the current API after its changes have been read, and removes the
approved file when no pub items are left.

A file's **usage** is approved too, in `golden/<file>.usage`: one line per run, `main` under its
golden's input (and a line for each case, `main` and the case's name in backticks) and each test (`test "name"`, every case of a property test together), with the
steps it takes, the bytes it allocates and the bytes it copies, as the interpreter counts them
(see Memory and Moves). The counts are the same on every machine, so a difference is a change to
the program or to the compiler. `anvil usage` lists each file's runs against the approved ones:
**more** of anything, a run not approved yet, or an approved run that no longer runs fails, and
`verify` reports it, except more in a test whose own text was edited since it was approved: that
measures another workload, so it is listed (`the test itself was edited`) and passes, to be
approved; main's runs and the tests not edited still catch the program getting costlier (several of one file as one finding, with how many and the biggest change); **less** is listed but passes, to be approved so the gain is kept. A
failing test, or a main whose golden does not match, is not measured (it is a finding of its
own). `anvil usage approve FILE` stores the current numbers after the changes have been read;
without a file it does so for every file whose usage changed, skipping those that cannot be
measured. `anvil verify --approve-usage` approves, in the same run, the usage it measures that
changed, as `usage approve` would (not a file with a run it could not measure), and lists each
approval and what had changed before what is still open: for a change that was meant, one
command instead of verify, usage, usage approve and verify again. Approving, and every `usage` or `verify` that finds a file as approved, keeps in the
record where each run's counts went, by function (callees apart) and a test's own body; a
later change then says where it moved (`where: arity +63`), and when more than five runs moved,
`anvil usage` also sums the moves by function over all of them (`work +33 in 6 run(s)`). When runs of
quite different sizes grew, `usage` says which kind of growth they show, comparing the smallest and
the largest: by about as much in each (`a cost each run pays once`, as reading three new options
is), by about the same share (`a cost that grows with the input`), or faster than that; `verify`'s
finding says it too. A run that copies more
is followed by the `anvil profile` command that runs it, which names the read keeping the value
shared (`why:`). An approved run gone and a new
one with the same counts are told as a rename. A file with property tests begins `inputs: N`, which inputs Anvil
gave them when approved: a version of Anvil that generates others (as v0.56 did, pairing edge
values first) has a higher N, and a property test's change then says its inputs moved, so it is
not taken for a change to the program (approving notes today's inputs even when nothing moved).

`anvil hot FILE` shows where a compiled program's time really goes. It builds the program and runs
it natively (writes stay in memory), under its golden's input or the `--input` and arguments it is
given, looking at where it is about every millisecond. It reports the share of each of its functions, and
of what the runtime does for them: copying arrays and maps, making and freeing objects, maps, sorting,
text, printing, files and the system. Small functions are compiled into their callers and show
there. It lists the arrays that a loop checks for a second owner on every round, as the compiler
could not prove they have one, each with the share of the time on the line of its check (the most
the check can cost; under 5%, little to gain) and of its function, and whether the write is in a
branch (an `if` or `match` in the loop), which a write before the loop stands for only when not in
a branch there either. It is built with its lines: each statement stores its line as it
starts, so each sample also names the line running then, inlined code included, and the ten lines
with the most samples are listed with their source (a call's time goes to the lines it runs; the
store costs a little on each statement). With `--release` it samples a release build, as a program ships;
more is compiled into its caller there. The numbers differ from run to run and nothing compares them;
beside the run's length it says how much of it the program was on a processor, the rest being time it
waited for one on a busy machine. It
runs one `parallel_map` worker, as `measure` does, and a single worker runs on the thread that called
`parallel_map`, so the work is sampled where it is done. `anvil profile`
is the exact count, in the interpreter, of steps, bytes and copies; use `hot` first to see whether
they are what costs.

`anvil compare A B` says which of two programs runs faster, in a way that holds on a machine with
other work and cores of different speeds, where separate timings can move by 2x. Each of A and B is
an Anvil file; or `FILE@verified`, the file as it was when `verify` last found nothing wrong with it
(the record keeps it; the files it imports are read as they are now), to time a change against what
came before it, or `FILE@verified~1` for the clean version before that one, `~2` before that, and so
on (the record keeps the 20 newest distinct ones, so the version a change started from is still
there after the change itself verifies clean); or a file not ending in `.anv`, an executable built elsewhere (a reference program in
another language), which is run as it is. It builds the Anvil ones and
runs each once untimed, to compare what they print and how they exit, then times them in turn on one
logical processor of a fast core, at high priority on Windows, with the core's other one kept idle and
one worker (`ANVIL_THREADS=1`), `--rounds` times (7 unless asked, at least 3). The time is what the system
charged the process. On Windows that time moves in steps of about 16 ms, so a run under half a second is
timed by the processor cycles it used, at the rate learned from longer runs (or measured when `compare`
starts, when none was longer). A program is named as faster only when its best and
its typical run both beat the other's by more than these runs move on their own, which is reported: at
least 2%, and more for runs under a few tenths of a second. A run past `--limit` seconds (600 unless asked) is stopped, as an error. Output or exit codes that
differ are a failure, with the times still shown, as the two are then not doing the same work.
After a second `--`, B runs with the arguments that follow instead, to time one program in two
modes (`anvil compare life.anv life.anv --release -- grid.txt 300 -- grid.txt 300 --wrap`); its
output is then its own, and only the exit codes must agree. A file named as an executable that
cannot run says it was taken for one because it does not end in `.anv`.

`anvil bench` times each `[[bench]]` program's release build against the same program written in
Rust, C++, Python and Java, which sit beside it with its stem: `nbody.rs`, `nbody.cpp`, `nbody.py`,
and `nbody.java`, whose program is `class Main`. A language with no file beside a program is listed
as having none. Each is built as it ships: Rust with `rustc -C opt-level=3 -C codegen-units=1` (or
`$RUSTC`), C++ with MSVC's `cl /O2` or `c++ -O2` (or `$CXX`), Python as `python` or `python3` (or
`$PYTHON`), Java with `javac` and run by `java` from `$JAVA_HOME/bin` or the path, on one processor.
Each version runs once under the program's arguments and must exit 0 and print what the Anvil
version prints (line ends compared as `\n`, since C++, Python and Java write `\r\n` on Windows);
then all are timed in turn as `compare` times, `--rounds` times (3 unless asked); a run of 10 s or
more is timed once, its checking run counting. For each language it gives the Anvil version's time
over that language's (`ratio`: below 1 is faster) and whether Anvil is clearly faster, slower or
neither by `compare`'s rule, then the geometric mean of the ratios over every program and the
count of each. `--quick` runs each under its golden input instead, only to check that every
version prints the same; `--langs rust,python` times against those alone, and a language named
there whose tool is not found fails, where otherwise it is said and skipped. `anvil bench approve`
times the same way and stores the ratios in `golden/FILE.bench`; after that, a ratio more than
these runs move on their own (and at least 10%) above its approved one fails `bench`, as lost
ground, and one as far below says it gained, to approve. Times taken while other programs keep
more than a fifth of the machine's processors working mislead (runs here came out 1.6x as long,
and ratios moved by a quarter), so `bench` watches the machine for a moment before each benchmark
and says so, and `bench approve` refuses before timing anything unless given `--busy`;
`ANVIL_BUSY`, a share from 0 to 1, stands in for what it sees. The Anvil repository's `bench/` holds
twelve such programs: n-body, spectral norm, pancake flips, Mandelbrot, a sieve, sorting, word
counts, a map of numbers, matrix multiplication, binary trees, Fibonacci by recursion,
comma-separated numbers parsed, a pipeline of functions passed as values, records sorted by a
comparison, shortest routes through a grid with a heap and the Game of Life on nested arrays.

`anvil measure` builds a program (or every project file with a main) and runs it natively under
its golden's input, or under the `--input` and `-- ARGS` it is given, with one `parallel_map`
worker. It reports what the program's objects asked
of the heap as the runtime counts it: the bytes asked for (each time an array or text grows, all
of its new size), the most held at once, and the objects made, beside the interpreter's steps,
bytes and copied bytes. The model counts what a program makes, so the runtime's bytes are higher:
each object has a header (24 bytes for text, 48 for an array) and arrays double, and numbers
interpolated into text are temporaries. Heap numbers are the same on every run and every 64-bit
platform; the time is reported and never compared. A native run that differs from the
interpreter fails. `--native-only` leaves the interpreter out, for an input too big to wait for: no
steps, and nothing compared (`anvil measure src/main.anv --native-only -- big.txt` gives the peak
heap of one big run). It gives both the wall clock (`ms`) and the processor time the run was
charged (`cpu ms`, `cpu_ms` in JSON), which a busy machine does not stretch; `anvil compare` runs
two programs in turn on one core.

**Lints** are checks `verify` makes beyond type errors. Each counts what the project's tests
and golden-checked `main`s run, in the interpreter, across every project file (a module is
covered by the files that import it):

- **`untested`**: a function that none of them runs (`main` itself is left to its golden).
- **`unreached`**: a branch of a function that does run, which none of them takes: an `if`
  block whose condition is never true, an `else` block, a match arm, or a loop body that never
  runs. An empty block is no branch (it has nothing to test, like `None => {}` where no value
  is missing), nor is one that ends in `panic(...)` (it says it must not run), nor one in a test
  helper (whose failure paths run only when a test fails; see Mutation testing), and an `else if`
  is not a branch of its own; its blocks are. A function
  literal's branches belong to the function it is written in, and a generic's are counted over
  all its instances. `&&`, `||` and `?` are not branches.
- **`contract`**: a function with a contract that breaks it. Each pure function of the file
  that has a `requires`, an `ensures`, or a `steps` or `allocs` bound (a generic's instances too), and
  each sample fn, is called on 100 generated
  arguments, as a property test's inputs are generated (small first, with edge values such as
  `i64::MAX`). For those its requires accept, it must return with its ensures holding; a
  panic (an ensures, a callee's requires, an index out of bounds, ...) is a finding, shrunk to
  small arguments and shown as Anvil values. A call that overflows i64 counts as one the
  requires excluded, since the language itself refuses it. A call that runs past 1,000,000
  steps is a finding (a loop that never ends, or inputs a requires should bound), and so is a
  requires that accepts none of the 100: the contract went unchecked. While fewer than 50 were
  accepted, more are generated, with arrays of one length and small numbers (a requires tying two
  arrays' lengths together rejects most others), up to 400 more. With a `steps` bound, the
  bound is computed from the arguments first and the call may take that many steps, no more:
  one more is a finding ("takes more than N steps"), shrunk like the others; arguments whose
  bound is more than a check may run are not run, since the function says they may take that
  long (`beyond` in `verify --json`). An `allocs` bound is computed the same way, and a call
  that allocates more bytes is a finding. A function with a bound is checked on wider arguments
  (arrays, maps and text up to 40 long) and also measured as `anvil cost` measures it: when
  its steps or bytes grow faster than the bound does (quadratic against linear, say), the bound holds
  for the sizes checked but will break for larger ones, and that is a finding too. A function with effects,
  or a function parameter, is not checked (`verify --json` says so in `contracts`).
  Bounds are also held **in the tests**: while `verify` runs the file's tests, each call of one
  of its functions with a `steps` or `allocs` bound has the bound worked out from its arguments
  as it begins (counted apart from the run, which reports what it did before) and is measured
  against it; a call that uses more is a finding naming the test, which of the function's calls
  there it was, and its arguments when they are numbers and truth values. So a function generated
  arguments cannot stand in for, one with effects or over memory made by `raw_region`, has its
  bounds checked by the tests that call it: `tested` in `verify --json`, with the `calls` checked.
- **`undocumented`**: a `pub` function, method, struct, enum, interface, unit or constant with no
  doc comment (one doc above a run of constants, one per line with no blank line between, covers
  each of them).
- **Kernel lints**, for a project whose `anvil.toml` has a `[kernel]` section, over the functions
  each file declares (its own, not what it imports; not externs or function literals):
  - **`recursion`**: a function of a kernel module (`[kernel] files`) that can call itself,
    directly or through others, named with the chain of calls (`depth -> depth`): a kernel's
    stacks are small and fixed. Calls of function values are not followed.
  - **`float`**: a function of a kernel module that uses f64 anywhere (its result, a parameter, a
    local, any value it works out): a kernel is built with no floating point
    (`-mgeneral-regs-only`), and a freestanding build of a program with no f64 has none in its
    runtime either.
  - **`allocating`**: a `pub` or exported function of a kernel module that does not promise
    `noalloc`.
  - **`unbounded`**: a `pub` or exported function of a kernel module with no `steps` bound: a
    kernel's entry points must finish in bounded work. The bound is held on generated arguments
    where they can stand in, and on every call the tests make (see `contract`).
  - **`hardware`**: when `[kernel] hardware` is given, a function in any project file it does not
    list that calls a raw intrinsic itself (a load, store, atomic, `fence`, `pause` or port), so
    raw access stays in the few modules made for it. A layout's accessors and `raw_region` are
    not raw access: logic over layouts runs anywhere, and its tests make memory where they are.
  The lists name project files (patterns as in `[project] files`); a name that matches none, or a
  file not in the project, is an error.

Fix a finding with a test, for `contract` in the function or its contract, and for
`undocumented` with a doc; where that cannot be, write `allow untested "reason"` (or
`unreached`, `contract`, `undocumented`, `recursion`, `float`, `allocating`, `unbounded`, `hardware`) on its own
line before the `fn`. An allow of a kernel lint is stale, too, on a function the lint does not
apply to. The reason is required, an unknown
lint or a repeated allow is an error, and an allow that switches nothing off is reported as
stale. `verify --json` gives each file's `untested` functions, `unreached` branches,
`branches` (`total` and `taken`) and `contracts` (each function's status: `held` with the
cases `checked`, `excluded`, `overflowed` and `beyond`, `broken`, `stopped`, `outgrows`,
`exceeded` with the `test`, `call` and `bound`, `tested` with the `calls`, or `unchecked`); the review
sheet sums the branches.

**Mutation testing.** Coverage says what the tests run; `anvil mutate FILE` asks whether they
would notice it being wrong. Each **mutant** changes one thing in one function of FILE (a
function literal's belong to the function around it), in source order:

| Mutant | Change |
|---|---|
| operators | `+` and `-`, `*` to `/`, `/` to `*`, `%` to `/`, `==` and `!=`, `<` and `<=`, `>` and `>=`, `&&` and `\|\|`, `&` and `\|`, `<<` and `>>` |
| literals | an integer `n` to `n + 1`, `true` and `false` |
| `!`, `-`, `~` | left off |
| a call statement | left out |

A `panic(...)` statement is not mutated: it marks what must not happen, which needs no test, as
for `unreached`. An arm that cannot happen ends in one.

Each mutant is put in canonical layout, then the tests and goldens (every case too) of FILE and
of every project file whose program includes it are run in the interpreter; each run may take ten times the
steps the unchanged one took (or `--max-steps`), so a mutant that loops is noticed too. The
unchanged files must pass first. A mutant is **killed** when a test fails, a golden differs,
a run runs out of steps or an importer no longer compiles (the JSON's `by` says which), or,
when every run passes, a run takes more than its approved usage (and than it took unchanged):
what `verify` would report, so a mutant that only makes code slower is killed too (`by_usage`;
a file with no approved usage says so when something survives),
**invalid** when FILE no longer compiles, and otherwise it **survives**: a test is missing or
asserts too little. Any survivor fails the command. Only the runs that run the mutated statement run
again, as the others cannot notice; a survivor says whether any did (`reached` in the JSON), since
a statement nothing runs needs a test, and one that runs needs a test that looks.

A survivor also says where it differs from the original (`differs` in the JSON). Each test that
runs its statement runs once more on both, keeping every value a `let`, assignment, condition,
`match` and `return` computes, and the two are compared in order. Either they never differ (its
value was computed N times, always alike: no input the tests give tells them apart, so give one
that does or, if none can, allow it), or they first differ, in a test and a case with its inputs:
at a line, with both values, or where the two go on to different lines (a `||` that skips a call,
an `if` that now goes the other way), saying where each goes. Paths that part are looked at again
where they join. Then either nothing computed elsewhere differs (the difference was lost before
anything could see it, as a mask with more low bits than are read, or a check skipped whose
answer was the same), or it names the next value elsewhere that differs, or where the paths part
for good, which a test asserting on it would notice. A different value the mutated statement
returns is never lost: its caller is given it.

A sample fn is not mutated, nor a **test helper**: in a file with a `main` or `pub` items, a
function that is not `pub`, `main` or a method, that nothing the program runs uses, and that a
test or sample fn uses (an oracle, an assert helper); a mutant there changes what a test checks with, not what the program does. They
are listed (`test_helpers`). A function nothing uses at all is mutated, and its survivors say
that nothing runs it.

A value no path reads, as in `var s: i64 = 0;` when every branch then sets `s`, is not mutated: no
test could tell. A survivor in a variable's starting value says so, since the starting value of a
variable every input sets before reading it (which the compiler cannot see) is also beyond any test;
and a survivor in code whose runs have no approved usage yet says that approving it may kill it.

Sentinel numbers breed survivors: where `-1` means none and only `< 0` is tested, `-2` does as
well; an `Option` has no such neighbour. So do comparisons that answer -1, 0 or 1 when callers
read only the sign (`2` does as well as `1`), and `<` under a guard `if x != y` (where `<=` gives
the same): a function `less(a, b) -> bool` written as `if a < b { return true; } if b < a {
return false; }` leaves no such room. Some survivors change nothing a program can see, like
`<` for `<=` in a `min`, where both pick
the same value when the two are equal. Bit idioms make them too: in `x & (x - 1)` (drop the
lowest set bit), `x - 2` drops the same bit when bit 0 is never set; `x - (x & -x)` says the same
with nothing to spare. `allow mutants "reason"` before the function, before one
statement in it, or before a constant (tags compared only with each other), excuses the survivors there (each listed as
`allowed`), and is stale, which also fails, when none of those mutants survive. Before a statement,
`allow mutants at 25 "reason"` excuses only the mutants starting at that column (as `mutate` reports
a survivor, `file:line:column`), on any line of the statement, so the excuse is as wide as its
reason; one naming a column no mutant starts at is stale and lists the columns that would do. A
stale allow names the tests or goldens that killed its mutants, to judge whether the allow is wrong
or a test checks more than it means to (comparing a field no one reads, say).
A long reason of any `allow` goes on in strings on the lines after it, one level in, joined by a
space: `allow mutants "a sentinel: callers ask only whether it is"` then `"below 0"`. A stale allow says
how many of its mutants only usage killed (they change nothing but the steps taken, so its reason
may still hold, kept true by a test's approved steps). A survivor's values, when long, are shown around where the original's and the mutant's first
part, not cut off before it. A condition with no operator of its own (`if fold`, `while more(xs)`)
is negated, as an operator is swapped. Survivors are listed by kind, the likeliest test gaps first: those whose
value differed but that no test looked at, then those whose value never differed (an input no test
gives, or a placeholder overwritten before any read), then those no test reaches; `--json` gives
each one's `kind` and the counts in `survivor_kinds`. Mutation testing is not part of `verify`: it runs every test once per mutant.
The standard library's modules, which ship in the binary, are measured by their own tests. While it runs, `mutate` says on stderr how many
mutants it has and how long the unchanged runs took, and every 15 seconds how many are done and
about how long is left at the pace so far (a mutant is checked before it runs, and one that loops
runs to its step limit, so the unchanged runs alone do not say how long it takes). The mutants run
in an order shuffled by a fixed seed, so that pace is a fair sample of the file's, and the report
keeps source order.

`anvil-mcp` serves the same commands, except `watch` and `lsp`, as MCP tools over stdio (`type-at` is
`type_at`, `golden check` is `golden_check`), with the same arguments and the same JSON; a
failing check is a tool error. Over MCP, every run stops after 100,000,000 steps unless
`max_steps` says otherwise.

`anvil build --release` makes the executable a program ships as: slower to build (about a second,
against a fifth of one), faster to run (a third faster across the benchmark programs). It writes
the same lowered program the native backend compiles, before Cranelift optimizes it, as C, and
the C compiler the linker comes with already compiles it (MSVC's `cl /O2` on Windows, `cc -O2`
elsewhere), so nothing new needs installing. Every choice about what the program does is made
before either backend sees it, and the C pins down what C leaves open: integers wrap, shifts are
masked, floats are never fused into one rounding. A loop with no loop inside it, `for` or a `while`
counting up to a limit by a fixed step, also tests before it starts whether any array access whose
index is a straight line in its counter could fail (an index held in a `let` in the loop counts as
the line it holds, if nothing in the loop assigns it). So does an index that is a straight line in
a local the loop only steps by one, always the same way, at most once a round however the round
goes (`if later { j = j + 1; }`: a merge's place in a run, `keep`'s place to write): it is tested
where the local starts and as many steps on as there are rounds after the first, one more where a
step of it may come first in the round. In a `while` with a `continue`, which skips the counter's
step, the rounds do not bound the steps, so there it is checked as written. If none could, it runs without those checks,
which lets the C compiler vectorize it; if one could, it runs as written and stops at the same round
with the same message. A sum, difference or product also goes unchecked where what its operands can
be, from comparisons just passed, indices just checked, lengths, bytes and masks, shows it fits; a sum
that could overflow is still checked and still stops the program. A local given a number that was
surely a good index when it got it (checked before or cleared, and not only right of `||` or in
one branch) is 0 or more and below a length wherever it is read, at the top of a loop's next round too, and a
quotient or remainder is no larger than what it divides, whatever the divisor. `--asm` with `--release` gives the
C, which begins by saying which loops were cleared (by where each indexes its arrays), how many sums
were proved to fit, and each `+`, `-` or `*` in a loop that is still checked for overflow, by place: where
to look when a loop is slower than it should be.
`golden check --release`, `fuzz --release` and `compare --release` run release builds too.

`anvil build --release --freestanding -o DIR` is for programs with no operating system or C library
beneath them: a kernel, firmware, anything that embeds the program and gives it what it needs. It
compiles nothing. It writes the release build's C (`program.c`, its prelude including no C library
header), the runtime as source (`anvil_core.c`, `anvil_free.c`, `anvil_platform.h`, `anvil_hw.h`),
`anvil_embed.h`, which declares the hooks the embedder defines (memory, output, the end of the
program, the calling core's runtime state, the clock for a program that reads it, and I/O ports for
one that uses them) and the functions it calls (`anvil_run_main` among them), the program's own C
files under `c/`, and `build.json`: the C files
to compile, the hooks needed, and the C flags the generated code's meaning depends on (wrapping
integers, no type-based alias assumptions, no fused multiply-adds) or that keep it from calling a C
library (no stack protector). A freestanding build has no
command line (`args`), environment variables (`env`), standard input (`read_line`, `read_stdin`) or
file system (`read_file`, `read_bytes`, `write_file`, `write_bytes`, `list_dir`): each use in main,
an export, or a function they reach is error E0807, where it is, and nothing is written. Tests, and
functions only tests reach, are not in the build. A use in a generic function is reported in its
body with a note naming the instance and where it is used. `anvil check --freestanding` reports the
same without building. Floats as text are in every build, with the same digits: the runtime works
them out itself, exactly, with no C library.

With `--target TRIPLE` (`x86_64-unknown-none-elf`), the freestanding build is also compiled and
linked: every C and assembly file with the C compiler in `CC` (default `clang`, given
`--target=TRIPLE`; a gcc must itself build for that machine), the required flags, not
position-independent (`-fno-pic -fno-pie`), and the flags `--cflags` adds (`"-mcmodel=kernel
-mno-red-zone -mgeneral-regs-only"` for a kernel); then the objects with the linker in `LD` (default
`ld.lld`, else `ld`) into one relocatable object, `program.o`, for the embedder's own link. With
`--link SCRIPT` they are linked by that linker script, static and with no C library, into a final
ELF, `program.elf`; the embedder's hooks and entry code are then among the program's extern files.
The result names the file, the tools and the symbols still undefined (in `program.o`, the hooks).
`parallel_map` runs its elements in order on the calling core, with the same result.

`golden check --freestanding` and `fuzz --freestanding` hold freestanding builds to the other
backends: each program is built freestanding and linked with the host embedding the compiler carries
(`anvil_embed_host.c`, an embedding on the C library that is also an example of one), which runs a
checked run as a hosted build does: the leak check, the virtual clock, and running out of stack as
the same panic. A program that needs what a freestanding build lacks is listed as skipped, with what
it lacks, and counted; it is never passed.

The interpreter and the native compiler must agree exactly: same stdout, same panic message,
same exit code, and the release backend with them. `anvil fuzz` checks it on random well-typed programs (seed N always makes the
same program); a program on which they differ is saved to `out/fuzz/<seed>.anv`. The one known difference: the interpreter panics past 10,000 nested calls,
while native code recurses until its 64 MiB stack runs out.
