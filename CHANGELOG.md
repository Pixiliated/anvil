# Changelog

Each version is one roadmap milestone (docs/ROADMAP.md); docs/DECISIONS.md says why things are
the way they are.

## 0.115.0
- `verify` holds every call its tests make of a function with a `steps` or `allocs` bound to the
  bound, so functions over memory and devices, which generated arguments cannot check, have their
  bounds checked by their tests (`tested` in `verify --json`). A call over its bound is a
  `contract` finding naming the test, the call and its arguments; the tests' counts do not change.
- Kernel lint `unbounded`: a pub or exported function of a kernel module with no `steps` bound.

## 0.114.0
- Owned parameters: `fn step(var s: State) -> State noalloc` takes `s` handed over, unshared (the
  call copies in the caller what is shared), so `s.items[i] = v` writes in place, and noalloc code
  may do it: the compiler proves, after moves, that each such write and each hand-over to another
  var parameter copies nothing, or reports E0333. New errors E0342 (a parameter that cannot be var)
  and E0343 (a function with var parameters used as a value).

## 0.113.0
- Kernel lints in `anvil verify`, for a project whose anvil.toml has `[kernel] files` (and,
  optionally, `[kernel] hardware`): `recursion` (a kernel function that can call itself, with the
  chain of calls), `float` (one that uses f64), `allocating` (a pub or exported one without
  `noalloc`) and `hardware` (a raw intrinsic in a file the hardware list leaves out). Each is
  allowed per function with a reason; a stale allow is a finding.

## 0.112.0
- Assembly: an extern's file may be `.S` or `.s`. Freestanding builds ship it (build.json's
  `asm_files`); in `run`, tests and hosted builds a call of it panics, the same on every backend.
- `anvil build --release --freestanding --target TRIPLE` also compiles the build (clang, or `CC`)
  and links it (ld.lld or ld, or `LD`) into one relocatable `program.o`, listing what is left
  undefined; `--link SCRIPT` links a final static ELF instead, and `--cflags` adds flags such as
  `-mcmodel=kernel -mno-red-zone -mgeneral-regs-only`.
- A freestanding build of a program with no f64 has no floating point in its runtime
  (ANVIL_NO_FLOATS), so it compiles with `-mgeneral-regs-only`.

## 0.111.0
- Layouts: `layout Desc { addr: 64 at 0, len: 32 at 8 }` names fields of raw memory, read and
  written through `Desc.len(at)` and `Desc.set_len(at: a, value: v)` (the loads and stores of
  `hw`), with `Desc.size()`; `bits Pte { present: 1 at 0, frame: 40 at 12 }` names fields of an
  i64, through the pure `Pte.frame(e)` and `Pte.with_frame(word: e, value: f)`. Both can be `pub`
  and imported. New errors: E0418 (a field that cannot be: its width, its offset, or an overlap)
  and E0419 (no such field).

## 0.110.0
- Hardware intrinsics, for kernels and drivers: `load8` to `load64` and `store8` to `store64`
  (volatile, little-endian), `atomic_load`, `atomic_store`, `cas`, `fetch_add`, `fence`, `pause`,
  `port_in8` to `port_in32` and `port_out8` to `port_out32`, and `raw_region` for raw memory to work
  on. They need the new effect `hw`; a `sealed fn` uses it without passing it to its callers, and
  `verify` and `review` list every sealed function. The interpreter runs them on simulated memory
  (any address outside a region is a panic) and ports; release builds write them inline;
  freestanding builds reach ports through two new hooks.
- New errors: E0335 (a sealed function that touches no hardware), E0336 (one that declares hw).

## 0.109.0
- Floats as text with no C library: printing an f64 (the fewest digits that read back as it), `fixed`
  (ties to even, by the exact value) and `parse_f64` (correctly rounded) are worked out exactly in
  the runtime itself, the same in every build, so freestanding builds have them too: 233 of the 254
  corpus programs now build freestanding and match their goldens, from 198. Quicker everywhere:
  printing and parsing a double takes a fifth of the time it did through `snprintf` and `strtod`.
- tests/programs/float_text.anv holds every backend to the interpreter on doubles of every kind and
  on the halfway points between neighbouring doubles.
- Fixed: `anvil hot` called the time spent copying arrays "the C library" on Linux.

## 0.108.0
- Freestanding builds, for kernels, firmware and anything else with no operating system or C
  library beneath it: `anvil build --release --freestanding -o DIR` writes the program's C, the
  runtime as source (anvil_core.c, anvil_free.c, anvil_platform.h), anvil_embed.h and build.json
  (the C files, the hooks the embedder defines, the exports, and the C flags the code needs). The
  runtime asks the outside world for memory, output, the end of the program, the calling core's
  state and, for a program that reads it, the clock; each core has a context of its own. Panics
  write their message in pieces and allocate nothing. The hosted runtime is now anvil_core.c and
  anvil_host.c, and behaves as before.
- `export fn` in the root file: C and assembly call it by its own name in a freestanding build (a
  kernel's system-call and interrupt entries), even before main; elsewhere it is an ordinary
  function. E0804 (a type C cannot pass), E0805 (outside the root, generic, a method), E0806 (a name
  that cannot be its C symbol).
- E0807, at each use, for what a freestanding build lacks: `args`, `env`, standard input, files, and
  (until v0.109) an f64 as text. `anvil check --freestanding` reports it without building. Only what
  main and the exports reach counts, and only that is built.
- `golden check --freestanding` and `fuzz --freestanding` hold freestanding builds to the other
  backends through a host embedding the compiler carries (runtime/anvil_embed_host.c): 198 of the
  253 corpus programs match their goldens, on Windows and on Linux; the rest are listed as skipped,
  with what they lack. Linked with no C library on Linux x86-64, only the hooks are undefined and
  the program runs (a test, on CI's Linux).
- Fixed: on Linux and macOS a release build of a runaway recursion like `return 1 + f(n + 1)` ran
  for hours instead of running out of stack: the copy its summing loop gives up to now recurses for
  real, and a loop with no bound on its arguments gives up after 2^20 rounds. Fibonacci is as fast
  as before.
- Fixed: the hosted runtime did not build with gcc 13 (a function with no `return`).

## 0.107.0
- Enums and what leaves in the Anvil bodies (selfhost/bodies.anv): variants built (`Shape.Circle(r:
  1.0)`, `Color.Red`, FileError's), `match` with arms of several variants, patterns that bind fields
  (the only field under any name, `field: _`, fixes for fields left out, out of order, unknown or
  listed twice), every variant handled (E0400, the missing arms as the fix), a name bound alike in
  each variant of an arm, `let ... else` and `x = ... else` (whose `else` must leave, a Result's
  error named), `?` as the value of a let, an assignment or a return, and taking parts (`let (a, b)`,
  `(a, b) = ...`, `for (a, b) in ...`), building the IR the compiler builds, every error with its
  notes and fixes. Function literals, generics, interfaces, externs and sample functions are left to
  the next layers. Compared with the compiler on every program of the repository (339 reach their
  bodies, from 251, selfhost/bodies.anv among them) and 800 generated programs of three files
  (722 reach them, with each of fifty errors), natively and interpreted; the 77 deliberate
  breaks of this layer are all caught.
- Quicker: text compared with a literal, in native and release builds, is read where it is held
  with no count of its own and compared by its length and then its bytes a word at a time, with no
  call (a literal up to 32 bytes); `==` of two texts asks the runtime whether they are equal, not
  which comes first. A dispatch on a node's kind runs 3.85x as fast; the Anvil bodies 1.19x as fast,
  from 1.36x to 1.16x the compiler's time.

## 0.106.0
- Methods and built-in functions in the Anvil bodies (selfhost/bodies.anv): calls of every built-in
  (`print` and its kin, `assert` split at its `&&`s with each comparison's sides kept, `sqrt` with
  its units, `abs`, `to_i64` and the rest, files, `args`, `env`, the clock and random numbers), the
  constructors `Some`, `None`, `Ok` and `Err` typed by what is expected, the built-in methods of
  numbers, text, bytes, arrays and maps (those that change a value in place need it as a place:
  `push`, `pop`, `truncate`, `set`, `get_or_set`, `remove`), and methods of the program's structs
  (private ones from another module told, signatures, effects, `noalloc`), building the IR the
  compiler builds, every error with its notes and fixes. Enums, `match`, `?`, `let ... else`,
  taking parts, function literals and generics are still left to the next layers. Compared with the
  compiler on every program of the repository (251 reach their bodies, from 54) and 800 generated
  programs of three files (762 reach them, with each of forty-four errors), natively and
  interpreted; the 57 deliberate breaks of this layer are all caught.
- Fixed: `print()` with no arguments crashed the checker (it offered to join the arguments into one
  string, and there were none); it is E0303 as for any other count.
- Fixed: a long chain of operators overflowed the stack of `anvil` (300 `||` in one expression; 30
  in a debug build, which bodies.anv's built-in tables reached): checking and lowering go one call
  deeper for each level, and the command's work now runs on a thread with a deep stack, as the
  interpreter's did; anvil-mcp too.
- Quicker: declare.anv takes a table out of the checker before adding a name to it, and reads the rest of a result before keeping its checker, so the tables of names and signatures grow in place instead of being copied whole for each function declared: about 11x fewer bytes copied while checking bodies, and about 4% faster, within this machine's noise. The Anvil bodies take about 1.6x the compiler's time on 789 programs of one file that use methods and built-ins (325 ms against 203 ms, best of 10 rounds, the two taken in turn).

## 0.105.0
- The bodies of functions written in Anvil (selfhost/bodies.anv), the first layer of them: after a
  module's declarations it checks the body of each function and method, and the root's tests, as
  `anvil check` does, and builds the same IR: every statement and expression typed, each local
  numbered, the blocks counted for coverage, and every error with its notes and fixes. It covers
  `let` and `var`, assignments to locals, fields and elements, `if`, `while`, ranges (counting down
  too) and loops over arrays, `return`, `break` and `continue`; literals, names, constants and
  functions as values, fields, indexing, slices, arrays, maps, tuples, interpolation, every
  operator with units, `if` values, struct literals, and calls of declared functions and of local
  function values with their argument rules and fixes; effects, `noalloc` and contracts, unused
  locals, variables, constants and imports, main's signature, tests and their inputs. Methods,
  built-ins, enums, `match`, `?`, `let ... else`, taking parts, function literals and generics are
  left to the next layers: a program with one says which and where. Compared with the compiler on
  every program of the repository (54 reach their bodies) and 800 generated programs of three
  files (747 reach them, with each of forty errors), natively and interpreted; the 77
  deliberate breaks kept (77 new) are all caught.
- anvil_front: `body_program` and `check::body_modules` check a program up to the end of its
  bodies, as `analyze_with` does before layout and moves, and give the errors, each function with
  its FuncId, the root's tests and main, and the branches; `analyze_modules` shares the walk.
- Quicker: the Anvil bodies keep each IR node's number as a number until it is printed, the
  built-in names as a set and the standard library's functions as a map made once, a `uses`
  clause's places as numbers, and a test's inputs in a function of their own (it had grown past
  MSVC's size for optimizing): 1.26x as fast, 1.44x the compiler's time (was 1.82x; 772 programs
  of one file, best of 30 rounds, the three taken in turn).

## 0.104.0
- Generic items and interfaces in the declarations written in Anvil (selfhost/declare.anv), so it
  now covers every declaration `anvil check` reads before the bodies: interfaces and their
  methods (`Self` the type), generic structs, enums, functions and methods with their type
  parameters and constraints (ordered, text, key and interfaces), each generic type instantiated
  for the types it is given as the compiler does it (its instances made, filled once its shape is
  known, without end reported), constraints checked at each use, interfaces met or not (a method
  missing, of another signature, of type parameters of its own), and what pub generics show.
  Each module's lines now list its generics, its interfaces and the instances its declarations
  asked for. Compared with the compiler byte for byte on the 416 programs of the repository that
  reach their declarations and 800 generated programs of three files; the 70 deliberate breaks
  kept (37 new) are all caught.
- Checking: an interface constraint met by a type of the module with a method declared after the
  field or signature that needs it was an error (`Circle has no method area`), and one of an
  interface of the same module was never checked in declarations (a `Shown[Tag]` whose `Tag.name`
  returned the wrong type passed). Such checks now wait until the module's methods are recorded
  and its interfaces resolved (`Checker::declaring`). A type parameter passed where an interface
  is needed, without that interface, made the compiler panic; it is E0701, with the interface to
  add. A generic that instantiates itself with arguments of twice the size (`f[(T, T)]`) hung the
  compiler, the depth limit of 32 letting types and names of 2^32 parts through; type arguments
  holding more than 256 types are now E0704 too.
- Release builds: a function's results that are always one of its parameters as it came are
  taken out of its calls, the caller keeping the argument it passed, and then the parameters it no
  longer reads (passthrough.rs): a method updating one field of a struct of 36 words takes and
  gives back that field. Then what can never run is taken out of the C (blocks after a `return`,
  releases of locals known to be null, values nothing reads; tidy.rs), which halves the C of a
  large program: MSVC stops optimizing a function past a size (warning C4883), and the checker's
  `declare_types` had grown past it, every call probing a stack frame of 176 KB (1.4 KB now). The
  declarations in Anvil run 1.49x as fast (1.44x the compiler's time, was 2.1x), and a release
  build of them takes 2 minutes instead of 10.

## 0.103.0
- What `anvil check` does with a program's declarations, written in Anvil (selfhost/declare.anv):
  each module, in the order it is checked, brings in the names it imports (twice, missing with the
  nearest name, private) and declares its units and aliases, structs, enums, functions, methods
  and constants, with every type they name resolved (unknown types and units, wrong type
  arguments, keys that cannot key a map, effects), types that hold themselves, built-in names and
  names declared twice, methods of no type of the module, constants worked out from literals,
  other constants and operators (overflow, mixed units, the wrong type with its fix, an allow
  without a reason), and what pub items show. Compared with the compiler byte for byte, each
  error with its notes and every fix's edits and each item as its declaration resolved it, on the
  358 programs of the repository that reach their declarations and 600 generated programs of three
  files. Generic items and interfaces are the next layer.
- Release builds: a local is set to null with the same zero everywhere, a block after `return`,
  `break` or `continue` holds every local as that zero, and the end of a function reads only the
  words of a local that hold references. In a function of many struct locals and early returns,
  a join no longer passes every local along: the declarations in Anvil run 2.3x as fast (the
  checker's `resolve` from 66,864 lines of C to 33,142), and the benchmarks and the selfhost lexer,
  parser and formatter are unchanged.
- `anvil_front::declare_program` checks a program's declarations and stops where checking bodies
  starts, giving what each module declares; the checker's pass over a module is split there.
- selfhost/timing.anv times the declarations too.

## 0.102.0
- What `anvil check` does before it checks types, written in Anvil (selfhost/check.anv): reading
  the program's files and every module they import, depth first, with missing modules (E0601),
  the standard library's, import cycles (E0605) and the order to check them in; the examples in
  the docs of functions (E0100); and every error written as `anvil check` writes it, with its
  line, caret, notes, fixes and how many more say the same. Compared with the compiler byte for
  byte on every program of the repository and 800 generated programs of up to five files.
- The selfhost lexer and parser give a doc example's tokens and expression; their notes can name a
  place.
- `anvil_front::read_program` reads a program as checking does and stops where checking would
  start; `anvil_ops::errors_text` is the text `anvil check` writes for a list of errors.
- The selfhost files each check on their own (two had imports only their own check reports).

## 0.101.0
- Anvil's formatter written in Anvil (selfhost/formatter.anv, on the self-hosted parser): every
  layout, every E0110 and E0111, compared with the compiler's byte for byte on the repository and
  4,000 texts. Built for release, it formats the repository in the compiler's time (231 ms
  against 234); the Anvil parser takes 1.05x the compiler's, the lexer 1.18x.
- Release builds of programs of many structs build about 4x as fast: a `let`'s first store in no
  loop releases nothing; `?` moves its value out of its hidden local instead of copying it, and
  that local is not released at the end; no small-argument copy of a function whose code is large
  for the checks it would leave out; the C compiler takes eight threads. The lexer and parser
  written in Anvil: 26.5 MB of C to 9.4 MB, 12 minutes to 3; with the formatter as well, 68 s on
  a quieter machine.
- Retaining or releasing a literal's text (static, never freed) makes no call.

## 0.100.0
- A release build leaves out the overflow check of `r * k` and `r * k + c` once `h * w` has been
  worked out unconditionally, all 0 or more, `r` at most `h` and `k` at most `w`, and for the sum
  `r` below `h` and `c` below `w` (or `k` below `w` and `c` below `h`): grid places such as `r *
  side + c` inside a grid of `side * side` cells. `<` and `>` between locals, and a range loop's
  counter against its end, give the belows. Shortest routes through a grid 1.11x as fast, 1.08x
  Rust's time.
- The C a release build writes notes how many operators were left unchecked below a product.

## 0.99.0
- A release build leaves out the bounds check of `xs[l + j]` once a test that changes nothing has
  shown `l + c < n` (`n` the length, or a local given it) with `j` at most `c` and `l + j` not
  below 0, or a check of the same index passed; what is known follows `m = l + b`, `m = a * l + b`
  (above `l`), counted steps and both branches of an `if`. An element read as a value counts what
  is known of its array, as one borrowed did.
- std.heap's `remove_least` walks the emptied place down to the bottom by the lesser child and
  lifts the last value back up from there, one comparison a level. Shortest routes through a
  grid 1.11x as fast, 1.13x Rust's time.
- The C a release build writes notes how many bounds checks a test against the length left out.

## 0.98.0
- A float loop that runs two rounds at once runs eight while eight are left, as four pairs, each
  statement's four worked out before any is stored. A matrix multiplication 1.3x as fast, 0.86x
  Rust's time.
- `x % d == 0` and `!= 0` with a constant `d` (not 0, 1, -1 or the least i64) take a multiply and
  a comparison, no division. A pipeline that keeps `v % 7 != 0` 1.06x as fast, 1.15x Rust's time.
- A push that is its loop's only use of its array, made ready before the loop, writes at a length
  kept as it goes once a test before the loop finds the array owned once with room for every
  round, so no round waits on the length stored by the one before.
- The C a release build writes notes how many pushes keep the length and how many multiples are
  tested with no division.

## 0.97.0
- A loop's index that is a local stepped by one, always the same way and at most once a round
  (`if later { j = j + 1; }`), is cleared by the test before the loop: where the local starts,
  and as many steps on as there are rounds after the first, one more where a step may come first
  in the round. A `while` with a `continue` that skips its count is not cleared this way. A
  merge's places in its two runs, and `keep`'s place to write, are cleared now.
- A local given as a cleared index is 0 or more after it, as after a check: a merge's step back
  (`ib - 1`) needs no overflow test, which had turned the step into a branch.
- `if c { n = n - k; }` takes `c ? k : 0` with no branch, as `n + k` already did.
- `sort_by` sorts more than 16 elements in runs of 4 with no branch, neighbours swapped where
  the second is strictly before the first (stable), where it sorted runs of 16 by insertion,
  which mispredicts about once an element. Records 1.2x as fast, 0.92x Rust's time.

## 0.96.0
- A line split on one byte into a local that only reads its fields (`line.split(",")`) is
  split in one pass, the places of up to 16 separators kept as they are found; it found each
  field twice with `memchr`, which costs more than a field is long. The text the fields lie in is
  given its count for all of them in one step. More separators than 16 go the general way.
- An array released drops a count of each element still held elsewhere (a line's fields, the
  text they lie in) without a call.
- Until a program starts a thread, every object it makes and frees comes from one pool found
  without a thread-local read (three dependent loads an object). Comma-separated numbers 1.2x
  as fast, 1.2x C++'s time, where they were 1.5x.

## 0.95.0
- A pure function of numbers and flags that returns a part plus a call of itself makes that call
  the next round of a loop and keeps the sum of the parts: one call a round where there were two
  (Fibonacci), and none for a chain (`return d + digits(n / 10);`). The sum is checked as it
  grows: while every running sum is 0 or more, every sum the calls as written would make fits
  and the total is the same. Otherwise the call is worked out again as written, which gives its
  value, or its overflow panic at the same `+`. Tests that only return, before the first such
  call, are tested again at the top of the loop, so the C compiler lays it out tested at its end.
  Fibonacci 1.5x as fast, 1.1x-1.3x Rust's time. The release C lists the functions that do it.
- v0.84 built this loop in C and found it no faster under MSVC. Measured again: as fast as Rust's
  when the loop is entered at its top, but only 1.1x as fast as two calls when entered past its
  first test, where MSVC writes out the first round again, tested at the loop's top.

## 0.94.0
- `std.list.sort_by` merges two runs of the same length from both ends at once: the smallest
  forward, the largest back, `width` steps each. The two halves wait on nothing of each other's,
  so the processor overlaps them. For a comparison that orders, the ends meet where the first
  run's elements end and the result is the same; where they do not, the pair merges forward
  again, so every element still comes out once. Records on an idle core 1.13x as fast, 1.17x
  Rust's time; with the machine busy, no faster.
- v0.93 measured this merge as no faster, on a machine 62-97% busy, where the core's other
  thread took the room the second half needs; on an idle core and on a core with no second
  thread it is faster.

## 0.93.0
- A local given a number that was surely a good index of an array when it got it is 0 or more
  and below a length: arithmetic on it needs no overflow check, at the top of its loop's next
  round too. When an `if` or `while` test holds, both sides of its `&&` ran. A quotient or a
  remainder is no larger than what it divides, whatever the divisor. A heap's sink keeps no
  overflow check, nor a grid's neighbours of a checked place: Dijkstra 1.12x as fast,
  1.19x Rust's time.
- Measured and not taken: a sort's merge from both ends at once (two independent steps a round,
  as Rust's): no faster here, each round's work, not its wait, being what costs.

## 0.92.0
- A `let` worked out once may sit in a loop inside a written-out loop and read that inner loop's
  variable: it is worked out once for each of its constants, and the outer copies share it. The
  Game of Life 1.37x as fast again, 0.78x Rust's time.
- Measured and not taken: the release C compiled by clang-cl (LLVM 23) instead of MSVC. Faster
  on some programs (the Game of Life before this change, comma-separated numbers, the pipeline),
  slower on others (binary trees, records, n-body, the map of numbers), about even over the
  sixteen, and no faster on recursive Fibonacci: the checked sums stop LLVM's loop there too.
- matmul's lost ground against its approved ratio is the busy machine: built by v0.85 and by
  v0.91 it runs within 4%.

## 0.91.0
- In a loop over constants written out once for each, a `let` whose division or remainder reads
  only what the loop leaves alone is worked out by the first copy to reach it and taken by the
  others, so a panic comes where it did: the Game of Life 1.36x as fast, 1.1x Rust's time. The
  release build's C says how many (`lets worked out once for a written-out loop`).
- Probes of breadth-first search, three-way recursion, text-keyed counting and bit work: all as
  fast as Rust's or faster, so no change for them.

## 0.90.0
- A loop over an array literal of constants goes over one static array; over at most four with a
  short body, the body is written out once for each constant.
- A `for` loop that leaves with `return` or `break` has its bounds tested once, before it: the
  drops on the way out no longer count as changing what it indexes.
- A sixteenth benchmark, `bench/life` (the Game of Life on nested arrays) in five languages: 1.31x
  Rust's time, 0.81x C++'s, 0.41x Java's, 0.05x Python's. Not approved: other programs kept this
  machine busy.

## 0.89.0
- `&&` and `||` whose right side only compares numbers and flags at hand are worked out whole,
  with no branch; so is `<` (and `<=`, `>`, `>=`) on tuples of numbers.
- `std.list.sort_by`: runs of 16 by insertion, then merges between two arrays, within blocks of
  4096 first; no branch on the comparison while merging. 3.2x as fast on 2 million records.
- Two more benchmarks in five languages: `bench/records` (a sort by a comparison: 1.22x Rust's
  time, 0.78x C++'s, 0.13x Java's, 0.02x Python's) and `bench/routes` (Dijkstra with
  `std.heap`: 1.21x Rust's, 0.80x C++'s, 0.29x Java's, 0.05x Python's). Not approved: other
  programs kept this machine busy.

## 0.88.0
- Known literals: a function literal handed to a function that calls that parameter (or hands it
  on to one that does) goes to a copy of the function that calls the literal's code directly, so
  the C compiler inlines it.
- `if c { n = n + k; }` alone in its branch adds `c ? k : 0` with no branch.
- Room before a push loop is made for `[]` and shared arrays too (since 0.86 `[]` got none, and
  such arrays grew by doubling).
- `std.list.keep` works in place on an array handed over at its last use.
- A thirteenth benchmark, `bench/pipeline`: `map`, `keep`, `fold` and `count` with closures, 2.6x
  as fast as in 0.87; 1.22x Rust's time, 0.95x C++'s, 0.16x Java's, 0.02x Python's. Not approved:
  other programs kept this machine busy.

## 0.87.0
- Line views: `for line in text.split(sep)` whose line is only measured by `len`, parsed by
  `parse_i64` or split into a split view makes no line, and the fields' views are of the text
  itself, found without reading past the line (comma-separated numbers 1.05x as fast, build
  against build).
- No ratios approved again: other programs kept this machine busy; v0.85's stand.

## 0.86.0
- A split only indexed, its pieces only parsed or measured, keeps where they lie (text, from, to)
  instead of making each piece: comma-separated numbers 1.09x as fast, build against build.
- `parse_i64`, `parse_f64` and `trim` borrow their text.
- No ratios approved again: other programs kept this machine fully busy (C++ parses the numbers in
  0.65x Anvil's time either way, within what the load moves).

## 0.85.0
- `[]` is one static empty array of its type natively, never made or freed, and copied before any
  write: binary trees 1.58x as fast, from 1.37x Java's time to 0.90x (0.48x Rust's).
- Numbers are written into text eight digits a step (1.23x as fast).
- Over the twelve, Anvil takes 0.94x Rust's time, 0.75x C++'s, 0.44x Java's and 0.03x Python's,
  approved again with `--busy` (background work kept part of this machine busy; each benchmark's
  runs moved 2-10%).

## 0.84.0
- An element of an array a local holds, passed to a function that only reads it, takes no count
  of its own when no argument changes anything (binary trees 1.06x to 1.16x as fast).
- `bench` says when other programs kept more than a fifth of the machine working just before a
  benchmark was timed, and `bench approve` refuses then unless given `--busy` (also an MCP
  argument); `ANVIL_BUSY` stands in for the share seen. The ratios approved for v0.83 stand: this
  machine stayed busy.

## 0.83.0
- `bench/` has three more programs in all five languages: binary trees (allocation and recursion),
  Fibonacci by plain recursion (calls), and comma-separated numbers written and parsed (text).
  Over the twelve, Anvil takes 0.99x Rust's time, 0.77x C++'s, 0.45x Java's and 0.03x Python's;
  of the new ones, binary trees 0.77x Rust's, the numbers 0.99x (from 1.35x), Fibonacci 1.71x
  (from 2.0x).
- A call whose `i64` arguments are known small where it is made calls the small-argument version
  itself; an `if` whose test came out false says so to what follows.
- `for piece in text.split(sep)` with a literal separator makes each piece as its round starts.
- Numbers are written into text two digits at a time; `parse_i64` tests for overflow only past 18
  digits.

## 0.82.0
- Over the nine programs in `bench/`, Anvil takes 0.93x Rust's time (it was 0.97x), 0.75x C++'s
  (0.77x), 0.36x Java's and 0.03x Python's. The spectral norm went from 1.33x C++'s time to 0.99x.
- A `for` loop calling a function with a small-argument version, its `i64` arguments straight
  lines in the counter, tests before it starts that every round's are small and then calls that
  version itself.
- A map lookup of the key after the one last found takes no search: walking `m.keys()` and looking
  each up is 1.6x as fast.

## 0.81.0
- Anvil is faster than Rust over the nine programs in `bench/`: 0.97x Rust's time (it was 1.06x),
  0.77x C++'s, 0.34x Java's and 0.03x Python's. Sorting went from 1.32x Rust's time to 0.85x,
  the sieve from 1.13x to even, Mandelbrot from 1.06x to 0.99x, word counts from 1.29x to
  1.11x-1.24x (it moves that much from run to run).
- Compiled code appends onto text in place itself while it has room, a borrowed piece (an
  element of a held array, a local, a literal) with no reference count.
- A `for` loop that surely pushes onto an array once a round gives it room for every round first.
- `&&`, `||` and `!` in `if` and `while` tests compile to jumps, with no truth value in between.
- `filled` of numbers or flags is made at once; a large array of zeros comes from zeroed memory.
- `sorted()` on numbers sorts by the top byte first, then each bucket in cache; `i64`s need no
  pass to flip their sign.
- Maps keep their tables at most three quarters full (half before), and put text keys in order by
  their first eight bytes first.
- `anvil hot` names the new runtime work: the sort's passes as sorting, reserving room as objects.

## 0.80.0
- `anvil bench` and `anvil bench approve`: each `[[bench]]` program in anvil.toml, built for
  release, timed against its versions in Rust, C++, Python and Java beside it, which must print
  the same; the ratios approved in golden/FILE.bench, and a later run that loses ground fails.
  Also an MCP tool each.
- `bench/`: nine programs in all five languages (n-body, spectral norm, pancake flips, Mandelbrot,
  a sieve, sorting, word counts, a map of numbers, matrix multiplication). Anvil went from 1.52x
  Rust's time to 1.06x, 1.20x C++'s to 0.84x, 0.59x Java's to 0.43x and 0.04x Python's to 0.03x.
- `[bool]` holds a byte an element natively (it held eight).
- `sorted()` takes arrays of tuples and of arrays (with no `f64` inside), ordered as `<` orders
  them; natively a merge sort with a generated comparison.
- `sorted()` on numbers is a radix sort by their bits, in place when the array is not shared.
- Release builds: a small `i64` function gets a version for small arguments with its overflow
  checks proved away, chosen per call and inlined; float loops of element-wise arithmetic run
  two elements at a time.
- Fixed: `parallel_map` workers reading the keys of a shared map that was not in key order could
  sort it at once and corrupt the heap (seen as a crash in about 1 run in 30).

## 0.79.0
- Tuples are map keys and set members, ordered part by part: `Map[(i64, str), i64]`. A part that
  is no key is named in E0408.
- `sorted()` takes `[bytes]`; the std.set note says bytes and tuples are members too.
- A map key written as a slice, `m.get_or_set(key: data[a..b], ...)`, is looked up without
  making it, natively; `set` makes the key only when it inserts one.
- `parallel_map` workers write no shared count where they can: a closure borrows the values it
  captured and only reads, a field of a local goes to a parameter the callee only reads with no
  count, and a number's last read no longer stops that. The per-element check of the runtime takes
  no lock. Round eighteen's pattern: 4.3 s of processor time on 12 workers to 0.45 s.
- `usage` says whether growth is a cost per run or grows with the input, from the smallest and
  largest runs that grew; `verify`'s finding says it too, and the JSON has `scaling`.
- `anvil fmt` lays out a function that returns a function type (`-> (fn(i64) -> i64)`) instead of
  calling it a formatter bug (E0111), so such a program can run.

## 0.78.0
- Proving ground, eighteenth round: rolling statistics, nearest words, and `--min`, `--max` and
  `--where` for round seventeen's tally, built by fresh agents from the specification (137/137,
  138/138 and 201/201 hidden tests; 0.41x to 2.40x Rust's time).
- `for (a, b) in pairs` takes each element of an array of tuples apart; parts that do not match
  are one error, not unused names as well.
- A name declared twice is one error: its later uses no longer add type errors of their own.
- E0202's note for a parameter named like a function reads as one sentence.
- `std.list.sort_order(keys)`: the indices that sort an `[i64]`, ties by index, by a radix sort.
- `measure` gives each run's processor time (`cpu ms`) beside its wall clock.
- `mutate` runs its mutants in a shuffled (fixed) order, so its time left is a fair estimate; the
  report keeps source order.
- The specification says how a call whose one argument is a struct literal is laid out, and that
  a value captured by `parallel_map` and passed to a call costs every worker a shared count.

## 0.77.0
- What round seventeen asked for and did not get in v0.76.
- Arrays of ordered values are ordered, element by element as text is byte by byte, a shorter
  array that starts a longer one first: a `[str]` of column values is a `sort_by_key` key or what a
  `Heap` holds, and `[T]` meets `ordered` when `T` does.
- A golden case's input may bound its steps by another run's: `steps-at-most: 2 x plain`.
  `golden check` and `verify` fail when a run takes more, with both counts.
- The `contract` lint makes a function's arguments together when a sample fn returns the tuple of
  its parameters' types, so parameters that must agree (jobs that index into a text) are made
  agreeing and the contract is checked.

## 0.76.0
- Proving ground, seventeenth round: a job scheduler, totals by group, and `via` questions and
  `--avoid` for round sixteen's routes, built by fresh agents from the specification (143/143,
  150/150 and 159/159 hidden tests; 0.41x to 1.06x Rust's time).
- An unknown escape before a character of more than one byte (`"\é"`) is an error, not a crash of
  every command.
- `let (a, b): (A, B) = value else { ... };` takes apart the tuple an Option or a Result holds.
- A function with an unknown name (a missing import) no longer also calls the names under it
  unused or never reassigned (E0340, E0341), with a fix that would have been wrong.
- A golden keeps stderr byte for byte: a line that is not UTF-8 is written `stderr-bytes:` in hex.
  A golden approved before with such a line differs once, and is approved again after a look.
- While a program's golden differs, `usage` leaves its golden cases unmeasured instead of calling
  each one gone.
- `golden add` writes an empty argument as `arg-quoted: ""`.
- `mutate` no longer promises a time before it starts; every 15 seconds it says about how long is
  left at the pace so far. A mutant an allow on another constant lets survive names that allow.
- A usage finding over many runs names the run that grew most, and the one that grew most by share
  when that is another.
- `hot` says how much of its run the program was on a processor.

## 0.75.0
- What round sixteen asked for and did not get in v0.74.
- Tuples: `(A, B)` values and types, parts read and changed by place (`t.0`), taken apart by
  `let (a, b): (A, B) = ...`, assigned together by `(a, b) = ...`, and ordered part by part when
  every part is ordered. A function gives several results by returning one, in registers, as a
  struct is passed.
- `std.heap`: `Heap[T: ordered]`, least first, with `add`, `least`, `remove_least`, `len` and
  `sorted`, and `heap_of`; a tuple orders its entries by its parts.
- `verify --approve-usage` approves the usage changes it measures, as `usage approve` would, and
  lists them; the usage finding mentions it.
- A loop that writes an array under a test it never changes (`if counting { ... }` at the start of
  a round) checks the array's owner once before the loop when the test holds, not on every round:
  round sixteen's machine ran 1.23x to 1.27x as fast with its counts in the release build.

## 0.74.0
- Proving ground, sixteenth round: shortest routes, a spreadsheet, and `pick` and counts for round
  fifteen's machine, built by fresh agents from the specification (123/123, 140/140 and 301/301
  hidden tests).
- `test` and `run` go on when a file's layout is all that is wrong, and give the layout after what
  they print; `check`, `build` and `verify` still refuse it.
- A carriage return or other control character written as itself in a string or bytes literal is
  an error (E0002) whose fix writes it as an escape.
- `result` may name a struct's field or a method.
- One `allow mutants` before the first of a run of constants covers the run; a stale allow names
  the tests that killed its mutants.
- The contract lint generates fitted inputs until half its cases were checked.
- `golden add` refuses the case names `usage` and `api`.
- `hot` gives each array check its own line's share and says when it is in a branch.

## 0.73.0
- What round fifteen asked for and did not get in v0.72.
- Bytes are built in place: `b + s` appends a str's UTF-8 bytes, interpolated numbers written
  straight onto the end, and `x.to_byte()` is one byte (a panic outside 0..=255). Ten million
  numbers and bytes ran 2.6x as fast as through `[i64]` and `bytes_of`.
- Natively, an enum's variants share the slots of fields of the same types: an `[Op]` of
  instructions with one `i64` each is 16 bytes an element, not 48 (1.73x as fast over 3 million).
- `profile` names the line that reads an argument again and so keeps it from moving, in a branch
  or in a loop's next round; `profile --golden CASE` runs main as a golden case does; `usage` gives
  that command for a run that copies more than approved.
- The interpreter makes `std.list.filled` and `range` in one go, with the same steps, bytes and
  coverage: round fifteen's machine's tests ran in 2.9 s instead of 102 s.

## 0.72.0
- Proving ground, round fifteen: a stack-machine assembler and interpreter (220/220 hidden tests,
  1.19x to 1.60x Rust's CPU time), a sudoku solver (24/24, 0.24x) and justified and quoted output
  for round fourteen's filler (183/183), each by a fresh agent from the specification alone.
- `a.count_ones()` counts an i64's set bits; `eprint_raw(b)` writes text or bytes to stderr as they
  are.
- A `match` on an enum of four or more variants dispatches through a jump table: 1.20x as fast on
  an interpreter loop in release builds.
- A keyword where a name goes is named as one, with what it is for, and the rest of the item is not
  reported again; E0003 says how to write the least i64.
- A test that passes and prints shows what it printed; `--json` has it for every test.
- `hot` runs one `parallel_map` worker, which runs on the main thread, so its work is sampled; it
  says to time a change with `compare`.
- E0303 offers to add the missing named arguments, with plain values to change.
- `usage approve` ends with a line that says it approved; `golden add` writes an argument with blanks
  at an end or control characters as `arg-quoted: "..."`.
- A doc comment above an `allow` whose reason goes on to more lines is kept; a doc above a run of
  constants covers each of them, and the spec says constants are linted.

## 0.71.0
- What round fourteen asked for and did not get in v0.70.
- `xs.truncate(n)` keeps the first `n` elements of an array in place.
- A golden shows the bytes of each file of at most 512 bytes a run wrote: `text:` lines, or
  `bytes:` lines of hex with ASCII beside them, checked against the file's length and hash.
- `hot` lists the ten lines with the most samples, with their source, through both backends; its
  list of arrays a loop checks gives each function's real share of the time.
- `mutate` says up front how long the unchanged runs took and the longest the whole run could take.
- `measure` says its time is a wall clock and that `compare` charges CPU time.

## 0.70.0
- Proving ground, round fourteen: a paragraph filler (104/104 hidden tests, 1.29x Rust's CPU time),
  an LZSS compressor (114/114, 2.96x) and line numbers and case folding for round thirteen's
  matcher (130/130), each by a fresh agent from the specification alone.
- A field read moves out of its struct when only uses before it name the struct whole: an early
  `return g;` no longer makes every later read of a field a copy.
- A test that fails inside a function it called says where in the test.
- `golden check` lists each case not approved yet with its arguments, stdin and first lines.
- `mutate` negates a condition that has no operator of its own.
- `compare` names one program in two modes by its arguments.

## 0.69.0
- What round thirteen asked for and did not get in v0.68.
- `m.get_or_set(key: k, value: v)`: the value held for `k`, set to `v` when there was none, in
  one lookup.
- `mutate` lists survivors by kind: values that differed and no test looked at, values that never
  differed, code no test reaches; `--json` gives each one's kind and the counts.
- `golden add FILE CASE --stdin-text TEXT` writes a case whose stdin is TEXT.

## 0.68.0
- Proving ground, round thirteen: a regular-expression line matcher (163/163 hidden tests, 1.16x
  a lazy-DFA Rust's CPU time), a build order (88/88, 0.68x) and sorted keys and indents for round
  twelve's formatter (262/262), each by a fresh agent from the specification alone.
- A failed assert on values other than numbers and text says where they first part, inside
  fields, elements, map keys and variants, with bytes and text shown around that place.
- `assert(a && b)` asserts each part: the false one is named with its sides.
- `mutate` shows a survivor's long values around where they part.
- `<`, `<=`, `>` and `>=` on bytes, byte by byte; bytes meet `ordered`.
- E0202 points at the function that took the name.
- The spec says arguments are text and how to pass bytes.

## 0.67.0
- What round twelve asked for and did not get in v0.66.
- `place = value else { ... };`: an assignment unwraps an Option or a Result into a variable, a
  field or an element, as `let ... else` does (E0100 before).
- An `allow` reason goes on in strings on the lines after it, joined by a space.
- Parameters a function only reads are passed borrowed: no reference counted around the call,
  and small readers are inlined in release builds.
- E0110 names `anvil fmt` in its first line; the spec says how many steps a second the
  interpreter takes.
- Tuples stay out (DECISIONS, M66).

## 0.66.0
- Proving ground, round twelve: a JSON formatter (264/264 hidden tests), a big-integer
  calculator (94/94, 0.42x Rust's CPU time) and a context option for round eleven's diff
  (372/372), each by a fresh agent from the specification alone.
- `anvil profile --test` and `anvil trace --test` run a property test on its generated cases;
  they crashed the interpreter on its inputs before.
- `anvil test` gives each test's steps in `--json` and names the slowest when a test takes a
  million steps or more.
- Usage: more in a test whose own text was edited since approval is listed and passes; the
  record keeps a hash of each test's text.
- `while true` with no `break` of its own ends every path (no `panic` needed after it, E0320).
- E0004 points at raw backtick strings for text full of braces.
- `anvil spec TOPIC`: the sections whose heading holds it, or the lines that mention it.
- `anvil golden add FILE` with no case writes the file's own golden input.
- Appending a slice to text that grows in place copies it straight from its source, and text
  room is found without a loop: the formatter takes 17% less time.

## 0.65.0
- What round eleven asked for and did not get in v0.64.
- Maps take `bytes` keys, in byte order, as `str` keys are: the diff agent hex-encoded every line
  to number it, three times the bytes per line.
- `for i in (start..end).reversed()` counts down, the ends evaluated once, start first; a
  parenthesised array still takes its own `reversed()`.
- A field read into a `let` moves out of its struct even when the struct is read again later for
  other fields: `let cur: [i64] = w.cur; ... Work { ..., cols: w.cols }` no longer copies `cur` at
  its first write (2.4 MB over 300 generations in the life maintainer's case), when the statement
  is in no loop and nothing else uses `w` whole or that field.
- Bytes literals stay without interpolation; the spec says how to build bytes from text.

## 0.64.0
- Fresh agents tried v0.63 on three tasks from the specification alone: a word counter over a
  202 MB text with 400,000 different words, timed against Rust and C++; a unified diff whose edit
  and hunks are defined exactly; and a wrapping grid added to round ten's game of life by a
  maintainer who had not written it. 30 of 30, 84 of 84 and 55 of 55 hidden tests pass, and
  `verify` ends clean on all three. The word counter, an open-addressed table of packed words,
  takes 0.51x Rust's CPU time (C++ 1.38x); life is as fast as before without the wrap and 0.02x
  Rust's with it.
- `mutate` lined up a survivor's values by position, so once the mutant skipped a call it compared
  a bool with an integer. Values now agree only at the same place; where the runs go on to
  different lines it says where each goes, and paths that join again are compared from there: a
  skipped check whose answer was the same is "lost", and a different returned value is never lost.
- `test`, `verify` and `usage` stop a test at 100,000,000 steps unless `--max-steps` says otherwise,
  and say so. The word counter's agent waited over three minutes on a test that looped.
- `i + tz >> 3` is an error (E0395), with both readings as fixes: it shifts the sum, and was the bug
  that looped.
- `fmt` breaks a long call that ends a statement's value after an operator (`out = out + f(...)`)
  or ends an `if` or `while` condition, one argument per line, as three rounds of agents asked. A
  file with such a line needs one `anvil fmt` after upgrading.
- `anvil golden add FILE CASE -- ARGS [--stdin F]` writes a case's input; `compare A B -- ARGS --
  ARGS_B` times one program in two modes (outputs not compared); a file not ending in `.anv` that
  cannot run says it was taken for an executable.

## 0.63.0
- What round ten asked for and did not get in v0.62.
- `parallel_map` keeps its worker threads between calls: a call hands out the work instead of
  starting threads, so 1000 small maps take about 0.05 s, not 3 s (and on a busy machine, not
  minutes). The life agent wanted one call per generation.
- In a release build, an index held in a `let` in a loop clears the loop's bounds checks as the
  same index written inline does: `let up: i64 = 2 * (i - stride); h[up]` no longer keeps them,
  which cost the life agent 1.27x.
- `allow mutants at 25 "why"` before a statement excuses only the mutants starting at that column,
  so an excuse is as wide as its reason; a column no mutant starts at is stale and lists the
  columns that would do.
- A survivor says where it differs from the original. The tests that run it run on both, and the
  values every statement computes are compared: either they never differ (no input the tests give
  tells them apart), or they first differ at a line, in a named test and case with its inputs, and
  then either nothing computed elsewhere differs (the difference is lost) or the next value that
  does is shown. The date and life agents worked out by hand which survivors were equivalent.

## 0.62.0
- Fresh agents tried v0.61 on three tasks from the specification alone: Conway's game of life on
  grids of 2000 by 2000, timed against Rust and C++, with a billion generations on small grids; a
  date calculator (differences, months, ISO weeks, Easter); and case-insensitive keys and chosen
  columns added to round nine's CSV sorter by a maintainer who had not written it. 34 of 34, 22 of
  22 and 39 of 39 hidden tests pass, and `verify` ends clean on all three. The life program packs
  64 cells to a word and takes 0.02x the CPU time of the byte-per-cell references; the sorter's
  change cost nothing (0.60x Rust against the original's 0.63x).
- `parallel_map` waited for its workers by polling with a sleep of one timer tick: about 16 ms a
  call on Windows, however little the work. The life agent's parallel version took 15.9 s where
  the plain one took 0.7 s. Workers now signal when they finish; 100 small maps take 0.3 s, not 1.8 s.
- A property test's `i64` input can name its range: `for all year: i64 in 1..10000` draws from all
  of it, tries its ends first and shrinks toward its start. The date agent's years stayed under
  310 with the small generated numbers, and nothing said so.
- `compare FILE@verified~1` reaches the verified version before the last (the record keeps 20,
  schema version 4): the CSV maintainer's first clean verify had replaced the version they started
  from.
- Layout errors say when the difference is a missing final line break or trailing spaces, and give
  the byte-order note for imports only when the names are out of order.
- `-1.unsigned_shr(n)` is an error (E0394) with both readings as fixes: it meant
  `-(1.unsigned_shr(n))`, which the life agent's tests caught.
- `unreached` leaves a test helper's failure path alone, as `mutate` leaves the helper; `usage`
  sums the moves by function when more than five runs moved; a golden input with no stdin needs no
  `---` line.

## 0.61.0
- What round nine asked for and v0.60 left. `compare` takes `FILE@verified`, the file as `verify`
  last found it clean (the record now keeps that, schema version 3; older records move forward),
  so a change is timed against what came before it: the routes maintainer re-typed 260 lines to do
  that. Either side may also be an executable built elsewhere, run as it is, so a program is timed
  against a reference in another language on the same terms.
- `b"..."` is a bytes literal with any byte as `\xNN`; a str takes `\0` and `\x00` to `\x7f`. The
  grep agent wrote its NUL and 0xFF tests as decimal arrays and compared them as hex.
- `x.swap_bytes()` and `a.unsigned_lt(b)`, on every backend: eight bytes of text read with
  `word_at` then swapped compare, unsigned, as the text does, which the CSV sorter built from shifts.

## 0.60.0
- Fresh agents tried v0.59 on three tasks from the specification alone: sorting a CSV file of a
  million records by several keys, timed against Rust and C++; a small grep whose patterns must
  never take exponential time; and a radius and a farthest node added to round eight's routes
  program by a maintainer who had not written it. 37 of 37, 55 of 55 and 32 of 32 hidden tests
  pass, and `verify` ends clean on all three. The CSV sorter takes 0.70x Rust's CPU time on a
  million records; the grep answers `(a*)*b` on 100,000 `a`s in 15 ms with a lazy DFA.
- `golden check` checks every approved case of a file, not only up to the first that differs, names
  each that differs with its output and diff written, and writes what the new cases print even
  when an approved one differs; `--json` gives each case's result. The routes maintainer approved
  four changed goldens before reading them, as nothing showed three of them.
- `"a{2}"` is an error with a fix to `"a{{2}}"`: it interpolated the literal 2, and a grep test of
  `a{2}` compared `a2` with `a2` and passed.
- `bytes_of([])` takes the element type from `bytes_of`'s parameter, as a declared function's does.
- `mutate` lists each allowed survivor, and a stale allow says how many of its mutants only usage
  killed (they change nothing but the steps, so the reason may still hold).
- A file that does not compile keeps its other findings open, and a failing test keeps `untested`
  and `unreached` open, rather than resolving them and opening them again under new numbers.
- `unreached` names an `if` expression's values and a `let ... else`'s block as written; `fmt`
  splits a long list inside a call of one argument (`return Ok(Table {` ... `});`, `bytes_of([`
  ... `])`), so a file laid out by an older version may need `anvil fmt` once; `hot` says a
  run too short to sample was mostly starting and ending; the specification says how large
  generated inputs get, when scanning eight bytes at a time pays, and that arrays of structs are flat.

## 0.59.0
- What round eight asked for and v0.58 left. `parallel_map`'s workers share what the function
  captures and the input's elements instead of each copying them: the routes program peaked at
  766 MB on the agent's largest graph, eight copies of a 48 MB graph; on the timing graph its peak
  falls from 270 MB to 110 MB, with the same output and time. While the workers run, what they
  share is frozen: its counts change atomically, in the runtime, and copy-on-write copies it as
  shared, so value semantics holds.
- `a.mul_hi(b)`: the high 64 bits of the exact 128-bit product, beside `wrapping_mul`'s low ones,
  on every backend (MSVC's `__mulh`, `__int128` elsewhere), for big numbers in wider limbs than
  the calculator agent could use.
- Approved usage says which inputs its property tests were given (`inputs: 2`), and a property
  test whose counts move under a newer generator says so: round seven's spreadsheet came out of an
  upgrade with a usage regression no edit had made. Approving stamps unchanged files too.
- `hot` ranks the arrays a loop keeps checking for a second owner by their function's share of the
  time, and says when there is little to gain.

## 0.58.0
- Fresh agents tried v0.57 on three tasks from the specification alone: shortest routes on graphs of
  millions of edges, timed against Rust and C++; a calculator for integers of any size; and ranges
  (`SUM`, `MIN`, `MAX`) added to round seven's spreadsheet by a maintainer who had not written it.
  39 of 39, 22 of 22 and 43 of 44 hidden tests pass, and `verify` ends clean on all three. The
  routes program takes 0.63x Rust's CPU time on one core (a radix heap against the references'
  binary heap); the calculator answers lines of 60,000 digits in 30 to 50 ms. The spreadsheet's one
  failure is the hidden test's: it repeated round seven's ambiguous double space.
- `compare` charged runs up to twice their time on a busy machine: it turned cycles into seconds at a
  rate it measured by spinning, and a spinning thread that loses part of its moment counts too few.
  A run of half a second or more is now timed by what the system charged it, and teaches the rate
  used for shorter ones.
- `--asm --release` says which loops were cleared, by where each indexes its arrays, and each `+`,
  `-` or `*` in a loop that still checks for overflow, by place: the routes agent read 12,000 lines
  of C to find which.
- `mutate` no longer changes a value no path reads (every branch sets the variable first), says of a
  survivor in a starting value what it is, says when a survivor's runs have no approved usage yet
  (approving it may kill it), and no longer counts allowed survivors as survivors while it runs.
- A function literal is named by its place in its function (`main/fn#2`), not its line: lines added
  above it no longer show in `usage` as one function gone and another come.
- `verify` names a file's missing usage with the first findings, not only once its goldens pass;
  the specification's table of the standard library lists `filled`, and a test keeps it complete.

## 0.57.0
- What round seven asked for and v0.56 left. An arm of several variants binds the names every one
  of them binds, each of one type: `Key(name: _, end) | Index(n: _, end) => { ... }`. The JSON
  maintainer wrote exactly that and got E0100; it took a helper with a three-arm match instead.
- `a + b` joins two arrays of one type, the first thing the JSON maintainer reached for (and asked
  for in two rounds). `xs = xs + more` appends in place when nothing else holds `xs`, on every
  backend, so building an array this way is linear, as building text is.
- Goldens hold and compare output byte for byte: output that is not UTF-8 was compared as text, so
  one invalid byte changed for another went unnoticed (the v0.56 test program's golden had U+FFFD
  where it printed 0xFF). A difference there is named by its byte offset.
- `a < b == b < c` gets a mechanical fix to `(a < b) == (b < c)`; `anvil fix` applies a fix's edits
  together or not at all, and counts fixes, not edits.
- `anvil check` says what passed: `src/sheet.anv: ok (14 function(s), 3 test(s))`.
- `mutate` leaves a `panic(...)` statement alone: it marks what must not happen, which needs no test
  for `unreached` either, so leaving it out only made a survivor no test could kill. The spreadsheet
  agent split one enum into four to be rid of them.
- `fuzz` programs join arrays, sometimes after keeping a copy that must not change.

## 0.56.0
- Fresh agents tried v0.55 on three tasks from the specification alone: a web log summary timed
  against Rust and C++, a spreadsheet evaluator with cycles and error values, and new options for
  round six's JSON tool, given to a maintainer who had not written it. 24 of 25, 32 of 33 and 38 of
  38 hidden tests pass, and `verify` ends clean on all three. The log summary takes 0.75x Rust's
  CPU time and 0.32x C++'s on a 3-million-line log: its own hash table and quickselect against the
  references' standard map and sort. Its one failure is a gap: Anvil could not write bytes that are
  not UTF-8 to stdout. The spreadsheet's one is the task's: it allowed two readings of a space.
- `print_raw(b)` writes `bytes` to stdout as they are.
- `checked_add`, `checked_sub`, `checked_mul`, `checked_div` and `checked_neg` on `i64` give
  `Option[i64]`, `None` where the operator would panic, on every backend. The spreadsheet agent
  built overflow detection from saturating and wrapping results, which `69 * MIN` defeats.
- `fmt` dropped an `allow mutants` line that was the only statement of a match arm, with no layout
  left that both checked and kept it. It keeps it now, and `fmt` refuses any layout that would
  lose a token rather than writing it.
- `golden check` checks every approved case before naming new ones, so a changed case is no longer
  hidden behind a new one; `golden approve` shows in full only what is new or changed, then counts.
- A property test over one or two integers first runs every pair of the edge values: (-1, MIN) came
  about once in 2,300 cases.
- `filled(x, n)` in std.list makes a table of `n` copies; `build -o` makes its directory, and refuses
  a code file's name for the executable with `--asm`; `mutate` lists each survivor once.

## 0.55.0
- What round six asked for and v0.54 left. A golden shows each file the run wrote, kept in memory,
  as `wrote: PATH (N bytes, fnv HASH)`, on all three backends: the compressor's goldens said only
  `exit: 0`, and a mutant that changed only the bytes written survived them. Three of the
  repository's programs write files; their goldens gained the line.
- `anvil usage` says where a run's counts moved, by function (`where: arity +63`), from what the
  record kept when the usage was last approved or matched: the ledger maintainer counted nine steps
  by hand. A run gone and a new one with the same counts are told as a rename.
- `fmt` puts a long signature one parameter per line, closing with `) -> T {`.
- A place indexed by a local plus or minus a literal is the same element each time a statement
  names it: `frames[d - 1].seen = add(frames[d - 1].seen, x)` moves the field instead of copying it
  (159,200 bytes copied by the test program before, none now).
- `list` names each program's golden cases; `profile` names only the program's own functions as not
  run; a local named like a function says why the name is taken and how to rename it.
- The record moves a file of the old schema forward in place.

## 0.54.0
- Fresh agents tried v0.53 on three tasks from the specification alone: a Huffman compressor timed
  against Rust and C++, a strict JSON checker and query tool, and new operations for round five's
  bank ledger, given to a maintainer who had not written it. Every hidden test passes (22 of 22, 50
  of 50, 31 of 31), and `verify` ends clean on all three. The compressor runs in 0.88x Rust's time
  and 0.61x C++'s over compressing and decompressing text and a binary (its decoder is faster than
  Rust's straightforward one, its encoder 1.06x to 1.11x slower); with `word_bytes`, 0.82x and 0.57x.
- The interpreter appended to text by copying it: `s = s + x` took quadratic time while the counts
  said linear, so building 4 MB took 26 s and the JSON agent had to print line by line. Text and
  bytes now grow in place when nothing else holds them; 32 MB takes 0.05 s.
- `ws.word_bytes(n)` on `[i64]`: the first `n` bytes of the words, each little-endian, the reverse
  of `word_at`. Binary output no longer needs one `[i64]` element per byte; the compressor's decoder
  ran 1.2x to 1.4x as fast with it.
- `golden check` runs every case of a program whose first golden is not approved yet, and writes what
  each prints to out/golden: two agents approved cases they could not read first.
- Every brace error in a string's text is reported in one run, and `"{}"` has the mechanical fix
  `"{{}}"`; E0004's explanation names raw strings, which have no interpolation.
- `xs.pop();` may drop the element it takes; an unused loop counter's rename to `_i` is a mechanical
  fix; `allow mutants` may go before a `const`; `+` on arrays points at `concat`; an `else` after an
  assignment says to bind a name.
- `fmt` breaks a `let ... else` over 100 columns one argument per line, as any other statement.
- `compare` says when a program it timed exited with an error, with the first line it wrote.
- The record keeps a file's one usage or api finding as one finding while its numbers move, instead of
  resolving it and opening another at every run.
- Fixed: the explanations of 17 codes, and three other messages, had runs of spaces in the middle of
  sentences, some since v0.15; a test now keeps them out of explanations. A CRLF file's E0110 no longer adds a note about import order.

## 0.53.0
- What round five asked for and v0.52 left. `mutate` kills a mutant that only makes code slower or
  hungrier: when every run passes, a run that takes more than its approved usage (and than it took
  unchanged) is what `verify` would report. Only a mutant nothing else noticed is counted again (3
  of the sudoku solver's 249), so a run takes about as long as before. Two of the solver's
  mutants that no answer can show are now killed this way, and a file with no approved usage
  says why such a mutant survives.
- `mutate` leaves test helpers alone: in a file with a `main` or `pub` items, functions that are not
  `pub`, `main` or a method, that nothing the program runs uses, and that a test or sample fn does
  (an oracle, an assert helper). They are listed, and the ledger's two `allow mutants` lines for
  them are no longer needed.
- `saturating_add`, `saturating_sub`, `saturating_mul` and `saturating_pow` on `i64` stop at the end
  they pass, so an exponential `steps` bound is one expression; on all three backends, and fuzzed.
- `api` tells a change to what a function promises (`ensures`, `steps`, `allocs`, `noalloc`) from one
  that breaks its users: adding a `steps` bound no longer says it breaks the files that call it.
- `verify` reports a file's usage regressions as one finding, with how many runs and the biggest
  change; `anvil usage FILE` lists each.
- `cost` says how much of the calls' spread its fitted size explains, and names the most measured
  as the bound that holds when it explains little: the chess agent's `legal_moves` was fitted to a
  move counter that has nothing to do with its work.
- The specification says how bit idioms like `x & (x - 1)` make mutants no test can kill.

## 0.52.0
- Fresh agents tried v0.51 on three tasks from the specification alone, without being told about
  its new parts: a sudoku solver, a bank ledger, and the chess program of round two, whose four
  `allow contract` lines the maintainer was asked to remove. All three found `sample fn` and golden
  cases on their own; every hidden test passes (13 of 13 and 15 of 15), the chess program's
  contracts are now checked on real positions, and its 22 error paths have goldens.
- `mutate` runs every golden case, not only the first: all three agents found it reporting `main`'s
  error paths as unrun. The ledger's `main` went from 5 of 10 mutants killed to 10 of 10.
- `mutate` leaves sample fns alone (a mutant there only makes other valid inputs), and `--only` says
  a name has nothing to mutate and goes on with the rest.
- The growth check of a function with a `steps` bound no longer runs arguments bound past one that
  already ran out of steps: `verify` on the chess program took 258 s with v0.51 and 83 s now.
- `verify` names every golden case that has no approved output, and runs each so what it prints
  now is in `out/golden` to read before approving.
- Example tests are named by their place among a function's examples (`example 1 of gcd`), not by
  line, so an edit elsewhere in the file no longer renames them and their approved usage.
- E0110 says how the first differing line is laid out, that imported names are in byte order, and
  when the difference is CRLF line endings. A doc comment between `allow` lines and `fn` has its
  own E0111, whose mechanical fix moves it above them.
- The runs-past-the-limit finding names a `steps` bound as a way out; the specification says a
  `steps` clause may call pure functions and what an overflow in it means.

## 0.51.0
- `sample fn`: a function that makes valid values of a struct or enum from plain arguments. Property tests,
  the `contract` lint and `anvil cost` call it instead of making up fields, and shrink its arguments, so a
  function that needs a well-formed value is checked on the values the program makes. Asked for by the
  agent that wrote a chess engine, whose `perft` was reported for boards with no squares and needed four
  `allow contract` lines. A sample fn is checked too: it must make a value from any arguments. New error
  E0417.
- Several goldens per program: `golden/<file>.<case>.in` gives a run its input and `.<case>.out` holds what
  it did. `golden approve` approves every case, `golden check` and `verify` check each, coverage counts what
  every case ran, and usage has a line per case. Asked for by the agent that restructured `main` so its
  error path could be covered.
- The packages name their repository, github.com/Pixiliated/anvil.
- Tried and left out: hash tables whose slots hold a tag of the key (a text key's first eight bytes, or
  the whole i64), so most lookups need not read the key. A plain word count with `Map` stayed 1.32x
  Rust's time (1.38x with the tags): its lookups wait on memory, and the tags made the table twice as big.

## 0.50.0
- Fresh agents rewrote matrix multiplication and n-body from the specification, with the brief the Rust and
  C++ programs had; every hidden test passes. The matrix program, blocked in k and tiled two rows by four,
  takes 0.73x Rust's time and the same as C++, timed in turn on one core; the n-body one was no faster than
  the first. Taking each program's fastest Anvil version, the eight take 0.89x Rust's time and 0.89x C++'s
  (geometric mean). The Anvil programs had the specification's advice and more tries; the Rust and C++ ones
  are their first versions.
- `anvil compare` counts the processor cycles a run uses on Windows, where charged time moves in steps of
  1/64 s: a 0.14 s program's runs now move by about 4% instead of 22%, so short timed runs can be compared.
- `--asm` says that the code goes to stdout and `--out` still names the executable, which three agents
  had taken the other way.

## 0.49.0
- Fresh agents rewrote the calculator, the ledger and the word counter from the specification alone, with
  the same brief and hidden tests as the Rust and C++ programs. Every hidden test passes, and following the
  specification's advice, timed in turn on one core, they take 1.60x, 1.22x and 1.23x Rust's time, against
  2.67x, 1.88x and 1.92x as first delivered; the calculator is now faster than the C++ one (0.89x). With
  them, the eight programs take 0.99x Rust's time and 1.00x C++'s. They had the advice and a second try;
  the Rust and C++ programs had neither.
- `a.leading_zeros()` and `a.trailing_zeros()` on `i64`, one instruction each, which two of them asked for.
- `s = s + "{n} ..."` writes each piece of the interpolation onto the end of `s`, numbers as their digits,
  with no text of its own in between. It saves an allocation per line; the calculator's time moved by
  one tick of the clock at most, so no gain is claimed.
- A `for` range's ends may hold any arithmetic or bit operation: `for i in 0..n >> 1` parses.
- The specification's advice on speed is a section of its own, Performance, with what the agents found.

## 0.48.0
- `b.word_at(i)` reads eight bytes as a little-endian number; it panics unless all eight are there.
- The specification says what makes programs fast, measured on a word counter: scan by the word, keep table
  slots to two numbers, copy what must be compared into one flat array, and pick the top few without sorting.
  Rewritten that way the word counter takes 1.39x the time of tuned Rust, against 2.14x as delivered.
- Programs that do not use `word_at` run as they did: delivered programs stay at 1.24x Rust's time and are
  1.23x C++'s, timed in turn on one core. Fannkuch, binary trees and the route planner are faster than both,
  and n-body is faster than C++.

## 0.47.0
- A release build works out what each integer can be, from its assignments, comparisons just passed, indices
  just checked, lengths, bytes, masks and remainders, and leaves out overflow checks that could never fail.
  A sum that could overflow is still checked and still stops the program. `--asm --release` says how many
  were proved. Fannkuch written plainly runs 1.11x faster than v0.46's release build, the calculator 1.06x
  and the rest within what runs move: 1.02x across the benchmark programs.
- Timed in turn on one core with Rust, delivered programs take 1.23x Rust's time, against 1.25x for v0.46:
  faster than Rust on fannkuch (0.74x), binary trees (0.38x) and the route planner (0.67x), behind it on n-body
  (1.14x), matrix multiplication (1.90x), the ledger (2.10x), word counting (2.24x) and the calculator (2.67x).
  The 1.11x given for v0.46 came from timings not kept to one core, which load had moved: it was 1.25x.

## 0.46.0
- A release build keeps the length and storage of the arrays a function indexes in loops in locals, and
  reads them again only where the array is stored to, copied on a write, pushed to or popped from. The C
  compiler has to assume any write might change them. N-body written plainly runs 1.23x faster, fannkuch
  written plainly 1.11x.
- Copying an array of numbers no longer walks its elements looking for references they do not have, which
  cost more than the copy: the calculator runs 1.19x faster.
- Output written to NUL on Windows is buffered, as output to a file always was; `_isatty` says yes for NUL.
  The benchmarks write there, so this had been overstating the ledger's time: writing to a real file the
  ledger is only 1.05x faster, against 1.39x to NUL.
- `anvil hot --release` samples a release build, as a program ships.
- Delivered programs went from 1.21x Rust's time to 1.11x, part of that the ledger's correction above; the
  calculator from 3.55x to 2.12x and the ledger from 1.98x to 1.42x. Fannkuch, binary trees and the route planner stay faster than Rust. The other
  benchmark programs are within what runs move, except a tight multiplication loop that lands worse in
  memory (0.86x) and does not when anything else in the program changes.

## 0.45.0
- A release build's innermost loops, `for` and a `while` counting up to a limit by a fixed step, test
  before they start whether an array access with an index that is a straight line in the counter could
  fail. If none could, the loop runs without those checks, and the C compiler can vectorize it; if one
  could, it runs as written and stops at the same round with the same message. `--asm --release` says
  how many loops were cleared.
- Matrix multiplication runs 1.54x faster than v0.44's release build, and 3.18x faster when written with
  a reused inner loop, the way the Rust version is. The route planner and fannkuch written plainly are
  1.07x faster, the rest within 2%: 1.05x across the benchmark programs. Delivered programs went from
  1.39x Rust's time to 1.21x: matrix multiplication from 3.44x to 1.29x. Fannkuch, binary trees and the
  route planner stay faster than Rust; word counting, the ledger and the calculator stay 1.9x to 3.6x
  behind it, and clearing does not help them.

## 0.44.0
- `anvil build --release`: the program through C and the C compiler that comes with the linker
  (`cl /O2` on Windows, `cc -O2` elsewhere), so nothing new to install. Builds take about a second;
  programs run 1.32x faster than v0.43's across the benchmark programs, every one faster (1.07x to
  1.85x). As delivered, the benchmark programs went from 1.76x Rust's time to 1.39x: fannkuch, binary
  trees and the route planner now run faster than Rust; matrix multiplication, the calculator, word
  counting and the ledger are 2x to 3.4x behind it. `--asm --release` shows the C.
- `golden check --release`, `fuzz --release` and `compare --release` check and time release builds;
  the three backends agree on every golden and on 1000 random programs.

## 0.43.0
- `anvil compare A B [-- ARGS]`: which of two programs runs faster, timed in turn on one fast core, and
  named only when the difference is more than the runs move on their own. A program against itself says
  no difference; output or exit codes that differ fail, with the times still shown.
- Compiled programs are slightly faster: about 3% across the benchmark programs, against v0.42. Only one is
  clearly faster, n-body written plainly, by 7% to 13%; the rest are within what runs move. Same memory.
- A loop sure to write an array checks for a second owner once, before it starts. A map finds the key it
  just found without hashing it again.
- When several `parallel_map` workers ran out of stack at once, the panic could print twice.

## 0.42.0
- `anvil hot FILE`: where a compiled program's time goes, by function and by what the runtime does,
  and which arrays a loop keeps checking.
- Compiled programs use less memory where they make small arrays or read files, and most run a little
  faster: about 5% across the benchmark programs, up to 16%, though matrix multiplication is 12% slower.
  Peak memory fell 23% in the word count and 38% in the calculator.
- Fewer bounds and overflow checks where they can be proved unnecessary, nothing checked differently where
  they cannot. Small arrays are one allocation. Files are read without a second copy.

## 0.41.0
- Compiled programs run faster, with the same output. On a benchmark of eight programs: from about 2.5x
  behind Rust to about 1.6x, and from 1.4x behind Java to a little ahead; allocation-heavy code is ahead
  of Rust and C++.
- Big maps find keys by hash, in the order they always gave: building one no longer gets slower with
  its size.
- Small objects come from per-thread pools. Reference counts and array growth are inline, writes to an
  array known to have one owner need no check, and small functions are inlined.
- `find`, `split` and integer text are faster; output to a file or pipe is written in larger pieces.

## 0.40.0
- The interpreter is about three times faster, with the same counts. `mutate` runs only what runs the
  mutated statement, and `verify` checks files side by side.
- `mutate` says when no run runs a statement, apart from when none noticed.
- A failed `assert` on arrays, structs and the like says what they were, in a test.
- `s.find_from(t: x, at: i)`. A `testkit.anv` shares test helpers without being an API.

## 0.39.0
- Three more fresh agents wrote real programs with v0.38; this release is what they and the first
  round asked for. They found no compiler bugs.
- Language: `const`, `let x: T = e else { ... };`, `if c { a } else { b }` as a value, character
  literals, `x.bit_len()`, a variant named alone in an arm. `const` is now a reserved word.
- A failed `assert` on numbers, booleans or text shows both sides. Panic text can run over lines.
- `for x in xs` hands out the elements of an array nothing else holds, so changing them copies nothing.
- `profile` counts by line and names the call further up that kept a reference. `cost` sees struct
  fields, one generic instance and logarithms. `measure --native-only` leaves the interpreter out.
- `mutate` mutates constants, and `allow mutants` can excuse one statement.
- `verify` holds back the coverage lints while a test fails. Errors saying the same thing are counted.
  `usage` shows numbers before the first approval. A misplaced golden input is named when approving.

## 0.38.0
- Three fresh agents wrote real programs with v0.37; this release is what they found.
- Fixed: a crash on a byte-order mark or a wide character outside a string, a false stale `allow
  contract`, and native stack overflow ending a program with no message (now a panic).
- Language: names reused side by side, `Some(x)` with any name, `A | B =>` arms, `panic`, raw
  strings in backticks, `print_raw`, `read_stdin`; `std.expect`.
- Fewer copies: `f(s) + x` appends, and `f(a: x, b: x.len())` hands `x` over.
- `mutate` runs side by side, only against runs that enter the mutated function, with progress. Its
  step budget is fixed: it came from the last test alone, so a bigger test could falsely kill
  every mutant, and earlier reports of nothing surviving may have been wrong.
- `verify` finds files in `golden/` of no program; `measure` takes arguments and `--input`.

## 0.37.0
- A local lets go of its value when nothing can read it again, instead of when the function ends,
  in both backends: peak memory falls (place_moves.anv by half), and a value a dead local held
  is no longer copied when changed.
- The condition of an `if` and what a `match` or `for` is over can move, as other statements do.

## 0.36.0
- `anvil measure [FILE]`: programs run natively, with the heap bytes their objects asked for, the
  most held at once, the objects made and the time, beside the interpreter's counts.
- Interpolation allocates its result once natively instead of a new string per part
  (floats_sweep.anv: 120,002 heap bytes to 49,842).

## 0.35.0
- `anvil usage` and `anvil usage approve`: each run's steps, bytes and copied bytes (main, each
  test) against the approved numbers in `golden/FILE.usage`; `verify` reports growth, runs not
  approved yet and files with no approved usage. Every corpus file's usage is approved.

## 0.34.0
- `a + b` appends in place when `a` is handed over (its last read, or such an append):
  `return s + x`, `p.name = p.name + x` and chains on a moved value build text in linear time
  and memory, in both backends.
- The byte model counts the copy the first append to text without room makes, as the native
  code does (it counted only the new bytes before).
- Test bodies move values as functions do.

## 0.33.0
- `profile` says where values were copied because they were still shared: each site's line,
  function, bytes and times, the calls that handed the values in, and for each argument there
  whether it moved and, if not, why (`copies` in `--json`).

## 0.32.0
- The last read of a field or an element moves too: `s.items = add(s.items, x)`,
  `rows[i] = add(rows[i], x)` and `s = State { items: add(s.items, x), n: s.n + 1 }` change the
  value in place instead of copying it, in both backends. 10,000,000 such updates natively
  take 0.5 s; with a copy kept, 100,000 take 69 s.

## 0.31.0
- The last read of a variable moves its value instead of sharing it, so passing a value on and
  taking it back (`xs = add(xs, x)`) changes it in place, in both backends. 100,000 such
  updates natively took 18.8 s when a copy was kept; 10,000,000 moved take 0.5 s.
- `profile` shows the bytes each function copied because a value was still shared when it
  changed (`self_copied` and `copied` in `--json`).

## 0.30.0
- `s = s + x` (and `s = s + a + b`) on a str or bytes local appends in place while the local
  holds the only reference: building text is linear in time and memory, in both backends.
  Building 400,000 characters natively went from 12.3 s to under 0.1 s.
- The byte model counts appends as the runtime does.

## 0.29.0
- Memory: the interpreter counts bytes allocated by a fixed model; `profile` shows each
  function's bytes, `cost` fits them and suggests `allocs` clauses, and `allocs EXPR` bounds a
  call's memory, checked by the contract lint.
- `std.text`: `repeat`, `pad_left`, `pad_right` and `words` allocate linearly (they were
  quadratic, or made a str per character), with `allocs` bounds.
- Fixed: a call that took exactly one step more than its `steps` bound was not reported.

## 0.28.0
- `anvil cost FILE`: how each pure function's steps grow with its arguments, the steps at each
  size, and the tightest `steps` clause that holds.
- Bounded functions are checked on arguments up to 40 long, and a bound that grows slower than
  the function's steps is a contract finding.

## 0.27.0
- Step bounds: `steps EXPR`, a contract clause bounding a call's steps, checked by verify's
  contract lint on generated arguments (shrunk counterexamples); arguments bounded beyond what a
  check may run are skipped.
- Bounds on the standard library's `sum`, `concat`, `unique`, `pow`, `gcd`, `repeat` and `words`.

## 0.26.0
- API goldens: `anvil api [FILE]` and `anvil api approve FILE`; each file's public API is
  approved in `golden/FILE.api`, and verify reports added, removed and changed items, naming the
  files a removal or change breaks.

## 0.25.0
- Doc comments: the `//` lines above an item are its doc, shown by outline, std, type-at,
  completion, hover and the docs site.
- `// example: EXPR` doc lines are tests.
- The `undocumented` lint for pub items; the standard library is documented, with examples.

## 0.24.0
- The `contract` lint: verify calls each pure function with a `requires` or `ensures` on 100
  generated arguments and reports, shrunk, any its requires accept on which it panics, breaks
  its ensures or runs past a million steps; `allow contract "why"`.
- `std.math.pow` squares (at most 63 rounds; it used to loop `exp` times); the projectile
  example states the inputs it takes.

## 0.23.0
- `anvil mutate FILE`: mutation testing. One operator, literal, `!`/`-`/`~` or call statement
  changed at a time, run against the tests and goldens of the file and its importers; survivors
  fail it, `allow mutants "why"` excuses equivalent ones.
- New standard-library tests for what it found (`sign`, ties in `min_by_key`/`max_by_key`,
  one-letter `words`).

## 0.22.0
- The `unreached` lint: `verify` reports each `if`/`else` block, match arm and loop body of a
  tested function that no test or golden-checked main takes; `allow unreached "why"` switches it
  off for a function. `verify --json` and the review sheet count branches taken.
- New tests for the standard-library branches it found untested.

## 0.21.0
- `xs.parallel_map(f)`: a pure map on worker threads, with the same result as a loop; the first
  panicking element is the one reported. `ANVIL_THREADS` sets the number of workers.
- E0416: the function given to `parallel_map` has effects.

## 0.20.0
- A standard library written in Anvil and built in: `std.list`, `std.set`, `std.text`,
  `std.math`, imported as `import std.list.{map};`; `anvil std` lists it, and the docs site has a
  page for it.
- `\r` in strings.

## 0.19.0
- Ready to publish: the crates package for crates.io as `anvil-lang` (the `anvil` command),
  `anvil-lang-mcp` and five library crates, and pass `cargo publish --dry-run`.
- `anvil docs` writes a static site: the specification, every error code and lint, the
  built-ins.
- A CI workflow (Windows and Linux), a contribution guide and this changelog.

## 0.18.0
Text (`replace`, `to_upper`, `to_lower`, `chars`, `join`, `fixed`), `sorted` and `reversed`;
`eprint` with stderr kept in goldens, `exit`, `env` and `list_dir`.

## 0.17.0
Bit operators, `xor`, `unsigned_shr` and wrapping arithmetic; hex and binary literals; the
`bytes` type and binary files.

## 0.16.0
Methods on structs and enums (`fn Circle.area(self)`), interfaces as constraints.

## 0.15.0
Function types, functions as values, function literals that capture by value.

## 0.14.0
Arguments, stdin and files (the `fs` effect, `FileError`); `trim`, `parse_i64`, `parse_f64`.

## 0.13.0
The `clock` and `random` effects, the `noalloc` promise, C functions (`extern`).

## 0.12.0
The language server (`anvil lsp`) and `anvil complete`.

## 0.11.0
Linux x86-64, release binaries.

## 0.10.0
`anvil test --native`, differential fuzzing, property tests.

## 0.9.0
Generic functions and types with built-in constraints.

## 0.8.0
Modules: one per file, imports by name, `pub`.

## 0.7.0
Slices, string search and split, maps, structural `==`.

## 0.6.0
`anvil fmt`: one canonical layout, checked by the compiler.

## 0.5.0
`anvil trace`, `anvil profile`, the `untested` lint, `anvil watch`.

## 0.4.0
Projects, goldens and the project record.

## 0.3.0
The MCP server, `outline`, `type-at`, `refs` and `fix`.

## 0.2.0
Arrays, strings, enums with `match`, `Option` and `Result`.

## 0.1.0
The core language, the interpreter and the native backend.
