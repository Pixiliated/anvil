//! `anvil test`: every test block in the interpreter, property tests (`for all`) on generated
//! inputs, and with `native` the plain tests again as one executable, whose results must equal
//! the interpreter's (pass or the same panic, the same output, every object freed).

use crate::{golden, unique, Report, EXIT_FAILED, EXIT_OK};
use anvil_front::ir::{FuncId, Program};
use anvil_interp::{Contract, Property, TestFail};
use serde_json::json;
use std::path::Path;

/// Cases per property test unless `cases` says otherwise.
pub const PROPERTY_CASES: u64 = 100;

/// A test taking this many steps or more is named after the summary, with its share of all.
pub const SLOW_TEST_STEPS: u64 = 1_000_000;

/// Steps a test runs (each case of a property test) unless `--max-steps` says otherwise: a test that
/// loops forever is stopped and named, not left to hang `test` or `verify` with nothing said. The
/// same limit as every run over MCP.
pub const TEST_STEPS: u64 = 100_000_000;

macro_rules! try_report {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(r) => return r,
        }
    };
}

/// One test's interpreter result, as plain data (values are shown as Anvil source).
#[derive(Clone)]
pub(crate) struct Ran {
    pub name: String,
    pub property: bool,
    /// None if it passed; the panic or step-limit message if not.
    pub failure: Option<String>,
    pub stopped: bool,
    /// What a failed `assert` on arrays, structs and the like compared.
    pub sides: Option<String>,
    pub output: String,
    /// What eprint wrote.
    pub errors: String,
    /// For a failed property: the shrunk inputs, and which case first failed.
    pub inputs: Option<String>,
    pub case: Option<u64>,
    pub shrinks: u64,
    /// Steps, bytes allocated and bytes copied, over all of its runs (counted when a recorder
    /// was given).
    pub usage: [u64; 3],
    /// Of those, each function's own (callees excluded), by FuncId, where any.
    pub parts: Vec<(usize, [u64; 3])>,
    /// Steps the interpreter took for it, every case, sample fn and shrink included.
    pub steps: u64,
}

/// Runs every test of `program` in the interpreter: plain tests once, property tests on `cases`
/// inputs seeded by their name and `seed`. `rec`, when given, counts what ran.
pub(crate) fn run_all(
    program: &Program,
    cases: u64,
    seed: u64,
    max_steps: Option<u64>,
    mut rec: Option<&mut anvil_interp::Recorder>,
    ffi: &mut Option<crate::Ffi>,
    root: &Path,
) -> Vec<Ran> {
    (0..program.tests.len())
        .map(|i| {
            if let Some(b) = rec.as_deref_mut().and_then(|r| r.bounds.as_mut()) {
                b.test = i;
            }
            let mut r =
                run_one(program, i, cases, seed, Some(max_steps.unwrap_or(TEST_STEPS)), rec.as_deref_mut(), ffi, root);
            if r.stopped && max_steps.is_none() {
                r.failure = r.failure.map(|m| {
                    format!("{m}: a test runs at most {TEST_STEPS} steps unless --max-steps gives another limit")
                });
            }
            r
        })
        .collect()
}

/// Runs one test of `program`, as `run_all` does.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_one(
    program: &Program,
    i: usize,
    cases: u64,
    seed: u64,
    max_steps: Option<u64>,
    mut rec: Option<&mut anvil_interp::Recorder>,
    ffi: &mut Option<crate::Ffi>,
    root: &Path,
) -> Ran {
    let t = &program.tests[i];
    {
        let mut ran = Ran {
            name: t.name.clone(),
            property: !t.inputs.is_empty(),
            failure: None,
            stopped: false,
            sides: None,
            output: String::new(),
            errors: String::new(),
            inputs: None,
            case: None,
            shrinks: 0,
            usage: [0; 3],
            parts: Vec::new(),
            steps: 0,
        };
        let steps_before = anvil_interp::steps_taken_here();
        let before = rec.as_ref().map_or([0; 3], |r| r.totals);
        let own = |r: &anvil_interp::Recorder| -> Vec<[u64; 3]> {
            r.funcs.iter().map(|f| [f.self_steps, f.self_bytes, f.self_copied]).collect()
        };
        let funcs_before = rec.as_ref().map_or(Vec::new(), |r| own(r));
        if t.inputs.is_empty() {
            let mut buf = Vec::new();
            let mut err = Vec::new();
            let host = crate::checked_host(ffi, root, &[], None, &mut err, &[]);
            match anvil_interp::run_test_with(program, i, &[], &mut buf, max_steps, rec.as_deref_mut(), host) {
                Ok(()) => {}
                Err(TestFail::Panic(m, sides)) => (ran.failure, ran.sides) = (Some(m), sides),
                Err(TestFail::Stopped(m)) => (ran.failure, ran.stopped) = (Some(m), true),
            }
            ran.output = String::from_utf8_lossy(&buf).into_owned();
            ran.errors = String::from_utf8_lossy(&err).into_owned();
        } else {
            let mut err = Vec::new();
            let host = crate::checked_host(ffi, root, &[], None, &mut err, &[]);
            match anvil_interp::run_property(program, i, cases, seed, max_steps, rec.as_deref_mut(), host) {
                Property::Passed { .. } => {}
                Property::Stopped(m) => (ran.failure, ran.stopped) = (Some(m), true),
                Property::Unmade(m) => ran.failure = Some(format!("an input could not be made: {m}")),
                Property::Failed { case, inputs, message, output, shrinks } => {
                    let shown: Vec<String> = t
                        .inputs
                        .iter()
                        .zip(&inputs)
                        .map(|(l, v)| {
                            format!("{}: {}", t.locals[*l].name, anvil_interp::show(v, &t.locals[*l].ty, program))
                        })
                        .collect();
                    ran.failure = Some(message);
                    ran.output = output;
                    ran.inputs = Some(shown.join(", "));
                    ran.case = Some(case);
                    ran.shrinks = shrinks;
                }
            }
        }
        ran.steps = anvil_interp::steps_taken_here() - steps_before;
        if let Some(r) = &rec {
            ran.usage = std::array::from_fn(|k| r.totals[k] - before[k]);
            for (id, (now, was)) in own(r).iter().zip(&funcs_before).enumerate() {
                let d: [u64; 3] = std::array::from_fn(|k| now[k] - was[k]);
                if d != [0; 3] {
                    ran.parts.push((id, d));
                }
            }
        }
        ran
    }
}

/// The steps one call may take while its contract is checked: a call that takes more loops, or
/// does more work than a check should.
pub const CONTRACT_STEPS: u64 = 1_000_000;

/// What checking one function's contract found, with arguments written as Anvil values (the
/// interpreter's own values stay on its thread).
pub(crate) enum Checked {
    Unchecked(&'static str),
    Held {
        checked: u64,
        excluded: u64,
        overflowed: u64,
        beyond: u64,
    },
    Broken {
        inputs: String,
        message: String,
        shrinks: u64,
    },
    Stopped {
        inputs: String,
    },
    /// An argument could not be made, since a sample fn failed: the message says how.
    Unmade {
        message: String,
    },
    /// It kept its bounds on every call, but what one bounds (`clause`, in `unit`) grows faster
    /// than the bound does.
    Outgrows {
        clause: &'static str,
        unit: &'static str,
        used: String,
        bound: String,
    },
    /// Generated arguments could not check it (why), but every call the tests made kept its bounds.
    Tested {
        why: &'static str,
        calls: u64,
    },
    /// A call the tests made used more than its bound: `clause` (in `unit`), in test `test`, its
    /// `call`th call there, for `inputs` when they are plain values.
    Exceeded {
        clause: &'static str,
        unit: &'static str,
        used: u64,
        bound: u64,
        test: String,
        call: u64,
        inputs: Option<String>,
    },
}

/// Checks the contract of every function of the root module that has one, on generated
/// arguments: the checked ones' results, and why the others were not checked.
pub(crate) fn check_contracts(
    program: &Program,
    max_steps: Option<u64>,
    ffi: &mut Option<crate::Ffi>,
    root: &Path,
) -> Vec<(FuncId, Checked)> {
    let steps = max_steps.map_or(CONTRACT_STEPS, |m| m.min(CONTRACT_STEPS));
    let hw = anvil_front::ir::touching_hw(program);
    let mut out = Vec::new();
    for (id, f) in program.funcs.iter().enumerate() {
        // A sample fn promises a value for any arguments, whether or not it says more.
        let has_contract =
            !f.requires.is_empty() || !f.ensures.is_empty() || f.steps.is_some() || f.allocs.is_some() || f.sample;
        if f.module != 0 || f.captures.is_some() || f.external.is_some() || !has_contract {
            continue;
        }
        if !f.effects.is_pure() {
            out.push((id, Checked::Unchecked("it has effects, which generated arguments cannot stand in for")));
            continue;
        }
        if hw[id] {
            out.push((
                id,
                Checked::Unchecked(
                    "it touches hardware (through a sealed function), which generated arguments cannot stand in for",
                ),
            ));
            continue;
        }
        if !f.params.iter().all(|p| anvil_interp::generatable(&f.locals[*p].ty, program)) {
            out.push((id, Checked::Unchecked("a parameter is a function, and functions are not generated")));
            continue;
        }
        let shown = |inputs: &[anvil_interp::Value]| {
            let parts: Vec<String> = f
                .params
                .iter()
                .zip(inputs)
                .map(|(p, v)| format!("{}: {}", f.locals[*p].name, anvil_interp::show(v, &f.locals[*p].ty, program)))
                .collect();
            parts.join(", ")
        };
        let mut err = Vec::new();
        let host = crate::checked_host(ffi, root, &[], None, &mut err, &[]);
        let checked = match anvil_interp::check_contract(program, id, PROPERTY_CASES, 0, Some(steps), host) {
            // A bound that holds for every size checked may still grow slower than the work.
            Contract::Held { checked, excluded, overflowed, beyond } => {
                let outgrown = if f.steps.is_some() || f.allocs.is_some() {
                    crate::cost::outgrows(&crate::cost::measure_one(program, id, ffi, root)).into_iter().next()
                } else {
                    None
                };
                if let Some((clause, unit, used, bound)) = outgrown {
                    out.push((id, Checked::Outgrows { clause, unit, used, bound }));
                    continue;
                }
                Checked::Held { checked, excluded, overflowed, beyond }
            }
            Contract::Broken { inputs, message, shrinks } => {
                Checked::Broken { inputs: shown(&inputs), message, shrinks }
            }
            Contract::Stopped { inputs } => Checked::Stopped { inputs: shown(&inputs) },
            Contract::Unmade { message } => Checked::Unmade { message },
        };
        out.push((id, checked));
    }
    out
}

/// `contracts` with what the tests showed of the bounds (`bounds`, recorded while they ran): a call
/// over its bound breaks the contract, and one generated arguments could not check whose calls in
/// the tests kept their bounds is `Tested`. A contract broken on generated arguments stays so.
pub(crate) fn with_tests(
    program: &Program,
    contracts: Vec<(FuncId, Checked)>,
    bounds: &anvil_interp::Bounds,
) -> Vec<(FuncId, Checked)> {
    contracts
        .into_iter()
        .map(|(id, c)| {
            let calls = &bounds.funcs[id];
            let c = match (c, &calls.exceeded) {
                (c @ Checked::Broken { .. }, _) => c,
                (_, Some(e)) => {
                    let f = &program.funcs[id];
                    let inputs = e.args.as_ref().map(|args| {
                        let parts: Vec<String> = f
                            .params
                            .iter()
                            .zip(args)
                            .map(|(p, v)| {
                                format!("{}: {}", f.locals[*p].name, anvil_interp::show(v, &f.locals[*p].ty, program))
                            })
                            .collect();
                        parts.join(", ")
                    });
                    Checked::Exceeded {
                        clause: e.clause,
                        unit: if e.clause == "steps" { "steps" } else { "bytes" },
                        used: e.used,
                        bound: e.bound,
                        test: program.tests[e.test].name.clone(),
                        call: e.call,
                        inputs,
                    }
                }
                (Checked::Unchecked(why), None) if calls.checked > 0 => Checked::Tested { why, calls: calls.checked },
                (c, None) => c,
            };
            (id, c)
        })
        .collect()
}

/// What the native executable did for one test, run in `root` without input.
fn native_result(exe: &Path, index: usize, root: &Path) -> Result<golden::Output, String> {
    golden::run_native(exe, &[&index.to_string()], root, &[], &[])
}

pub fn test(
    root: &Path,
    file: &str,
    max_steps: Option<u64>,
    native: bool,
    cases: Option<u64>,
    seed: Option<u64>,
) -> Report {
    let (_, program, layout) = try_report!(crate::compile_laxly(root, file));
    crate::with_layout(test_program(root, program, max_steps, native, cases, seed), layout)
}

fn test_program(
    root: &Path,
    program: Program,
    max_steps: Option<u64>,
    native: bool,
    cases: Option<u64>,
    seed: Option<u64>,
) -> Report {
    let cases = cases.unwrap_or(PROPERTY_CASES);
    if cases == 0 {
        return Report::usage("--cases must be at least 1");
    }
    let seed = seed.unwrap_or(0);
    let p2 = program.clone();
    let mut ffi = match crate::c_functions(&program) {
        Ok(f) => f,
        Err(e) => return Report::failed(json!({ "ok": false, "error": e }), format!("error: {e}\n"), EXIT_FAILED),
    };
    let root2 = root.to_path_buf();
    let ran = anvil_interp::run_on_big_stack(move || run_all(&p2, cases, seed, max_steps, None, &mut ffi, &root2));

    // Natively: the plain tests, in one executable, compared with the interpreter.
    let mut native_notes: Vec<Option<String>> = vec![None; ran.len()];
    let mut disagree: Vec<Option<String>> = vec![None; ran.len()];
    if native && ran.iter().any(|r| !r.property) {
        let scratch = std::env::temp_dir().join(format!("anvil_tests_{}_{}", std::process::id(), unique()));
        let exe = scratch.join(format!("tests{}", std::env::consts::EXE_SUFFIX));
        let built = std::fs::create_dir_all(&scratch)
            .map_err(|e| e.to_string())
            .and_then(|_| anvil_codegen::build_test_exe(&program, &exe, &scratch.join("work")));
        match built {
            Err(e) => {
                let _ = std::fs::remove_dir_all(&scratch);
                return Report::failed(json!({ "ok": false, "error": e }), format!("error: {e}\n"), EXIT_FAILED);
            }
            Ok(indices) => {
                for i in indices {
                    let r = &ran[i];
                    if r.stopped {
                        native_notes[i] = Some("skipped: the interpreter reached the step limit".into());
                        continue;
                    }
                    match native_result(&exe, i, root) {
                        Err(e) => {
                            native_notes[i] = Some(format!("error: {e}"));
                            disagree[i] = Some(format!("native {e}"));
                        }
                        Ok(o) => {
                            native_notes[i] = Some(match &o.panic {
                                None => "ok".into(),
                                Some(m) => format!("panic: {m}"),
                            });
                            let same = o.panic == r.failure
                                && o.stdout == r.output.as_bytes()
                                && String::from_utf8_lossy(&o.stderr) == r.errors;
                            if !same {
                                let theirs =
                                    o.panic.as_deref().map_or("passes".into(), |m| format!("panics with `{m}`"));
                                let ours =
                                    r.failure.as_deref().map_or("passes".into(), |m| format!("panics with `{m}`"));
                                let what = if o.panic == r.failure {
                                    "prints differently".to_string()
                                } else {
                                    format!("{theirs}; the interpreter {ours}")
                                };
                                disagree[i] = Some(format!("the backends disagree: natively it {what}"));
                            }
                        }
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&scratch);
    }

    let mut tests = Vec::new();
    let mut text = String::new();
    let mut failed = 0;
    for (i, r) in ran.iter().enumerate() {
        let problem = disagree[i].clone().or_else(|| r.failure.clone());
        let mut v = json!({ "name": r.name, "ok": problem.is_none(), "property": r.property, "steps": r.steps });
        if r.property {
            v["cases"] = json!(cases);
        }
        if let Some(n) = &native_notes[i] {
            v["native"] = json!(n);
        }
        if let Some(m) = &problem {
            failed += 1;
            v["panic"] = json!(m);
            v["output"] = json!(r.output);
            text.push_str(&format!("FAIL \"{}\": {m}\n", r.name));
            if let Some(sides) = &r.sides {
                v["sides"] = json!(sides);
                text.push_str(&format!("{sides}\n"));
            }
            if let (Some(inputs), Some(case)) = (&r.inputs, r.case) {
                v["inputs"] = json!(inputs);
                v["case"] = json!(case);
                v["shrinks"] = json!(r.shrinks);
                text.push_str(&format!(
                    "  for all: {inputs}\n  (case {} of {cases}, shrunk {} time(s); seed {seed})\n",
                    case + 1,
                    r.shrinks
                ));
            }
            push_printed(&mut text, r);
        } else if !r.output.is_empty() || !r.errors.is_empty() {
            // A test that passed and printed says what (round fifteen's sudoku printed from a probe
            // and found its lines nowhere).
            v["output"] = json!(r.output);
            text.push_str(&format!("\"{}\" passed, and printed:\n", r.name));
            push_printed(&mut text, r);
        }
        if !r.errors.is_empty() {
            v["errors"] = json!(r.errors);
        }
        tests.push(v);
    }
    let passed = ran.len() - failed;
    let properties = ran.iter().filter(|r| r.property).count();
    let mut summary = format!("{passed} passed, {failed} failed");
    if properties > 0 {
        summary.push_str(&format!("; {properties} property test(s), {cases} cases each"));
    }
    if native && ran.iter().any(|r| !r.property) {
        summary.push_str("; plain tests also native");
    }
    text.push_str(&summary);
    text.push('\n');
    // A slow test is worth naming: nothing else in the output says where the time went.
    let all: u64 = ran.iter().map(|r| r.steps).sum();
    if let Some(slow) = ran.iter().filter(|r| r.steps >= SLOW_TEST_STEPS).max_by_key(|r| r.steps) {
        text.push_str(&format!(
            "slowest: \"{}\", {} of the {all} steps the tests took ({}%)\n",
            slow.name,
            slow.steps,
            slow.steps * 100 / all.max(1)
        ));
    }
    let json = json!({
        "ok": failed == 0, "passed": passed, "failed": failed, "native": native, "cases": cases, "seed": seed,
        "tests": tests,
    });
    Report {
        json,
        stdout: text,
        stderr: String::new(),
        exit: if failed == 0 { EXIT_OK } else { EXIT_FAILED },
        failed: failed > 0,
    }
}

/// The most lines of a test's output its report shows.
const PRINTED_LINES: usize = 40;

/// What a test printed, `  | ` before each line and `  ! ` before each eprint line, cut at
/// PRINTED_LINES (all of it is in `--json`).
fn push_printed(text: &mut String, r: &Ran) {
    let lines: Vec<String> =
        r.output.lines().map(|l| format!("  | {l}")).chain(r.errors.lines().map(|l| format!("  ! {l}"))).collect();
    for line in lines.iter().take(PRINTED_LINES) {
        text.push_str(line);
        text.push('\n');
    }
    if lines.len() > PRINTED_LINES {
        text.push_str(&format!("  ... and {} more line(s), all in --json\n", lines.len() - PRINTED_LINES));
    }
}
