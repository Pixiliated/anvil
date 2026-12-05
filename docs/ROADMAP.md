# Roadmap

The first unchecked milestone is current work. Each milestone ends with `cargo test --workspace`
green and the interpreter and native backend agreeing on every program in `tests/programs`.

## M0: Core language (v0.1)
- [x] Lexer, parser, checker with stable error codes and typed fixes
- [x] Types: i64, f64 with units, bool, str, structs
- [x] Effects (`uses io`), contracts (`requires`/`ensures`), `test` blocks
- [x] Reference interpreter
- [x] Native backend: Cranelift, embedded C runtime, MSVC link, reproducible executables
- [x] CLI: check, run, build (`--asm`), test, explain, spec; `--json` everywhere
- [x] Parity corpus, error corpus (every code tested), mechanical-fix resolution tests

## M1: Data (v0.2)
- [x] Growable arrays `[T]` with value semantics, bounds-checked indexing, `push`, `pop`, `len`
- [x] `for x in array`
- [x] String values: interpolation, `+`, comparison, `len`
- [x] Enums with payloads, exhaustive `match` with no catch-all
- [x] `Option[T]`, `Result[T, E]` and `?`; errors are values, no exceptions
- [x] Native backend: reference counting with copy-on-write, leak check in every native test

## M2: Agent surface (v0.3)
- [x] `anvil_ops`: one implementation of every command, returning the JSON both faces send
- [x] `anvil-mcp`: every command as an MCP tool over stdio; failing checks are tool errors
- [x] Parity test: commands and tools match both ways, with the same arguments
- [x] `anvil outline`, `anvil type-at`, `anvil refs`, answered from the checker even with errors
- [x] `anvil fix`: mechanical fixes applied until none is left
- [x] Step limit for `run` and `test`

## M3: Projects, goldens and the record (v0.4)
- [x] `anvil.toml` projects and `anvil list`
- [x] Goldens: `golden check` (interpreter, and `--native` with leak checks) and `golden approve`
- [x] The project record (SQLite): milestones from the roadmap, decisions, findings with history,
      verify runs; `record query/decide/status/import-roadmap/export`
- [x] `verify` syncs findings into the record; `review` writes a sign-off sheet
- [x] The repository is an Anvil project: its parity corpus runs through `golden check --native`

## M4: Watching programs run (v0.5)
- [x] `anvil trace`: calls with their arguments, returns and prints, as Anvil values, bounded
- [x] `anvil profile`: calls and steps per function, deterministic
- [x] The `untested` lint in `verify`, with `allow LINT "reason"` before a function; stale allows
      are findings
- [x] `golden check` leaves the actual output and a diff in `out/golden/`
- [x] `anvil watch` (CLI only, listed as a parity exception with its reason)

## M5: Formatter (v0.6)
- [x] `anvil fmt` with one canonical layout, comments preserved
- [x] `anvil check` reports unformatted files as an error with a mechanical fix
- [x] Parser reports several syntax errors per run where recovery is reliable

## M6: Text and collections (v0.7)
- [x] Slicing arrays and strings by range, string search and split
- [x] Maps with deterministic iteration order
- [x] `==` for arrays, structs and enums whose parts all have it

## M7: Modules (v0.8)
- [x] Multiple files, explicit imports by name, no wildcard imports
- [x] Visibility (`pub`), one module per file

## M8: Generics (v0.9)
- [x] Generic functions and structs with explicit, use-site-visible constraints

## M9: Verification (v0.10)
- [x] `anvil test --native`
- [x] Differential fuzzing: random well-typed programs, interpreter vs native
- [x] Property tests in the language (`for all` over generated inputs, seeded)

## M10: Platforms (v0.11)
- [x] Linux x86-64 (ELF): the whole suite, every golden on both backends and fuzzing pass
- [ ] Linux AArch64 and macOS x86-64/ARM64 (Mach-O): written, to be run by the release workflow
- [x] Release binaries: `scripts/release.sh` and the tag-driven release workflow

## M11: Language server (v0.12)
- [x] Language server on the same facts as `type-at` and `refs`, plus completion: `anvil lsp`
  (diagnostics, hover, definition, references, completion, formatting, symbols, fixes as code
  actions), `anvil complete`, `refs` by position, and facts that follow imports into modules

## M12: Effects and interop (v0.13)
- [x] Effects for allocation, time and seeded randomness: `uses clock` (virtual in tests and
  goldens), `uses random` (one specified, seeded sequence) and the `noalloc` promise
- [x] C FFI with declared effects: `extern` functions from the C runtime or a C file, on both
  backends

## M13: Programs that take input (v0.14)
- [x] Arguments and standard input: `args()`, `read_line()`, given by `anvil run -- ARGS`,
  `--input FILE` and a golden's `.in` file
- [x] Files under a new `fs` effect: `read_file`, `write_file` and the `FileError` enum; checked
  runs read the disk and keep their writes in memory, on both backends
- [x] Reading values from text: `trim`, `parse_i64`, `parse_f64`

## M14: Function values (v0.15)
- [x] Function types `fn(T) -> R uses ... noalloc`; declared functions as values
- [x] Function literals capturing by value, on both backends (closures natively, with leak checks)
- [x] Effects and noalloc in function types, with a function that does less fitting a type that
  allows more; generics over function types (`map`, `keep`, `fold`, `sort_by` in Anvil)
- [x] The fuzzer makes function literals and passes helpers as values

## M15: Methods and interfaces (v0.16)
- [x] Methods on structs and enums, `fn Type.name(self, ...)`, found by a value's type across
  modules; methods of generic types and generic methods
- [x] Interfaces as constraints (`T: Shape`), met by having the methods, with `Self`
- [x] Outline, completion, refs and traces name methods `Type.name`

## M16: Bytes and bits (v0.17)
- [x] Bit operators `& | << >> ~`, `xor`, `unsigned_shr` and wrapping arithmetic on i64; hex and
  binary literals; `^` refused with a fix (E0393)
- [x] The `bytes` type: `bytes_of`, indexing, slices, joining, `to_str`, `hex`, `to_array`, and
  binary files (`read_bytes`, `write_bytes`), on both backends
- [x] The fuzzer uses bit operations; property tests generate bytes

## M17: Standard library: text, collections and the system (v0.18)
- [x] Text: `replace`, `to_upper`, `to_lower`, `chars`, `join`, and floats with fixed decimals
- [x] Arrays: `sorted` (stable) and `reversed`
- [x] The system: `eprint` (stderr kept in goldens), `exit`, `env` (given by a golden's `.in`)
  and `list_dir` (with writes kept in memory), on both backends

## M18: Publishing (v0.19)
- [x] Every crate packages for crates.io (`anvil-lang` and `anvil-lang-*`) and passes
  `cargo publish --dry-run`; a binary built from the packages alone works
- [x] Docs site (`anvil docs`), contribution guide, changelog, CI workflow (Windows and Linux)
- [x] Published at github.com/Pixiliated/anvil (v0.50); CI passes on Windows and Linux
- [ ] The upload to crates.io, which is the owner's to make

## M19: A standard library in Anvil (v0.20)
- [x] `std` modules written in Anvil and built into the compiler, imported as `import std.list.{map};`
  from any file: `std.list`, `std.set`, `std.text`, `std.math`
- [x] Each has tests and property tests, and is part of the repository's project, so verify holds
  it to the same rules as any code (every function tested, canonical layout)
- [x] `anvil std` (modules and their pub items, or one module's source), a docs page, `\r` in strings

## M20: Parallel work (v0.21)
- [x] `xs.parallel_map(f)`: a map over worker threads with the result of a map in order; `f` must
  be pure (E0416), so the result is the same on every run and on both backends
- [x] A panic reports the first element that panics, as a loop would; elements, results and
  captures of any type; nested parallel work; `ANVIL_THREADS` sets the number of workers
- [x] The fuzzer uses it, so the backends are compared on it

## M21: Branch coverage (v0.22)
- [x] The `unreached` lint in verify: an `if` or `else` block, match arm or loop body of a function
  that runs, which no test or golden-checked main takes; `allow unreached "why"` with stale allows
- [x] Counted in the interpreter by markers the checker puts at the start of each branch (native
  code ignores them); instances share their generic's branches, function literals count for the
  function around them, empty blocks are not branches
- [x] Per-file branch counts in `verify --json` and the review sheet; the gaps it found in the
  standard library and the corpus are covered by new tests

## M22: Mutation testing (v0.23)
- [x] `anvil mutate FILE [--only NAMES]`: operator, literal, `!`/`-`/`~` and call-statement
  mutants, each run against the tests and goldens of the file and of every project file that
  imports it, with step budgets from the unchanged run; CLI and MCP
- [x] Killed, survived and invalid mutants with what killed each; `allow mutants "why"` for
  equivalent ones, stale when nothing survives; an `anvil explain mutants` entry
- [x] The standard library is mutation-clean: the survivors it found have tests or reasoned allows

## M23: Contracts checked without tests (v0.24)
- [x] The `contract` lint in verify: each pure function with a requires or ensures is called on
  100 generated arguments; one its requires accept that makes it panic or break its ensures is
  a finding, shrunk and shown as Anvil values; so are calls past a million steps and requires
  that accept nothing; `allow contract "why"` with stale allows
- [x] Overflow of i64 counts as excluded input; functions with effects or function parameters
  are listed as unchecked in `verify --json`
- [x] What it found is fixed: `pow` by squaring (it looped `exp` times), the projectile
  example's missing requires (negative mass, zero `dt`)

## M24: Documented interfaces (v0.25)
- [x] Doc comments: the `//` lines above an item, field or variant, shown with the signature by
  outline, std, type-at, completion, hover and the docs site
- [x] `// example: EXPR` doc lines are tests of the file, checked and run like any test (both
  backends, coverage, mutation testing), with errors reported in the comment
- [x] The `undocumented` lint for pub items; the standard library and the corpus modules are
  documented, the standard library's functions with examples

## M25: API goldens (v0.26)
- [x] `anvil api [FILE]`: each file's public API, one sorted line per pub item, docs left out,
  against the approved `golden/FILE.api`; added, removed and changed items
- [x] `anvil api approve FILE` (removes the approved API when no pub items are left); CLI and MCP
- [x] verify reports every difference and unapproved APIs, naming the project files a removal or
  change breaks; the standard library's and the corpus modules' APIs are approved

## M26: Step bounds (v0.27)
- [x] `steps EXPR`, the last contract clause: an i64 of the parameters bounding a call's steps
  (statements and loop iterations, callees included); `steps` stays a name everywhere else
- [x] Checked by the contract lint on generated arguments, never at run time (native code does
  not count steps): a call over its bound is a finding, shrunk; arguments bounded beyond what a
  check may run are not run
- [x] Bounds on the standard library's `sum`, `concat`, `unique`, `pow`, `gcd`, `repeat` and
  `words`, approved as part of their APIs

## M27: Cost curves (v0.28)
- [x] `anvil cost FILE [--only NAMES]`: each pure function on 200 generated argument lists of
  growing size, its steps fitted as constant, linear or quadratic in one parameter's size; the
  steps at each size and the tightest `steps` clause that holds, ready to paste; CLI and MCP
- [x] Bounded functions are checked on wider arguments (up to 40 long, not 8), and a bound that
  grows slower than the steps it bounds is a contract finding, though it holds for every size
  checked

## M28: Memory (v0.29)
- [x] Bytes allocated, counted by the interpreter by a fixed model (lengths of new text, 8 per
  array element, 16 per map entry, copies of shared values), per call and per function
- [x] `profile` shows each function's bytes; `cost` fits bytes like steps (with the triangular
  `n * (n + 1) / 2` of repeated copying) and suggests `allocs` clauses, measuring past bounds
- [x] `allocs EXPR`, a contract clause checked by the contract lint like `steps`, outgrown bounds
  included; a call one step over its `steps` bound is now caught (it returned unreported)
- [x] The standard library's text functions made linear in memory: `repeat` (2,259,840 bytes at
  its costliest call, now 16,640), `pad_left` and `pad_right` (quadratic in width), `words`
  (a str per character); their bounds approved as part of their APIs

## M29: In-place text building (v0.30)
- [x] `s = s + a + b` on a str or bytes local whose parts do not read it appends in place while
  the local holds the only reference: growable text in the runtime (room that doubles), one
  rule (`ir::append_parts`) for both backends; shared text is copied first
- [x] The byte model counts appends as the runtime does, so `profile`, `cost` and `allocs` stay
  true; prepending is still quadratic, and is the example of repeated copying
- [x] A corpus program for aliasing, sharing, self-reference, chains and bytes; the fuzzer
  appends; building 400,000 characters natively takes 12.3 s by copying and well under 0.1 s
  by appending

## M30: Moves (v0.31)
- [x] The last read of a variable moves its value (`ExprKind::Move`, marked by one liveness
  pass, `moves::mark`, through loops, branches, break and continue): the receiver may hold
  the only reference, so `xs = add(xs, x)` changes `xs` in place in both backends; values
  `ensures` reads never move
- [x] `profile` shows, per function, the bytes copied because a value was still shared when it
  changed, so the copies a move would avoid are found by measuring, not by reading
- [x] A corpus program (kept copies, later reads, loops, branches, closures, structs, enums,
  ensures) on both backends with the leak check; the fuzzer hands values to calls and back;
  100,000 updates natively take 18.8 s when a copy is kept and 10,000,000 take 0.5 s moved

## M31: Moves out of places (v0.32)
- [x] The last read of a field or an element moves too (`ExprKind::Take`, marked by the same
  pass): when the statement writes the place again (`s.items = add(s.items, x)`,
  `rows[i] = add(rows[i], x)`), or the value holding it is dead and the place is reached by
  fields (`s = State { items: add(s.items, x), n: s.n + 1 }`); places that may be the same
  (another index, the place read twice, a place around it) are still shared
- [x] Both backends take the value and leave the place empty, reached as a write would reach it
  (arrays on the way made unique), so a place left empty by an early `?` return is released
  with its value; the byte model and `profile` count the same
- [x] A corpus program (fields, rebuilt structs, elements, fields of elements, kept copies,
  same-element indices, early returns, maps, text and bytes) on both backends with the leak
  check; the fuzzer updates fields, rebuilt structs and elements; `cost` finds field and
  element updates linear; 10,000,000 field and element updates natively take 0.5 s, 100,000
  with a copy kept take 69 s

## M32: Copies located (v0.33)
- [x] Calls, assignments and in-place changes (`push`, `pop`, `set`, `remove`) carry their
  site; the interpreter counts each copy of a shared value at the site that made it, and by
  the call the function was running for
- [x] The move pass lists each call's arguments read from variables and places, and why each
  is not moved (`Program::handed`): named again, read again later, a place the statement may
  write, an element not written back, read by `ensures`
- [x] `profile` lists the copy sites, costliest first, with their lines, and under each the
  calls that handed the shared values in and what their arguments did, in text and `--json`
  (`copies`); a corpus test pins the site, the call and the reason

## M33: Text appends everywhere (v0.34)
- [x] `a + b` appends to `a`'s text when `a` is handed over (a move or a take) or itself such an
  append (`ir::concat_appends`), in both backends: `return s + x`, `p.name = p.name + x` and
  `s + a + b` on a moved `s` grow text in place, so building text in a field or through a
  function is linear
- [x] The byte model knows which text has room, as the runtime does (text made by appends; kept
  across `to_bytes` and `to_str` when the old value is gone): the first append to other text
  counts the copy the native code makes, closing the gap left in v0.30
- [x] Tests are move-marked like functions, so they run as functions do and `profile` gives
  reasons for their calls
- [x] A corpus program (fields, bytes, functions, chains, kept copies, static text, conversions,
  a test) on both backends with the leak check; the fuzzer appends to text in fields; `cost`
  finds text built through a function linear and counts the first copy; natively 10,000,000
  field and function appends take 0.84 s, 100,000 with copies kept 1.5 s

## M34: Usage baselines (v0.35)
- [x] `golden/FILE.usage`: the steps, bytes and copied bytes of each run of a file (main under
  its golden's input, each test), approved like goldens; `anvil usage` compares, `anvil usage
  approve` stores (every changed file without a FILE), in the CLI and over MCP
- [x] `verify` reports any growth, a run not approved yet, one that no longer runs, and a file
  with runs but no approved usage; less passes and is listed so the gain can be approved
- [x] Every corpus program, example and standard library module has its usage approved, so a
  change to the compiler that costs programs more is found: with moves switched off, 11 of 73
  files fail (place_moves.anv's bytes grow from 256,633 to 920,136,769)

## M35: Native measurement (v0.36)
- [x] The runtime counts what objects ask of the heap when `ANVIL_MEASURE` names a file: bytes
  asked for, the most held at once, objects made
- [x] `anvil measure [FILE]` builds and runs programs under their goldens' input, one worker at
  a time, and shows those numbers and the time beside the interpreter's counts, in the CLI and
  over MCP
- [x] Native memory is tested, not only timed by hand: moved updates and text in a field are
  linear, kept copies quadratic, a loop's temporaries are given back, and one small program's
  numbers are pinned exactly
- [x] What it found: each `{part}` of an interpolation built a whole new string, so one with many
  parts was quadratic. It now allocates its result once (floats_sweep.anv: 120,002 heap bytes
  to 49,842, 2,080 objects to 960)

## M36: Dead values let go (v0.37)
- [x] A local lets go of its value when nothing can read it again (`Stmt::Drop`, not a step):
  after the statement that read it last, at the start of a branch that does not read it, after
  a loop that did; never what `ensures` reads
- [x] Moves in conditions: the condition of an `if`, what a `match` or `for` is over; what a
  `match` or `?` was over goes once the payload is out, so the payload is not shared with it
- [x] A corpus program on both backends with the leak check; native peak is tested from real
  heap numbers (two big arrays in turn peak at one, in seven shapes of last read); across the
  corpus peak falls 5%, place_moves.anv's by half (262,240 to 131,229 bytes)

## M37: Proving ground (v0.38)
- [x] Three fresh agents, given only the v0.37 binary, wrote a JSON query tool, a Lisp interpreter
  and a warehouse simulation, each to a clean `verify --native`, and logged what cost them time
- [x] Bugs: a crash on a byte-order mark or a wide character outside a string; an `allow contract`
  called stale when its contract could not be checked at all; a native stack overflow ending the
  program with no word (now the same panic as the interpreter's, in workers too)
- [x] Names can be reused side by side (match arms, two loops); the only field of a variant takes
  any name (`Some(x)`, `Err(_)`); one arm can name several variants (`A | B => { }`)
- [x] `panic(message)`, whose branches need no test; `std.expect`; raw strings in backticks;
  `print_raw`; `read_stdin`
- [x] Hidden copies gone: `f(s) + x` appends, and an argument handed over is evaluated last, so
  `xs = add(xs: xs, x: xs.len())` does not copy
- [x] `mutate` runs mutants side by side, each only against the runs that enter its function, with
  a step budget per run (the old one came from the last test alone, so a bigger test falsely
  "noticed" every mutant), stops at the first that notices, and says how far it is on stderr
- [x] Contracts tying arguments together are reached: if too few inputs pass `requires`, more try
  small numbers within the arrays' lengths
- [x] Files in `golden/` that belong to no program are found (all three agents misnamed the input
  file and approved a run without it); `measure` takes arguments and `--input`; errors point at
  `std` functions and at the line missing its `;`; `--help` is not an error

## M38: Proving ground, second round (v0.39)
- [x] Three fresh agents, given only the v0.38 binary, wrote a Markdown converter, a chess move
  generator and a SQL engine over CSV, each to a clean `verify --native`, with no compiler bug found
- [x] What the first round asked for: `for x in xs` hands out the elements of an array nothing else
  holds; constants; `profile` by line, and naming the call further up that kept a reference; `cost`
  on struct fields, one generic instance and logarithms (`bit_len`); `measure --native-only`
- [x] A failed `assert` on numbers, booleans or text shows both sides, on both backends (the most
  costly thing in two of the three logs)
- [x] `let x: T = e else { ... };` and `if c { a } else { b }` as a value, so a choice or an unwrap
  needs no placeholder `var`; a variant named alone in an arm ignores its fields; character literals
- [x] `allow mutants` on one statement; constants are mutated; failing tests hold back the coverage
  lints; errors saying the same thing are counted, not repeated; `usage` shows numbers before the
  first approval; a golden input at the wrong depth is named when approving; the spec shows how a
  test declares effects

## M39: Speed of the loop (v0.40)
- [x] The interpreter, which every test, golden, `verify` and mutant runs on, is about three times
  faster on six real programs, with every approved step, byte and copy count unchanged: reads in place
  instead of copies, fields shared until written, frames used again, numbers and truth without going
  through a value, and the common cases out of the one large function
- [x] `mutate` runs only what runs the mutated statement, and says when nothing does
- [x] `verify` checks files side by side
- [x] A failed `assert` on arrays, structs and the like says what they were, in a test
- [x] `s.find_from(t: x, at: i)`; a `testkit.anv` shares test helpers without being an API

## M40: Run speed (v0.41)
What the benchmark against Rust, C++ and Java found: right answers everywhere, the fastest builds, the
slowest programs, and agents spending their effort working around that.
- [x] Big maps find keys by hash and stay sorted for whoever looks: a map with 312,527 keys built in
  a fraction of the time; order, equality and value semantics as before
- [x] Small objects come from per-thread pools, so a program that allocates is no longer limited by
  the system's allocator; objects are counted for leak checks only when those run
- [x] Reference counts, array growth, shifts and byte reads are inline, with the runtime on a cold path
- [x] An array known to have one owner needs no check before a write, which also keeps a loop's
  values in registers; length and storage are not read again after a write to an element
- [x] Small functions are inlined
- [x] `find`, `split` and turning integers into text are faster, and output goes out in larger pieces

## M41: Run speed, second pass (v0.42)
Agents in the benchmark tried speed-ups blind, build after build. This gives them the measurement, and
takes the next layer of cost out of plain code.
- [x] `anvil hot FILE`: a compiled program's time by function and by what the runtime does for it, from
  samples of the real run, and which arrays a loop keeps checking for a second owner
- [x] A local that passed a bounds check stays a good index until it or the array changes, and a counter
  up to an array's length needs no check at all
- [x] A counter plus 1 cannot overflow; adding a number takes one compare-and-branch
- [x] `rows[i][j]` reads without touching the reference count of the row
- [x] Small arrays made at their full size are one allocation, with their elements beside their header
- [x] A file is read straight into its text, at its known size

## M42: Run speed, third pass (v0.43)
Fewer checks repeated round after round, and a way for agents to tell a real gain from a lucky run.
- [x] A loop sure to write an array checks for a second owner once, before it starts, and copies only
  what its first round would have copied
- [x] A map finds the key it just found without hashing it again
- [x] `anvil compare A B`: which of two programs runs faster, on one fast core, and whether that is more
  than the runs move on their own; output must match
- [x] Workers running out of stack at once report it once

## M43: Release backend (v0.44)
Rust and C++ are compiled by optimizers far stronger than Cranelift; this hands Anvil's lowered
program to one, with nothing new to install.
- [x] `anvil build --release`: the native backend's lowered program as C, for the C compiler that
  comes with the linker (`cl /O2`, `cc -O2`); `--asm` shows the C
- [x] Three backends agree: `golden check --release`, `fuzz --release`; `compare --release` times
  release builds

## M44: Loops without checks (v0.45)
A release build's innermost loops run with no bounds or overflow checks when a test before them shows
none could fail, so the C compiler can take them apart.
- [x] `for` loops, and `while` loops counting up to a limit by a fixed step, tested before they start
  at their counter's first and last values; a loop that would stop part way runs as written
- [x] `--asm --release` says how many loops were cleared

## M45: What a release build reads again (v0.46)
A release build stops rereading what cannot have changed, and the runtime stops doing work for nothing.
- [x] A function keeps the length and storage of the arrays it indexes in loops in locals, read again only
  where the array is stored to, copied on a write, pushed to or popped from
- [x] Copying an array of numbers no longer walks its elements for references they do not have
- [x] A program writing to NUL is buffered as it is writing to a file
- [x] `anvil hot --release` samples what ships

## M46: Sums that cannot overflow (v0.47)
A release build works out what each integer can be, and leaves out overflow checks that could never fail.
- [x] From assignments, comparisons just passed, indices just checked, lengths, bytes, masks and remainders
- [x] `--asm --release` says how many sums were proved to fit

## M47: Bytes by the word (v0.48)
What the fastest programs in other languages do with bytes, written so an agent can find it.
- [x] `b.word_at(i)` reads eight bytes as one number
- [x] The specification says what actually makes a program fast

## M48: Proving ground, third round (v0.49)
- [x] Fresh agents rewrote the four slowest programs from the specification alone: every hidden test
  passes, and following its advice they came within 1.6x, 1.1x and 1.2x of Rust, from 2.6x, 1.7x and 2.0x
- [x] What they asked for: `trailing_zeros()` and `leading_zeros()`, numbers written straight onto
  growing text, a range end that may shift, and the advice in a section of its own
- [x] What round two asked for and did not get: describing a valid struct to the contract lint, so it
  need not be switched off; several goldens per program (both in v0.51); tuples stay out (DECISIONS, M38)

## M55: Proving ground, seventh round (v0.56)
- [x] Fresh agents built a log summary and a spreadsheet evaluator, and extended round six's JSON
  tool, from the specification alone; the log summary takes 0.75x Rust's time
- [x] What they found: no way to write raw bytes; no checked arithmetic; `fmt` dropping an allow;
  `golden check` hiding a changed case behind new ones; edge integers never paired
- [x] Smaller: `filled`, `build -o` directories and code names, one line per survivor
- [x] Left for next: an arm of several variants binding the field they share; `+` on arrays (asked
  twice); goldens of output that is not UTF-8 compare it as text (all in v0.57)

## M114: Bounds held in the tests (v0.115)
Every `steps` bound checked somewhere, including on code over memory and devices that generated
arguments cannot stand in for.
- [x] `verify` holds each call its tests make of a bounded function to its `steps` and `allocs`
  bounds, worked out apart from the run so its counts do not change; a call over is a `contract`
  finding naming the test and the call, and a function checked only there is `tested`
- [x] Kernel lint `unbounded`: a pub or exported function of a kernel module with no `steps` bound

## M113: Owned parameters (v0.114)
Hot state in Anvil arrays: a function that owns an array may change it in `noalloc` code, and the
compiler proves no write copies it.
- [x] `var` parameters: the call hands the value over unshared (copying in the caller if it must);
  E0342 for what cannot be one, E0343 for such a function used as a value
- [x] noalloc element writes and hand-overs proven owned on the IR after moves (`owned.rs`),
  following calls of functions that give back what they own; E0333 where they are not
- [x] Every backend, profile showing the noalloc functions copying nothing; the selfhost parser
  and formatter read `var` parameters

## M112: Kernel lints (v0.113)
What a kernel asks of its own code, held by verify: small fixed stacks, no floating point, no
allocation at its entries, and raw hardware access in a few named modules.
- [x] `[kernel] files` and `[kernel] hardware` in anvil.toml, checked against the project's files
- [x] `recursion` (named with its chain of calls), `float` and `allocating` in kernel modules
- [x] `hardware`: raw intrinsics only in the listed files; layouts and `raw_region` anywhere
- [x] Each allowed per function, stale allows reported; the selfhost knows the new lint names

## M111: Assembly and builds for a target (v0.112)
A freestanding program's own assembly beside its C, and the build compiled and linked for another
machine, so an embedder links one object, or gets a finished ELF.
- [x] `extern "cpu.S" fn ...`: assembly externs, shipped by freestanding builds (`asm_files`); in
  hosted runs and builds a call of one panics, the same on every backend
- [x] `--target TRIPLE`: the build compiled with clang (or CC) and linked with ld.lld or ld (or LD)
  into program.o, not position-independent, with `--cflags`; the symbols left undefined reported
- [x] `--link SCRIPT`: a final ELF by a linker script, static and with no C library; on Linux it runs
- [x] A program with no f64 has a runtime with no floating point (ANVIL_NO_FLOATS), so it builds
  with `-mgeneral-regs-only`

## M110: Layouts (v0.111)
Named fields at fixed places, so code that reads descriptors, registers and page-table entries says
which field it means instead of which shift and mask.
- [x] `layout Name { field: WIDTH at BYTES, ... }`: fields of raw memory, 8 to 64 bits, read and
  written through `Name.field(at)` and `Name.set_field(at: a, value: v)`, with `Name.size()`
- [x] `bits Name { field: WIDTH at BIT, ... }`: fields of an i64, any width, through the pure
  `Name.field(x)` and `Name.with_field(word: x, value: v)`
- [x] E0418 (widths, offsets, overlaps) and E0419 (no such field); layouts imported like types
- [x] Every backend, the selfhost parser, formatter and declarations reading them

## M109: Hardware intrinsics (v0.110)
Raw memory, atomics and I/O ports for kernels and drivers, with the same meaning in the interpreter
(on simulated memory) as on hardware, and a way to keep their effect inside a function.
- [x] The effect `hw`; loads and stores of 8 to 64 bits (volatile, little-endian, unaligned allowed),
  `atomic_load`, `atomic_store`, `cas`, `fetch_add`, `fence`, `pause`, `port_in*`, `port_out*`, and
  `raw_region` for memory to test with; arguments checked before the access on every backend
- [x] `sealed fn` (E0335, E0336), listed by `verify` and `review`; summing, `cost` and the contract
  lint treat a function that reaches one as touching hardware
- [x] The interpreter's raw memory: regions at fixed addresses, any other address a panic; ports
  simulated alike in the interpreter, hosted builds and the host embedding
- [x] Native builds call the intrinsics (Cranelift cannot merge them); release builds write them
  inline as volatile and atomic C; freestanding builds reach ports through two hooks
- [x] The corpus on every backend, and the selfhost parser and formatter reading `sealed fn`

## M108: Floats as text without libc (v0.109)
- [x] Shortest round-trip printing and correctly rounded parsing in anvil_core.c, every backend
  agreeing with the interpreter; floats as text allowed in freestanding builds

## M107: Freestanding builds (v0.108)
Programs that run with no operating system or C library beneath them, for kernels and other
embedders: the runtime takes what it needs from a few hooks, and the corpus agrees on a third backend.
- [x] The object runtime's messages written without snprintf, so it needs no C library for them
- [x] The runtime in two files: anvil_core.c (objects, text, arrays, maps, sorting, integers) and
  anvil_host.c (output, threads, files, the clock, floats as text, main); programs behave as before
- [x] anvil_free.c (no libc) beside them, and panics that write their message in pieces, allocating
  nothing outside parallel workers
- [x] `anvil build --release --freestanding -o DIR`: the program's C, the runtime, anvil_embed.h (the
  hooks and the entry points) and build.json (needed hooks, exports, required C flags)
- [x] `export fn` in the root file, called from C and assembly by its own name (E0804-E0806)
- [x] E0807 for what a freestanding build lacks: files, args, env, stdin, floats as text
- [x] The corpus, fuzzing and the leak check on a freestanding backend through a host embedding
- [x] Linked with no libc on Linux x86-64: only the hooks are undefined, and the program runs

## M106: Enums, match and what leaves (v0.107)
- [x] selfhost/bodies.anv checks variants, `match` (arms of several variants, the fields each binds,
  every variant handled), `let ... else` and assignments with `else`, `?`, and taking parts, as the
  compiler does, IR and errors
- [x] The bodies comparison prints the IR's matches (each arm's variants, bindings and body), `?`
  and the parts taken; 339 files of the repository reach their bodies (from 251), the Anvil
  checker's own among them, 722 of 800 generated programs, each of fifty errors in at least
  ten; 77 deliberate breaks of this layer kept, all caught (the files that are the checker left out of
  their comparison, as a break changes their own dump)
- [x] Quicker for it: text compared with a literal in place, its length and then its words, with
  no count and no call; the Anvil bodies 1.19x as fast, 1.16x the compiler's time (from 1.36x)
- [ ] Left: a call still passes each word of the checker it reads (`K.name` takes 56): passing
  those in place is what lies between the Anvil bodies and the compiler's
- [ ] Next: function literals, then the bodies of generics and interfaces; then moves

## M105: Methods and built-in functions (v0.106)
- [x] selfhost/bodies.anv checks calls of the built-in functions, the constructors of Option and
  Result, the built-in methods of numbers, text, bytes, arrays and maps (those that change a value
  in place on places), and methods of the program's structs, as the compiler does, IR and errors
- [x] The bodies comparison prints the built-ins' IR (each with the messages and sites it keeps),
  the methods that change a value in place and the constructors; 251 files of the repository reach
  their bodies (from 54), 762 of 800 generated programs, each of forty-four errors in at least
  ten; 57 deliberate breaks of this layer kept, all caught
- [x] Fixed on the way: `print()` crashed the checker; a chain of 300 `||` overflowed the stack of
  `anvil` (30 in a debug build), which now works on a thread with a deep stack
- [x] Quicker for it: the tables of names and signatures grow in place instead of being copied whole for each function declared (about 11x fewer bytes copied); the Anvil bodies take about 1.6x the compiler's time on programs with methods and built-ins
- [ ] Left: the checker's state of about seventy words, copied in and out of each call where the
  compiler passes one reference, is still most of what lies between them
- [ ] Next: enums and `match`, then `?`, `let ... else`, taking parts, function literals and the
  bodies of generics; then moves

## M104: Bodies, statements and expressions (v0.105)
- [x] selfhost/bodies.anv checks the bodies of each module's functions and methods, and the root's
  tests, after its declarations, building the IR the compiler builds (each local numbered, each
  expression typed, the blocks counted for coverage): statements, expressions, operators with
  units, struct literals, calls of declared functions and function values, effects, `noalloc`,
  contracts, unused locals, constants and imports, main and tests, with every error, note and fix
- [x] crates/anvil_cli/tests/selfhost.rs prints the compiler's IR of every function and test and
  compares it with bodydump.anv's on every `.anv` file of the repository (54 reach their bodies;
  the others say what they use that is left to a later layer) and 800 generated programs of three
  files (747 reach them), natively and interpreted, and requires each of forty errors in at least
  ten programs; 77 deliberate breaks kept, all caught
- [x] anvil_front: `body_program` and `check::body_modules`, checking up to the end of the bodies
- [x] Quicker for it: numbers kept as numbers in the IR until printed, built-in and standard names
  looked up in a set and a map made once, smaller state for a body; the Anvil bodies 1.26x as
  fast, from 1.82x to 1.44x the compiler's time
- [ ] Left from writing it: a call of the checker carries its state of about seventy words in and
  out, where the compiler passes one reference; it is most of what is left between them
- [ ] Next: methods and built-in functions; then enums, `match`, `?`, `let ... else`, taking parts,
  function literals and the bodies of generics; then moves

## M103: Generics and interfaces (v0.104)
- [x] selfhost/declare.anv declares interfaces, generic structs, enums, functions and methods as
  checking does: type parameters and constraints, generic types instantiated for the types named
  (instances filled once a shape is known, E0704 for ever larger ones), constraints and interfaces
  checked at each use, E0700, E0702, E0703, E0800 and the E0201 and E0307 of generics; each
  module's lines list its generics, interfaces and the instances its declarations made
- [x] crates/anvil_cli/tests/selfhost.rs compares it with the compiler on every `.anv` file of the
  repository (416 reach their declarations, none left to a later layer) and 800 generated programs
  with generic and interface pieces whole and broken, native and interpreted, and requires each of
  twenty-one errors in at least ten programs; 70 deliberate breaks kept, all caught
- [x] Four compiler bugs found writing it, each with a test: an interface constraint checked
  before the module's methods were recorded (a wrong error) or its interfaces resolved (no error),
  a panic on a type parameter without the interface a generic needs, and a hang on a generic
  doubling its arguments at each instance (stopped at 256 types)
- [x] Quicker for it: release builds take results handed back unchanged, and parameters then
  unread, out of calls (passthrough.rs), and take out of the C what can never run (tidy.rs); the
  Anvil declarations from 14.7 ms to 9.8 ms against the compiler's 6.8-7.2 ms (359 programs of
  one file, best of 30 rounds, the three taken in turn on a busy machine)
- [ ] Left from writing it: tried and not kept, as it measured nothing: borrowing a parameter whose
  last read takes text out of it (`show` copies a whole type first, so it stayed owned)
- [ ] Next: the bodies of functions

## M102: Declarations (v0.103)
- [x] selfhost/declare.anv: what checking does with each module's declarations, in the order the
  modules are checked: its imports, units and aliases, structs, enums, functions, methods and
  constants, every type they name resolved and every constant worked out, then what its pub items
  show, with every error the compiler's declarations give; selfhost/declaredump.anv prints the
  errors, each fix's edits and every item as it resolved
- [x] crates/anvil_cli/tests/selfhost.rs compares it with the compiler on every `.anv` file of the
  repository (358 reach their declarations) and 600 generated programs of three files (whole and
  broken declarations, imports of names declared, private, missing and near misses), native and
  interpreted, and requires each of fifteen errors in at least ten programs; it agreed on its
  first comparison, and the 33 deliberate breaks kept are all caught
- [x] Quicker for it: release builds keep a local that is null on every way to a join out of the
  join (one zero, dead blocks of zeros, ends that read only references), which took the Anvil
  declarations from 3.1x the compiler's time to 1.34x (3.43-3.58 ms against 2.56-2.66 ms for the
  repository's 337 programs of one file, best of 30 rounds, taken in turn on a quiet machine)
- [ ] Left from writing it: tried and not kept, as neither measured: a literal array of constants
  (text too) as one static array, built-in names tested with no list; types kept by number in
  three more maps was slower, the checker being passed whole (22 words) to and from every call,
  which is most of what is left
- [ ] Next: generic items and interfaces, then the bodies

## M101: Checking, up to the types (v0.102)
- [x] selfhost/check.anv: the program read as the compiler reads it before checking types (the
  root and its modules depth first, the standard library, E0601 with why a file cannot be read,
  E0605 with the cycle, module names from the root's directory, the order to check them in), the
  doc examples of every function (E0100), and each error written as `anvil check` writes it;
  selfhost/checkdump.anv prints it
- [x] crates/anvil_cli/tests/selfhost.rs compares it with the compiler on every `.anv` file of the
  repository and 800 generated programs (up to five files in two directories, imports forward,
  back, missing and of the standard library; whole and broken items; examples of every shape),
  native and interpreted; it agreed on its first comparison, and deliberate breaks are caught
- [x] Every selfhost file checks on its own
- [ ] Left from writing it: a file that cannot be read is said in the test's own words, as
  `FileError` does not carry the system's message; no way to list a directory, so the standard
  library's module names are written out
- [ ] Next: the declarations (units, structs, enums, signatures, constants), then the bodies

## M100: Anvil in Anvil (v0.101)
- [x] selfhost/lexer.anv: the compiler's lexer written in Anvil, every token, span, error, note
  and fix; selfhost/lexdump.anv prints them
- [x] selfhost/parser.anv: the compiler's parser written in Anvil on that lexer, the whole syntax
  tree with every span, every error with its notes and fixes, and recovery at the next item;
  selfhost/parsedump.anv prints them
- [x] selfhost/formatter.anv: the compiler's formatter written in Anvil on that parser, every
  layout rule, comment, E0111 and E0110 with its notes and fix; selfhost/fmtdump.anv prints them
- [x] crates/anvil_cli/tests/selfhost.rs compares each with the compiler's, byte for byte, on every
  `.anv` file of the repository and 4,000 generated texts (lexer pieces; items and statements,
  whole and broken; the repository's programs with their layout disturbed), the native build on
  all of them and the interpreter on the selfhost sources and 200 of the texts; all three agreed
  on their first comparison, and deliberate breaks of each are caught
- [x] Quicker for it: built for release, the Anvil formatter formats the repository in the
  compiler's time (231 ms against 234, best of 25 runs taken in turn), the parser in 1.05x its
  time and the lexer 1.18x (tokens as numbers in flat arrays, keywords by length, no array built
  per call); selfhost/timing.anv times all three
- [x] Release builds of programs of many structs about 4x as fast to build (fresh lets, `?`
  moving its value, small-argument copies only where they pay, eight C compiler threads); no call
  to retain or release a literal's text
- [ ] Left from writing them: no constant arrays; `fmt` puts a `for` over a long array, a long
  `||` chain and a chain of methods on a call each on one line (up to 346 columns); the compiler
  trims `{ }` in strings with Rust's Unicode whitespace where `s.trim()` takes ASCII only, and
  writes a float in "found float" with Rust's text (`2`, not `2.0`); a `{` token is written
  `"{{"`; with no catch-all arm, a question asked of a token is an eight-arm match; an enum lays
  every variant's fields side by side (a token is ten words); `?` only on a whole `let` value; no
  let-else that keeps the error; the C compiler's time still grows faster than a function's size
  (a parser's `fn_decl` 80 s of the 3 minutes); the lexer 1.18x the compiler's time, where
  punctuation and keywords as literals (no text made for a token) and freeing an array's text
  without a call each measured no difference
- [ ] Next: the checker, the largest part, compared the same way

## M99: Places inside a product (v0.100)
- [x] `r * k` and `r * k + c` below an `h * w` worked out before keep no overflow check, from `<`
  between locals and range loops' ends; routes 1.11x as fast, 1.08x Rust's time
- [ ] Left for next: approve the sixteen on a quiet machine; the maps 1.12x Rust's (a lookup
  reads its table and then its element, two misses where Rust's control bytes stay in cache;
  filling the table to 7/8 was slower); a pipeline 1.2x (reloads through possibly shared arrays,
  a length stored each push, a closure's captures loaded each call, not its overflow checks);
  comma-separated numbers 1.2x C++'s time; Fibonacci 1.1x Rust's

## M98: Tests against the length (v0.99)
- [x] A test that `l + c < n` leaves out the checks of `xs[l + j]`, `j` up to `c`, carried
  through copies, `a * l + b`, counted steps and both branches of an `if`
- [x] std.heap's `remove_least` walks to the bottom by the lesser child and lifts the last value
  back; routes 1.11x as fast, 1.13x Rust's time
- [x] Left for next: moved to M99

## M97: Eight at once, multiples without division (v0.98)
- [x] Float loops run eight rounds at once while eight are left; matmul 1.3x as fast, 0.86x
  Rust's time
- [x] `x % d == 0` and `!= 0` with a constant `d` take no division; pipeline 1.06x as fast
- [x] A push that is its loop's only use of its array keeps the length as it goes
- [x] Left for next: moved to M98

## M96: Locals that step (v0.97)
- [x] An index made of a local stepped by one at most once a round is cleared by a test before
  the loop; a cleared index bounds its local as a checked one does; `n - k` in a branch alone
  takes no branch
- [x] `sort_by` sorts runs of 4 with no branch; records 1.2x as fast, 0.92x Rust's time
- [x] Left for next: moved to M97

## M95: Fields found in one pass (v0.96)
- [x] A split on one byte into a local that only reads its fields finds them in one pass, the
  text's count raised in one step for all of them
- [x] Elements held elsewhere lose a count without a call when their array goes; one pool, found
  without a thread-local read, until a thread starts; comma-separated numbers 1.2x as fast,
  1.2x C++'s time (was 1.5x)
- [x] Left for next: moved to M96

## M94: Calls of themselves summed in a loop (v0.95)
- [x] A pure function of numbers returning a part plus a call of itself loops instead, keeping the
  sum; any running sum below 0 works the call out again as written (same value, same panic)
- [x] Tests that only return go again at the loop's top: MSVC lays it out tested at its end;
  Fibonacci 1.5x as fast, 1.1x-1.3x Rust's time
- [x] Left for next: moved to M95

## M93: Merges from both ends (v0.94)
- [x] `sort_by` merges two runs of a length from both ends at once; a pair whose ends do not meet
  (a comparison that does not order) merges forward again: records 1.13x as fast on an idle
  core, 1.17x Rust's time (no faster while the machine is busy)
- [x] Measured: the merge's three bounds checks a step cost nothing measurable (taken out by hand
  in the C: within 1%), so they stay
- [x] Left for next: moved to M94

## M92: Indices bound their locals (v0.93)
- [x] A local given a checked index is 0 or more and below a length, at its loop's next round too;
  a true test ran both sides of its `&&`; quotients and remainders no larger than what they divide
- [x] The heap's sink and a grid's neighbours keep no overflow check: Dijkstra 1.12x as fast,
  1.19x Rust's time
- [x] Measured: a merge from both ends (no faster: not latency-bound here; measured again in M93)
- [x] Left for next: moved to M93

## M91: Shared across copies (v0.92)
- [x] matmul against v0.85 build for build: within 4% (no regression; the machine moves Rust)
- [x] clang-cl measured against MSVC on the sixteen: about even, so MSVC stays
- [x] A `let` reading an inner written-out loop's variable: worked out once per constant and
  shared by the outer copies; the Game of Life from 1.1x Rust's time to 0.78x
- [x] Left for next: moved to M92

## M90: Worked out once (v0.91)
- [x] Probes: breadth-first search (1.05x Rust's time), three-way recursion (1.1x), text-keyed
  counting (0.46x), bit work (0.79x)
- [x] A `let` that every written-out copy works out the same: worked out once, so a panic comes
  where it did; the Game of Life from 1.49x Rust's time to 1.1x
- [x] Left for next: moved to M91

## M89: Loops over constants, searches that return (v0.90)
- [x] Probes: Game of Life on nested arrays (2.44x Rust's time), a search returning `Some(k)`
  (1.45x), text work (0.64x), a tuple-keyed map (1.2x), particles, a tokenizer and a table of
  sums (all about even)
- [x] Static arrays of constants for loops, written out when short; early-leaving loops cleared
- [x] `bench/life` in five languages: 1.31x Rust's time, 0.81x C++'s
- [x] Left for next: moved to M90

## M88: Comparisons without branches (v0.89)
- [x] Probes of code the benchmarks did not cover: a machine over enums (0.86x Rust's time), a sort
  by a comparison (4.9x), Dijkstra with a heap (1.3x)
- [x] Plain `&&`/`||` and number tuples' order with no branch; `sort_by` by runs and blocks
- [x] `bench/records` and `bench/routes` in five languages: 1.22x and 1.21x Rust's time
- [x] Left for next: moved to M89

## M87: Functions as values (v0.88)
- [x] A pipeline benchmark in five languages: `map`, `keep`, `fold`, `count` with closures
- [x] Copies of a function for the literals it is handed, calling them directly
- [x] Branchless `if c { n = n + k; }`; room for `[]` before a push loop; `keep` in place
- [x] The pipeline from 2.97x Rust's time to 1.22x (0.95x C++'s)
- [x] Left for next: moved to M88

## M86: Lines where they lie (v0.87)
- [x] A split loop's line only measured, parsed or split into views makes no text; its fields are
  views of the whole text (comma-separated numbers 1.05x as fast)
- [x] Left for next: moved to M87

## M85: Read where it lies (v0.86)
- [x] Split views: a split only indexed and parsed or measured makes no pieces; comma-separated
  numbers 1.09x as fast
- [x] `parse_i64`, `parse_f64`, `trim` borrow their text
- [x] Left for next: the line of a split loop (M86)

## M84: Nothing made for nothing (v0.85)
- [x] `[]` is one static empty array of its type: binary trees 1.58x as fast, 0.90x Java's time
- [x] Numbers written eight digits a step (1.23x as fast)
- [x] The twelve approved again: 0.94x Rust's time, 0.75x C++'s, 0.44x Java's, 0.03x Python's
- [ ] Left for next: C++ parses comma-separated numbers in about 0.65x Anvil's time (it reads fields
  where they lie); Rust's Fibonacci in about 0.64x (see M82); the maps of numbers and words
  1.1x Rust's

## M83: Fewer counts, honest timings (v0.84)
- [x] Elements passed to functions that only read them take no count (binary trees 1.06x to
  1.16x as fast)
- [x] `bench` watches the machine before each benchmark; `bench approve` refuses on a busy one
  unless given `--busy`
- [x] Measured and left: Fibonacci with one call made a loop (the overflow of its sums kept exact,
  as checked arithmetic needs): no faster with MSVC, whose calls cost little; releasing an
  object's last child by looping instead of calling: no faster
- [x] Left for next: approved again in M84; Java on binary trees closed in M84

## M82: More of what programs do (v0.83)
- [x] Three more benchmarks in all five languages: binary trees, Fibonacci, comma-separated numbers
- [x] Over the twelve: 0.99x Rust's time, 0.77x C++'s, 0.45x Java's, 0.03x Python's
- [x] Calls known small where they are made call the small version; an `if` that came out false
  says so; `for` over a split makes a piece a round; digits two at a time; `parse_i64` cheaper
- [x] Measured and left: maps holding their elements in the table (no faster: the processor runs
  the lookups of different keys at once, so the second read costs nothing)
- [ ] Left for next: Fibonacci takes 1.71x Rust's time, which turns one of its two calls into a loop
  by adding up in another order, something checked overflow forbids (the order decides which sum
  overflows); maps of many keys grow by rehashing (about a third of building the map of numbers);
  Java builds and drops binary trees in 0.79x Anvil's time (its collector frees young objects
  together, where Anvil frees each node as its count reaches zero); C++ parses the numbers in
  0.68x Anvil's time (it reads fields where they lie, where `split` makes each a text of its own)

## M81: Closer to C++ (v0.82)
- [x] Anvil from 0.97x to 0.93x Rust's time and from 0.77x to 0.75x C++'s over the nine
- [x] Loops call small-argument versions themselves when a test before them shows every round's
  arguments are small: the spectral norm from 1.33x C++'s time to 0.99x
- [x] Map lookups of the key after the last one found need no search
- [x] Left for next: the maps (measured in M82: the second read costs nothing)

## M80: Faster than Rust (v0.81)
- [x] Anvil from 1.06x to 0.97x Rust's time over the nine (geometric mean): faster than Rust
  overall, and on n-body and sorting; 0.77x C++'s, 0.34x Java's, 0.03x Python's
- [x] Appends in place in compiled code, borrowed pieces with no count; room before loops that
  surely push once a round; `&&`, `||`, `!` as jumps; `filled` of scalars at once
- [x] Sorting numbers by top byte, then each bucket in cache; map tables three quarters full; text
  keys put in order by their first eight bytes
- [x] Left for next: word counts and the map of numbers (carried to M81)

## M79: Faster than the other languages (v0.80)
- [x] `anvil bench`: programs timed against their Rust, C++, Python and Java versions, which must
  print the same, with approved ratios that fail a run losing ground; nine programs in `bench/`
- [x] Anvil from 1.52x to 1.06x Rust's time, 1.20x to 0.84x C++'s, 0.59x to 0.43x Java's and
  0.04x to 0.03x Python's (geometric means over the nine): faster than C++, Java and Python
  overall, and than Rust on n-body
- [x] `[bool]` a byte an element; `sorted()` by radix and in place; `sorted()` on tuples and arrays
- [x] Release builds: small-argument versions of integer functions, float loops two at a time
- [x] Found on the way: `parallel_map` workers could sort a shared map at once and corrupt the heap
- [x] Left for next: word counts, sorting and the sieve (all in v0.81)

## M78: What round eighteen asked for (v0.79)
- [x] Tuples as map keys and set members, ordered part by part, on all three backends (golden
  tuple_keys: 4000 random changes checked against a map keyed by text); `sorted()` of `[bytes]`;
  `Set[bytes]` was allowed already, the std.set note now says so
- [x] A map key written as a slice is looked up without making it: 2 million lookups over 1000
  names 1.44x to 1.11x Rust's time, over 100000 names 1.60x to 1.47x (the rest is cache misses)
- [x] `parallel_map` writes no shared count for what it only reads: borrowed captures, fields of
  locals passed to borrowed parameters, a lock-free per-element check; calls per candidate 4.3 s
  to 0.45 s of processor time on 12 workers (0.36 s on one), 4 million trivial elements 3.8 s to
  0.17 s
- [x] `usage` tells a cost per run from one that grows with the input
- [x] Found on the way: `anvil fmt` refused any function returning a function type (E0111)
- [ ] Left for next: map lookups over many keys miss the cache three times (a table holding a
  short key's bytes would make it one fewer); a captured value handed to a function that keeps it
  still costs every worker a shared count

## M77: Proving ground, eighteenth round (v0.78)
- [x] Fresh agents built rolling statistics (2 million readings, count, least, greatest and median
  of each key's last SPAN ticks) and nearest words (200000 words, 20000 queries within 2 edits),
  and gave round seventeen's tally `--min`, `--max` and `--where`, from the specification alone:
  137/137, 138/138 and 201/201 hidden tests; the statistics take 1.00x to 1.13x Rust's time, the
  words 1.00x to 2.40x, the tally 0.41x to 0.47x (its old modes no slower)
- [x] What they found: `for` could not take a tuple apart; a name declared twice also gave a type
  error from its uses; E0202's note for a parameter was two sentences spliced; nothing said how a
  call of one struct literal is laid out; no way to order indices by a key but packing and
  searching (half the statistics' time); `mutate` said 65 s left and took 9 minutes; `measure`
  gave only a wall clock on a busy machine; a captured value passed to a call in `parallel_map`
  made 12 workers write one count (24 to 33 s against 4 s)
- [ ] Left for next: no count written for values `parallel_map` shares (or for arguments a callee
  cannot keep); a map lookup by a slice of bytes without making a key; `Set[bytes]` and `sorted()`
  of `[bytes]`; usage telling a fixed cost from one that grows with the input; tuples as map keys

## M76: What round seventeen asked for (v0.77)
- [x] Arrays of ordered values ordered, element by element, a prefix first: a tally's keys
  (`[str]`) sort and go in a heap as they are
- [x] `steps-at-most: 2 x plain` in a golden case's input bounds its steps by another run's:
  round seventeen's "a via question costs at most twice a plain one" is now a check
- [x] A sample fn returning the tuple of a function's parameter types makes its arguments for the
  `contract` lint together, so parameters that must agree are checked
- [x] Looked into: a long call of one argument stays on one line, as the layout says; the
  scheduler's last design ran 1.06x as long as its second on a quiet core, its tuple compares
  alike, the rest memory that steps do not count
- [ ] Left for next: tuples as map keys; a property test's inputs made together as the contract
  lint's are

## M75: Proving ground, seventeenth round (v0.76)
- [x] Fresh agents built a job scheduler (2 million jobs, 100000 workers) and totals by group (3
  million rows in a million groups), and gave round sixteen's routes `via` questions and `--avoid`,
  from the specification alone: 143/143, 150/150 and 159/159 hidden tests; the scheduler takes
  0.96x to 1.06x Rust's time, the totals 0.41x to 0.50x, the routes 0.93x to 0.96x
- [x] What they found: `"\é"` crashed every command; no tuple in `let ... else`; a missing import
  also called names unused, with a wrong fix; a golden's stderr lost bytes that are not UTF-8;
  `golden add` wrote an empty argument an editor could break; `mutate` promised 65 s and took 11
  minutes; an allow on one constant hid a real mutant of the next; a usage finding named a 4-step
  run's +75% over 5504 more steps; `hot` gave no processor time on a busy machine; and, found
  checking the scheduler again, `usage` called every golden case gone while one case differed
- [ ] Left for next: arrays of an ordered type ordered (a tally's keys); a way to give the contract
  lint parameters that must agree (jobs that index into this text); a one-argument call over 100
  columns kept on one line; a check that one golden case costs at most twice another; why a native
  build with fewer steps ran slower (the scheduler's last design)

## M74: What round sixteen asked for (v0.75)
- [x] Tuples: `(A, B)` values, parts by place, `let (a, b): (A, B) = ...`, `(a, b) = ...`, and an
  order part by part; several results from one function come back in registers
- [x] `std.heap`, least first, over any ordered type: a tuple orders its entries
- [x] `verify --approve-usage`: one command for a usage change that was meant, instead of four
- [x] An array written under a test a loop never changes has its owner checked once, before the
  loop: round sixteen's machine ran 1.23x to 1.27x as fast with counts in the release build
- [ ] Left for next: that machine still runs 1.4x as long with its count as without in the release
  build, with no call left in its loop (MSVC on a 14,000-line function); the compiler doing the
  first write for writes the first round may not reach; tuples as map keys

## M73: Proving ground, sixteenth round (v0.74)
- [x] Fresh agents built shortest routes over 300000 places and 2 million roads (ties by fewest
  roads, then by names) and a spreadsheet (ranges over cells mostly undefined, cycles, overflow),
  and gave round fifteen's machine `pick` and `-c` counts, from the specification alone: 123/123,
  140/140 and 301/301 hidden tests; the routes take 0.96x to 1.05x Rust's time, the spreadsheet
  0.49x to 0.72x
- [x] What they found: a stale `allow mutants` named no test; a contract checked on 13 of 100
  inputs said only "held"; a golden case named `usage` sat beside the approved usage; `result`
  could not name a method; a layout difference stopped `test` and `run` (asked twice); a carriage
  return in a string literal passed unseen; tags and packing constants each needed an allow;
  `hot` blamed an array check for its function's whole share; nothing said what a `Map` costs or
  not to time through a shell
- [ ] Left for next: a write in a never-taken branch of a hot loop (the machine's count) made the
  release build 1.7x as slow; a heap in std, or ordering of structs; several results from one
  function; `verify` approving usage it was told to change

## M72: What round fifteen asked for (v0.73)
- [x] Bytes built in place: `b + s` appends text's UTF-8 bytes (interpolated numbers written
  straight on) and `x.to_byte()` one byte; ten million numbers and bytes ran 2.6x as fast as
  through `[i64]` and `bytes_of`
- [x] Natively, enum variants share field slots of the same types: one-`i64` instructions are 16
  bytes, not 48, and a machine over 3 million of them ran 1.73x as fast
- [x] `profile` names the line that reads an argument again and so keeps it from moving (in an
  `else`, or in a loop's next round); `profile --golden CASE`; `usage` gives that command for a run
  that copies more than approved
- [x] The interpreter makes `filled` and `range` in one go, counting the steps, bytes and branch
  runs of their loops: the machine's tests, 212 million steps, ran in 2.9 s instead of 102 s
- [ ] Left for next: the compiler doing the first write that gives a parameter one owner before a
  loop (round fifteen's machine did it by hand); `build` keeping the previous executable for
  `compare`

## M71: Proving ground, fifteenth round (v0.72)
- [x] Fresh agents built a stack-machine assembler and interpreter and a sudoku solver, and gave
  round fourteen's filler justified and quoted output, from the specification alone: 220/220,
  24/24 and 183/183 hidden tests; the machine takes 1.19x to 1.60x Rust's time, the solver 0.24x
  (a better search than the reference's)
- [x] What they found: no `count_ones`; `unit` as a name gave six errors that never said it is a
  keyword; what a passing test printed went nowhere; `hot` saw nothing inside `parallel_map`; no
  way to write bytes to stderr; `match` was a chain of compares; a doc above a two-line `allow`
  reason was lost; constants were linted against the spec; E0303 offered no fix for a new
  parameter (asked twice); `usage approve` ended as if it had failed; a golden argument's trailing
  space was invisible
- [x] Left for next: a growable byte buffer; variants sharing field slots (each `[Op]` element is
  48 bytes); a hint when a later read keeps a value from moving into a call that writes it;
  `filled` costing the interpreter a step per element (all in v0.73)

## M70: What round fourteen asked for (v0.71)
- [x] `xs.truncate(n)`: keep the first n elements, in place
- [x] A golden shows the bytes of each small file a run wrote (text, or hex beside ASCII), checked
  against its length and hash
- [x] `hot` names the lines time goes to, inlined code included, on both backends; its list of
  arrays checked in a loop gives each function's real share (it said 0.0%)
- [x] `mutate` says up front how long the whole run could take; `measure` says its time is a wall
  clock and names `-- ARGS` in the spec
- [x] Left for next: the E0303 fix (v0.72); naming the later read that keeps a field from moving
  and one `allow mutants` over several statements still open (M71)

## M69: Proving ground, fourteenth round (v0.70)
- [x] Fresh agents built a paragraph filler and an LZSS compressor, and gave round thirteen's
  matcher line numbers and case folding, from the specification alone: 104/104, 114/114 and
  130/130 hidden tests; the filler takes 1.29x Rust's time, the compressor 2.96x
- [x] What they found: an early `return g;` kept a later field read from moving, so a refactor
  copied the compressor's output buffer each flush (636,800 bytes in the golden that shows it);
  a failure inside a helper did not say where in the test; unapproved golden cases on one
  900-column line; `mutate` did not negate `if fold`; `compare` named one program in two modes
  alike
- [x] Left for next: a written file's bytes, `xs.truncate(n)` and `hot` by line (v0.71); the
  compressor's 3x is its design (DECISIONS, M70)

## M68: What round thirteen asked for (v0.69)
- [x] `m.get_or_set(key: k, value: v)`: one lookup to number names as they come
- [x] `mutate` lists survivors by kind, the likeliest test gaps first
- [x] `golden add --stdin-text TEXT`: a short stdin without a file
- [ ] Left for next: knowing a placeholder overwritten before any read, in fields and elements;
  `cost` over inputs a named sample fn grows (deep documents)

## M67: Proving ground, thirteenth round (v0.68)
- [x] Fresh agents built a regular-expression line matcher and a build order, and gave round
  twelve's formatter sorted keys and a chosen indent, from the specification alone: 163/163,
  88/88 and 262/262 hidden tests; the matcher takes 1.16x a lazy-DFA Rust's time, the build order
  0.68x
- [x] What they found: a failed assert cut bytes and structs before where they part, and did not
  say which side of an `&&` was false; mutate cut long values the same way; no `<` on bytes;
  E0202 did not point at the function that took the name; arguments cannot be any bytes
- [x] Left for next: a map's get-or-set, and survivors by kind (v0.69); placeholder fields and
  `cost` over depth still open (M68)

## M66: What round twelve asked for (v0.67)
- [x] `x = e else { }`: an assignment unwraps an Option or a Result as a `let` does
- [x] `allow` reasons over several lines
- [x] Parameters a function only reads are passed borrowed: no retain or release around a call,
  so small readers are inlined in release builds
- [x] E0110 says `anvil fmt` first; the spec says how fast the interpreter steps
- [x] Left for next: tuples stay out (DECISIONS, M66)

## M65: Proving ground, twelfth round (v0.66)
- [x] Fresh agents built a JSON formatter and a big-integer calculator, and gave round eleven's
  diff a context option, from the specification alone: 264/264, 94/94 and 372/372 hidden tests;
  the calculator takes 0.42x Rust's time
- [x] What they found: `profile --test` and `trace --test` crashed on a property test; no test
  said its steps; an assert added to a test failed `verify` as usage; `while true` with nothing
  after it was E0320; E0004 did not point at raw strings; no way to read one part of the spec;
  `golden add` could not write the default input; appending a slice made the slice first
- [x] Left for next: `x = e else { }`; tuples (they stay out); `allow mutants` reasons over
  several lines; calls to small functions in release builds (all in v0.67)

## M64: What round eleven asked for (v0.65)
- [x] Bytes as map keys
- [x] `for i in (start..end).reversed()`
- [x] A field moves out of a struct that is read again for other fields
- [x] Left for next: interpolation in bytes literals stays out (DECISIONS, M64)

## M63: Proving ground, eleventh round (v0.64)
- [x] Fresh agents built a word counter and a unified diff, and added a wrapping grid to round ten's
  game of life, from the specification alone; the word counter takes 0.51x Rust's time
- [x] What they found: a survivor's differences lined up across paths that had parted; a test that
  loops hangs `test` with nothing said; `i + tz >> 3`; a long call ending a sum or a condition
  kept on one line; golden inputs written by hand; one program not timed in two modes
- [x] Left for next: bytes as map keys; a check that names a later read stopping a move (instead,
  the read no longer stops it); a counting-down `for` (all in v0.65); interpolation in bytes
  literals stays out (DECISIONS, M64)

## M62: What round ten asked for (v0.63)
- [x] `parallel_map` keeps its workers between calls
- [x] An index held in a `let` clears its loop like one written inline
- [x] `allow mutants at COLUMN`; a survivor says where it differs from the original, or that it never
  did on any input the tests give
- [ ] Left for next: source lines in the release C; `verify` saying when `mutate` last ran clean;
  `hot` telling time waiting on memory from time computing

## M61: Proving ground, tenth round (v0.62)
- [x] Fresh agents built the game of life and a date calculator, and added case-insensitive keys
  and chosen columns to round nine's CSV sorter, from the specification alone
- [x] What they found: `parallel_map` sleeping a timer tick per call; property inputs that never
  reached past 310; the verified version overwritten before a change was timed; layout notes
  that pointed at the wrong thing
- [x] Left for next: an index held in a `let` keeps a cleared loop's bounds checks; `allow mutants`
  as narrow as one mutant; a way to see an input where a surviving mutant differs; `parallel_map`
  starting its threads on every call (all in v0.63)

## M60: What round nine asked for (v0.61)
- [x] `compare` against `FILE@verified` and against an executable built elsewhere
- [x] Bytes literals and `\xNN` escapes; `swap_bytes` and `unsigned_lt`

## M59: Proving ground, ninth round (v0.60)
- [x] Fresh agents built a CSV sorter and a small grep, and added a radius to round eight's routes
  program, from the specification alone; the sorter takes 0.70x Rust's time
- [x] What they found: `golden check` stopping at the first changed case; `"a{2}"` passing silently;
  findings reopened under new numbers after a file failed to compile; `bytes_of([])`
- [x] Left for next: `compare` against an executable or the last verified version of a file; a way
  to write any byte in a literal; a byte swap and unsigned compare (all in v0.61); a uniqueness
  check hoisted out of nested loops stays (DECISIONS, M60)

## M58: What round eight asked for (v0.59)
- [x] `parallel_map`'s workers share what they read instead of copying it
- [x] `mul_hi` for the high word of a product; approved usage keeps which inputs property tests had
- [x] `hot` ranks its loop hints by the time at stake

## M57: Proving ground, eighth round (v0.58)
- [x] Fresh agents built a shortest-route summary and a big-integer calculator, and added ranges to
  round seven's spreadsheet, from the specification alone; the routes program takes 0.63x Rust's time
- [x] What they found: `compare` overcharging on a busy machine; release code silent on which loops
  and checks stayed; `mutate` changing values no path reads; literals named by line
- [x] Left for next: `parallel_map` copies what its function captures into every worker (766 MB
  for a 48 MB graph); a widening multiply; a property test's approved usage moves when Anvil
  changes what it generates (all in v0.59); the contract check's step limit stays (DECISIONS, M58)

## M56: What round seven asked for (v0.57)
- [x] An arm of several variants binds the names they all bind; `+` joins arrays, in place when it can
- [x] Goldens compare output byte for byte, so output that is not UTF-8 is checked too
- [x] Compared comparisons get parentheses from `fix`; `check` says what passed; `mutate` leaves
  `panic` alone, as `unreached` does

## M54: What round six asked for (v0.55)
- [x] Goldens show the files a run wrote, on every backend, so a change to them fails
- [x] `usage` names the functions whose counts moved, from parts the record keeps; renames are said
- [x] Long signatures one parameter per line; `d - 1` is the same element in one statement; `list`
  names golden cases

## M53: Proving ground, sixth round (v0.54)
- [x] Fresh agents built a Huffman compressor and a JSON checker, and maintained round five's ledger,
  from the specification alone: every hidden test passes; the compressor runs in 0.88x Rust's time
- [x] What they found: interpreted appends were quadratic; `golden check` skipped cases before the
  first approval; brace errors came one per run; binary output went a byte per element (`word_bytes`)
- [x] Smaller: `pop` as a statement, `allow mutants` on constants, `let ... else` layout, failing runs
  in `compare`, one record finding per file's usage, explanations without runs of spaces
- [x] Left for next: goldens that show the files a program writes; `usage` naming where steps
  changed; a long signature's layout (all in v0.55)

## M52: What round five asked for (v0.53)
- [x] `mutate` kills a mutant whose runs pass but take more than their approved usage, counting only
  would-be survivors again; and leaves test helpers alone
- [x] Saturating arithmetic on `i64`, for bounds that outgrow it, on every backend
- [x] A change to what a function promises does not break its users; a file's usage regressions are
  one finding; `cost` says how much its fitted size explains

## M51: Proving ground, fifth round (v0.52)
- [x] Fresh agents built a sudoku solver and a bank ledger, and maintained round two's chess program,
  from the specification alone: all found `sample fn` and golden cases unprompted; every hidden test passes
- [x] What they found: `mutate` runs every golden case and leaves sample fns alone; the growth check
  skips what cannot finish; missing cases are named together and previewed; examples keep their names
- [x] A mutant that only makes code slower survives; counting a usage regression as a kill (asked for by
  the sudoku agent) came in v0.53

## M50: What the agents asked for (v0.51)
- [x] `sample fn`: valid values of a type, made by the program, for property tests, the contract lint and
  `cost`, shrunk by their arguments; checked to make a value from any arguments
- [x] Several goldens per program, one per case, each with its input and output
- [x] Tried for plain programs' speed: tags in map slots, which did not help (CHANGELOG)

## M49: Proving ground, fourth round (v0.50)
- [x] Fresh agents rewrote matrix multiplication and n-body from the specification: every hidden test
  passes; the matrix program, blocked and tiled, runs in 0.73x Rust's time
- [x] `anvil compare` counts processor cycles on Windows, so runs of a tenth of a second can be told apart
- [x] `--asm` says the code goes to stdout, which three agents took for the `--out` file
