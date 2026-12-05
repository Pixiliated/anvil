//! Anvil's MCP server: every `anvil` command as a tool an agent calls directly.
//!
//! Each tool calls the same `anvil_ops` function as the CLI and returns its JSON, so the two
//! faces cannot disagree. Files are read fresh on every call, so edits apply at once. A
//! failing check (compile errors, a failing test, a panic, mechanical fixes that leave errors)
//! is a tool error, as it is a non-zero exit in the CLI: failures are loud here too.

use anvil_ops::Report;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolResult, ContentBlock, Implementation, ServerCapabilities, ServerConfig};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};
use schemars::JsonSchema;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Statements and loop iterations a `run` or `test` call may take before it is stopped, so a
/// program that loops forever cannot hang the session. Pass `max_steps` to change it.
pub const DEFAULT_MAX_STEPS: u64 = 100_000_000;

const INSTRUCTIONS: &str = "Anvil: a compiled language designed for agents. `spec` returns the whole \
language; read it once before writing Anvil. Write a .anv file, then `check` it: every error has a \
stable code, an exact range and fixes marked mechanical (safe) or changes_meaning (decide first). \
`fix` applies every mechanical fix and rechecks until none is left. A program may span files: \
`import lib.shapes.{area, Shape};` reads lib/shapes.anv next to the importing file, and only pub \
items can be imported; errors in a module carry that module's file. Generics: \
`fn max[T: ordered](a: T, b: T) -> T`; type arguments are inferred, never written at calls. A file must be in canonical \
layout (E0110 otherwise; its fix is the formatted file); `fmt` formats a file or the whole project, \
and keeps comments. `outline` lists a file's items \
and signatures without reading it all; `type_at` gives the type and declaration at a line and \
column; `refs` finds where a function, type, Type.field, Enum.Variant or unit (or, given LINE:COL, \
whatever is there) is declared and used; `complete` lists what can be written at a position. \
`run` interprets main and returns its stdout; `test` runs the test blocks; `build` makes a native \
executable. `trace` shows a run as a timeline of calls with their arguments, returns and prints \
(narrow it with `only`); `profile` counts calls and steps per function (steps, not time, so the \
numbers are the same everywhere). `explain` describes an error code or a lint. Projects (a directory with anvil.toml) add `list`, \
`verify` (check, test and golden-check every file; findings go into the project record), \
`golden_check` and `golden_approve` (approved output per program; approve only after reading the \
output), `review` (writes out/review.md for a person to sign off) and the record: `record_query` \
(start here in a project: milestones, decisions, findings with history, runs), `record_decide`, \
`record_status`, `record_import_roadmap`, `record_export`. `verify` also reports functions that no \
test and no golden-checked main runs (the `untested` lint; `allow untested \"why\"` before a fn \
switches it off). Every CLI command except `watch` and `lsp` is a tool with the same arguments (the CLI's \
`type-at` is `type_at`, `golden check` is `golden_check`). Failing checks come back as tool errors.";

/// Tool argument structs reject unknown fields, so a misspelt argument is an error, not ignored.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StdArgs {
    /// One module (`list` or `std.list`); leave it out for all of them.
    pub module: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DocsArgs {
    /// Directory for the pages, relative to the server's root (default out/docs).
    pub out: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Also report what a freestanding build does not have (E0807).
    pub freestanding: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RunArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Stop after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// A file whose bytes are the program's stdin (default: empty).
    pub input: Option<String>,
    /// The program's command-line arguments, what args() returns.
    pub args: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Executable to write (default: the file with .exe).
    pub out: Option<String>,
    /// Include each function's machine code in the result (with release, the C).
    pub asm: Option<bool>,
    /// Build through C and the platform's optimizing C compiler: slower to build, faster to run.
    pub release: Option<bool>,
    /// With release, build for no C library and no operating system: out names a directory for
    /// the program's C, the runtime and build.json (see anvil_embed.h there).
    pub freestanding: Option<bool>,
    /// With freestanding, also compile the build for this target (x86_64-unknown-none-elf) with
    /// clang (or CC) and link it with ld.lld or ld (or LD): program.o in the directory.
    pub target: Option<String>,
    /// With target, link a final ELF, program.elf, with this linker script.
    pub link: Option<String>,
    /// With target, more flags for every file, space-separated: "-mcmodel=kernel -mno-red-zone".
    pub cflags: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TypeAtArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// 1-based line.
    pub line: usize,
    /// 1-based column, counted in characters.
    pub col: usize,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RefsArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// A function, type, unit, `Type.field`, `Enum.Variant` or `Enum.Variant.field`; or
    /// `LINE:COL` for whatever is declared or used there, parameters and locals included.
    pub name: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SpecArgs {
    /// A section's name or part of it (any case), or a word to find; leave it out for the whole spec.
    pub topic: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExplainArgs {
    /// An error code such as E0301, or a lint such as untested; leave it out to list them all.
    pub code: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NoArgs {}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyArgs {
    /// Stop each run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// Also build and run each program natively (slower; checks the native backend and leaks).
    pub native: Option<bool>,
    /// Approve the usage changes this run measures, as `usage_approve` would, listing each (only
    /// when they are meant: look at what it lists).
    pub approve_usage: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ReviewArgs {
    /// Stop each run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// Also build and run each program natively (slower; checks the native backend and leaks).
    pub native: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CostArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Measure these functions only, comma-separated.
    pub only: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ApiArgs {
    /// A project file, relative to the server's root; without it, every project file with a
    /// public API.
    pub file: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MutateArgs {
    /// Path of the .anv file, relative to the server's root.
    pub file: String,
    /// Mutate these functions only, comma-separated.
    pub only: Option<String>,
    /// Stop each run of a mutant after this many statements and loop iterations (default: ten
    /// times what the unchanged tests and golden take, so a mutant that loops is caught quickly).
    pub max_steps: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FuzzArgs {
    /// Seed of the first program (default 1); a seed always makes the same program.
    pub seed: Option<u64>,
    /// Programs to try (default 10); each is built natively, so each takes a second or two.
    pub count: Option<u64>,
    /// Also build each with the release backend (through C), which takes about a second more.
    pub release: Option<bool>,
    /// Also build each freestanding and run it through the host embedding; a program a
    /// freestanding build cannot hold is skipped and counted.
    pub freestanding: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TestArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Stop each test (or property case) after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// Also run the plain tests as a native executable; its results must equal the interpreter's.
    pub native: Option<bool>,
    /// Cases per property test (`for all`); default 100.
    pub cases: Option<u64>,
    /// Seed for the property tests' generated inputs; default 0, so runs repeat.
    pub seed: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FmtArgs {
    /// Path of the .anv file, relative to the server's root or absolute; leave it out to format
    /// every project file.
    pub file: Option<String>,
    /// Change nothing; report the files that are not in canonical layout as a tool error.
    pub check: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TraceArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Trace this test (by name) instead of main.
    pub test: Option<String>,
    /// Keep the calls and returns of these functions only, comma-separated; prints are always kept.
    pub only: Option<String>,
    /// Keep at most this many events (default 1000); the rest are counted as dropped.
    pub limit: Option<u64>,
    /// Stop the run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// A file whose bytes are main's stdin (default: empty).
    pub input: Option<String>,
    /// main's command-line arguments, what args() returns.
    pub args: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct HotArgs {
    /// Sample a release build (through C), as a program ships.
    pub release: Option<bool>,
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// A file whose bytes are main's stdin (default: what the golden's input says).
    pub input: Option<String>,
    /// main's command-line arguments (default: what the golden's input says).
    pub args: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MeasureArgs {
    /// One project file (default: every file with a main).
    pub file: Option<String>,
    /// Stop the interpreter's run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// A file whose bytes are main's stdin (default: what the golden's input says).
    pub input: Option<String>,
    /// main's command-line arguments (default: what the golden's input says).
    pub args: Option<Vec<String>>,
    /// Do not run the interpreter too: no steps, nothing compared.
    pub native_only: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompareArgs {
    /// One program, relative to the server's root or absolute.
    pub a: String,
    /// The program to compare it with.
    pub b: String,
    /// How many times to time each, at least 3 (default 7).
    pub rounds: Option<u64>,
    /// Stop a run that takes longer than this many seconds, as an error (default 600).
    pub limit: Option<u64>,
    /// Compare release builds (through C), as a program ships.
    pub release: Option<bool>,
    /// A file whose bytes are main's stdin (default: what a's golden input says).
    pub input: Option<String>,
    /// main's command-line arguments (default: what a's golden input says).
    pub args: Option<Vec<String>>,
    /// The second program's own arguments, when it runs in another mode: its output is then not
    /// compared with the first's.
    pub args_b: Option<Vec<String>>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BenchArgs {
    /// One [[bench]] file, relative to the server's root or absolute (default: every one).
    pub file: Option<String>,
    /// Run each under its golden input instead of its [[bench]] arguments: only checks that every
    /// version prints the same.
    pub quick: Option<bool>,
    /// How many times to time each version, at least 3 (default 3); a run of 10 s or more is timed once.
    pub rounds: Option<u64>,
    /// The languages to time against, comma-separated: rust, c++, python, java (default all; one
    /// named here whose tool is not found fails).
    pub langs: Option<String>,
    /// Stop a run that takes longer than this many seconds, as an error (default 600).
    pub limit: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BenchApproveArgs {
    /// One [[bench]] file, relative to the server's root or absolute (default: every one).
    pub file: Option<String>,
    /// How many times to time each version, at least 3 (default 3).
    pub rounds: Option<u64>,
    /// Stop a run that takes longer than this many seconds, as an error (default 600).
    pub limit: Option<u64>,
    /// Approve even when other programs keep more than a fifth of the machine working.
    #[serde(default)]
    pub busy: bool,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct ProfileArgs {
    /// Path of the .anv file, relative to the server's root or absolute.
    pub file: String,
    /// Profile this test (by name) instead of main.
    pub test: Option<String>,
    /// Stop the run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// A file whose bytes are main's stdin (default: empty).
    pub input: Option<String>,
    /// main's command-line arguments, what args() returns.
    pub args: Option<Vec<String>>,
    /// Run main as this golden case runs it (its arguments, stdin and environment); `main` is the
    /// file's own golden run.
    pub golden: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UsageArgs {
    /// A project file, relative to the server's root; without it, every project file.
    pub file: Option<String>,
    /// Stop each run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GoldenCheckArgs {
    /// One project file to check; leave it out to check them all.
    pub file: Option<String>,
    /// Stop each run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
    /// Also build and run each program natively.
    pub native: Option<bool>,
    /// Also build and run each program with the release backend (through C), as well as natively.
    pub release: Option<bool>,
    /// Also build each program freestanding and run it through the host embedding; programs that
    /// need what a freestanding build lacks are listed as skipped.
    pub freestanding: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GoldenAddArgs {
    /// The project file the case runs.
    pub file: String,
    /// The case's name: letters, digits, `-` and `_`; leave it out for the file's own golden run.
    pub case: Option<String>,
    /// main's command-line arguments in this case.
    pub args: Option<Vec<String>>,
    /// A file whose bytes are main's stdin in this case.
    pub stdin: Option<String>,
    /// main's stdin in this case, this text as it is (instead of `stdin`).
    pub stdin_text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GoldenApproveArgs {
    /// The project file whose current output becomes its golden.
    pub file: String,
    /// Stop the run after this many statements and loop iterations (default 100000000).
    pub max_steps: Option<u64>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordQueryArgs {
    /// milestones, decisions, findings or runs; leave it out for a summary.
    pub kind: Option<String>,
    /// Only open findings.
    pub open: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DecideArgs {
    /// One line naming the decision.
    pub title: String,
    /// Why, and what it rules out.
    pub body: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StatusArgs {
    /// Milestone id, such as M3 or M3.2.
    pub milestone: String,
    /// open, active, done or dropped.
    pub status: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ImportArgs {
    /// The roadmap file; leave it out for docs/ROADMAP.md in the project.
    pub file: Option<String>,
}

#[derive(Clone)]
pub struct AnvilServer {
    root: Arc<PathBuf>,
}

impl AnvilServer {
    /// Serves files under `root` (relative paths in tool arguments are resolved against it).
    pub fn new(root: &Path) -> std::io::Result<Self> {
        let root = root.canonicalize()?;
        Ok(AnvilServer { root: Arc::new(root) })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Runs an operation off the async thread and turns its report into a tool result.
    async fn op<F>(&self, op: F) -> Result<CallToolResult, ErrorData>
    where
        F: FnOnce(&Path) -> Report + Send + 'static,
    {
        let root = self.root.clone();
        let joined = tokio::task::spawn_blocking(move || op(&root)).await;
        Ok(match joined {
            Ok(report) => {
                let text = serde_json::to_string_pretty(&report.json)
                    .unwrap_or_else(|e| format!("{{\"error\": \"cannot encode the result: {e}\"}}"));
                let content = vec![ContentBlock::text(text)];
                if report.failed {
                    CallToolResult::error(content)
                } else {
                    CallToolResult::success(content)
                }
            }
            Err(e) => CallToolResult::error(vec![ContentBlock::text(format!("error: the tool panicked: {e}"))]),
        })
    }
}

#[tool_router]
impl AnvilServer {
    #[tool(description = "Type-check a file. Errors come back with codes, ranges and typed fixes.")]
    async fn check(&self, Parameters(a): Parameters<CheckArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::check(root, &a.file, a.freestanding.unwrap_or(false))).await
    }

    #[tool(description = "Interpret main (the reference semantics) and return its stdout and exit code. \
        A panic, or running out of steps, is a tool error.")]
    async fn run(&self, Parameters(a): Parameters<RunArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let input = program_input(a.args, a.input);
            let mut report = anvil_ops::run(root, &a.file, Some(steps(a.max_steps)), &input, (&mut out, &mut err));
            report.json["stdout"] = serde_json::json!(String::from_utf8_lossy(&out));
            report.json["stderr"] = serde_json::json!(String::from_utf8_lossy(&err));
            report
        })
        .await
    }

    #[tool(description = "Compile main to a native executable (Windows x64) and return its path, \
        and with asm the machine code of every function.")]
    async fn build(&self, Parameters(a): Parameters<BuildArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let flag = |f: Option<bool>| f.unwrap_or(false);
            let options = anvil_ops::BuildOptions {
                out: a.out.as_deref(),
                asm: flag(a.asm),
                release: flag(a.release),
                freestanding: flag(a.freestanding),
                target: a.target.as_deref(),
                link: a.link.as_deref(),
                cflags: a.cflags.as_deref(),
            };
            anvil_ops::build(root, &a.file, &options)
        })
        .await
    }

    #[tool(description = "Run every test block. Any failing test is a tool error; each result has \
        the panic message and the test's output.")]
    async fn test(&self, Parameters(a): Parameters<TestArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            anvil_ops::test(root, &a.file, Some(steps(a.max_steps)), a.native.unwrap_or(false), a.cases, a.seed)
        })
        .await
    }

    #[tool(description = "Generate random well-typed programs (from a seed, so each is reproducible) and \
        run each in the interpreter and natively with the leak check. Any difference in output, panic \
        or exit code is a backend bug; failing programs are saved in out/fuzz/<seed>.anv.")]
    async fn fuzz(&self, Parameters(a): Parameters<FuzzArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            anvil_ops::fuzz(root, a.seed, a.count, a.release.unwrap_or(false), a.freestanding.unwrap_or(false))
        })
        .await
    }

    #[tool(description = "Put a file (or, without file, every project file) in canonical layout, \
        keeping its comments. With check, change nothing and make any unformatted file a tool error.")]
    async fn fmt(&self, Parameters(a): Parameters<FmtArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::fmt(root, a.file.as_deref(), a.check.unwrap_or(false))).await
    }

    #[tool(description = "Apply every mechanical fix to the file in place, recheck, and repeat until \
        none is left. Returns the fixes applied; errors that remain (they need a decision) make it a \
        tool error.")]
    async fn fix(&self, Parameters(a): Parameters<FileArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::fix(root, &a.file)).await
    }

    #[tool(description = "List the file's functions (with signatures, effects and contracts), structs, \
        enums, units and tests, with line numbers. Needs only a file that parses.")]
    async fn outline(&self, Parameters(a): Parameters<FileArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::outline(root, &a.file)).await
    }

    #[tool(description = "The type of the innermost expression at a line and column, and the \
        declaration of the name there (kind, signature or type, location). Works on files with \
        type errors.")]
    async fn type_at(&self, Parameters(a): Parameters<TypeAtArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::type_at(root, &a.file, a.line, a.col)).await
    }

    #[tool(description = "Where a function, type, unit, Type.field, Enum.Variant or Enum.Variant.field \
        is declared and every place it is used, with the source line of each.")]
    async fn refs(&self, Parameters(a): Parameters<RefsArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::refs(root, &a.file, &a.name)).await
    }

    #[tool(description = "What can be written at a line and column (the column the next \
        character would take): after `.`, the fields and methods of the receiver's type or the \
        variants of the enum named; elsewhere every local, parameter and item in scope there, \
        the built-ins, the types and the keywords. Only candidates starting with the name \
        already typed before the column.")]
    async fn complete(&self, Parameters(a): Parameters<TypeAtArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::complete(root, &a.file, a.line, a.col)).await
    }

    #[tool(description = "Run main (or one test) in the interpreter and return a timeline: each call with \
        its arguments written as Anvil values, each return value and each printed line, with the step \
        and call depth. A panic or the step limit ends the timeline; it is reported, not a tool error.")]
    async fn trace(&self, Parameters(a): Parameters<TraceArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let (test, only) = (a.test.as_deref(), a.only.as_deref());
            let input = program_input(a.args, a.input);
            anvil_ops::trace(root, &a.file, test, only, a.limit, Some(steps(a.max_steps)), &input)
        })
        .await
    }

    #[tool(description = "Run main (or one test) in the interpreter and count, per function, its calls, \
        its steps and the bytes it allocated, with callees and its own; also the functions that \
        never ran. Steps are statements and loop iterations and bytes follow a fixed model (see the \
        spec), so the numbers are deterministic.")]
    async fn profile(&self, Parameters(a): Parameters<ProfileArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let input = program_input(a.args, a.input);
            anvil_ops::profile(root, &a.file, a.test.as_deref(), a.golden.as_deref(), Some(steps(a.max_steps)), &input)
        })
        .await
    }

    #[tool(description = "How each pure function's work and memory grow: it is called on 200 generated \
        argument lists of growing size (arrays and text up to 40 long), its steps and the bytes it \
        allocates counted exactly, and each is fitted as constant, linear or quadratic in one \
        parameter's size. Returns, under `steps` and `bytes`, the growth, the most at each size, and \
        the tightest `steps` and `allocs` clauses that hold for every call; for a function with a \
        bound, whether it holds and how much of it the costliest call used.")]
    async fn cost(&self, Parameters(a): Parameters<CostArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::cost(root, &a.file, a.only.as_deref())).await
    }

    #[tool(description = "Explain an error code or a lint, or list every code and lint with its explanation.")]
    async fn explain(&self, Parameters(a): Parameters<ExplainArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |_| anvil_ops::explain(a.code.as_deref())).await
    }

    #[tool(description = "The Anvil language specification (Markdown): all of it, or with `topic` the \
        sections whose heading holds it (Tests, Moves, Projects), or else the lines that mention it.")]
    async fn spec(&self, Parameters(a): Parameters<SpecArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |_| anvil_ops::spec(a.topic.as_deref())).await
    }

    #[tool(description = "The standard library (modules written in Anvil, imported as `import \
        std.list.{map};`): every module with its pub items' signatures, or with `module` one module's \
        items and its source.")]
    async fn std(&self, Parameters(a): Parameters<StdArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |_| anvil_ops::std_modules(a.module.as_deref())).await
    }

    #[tool(description = "Write a static site under the server's root: the specification, every error \
        code and lint with its explanation, and the built-in functions and methods. Returns the files.")]
    async fn docs(&self, Parameters(a): Parameters<DocsArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::docs(root, a.out.as_deref())).await
    }

    #[tool(description = "The project's files (from anvil.toml): functions, tests, whether each has a main \
        and an approved golden.")]
    async fn list(&self, Parameters(_): Parameters<NoArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(anvil_ops::list).await
    }

    #[tool(description = "Check, test and golden-check every project file, store what fails as findings in \
        the project record (new ones open, fixed ones resolve) and return the open ones. Any open finding \
        makes it a tool error.")]
    async fn verify(&self, Parameters(a): Parameters<VerifyArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            anvil_ops::verify(
                root,
                a.native.unwrap_or(false),
                Some(steps(a.max_steps)),
                a.approve_usage.unwrap_or(false),
            )
        })
        .await
    }

    #[tool(description = "Run verify, then write out/review.md: summary, open findings, every file's \
        signatures and test and golden status, recent decisions, and boxes for a person to sign off. \
        Returns the Markdown.")]
    async fn review(&self, Parameters(a): Parameters<ReviewArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::review(root, a.native.unwrap_or(false), Some(steps(a.max_steps)))).await
    }

    #[tool(description = "A file's public API (or every project file's): one line per pub item with its \
        signature, fields, variants or methods, compared with the approved one (golden/FILE.api). \
        Each difference is listed as added, removed or changed; removed and changed ones break the \
        files that use the item. Any difference, or a public API never approved, is a tool error.")]
    async fn api(&self, Parameters(a): Parameters<ApiArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::api(root, a.file.as_deref())).await
    }

    #[tool(description = "Store a file's current public API as approved (golden/FILE.api), returning \
        the differences from the one approved before. Look at them first: removed and changed items \
        break the files that use them.")]
    async fn api_approve(&self, Parameters(a): Parameters<FileArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::api_approve(root, &a.file)).await
    }

    #[tool(description = "Build programs and run them natively under their goldens' input, one worker at a \
        time: the heap bytes their objects asked for, the most held at once and the objects made \
        (the same on every run), and the time taken (which is not), beside the interpreter's steps, \
        bytes and copied bytes. The file's own program, or every project file with a main. A native \
        run that differs from the interpreter is a tool error.")]
    async fn measure(&self, Parameters(a): Parameters<MeasureArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let input = program_input(a.args, a.input);
            anvil_ops::measure(
                root,
                a.file.as_deref(),
                Some(steps(a.max_steps)),
                &input,
                a.native_only.unwrap_or(false),
            )
        })
        .await
    }

    #[tool(description = "Where a compiled program's time goes: it is built and run natively, sampled about \
        every millisecond. Returns the share of each of its functions (small ones are compiled into their \
        callers) and of the runtime's work, largest first, and which arrays a loop checks for a second \
        owner on every round. Numbers differ from run to run; `profile` counts exactly, in the interpreter.")]
    async fn hot(&self, Parameters(a): Parameters<HotArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let input = program_input(a.args, a.input);
            anvil_ops::hot(root, &a.file, &input, a.release.unwrap_or(false))
        })
        .await
    }

    #[tool(description = "Which of two programs runs faster, measured so it can be trusted: each is built and \
        run in turn on one fast core, and the time charged to it compared. `faster` is `a`, `b`, or null when \
        the difference is no more than `noise`, what these runs move by on their own. Output or exit codes \
        that differ between the two are a tool error, as they are then not doing the same work.")]
    async fn compare(&self, Parameters(a): Parameters<CompareArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let input = program_input(a.args, a.input);
            anvil_ops::compare(
                root,
                &a.a,
                &a.b,
                a.rounds,
                a.limit,
                a.release.unwrap_or(false),
                &input,
                a.args_b.as_deref(),
            )
        })
        .await
    }

    #[tool(description = "Time each [[bench]] program's release build against its versions in Rust, C++, \
        Python and Java beside it (same stem: .rs, .cpp, .py, .java with class Main), built as each ships \
        and run in turn on one fast core. Every version must print what the Anvil one prints. `ratio` is \
        Anvil's time over the language's; losing more ground than approved (golden/FILE.bench) is a tool \
        error, as are a build or run that fails and output that differs.")]
    async fn bench(&self, Parameters(a): Parameters<BenchArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            anvil_ops::bench(root, a.file.as_deref(), a.quick.unwrap_or(false), a.rounds, a.langs.as_deref(), a.limit)
        })
        .await
    }

    #[tool(description = "Time as `bench` does, then store Anvil's time over each language's as approved \
        (golden/FILE.bench), so a later `bench` fails when Anvil loses ground. Refused unless every \
        version builds, runs and prints the same.")]
    async fn bench_approve(&self, Parameters(a): Parameters<BenchApproveArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::bench_approve(root, a.file.as_deref(), a.rounds, a.limit, a.busy)).await
    }

    #[tool(description = "What each run of a file takes (main under its golden's input, and each test): \
        steps, bytes allocated and bytes copied, by the interpreter's deterministic count, compared \
        with the approved numbers (golden/FILE.usage). More than approved, a run not approved yet or \
        one that no longer runs is a tool error; less is listed, to approve so the gain is kept.")]
    async fn usage(&self, Parameters(a): Parameters<UsageArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::usage(root, a.file.as_deref(), Some(steps(a.max_steps)))).await
    }

    #[tool(description = "Store a file's current usage as approved (golden/FILE.usage); without a file, \
        every project file whose usage changed. Returns the differences from what was approved \
        before: look at them first. Refused while a test fails or main's golden does not match.")]
    async fn usage_approve(&self, Parameters(a): Parameters<UsageArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::usage_approve(root, a.file.as_deref(), Some(steps(a.max_steps)))).await
    }

    #[tool(description = "Mutation testing: change one thing at a time in the file's functions (an \
        operator such as < to <=, an integer or bool literal, a `!` or `-` left off, a call statement \
        left out), and rerun the tests and goldens of the file and of every project file importing it. \
        Each mutant is killed (something noticed, named in `by`), survived, or invalid (did not \
        compile). Any survivor is a tool error: a test is missing or asserts too little.")]
    async fn mutate(&self, Parameters(a): Parameters<MutateArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::mutate(root, &a.file, a.only.as_deref(), a.max_steps)).await
    }

    #[tool(description = "Compare each program's output, exit code and panic with its approved golden \
        (golden/<file>.out); with native, also as an executable that must free every object. Any \
        difference is a tool error naming the first differing line.")]
    async fn golden_check(&self, Parameters(a): Parameters<GoldenCheckArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            anvil_ops::golden_check(
                root,
                a.file.as_deref(),
                a.native.unwrap_or(false),
                a.release.unwrap_or(false),
                a.freestanding.unwrap_or(false),
                Some(steps(a.max_steps)),
            )
        })
        .await
    }

    #[tool(description = "Write a golden case's input (golden/FILE.CASE.in): main's arguments and, from a \
        file, its stdin. Then golden_check shows what the case prints and golden_approve approves it.")]
    async fn golden_add(&self, Parameters(a): Parameters<GoldenAddArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| {
            let stdin = match (a.stdin.as_deref(), a.stdin_text.as_deref()) {
                (Some(_), Some(_)) => {
                    return anvil_ops::Report::usage("give `stdin` or `stdin_text`, not both");
                }
                (Some(f), None) => Some(anvil_ops::Stdin::File(f)),
                (None, Some(t)) => Some(anvil_ops::Stdin::Text(t)),
                (None, None) => None,
            };
            anvil_ops::golden_add(root, &a.file, a.case.as_deref(), &a.args.unwrap_or_default(), stdin)
        })
        .await
    }

    #[tool(description = "Store a program's current output as its golden and return that output and what \
        changed. Read the output before approving: an approved golden is what every later check trusts.")]
    async fn golden_approve(&self, Parameters(a): Parameters<GoldenApproveArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::golden_approve(root, &a.file, Some(steps(a.max_steps)))).await
    }

    #[tool(description = "Read the project record: milestones, decisions, findings (with first seen, last \
        seen and resolved times) or verify runs; no kind gives a summary with the current milestone.")]
    async fn record_query(&self, Parameters(a): Parameters<RecordQueryArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::record_query(root, a.kind.as_deref(), a.open.unwrap_or(false))).await
    }

    #[tool(description = "Record a decision in the project record, dated today.")]
    async fn record_decide(&self, Parameters(a): Parameters<DecideArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::record_decide(root, &a.title, a.body.as_deref())).await
    }

    #[tool(description = "Set a milestone's status in the project record: open, active, done or dropped.")]
    async fn record_status(&self, Parameters(a): Parameters<StatusArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::record_status(root, &a.milestone, &a.status)).await
    }

    #[tool(description = "Load milestones into the project record from a roadmap: `## M1: Title` headings \
        and `- [ ]` / `- [x]` checkboxes. The first unfinished milestone becomes active.")]
    async fn record_import_roadmap(&self, Parameters(a): Parameters<ImportArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(move |root| anvil_ops::record_import_roadmap(root, a.file.as_deref())).await
    }

    #[tool(description = "The whole project record as Markdown, for people.")]
    async fn record_export(&self, Parameters(_): Parameters<NoArgs>) -> Result<CallToolResult, ErrorData> {
        self.op(anvil_ops::record_export).await
    }
}

fn steps(given: Option<u64>) -> u64 {
    given.unwrap_or(DEFAULT_MAX_STEPS)
}

/// Over MCP there is no terminal: without `input`, the program's stdin is empty.
fn program_input(args: Option<Vec<String>>, input: Option<String>) -> anvil_ops::ProgramInput {
    anvil_ops::ProgramInput { args: args.unwrap_or_default(), file: input, own_stdin: false }
}

#[tool_handler]
impl ServerHandler for AnvilServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("anvil", env!("CARGO_PKG_VERSION")))
            .with_instructions(INSTRUCTIONS)
    }
}

impl AnvilServer {
    /// Every tool this server serves (name, description, input schema), as `tools/list` sends them.
    pub fn tools() -> Vec<rmcp::model::Tool> {
        Self::tool_router().list_all()
    }
}

/// Serves on stdin/stdout until the client disconnects.
pub async fn serve_stdio(server: AnvilServer) -> Result<(), Box<dyn std::error::Error>> {
    use rmcp::ServiceExt;
    let running = server.serve(rmcp::transport::stdio()).await?;
    running.waiting().await?;
    Ok(())
}
