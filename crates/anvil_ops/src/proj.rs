//! Project-wide operations: everything that needs `anvil.toml`. The project is found from the
//! directory the command runs in (the CLI's current directory, the MCP server's root).

use crate::golden::{self, Checked, Counts};
use crate::project::Project;
use crate::{diagnostics, load, loader, Report, EXIT_FAILED, EXIT_OK};
use anvil_interp::Recorder;
use anvil_record::{Record, Seen};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::path::Path;

macro_rules! try_or_usage {
    ($e:expr) => {
        match $e {
            Ok(v) => v,
            Err(e) => return Report::usage(e),
        }
    };
}

fn ok(json: Value, text: String) -> Report {
    Report { json, stdout: text, stderr: String::new(), exit: EXIT_OK, failed: false }
}

fn failed(json: Value, text: String) -> Report {
    Report { json, stdout: text, stderr: String::new(), exit: EXIT_FAILED, failed: true }
}

/// What a project file holds, from its syntax alone.
struct Summary {
    main: bool,
    functions: Vec<String>,
    tests: usize,
    /// Sealed functions, as (line:col, name).
    sealed: Vec<(String, String)>,
}

fn summarize(project: &Project, file: &str) -> Result<Summary, String> {
    use anvil_front::ast::Item;
    let src = load(&project.root, file).map_err(|r| r.json["error"].as_str().unwrap_or("").to_string())?;
    let ast = anvil_front::parse(&src).map_err(|d| format!("{}: {}", src.site(d[0].span), d[0].message))?;
    let mut s = Summary { main: false, functions: Vec::new(), tests: 0, sealed: Vec::new() };
    for item in &ast.items {
        match item {
            Item::Fn(f) => {
                s.main |= f.name.name == "main";
                if f.sealed.is_some() {
                    let (line, col) = src.line_col(f.name.span.start);
                    let name = match &f.receiver {
                        Some(r) => format!("{}.{}", r.ty.name, f.name.name),
                        None => f.name.name.clone(),
                    };
                    s.sealed.push((format!("{line}:{col}"), name));
                }
                let sig = src.slice(anvil_front::span::Span::new(f.span.start, f.body.span.start));
                s.functions.push(sig.split_whitespace().collect::<Vec<_>>().join(" "));
            }
            Item::Test(_) => s.tests += 1,
            _ => {}
        }
    }
    Ok(s)
}

pub fn list(root: &Path) -> Report {
    let project = try_or_usage!(Project::discover(root));
    let mut files = Vec::new();
    let mut text = format!("{}: {} file(s)\n", project.name, project.files.len());
    for f in &project.files {
        let golden = golden::path(&project, f).is_file();
        // Its golden cases, by their inputs, whether approved yet or not.
        let cases: Vec<String> =
            golden::names(&project, f).iter().filter_map(|n| golden::case_of(n, f).map(String::from)).collect();
        match summarize(&project, f) {
            Ok(s) => {
                text.push_str(&format!(
                    "  {f}  {} fn, {} test(s){}{}{}\n",
                    s.functions.len(),
                    s.tests,
                    if s.main { ", main" } else { "" },
                    if golden { ", golden" } else { "" },
                    if cases.is_empty() {
                        String::new()
                    } else {
                        format!(", {} case(s): {}", cases.len(), cases.join(" "))
                    }
                ));
                files.push(json!({
                    "file": f, "main": s.main, "functions": s.functions.len(), "tests": s.tests, "golden": golden,
                    "cases": cases,
                }));
            }
            Err(e) => {
                text.push_str(&format!("  {f}  does not parse: {e}\n"));
                files.push(json!({ "file": f, "error": e }));
            }
        }
    }
    ok(json!({ "ok": true, "project": project.name, "root": project.root.display().to_string(), "files": files }), text)
}

/// The project-relative names of `file` (when given) or of every project file.
pub(crate) fn select(project: &Project, cwd: &Path, file: Option<&str>) -> Result<Vec<String>, String> {
    match file {
        None => Ok(project.files.clone()),
        Some(f) => {
            let rel = project.relative(cwd, f)?;
            if !project.contains(&rel) {
                return Err(format!(
                    "{rel} is not one of the project's files; add it to [project] files in anvil.toml"
                ));
            }
            Ok(vec![rel])
        }
    }
}

fn check_one(
    project: &Project,
    file: &str,
    (native, release, freestanding): (bool, bool, bool),
    max_steps: Option<u64>,
) -> Checked {
    let src = match load(&project.root, file) {
        Ok(s) => s,
        Err(r) => {
            return Checked {
                file: file.into(),
                status: "error",
                detail: r.json["error"].as_str().map(String::from),
                counts: None,
                cases: Vec::new(),
                each: Vec::new(),
            }
        }
    };
    match anvil_front::compile_with(&src, &loader(&project.root)).1 {
        Ok(program) => golden::check_file_on(project, &src, program, native, release, freestanding, max_steps),
        Err(d) => Checked {
            file: file.into(),
            status: "error",
            detail: Some(format!("{} compile error(s), first: {}", d.len(), d[0].message)),
            counts: None,
            cases: Vec::new(),
            each: Vec::new(),
        },
    }
}

/// `golden check`; with `freestanding`, each program also built freestanding and run through the
/// host embedding, or listed as skipped with what a freestanding build lacks.
pub fn golden_check(
    root: &Path,
    file: Option<&str>,
    native: bool,
    release: bool,
    freestanding: bool,
    max_steps: Option<u64>,
) -> Report {
    let project = try_or_usage!(Project::discover(root));
    let files = try_or_usage!(select(&project, root, file));
    let results: Vec<Checked> =
        files.iter().map(|f| check_one(&project, f, (native, release, freestanding), max_steps)).collect();
    let bad: Vec<&Checked> = results.iter().filter(|c| c.failed()).collect();
    let skipped: Vec<&Checked> = results.iter().filter(|c| c.status == "skipped").collect();
    let checked = results.iter().filter(|c| c.status != "no_main").count();
    let mut text = String::new();
    for c in &bad {
        text.push_str(&format!("{} {}: {}\n", c.status.to_uppercase(), c.file, c.detail.as_deref().unwrap_or("")));
        let unapproved: Vec<String> = c
            .each
            .iter()
            .filter(|e| e["status"] == "missing" && e["case"].as_str().is_some_and(|n| !n.is_empty()))
            .map(|e| e["case"].as_str().unwrap_or("").to_string())
            .collect();
        text.push_str(&golden::unapproved_lines(&project, &c.file, &unapproved));
    }
    // Never passed silently: each skipped program, and what its freestanding build would lack.
    for c in &skipped {
        text.push_str(&format!("SKIPPED {}: {}\n", c.file, c.detail.as_deref().unwrap_or("")));
    }
    let mut backends = vec!["interpreter"];
    if native || release {
        backends.push("native");
    }
    if release {
        backends.push("release");
    }
    if freestanding {
        backends.push("freestanding");
    }
    let backends = match backends.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => unreachable!(),
    };
    let skips = if skipped.is_empty() {
        String::new()
    } else {
        format!("; {} skipped on freestanding, for what it lacks", skipped.len())
    };
    text.push_str(&format!(
        "{} of {checked} program(s) match their goldens ({backends}){skips}\n",
        checked - bad.len() - skipped.len()
    ));
    let json = json!({
        "ok": bad.is_empty(), "native": native || release, "release": release, "freestanding": freestanding,
        "checked": checked, "failed": bad.len(), "skipped": skipped.len(),
        "results": results.iter().map(Checked::to_json).collect::<Vec<_>>(),
    });
    if bad.is_empty() {
        ok(json, text)
    } else {
        failed(json, text)
    }
}

/// `golden add FILE CASE -- ARGS`: writes the case's input, `<file>.<case>.in`, with its arguments
/// and, from `stdin`, its standard input. It is checked and approved like any other golden.
/// Writes a golden case's input; with no case, the input of the file's own golden run.
/// `stdin` is a file whose bytes are the case's stdin, or `Text(..)` the text itself.
pub enum Stdin<'a> {
    File(&'a str),
    Text(&'a str),
}

pub fn golden_add(root: &Path, file: &str, case: Option<&str>, args: &[String], stdin: Option<Stdin>) -> Report {
    let project = try_or_usage!(Project::discover(root));
    let rel = try_or_usage!(select(&project, root, Some(file))).remove(0);
    if let Some(case) =
        case.filter(|c| c.is_empty() || !c.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    {
        return Report::usage(format!("a case is named with letters, digits, `-` and `_`, not `{case}`"));
    }
    // Round sixteen's sheet named a case `usage`, whose files then sat beside the approved usage.
    if let Some(case) = case.filter(|c| ["usage", "api"].contains(c)) {
        return Report::usage(format!(
            "a case cannot be named `{case}`: {rel}.{case} is the file's approved {case}, kept beside its goldens; \
             name the case for what it runs, such as `no-args`"
        ));
    }
    let name = case.map_or(rel.clone(), |c| format!("{rel}.{c}"));
    let path = golden::input_path(&project, &name);
    let shown = path.strip_prefix(&project.root).unwrap_or(&path).to_string_lossy().replace('\\', "/");
    if path.exists() {
        return Report::usage(format!("{shown} is already there: edit it, or remove it to write it again"));
    }
    let mut bytes: Vec<u8> = args.iter().flat_map(|a| golden::arg_line(a).into_bytes()).collect();
    match stdin {
        Some(Stdin::File(f)) => match std::fs::read(root.join(f)) {
            Ok(input) => {
                bytes.extend_from_slice(b"---\n");
                bytes.extend(input);
            }
            Err(e) => return Report::usage(format!("cannot read {f}: {e}")),
        },
        // The text as given, with nothing added: a short input needs no file of its own.
        Some(Stdin::Text(t)) => {
            bytes.extend_from_slice(b"---\n");
            bytes.extend_from_slice(t.as_bytes());
        }
        None => {}
    }
    let written = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&path, &bytes));
    if let Err(e) = written {
        return Report::error(format!("cannot write {shown}: {e}"));
    }
    let v = json!({ "ok": true, "file": rel, "case": case, "input": shown, "args": args, "stdin": bytes.windows(4).any(|w| w == b"---\n") });
    let text = format!(
        "wrote {shown}: `anvil golden check {rel}` shows what the case prints, and `anvil golden approve {rel}` approves it\n"
    );
    Report::ok(v, text)
}

pub fn golden_approve(root: &Path, file: &str, max_steps: Option<u64>) -> Report {
    let project = try_or_usage!(Project::discover(root));
    let rel = try_or_usage!(select(&project, root, Some(file))).remove(0);
    let src = match load(&project.root, &rel) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let program = match anvil_front::compile_with(&src, &loader(&project.root)) {
        (_, Ok(p)) => p,
        (sources, Err(d)) => return diagnostics(&sources, &d),
    };
    if program.main.is_none() {
        return Report::usage(format!("{rel} has no main, so it has no output to approve"));
    }
    // Every golden of the file: its first, then each case its inputs name.
    let mut approved = Vec::new();
    let mut changed = Vec::new();
    let mut text = String::new();
    for name in golden::names(&project, &rel) {
        let input = try_or_usage!(golden::read_input(&project, &name));
        let out = match golden::interpret(program.clone(), max_steps, &project.root, &input) {
            Ok((o, _)) => o,
            Err(m) => {
                return failed(json!({ "ok": false, "golden": name, "stopped": m }), format!("error: {name}: {m}\n"))
            }
        };
        let previous = try_or_usage!(golden::read(&project, &name));
        let change = match &previous {
            None => "new".to_string(),
            Some(p) => golden::difference(p, &out).unwrap_or_else(|| "unchanged".into()),
        };
        let path = try_or_usage!(golden::write(&project, &name, &out));
        golden::clear_actual(&project, &name);
        let mut json = out.to_json();
        json["golden"] = json!(path.display().to_string());
        json["change"] = json!(change);
        let which = match golden::case_of(&name, &rel) {
            Some(case) => {
                json["case"] = json!(case);
                format!("{rel}, case `{case}`")
            }
            None => rel.clone(),
        };
        // What is new or changed is shown in full, to be read; an unchanged one is a line.
        if change == "unchanged" {
            text.push_str(&format!("approved {which} (unchanged)\n"));
        } else {
            text.push_str(&format!("approved {which} ({change}):\n{}", out.to_text()));
            if change != "new" {
                changed.push(format!("  {which}: {change}\n"));
            }
        }
        approved.push(json);
    }
    let count = |c: &str| approved.iter().filter(|j| j["change"] == c).count();
    let (new, same) = (count("new"), count("unchanged"));
    text.push_str(&format!(
        "approved {} golden(s) of {rel}: {new} new, {} changed, {same} unchanged\n",
        approved.len(),
        changed.len()
    ));
    for c in &changed {
        text.push_str(c);
    }
    let mut json = approved[0].clone();
    json["ok"] = json!(true);
    json["cases"] = json!(approved[1..]);
    // A misnamed input means this was just approved without it: say so here, not only in verify.
    let lost: Vec<String> = golden::orphans(&project).into_iter().filter(|m| m.contains(&format!("/{rel}."))).collect();
    let note: String = lost.iter().map(|m| format!("note: {m}\n")).collect();
    json["unread"] = json!(lost);
    ok(json, format!("{text}{note}"))
}

/// Where a function or branch is declared: its file and the offset of its name (of its block's
/// `{`, for a branch), the same from every file that imports it.
type Key = (String, usize);

/// What one file's runs covered, for the project-wide `untested` and `unreached` lints.
struct Coverage {
    file: String,
    /// The file's own functions; main is left to its golden.
    own: Vec<Own>,
    /// The key of every function that ran, imported ones too.
    ran: HashSet<Key>,
    /// The file's own branches.
    branches: Vec<Site>,
    /// The key of every branch that ran, imported ones too.
    reached: HashSet<Key>,
    /// The files of its program: itself, then each module it imports.
    modules: Vec<String>,
}

struct Own {
    name: String,
    key: Key,
    /// line:col of its name.
    at: String,
    allows_untested: bool,
    allows_unreached: bool,
    /// A test helper, whose failure paths only run when a test fails.
    helper: bool,
}

/// A branch: its key, its function's key, line:col of its `{`, and what it is.
struct Site {
    key: Key,
    owner: Key,
    at: String,
    what: String,
}

/// One verify pass over a file: compile errors (in it or in a module it imports), then failing
/// tests, then the golden. What ran is returned for the `untested` lint, which needs every file.
fn verify_file(
    project: &Project,
    file: &str,
    native: bool,
    max_steps: Option<u64>,
    approve_usage: bool,
    seen: &mut Vec<Seen>,
) -> (Value, Option<Coverage>) {
    let mut add = |check: &str, message: String, at: String| {
        seen.push(Seen { file: file.into(), check: check.into(), message, at });
    };
    let src = match load(&project.root, file) {
        Ok(s) => s,
        Err(r) => {
            let e = r.json["error"].as_str().unwrap_or("").to_string();
            add("read", e.clone(), String::new());
            return (json!({ "file": file, "error": e }), None);
        }
    };
    let program = match anvil_front::compile_with(&src, &loader(&project.root)) {
        (_, Ok(p)) => p,
        (sources, Err(diags)) => {
            for d in &diags {
                let at = &sources[d.file];
                let (l, c) = at.line_col(d.span.start);
                let place = if d.file == 0 { format!("{l}:{c}") } else { format!("{}:{l}:{c}", at.name) };
                add(d.code, d.message.clone(), place);
            }
            // Nothing ran, but which files it includes still says whom an API change breaks.
            let none = Coverage {
                file: file.to_string(),
                own: Vec::new(),
                ran: HashSet::new(),
                branches: Vec::new(),
                reached: HashSet::new(),
                modules: sources.iter().map(|s| s.name.clone()).collect(),
            };
            return (json!({ "file": file, "errors": diags.len() }), Some(none));
        }
    };
    let tests = program.tests.clone();
    let funcs = program.funcs.clone();
    let modules = program.modules.clone();
    let generic_fns = program.generic_fns.clone();
    let program_main = program.main;
    let p2 = program.clone();
    let root2 = project.root.clone();
    let mut ffi = match crate::c_functions(&program) {
        Ok(f) => f,
        Err(e) => {
            add("build", format!("its C functions do not build: {e}"), String::new());
            None
        }
    };
    let branches = program.branches.clone();
    let (results, mut ran, mut reached, contracts) = anvil_interp::run_on_big_stack(move || {
        let mut ran = vec![false; p2.funcs.len()];
        let mut reached = vec![false; p2.branches.len()];
        // Every call the tests make of a function with a bound is held to it, which reaches the
        // functions generated arguments cannot stand in for: those over memory and devices.
        let mut rec = Recorder::new(&p2).holding_bounds(&p2);
        let results =
            crate::testing::run_all(&p2, crate::PROPERTY_CASES, 0, max_steps, Some(&mut rec), &mut ffi, &root2);
        mark_ran(&mut ran, &mut reached, &Counts::of(&rec));
        let contracts = crate::testing::check_contracts(&p2, max_steps, &mut ffi, &root2);
        let contracts = crate::testing::with_tests(&p2, contracts, rec.bounds.as_ref().expect("held above"));
        (results, ran, reached, contracts)
    });
    let mut test_failures = 0;
    for r in &results {
        if let Some(m) = &r.failure {
            test_failures += 1;
            let inputs = r.inputs.as_ref().map(|i| format!(" for {i}")).unwrap_or_default();
            let sides = r.sides.as_ref().map(|s| format!("\n{s}")).unwrap_or_default();
            add("test", format!("test \"{}\" fails{inputs}: {m}{sides}", r.name), String::new());
        }
    }
    let contracts = contract_findings(&program, &src, contracts, &mut add);
    if !is_test_kit(file) {
        undocumented(&src, &mut add);
    }
    kernel_findings(project, file, &program, &src, &mut add);
    let g = golden::check_file(project, &src, program, native, false, max_steps);
    if g.failed() {
        add("golden", format!("{}: {}", g.status, g.detail.clone().unwrap_or_default()), String::new());
    }
    if let Some(c) = &g.counts {
        mark_ran(&mut ran, &mut reached, c);
    }
    for (_, c) in &g.cases {
        mark_ran(&mut ran, &mut reached, c);
    }
    // What each run takes, against its approved usage; with --approve-usage, a change is approved
    // as `usage approve` would, once every run could be measured.
    let mut usage_approved = Value::Null;
    let usage = match crate::usage::check(
        project,
        file,
        crate::usage::measured(
            &results,
            (g.status, g.counts.as_ref(), &g.cases),
            &funcs.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
            &crate::usage::test_sources(&src),
        ),
    ) {
        Ok(u) if approve_usage && !matches!(u.status, "ok" | "none") && u.measured.skipped.is_empty() => {
            let kept = crate::usage::keep_parts(project, &u);
            match crate::usage::store(project, file, &u) {
                Ok(what) => {
                    let mut text = crate::usage::approved_text(file, what.unwrap_or("unchanged"), &u);
                    if let Err(e) = kept {
                        text.push_str(&format!("could not keep where {file}'s counts went: {e}\n"));
                    }
                    usage_approved = json!(text);
                    "approved"
                }
                Err(e) => {
                    add("usage", e, String::new());
                    "error"
                }
            }
        }
        Ok(u) => {
            for m in u.findings() {
                add("usage", m, String::new());
            }
            // Runs that match their approved usage keep where it went, for a later change to name.
            if u.status == "ok" {
                if let Err(e) = crate::usage::keep_parts(project, &u) {
                    add("usage", format!("could not keep where its counts went: {e}"), String::new());
                }
            }
            u.status
        }
        Err(e) => {
            add("usage", e, String::new());
            "error"
        }
    };
    // main runs only under its golden, and a missing golden is already a finding.
    let main = g.status != "no_main";
    let key = |f: &anvil_front::ir::Func| (modules[f.module].clone(), f.span.start);
    // Test helpers (an oracle, an assert helper) only fail when a test does: their failure paths
    // are no branch a test should take, as `mutate` leaves them alone too.
    let helpers: Vec<String> =
        anvil_front::parse(&src).map(|ast| crate::mutate::test_helpers(&src, &ast)).unwrap_or_default();
    let mut own = Vec::new();
    for (i, f) in funcs.iter().enumerate() {
        // An instance runs for its generic, which is listed below; a function literal is part
        // of the function it is written in.
        if f.module != 0 || f.instance || f.captures.is_some() || (main && program_main == Some(i)) {
            continue;
        }
        let (l, c) = src.line_col(f.span.start);
        own.push(Own {
            name: f.name.clone(),
            key: key(f),
            at: format!("{l}:{c}"),
            allows_untested: allows(&f.allows, "untested"),
            allows_unreached: allows(&f.allows, "unreached"),
            helper: helpers.contains(&f.name),
        });
    }
    // Generic functions, called or not: one that no test or main instantiates and runs is untested.
    for g in generic_fns.iter().filter(|g| g.module == 0) {
        let (l, c) = src.line_col(g.span.start);
        own.push(Own {
            name: g.name.clone(),
            key: (modules[0].clone(), g.span.start),
            at: format!("{l}:{c}"),
            allows_untested: allows(&g.allows, "untested"),
            allows_unreached: allows(&g.allows, "unreached"),
            helper: helpers.contains(&g.name),
        });
    }
    let ran = funcs.iter().zip(&ran).filter(|(_, r)| **r).map(|(f, _)| key(f)).collect();
    let site_key = |b: &anvil_front::ir::Branch| (modules[b.module].clone(), b.at.start);
    let own_branches: Vec<Site> = branches
        .iter()
        .filter(|b| b.module == 0)
        .map(|b| {
            let (l, c) = src.line_col(b.at.start);
            Site {
                key: site_key(b),
                owner: (modules[0].clone(), b.owner.start),
                at: format!("{l}:{c}"),
                what: b.kind.describe(),
            }
        })
        .collect();
    let reached = branches.iter().zip(&reached).filter(|(_, r)| **r).map(|(b, _)| site_key(b)).collect();
    let steps = g.counts.as_ref().map(|c| c.steps);
    let json = json!({
        "file": file, "errors": 0, "tests": tests.len(), "tests_failed": test_failures, "golden": g.status,
        "steps": steps, "usage": usage, "untested": [], "unreached": [], "contracts": contracts,
        "usage_approved": usage_approved,
    });
    (
        json,
        Some(Coverage { file: file.to_string(), own, ran, branches: own_branches, reached, modules: modules.clone() }),
    )
}

/// The `contract` lint: a function whose requires hold for generated arguments must return, its
/// ensures holding. Its findings are added; the JSON says what was checked.
fn contract_findings(
    program: &anvil_front::ir::Program,
    src: &anvil_front::span::SourceFile,
    contracts: Vec<(usize, crate::testing::Checked)>,
    add: &mut impl FnMut(&str, String, String),
) -> Vec<Value> {
    use crate::testing::Checked;
    let mut out = Vec::new();
    for (id, result) in contracts {
        let f = &program.funcs[id];
        let (l, c) = src.line_col(f.span.start);
        let at = format!("{l}:{c}");
        let allowed = allows(&f.allows, "contract");
        let name = &f.name;
        let fix = "fix the function or its contract, or write `allow contract \"why\"` before it";
        let json = match result {
            Checked::Unchecked(why) => json!({ "function": name, "status": "unchecked", "why": why }),
            Checked::Tested { why, calls } => {
                json!({ "function": name, "status": "tested", "why": why, "calls": calls })
            }
            Checked::Exceeded { clause, unit, used, bound, test, call, inputs } => {
                if !allowed {
                    let nth = ordinal(call);
                    let args = inputs.as_ref().map(|i| format!(", for {i}")).unwrap_or_default();
                    add(
                        "contract",
                        format!("`{name}` used {used} {unit} in test \"{test}\" (its {nth} call there{args}), over its {clause} bound of {bound}; {fix}"),
                        at.clone(),
                    );
                }
                json!({
                    "function": name, "status": "exceeded", "clause": clause, unit: used, "bound": bound,
                    "test": test, "call": call, "inputs": inputs,
                })
            }
            Checked::Held { checked, excluded, overflowed, beyond } => {
                if allowed && checked > 0 {
                    add("allow", format!("`{name}` keeps its contract on every generated input, so its `allow contract` is stale: remove it"), at.clone());
                } else if !allowed && checked == 0 {
                    add(
                        "contract",
                        format!("`{name}` was checked on none of {} generated inputs ({excluded} outside its requires, {overflowed} overflowing i64, {beyond} bounded beyond what a check may run), so its contract went unchecked; test it, or write `allow contract \"why\"` before it", excluded + overflowed + beyond),
                        at.clone(),
                    );
                }
                json!({
                    "function": name, "status": "held", "checked": checked, "excluded": excluded,
                    "overflowed": overflowed, "beyond": beyond,
                })
            }
            Checked::Broken { inputs, message, shrinks } => {
                if !allowed && f.sample {
                    add(
                        "contract",
                        format!("sample fn `{name}` fails for {inputs}: {message}; a sample fn must make a value from any arguments, so fix it, or bring its arguments into range in its body"),
                        at.clone(),
                    );
                } else if !allowed {
                    add("contract", format!("`{name}` breaks its contract for {inputs}: {message}; {fix}"), at.clone());
                }
                json!({ "function": name, "status": "broken", "inputs": inputs, "message": message, "shrinks": shrinks })
            }
            Checked::Outgrows { clause, unit, used, bound } => {
                if !allowed {
                    add(
                        "contract",
                        format!("`{name}` keeps its {clause} bound for every size checked, but its {unit} are {used} and its bound only {bound}: larger inputs will break it (`anvil cost` measures it); {fix}"),
                        at.clone(),
                    );
                }
                json!({ "function": name, "status": "outgrows", "clause": clause, unit: used, "bound": bound })
            }
            Checked::Stopped { inputs } => {
                let limit = crate::testing::CONTRACT_STEPS;
                if !allowed {
                    add(
                        "contract",
                        format!("`{name}` runs past {limit} steps for {inputs}; bound its inputs with a requires, or give it a `steps` bound (arguments whose bound is more than a check may run are left out), or write `allow contract \"why\"` before it"),
                        at.clone(),
                    );
                }
                json!({ "function": name, "status": "stopped", "inputs": inputs })
            }
            Checked::Unmade { message } => {
                if !allowed {
                    add("contract", format!("`{name}` could not be checked: {message}; fix the sample fn"), at.clone());
                }
                json!({ "function": name, "status": "unmade", "message": message })
            }
        };
        out.push(json);
    }
    out
}

/// `n` as an ordinal: 1st, 2nd, 3rd, 4th, 11th, 21st.
fn ordinal(n: u64) -> String {
    let suffix = match (n % 10, n % 100) {
        (_, 11..=13) => "th",
        (1, _) => "st",
        (2, _) => "nd",
        (3, _) => "rd",
        _ => "th",
    };
    format!("{n}{suffix}")
}

/// An offset on the first line of the run of `const` lines, with no blank line between, that the
/// line holding `offset` belongs to.
pub(crate) fn first_of_const_run(text: &str, offset: usize) -> usize {
    let mut start = text[..offset].rfind('\n').map_or(0, |i| i + 1);
    while start > 0 {
        let prev = text[..start - 1].rfind('\n').map_or(0, |i| i + 1);
        let line = text[prev..start - 1].trim();
        if !(line.starts_with("const ") || line.starts_with("pub const ")) {
            break;
        }
        start = prev;
    }
    start
}

/// The `undocumented` lint: every pub item needs a doc comment, since the tools show it, with the
/// signature, to whoever uses the item instead of its source.
fn undocumented(src: &anvil_front::span::SourceFile, add: &mut impl FnMut(&str, String, String)) {
    use anvil_front::ast::Item;
    // The file compiled, so it parses.
    let Ok(ast) = anvil_front::parse(src) else { return };
    for item in &ast.items {
        let (what, name, span, allows) = match item {
            Item::Fn(f) if f.public => {
                let name = match &f.receiver {
                    Some(r) => format!("{}.{}", r.ty.name, f.name.name),
                    None => f.name.name.clone(),
                };
                ("fn", name, f.name.span, f.allows.as_slice())
            }
            Item::Struct(s) if s.public => ("struct", s.name.name.clone(), s.name.span, &[][..]),
            Item::Enum(e) if e.public => ("enum", e.name.name.clone(), e.name.span, &[][..]),
            Item::Interface(i) if i.public => ("interface", i.name.name.clone(), i.name.span, &[][..]),
            Item::Unit(u) if u.public => ("unit", u.name.name.clone(), u.name.span, &[][..]),
            Item::Const(c) if c.public => ("const", c.name.name.clone(), c.name.span, &[][..]),
            _ => continue,
        };
        // A doc above a run of constants, one per line, covers each of them (round fifteen's
        // machine had 23 instruction kinds under one).
        let at = if what == "const" { first_of_const_run(&src.text, span.start) } else { span.start };
        let documented = anvil_front::doc::doc_above(&src.text, at).is_some();
        let allowed = allows.iter().any(|a| a.lint.name == "undocumented");
        let (l, c) = src.line_col(span.start);
        match (documented, allowed) {
            (false, false) => add(
                "undocumented",
                format!(
                    "pub {what} `{name}` has no doc comment; say what it is for in `//` lines right above it \
                     (a line `// example: EXPR` is also a test)"
                ),
                format!("{l}:{c}"),
            ),
            (true, true) => add(
                "allow",
                format!("`{name}` has a doc comment, so its `allow undocumented` is stale: remove it"),
                format!("{l}:{c}"),
            ),
            _ => {}
        }
    }
}

/// The kernel lints of project file `file`, from the project's `[kernel]` section (SPEC,
/// "Kernel lints"), over the functions it declares itself: in a kernel module `recursion`,
/// `float` and `allocating`, and in any file the `hardware` list leaves out, `hardware`. An
/// allow of a lint that does not apply to the function, or does not fire, is stale.
fn kernel_findings(
    project: &Project,
    file: &str,
    program: &anvil_front::ir::Program,
    src: &anvil_front::span::SourceFile,
    add: &mut impl FnMut(&str, String, String),
) {
    use anvil_front::ast::Item;
    let kernel = project.kernel_files.iter().any(|f| f == file);
    let walled = project.hardware_files.as_ref().is_some_and(|h| !h.iter().any(|f| f == file));
    let callees = anvil_front::ir::callees(program);
    // One verdict per lint, per function: whether it applies, whether it fires and the message.
    let mut judge = |name: &str, allows: &[String], at: String, verdicts: &[(&str, bool, Option<String>)]| {
        for (lint, applies, fires) in verdicts {
            let allowed = allows.iter().any(|a| a == lint);
            match (fires, allowed) {
                (Some(message), false) if *applies => add(lint, message.clone(), at.clone()),
                (None, true) if *applies => add(
                    "allow",
                    format!("`{name}` does not do what `allow {lint}` excuses, so the allow is stale: remove it"),
                    at.clone(),
                ),
                (_, true) if !*applies => add(
                    "allow",
                    format!("the `{lint}` lint does not apply to `{name}` (see [kernel] in anvil.toml), so its `allow {lint}` is stale: remove it"),
                    at.clone(),
                ),
                _ => {}
            }
        }
    };
    let mut done = HashSet::new();
    for (id, f) in program.funcs.iter().enumerate() {
        // The file's own functions, each once (a generic's instances share its place), not
        // externs and not function literals, which have no allows of their own.
        if f.module != 0 || f.external.is_some() || f.captures.is_some() || !done.insert(f.span.start) {
            continue;
        }
        let name = f.name.split('[').next().unwrap_or(&f.name).to_string();
        let (l, c) = src.line_col(f.span.start);
        let allows: Vec<String> = f.allows.iter().map(|(l, _)| l.clone()).collect();
        let recursion = anvil_front::ir::cycle_through(&callees, id).map(|chain| {
            let names: Vec<&str> =
                chain.iter().map(|g| program.funcs[*g].name.split('[').next().unwrap_or("")).collect();
            format!(
                "`{name}` calls itself ({}), and a kernel's stacks are small and fixed: write it as a loop, \
                 or write `allow recursion \"why\"` before it",
                names.join(" -> ")
            )
        });
        let float = anvil_front::ir::func_uses_floats(f).then(|| {
            format!(
                "`{name}` uses f64, and a kernel module is built with no floating point \
                 (-mgeneral-regs-only): use i64, fixed-point if it must, or write `allow float \"why\"` before it"
            )
        });
        let hardware = anvil_front::ir::raw_intrinsic(f).map(|op| {
            format!(
                "`{name}` calls `{op}`, and only the files of [kernel] hardware may use raw memory, atomics \
                 and ports: move it to one, reach the memory through a layout, or write `allow hardware \"why\"` \
                 before it"
            )
        });
        let verdicts = [("recursion", kernel, recursion), ("float", kernel, float), ("hardware", walled, hardware)];
        judge(&name, &allows, format!("{l}:{c}"), &verdicts);
    }
    // `allocating` and `unbounded` read the declarations: noalloc and steps are promises of the
    // signature.
    let Ok(ast) = anvil_front::parse(src) else { return };
    for item in &ast.items {
        let Item::Fn(f) = item else { continue };
        if f.external.is_some() {
            continue;
        }
        let name = match &f.receiver {
            Some(r) => format!("{}.{}", r.ty.name, f.name.name),
            None => f.name.name.clone(),
        };
        let entry = f.public || f.export.is_some();
        let fires = (entry && f.noalloc.is_none()).then(|| {
            format!(
                "`{name}` is {} and does not promise noalloc, and a kernel module's entry points run where \
                 allocation must not happen: add `noalloc` after its signature (the checker then holds it \
                 to that), or write `allow allocating \"why\"` before it",
                if f.public { "pub" } else { "exported" }
            )
        });
        let unbounded = (entry && f.steps.is_none()).then(|| {
            format!(
                "`{name}` is {} and has no `steps` bound, and a kernel module's entry points must finish in \
                 bounded work: add `steps EXPR` after its signature (verify holds it to that on generated \
                 arguments and on every call its tests make), or write `allow unbounded \"why\"` before it",
                if f.public { "pub" } else { "exported" }
            )
        });
        let allows: Vec<String> = f.allows.iter().map(|a| a.lint.name.clone()).collect();
        let (l, c) = src.line_col(f.name.span.start);
        let verdicts = [("allocating", kernel && entry, fires), ("unbounded", kernel && entry, unbounded)];
        judge(&name, &allows, format!("{l}:{c}"), &verdicts);
    }
}

fn allows(list: &[(String, String)], lint: &str) -> bool {
    list.iter().any(|(l, _)| l == lint)
}

/// The `untested` lint over the whole project: a function counts as tested when a test or a
/// golden-checked main of any project file runs it, so a module is covered by its importers.
fn untested(coverage: &[Coverage], files: &mut [Value], seen: &mut Vec<Seen>) {
    let ran: HashSet<&Key> = coverage.iter().flat_map(|c| &c.ran).collect();
    for c in coverage {
        let mut names = Vec::new();
        for Own { name, key, at, allows_untested: allowed, .. } in &c.own {
            let mut add = |check: &str, message: String| {
                seen.push(Seen { file: c.file.clone(), check: check.into(), message, at: at.clone() });
            };
            match (ran.contains(key), allowed) {
                (false, false) => {
                    names.push(name.clone());
                    add("untested", format!("`{name}` never runs in a test or a golden-checked main; test it, or write `allow untested \"why\"` before it"));
                }
                (true, true) => add(
                    "allow",
                    format!(
                        "`{name}` runs in a test or a golden-checked main, so its `allow untested` is stale: remove it"
                    ),
                ),
                _ => {}
            }
        }
        if let Some(v) = files.iter_mut().find(|v| v["file"] == c.file.as_str()) {
            v["untested"] = json!(names);
        }
    }
}

/// The `unreached` lint over the whole project: a branch of a function that runs, which no test
/// or golden-checked main of any project file takes. A function that never runs is `untested`
/// instead, so its branches are not reported twice.
fn unreached(coverage: &[Coverage], files: &mut [Value], seen: &mut Vec<Seen>) {
    let ran: HashSet<&Key> = coverage.iter().flat_map(|c| &c.ran).collect();
    let reached: HashSet<&Key> = coverage.iter().flat_map(|c| &c.reached).collect();
    for c in coverage {
        let mut list = Vec::new();
        for f in c.own.iter().filter(|f| ran.contains(&f.key) && !f.helper) {
            let missed: Vec<&Site> =
                c.branches.iter().filter(|b| b.owner == f.key && !reached.contains(&b.key)).collect();
            if f.allows_unreached {
                if missed.is_empty() {
                    let message = format!(
                        "every branch of `{}` runs in a test or a golden-checked main, so its `allow unreached` is stale: remove it",
                        f.name
                    );
                    seen.push(Seen { file: c.file.clone(), check: "allow".into(), message, at: f.at.clone() });
                }
                continue;
            }
            for b in missed {
                let message = format!(
                    "{} in `{}` never runs in a test or a golden-checked main; take it in a test, end it in panic(\"why\") if it must not run, or write `allow unreached \"why\"` before the function",
                    b.what, f.name
                );
                seen.push(Seen { file: c.file.clone(), check: "unreached".into(), message, at: b.at.clone() });
                list.push(json!({ "function": f.name, "at": b.at, "branch": b.what }));
            }
        }
        if let Some(v) = files.iter_mut().find(|v| v["file"] == c.file.as_str()) {
            let total = c.branches.len();
            let taken = c.branches.iter().filter(|b| reached.contains(&b.key)).count();
            v["unreached"] = json!(list);
            v["branches"] = json!({ "total": total, "taken": taken });
        }
    }
}

/// Every project file's public API against its approved one. A change that breaks its users
/// names the project files whose programs include the file.
/// Whether `file` is a test kit (`testkit.anv`, `testkit_board.anv`): helpers its tests share. What
/// it makes `pub` is for them, not an API to document and approve.
fn is_test_kit(file: &str) -> bool {
    let name = file.rsplit('/').next().unwrap_or(file);
    name == "testkit.anv" || name.starts_with("testkit_")
}

fn api_findings(project: &Project, coverage: &[Coverage], files: &mut [Value], seen: &mut Vec<Seen>) {
    for f in project.files.iter().filter(|f| !is_test_kit(f)) {
        let c = match crate::api::check(project, f) {
            Ok(c) => c,
            // A file that does not parse is already a finding of its own.
            Err(_) => continue,
        };
        let mut add =
            |message: String| seen.push(Seen { file: f.clone(), check: "api".into(), message, at: String::new() });
        match c.status {
            "missing" => add(format!(
                "{f} has pub items but no approved API; check it with `anvil api {f}`, then `anvil api approve {f}`"
            )),
            "differs" => {
                let users: Vec<&str> = coverage
                    .iter()
                    .filter(|u| u.file != *f && u.modules.iter().any(|m| m == f))
                    .map(|u| u.file.as_str())
                    .collect();
                for ch in &c.changes {
                    let effect = match (ch.breaking(), users.is_empty()) {
                        _ if ch.kind == "promised" => "; the files that use it need no change".into(),
                        (false, _) => String::new(),
                        (true, true) => "; it breaks the files that use it (none in this project)".into(),
                        (true, false) => format!("; it breaks the files that use it: {}", users.join(", ")),
                    };
                    add(format!("the public API {}{effect}; if that is meant, `anvil api approve {f}`", ch.text));
                }
            }
            _ => {}
        }
        if let Some(v) = files.iter_mut().find(|v| v["file"] == f.as_str()) {
            v["api"] = json!(c.status);
        }
    }
}

fn mark_ran(ran: &mut [bool], reached: &mut [bool], counts: &Counts) {
    for (r, f) in ran.iter_mut().zip(&counts.funcs) {
        *r |= f.calls > 0;
    }
    for (r, n) in reached.iter_mut().zip(&counts.branches) {
        *r |= *n > 0;
    }
}

struct Verified {
    project: Project,
    files: Vec<Value>,
    open: Vec<Value>,
    json: Value,
    passed: bool,
}

/// What verifying one file found.
type FileVerified = (Value, Option<Coverage>, Vec<Seen>);

/// Verifies every file of the project, side by side, each result in the project's order. One at a
/// time when a file has C functions, which may not expect threads.
fn verify_files(project: &Project, native: bool, max_steps: Option<u64>, approve_usage: bool) -> Vec<FileVerified> {
    let has_c =
        project.files.iter().any(|f| std::fs::read_to_string(project.root.join(f)).is_ok_and(|t| t.contains("extern")));
    let wanted = std::env::var("ANVIL_THREADS").ok().and_then(|v| v.parse::<usize>().ok());
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let threads = if has_c { 1 } else { wanted.unwrap_or(cores).clamp(1, 8).min(project.files.len().max(1)) };
    let next = std::sync::atomic::AtomicUsize::new(0);
    let done: std::sync::Mutex<Vec<Option<FileVerified>>> =
        std::sync::Mutex::new(project.files.iter().map(|_| None).collect());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let k = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(f) = project.files.get(k) else { break };
                let mut seen = Vec::new();
                let (v, c) = verify_file(project, f, native, max_steps, approve_usage, &mut seen);
                done.lock().expect("a file's worker crashed")[k] = Some((v, c, seen));
            });
        }
    });
    done.into_inner().expect("a file's worker crashed").into_iter().map(|r| r.expect("every file ran")).collect()
}

fn run_verify(root: &Path, native: bool, max_steps: Option<u64>, approve_usage: bool) -> Result<Verified, String> {
    let project = Project::discover(root)?;
    let mut seen = Vec::new();
    let mut coverage = Vec::new();
    let mut files: Vec<Value> = Vec::new();
    for (v, c, s) in verify_files(&project, native, max_steps, approve_usage) {
        files.push(v);
        coverage.extend(c);
        seen.extend(s);
    }
    // A test that stops early leaves what it would have run looking unrun: fix the tests first.
    let judged = !files.iter().any(|f| f["tests_failed"].as_i64().unwrap_or(0) > 0);
    if judged {
        untested(&coverage, &mut files, &mut seen);
        unreached(&coverage, &mut files, &mut seen);
    }
    api_findings(&project, &coverage, &mut files, &mut seen);
    // Each sealed function hides its use of hardware from its callers: listed, to be read.
    let mut sealed = Vec::new();
    for f in &project.files {
        for (at, name) in summarize(&project, f).map(|s| s.sealed).unwrap_or_default() {
            sealed.push(json!({ "file": f, "at": at, "function": name }));
        }
    }
    for message in golden::orphans(&project) {
        seen.push(Seen { file: project.golden_dir.clone(), check: "golden".into(), message, at: String::new() });
    }
    let mut record = Record::open(&project.root)?;
    let now = anvil_record::now_utc();
    // What this run could not judge stays as it was: a file that does not compile ran nothing, and
    // with a test failing, coverage was not judged.
    let broken: HashSet<String> = files
        .iter()
        .filter(|f| f["errors"].as_u64().is_some_and(|n| n > 0))
        .filter_map(|f| f["file"].as_str().map(String::from))
        .collect();
    let compile_check = |check: &str| check.len() == 5 && check.starts_with('E');
    let keep = |file: &str, check: &str| {
        (broken.contains(file) && !compile_check(check)) || (!judged && matches!(check, "untested" | "unreached"))
    };
    let sync = record.sync_keeping(&seen, &now, &keep)?;
    // Each file with nothing wrong is kept as it is now, to time later changes against.
    for f in &project.files {
        if !broken.contains(f) && !seen.iter().any(|s| s.file == *f) {
            if let Ok(text) = std::fs::read_to_string(project.root.join(f)) {
                record.set_verified(f, &text, &now)?;
            }
        }
    }
    let run = record.add_run(&now, files.len(), native, seen.len(), &sync)?;
    let open = record.findings(true)?;
    let json = json!({
        "ok": seen.is_empty(), "project": project.name, "native": native, "run": run, "files": files,
        "coverage_judged": judged, "sealed": sealed,
        "findings": { "open": open.len(), "opened": sync.opened, "resolved": sync.resolved },
        "open": open, "record": record.path().display().to_string(),
    });
    Ok(Verified { project, files, passed: seen.is_empty(), open, json })
}

pub fn verify(root: &Path, native: bool, max_steps: Option<u64>, approve_usage: bool) -> Report {
    let v = try_or_usage!(run_verify(root, native, max_steps, approve_usage));
    let mut text = String::new();
    // What --approve-usage approved, before what is still open (round sixteen's routes ran verify,
    // usage, usage approve and verify again for each change they meant).
    for f in &v.files {
        if let Some(t) = f["usage_approved"].as_str() {
            text.push_str(t);
        }
    }
    for f in &v.open {
        text.push_str(&format!(
            "#{} {}{} [{}] {}\n",
            f["id"],
            f["file"].as_str().unwrap(),
            match f["at"].as_str().unwrap() {
                "" => String::new(),
                at => format!(":{at}"),
            },
            f["check"].as_str().unwrap(),
            f["message"].as_str().unwrap()
        ));
    }
    for s in v.json["sealed"].as_array().unwrap() {
        text.push_str(&format!(
            "sealed: {}:{} `{}` uses hw behind a signature that does not say so\n",
            s["file"].as_str().unwrap(),
            s["at"].as_str().unwrap(),
            s["function"].as_str().unwrap()
        ));
    }
    let o = &v.json["findings"];
    if v.json["coverage_judged"] == false {
        text.push_str("coverage is not judged while a test fails: `untested` and `unreached` wait for the tests\n");
    }
    text.push_str(&format!(
        "{}: {} file(s), {} open finding(s) ({} new, {} resolved)\n",
        v.project.name,
        v.files.len(),
        v.open.len(),
        o["opened"].as_array().unwrap().len(),
        o["resolved"].as_array().unwrap().len()
    ));
    if v.passed {
        ok(v.json, text)
    } else {
        failed(v.json, text)
    }
}

/// Runs verify, then writes `out/review.md`: the sheet a person reads before signing off.
pub fn review(root: &Path, native: bool, max_steps: Option<u64>) -> Report {
    let v = try_or_usage!(run_verify(root, native, max_steps, false));
    let record = try_or_usage!(Record::open(&v.project.root));
    let summary = try_or_usage!(record.summary());
    let mut md = format!(
        "# {}: review sheet\n\nGenerated {} by anvil {} ({}). Everything below was checked just now; \
         the boxes at the end are for the person signing off.\n\n## Summary\n\n",
        v.project.name,
        anvil_record::today_utc(),
        env!("CARGO_PKG_VERSION"),
        if native { "interpreter and native" } else { "interpreter only; add --native to check executables too" }
    );
    let count = |key: &str, val: &str| v.files.iter().filter(|f| f[key] == val).count();
    let tests: i64 = v.files.iter().filter_map(|f| f["tests"].as_i64()).sum();
    let failing: i64 = v.files.iter().filter_map(|f| f["tests_failed"].as_i64()).sum();
    let errors = v.files.iter().filter(|f| f["errors"].as_i64().unwrap_or(1) > 0).count();
    md.push_str(&format!("- {} file(s); {errors} with compile errors\n", v.files.len()));
    md.push_str(&format!("- {tests} test(s), {failing} failing\n"));
    md.push_str(&format!(
        "- goldens: {} match, {} missing, {} differ\n",
        count("golden", "ok"),
        count("golden", "missing"),
        count("golden", "differs")
    ));
    let branches = |key: &str| v.files.iter().filter_map(|f| f["branches"][key].as_u64()).sum::<u64>();
    md.push_str(&format!("- branches: {} of {} taken by a test or a golden\n", branches("taken"), branches("total")));
    md.push_str(&format!("- open findings: {}\n", v.open.len()));
    if let Some(c) = summary["current"].as_object() {
        md.push_str(&format!("- current milestone: {} {}\n", c["id"].as_str().unwrap(), c["title"].as_str().unwrap()));
    }
    md.push_str("\n## Open findings\n\n");
    if v.open.is_empty() {
        md.push_str("None.\n");
    }
    for f in &v.open {
        md.push_str(&format!(
            "- #{} `{}` {} [{}] {} (since {})\n",
            f["id"],
            f["file"].as_str().unwrap(),
            f["at"].as_str().unwrap(),
            f["check"].as_str().unwrap(),
            f["message"].as_str().unwrap(),
            f["first_seen"].as_str().unwrap()
        ));
    }
    let sealed = v.json["sealed"].as_array().unwrap();
    if !sealed.is_empty() {
        md.push_str(
            "\n## Sealed functions\n\nEach uses hardware (raw memory, atomics, I/O ports) behind a signature \
             that does not say so, so its callers do not declare hw: check that no argument can make it touch \
             what it should not.\n\n",
        );
        for s in sealed {
            md.push_str(&format!(
                "- `{}` at {}:{}\n",
                s["function"].as_str().unwrap(),
                s["file"].as_str().unwrap(),
                s["at"].as_str().unwrap()
            ));
        }
    }
    md.push_str("\n## Files\n");
    for f in &v.files {
        let name = f["file"].as_str().unwrap();
        md.push_str(&format!("\n### `{name}`\n\n"));
        match summarize(&v.project, name) {
            Ok(s) => {
                let golden = f["golden"].as_str().unwrap_or("not checked (compile errors)");
                md.push_str(&format!(
                    "- tests: {} ({} failing); golden: {golden}\n",
                    s.tests,
                    f["tests_failed"].as_i64().unwrap_or(0)
                ));
                for sig in &s.functions {
                    md.push_str(&format!("- `{sig}`\n"));
                }
            }
            Err(e) => md.push_str(&format!("- does not parse: {e}\n")),
        }
    }
    md.push_str("\n## Recent decisions\n\n");
    let decisions = try_or_usage!(record.decisions());
    if decisions.is_empty() {
        md.push_str("None recorded (`anvil record decide`).\n");
    }
    for d in decisions.iter().rev().take(10) {
        md.push_str(&format!(
            "- **{} · {}.** {}\n",
            d["date"].as_str().unwrap(),
            d["title"].as_str().unwrap(),
            d["body"].as_str().unwrap()
        ));
    }
    md.push_str(
        "\n## Sign-off\n\n- [ ] I read the open findings and agree with each\n- [ ] I read the output of every new or \
         changed golden\n- [ ] The decisions above match what I asked for\n\nSigned: ______________  Date: __________\n",
    );
    let path = v.project.root.join("out").join("review.md");
    if let Err(e) = std::fs::create_dir_all(path.parent().unwrap()).and_then(|_| std::fs::write(&path, &md)) {
        return Report::usage(format!("cannot write {}: {e}", path.display()));
    }
    let json = json!({ "ok": v.passed, "sheet": path.display().to_string(), "markdown": md, "verify": v.json });
    let text = format!("wrote {}\n{} open finding(s)\n", path.display(), v.open.len());
    if v.passed {
        ok(json, text)
    } else {
        failed(json, text)
    }
}

fn open_record(root: &Path) -> Result<(Project, Record), String> {
    let project = Project::discover(root)?;
    let record = Record::open(&project.root)?;
    Ok((project, record))
}

pub fn record_query(root: &Path, kind: Option<&str>, open_only: bool) -> Report {
    let (_, record) = try_or_usage!(open_record(root));
    let v = try_or_usage!(record.query(kind, open_only));
    let text = serde_json::to_string_pretty(&v).unwrap() + "\n";
    ok(v, text)
}

pub fn record_decide(root: &Path, title: &str, body: Option<&str>) -> Report {
    let (_, record) = try_or_usage!(open_record(root));
    let v = try_or_usage!(record.decide(&anvil_record::today_utc(), title, body.unwrap_or("")));
    ok(v.clone(), format!("decision #{} recorded\n", v["id"]))
}

pub fn record_status(root: &Path, milestone: &str, status: &str) -> Report {
    let (_, record) = try_or_usage!(open_record(root));
    let v = try_or_usage!(record.set_status(milestone, status, &anvil_record::now_utc()));
    ok(v, format!("{milestone} is now {status}\n"))
}

pub fn record_import_roadmap(root: &Path, file: Option<&str>) -> Report {
    let (project, mut record) = try_or_usage!(open_record(root));
    let path = match file {
        Some(f) => root.join(f),
        None => project.root.join("docs").join("ROADMAP.md"),
    };
    let text =
        try_or_usage!(std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display())));
    let v = try_or_usage!(record.import_roadmap(&text, &anvil_record::now_utc()));
    let current =
        v["current"].as_object().map(|c| format!("{} {}", c["id"].as_str().unwrap(), c["title"].as_str().unwrap()));
    let msg = format!(
        "imported {} milestone item(s) from {}; current: {}\n",
        v["milestones"],
        path.display(),
        current.unwrap_or_else(|| "none (all done)".into())
    );
    ok(v, msg)
}

pub fn record_export(root: &Path) -> Report {
    let (project, record) = try_or_usage!(open_record(root));
    let md = try_or_usage!(record.export_markdown(&project.name));
    ok(json!({ "ok": true, "markdown": md }), md)
}

/// What watch compares between passes: every file verify reads, with its modification time and
/// size (None when missing). A file added to or removed from the project changes the list itself.
fn snapshot(root: &Path) -> Vec<(std::path::PathBuf, Option<(std::time::SystemTime, u64)>)> {
    let paths = match Project::discover(root) {
        Ok(p) => {
            let mut paths = vec![p.root.join("anvil.toml")];
            for f in &p.files {
                paths.push(p.root.join(f));
                paths.push(golden::path(&p, f));
            }
            paths
        }
        Err(_) => vec![root.join("anvil.toml")],
    };
    paths
        .into_iter()
        .map(|p| {
            let stamp = std::fs::metadata(&p).ok().and_then(|m| Some((m.modified().ok()?, m.len())));
            (p, stamp)
        })
        .collect()
}

/// `verify`, then again after every change to anvil.toml, a project file or a golden, handing
/// each pass's report to `emit` with whether another pass will follow. Runs until stopped, or
/// for `runs` passes; the returned report is the last pass's verdict. CLI only (see `CLI_ONLY_COMMANDS`).
pub fn watch(
    root: &Path,
    native: bool,
    max_steps: Option<u64>,
    runs: Option<u64>,
    emit: &mut dyn FnMut(&Report, bool),
) -> Report {
    if runs == Some(0) {
        return Report::usage("--runs must be at least 1");
    }
    let mut done = 0;
    loop {
        let before = snapshot(root);
        let report = verify(root, native, max_steps, false);
        done += 1;
        let last = runs.is_some_and(|n| done >= n);
        emit(&report, !last);
        if last {
            let json = json!({ "ok": !report.failed, "runs": done });
            return if report.failed { failed(json, String::new()) } else { ok(json, String::new()) };
        }
        while snapshot(root) == before {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
}

/// Puts files in canonical layout: `file` (no project needed), or every file of the project.
/// With `check`, writes nothing and fails if any file is not formatted.
pub fn fmt(root: &Path, file: Option<&str>, check: bool) -> Report {
    let (base, files) = match file {
        Some(f) => (root.to_path_buf(), vec![f.to_string()]),
        None => {
            let project = try_or_usage!(Project::discover(root));
            (project.root.clone(), project.files.clone())
        }
    };
    let mut results = Vec::new();
    let mut errors = Vec::new();
    let mut text = String::new();
    for f in &files {
        let src = match load(&base, f) {
            Ok(s) => s,
            Err(r) => return r,
        };
        match anvil_front::fmt::format(&src) {
            Ok(formatted) => {
                let changed = formatted != src.text;
                if changed && !check {
                    if let Err(e) = std::fs::write(base.join(f), &formatted) {
                        return Report::usage(format!("cannot write {f}: {e}"));
                    }
                }
                if changed {
                    text.push_str(&format!("{} {f}\n", if check { "not formatted:" } else { "formatted" }));
                }
                results.push(json!({ "file": f, "changed": changed }));
            }
            Err(d) => {
                text.push_str(&anvil_front::diag::render(&src, &d));
                text.push('\n');
                errors.push(anvil_front::diag::to_json(&src, &d));
            }
        }
    }
    let changed = results.iter().filter(|r| r["changed"] == true).count();
    let verb = if check { "not formatted" } else { "changed" };
    text.push_str(&format!("{} file(s), {changed} {verb}, {} could not be formatted\n", files.len(), errors.len()));
    let passed = errors.is_empty() && !(check && changed > 0);
    let json = json!({ "ok": passed, "check": check, "files": results, "diagnostics": errors });
    if passed {
        ok(json, text)
    } else {
        failed(json, text)
    }
}
