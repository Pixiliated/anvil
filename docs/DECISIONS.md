# Decisions

Short records of choices that are not obvious from the code. Newest last.

## M0

- **The interpreter is the reference.** The native backend is correct when it matches the
  interpreter on stdout, panic message and exit code. Failure messages are built once, in the
  checker, and stored in the IR, so the backends cannot word them differently.
- **Structs are flattened into scalars in codegen.** Values, parameters and returns are lists
  of I64/F64/I8 values; there is no memory layout to get wrong. Cranelift's
  `enable_multi_ret_implicit_sret` handles wide returns. Revisit when arrays arrive.
- **The C runtime is compiled at build time and embedded** in the compiler, so `anvil` is one
  binary. Static CRT. `/Brepro` makes executables byte-identical across builds.
- **stdout is binary mode** in native programs, so `\n` is never rewritten to `\r\n` and both
  backends print identical bytes.
- **Float text is Anvil's own format** (shortest round-trip digits, always a `.`), implemented
  twice (Rust `ir::format_f64`, C `anvil_format_f64`) and compared on hundreds of values by
  `tests/programs/floats_sweep.anv`.
- **Units are erased at runtime.** Printing a float with a unit appends the unit text, which the
  compiler knows from the static type.
- **Named arguments for two or more parameters**, positional for one: swapped arguments are the
  most common bug a type checker cannot catch when both have the same type.
- **Fix kinds.** A fix is `mechanical` only when it cannot change what the author meant (adding
  `;`, naming arguments in their existing order, the unit stated by a declared type). Anything
  that guesses intent is `changes_meaning`. Where a guess could compile and be wrong, there is
  no fix at all (unterminated strings).
- **Unused variables and unneeded `var` are errors**, not warnings: Anvil has no warnings.
- **The parser stops at the first syntax error**; the checker reports every error, using an
  error type so one mistake does not cascade.
- **Recursion limits differ**: the interpreter panics past 10,000 nested calls; native code has
  a 64 MiB stack. Recorded in SPEC.md as the one known difference.
- **The `anvil` crate name is taken on crates.io** (and Foundry ships a tool called Anvil). The
  language keeps the name; the package will publish as `anvil-lang`.

## M1 (v0.2)

- **Arrays are values.** Assignment copies; storage is shared until written (copy-on-write).
  No aliasing means a change is only ever visible through the name it was made with.
- **Native memory is reference counted**, with every local released when its function returns
  and a store releasing the value it replaces. `ANVIL_CHECK_LEAKS=1` makes a native program
  fail at exit if any object is still alive; the parity tests always set it.
- **Enums flatten to a tag plus every variant's fields**, unused ones zero, so they stay in
  scalars like structs. Array elements are 8-byte slots, one per scalar.
- **No catch-all match arm.** A wildcard would hide new variants from every existing match.
- **One `print` argument.** Interpolation is the one way to build text; the old multi-argument
  form is an error with a mechanical fix that rewrites it, which migrated every test program.
- **`?` only at the top of let, assignment and return**, so an early return never leaves
  half-evaluated temporaries behind in native code.
- **Strings may appear inside `{...}`**, after the first version forbade it and the author of
  the tests tripped over the rule three times.

## M2 (v0.3)

- **The agent surface follows the Nautilus engine's**: one ops layer (`anvil_ops`) that both
  the CLI and the MCP server call, a parity test that walks `COMMANDS` and the tool list both
  ways, failing checks as tool errors, and argument structs that reject unknown fields.
- **The checker keeps facts** (declarations, uses pointing at declarations, the type of every
  expression) even when a file has errors, so `type-at` and `refs` work on code mid-edit.
- **`fix` applies only mechanical fixes**, repeatedly, and fails if errors remain: anything
  that needs a decision is left to the author.
- **Steps, not wall-clock time, limit runs**, so the limit is deterministic. MCP calls default
  to 100,000,000 steps so a loop cannot hang a session; the CLI has no default limit.
- **Not taken from the engine (yet):** the SQLite project record and review sheets. A language
  repo's ROADMAP and DECISIONS are small enough, and there are no pictures to sign off.

## M3 (v0.4)

- **The rest of the engine's agent framework**: goldens, the SQLite project record (same rules:
  a regression opens a new finding, unknown statuses and kinds are errors, a newer schema is
  refused) and a review sheet. The review sheet is Markdown, since Anvil has no pictures.
- **A golden stores exit code and panic as well as stdout**, so a program that should panic is
  checked like any other; the old `// exit:` and `// panic:` headers are gone.
- **The repository dogfoods it.** Moving the corpus was checked mechanically: all 32 old
  expected outputs equalled the new goldens byte for byte before the old files were deleted.
- **Findings are keyed by file, check and message**, with the position kept apart (`at`), so
  editing other lines of a file does not resolve and reopen its findings.
- **The record holds wall-clock times**; it is history about the project, never program output,
  so determinism is unaffected.

## M4 (v0.5)

- **What the engine's sim timeline and telemetry became.** `trace` is the timeline (calls,
  arguments, returns, prints) and `profile` the telemetry, both from the interpreter. They count
  steps, never time, so the numbers are the same on every machine and can go in a test.
- **Values in a trace are written as Anvil source** (`2.0[m]`, `Shape.Circle(1.5)`, `Some(3)`),
  cut after 8 elements, 80 string bytes or 200 characters, always saying how much was cut.
- **A panic is what `trace` observed, not a failure of `trace`**, so the command succeeds and the
  end of the timeline says how the run ended.
- **`untested` is the first lint**, and lints use the engine's escape hatch: a per-function
  `allow untested "reason"` with a required reason, never a looser global setting. `main` is
  left to its golden, which `verify` already reports when it is missing.
- **`watch` is the one command with no tool.** It runs until stopped; an MCP client calls
  `verify` after its own edits. The parity test reads the exception and its reason from
  `CLI_ONLY_COMMANDS`, as the engine's `parity.rs` does.

## M5 (v0.6)

- **The layout is part of the language.** A file that is not in canonical layout fails `check`
  (E0110), and so `run`, `test` and `verify`, with the formatted file as its mechanical fix.
  There are no warnings, so it could only be an error or nothing; agents call `fix` anyway.
  It is reported only for a file with no other error, so real errors come first.
- **Printed from the syntax tree, with literals copied from the source**, so `1_000` and
  `2.5e-3` keep their spelling and parentheses stay as written. The test checks every program
  in the repository keeps its tokens and comments and that formatting twice changes nothing.
- **A comment the layout cannot place is an error (E0111), never dropped.** Comments live
  between entries (items, statements, fields, variants, arms) or at the end of a line.
- **One width rule (100 columns), applied narrowly:** a one-statement match arm stays on one
  line if it fits, and a long statement splits its array, call or struct literal one element
  per line. Anything else stays on one line however long; a general line breaker can come later.
- **Parser recovery restarts at item keywords only.** They never appear inside an item, so the
  restart point is never a guess; within an item only the first error is reported.

## M6 (v0.7)

- **Map keys are i64 or str, in ascending order.** Sorted order, not insertion order: it never
  depends on history, so equal maps print, iterate and compare alike. Natively a map is the
  array runtime holding sorted (key, value) elements, found by binary search.
- **`[k: v]` literals and `[:]`**, after arrays' `[x]` and `[]`; no new keyword or braces.
- **No silent cases:** a repeated literal key, `remove` of a missing key, a slice out of range
  or through a character, and `split` at `""` all panic. `get` returns an Option instead.
- **`==` on every type**, structural, floats as IEEE values. Every type's parts have `==`, so
  the roadmap's "whose parts all have it" holds for all of them; there is no opt-out.
- **Slices copy** (value semantics, like everything else); both bounds are required, so there
  is one way to write a range.
- **`set` names its arguments** (`key:`, `value:`), like any call with two parameters.

## M7 (v0.8)

- **Imports are relative to the importing file**, not to the program's root, so every file can
  be checked, tested and run alone, and a module means the same thing from every importer. There
  is no `..`: modules form a tree below the files that use them.
- **`import path.{names};`, names only.** No wildcards and no module-qualified use sites
  (`geometry.area`): an agent reading a file sees every outside name it uses at the top.
- **Unused imports are errors with a mechanical fix**, like unused variables.
- **One program, many files:** the checker runs once per module, dependencies first, each with
  its own name tables; structs, enums and functions share one id space, so the backends are
  unchanged apart from unique native symbols. Option/Result instantiations and native type
  layouts are keyed by type, not by name, since two modules may each have a `Shape`.
- **Coverage is project-wide:** a module's function counts as tested when any project file's
  tests or golden-checked main run it.

## M8 (v0.9)

- **Monomorphised in the checker:** each set of type arguments gets its own function or type
  in the IR, so the interpreter and native backend did not change and generic code costs
  nothing at runtime.
- **Bodies are checked once, abstractly**, with each parameter as `Ty::Param`, so errors show
  up in the generic itself, once, whether or not anything calls it. Instances are checked again
  quietly; anything they find is reported in the body with a note naming the instance.
- **Three built-in constraints, no user traits:** `ordered`, `text` and `key` cover what the
  operators and built-ins need; `==` needs none, since every type has it. "Use-site-visible"
  means the constraint is in the signature, and a call that breaks it fails at the call.
- **Type arguments are never written at a use**, only in types. They are read from what is
  passed, which is why every parameter must appear in a parameter or field type (E0700); one
  way to call a generic.
- **Generics count as tested** when any of their instances runs; one that nothing instantiates
  is untested.
- **Endless instances are an error** (E0704), found by counting how many instances deep a chain
  of instances goes.

## M9 (v0.10)

- **Property tests are `test ... for all inputs`**, a kind of test rather than a new item, so
  they run, count for coverage and appear in `verify` like any test.
- **Seeded by the test's name**: the same cases every run, so a property test never flakes and
  a failure is reproducible from its seed. Inputs grow with the case number and failures shrink
  greedily, one input at a time, so the report is a small counterexample.
- **Generated floats are finite.** nan would make most equality properties fail for reasons
  that are IEEE's, not the code's; a test that cares about nan writes the case out.
- **`test --native` covers plain tests; property tests stay in the interpreter**, the
  reference. Making the same values natively would mean a second generator; fuzzing already
  checks the backends agree.
- **The fuzzer generates typed programs that end**: helpers call only earlier helpers and
  loops count to small constants. Panics are kept (half the programs end in one) because both
  backends must give the same panic. 100 programs agreed when it was added.

## M10 (v0.11)

- **Native code is for the host.** Cranelift and the C runtime are built for the machine the
  compiler runs on; there is no `--target` yet, since a cross build would need that target's
  linker and C library anyway. The release workflow builds a compiler on each platform instead.
- **The C runtime owns `main`.** The generated code exports `anvil_program`; `main` saves argv
  (for test executables) and, outside Windows, runs the program on a thread with 64 MiB of stack,
  the size `/STACK` gives on Windows, so deep recursion behaves alike everywhere.
- **Position-independent code on Linux and macOS** (PIE is the default there); Windows keeps a
  fixed base. `cc` (or `$CC`) links, with `-lm -lpthread`.
- **Only what ran is ticked.** Windows x64 and Linux x86-64 (in WSL) passed the whole suite,
  every golden on both backends, fuzzing and the release script. ARM64 Linux and macOS have their
  code paths and workflow jobs but have not run, so that roadmap item stays open.

## M11 (v0.12)

- **The language server is a face, like the CLI and MCP.** `anvil lsp` turns each request into
  a command (`check`, `type-at`, `refs`, `complete`, `outline`, `fmt`) run on the editor's text
  through `Files`, an overlay of open documents on the disk, so it cannot know anything the
  commands do not. It lives in `anvil_ops` and needs only `serde_json`.
- **`complete` is a command too**, so agents get the same candidates over MCP. It inserts a
  placeholder name (and a `;`) at the cursor when that is what it takes to parse; the item
  holding the cursor must otherwise parse, and an error says so.
- **Items with syntax errors are left out, not the whole file.** Canonical layout puts every
  item at column 1, so a broken item is blanked (offsets kept) and the rest checked; answers
  count the items left out in `errors_in_file`.
- **Facts follow imports.** Declarations carry their file, uses point to a file and span, and the
  items of imported modules are kept, so definition, hover and `refs` reach into modules. Locals
  carry their scope, so completion offers only those visible at the cursor.
- **An expression statement that does nothing (E0392) is still checked**, for its facts only: its
  other errors are dropped, so it reports what it did before.
- **UTF-32 positions when offered**, since Anvil columns count characters; UTF-16 otherwise.
  Unknown requests are errors (MethodNotFound), as a silent null would hide a missing feature.

## M12 (v0.13)

- **Three effects, declared like io.** `clock` and `random` are effects because they make a
  function's result depend on more than its arguments; a caller should see that in the
  signature. The order in `uses` is fixed (io, clock, random) so the formatter has one layout and
  fixes insert an effect where it belongs.
- **Allocation is a promise, not an effect.** Almost every function that touches text or arrays
  allocates, so `uses alloc` would sit on most signatures and say little. `noalloc` marks the
  few that must not, and the checker proves it from a fixed list of operations that may
  allocate (the runtime calls that do). A noalloc function calls only noalloc functions, so the
  promise is visible at every call, as effects are, rather than inferred across files.
- **print never allocates**, natively too: numbers and bools are written by the runtime without
  building a str, so a noalloc function can still report.
- **Tests and goldens read a virtual clock** (1 ms per read) and executables do when
  `ANVIL_CLOCK=virtual`, so everything checked stays deterministic; `anvil run` reads the real
  one. Monotonic only: no dates, which would need time zones.
- **Randomness is one seeded sequence, SplitMix64 from seed 0**, specified in SPEC and
  implemented twice (`ir::Random`, the C runtime), so goldens with random numbers mean the same
  thing on every platform and in every version. Seeding from the clock is the program's choice.
- **C is reached through a shim in the interpreter.** The interpreter loads a library built from
  the C files and a generated `anvil_ffi_call(func, args, result)`, so it needs no assembly or
  libffi; only i64 and f64 cross, as their bits. The shim is compiled without optimisation so a
  call to libm stays a call to the same function an executable links.
- **Extern declarations are trusted, so they say everything**: effects and noalloc as for any
  function. `uses io` is refused, because C writes past the output Anvil captures (and would
  corrupt the MCP and LSP streams). C files are read through the same loader as modules, so
  editors' unsaved text and `check` see them, and compiled in their own directory so no path
  reaches the object and executables stay byte-identical.
- **`outline` reports `effects`, `noalloc` and `extern`** in place of `uses_io`.

## M13 (v0.14)

- **Input before publishing.** A program could not read anything, so the language was not yet
  general-purpose; the user chose this milestone ahead of publishing, which became M14.
- **Arguments and stdin are io; files are a new effect, `fs`.** io is the program's terminal,
  both ways. Files outlive the run and are shared with everything else, so a signature says
  when a function touches them. The order is io, fs, clock, random.
- **Checked runs read the disk and write to memory.** Tests, goldens, traces and profiles read
  files under the root they run in (fixtures in the repository work) and keep writes for the
  run, so they are deterministic and never change the disk. A write in memory fails where the
  disk would fail it (a missing directory, a directory), so a passing test means a passing run.
  Executables do the same with `ANVIL_FS=memory`, which golden and test runs set.
- **Errors are an enum, not text.** `FileError` has five variants the program matches
  exhaustively; operating-system messages differ by platform and would break goldens. The
  checks that decide the variant (is it a directory, is it UTF-8, is the path empty) come
  first and are made the same way in both backends.
- **A golden's input is a file a person writes**, `golden/<file>.in`, in the `.out` style (a
  header, `---`, bytes), so goldens stay one approval of observed output. Over MCP there is no
  terminal, so `run` reads stdin only from `input`.
- **Program arguments come after `--`**, so they never clash with Anvil's options; over MCP
  they are a list. A positional ending in `*` in `COMMANDS` is this list, so the parity test
  covers it.
- **`write_file` names its arguments.** Two str parameters are exactly the swap named
  arguments prevent; built-ins with one parameter stay positional.
- **Parsing is specified, then delegated.** `parse_i64` and `parse_f64` check one strict
  syntax themselves (no `+`, `_`, spaces, `inf` or hex) and only then call Rust's parser or
  `strtod`, both correctly rounded; a sweep of 20,000 random floats reads back exactly on
  both backends. Not-a-number and infinities are not text a program parses.
- **Windows executables start at `wmain`**, so arguments arrive as UTF-16 and reach the
  program as UTF-8; paths go back to UTF-16 for the file calls.

## M14 (v0.15)

- **Function values before interfaces.** Passing behaviour (a comparator, a callback) was the
  largest gap; interfaces can come later, and need no change to these types.
- **Captures are copies, made when the literal is evaluated.** It is the rule for every other
  value: nothing is shared, so a closure cannot change behind the code that made it, and the
  body cannot assign a captured name (E0410) because only the copy would change.
- **Function types have no parameter names, so calls through a value are positional.** Names
  in the type would make `fn(a: i64)` and `fn(x: i64)` different types, and passing `max` where
  `fn(i64, i64) -> i64` is expected would need a rename. Named arguments stay the rule for
  declared functions.
- **A function that does less fits a type that allows more**, at the point a value is passed,
  bound or returned (effects contained, noalloc kept); nowhere else is there subtyping, and the
  value is the same either way.
- **A function type after `->` is in parentheses** (the formatter writes them), so `uses` after
  it always belongs to the declaration; inside a type, a comma continues a `uses` list only with
  an effect name.
- **Literals are lifted into functions** whose first parameters are the captured values: the
  interpreter calls them with the captures prepended, native code passes the closure object
  (refcounted, the captured values after a header the runtime frees through) and the function
  loads its captures from it. Declared functions get a small thunk; closures that capture
  nothing are static objects, so they never allocate.
- **Function literals are not linted as untested**: they belong to the function they are
  written in, which is.

## M15 (v0.16)

- **Methods are declared next to their type** (`fn Circle.area(self)`), in the type's module, so
  a value's methods are found by its type and need no import, and two types can each have
  `area`. Built-in and imported types take none: a function does the same job.
- **Methods are functions with a receiver**, no new semantics: `self` is a value like any
  parameter, so "mutating" methods return the new value. Both backends needed no change.
- **Interfaces are constraints only.** Generics are already monomorphised, so `T: Shape` adds no
  runtime cost, and a list of different shapes is an enum, which keeps match exhaustive. Values
  of interface type (vtables) can come later without changing this syntax.
- **Meeting an interface is structural**: a type that has the methods meets it, and E0701 says
  which method is missing or differs. An `impl` declaration would repeat the signatures.
- **`self` is a keyword and may go unused**: an interface can ask for a method whose
  implementation needs nothing from its value.
- **Privacy applies where a call is written.** An instance of a generic from another module
  calls the type's methods through its interfaces, private or not: the type's module chose to
  pass the value there.

## M16 (v0.17)

- **No `^` operator.** `^` is already a power in units, and `x ^ 2` reads as a square to many,
  so it would compute the wrong thing silently; exclusive or is `a.xor(b)`, and `^` in an
  expression is E0393 with that as its fix. `& | << >> ~` mean the same in every major language
  and stay operators, with C and Rust precedence (a mix-up with comparisons is a type error).
- **Shifts are checked**: an amount outside 0..=63 panics, since machines disagree on what it
  does. Bits shifted out are dropped: a shift is not arithmetic, so it does not overflow.
- **Wrapping arithmetic is spelled out** (`wrapping_mul`): plain `*` still panics on overflow,
  so a hash's intent shows at each operation.
- **Hex and binary literals are bit patterns**, all 64 bits, because masks and hash constants
  are written that way (`0xcbf29ce484222325` is negative as an i64).
- **`bytes` is its own type, the same object as `str` natively** (a str is bytes that are
  UTF-8), so `to_bytes` costs nothing and `to_str` only checks. An array of i64 would take eight
  times the memory; `bytes_of` and `to_array` convert.
- **`6.xor(3)` is a method call**: a digit, `.` and a letter cannot be a float.

## M17 (v0.18)

- **A standard library before publishing.** Everyday programs kept rewriting the same basics
  (joining, sorting, reporting an error); these are the ones most programs need, specified to
  give the same text on both backends.
- **Case is ASCII.** Unicode case mapping depends on tables that change between versions;
  ASCII letters change and every other character stays, the same everywhere.
- **`fixed` rounds the exact binary value, ties to even**, as both Rust's formatter and C's
  printf do (checked on both backends, Windows and Linux), so `0.125.fixed(2)` is `0.12`.
- **`sorted` is stable and refuses NaN**: one order for every input, including `0.0` and
  `-0.0`. The runtime has its own merge sort, as qsort is not stable.
- **stderr is part of a golden** (`stderr:` lines in the header), and of a test's result, so
  error messages are checked like output. A panic stays apart from it: natively it is the last
  line of stderr when the exit code is 101.
- **`exit` ends a function's path**, so `fn f() -> i64 { ...; exit(1); }` needs no dead
  `return`; in a test it is a failure, since a test ends by returning.
- **Checked runs see only the environment they are given** (`env:` lines; none for tests):
  native goldens run with a cleared environment, and `ANVIL_` names read as None, so the
  runtime's own settings cannot leak into output.
- **`FileError` gained `NotDirectory`**, at the end, so existing variant numbers stay; matches
  that list every variant need the new arm.

## M18 (v0.19)

- **Packages are named `anvil-lang` and `anvil-lang-*`** (`anvil` and `anvil_cli` are taken on
  crates.io); each library keeps its Rust name (`[lib] name = "anvil_front"`), so no code
  changed. The CLI package is `anvil-lang`, so `cargo install anvil-lang` gives `anvil`.
- **Packages carry copies** of the spec, the README and the licenses, because a package holds
  only its crate's directory; a test fails when a copy drifts, which is louder than a build
  script that reads outside the package.
- **Checked from the packages themselves**: `cargo package --workspace` builds each crate from
  its packaged files, and an `anvil` built from the unpacked packages alone built a native
  executable. Publishing waits for the owner: the repository URL, the commit email in the
  history, and the upload.
- **The docs site is generated by `anvil docs`** from the spec compiled into the binary and the
  error explanations in the checker, so it cannot drift from them; pulldown-cmark renders the
  Markdown, and output is the same bytes every time.

## M19 (v0.20)

- **The standard library is written in Anvil.** Generics, function values, methods and
  interfaces make it possible, it needs no backend work, and both backends, the fuzzer-checked
  code paths and every tool treat it like any module. Built-ins stay for what Anvil cannot
  express or needs fast (text search, sorting primitives, the system).
- **`std.` always means the built-in modules**, from any file, so a program reads the same
  everywhere; the sources live in anvil_front and ship with its package, and the repository's
  project includes them, so verify requires a test for every function.
- **The functions passed in are pure**: Anvil has no effect variables, so `map` cannot take a
  function that prints. A loop does that job.
- **`Set` is a struct over `Map[T, bool]`**, so its members are the map's key types; an empty one
  is written with its type, since nothing else tells its element type.
- **`\r` became an escape**, because text that handles "\r\n" line endings has to write it.

## M20 (v0.21)

- **Parallelism is one pure map**, not threads, tasks or locks: pure functions cannot observe
  each other, so `parallel_map` keeps every program deterministic and the interpreter (a plain
  loop) stays the reference. Effects are refused (E0416) rather than ordered.
- **Workers share nothing.** Each gets deep copies of the function and of its contiguous share of
  the array, so reference counts stay plain (non-atomic) and fast; only the count of live
  objects is atomic. Copying costs O(input), small next to the work worth spreading.
- **The first panic wins**: a panicking worker records its message and parks, workers skip
  elements after the smallest panicking index, and the program panics with that one, so the
  panic is the loop's. Workers still busy past it are ended by the exit.
- **`ANVIL_THREADS`** pins the worker count (for measuring and for tests); it is read only by
  native programs, and never changes a result.

## M21 (v0.22)

- **Branch coverage is a lint, not a report**: an agent acts on findings, and a percentage
  invites "good enough". Like `untested`, it is switched off per function with a reason.
- **Branches are blocks** (then, else, arm, loop body), marked by a statement the checker puts
  first in each; the interpreter counts it without a step, so step counts, profiles and goldens
  do not change, and native code drops it.
- **An empty block is not a branch.** Exhaustive `match` makes arms like `None => {}` exist where
  no value is missing; reaching nothing tests nothing, so requiring a test would only add allows.
- **Functions that never run are left to `untested`** and main to its golden, so one gap is one
  finding. `&&`, `||` and `?` are not branches yet: their paths have no block to point at.
- On its first run the lint found real gaps: four standard-library branches no test took
  (`max_by_key` replacing its best, `ceil`/`round` of huge values, `round` of a fraction over a
  half, `words` ending without a space), all now tested.

## M22 (v0.23)

- **Mutants are made in the source, not the IR**: a change is one span of text, so it is
  reported where it is written, goes through the same checker as real code (one that no longer
  type-checks is invalid, not a crash), and is formatted first so a left-out line is no layout
  error.
- **A mutant is run against everything that could notice it**: the file's tests and golden, and
  every project file whose program includes the file, as verify's coverage counts importers.
- **Step budgets come from the unchanged run** (ten times its steps), so a mutant that loops is
  killed in a fixed, deterministic number of steps, not by a timer.
- **Equivalent mutants are excused per function with a reason**, like the lints, because no tool
  can always tell them apart; the allow goes stale when nothing survives.
- **Not part of verify**: it runs the tests once per mutant (the repository's 70 files make about
  1,900 mutants, about two minutes). The corpus programs check the backends, not their own
  tests, so they are not held to it; the standard library is.
- Its first run on the standard library found tests that could not tell `sign(1)` from 0, the
  first of equal keys in `min_by_key`/`max_by_key`, or one-letter words; they have tests now.

## M23 (v0.24)

- **A contract is a specification verify can run**: with requires naming the inputs a
  function takes and ensures what it promises, generated arguments check it with no test
  written. It is a lint in verify (one verdict), using the property tests' generator and
  shrinker, seeded by the function's name, so it finds the same thing every run.
- **Requires are evaluated first, on their own**, so an input they exclude is told apart from
  one the function fails on; a callee's requires failing is the caller's finding, since its own
  requires let the input through.
- **Overflow counts as excluded, not broken.** Generated inputs include i64's extremes, so nearly
  every arithmetic function would otherwise be flagged, and contracts would become something to
  avoid. Overflow is the language refusing the input range, loudly, at run time either way.
- **Too slow is a finding** (over a million steps on one call): an endless loop looks the same,
  and a requires can bound the inputs. Only pure functions are checked: generated arguments
  cannot stand in for files, stdin or the clock.
- It found `pow` looping `exp` times (`pow(1, i64::MAX)` never finished; it squares now, in at
  most 63 rounds) and the projectile example accepting a negative mass and a zero time step.

## M24 (v0.25)

- **A doc is the comment above the item, with no new syntax**: the comments people already
  wrote become docs, and the formatter keeps them where they are. Blank lines end a doc, so a
  file's header comment is not its first item's.
- **Docs travel with the facts.** The checker records each declaration's doc, so hover,
  completion and type-at show it from any file that imports the item, and an agent reads
  `outline` or `std` instead of the source.
- **Examples are tests, not text**: `// example: EXPR` is parsed from the comment's own span and
  added to the file's tests (never to the syntax tree the formatter prints), so a stale example
  fails verify like any test, at its place in the comment.
- **`undocumented` is a lint on pub items only**: they are what other files and agents use
  without reading the source. Its first run asked for 32 docs (18 in the standard library); the
  standard library's functions now carry examples that run as tests.

## M25 (v0.26)

- **A public API is a golden**: an agent changing a module can break its users without any test
  failing in the module itself, so the interface is approved like output, and every change,
  even an addition, is seen once before it is approved.
- **The API is what users must write**: signatures with parameter names (calls name their
  arguments, so a rename breaks callers), contracts, fields, variants, interface methods, units;
  not docs, bodies or private items. Lines are sorted, so moving items is no change.
- **A change says whom it breaks**: verify names the project files whose programs include the
  module, from the files each one read, so a user that no longer compiles is still named.
- The standard library's API is approved with the rest of the project, so a change to it is a
  decision, recorded in `golden/`.

## M26 (v0.27)

- **Work is a contract, in steps**: an agent that makes a function quadratic breaks no test, so
  the bound is declared (`steps 2 * xs.len() + 3`) and checked like requires and ensures. Steps
  are the interpreter's deterministic unit, so a bound is exact on every machine, with no timers
  and no tolerance.
- **Checked by verify, not at run time**: native code does not count steps, and the backends
  must agree on every program; the contract lint already runs each function on generated
  arguments, so it measures each call against its bound there.
- **A bound also says what may be slow**: arguments whose bound is beyond what a check may run
  are skipped, not reported, so `std.text.repeat` no longer needs an allow for huge `n`.
- **`steps` is contextual**: it only starts a clause after a signature, so the many programs
  that name a variable `steps` keep working.
- The bound is part of the signature, so the API goldens caught that the standard library's
  promises changed; they were approved with the bounds.

## M27 (v0.28)

- **A bound is measured, then checked**: `anvil cost` fits exact step counts and prints a clause
  that holds for every call it made, so an agent pastes a bound instead of guessing one, and
  verify then holds the function to it.
- **Few forms, one size at a time**: constant, linear and quadratic in one parameter's size,
  with integer coefficients, choosing the simplest that fits about as tightly as the best. They
  are what a reader and a `steps` clause can say; anything else is reported as a loose fit.
- **Eight items were too few to tell growth apart**: property tests keep arrays to 8 items, so
  a quadratic function hid under a linear bound with a large constant. Bounded functions are
  now checked on arrays up to 40 long, and a bound whose growth class is below the measured
  steps' is a finding even while it holds: it is the same bug, met later.

## M28 (v0.29)

- **Memory is a model, like steps**: the interpreter counts bytes by fixed rules (text by
  length, 8 per array element, 16 per map entry, a shared array or map copied before a write),
  so the numbers are exact on every machine and track what the native runtime copies, without
  allocator noise or timing. They are not the native heap's byte count, and the spec says so.
- **One hook, not sixty**: an expression's result is counted where it is evaluated, for the
  kinds the checker already treats as allocating (`noalloc` refuses the same ones), plus the
  copy-on-write sites; values passed through (`get`, `to_bytes`) count nothing.
- **Measuring does not stop at a bound**: `cost` reports bounds without holding calls to them,
  so a broken bound shows how far it is exceeded instead of cutting the curve short.
- **Repeated copying gets its own form**, `n * (n + 1) / 2`: it is the shape of `s = s + x`, and
  whole multiples of `n * n` overshoot it twice over, which read as a loose linear fit.
- **The standard library was the first user**: measured, `repeat` copied its whole result every
  round; it and the padding functions now join once and `words` slices once per word, with
  `allocs` bounds and API goldens so they stay linear. Measuring also found that a call one
  step over its `steps` bound was let through; it is now a finding.

## M29 (v0.30)

- **Fix the common case in the language, not in every program**: `s = s + x` in a loop is the
  first thing anyone writes to build text, and it was quadratic. It now appends in place, so the
  obvious program is also the efficient one; rewriting it with `join` is no longer needed.
- **Only when nobody can tell**: the text grows in place only while the local holds the only
  reference (the runtime's count is 1) and no part reads the local, so value semantics hold
  exactly; anything shared is copied first, as before.
- **Room doubles, kept in the object's kind**: growable text is a kind of its own, sized to a
  power of two above its length, so the room is known from the length alone and no field is
  added to every str; everything else treats it as a str.
- **One rule, two backends, one model**: `ir::append_parts` decides for the interpreter and the
  native code alike, and the byte model counts what the runtime does, so the tools' numbers
  stay true after the optimization.

## M30 (v0.31)

- **Value semantics without the copies**: passing a value on and taking it back (`xs = f(xs)`)
  is how value-semantics code is written, and each call copied the whole value because the
  caller still held it. The last read now moves the value, so the obvious code is linear.
- **Marked once, in the IR**: a liveness pass after checking turns last reads into
  `ExprKind::Move`; the interpreter takes the value out of the frame and the native code takes
  the reference and leaves the local null. Neither backend decides anything, so they cannot
  disagree, and the byte model sees the same moves.
- **Conservative where it is cheap to be**: only reads in plain statements move, and only when
  the statement names the variable once, so evaluation order inside a statement never matters;
  loop counters and snapshots stay live through their loops, and `ensures` keeps what it reads.
- **Say where the copies are**: `profile` counts the bytes copied because a value was shared,
  per function, so an agent finds a quadratic copy by measuring instead of reasoning about
  references.

## M31 (v0.32)

- **State lives in structs**: programs keep their data in fields and arrays of structs, so
  `xs = f(xs)` being linear was not enough: `s.items = f(s.items)` still copied the field every
  call. The corpus program went from 920 MB of copies to 72 bytes.
- **Places, not values, are compared**: a read is taken when no other read in the statement can
  reach the same storage. Fields tell places apart; indices only when they are the same
  variable or literal, so the rule never needs to know a value at run time.
- **Taken the way a write goes**: a take walks the place as the assignment will (arrays made
  unique), so it costs nothing the write would not, and an element is only taken when the
  statement writes it back; past the written place only fields are followed, since an index
  there could copy a shared array the write then throws away.

## M32 (v0.33)

- **A number is not a fix**: knowing a function copied 900 MB still left an agent reading code
  to find which line and which caller. `profile` now says the line that copied, the call that
  handed the value in, and why that argument was not moved, so the fix is the next edit.
- **The copy is in the callee, the cause in the caller**: a push copies because the caller
  still holds the array, so copies are grouped by the call the function was running for, and
  the reasons come from the caller's statement.
- **Reasons come from the same pass**: the move pass records why it kept each argument while it
  decides, so the explanation can never disagree with what the backends do. When every
  argument moved, it says the sharing is elsewhere rather than guess where.

## M33 (v0.34)

- **One append rule, wider**: v0.30 appended only `s = s + x` on a local; moves made other text
  the only reference too (a field written back, a parameter returned). Appending whenever the
  left text is handed over makes those linear without a new statement form.
- **The model must know about room**: an append is cheap only into text that has room, which
  only appends make. The interpreter keeps the texts with room by address (weak references keep
  an address from being reused), so it counts the copy the native code makes into new room
  instead of assuming every lone text can grow. Conversions between str and bytes share one
  object natively, so they carry the room when the old value is gone and drop it while shared.
- **Tests move too**: leaving test bodies unmarked made them a second semantics to reason about
  and left `profile` without reasons there.

## M34 (v0.35)

- **Resources get goldens**: output goldens catch a change in what a program does, nothing caught
  one in what it costs. The interpreter's steps and bytes are deterministic everywhere, so
  they can be approved exactly, with no tolerance and no timing noise.
- **Growth fails, gains pass**: any increase is a finding to look at (and approve when meant); a
  decrease passes but is listed, so improvements are kept by approving them, not lost to the
  next change.
- **Required like goldens**: every file that runs has approved usage, as every main has a golden;
  a file whose test fails is not measured, since its numbers would mean nothing.
- **It guards the compiler too**: the corpus's usage pins what the optimizations of M28-M33 buy;
  switching moves off fails 11 files.

## M35 (v0.36)

- **Check the model against the machine**: every memory number so far came from the interpreter's
  model, and that native code does not copy was only timed by hand. The runtime now counts its
  objects' heap use, so tests can assert it and an agent can see it.
- **Counted by the runtime, not the allocator**: logical sizes (header, length, capacity) rather
  than `malloc`'s, so the numbers repeat exactly across runs and 64-bit platforms. Time is shown
  but never compared. The counters cost one branch per allocation when off.
- **Not part of usage**: approved usage must be checkable without building anything, on every
  `verify`; heap numbers need a native run, so they stay in `measure` and its tests.
- **It paid at once**: comparing the two showed interpolation allocating a string per part.

## M36 (v0.37)

- **Peak is a number now, so act on it**: `measure` showed locals holding values long after their
  last read. Liveness was already computed for moves, so the same walk adds the drops; the rule
  stays in one place and both backends only follow it.
- **A statement, not a step**: `Stmt::Drop` costs no step, so `steps` bounds and approved steps
  cannot change; only bytes copied can, and only downward.
- **Hidden values count**: what `match`, `?` and `for` hold was kept to the function's end, which
  also kept payloads shared. They are written before they are read, so they are no longer live
  before the statement, and go at the first point they can.
- **Not taken from the snapshot**: `for x in xs` still shares each element with what it is
  over, so changing `x` copies it, even when `xs` is dead. A later milestone can hand elements out.

## M37 (v0.38)

- **Ask the users**: thirty-six milestones were chosen by reading the compiler. Three fresh agents
  with only the binary found what reading had not: a crash, a silent native stack overflow, and that
  all three misnamed the golden input file and approved a wrong run.
- **Names by scope**: one name per function was stricter than "no shadowing" needs. It cost about
  twenty renames across the three programs and caught nothing: a name in a block that has ended
  cannot be confused with one in the next.
- **`A | B` over a catch-all**: a catch-all would hide a new variant, the reason `match` has none.
  An arm naming several keeps the check and ends the boilerplate, which the `unreached` lint made
  expensive (60 findings on one program). It binds nothing, so what a binding means stays simple.
- **One field, any name**: constructors already take a single field unnamed, so `Some(x)` was the
  one place it had to be `Some(value: x)`. With several fields, order would be a guess: still named.
- **`panic` is not tested**: a test cannot pass through one, so asking for a test was asking for an
  `allow`. A branch that ends in `panic` states what `allow unreached` only excused. `expect` is a
  library function with a required reason, not a built-in `unwrap`.
- **An argument handed over goes last**: reading a variable has no effect and cannot panic, so doing
  it after the other arguments cannot be seen, except that it can then hand the value over. The rule
  is in `ir::arg_comes_last` and `moves` relies on it; other reads keep their order.
- **Mutants see only what can see them**: a run that never enters the mutated function goes exactly
  as it did, by determinism, so skipping it loses nothing. The budget per run replaces one for the
  whole program, which was computed from the last test alone: any bigger test ran out of steps and
  "noticed" every mutant, so reports of nothing surviving could be false. Rerun under the fix, the
  standard library still has no survivors; the JSON tool, which had reported none, has 7.
- **Stack overflow keeps its text on both backends**: the depth differs by nature, so the interpreter
  no longer names one; a program that runs out on both now has one golden.
- **Left out**: constants, `ln` and `exp` (not the same bits on every platform), sampling profiles
  and a faster interpreter. Listed in M38 or waiting for a second report.

## M38 (v0.39)

- **Constants are their values**: each use is the literal, worked out when checked, so nothing runs
  before `main`, no order of initialisation exists, and an overflow is a compile error. Arrays are left
  out: as values they would allocate at each use, and as anything else they would be a new kind of thing.
- **`for` hands elements out only when alone**: reading the count at run time keeps value semantics
  without an analysis, and the loop variable is now dead at the end of a round, so its last read moves.
- **`let ... else` must leave**: a value has to exist after it, and a default is what `if` is for. It
  is a `match` underneath, so moves, coverage and both backends needed nothing new. No pattern on the
  left: the type is stated as in every `let`, and the only question is whether there is a value.
- **`if` as a value holds one expression a branch**: statements inside would bring blocks with results.
  It is a branch to the `unreached` lint, or the lint would lose what it had when the choice was a `var`.
- **An assert shows what `print` can write**: arrays and structs would need a printer in the runtime
  for every type, as the interpreter has; left for when it is asked for again.
- **Bare arms ignore fields**: `A | B =>` already did, so `A =>` being an error was only a rule to learn.
- **Coverage waits for the tests**: a failing test stops early, so what it would have run looks unrun.
  Thirty false findings are worse than none while the tests are red.
- **Logarithmic needs its own proof**: slack alone took appending, which doubles its room, for
  logarithmic, as a large multiple of the bits rides just above what doubles in steps. So doubling the
  size has to add, not multiply, and a constant bound above what 64 bits can need is not outgrown.
- **Golden text says `panic:` per line**: panics can now run over lines, and a native run's panic is
  read from the last line that starts one. A `panic("a\nb")` could not be approved before this.
- **Left out**: tuples (a struct says more, and no agent lost more than typing), `import as` and raw
  strings holding a backtick (one attempt each). Listed in M39 or waiting for a third report.

## M39 (v0.40)

- **The counts are the check**: an optimisation of the reference interpreter must not change what a
  program does or what it is said to cost, so every approved step, byte and copy count had to stay
  exactly as it was, on this repository and on the six agents' programs. That is what made it safe to
  change how values are held.
- **Faster, not a bytecode**: reading a field cloned the whole struct and a literal allocated its text
  each time, so most of the cost was waste, not the tree walk. Three times faster for a few hundred
  lines; a compiled form is the next step if the loop is still what agents complain of.
- **Fields are shared until written**, as arrays were: a struct held in another value is read without
  copying. Arrays inside count as shared exactly when they did, since writing unshares on the way down.
- **Mutants need only what runs them**: a run that does not run the mutated statement goes as it did,
  so it cannot notice. Verdicts were compared with the old way on all six programs: none differ. A
  survivor nothing runs is told apart from one that was run and not noticed: they want different fixes.
- **Values beside the panic**: writing any value natively would need a printer for each type, and the
  panic text must agree on both backends. Tests run in the interpreter, which has one, so it adds them
  beside the panic: where they are wanted, with the rule intact.
- **`testkit.anv` by name**: a new visibility or `test fn` would be language for one lint's sake. A
  file's name says what it is for, and its helpers still have to be tested.
- **Run speed comes from what a program does most, not from a new backend** (v0.41). A sampling profiler
  and the machine code named the costs. Cranelift stays: a build still takes a fraction of a second.
- **Maps are hashed underneath, sorted when looked at.** A tree would keep them sorted all the time at
  the price of every lookup. Up to 32 elements a map is the sorted array it always was; past that a
  table finds keys, new elements go on the end and whoever walks the elements settles them first. Settling
  merges what is new, so it costs no more than the walk it comes before. The hash is fixed and order
  never depends on it: determinism is untouched, and the interpreter keeps its sorted vector, as only
  time differs.
- **Pools, not a general allocator.** Every object's size is known when it is freed, so a free list per
  size needs no headers. Chunks are never given back: a program's small-object memory stays at its peak.
  A worker's pool goes to the next worker, so repeated `parallel_map`s do not grow.
- **One owner, proved by emission order.** `unique.rs` says which locals a statement might share or
  replace, and `Gen` forgets those around it; a check counts only where it dominates what follows (not in
  one arm, not in part of an expression, not after a loop that may not run). `sole_owner.anv` exists
  for this: breaking any of these rules on purpose makes its golden fail.
- **Cranelift's inliner copies data symbols as they are**, so every function shares one table of
  names (`share_names`). Without it programs read the wrong data; it is what the first attempt found.
- **Not done:** signed add and subtract still set a byte and test it, as Cranelift folds that only
  for multiply and unsigned add; no vectorizing, which is most of what is left on matrix code; spilling in
  very large functions.
- **`anvil hot` samples the real run** (v0.42). `profile` is exact but counts steps in the interpreter,
  and agents in the benchmark rebuilt and timed their way to speed: 54 tool calls for one ledger. So the
  command names the program's functions and what the runtime does in plain words, with what to do about
  it. Its numbers differ per run and nothing compares them, which is why it is not part of `measure`.
- **Proofs are about locals, not values.** "This local is a good index of that array" is simple to keep
  right around statements, arms and loops, by the same rules as one owner. Reasoning about `i + 1` or
  `while i < n` would catch more and could be wrong in more ways.
- **Loops do not read array lengths and storage ahead.** It was built, looked like 19% run after run, and
  gave nothing once measured properly (none 1.059x, innermost 1.040x, all loops 1.050x against v0.41), as
  the held values take registers from what is hotter. Removed. A checked access costs little on a wide
  CPU: what is left is cache misses, chains of float additions, and locals the allocator keeps on the stack.
- **Timing needs one fast core.** This CPU has fast and slow cores, and other work shares a core's second
  thread, so even builds run in turn moved by 2x and agreed on a gain that was not there. A comparison
  now runs pinned to one fast core at high priority, with the core's other thread kept idle.
- **Stdin is not sought.** Seeking discards what `read_line` left buffered: a golden caught it. Only a
  file just opened gets the size shortcut.
- **A loop's sure writes check ownership ahead of it** (v0.43). If the first round is sure to write an
  array, any copy would have happened anyway, so checking before the loop gives no program a copy it
  would not have had. A write under an `if` or after a possible `continue` stays where it is, and so does
  anything the loop shares or replaces, since a later round could then reach someone else's array.
- **A map remembers the key it last found**, as a `get` and then a `set` find one key twice. The comparison
  with the element decides, so a stale place or a reused address only misses. `last_hash` must be the
  hash of the key at `last_at`, so removing and sorting forget the place.
- **The register allocator is left alone.** Long-lived locals used in hot loops are spilled and reloaded at
  each use, as regalloc2 weighs spills by the length of a range: this is the largest cost left in plain
  code. Three ways to steer it from outside all lost: saving idle values around loops (no gain, fannkuch
  0.90x), passing a loop's values through the stack (0.77x to 0.93x, matmul alone 1.10x), and new short
  ranges from an opaque zero (0.97x overall, fannkuch 0.79x). The next try belongs in the allocator.
- **The release backend writes Cranelift's IR as C** (v0.44). Cranelift cannot vectorize and its
  register allocator spills long-lived values, and steering it from outside lost three times. C
  compilers do both well, and one already comes with the linker. Writing C from the IR `Gen` builds,
  before Cranelift optimizes it, rather than from Anvil's IR, keeps one place deciding what a
  program does: reference counts, checks, layouts and panics are the same instructions, so the
  backends cannot drift. Hand-written C of three programs first showed it was worth it (1.45x to
  1.9x). Only about 50 instructions occur; any other is an error. Integers are unsigned with `-fwrapv`
  and masked shifts, floats are never contracted, memory is reached through casts with strict
  aliasing off. Optimizing the runtime with the program (`/GL` and `/LTCG`) gave nothing (0.98x to
  1.01x), so the runtime stays the library it was.
- **Release is opt-in.** A release build takes about a second against a fifth of one, and tests,
  goldens and fuzzing run many builds, so Cranelift stays the default and the release backend is
  checked against it.
- **One thread ends the program.** Workers overflow their stacks together, as they recurse alike, and each
  printed the panic: 3% of runs, nearly 10% on a busy machine, seen as a golden that failed now and then.
  The first thread to end it reports, and any other waits for the exit.
- **`anvil compare` starts no helper process.** The script it replaces kept a core idle with one, which
  outlived the script when a build failed and held its output pipe open: 3.5 hours of waiting for nothing.
  An idle thread dies with the command, and every run has a time limit. Whether a difference counts comes
  from the runs' own spread, so a program against itself says no difference.
- **Loops are tested at run time, not proved.** Rust and C compilers remove a bounds check when they can
  prove it holds; Anvil has no such facts at most loops, since lengths come from the program's data. One
  test before the loop, of each index at its counter's first and last values, needs nothing proved, and
  only a straight line in the counter can be judged from its two ends, so curves and indexes that depend
  on what is read stay checked. A loop that would stop part way must print everything up to that round, so
  it runs the checked copy rather than stopping early.
- **Clearing is release-only.** Cranelift does not vectorize, so a copy of each loop would cost it build
  time and gain little. Release builds are compared against the other two backends on every golden.
- **`not_held` and "a local the loop changes" overlap.** Breaking the second on purpose was not noticed by
  any program: every reassignment of a local in a loop also shows up as a `Drop` or `Move`, which the first
  rejects. It stays as a backstop, and that is why no test covers it alone.
- **The length and storage of an array are held per function, not per loop.** Cranelift knows a header
  cannot alias elements; the C has no way to say so, and `cl` has no type-based aliasing at all, so after any
  write it reads them again. Values are never changed in place while anything else holds them, calls
  included, so what a local holds changes only at the few places that store to it, and those read again.
  Every binding goes through `store_local`, so a `for` or a `match` needs no special case.
- **`to_lower` does not reuse a text it owns.** It was built and took nothing measurable off word counting,
  where the map's cache misses are the cost, so it came out again.
- **`saxpy` is 0.86x and stays.** Timing its two phases with two clock calls added shows no difference at
  all between v0.45 and v0.46 (462 ms and 455 ms), so it is where that tight loop lands in memory.
- **Ranges are worked out, not tested at run time as clearing is.** A sum is left unchecked only where what
  its operands can be shows it fits. Every assignment to a local counts, and a comparison or a bounds check
  narrows that only until the local changes, or across every round of a loop that changes it.
- **What was tried first and not kept, measured on one core:** profile-guided C (0.99x, trained on a tenth of
  the data), `/arch:AVX2` (1.01x), `/Ob3` (1.00x). With every overflow check gone programs run 1.08x faster
  and with every bounds check gone 1.08x, so no further work on checks can be worth much more than that.
- **The comparison with Rust is timed in turn on one core.** Runs left to the scheduler moved the same Rust
  binary from 0.14 s to 0.23 s, which said v0.46 was 1.11x Rust when it was 1.25x.
- **The gap to Rust on word counting is the program's design, not the compiler.** Ported line for line to
  Rust, with the same slots and hash, the delivered word counter runs in 0.94 s against Anvil's 1.03 s, and
  the tuned Rust in 0.53 s. The same design in Anvil takes 0.70 s, of which `word_at` accounts for 1.09x and
  the design for 1.39x. So the specification now says what the design is.
- **Compiling the same C with gcc on Linux gives the same result as `cl`** (1.25x Rust, against 1.23x), and
  `-O3` adds nothing, so a better C compiler would not close this gap.
- **Not kept, measured on one core:** a `same_at` comparing byte ranges (the ledger using it was no faster:
  1.64x Rust against 1.56x), aligning big arrays to cache lines (1.00x).
- **Speed comes from what agents are told.** Given the Performance advice, three fresh agents each chose the
  design it describes and closed most of the gap to Rust; compiler work on the same programs had found only
  a few percent. The proving ground is how the language is tuned now: agents write, `hot` and the friction
  logs say what stopped them, and that is what gets built.
- **A program computing only what it prints is allowed.** The matrix agent summed just the two printed
  values, O(N^2), checked against its own full product; it is reported apart from the comparison, as the
  Rust and C++ programs compute the whole product.
- **The release C is not written for MSVC's vectorizer.** `/Qvec-report:2` shows it vectorizes none of
  Anvil's loops: it rejects a signed compare of an unsigned value, an index summed unsigned and cast, and, in
  a loop inside another, any address that is not a typed pointer the loop holds fixed. Signed values, plain
  arithmetic where the generator has proved it fits, and typed indexing made the C look hand-written and
  still vectorized nothing, and ran 0.99x overall (0.80x on the blocked matrix program), so it came out. A
  C writer that declares typed pointers per loop is what it would take.
- **`compare` counts cycles on Windows.** Process time there moves in 1/64 s steps, which hid differences
  under 20% on the timed runs agents were given; the cycle count is converted at a rate measured once, by
  spinning a thread against the performance counter, and falls back to process time if it cannot be read.

## M50 (v0.51)

- **Valid values are made, not filtered.** The chess agent asked for an invariant or `requires valid(b)`;
  random boards almost never pass such a check, so the contract lint would report "none of 500 generated
  inputs". A sample fn builds the value from plain arguments, so every generated one is valid and shrinking
  works on what built it. Generation keeps a recipe beside each value; everything without a sample fn in
  it is generated and shrunk exactly as before, so no existing case or counterexample moved.
- **A sample fn has no requires.** It must make a value from any arguments; refusing some would make "the
  value could not be made" mean either a bug or bad luck. Overflow in it is a finding too, unlike in other
  functions, where it counts as outside the contract: a sample fn has no contract to be outside of.
- **It cannot take what it makes**, directly or inside other values, or making one would need one. Sample
  fns that need each other's types in a ring are caught when generating, and say so.
- **A golden case is named by its input.** The output alone would be a file nobody gave input to; so a
  `.out` without its `.in` is reported, as a misnamed input is. The first golden stays `<file>.out`, so
  existing projects change nothing. `mutate`, `measure`, `hot` and `compare` still use the first golden's
  input.
- **Map slots with key tags came out.** On a 4.2M-word count with 312k distinct words, each lookup took
  about 225 ns, waiting on memory; a 16-byte slot holding a key tag skips reading short keys, but doubles
  the table, and the program was no faster (1.38x Rust against 1.32x). Storing entries inside the table,
  as Rust's map does, would save a read per lookup, but the elements' order is what iteration and both
  backends rely on.

## M51 (v0.52)

- **The briefs did not name the new parts.** Agents were given tasks where a sample fn and golden
  cases would help, and found both in the specification; the chess maintainer was told only what
  the maintainer wanted, not how.
- **A call is skipped from measuring once a smaller bound ran out.** Skipping every call whose bound
  is past the limit left only shallow searches, and the growth fit then blamed a field that happened
  to vary (`b.castle`); bounds are loose, so most deep calls finish. Skipping from the smallest bound
  that did run out keeps those and drops the ones that would spend the whole limit.
- **Examples are named by their place, not their line.** A line number changes with every edit above
  it, and with it the approved usage of an unchanged test.
- **Slower-only mutants still survive.** Killing them by usage would need every mutant's runs counted,
  and mutation runs already take a minute on small files; left until it can be made cheap.

## M72 (v0.73)

- **Bytes grow by `+`, not by methods.** `b + s` and `x.to_byte()` reuse the append in place text
  already has, so bytes keep value semantics, E0310 stays, and nothing new reads as mutation. A
  `bytes` with a `push` would have been a second way to do one thing.
- **Variants share slots only of one type.** A slot holds the same type whichever variant is in
  it, so releasing, retaining and comparing by layout stay as they were (equality reads every
  variant's fields: the slots of the others hold zeros or values of the same types). Overlapping
  an `i64` with a pointer would have needed the tag at every release.
- **`filled` and `range` run directly, counting what their loops count.** Usage, step limits and
  coverage come out the same, so no approved usage changes; a run that keeps lines, a trace or
  values runs the statements, and a unit test holds the two ways equal. Cheaper steps for them
  would have moved every program's approved usage.
- **The later read is found by line, not by expression.** The IR keeps lines, not spans, for
  statements; a line is what `profile` shows anyway, and the read in a loop's next round is named
  as that.

## M114

- **Bounds are checked where the code runs.** Generated arguments cannot stand in for memory or a
  device, so a function over either had its bounds checked nowhere. The tests already run it over
  simulated memory, so `verify` holds each of their calls to its bounds: what was a promise of the
  signature is now checked on the inputs that matter, and a kernel can require one on each entry
  point (`unbounded`) knowing it means something.
- **Off the books, and only in verify.** A bound is worked out with the run's counters, step limit
  and recorder put aside, so the steps and bytes the tests report, and their usage goldens, are
  what they were. `anvil test` does not hold bounds, as native code does not count steps, and a
  test must pass or fail alike on both backends.
- **The first call over is named, not shown in full.** Keeping every call's arguments in case it
  breaks its bound would hold a second reference to each array, so the call would copy what it
  changes in place; they are kept only when they are all numbers and truth values, and the
  finding names the test and which of the function's calls there it was.

## M113

- **Ownership is a parameter's, proven where it is used.** A write in `noalloc` code copies only
  when the array is shared, and nothing inside one function can rule out a caller keeping a copy,
  so `var` says the caller hands the value over, and every call makes it so (`Builtin::Owned`: each
  array copied if shared, in the caller, which pays for it). Inside, which locals still own their
  values is a forward walk over the IR once moves are marked, so the last reads are known: a read
  that keeps the value elsewhere loses it, a move or a call of a function that gives back what it
  owns passes it on, and every path must agree.
- **A static check, not a runtime one.** A write that would copy could instead have panicked, but
  that leans on the interpreter and native code sharing arrays identically, which holds only as a
  cost model; here nothing at run time changes: a proven write is one that never copied anyway.
- **Lowered to what is there.** The parameter is hidden and its value moved into a local of the
  same name as the body starts, so the backends' assumptions about parameters (never written, some
  borrowed without a count) stay true, and contracts read the value as it came. A wrapped argument
  is still evaluated last when it moves (`arg_comes_last`), as `xs = add(xs: xs, x: xs.len())`
  needs.
- **Kept small.** Only one index per write is proven (an element's own arrays are not tracked), a
  var parameter is an array or a struct of arrays and numbers, and functions with one are called
  by name only. These cover state passed down a kernel's hot path and back.

## M112

- **Lints, not errors.** A kernel's rules are a project's, not the language's: the same function
  may recurse in a tool and not in the kernel. So they are verify's findings, named in anvil.toml,
  each excused by `allow LINT "why"` where a person judged it (a recursion bounded by a tree's
  height), and an allow that excuses nothing, or a lint that does not apply, is stale as with the
  other lints.
- **Per file, from its own functions.** Each project file reports the functions it declares, so a
  kernel module imported by many programs is reported once. `allocating` reads the declarations,
  where `noalloc` is; the others read the program: recursion from the calls by name (a call through
  a function value is not followed: kernel code passes few, and following them would flag every
  callback), floats from every type a function holds.
- **Raw access is walled, layouts are not.** The intrinsics themselves (loads, stores, atomics,
  fences, ports) belong in the few modules listed as hardware; a layout's accessors are typed and
  checked, so the logic built on them (tables in raw memory) can live anywhere and be tested in the
  interpreter, and `raw_region` makes memory for tests, not hardware access.

## M111

- **Assembly is an extern's file, not new syntax.** `extern "cpu.S" fn halt();` says what C says
  of a symbol of the file, and the file goes where C files go. A function an extern names is the
  only way the file joins a build: a kernel's entry code and hooks have functions Anvil calls too.
- **Hosted runs panic at the call, not at the check.** A kernel's root reaches its assembly from
  main, so an error wherever main or a test reaches assembly would stop `anvil test` on that very
  file. The interpreter panics at the call; hosted builds compile a copy of the program whose
  assembly externs are a failed assertion with the same message (`Program::hosted`), so no
  symbol of the assembly is imported and the backends agree. The host embedding skips such
  programs in `golden check --freestanding`: it compiles with the platform's compiler, which may
  not read the assembly, and the assembly may be a kernel's.
- **Anvil drives the compiler and the linker it is given.** `--target` takes clang's triple and
  passes it when the compiler is clang; a gcc must build for that machine itself, checked by its
  `-dumpmachine`, so the same build runs where only gcc is. Objects are not position-independent;
  everything else a target wants (`-mcmodel=kernel -mno-red-zone -mgeneral-regs-only`) is the
  caller's `--cflags`, so one option serves a kernel and its user-mode programs alike. Without a
  linker script the output is one relocatable object, the embedder's link the rest; with one, a
  final static ELF. The symbols left undefined are read from the ELF itself, not from `nm`.
- **No floating point unless the program has an f64.** Kernels are compiled with
  `-mgeneral-regs-only`, which rejects any floating point, and the runtime's random floats, sorting
  of `[f64]` and floats as text have it: a freestanding build of a program with no f64 anywhere
  sets ANVIL_NO_FLOATS, which leaves them out, as ANVIL_NO_CLOCK leaves the clock.
- **Tested on Linux, where the tools are.** The end-to-end test builds a program with assembly and
  an embedding of raw system calls, linked by a script into an ELF that runs, and an object built
  with a kernel's flags whose only undefined symbols are the hooks; gcc and GNU ld stand in for
  clang and ld.lld there, and ld.lld was checked by hand.

## M110

- **Two declarations, not one.** Memory is reached by bytes and registers are split by bits, so
  `layout` places fields of 8 to 64 bits at byte offsets and reads them with the loads and stores
  of M109, and `bits` places fields of any width at bit offsets within one i64, read with shifts
  and masks. A page-table entry is loaded whole (atomically when it must be), taken apart with
  bits and stored back: a bits field written straight to memory would be a read-modify-write no
  one asked for.
- **Accessors on the name, not a type.** A layout has no values of its own: a descriptor is an
  address, and `Desc.len(at)` reads like the field it is. The calls reuse the syntax of an enum's
  variants (`Shape.Circle(r)`), checked when the receiver is a layout's name no local hides. A
  layout's accessors use hw, as the loads they are; bits' are pure, so the logic of an entry or a
  register's value is tested anywhere.
- **Lowered to what is there.** A layout's accessor is the M109 load or store at the address plus
  the offset (wrapping, as addresses do), with the panic naming the accessor rather than
  `store16`; a bits field is one new builtin of shifts and masks, checked to fit as stores are.
  Nothing new reaches the runtime.
- **The widths and offsets are literals.** They are known as the file is read, so overlaps and
  overruns are compile errors (E0418), and a layout's size is a constant.
- **`at`, `layout` and `bits` stay names.** Each is a keyword only where it starts a declaration,
  as `sample` and `sealed` are, so no program that uses them as names breaks.

## M109

- **Sealed functions, not a transitive `hw`.** Every intrinsic needs `uses hw`,
  which spreads like any effect, but a `sealed fn` keeps it inside, as Rust's `unsafe` blocks do:
  otherwise most of a kernel, and every program calling its drivers, would carry hw and the effect
  would say nothing. The seal is checked both ways (one that touches nothing is E0335, one that
  also declares hw is E0336) and every one is listed by `verify` and `review`, since what it claims
  (no argument makes it touch what it should not) is for a person to judge.
- **A sealed function looks pure, so purity is not asked of signatures where it matters.**
  `ir::touching_hw` follows calls (and function values, once any function that touches hardware is
  used as one) from every use of hw; release builds will not sum such a function's calls into a
  loop, and `cost` and the contract lint will not run it on made-up arguments.
- **Volatile, at its width, checked first.** A load is the access the code says: never merged with
  another, split or dropped, so device registers work and a spin on a flag rereads it. In native
  builds each intrinsic is a call into the runtime, which Cranelift cannot see into (its alias
  analysis would merge two loads of one address); in release builds anvil_hw.h, the same text the
  runtime compiles, is written into the program's C as inline functions, so a load is one
  instruction. Out-of-range values, ports, unaligned atomics and region sizes are checked before
  the access with one message per check (ir::HwCheck), the texts around the value made by the
  compiler and the value written between them by the runtime (anvil_panic_value).
- **Simulated memory is regions, not an address space.** The interpreter holds only what
  `raw_region` made, at addresses fixed per run with a free page after each, so a test's overrun
  is a panic naming the address rather than a read of zeros. Native code cannot check addresses,
  so a program reading outside its memory differs between backends, like any undefined access in
  C; the corpus never prints addresses.
- **Ports are simulated wherever they cannot be real.** User-mode `in` and `out` fault, so `anvil
  run`, tests, hosted builds and the host embedding give each port the last value written; a
  freestanding build calls two hooks (needed only when used, as the clock's is), which a kernel
  writes in a few lines of assembly. Port I/O takes about a microsecond, so the call costs nothing.
- **Left out on purpose.** Reading the time-stamp counter is the clock hook's job (`uses clock`),
  not an intrinsic. Atomics are 64-bit only: rings and locks need no other width yet. Which modules
  may call intrinsics at all is left to a later project lint.

## M108

- **The interpreter's definition, not Ryū's.** ir::format_f64 prints the fewest significant digits
  that, rounded to the nearest (ties to even), read back as the same double. Ryū prints the shortest
  digits anywhere in the interval that reads back, which beside a power of two (where the gap below
  is half the gap above) can be a string the nearest-rounding at that length is not. So the C works
  the definition itself: for each count of digits from 1, the digits rounded to the nearest by the
  exact value, and whether they lie in the interval, its ends in it when the double's significand is
  even (reading rounds a tie to the even one). No parse is needed to know they read back.
- **Exact, with whole numbers.** A double is f * 2^e exactly, so the digits, a tie, and the interval
  are comparisons of whole numbers: Steele and White's scaling (the value r/s, the half gaps mp/s and
  mm/s) in a bignum of 32-bit limbs on the stack, at most 128 of them. `fixed(n)` rounds |x| * 10^n to
  a whole number, ties to even, and writes its digits; a value that rounds to zero keeps its sign, as
  -0.0 does. Parsing takes Clinger's fast path when the digits and 10^|q| are exact doubles (15
  digits, |q| <= 22: one correctly rounded operation), and otherwise divides num by den for 54 bits
  and a sticky one; past 800 significant digits only whether any is not zero counts (halfway between
  two doubles has at most 768), kept as a 1 after the last.
- **In anvil_core.c, for every build.** Hosted builds use it too, so every backend has one
  implementation, and the C library's `snprintf` and `strtod` are gone from float text. Floats as
  text leave E0807 and the build's list of host-only functions; the checker no longer records them.
  E0807's generic-instance note stays: a use in a generic is reported once, naming the instance.
- **Checked against the interpreter, beyond the corpus.** tests/programs/float_text.anv (written by a
  script from seeded random doubles of every kind, powers of two and their neighbours, the ends, and
  for parsing the exact halfway points between neighbouring doubles and just past them, long digit
  runs and the syntax's shapes) matches its golden on native, release and freestanding, on Windows
  and, freestanding with gcc 13, on Linux, as all 233 corpus programs that build freestanding do. By hand, a
  version with 20,619 doubles and 18,036 texts matched natively line for line (38,657 lines).
- **Quicker.** The old loop made up to 17 `snprintf` and `strtod` calls a number. Printing and then
  parsing 300,000 doubles of 15-17 digits took 5,453 ms of processor time in a release build, now
  1,172 ms (4.6x); of short ones (0.1 plus quarters), 1,203 ms, now 234 ms (5.1x).
- **`anvil hot` reads runtime symbols without their prefix.** Since v0.108 a function one runtime file
  defines for another is `anvil_rt_`-prefixed, and on Linux copying an array (anvil_rt_retain_elements)
  showed as "the C library". CI found it once its lints passed again: they had failed on Linux since
  v0.101 (gcc 13 rejected the hosted runtime, fixed in M107), so its tests had not run there.

## M107

- **The runtime is two halves, not two copies.** anvil_core.c holds the objects and everything that
  only touches memory; anvil_host.c holds what needs an operating system. A freestanding build (the
  rest of this milestone) adds a third file beside them rather than a second runtime, so the objects
  have one source and the backends cannot drift.
- **What crosses between the halves keeps its name in the source and gets anvil_rt_ in the object.**
  anvil_platform.h renames each such symbol with a `#define`, so the code reads as before, and the
  library exports nothing a program's own C (`extern "x.c"`) could also define: names starting
  `anvil_` are the runtime's (E0803). Nineteen symbols cross this way, besides seven of the
  runtime's own `anvil_` functions the host calls; the core asks the host for three (`panic_bytes`,
  `runtime_error`, `xmalloc`).
- **The core's messages are written without snprintf.** A message builder over a fixed buffer, using
  the runtime's own integer formatting, gives what snprintf gave, cut at the same byte: 7,680 cases
  (the edge integers, sites up to 1,500 bytes, the three buffer sizes) compared equal before it
  replaced the twelve calls. Floats as text keep snprintf and strtod for now, in the host half;
  M108 replaces them.
- **What the core still asks of the C library is only memory:** memcpy, memcmp, memmove, memset,
  memchr and strlen, and calloc, realloc and free for the pools and large objects. The freestanding
  half provides those; nothing of stdio, threads or the system is left in the core.
- **The core asks its platform for nine things, and anvil_free.c is a platform like anvil_host.c.**
  Memory (`xmalloc`, `xzalloc`, `xrealloc`, and `xfree`, which takes the size), a panic in three
  calls (`panic_start`, `panic_write` for each piece, `panic_finish`), and `runtime_error`.
  Freeing with the size costs the hosted build nothing (every caller knew it already) and lets an
  embedder's allocator keep no headers. There is no resize hook: anvil_free.c grows a large block
  by allocating, copying and freeing, so an embedder writes the least it can.
- **A panic is written in pieces, so saying one allocates nothing.** `panic(message)` and a failed
  `assert(a == b)` built their text in a heap buffer; now pieces gather in a 256-byte buffer on the
  stack and go out a buffer at a time, so an escaped quote costs no write of its own. The platform
  writes the `panic: ` and the line end. The one exception is a panic inside a `parallel_map`
  worker of a hosted build, whose message is kept (grown with realloc) until the workers stop, as
  the panic of the first failing element. Checked against the runtime before the change on nine
  cases (long messages, long and short text with every escape, numbers, bounds, exit codes, a
  runtime error): the same stdout, stderr and exit code, and in the freestanding build no
  allocation after the panic begins.
- **What changes as the program runs is per core in a freestanding build.** The pool, the parse
  flag, the random sequence, the count of live objects and print's buffer live in a context the
  embedder gives each core; hosted builds keep globals and thread-locals, unchanged (no hosted
  build would gain from contexts). The pool is inside the context, so a core's first object needs
  no allocation for it. `-DANVIL_ONE_CONTEXT` makes the lookup a static.
- **The clock counts from the context's start.** `clock_ns()` is time since the program started
  (docs/SPEC.md), and an embedder's clock counts from wherever it likes (a kernel's, from boot), so
  anvil_context_init reads the hook once and clock_ns subtracts that reading. A program that never
  reads the clock gets ANVIL_NO_CLOCK in its build's header, and neither read happens: its embedder
  need not define the hook.
- **No `anvil_test_count`.** The runtime does not know how many tests a program has (the generated
  entry does, and says "no test with index N" past the last); `anvil test --list` and build.json
  give the count. The design's entry point is dropped.
- **memchr and strlen keep the runtime's prefix in a freestanding build.** No C compiler calls them
  on its own, so anvil_free.c defines them as `anvil_rt_memchr` and `anvil_rt_strlen` and leaves
  the names to the embedder; only the four memory functions a compiler may emit calls to take C's
  names. On x86-64 memcpy and memset are `rep movsb` and `rep stosb` (fast on every processor with
  ERMSB, and never turned back into a call to themselves).
- **A freestanding build is the release build's C with another prelude, and compiles nothing.**
  The two preludes share everything after their includes; the freestanding one includes no C
  library header and spells memcpy, sqrt, fabs and abort as builtins (gcc, clang) or intrinsics
  (MSVC), so the generated code is the same text and hosted builds' C does not change at all.
  `-o DIR` gets program.c, the runtime as the compiler holds it, anvil_embed.h, the program's own C
  files under `c/` (by their names alone, so none lands outside DIR), and build.json. The embedder
  compiles; choosing its compiler and its target is A4's business, not this step's.
- **The build's header carries its settings, so the embedder passes no -D.** anvil_platform.h is
  written with ANVIL_FREESTANDING first, and ANVIL_NO_CLOCK when the program never calls clock_ns:
  then anvil_free.c leaves out the one function that calls the clock hook, which build.json leaves
  out of `hooks`. Which runtime functions a program calls comes from its code, not from its
  effects, so `uses clock` with no call needs no clock.
- **Until E0807, the build refused what a freestanding build lacks.** A program calling a runtime
  function only anvil_host.c defines (`HOST_ONLY`: floats as text, args, env, stdin, files) was an
  error naming those features, and nothing was written; a link would otherwise fail later, far from
  the cause. It stays as the backstop behind E0807. A test checks that every function the generated code may call is defined by the
  freestanding runtime or listed as host-only. Of the 234 corpus programs 198 build; 36 are refused,
  31 of them for floats as text alone, which A1b gives back.
- **Checked against hosted release builds, all 198.** Each was compiled with MSVC and linked with
  a host embedding (hooks on the C library, the virtual clock, the hosted leak check's text): the
  same stdout, stderr and exit code as the hosted release build, the two stack-overflow programs
  included once the embedding caught the fault and called anvil_stack_overflow, as anvil_embed.h
  asks. The embedding becomes the repository's in the milestone's host-embedding step.
- **No libgcc either.** With gcc's freestanding flags on Linux all 198 compile, and linked with the
  runtime each leaves only the hooks undefined, but for count_ones, whose popcount gcc turned into
  a call to libgcc's __popcountdi2 on a target not known to have the instruction. The freestanding
  prelude counts bits by shifts and masks there instead (with -mpopcnt, or MSVC, it is the
  instruction still); count_ones then gave the hosted build's output on Linux too.
- **`export fn` is a keyword, not a list in anvil.toml.** It sits on the function, as `extern` and
  `noalloc` do, and the root file holds every export, so that file lists what the outside world can
  call (E0805 elsewhere, and on generics and methods: C calls one name). Exports take and give what
  externs do (E0804), and a name that cannot be its C symbol is E0806: main, anvil_, the four
  memory functions, C keywords and reserved names, and an extern's name, checked once every module
  is, since an imported module's extern keeps its C name under a module-qualified Anvil one.
- **Only freestanding builds give an export its C name.** The interpreter, tests and hosted
  executables call it as any function. A hosted executable exporting `write` or `free` would take
  the C library's place for the whole process, with no error from the linker, and E0806 cannot
  list the C library's names; nothing hosted needs the name. The design had hosted builds export
  too; this departs from it on purpose.
- **An export is a wrapper with the C name that calls the Anvil function.** Anvil's functions keep
  their internal symbols (`anv3_name`) and every release-build version (`_small`, `_whole`); the
  wrapper is one call the C compiler inlines. Its signature is the function's own, which for i64
  and f64 already is C's.
- **anvil_init makes the program's data ready, so an export can run before main, or without it.**
  The C writer fixed up data holding addresses (a function value's code, say) at the start of the
  entry, which a kernel calling `syscall_entry` would never have run. It now writes
  `anvil_program_init`, which anvil_init calls and the entry calls too (it only writes addresses, so
  twice is the same as once). A test calls three exports from C before main, one of them reading a
  function value, then runs main.
- **The selfhost lexer, parser and formatter know `export`,** and declare.anv says E0805 for a
  generic export where it says E0800 for a generic extern; bodies.anv leaves an exported function
  beyond its layer, as it does an extern, so the rest of E0804-E0806 waits for the layer that
  checks externs. The function node's new kid is the last, so no other kid moved.
- **Checked on Linux by hand until the repository's test does it.** With gcc 13 (Ubuntu 24.04) both
  pairs build at -Wall -Wextra -Werror; the nine panic and memory cases agree between hosted and
  freestanding; and the freestanding pair linked with `-nostdlib -static` against a `_start` whose
  hooks are raw system calls runs them alike, with only the six hooks undefined beforehand. That
  check found the hosted runtime did not build with gcc 13 at all, before this milestone too:
  helper_main loops forever and has no `return`, which gcc's -Wreturn-type rejects in C. It returns
  NULL after the loop now, outside Windows only, where MSVC would call the line unreachable.
- **The checker records what only a hosted build has; the build decides it is an error.** Every
  program's IR carries each use (`host_only`: where, what, what it needs), found where the checker
  builds the call or sees an f64 shown as text. `anvil check --freestanding` and the freestanding
  build turn them into E0807, one per place; any other check or build ignores them. So the checker
  takes no build mode, the same program checks the same way everywhere, and the uses are there for
  whatever else wants them (the outline, an agent).
- **E0807 is per use, at the use.** The backstop could say only that a program uses files somewhere;
  the error points at each `read_file`, each `"{x}"` of an f64, each assertion comparing f64s (whose
  failure shows both sides as text). It has no fix: a replacement depends on the program.
- **A generic's use is found in its instances.** A body is checked once with `T` abstract, where
  `"{x}"` shows no f64, then again quietly for each instance, where it may. Uses are recorded quietly
  too, once per place, so `show(2.5)` reports `"<{x}>"` in `show`'s body with a note naming
  `show[f64]` and where it is used, and `show(3)` alone reports nothing. A quiet trial check (a
  receiver's type learned before the call is checked) can only record a use the real check records
  again.
- **Only what the build holds is an error.** A freestanding build compiles main, the exports and
  the functions they reach, and no tests. So each use records its function (none in a test), and
  E0807 is reported for uses in functions reachable from those entries through calls and function
  values. A first version reported every use in the source, and the exports test, whose test block
  asserts on an f64, stopped building: a helper only tests call, or a test's own assertion, is the
  hosted test runner's business.
- **The checker and the backstop are held to agree.** A test compiles every corpus program both
  ways and compares the features E0807 reports with those the generated code imports: the same for
  all of them, so neither misses what the other sees.
- **The host embedding ships with the compiler, not in tests/.** The design put it at
  tests/freestanding/embed_host.c; `golden check --freestanding` and `fuzz --freestanding` must
  work in any project, as `--release` does, so it is runtime/anvil_embed_host.c, written next to
  the build and linked with it. It is an example embedding too, in one file: the hooks on the C
  library, one context, and what a checked run needs (ANVIL_CHECK_LEAKS with the hosted text, the
  virtual clock, running out of stack as the spec's panic: a vectored handler on Windows, a
  thread with a known stack and a SIGSEGV handler on its own stack elsewhere).
- **A freestanding build holds only what main and the exports reach.** The code generator gave
  every function code; fuzzing found a program whose helper nothing called printing an f64,
  which E0807 rightly passed and the build's backstop then refused. Now a freestanding entry gives
  code to what `ir::reachable` finds from main and the exports, the same functions E0807 judges,
  and the rest stay declared and are never written. An embedder links no code that never runs.
- **Skipped is counted and named, never passed.** `golden check --freestanding` lists each program
  a freestanding build cannot hold (`SKIPPED file: freestanding: uses …`) and counts it apart from
  the matches; its other backends still run, and a skip is not a failure. The features are named
  in one order (args, env, stdin, files, floats as text). The whole corpus: 198 of 253 programs
  match their goldens on the freestanding backend; 55 are skipped, 34 only for floats as text.
  Fuzzing skips the same way: of seeds 1..30, 15 agree on all four backends and 15 print an f64.
  A1b gives those back.
- **The suite checks a sample; the corpus runs by hand.** Each freestanding golden compiles three
  C files and the embedding, so the whole corpus takes minutes; the suite checks nine corpus
  programs (running out of stack, panics, exits, maps, closures, parallel_map, bytes, contracts),
  a project with the virtual clock, a skipped program and an unreachable helper, and six fuzz
  seeds. `anvil golden check --freestanding` before a release runs them all, as `--release` is.
- **On Linux the embedding runs as on Windows; the summed recursion did not end with gcc.** With
  gcc 13 a program linked with anvil_embed_host.c gave the interpreter's output byte for byte, and
  a runaway recursion its stack-overflow panic, exit 101 (through the SIGSEGV handler on its own
  stack). But stack_overflow.anv (`return 1 + deep(n + 1)`) ran for minutes: the release backend
  sums such a function into a loop whose small-argument version first counts up to its bound, about
  2^31 rounds, and the fallback for arguments past it called the function again, through that count,
  at every level of the recursion. MSVC works the count out without running it (0.76 s in all); gcc
  runs it. The same C is a hosted release build's, so hosted release builds on Linux and macOS had
  it too, from before this milestone.
- **The copy a summing loop gives up to calls itself, and a loop with no bound gives up after
  2^20 rounds.** The copy as written called the function, which chose a version and started a loop
  again at each level: now its calls of itself go to itself, so the fallback recurses for real and
  a small-argument loop runs to its bound once, not at every level. A loop whose arguments have no
  bound (the version for large ones, or a function with no versions) summed a runaway recursion
  until its sum overflowed, 2^63 rounds, where the program it stands for runs out of stack: past
  2^20 rounds (a 64 MiB stack holds about a million of the smallest calls) it goes to the copy,
  which gives the same total or runs out of stack as an unsummed build does. Counting rounds in
  the small-argument version too made Fibonacci 1.4x as slow (906 ms against 641 ms of processor
  time for fib(40)); counting only where nothing else bounds the loop, the two take the same time
  (703 ms each). stack_overflow.anv now ends on Linux in 0.16 s, as on Windows, and every golden
  still matches on the release backend. A small-argument recursion whose arguments never move
  (`f(n) = 1 + f(n)`) still sums until it overflows, as before.
- **No stack protector in a freestanding build.** Ubuntu's gcc turns it on by default, and each
  protected function then calls the C library's `__stack_chk_fail`; `-fno-stack-protector` joins
  the required flags (MSVC's `/GS-` was there already).
- **Linked with no C library, by the repository's test.** tests/freestanding/no_libc_start.c is a
  `_start` whose hooks are raw system calls and a static arena. The test (Linux x86-64 only, so CI
  runs it on Ubuntu) builds two programs freestanding, compiles them with the required flags, checks
  that what `ld -r` leaves undefined is only the hooks build.json names, links them `-nostdlib
  -static`, and runs them: output, panic and exit code as a hosted build gives them. Run by hand
  under WSL (no Rust there) it did all that; the test itself is checked on Windows only for compiling.
- **The corpus on Linux, by hand.** Each of the 198 programs that build freestanding, compiled with
  gcc 13, linked with the host embedding and run as a golden run, matched its golden byte for byte.
- **No `anvil test --freestanding` yet.** A freestanding build holds main and the exports, not
  tests; running tests through the embedding needs a test entry in the freestanding build, which
  waits for an embedder that wants it.

## M106

- **Text against a literal is compared in place.** A literal's length and bytes are known when the
  program is built, so `kind == "let"` reads the length and, when it is the literal's, the bytes in
  loads of 8, 4, 2 and 1, with no call; the text is read where it is held, with no count of its own,
  unless what is compared with it could change or hand over what holds it. Up to 32 bytes: a longer
  literal, and an order, still go to the runtime.
- **A checker's own files are left out of its breaks' comparison.** bodies.anv now reaches its
  bodies, so breaking it changes its own dump: the deliberate breaks are judged on every other
  program, which only the checker's behaviour can change.

## M105

- **Constructors go with the built-ins.** `Some`, `None`, `Ok` and `Err` are checked in this layer
  rather than with enums: the built-ins give Option and Result values, and a layer that could make
  them but not write them would leave most of those programs beyond it. Variants of enums, even
  FileError's, wait for the enums layer.
- **A table grows unshared.** declare.anv took a table out of the checker before growing it, and
  read the rest of a result before keeping its checker, so the table is changed in place; shared,
  it was copied whole for each name declared.
- **A command works on a deep stack.** Checking and lowering recurse once for each level of
  nesting, so a long chain of `||` overflowed the main thread; rather than a limit on how deep a
  program may nest, `anvil` and `anvil-mcp` run on a thread whose stack is reserved large (1 GiB, as
  the interpreter's), and a panic there goes on unchanged.

## M104

- **The IR is what is compared.** The bodies are compared by the IR they build, printed the same
  way on both sides (the test prints the compiler's), not only by their errors: a clean program
  has no errors, and the IR is what the backends are given.
- **A layer says where it stops.** Rather than half-check what it does not cover yet, the bodies
  layer finds the first method call, built-in, enum, `match` and the like, in the order the
  compiler checks, and reports only that; both sides walk the program alike, so a program is
  either compared whole or said to be beyond.

## M103

- **Constraints wait for methods.** A module's types are resolved before its methods are recorded
  and its interfaces' methods resolved, so an interface constraint checked at once could only be
  wrong. Checks of concrete types against interfaces are kept until both are known and run then;
  a generic's shape is resolved after that, so it checks at once.
- **Calls carry what changes.** Anvil has no references, so code that updates a struct passes it
  and gets it back; flattened, that is every word both ways. The code generator finds results
  that are a parameter as it came (through branches and calls, assuming so of a function until its
  code says otherwise) and drops them with the parameters left unread, rather than adding
  references to the language.
- **The C is written small.** The C compiler would remove dead code itself, but decides whether to
  optimize by a function's size before it does; removing it first keeps large functions optimized.

## M102

- **Declarations compared by what they resolve to.** Errors alone would pass a checker that gives
  a field the wrong type and no error; each module's items are printed as their declarations
  resolved them (types as messages show them, constants as their values), so a wrong type is a
  difference wherever it is, and each fix's edits are printed, not only its description.
- **The layer stops at generics.** A generic struct is instantiated as types name it, with its
  constraints checked, so generic declarations are half of type checking; a program that has any
  is said to be beyond the layer by both sides, and the test requires most programs to reach it.
- **The speed was in the code generator.** Half the Anvil checker's time was one function's joins
  passing every local along, because a block after a `return` gave each local a zero of its own.
  Fixing that helped every function of that shape; the changes to the Anvil code itself measured
  as nothing or worse and were dropped.

## M101

- **Checking in layers, each compared whole.** The checker is 7,600 lines whose passes lean on
  each other; a layer that stops where the compiler's would stop can be compared with it byte
  for byte, where a half-written checker could only be compared on the programs it happens to
  finish. The first layer stops where `analyze` would start checking types.
- **The compiler gained a seam, not a mode.** `read_program` is the first half of `analyze`
  split off, which `analyze` now calls; nothing checks types differently for the test.
- **A file that cannot be read, in the test's words.** `FileError` says what went wrong but not
  the system's message, which differs by platform; the test's loader names each `ErrorKind` as
  check.anv names each `FileError`, so everything else is still the compiler's own text.

## M100

- **Compared as text, not tokens.** The Anvil lexer and the compiler's each print one line a
  token (strings as hex, floats as `print` writes them) or each part of an error; the test
  compares those, so either side can change its own data shapes and a difference names the file
  and line.
- **The compiler's rules, mirrored.** Where the compiler leans on Rust (`trim` takes Unicode
  whitespace inside `{ }`), the Anvil lexer writes the same rule out rather than using `s.trim()`:
  the aim is the same answers, and the difference is a finding, not something to hide.
- **Keywords and punctuation as their text.** One `Fixed(text)` variant, not seventy: a match
  with no catch-all arm would have to list every one wherever a token is looked at.
- **A uniform syntax tree.** parser.anv builds nodes of a kind, a span, a text and children, laid
  out as the test lays out the compiler's typed tree: a typed tree would need every match over 21
  expression and 12 statement kinds to list them all, and a formatter walks a uniform tree as
  easily.
- **An error carries where the parser was.** Recovery restarts from the error's position, so the
  Anvil parser returns it with the diagnostic rather than only the diagnostic; the test's breaks
  check that the position is the compiler's.
- **A uniform syntax tree, codes for tokens.** The Anvil parser keeps each token's kind as a
  number, its place and name in arrays laid out once: a token is ten words (every variant's
  fields), and asking one for its shape copied them all, hundreds of times a file.
- **The formatter threads its printer.** With no references, printing an expression hands the
  printer back: a function literal's body marks comments used, and a returned function type the
  parentheses the layout adds, as the compiler's shared cells do.
- **Small-argument copies only where they pay.** A copy doubles a function's code for the checks
  it leaves out; it is made when the function has at most 64 machine words of values for each
  (Fibonacci 13 words for 2, every test's and benchmark's under 46; a parser's steps over 130).
- **Fresh stores, moved `?`.** A `let` in no loop, its local's only one, stores into an empty
  local: nothing to release. `?` hands its value on and empties its hidden local, so the end of
  the function releases none of those. Together they took the parser's C from 26.5 MB to 14.7.
- **Not: one call to release each local at the end of a large function.** It took 30 s off the
  parser's build and made it a third slower to run: functions called for every token end there.
- **Not: punctuation and keywords as literals, text freed inline.** Returning `"("` rather than
  slicing it makes no text for most tokens, and an array's release could free its own text without
  a call; neither moved the lexer past the 3.8% its runs move by, so neither was kept.
- **Native for everything, the interpreter for some.** Interpreting all 4,400 texts takes minutes;
  the native build does them in seconds, and the interpreter still lexes the lexer's own source
  and 200 generated texts, so both backends are held to the compiler's answers.

## M99 (v0.100)

- **Both factors 0 or more.** Below `h` and `w` alone does not bound `r * k`: two large negatives
  multiply to more than `h * w`, so each factor and the added `c` must be 0 or more, by range or
  by something 0 or more below them.
- **A product is learned only where it surely ran.** One worked out right of `&&`, or in one arm
  of an `if`, says nothing after it: products are recorded only outside branching, and met
  across an `if`'s arms like every other fact.
- **A range loop's end is often a move.** `for r in 0..h` with `h` read no more ends in a moved
  `h`, so the counter is below the local the move reads, not the expression.
- **The maps stay at 3/4.** Filling the table to 7/8 made the map bench 1.38x Rust's time from
  1.13x: the longer probes cost more than the smaller table saves.

## M98 (v0.99)

- **Facts from tests, only plain ones.** `i < xs.len() && xs.pop() > 0` compares with a length
  the branch no longer has, so only a test that changes nothing is learned from; an index below
  0 by its local's range is still checked, whatever the test said of the end.
- **A counted step is carried, not walked.** `if c { i = i + 1; }` may become a select whose
  branch is never emitted, so what the branches knew is not kept for it: the step's own fact
  (one less short) is. Keeping the branches' facts let a read one past the end through.
- **Rust's `pop` heap, now.** v0.98 dropped it as no faster, but with its walk down free of
  checks it is 1.07x as fast as the old sift-down in routes, the same as hand-written C. The
  interpreter counts more steps for it (two loops for one): routes 14%, heap programs 5-24%,
  approved, as the compiled run is what is timed. `sink` stays for `heap_of`.
- **Reads by value know the array too.** An element read as a value (`return xs[i + 1]`) passed
  no array to its check, so neither a test nor an earlier check could leave it out; it does now,
  unless its index changes something.

## M97 (v0.98)

- **Eight rounds at once, loads before stores.** Two rounds at once left matmul 1.13x Rust's time;
  four pairs a round, each statement's four worked out before any is stored, made it 0.86x. The
  C compiler cannot move a load past a store to memory it cannot tell apart, so the order the
  loads are written in is the order they go out; a later statement still reads what an earlier
  one stored, as in a round.
- **A multiple test, not a remainder.** MSVC works `v % 7` out whole (a multiply, shifts, a
  multiply back) even when only `== 0` is asked; one multiply by the inverse and an unsigned
  comparison answers it exactly, for every `i64`. 1, -1 and the least i64 are left alone, and 0
  still panics.
- **A kept length only where nothing else can see the array.** The length a push writes is read
  back by the next round, as the compiler cannot tell the element stored is not the length. Kept
  in a variable it is not, but only where the push is the round's only mention of the array: a
  round that reads, copies or pushes it again pushes as before. pipeline showed no gain from it
  alone (its rounds wait on fresh memory), but the reload is gone.
- **Tried and dropped.** A heap that takes the least's place to the bottom and lifts the last
  value back (Rust's `pop`) saved nothing in routes and cost 1-7% more interpreter steps; a tuple
  order as a select made MSVC branch on it, routes 4% slower.

## M96 (v0.97)

- **A local that steps is bounded by the rounds, not proved.** A merge's places move one way by
  one or not at all each round, so after r rounds each is within r of where it began; testing
  where it begins and where the rounds could take it needs nothing proved about how the runs
  compare, as testing a counter's first and last values does. More than one step on some way
  through a round, a step in a `match` arm, or a `continue` in a `while` (which skips the count)
  leaves it checked as written.
- **Clearing a check must keep what the check taught.** With the merge's checks cleared, the
  facts they gave (`ib` is 0 or more) went with them, the step back's overflow test came back,
  and MSVC made the step a branch: 25% slower than with the checks. A cleared index now bounds
  its local just as a checked one does, and a step back in a branch of its own is worked out
  with no branch, so the step no longer depends on what MSVC chooses.
- **Runs of 4 by a network of neighbour swaps, not insertion.** Insertion ends each element's
  move on a test nothing predicts. Six swaps of neighbours, each only where the second is
  strictly before the first, sort four with no branch and keep equal ones in order; two more
  merge passes cost less than the mispredictions saved. Up to 16 elements still go by insertion,
  which is fewer steps; a large sort takes 3-5% more interpreter steps, re-approved.

## M95 (v0.96)

- **A line's fields are found byte by byte, not with `memchr`.** A field of comma-separated
  numbers is about ten bytes; `memchr` is fast over long text but a call and a setup each time,
  and the split called it twice a field (once to count, once to place). One pass keeps up to 16
  places on the stack; a line with more goes the general way, so no line is too long.
- **One pool without a thread-local read, until a thread starts.** The pool is per thread so
  parallel_map's workers need no lock. Before any thread starts, the one thread's pool is a plain
  global; `start_thread` marks threads started before the thread exists, and the thread that
  ran till then has the same pool as its own, so it finds it either way. The test is written at
  each use: MSVC did not inline a function for it, and the call made binary trees 7% slower.

## M94 (v0.95)

- **Fibonacci's two calls become one a round after all.** M82 kept them because the order of the
  sums decides which overflows. A running sum that stays 0 or more settles that: every sum the
  calls would make is the total less a running sum, so fits whenever they all do; when one does
  not, the call is worked out again as written. That costs nothing anyone can see only because
  the function is pure, so a function that prints keeps its calls.
- **The loop is entered at its top when only tests come before it.** M83 found such a loop no
  faster in C. Entered past its first test, MSVC writes the first round out again, tested at the
  loop's top: three taken jumps on the commonest call (n of 2 or 3) where the loop tested at its
  end takes one, and only 1.1x as fast as two calls. Entering at the top runs again only tests
  that cannot fail, which MSVC then drops. Other statements before the first sum are not run
  twice: the first round goes on past them.

## M93 (v0.94)

- **A merge's two ends, measured again on a quiet core.** v0.93 found the merge from both ends no
  faster with the machine 62-97% busy: a busy core's other thread takes the room the second half
  needs. Alone on a core it is faster, so it is taken. A comparison that does not order may now
  be called on pairs the forward merge never compared (a comparison that panics may panic where
  it did not); the result is still every element once, and for one that orders, the same.

## M92 (v0.93)

- **A checked index bounds the local given it, not the place it was read.** The fact "0 or more
  and below a length" is about a number, so it survives whatever happens to the array after;
  only giving the local a new value ends it. Facts from a test's right side of `||`, or from
  one branch, are not taken: that part may not have run.

## M91 (v0.92)

- **MSVC stays the release compiler on Windows.** clang-cl (LLVM 23) on the same C was faster
  on some programs and slower on others, about even over the sixteen; where it was far ahead
  (the Game of Life) the difference was a remainder it shared across written-out copies, which
  Anvil now shares itself.
- **One flag per constant of the loop inside.** A `let` reading the inner loop's variable has a
  value for each of that loop's constants; each gets its own flag and value, chosen by the
  constant of the copy being written out.

## M90 (v0.91)

- **Worked out once means by whichever copy gets there first.** Taking the `let` out of the loop
  would divide even when no copy reaches it, and panic where the program did not; a flag per
  `let`, set by the copy that works it out, keeps the panic where it was and costs a test the
  processor predicts.
- **Only divisions and remainders.** Anything cheaper costs less to work out again than the test.

## M89 (v0.90)

- **Static only where nothing writes.** A literal elsewhere is fresh, and code writes into it in
  place; the array a `for` goes over is only read, so there it can be static data.
- **Each written-out copy starts from what was known before the loop.** A `continue` reaches the
  next copy from inside this one, so what a copy learns cannot carry into the next.
- **A drop before `return` or `break` leaves no later round.** The function's locals are dropped
  on the way out; only a drop the loop goes on after can change what a later round indexes.

## M88 (v0.89)

- **Only tests that cannot fail are worked out whole.** `&&` and `||` skip their right side; one
  that only compares numbers and flags already at hand has nothing to skip, so computing it is
  the same program. An index or a call there keeps the branch.
- **`sort_by` stays a merge sort.** Stable, the same answers for any comparison that orders, and
  blocks of 4096 merged while in cache took most of what was left (a pass over 2 million records
  reads and writes 64 MB).
- **The heap kept its sink.** Taking the gap to the bottom and the value back up, as Rust's
  BinaryHeap does, was 4% faster on Dijkstra but 88% more steps for a queue of equal priorities,
  where the old sink stops at once; branchless tuple order took most of the gain anyway.

## M87 (v0.88)

- **A copy per literal, not inlining by hand.** The copy keeps the function's own code and
  signature and only turns `f(x)` on a known parameter into a direct call; the C compiler then
  inlines the literal. The closure object is still made and passed, so captures read as before.
- **Reserve copies what the first push would.** Copying a shared array before the loop instead
  of at its first push changes nothing a program can see, and gives the copy all the room.
- **`keep` writes only what moves.** `if n != i` keeps an array whose elements all hold from
  being copied when another local still holds it.

## M86 (v0.87)

- **A line view keeps nothing in its local.** The loop's `held` local already holds the text; the
  round keeps where the line starts and ends, and the variable stays empty, so every way out of
  the loop releases what it did before. Only `len`, `parse_i64` and a split into a view may read it.
- **A field search stops at its line's end.** Searching the rest of the text for the last field of
  every line would read the text once a line.

## M85 (v0.86)

- **A split view is an ordinary array of (text, from, to).** Released as any array of such
  tuples is, it needs nothing new on `return`, `break` or a move; its length is the number of
  pieces, so `len` of it is unchanged. Only its elements' reads are compiled differently.
- **Views only where every use allows them.** One loop over the pieces, call, capture, write or
  move of the local keeps the pieces as before; the check looks at the rest of its block.
- **The line stays a text for now.** Viewing `for line in text.split("\n")` too would save one
  more piece a line (about 8%), but every use of `line` would need a view's form.

## M84 (v0.85)

- **`[]` is static, and not fresh.** One empty array per type, counted -1 as static text is,
  costs nothing to make or free; what writes to an array it does not surely own already copies
  it first, so the only change was that `is_fresh` no longer calls `[]` fresh.
- **Digits eight at a time.** Two digits a division chained each division on the one before; an
  eight-digit block's four pairs come from two divisions that do not wait on each other.
- **Counting a split's pieces first was tried and taken out.** It saves growing the array, but
  costs a second search of every line; on a busy machine the two could not be told apart.
- **Approved with `--busy` when the user said to.** Background services (a virus scan, the search
  indexer) kept a third to a half of this 12-thread machine busy and would not stop; each
  benchmark's own runs still moved only 2-10%, so the ratios were kept.

## M83 (v0.84)

- **An element passed to a reader borrows like a local does.** The array its local holds keeps it
  alive through the call, as long as no argument changes anything; one that does (`pair(a: xs[1],
  b: xs.pop())`) still counts it, or the pop would free it while the call reads it.
- **A busy machine is said, and not approved.** Other programs on the machine slowed runs here by
  1.6x and moved ratios by a quarter; approving then would store that, and every later run would
  be judged against it. Watching for 300 ms before each benchmark costs a few seconds a run.
- **Fibonacci's loop was built in C first and not in the compiler.** Keeping its sums' overflow
  exact took six words across each call (nearly three times as slow), and a lean form with a
  fallback to the plain function ran no
  faster than the two calls: MSVC's calls are cheap, and what LLVM gains it gains elsewhere.

## M82 (v0.83)

- **The benchmarks grew where Anvil was untested.** Allocation, deep recursion and text parsing
  showed two real gaps (Fibonacci 2.0x Rust's time, parsing 1.35x) that the nine had not.
- **A one-miss map was measured first and not built.** Keys and values in the table, beside
  their hashes or with them, ran the map of numbers no faster than the table pointing at the
  elements: the processor overlaps the lookups of different keys.
- **Fibonacci's two calls stay two.** LLVM turns one into a loop by summing in another order; with
  every `+` checked, the order decides which sum overflows, so the result could differ.
- **A split loop holds the text, not the pieces.** `held`, released as before on every way out,
  keeps the text alive, so `break`, `continue` and `return` need nothing new.
- **calloc for map tables was measured and taken out.** No faster: the C library zeroes it anyway.

## M81 (v0.82)

- **A loop's calls choose their version once.** The dispatcher's test of every argument, each
  round, kept the C compiler from unrolling the spectral norm's loop as it does C++'s; testing the
  arguments' lines at the first and last round, as array indices already are, removes it. Only
  numbers and locals under `+ - *` count: an array's length may grow in the loop.
- **Two-ended loops were tried and taken out.** Clearing `while lo < hi { ...; lo = lo + 1;
  hi = hi - 1; }` made pancake flips 11% slower: their loops run two or three rounds, and the
  test before each costs more than the checks it saves.
- **The key after the last one found.** One comparison with the next element finds a walk's keys
  in turn; the hash is still worked out and kept, since a remove that follows needs it.
- **A fuller table was measured and kept as it was.** At 865,000 number keys, a table 82% full
  ran the map of numbers 1.5x as slowly as one 41% full: the probes clustered.

## M80 (v0.81)

- **The common case inline, the runtime for the rest.** An append onto text only its local holds
  with room, the room before a loop that pushes once a round, and `&&` as jumps are written into
  the compiled code (both backends, through the IR), so the C compiler sees them; everything else
  still calls the runtime, which keeps every rule. Compiling the runtime with the program
  (link-time code generation) was tried first and won only 4% on word counts.
- **A borrowed piece costs no count.** The piece appended is read where it lives (an element of a
  held array, a local, a literal); counting it up and down again made word counts' text building
  take a fifth longer.
- **Room only for rounds that surely run.** A loop that can `break`, `continue` or `return` gets
  none: room made for rounds that never come could be any size.
- **Top byte first, then each bucket in cache.** Eight passes over all the numbers were bound by
  memory; one pass to 256 buckets and seven over each (in cache) ran 5 million numbers 20% faster.
  Write-combining buffers and an in-place first pass (American flag) were tried and were slower.
- **Map tables three quarters full.** Eight slots share a cache line, so a search seldom reads a
  second; the smaller table stays in cache (70,000 words: lookups 15-20% faster). A key's pointer
  in a 16-byte slot, so the key and the element load at once, was measured and gained nothing.

## M79 (v0.80)

- **Speed is measured against the other languages, not guessed.** `anvil bench` builds each
  version as it ships and times them in turn on one core, as `compare` does; the approved ratios
  are this machine's, so a run elsewhere may need approving again before it can fail.
- **Every version must print the same.** A benchmark whose versions disagree measures nothing, so
  output is compared first, line ends normalized because C++, Python and Java write `\r\n` on
  Windows; programs draw their data from one shared LCG so no input files are needed.
- **Map table tags were tried and taken out.** Keeping a key's first bytes (or an `i64` key itself)
  in each 16-byte table slot did not speed word counts and slowed a map of a million numbers by
  about 8%: the bigger table cost what the saved reads won.
- **Small-argument versions are chosen by range analysis.** The bound is the widest of 2^31, 2^24
  and 2^16 that proves the most arithmetic; the choice is a guard of one unsigned compare per
  argument, force-inlined, with the whole version kept out of line.
- **Vector loops only where the result is the same bits.** Two lanes, each the scalar operation,
  and only when no round reads what another writes; anything else stays scalar.

## M78 (v0.79)

- **Tuple keys are kept by shape, not encoded.** The runtime map's one-bit key kind became a shape
  (how many slots, which hold text); keys of several slots are found through their address. An
  encoding into bytes would have needed decoding for `keys()` and a second order to keep agreeing.
- **Slice keys are a compiler change, not an API.** The agent asked for a lookup by slice; the
  compiler finds `data[a..b]` in place where it is written as the key, so programs already
  written that way get it. The range is checked where the slice would be made, so a panic comes
  where it did, before the value is worked out.
- **Borrowed captures need the function value to outlive its call.** A call through a function
  value now takes a reference of its own to it when an argument hands one over; otherwise the
  closure could free what it borrowed mid-call.
- **Usage scaling compares two runs, not a fit.** Runs with different arguments run different code,
  so a fit over all of them would mislead; the smallest and the largest grown run show the kind.

## M77 (v0.78)

- **Tuple parts in `for` take no types.** A loop variable states none, so its parts state none
  either; the array's element type gives them, and a mismatch is reported once, at the names.
- **A second declaration's uses get the error type.** They may mean either declaration, and only
  renaming one fixes it, so a type for them could only add errors that the rename removes.
- **`sort_order` is std code, not a runtime sort.** An index order is a radix sort over bytes,
  linear and short in Anvil; it skips bytes every key shares, so small keys and the interpreter's
  tests pay for one or two passes, not eight.
- **Mutants run shuffled, not weighted.** Weighting the pace by the steps of each mutant's runs
  made round eighteen's early estimate worse (73 s left of 329): what a mutant costs depends on
  which run kills it. A fixed shuffle makes the pace so far a fair sample, and keeps runs repeatable.
- **Shared counts under `parallel_map` are documented, not changed yet.** Every worker writes a
  frozen value's count atomically when it passes the value to a call; not counting frozen values,
  or passing values a callee cannot keep without a count, changes both native backends, so it is
  next round's.

## M76 (v0.77)

- **Arrays order as text does.** Element by element, the first pair that differs deciding, and a
  prefix first: the order of `str` over bytes, so nothing new to learn. Natively each operator and
  array type gets a generated helper, as `==` does, rather than a runtime function that would need
  the element type described to it.
- **A step bound between goldens lives in the case's input, and counts steps.** The input is where
  a case says how it is run, so it is where it says what it may cost; steps are the same on every
  machine, which a time is not, so the check cannot flake.
- **Agreeing arguments come from a sample fn of their tuple, with no new syntax.** A function's
  arguments are a tuple of its parameters' types; a sample fn already makes every value of the type
  it returns, so one returning that tuple makes them together.
- **A long call of one argument stays on one line.** Splitting it would put every project that has
  one out of layout for a few columns, and the rule says what it does (lists of two or more split).
- **The scheduler's last design was not slower for want of anything in the compiler.** Its two
  forms of a tuple compare run within 2% of each other; on one quiet core its second design was
  1.06x as fast, not 1.3x, and the last bought a 3x win when every job ties. Steps do not count
  memory, so a design with fewer steps may still wait on it.

## M75 (v0.76)

- **Names under an unknown name are not called unused.** The code under a call that did not resolve
  is not fully checked, so what it reads and assigns is not known; the E0340 or E0341 comes once
  the import is there, and a fix built on half a check is never offered.
- **A golden's stderr is bytes, its lines text where they can be.** Lines that are UTF-8 are written
  as before, so no golden changes; only a line that is not becomes `stderr-bytes:` hex, compared
  byte for byte as stdout is.
- **An allow on a run of constants stays, and says what it covers.** Round sixteen needed it for
  tags; round seventeen's hid a real mutant behind it. Naming the covering allow beside each mutant
  it excuses makes a misplaced one visible without one allow per constant.
- **`mutate` estimates from its own pace, not from the unchanged runs.** A mutant is checked before
  it runs and one that loops runs to its step limit, so the unchanged runs say little; an estimate
  is only given once mutants have ended.

## M74 (v0.75)

- **Tuples are built-in structs, not a new kind of value.** `(i64, str)` is a struct whose fields
  are `0` and `1`, made on first use as `Option[T]` is an enum, so both backends pass and return it
  in registers and nothing in them is new but ordering. Destructuring is a hidden local and a take
  of each part, so moves see it as they see fields.
- **A tuple orders by the first pair of parts that differs.** That is the order one would sort by
  by hand, it makes `(distance, roads, place)` a heap key, and with `!=` deciding where they differ
  a NaN gives `false` as it does alone. Structs stay unordered: their fields' order is layout, not a
  claim about which matters first.
- **`verify --approve-usage` approves only what `usage approve` would.** A run it could not measure
  stays a finding; what it approved is listed first, so an approval is still something read.
- **An owner check moves before a loop only for a write the first round makes anyway**: sure to be
  reached, or under a test the loop never changes that can be worked out before it without a panic.
  A copy there is never one the loop would not have made.

## M73 (v0.74)

- **Layout stops `check`, `build` and `verify`, not `test` and `run`.** A program in any other
  layout still has one meaning, so running it says nothing false; the error comes after what they
  print. Everything that keeps or ships the file still refuses it, so no file stays out of layout.
- **A control character in a literal is an error, not a lint.** Nobody means a raw CR there that
  `\r` would not say better, and an editor or a shell can put one in unseen; `fix` writes it.
- **`result` is a keyword only where a value is read.** A field or a method is always read after a
  `.`, so it cannot be taken for the ensures' value; a local still cannot be named so.
- **One allow covers a run of constants, as one doc does.** Tags that only need to differ come in
  runs; a blank line ends the run, so the allow's reach is visible.

## M71 (v0.72)

- **A `match` of four or more variants is a jump table.** Cranelift's `br_table`, written as a C
  `switch` in release builds; each variant's own block binds its fields and goes to its arm. Fewer
  variants keep the compares, which are as fast for Option and Result.
- **A single `parallel_map` worker runs on the calling thread**, so `hot` (which samples the main
  thread on Windows, and runs one worker) sees the work, and nothing waits on a hand-over. Its
  panic is the program's at once, as a loop's would be.
- **E0303's fix fills in plain values** (`0`, `false`, `""`, `[]`, `None`) and changes meaning: it
  makes the call compile, and the value is the reader's to choose. A type with no plain value gets
  no fix.
- **`arg-quoted:` is a second key, not quotes in `arg:`**, so every `.in` file written before means
  what it meant.

## M70 (v0.71)

- **`hot` finds lines by a store, not by debug information.** Each statement of a program built
  for `hot` stores its line's index in a global the sampler reads beside the address. It works the
  same through Cranelift and through the C compiler (where the store is volatile, so it is neither
  dropped nor moved out of a loop), and inlined code keeps its own lines; reading MSVC's debug
  information would have served one backend. The store costs a little on every statement, and a
  sample taken just after a call returns counts for the callee's last line.
- **A golden's shown bytes are checked, not trusted.** They are derived from the file, so reading
  a golden rebuilds them and compares them with its length and hash: a hand edit fails loudly.
  Native runs list no bytes, and two written files are the same when path, length and hash are.
- **`truncate` panics past the end**, unlike Rust's, which does nothing there: keeping more
  elements than an array has is a mistake, said where it happens.
- **The compressor's 3x is its design.** `hot` puts 42% of its time on one write in `insert`, which
  enters every position in 16 hash chains, one per match length (1.5 MB of tables, written
  at random); the Rust reference keeps one chain. Nothing in the compiler to change.

## M69 (v0.70)

- **A field move counts only the uses after it.** The statement is in no loop, so what comes
  before it in the function cannot run after it; the uses come from the backward walk as it passes
  each statement, read before the statement is marked (marked, `g.group` read last is
  `Field(Move(g))`, which would look like a use of `g` whole). A branch beside the statement may
  still be counted, which only keeps more.
- **The test's call site goes beside the panic, not into it**, as the sides of a failed assert do:
  native runs compare panics with the interpreter's, and only the interpreter knows the site.

## M68 (v0.69)

- **`get_or_set` is `set` with a flag**, not an operation of its own: every analysis that knows
  what `set` does to a map (moves, uniqueness, borrowing) already knows it. Its value is
  evaluated either way, so when it runs never depends on what the map holds.
- **Survivors are grouped, not judged.** Telling a placeholder overwritten before any read from a
  missing test input needs dataflow through fields and array elements; the group "never differed"
  holds both, after the group most likely to be a real gap, which is what round thirteen asked
  for. Knowing placeholders exactly stays open.
- **`--stdin-text` takes the text as it is**: no escapes are read and nothing is added, so what
  the shell passes is what the program reads.

## M67 (v0.68)

- **A failed assert says where the two sides part**, through fields, elements, map keys and
  variants, showing text and bytes around that place; the sides above it stay as `show` writes
  them, which traces and tests also read.
- **`assert(a && b)` asserts each part in turn, as one statement.** The false part is named with
  its sides and short-circuiting is kept. Hoisting the parts into statements of their own was
  tried first: it added a step per part, which an upgrade must not do to approved usage (nine
  files here and four agent projects grew).
- **Bytes are ordered byte by byte, as str is**, and meet `ordered`; natively the same comparison
  as text runs, so no new runtime.
- **Arguments stay text.** Windows hands programs UTF-16, so bytes that are not UTF-8 cannot
  arrive as an argument there anyway; the spec says to pass such values in a file or on stdin.

## M66 (v0.67)

- **A parameter a function only reads is borrowed.** The caller keeps the value alive for the
  call, so neither side counts a reference; one handed on (an argument, a `let`, a return, a
  field of a new value) stays owned, so what takes it can still write it in place. A local is
  passed borrowed only when no argument of the call moves, takes or changes anything; a function
  value's thunk releases what it hands over borrowed. `byte_at(b, i)` lost its retain and release
  and was inlined; programs whose time is inside their loops gain little.
- **Tuples stay out.** A struct names what each value is, which is what an agent reading the code
  later needs; the calculator's two small structs cost ten lines. `x = e else { }` and a struct
  return cover the cases asked for.
- **An assignment's `else` is lowered as a `let`'s**, into a match whose value arm assigns the
  place, so both backends and every check see nothing new.

## M65 (v0.66)

- **A test edited since approval is not compared as the program.** Its counts measure another
  workload; the record keeps a hash of each test's text beside where its counts went, and more
  in an edited test is listed and passes. Excusing growth only in the test's own body was too
  loose (a loop bounded by a program's result grows there) and too strict (an added assert calls
  the program). main's runs and the unedited tests still catch a costlier program.
- **`while true` with no `break` of its own ends every path.** The checker already took `panic`
  and `exit`; a loop that can only be left by `return` is the same. A body end the checker
  proved unreachable now panics alike in both backends (only a mutant reaches it).
- **Profile and trace run a property test on its cases**, as `test` and `usage` do, rather than
  one run with no inputs, which had nothing to bind them to.
- **An append copies a slice straight from its source**, checked as a slice is. Safe because the
  append only grows text that is handed over, so a source sharing it holds a reference too.

## M64 (v0.65)

- **The later read no longer stops the move, rather than a check that says it does.** The life
  maintainer wanted a warning when `w.cols` read late kept `w.cur` from moving; making the move
  happen fixes the program instead of asking for a rewrite. The rule is conservative: no loop,
  and nothing else in the whole function names the variable whole or a place that may hold the
  one taken, so it needs no liveness by place.
- **A reversed range is lowered to a `while`.** `(start..end).reversed()` steps a hidden counter
  down before each round, so `continue` steps too and neither backend changes; it gives up the
  bounds-check clearing of a loop counting up, which a loop counting down has not needed yet.
- **Bytes literals keep no interpolation.** A brace is a byte in `b"..."` today; making `{x}` a hole
  would change existing literals without a word, and `"...{x}".to_bytes()` already does it.
- **Bytes keys are kept as text keys.** Natively bytes are the same object as text, ordered and
  hashed byte by byte, so a map keyed by bytes is a map keyed by text with no checks on the bytes.

## M63 (v0.64)

- **Places are part of a value, and parted paths are looked at again where they join.** A mutant
  that skips a call shifts every later value of its run; comparing by position then paired a
  bool with an integer. Two values agree only at the same place, and after a parting the nearest
  positions where two values in a row agree again are where the comparison goes on. Two is enough
  at the same places, and more never joined runs that part in every case of a property test.
- **A test stops at 100,000,000 steps unless told otherwise.** The same limit MCP has always had:
  a second or two of a release build, past any test the agents wrote but one oracle, and it says
  how to raise it. A hang that says nothing cost more than any limit.
- **`+` or `-` beside a shift is an error, not a warning.** As with `-1.m()`, both readings are
  plausible and differ in value; the parentheses cost two characters. `*` beside a shift is left
  alone: `1 << 8 * k` reads one way only.
- **A long list breaks where it ends the value, not inside a call.** Breaking a list that ends a
  sum or a condition changes only lines the agents asked about; looking inside a call's argument
  as well would have re-laid lines in every project.

## M62 (v0.63)

- **A survivor is compared by its values, not by a second judge.** Running the original and the
  mutant side by side and keeping every value each statement computes answers both questions the
  agents asked: whether the two ever differ on the inputs the tests give, and if so where, with
  the input. Values are kept as hashes, so keeping them does not share them and change how a run
  copies; the two values shown are taken by running both again.
- **A difference is "lost" when nothing computed off its line differs.** Comparing by position
  breaks once the paths part; leaving out the mutant's own line and comparing what remains says
  whether anything downstream saw it, which is what an equivalent-in-effect mutant looks like.
- **`allow mutants at` names a column, not a line.** Lines move with every edit above; a column
  moves only when its own line is edited, and a column no mutant starts at is reported, so a moved
  one is found.
- **Workers are kept, not pooled per call.** A nested `parallel_map` starts threads of its own,
  since the kept workers may all be busy with the call it is part of; only calls from outside the
  workers use them, which is every call a program makes in a loop.

## M61 (v0.62)

- **Workers signal; the panic path still polls.** Until an element panics only a worker
  finishing changes anything, which it can signal; after one, a worker moving past the panicked
  element counts too, and signalling every element would cost every map that never panics.
- **A range is part of the input, not a requires.** `for all y: i64 in 1..10000` says where the
  values come from, so the generator draws from all of it; a requires would only throw away the
  small numbers the generator makes.
- **The record keeps 20 verified versions of a file.** Enough to reach back past a change and its
  fixes, few enough that a record of a long project stays small.
- **`-1.m()` is an error, not a warning.** Both readings are plausible and they differ in value;
  the parentheses say which, and either fix is one keystroke.

## M60 (v0.61)

- **The verified version of a file lives in the record, not in git.** Not every project is a
  repository, and "what verify last found clean" is the version worth timing against, whatever was
  committed; the files it imports are read as they are now, which the specification says.
- **`b"..."` has no interpolation.** Its braces are bytes, as a binary format needs; text is built
  in a str and converted, which keeps one way to write each thing.
- **A str's `\x` stops at `\x7f`.** A str is UTF-8 by type; any other byte is bytes, and the error
  says how to write it.
- **No hoisting of uniqueness checks out of nested loops yet.** Proving that nothing between the
  loops takes a reference needs the analysis a cleared loop has, applied across loops; `--asm`
  now shows which loops kept their checks, so the cost can be seen and worked around meanwhile.

## M59 (v0.60)

- **A literal alone in braces is an error, not a lint.** It cannot mean anything but text, so a
  warning would only delay the fix; the mechanical fix doubles the braces.
- **`golden check` runs every case even after one differs.** A case is a run of the interpreter,
  cheap next to building and reading; seeing every changed case at once is what approving needs.
- **No `assume` in property tests.** Discarding cases checks less while still passing; a sample fn
  makes the inputs valid instead, and the specification now says how large inputs get.
- **Findings a run cannot judge are kept, not resolved.** A record that shows a regression nobody
  had is worse than one that shows a finding a little longer than it lasted.

## M58 (v0.59)

- **Workers share frozen values rather than atomic counts everywhere.** Counting atomically always
  would slow every program for the few that use `parallel_map`; freezing marks only what workers
  can reach, for as long as they run, and the generated code already hands every count of one or
  less to the runtime, so it needed no change.
- **`mul_hi` is signed**, like every `i64`: the high word of the signed product. Limbs below 2^63
  never see the sign, and the low word is `wrapping_mul`'s.
- **The contract check still stops at 1,000,000 steps.** An endless loop and a slow input look the
  same from outside; the finding names three ways out, and one agent in eight rounds met it.
- **The inputs stamp is a version, not a hash of the generator.** It changes when what property
  tests are given changes, by hand, as `EDGE_INTS` did; a hash would change with every refactor.

## M57 (v0.58)

- **Charged time for long runs, cycles only for short ones.** The cycle rate cannot be measured
  reliably while the machine is busy, which is when `compare` is needed; half a second of charged
  time is accurate to a few per cent, and each such run gives the true rate for the short ones.
- **`mutate` leaves out only values the compiler sees are dead.** A starting value that every input
  overwrites, but only because of what inputs look like, is beyond the compiler; the survivor says
  what it is instead, and an allow with the reason stays the answer.
- **No `x = e else { ... }`.** A new name is one line and the error says so; a second way to unwrap
  would be one more form to read.
- **Literals are named by order in their function**, like examples: an edit elsewhere keeps the
  name, and a literal added before another renames it, which is a change to that function.

## M56 (v0.57)

- **Each variant of an arm lists its own fields.** The rule that a pattern lists every field stays, so
  `Key(name: _, end) | Index(n: _, end)` reads like two arms that share a body; a name each binds may
  come from different fields, but has one type. A shorthand for "the shared field" would be a second
  way to write a pattern.
- **`+` on arrays is an operator, not `concat`.** Text and bytes already join with `+`; arrays joining
  the same way is what agents tried first. It appends in place under the same rule as text: the left
  side handed over and held by nothing else.
- **A golden's output is bytes; its header stays text.** The `---` line still splits them, and a diff
  is still drawn by line; only the comparison and the message move to bytes when the output is not UTF-8.
- **`mutate` skips `panic` rather than adding an `unreachable` form.** A branch ending in `panic`
  already needs no test; a mutant that removes it can only survive, so it is not made.

## M55 (v0.56)

- **`print_raw` takes bytes rather than a new function.** It already writes without a newline and
  bytes and text share one layout in the runtime, so the one builtin covers both. Goldens still hold
  output as text: bytes that are not UTF-8 compare as U+FFFD on both sides, which is noted, not fixed.
- **Checked arithmetic returns `Option`.** It is the value the operators would panic on, as a value;
  saturating results compared with wrapping ones look like it and are wrong for `*`.
- **`fmt` checks its own output's tokens.** A layout that loses a token is a bug in the formatter, and
  writing the file anyway loses what someone wrote. It now refuses with E0111 and the place.
- **Edge pairs only for one or two integers.** Every pair is 36 cases of the 100; three integers
  would be 216, more than a run, and other types already mix edges in at random.
- **`filled` is a library function, not a builtin.** It gives the one call agents wrote by hand;
  reserving capacity for any element type would need a runtime allocator per layout.

## M54 (v0.55)

- **A golden shows a hash of what a run wrote, not the bytes.** Programs write binary files and files
  of megabytes; a line per file with its length and FNV-1a hash is enough to fail on any change and
  stays readable. The executable lists its files at exit, into a file `ANVIL_FS_LIST` names, so its
  stderr stays the program's.
- **Where usage went lives in the record, not in the golden.** The `.usage` golden stays one line per
  run, checked in and read by people. Each function's share is kept beside it in the record whenever
  the counts are approved or found as approved, so a project gains it on its next `verify`; a fresh
  clone has none until then, and a change is reported without it.
- **A record's schema moves forward when it only grows.** Version 2 adds a table; a version 1 record
  gets it in place. A change that drops or reshapes data still asks for an export.
- **`d - 1` names one element in a statement.** Nothing changes a local while one statement is
  evaluated, so a local plus or minus a literal is as fixed as the local itself. Other expressions
  (`d * 2`, a call) stay unknown.

## M53 (v0.54)

- **Text values are growable strings.** The interpreter held text as `Rc<str>`, which cannot grow, so
  every append copied while the recorder counted the runtime's in-place append. They are `Rc<String>`
  and `Rc<Vec<u8>>` now, and an append takes the text's buffer when nothing else holds it; the counts
  did not change, and every approved usage holds.
- **`word_bytes`, not a bytes builder.** Bytes stay immutable. Building output in an `[i64]` already
  works with in-place writes and one owner; what cost was eight bytes stored per output byte and the
  per-element check in `bytes_of`. Words packed by the program and copied out in one call fix both,
  and mirror `word_at`. It helped the decoder (1.2x to 1.4x) and not the encoder, whose output was
  already a small share of its time.
- **One finding per file and check keeps its row.** Usage and api findings are one per file and say
  numbers that move with every edit; matching them by message made a run that changed nothing look
  like one problem fixed and another found. When a file has one finding of a check before and after,
  it is the same finding. Checks that report several per file still match by message.
- **Brace errors are collected by blanking.** The lexer stops at its first error; for a brace in a
  string, the error's span is replaced by spaces and lexing starts again, so spans stay right and every
  such error is reported. Any other lexical error still stops it.

## M52 (v0.53)

- **Usage kills only when every run passes, and only more than both.** A mutant counts as killed by
  usage when a run takes more than its approved usage and more than it took unchanged: growth that
  was already there is not the mutant's doing. Counting needs the recorder, so runs are counted again
  only for a mutant nothing else noticed, which keeps a mutation run about as long as it was.
- **A test helper is found by the words of the file, not by its calls.** A function is test code when
  nothing the program runs names it and a test or sample fn does. Reading names from text over-counts
  (a local of the same name, a comment), which can only keep a function mutated, never hide one.
  Only a file with a `main` or `pub` items has helpers: in one without, every function is called only
  by tests, and is the code under test.
- **Promises are not breaking changes.** `ensures`, `steps`, `allocs` and `noalloc` are checked by
  verify and written by no caller, so a change only to them is reported as such. A changed `requires`
  still breaks: a stronger one rejects calls that worked, and a weaker one cannot be told from it by
  reading.
- **`cost` keeps its fit and adds how much it explains.** The fit is chosen at the most of each size,
  where a size with few values, like the bits of a small field, always looks tight; changing the choice
  would move every suggestion and the growth check. Scoring the chosen fit over every call shows when
  it explains little, which is what the chess agent needed.
