//! `anvil bench`: how a program's release build does against the same program written in Rust, C++,
//! Python and Java. Each `[[bench]]` in anvil.toml names an Anvil file; the other languages' versions
//! sit beside it with the same stem (`nbody.rs`, `nbody.cpp`, `nbody.py`, `nbody.java`, whose class is
//! `Main`). Every version is built as it ships (Anvil through C, Rust at opt-level 3, C++ at /O2 or
//! -O2), run once to check that it prints what the Anvil program prints, then timed in turn as
//! `compare` times: one fast processor at high priority, its core's other one kept idle, the time the
//! system charged. What is approved (golden/FILE.bench) is Anvil's time over each language's; a later
//! run that loses more ground than its runs move by fails, so a change that slows Anvil is seen.

use crate::compare::{self, fastest, median, noise_of, os, verdict, Idle};
use crate::golden::{self, Input};
use crate::project::{Bench, Project};
use crate::{Report, EXIT_FAILED};
use serde_json::{json, Map, Value};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// The languages Anvil is timed against: name and file extension.
pub const LANGS: [(&str, &str); 4] = [("rust", "rs"), ("c++", "cpp"), ("python", "py"), ("java", "java")];
const DEFAULT_ROUNDS: u64 = 3;
const DEFAULT_LIMIT: u64 = 600;
/// A run this long is timed once, its checking run counting: more would say nothing new, and
/// Python's runs take minutes.
const LONG: f64 = 10.0;
/// The least ground a language must gain on Anvil to fail a check, however steady the runs.
const TOLERANCE: f64 = 0.10;
/// The share of the machine other programs may keep working while a benchmark is timed before its
/// times are called into question, and approving them refused: with a fifth of the processors
/// busy elsewhere, runs here came out 1.6x as long and the ratios moved by a quarter.
const BUSY: f64 = 0.20;
/// How long the machine is watched, with nothing of this run's going, before each benchmark.
const WATCH: Duration = Duration::from_millis(300);

/// How one version runs: a program and the arguments it takes before the benchmark's own.
struct Runner {
    program: OsString,
    lead: Vec<OsString>,
}

/// What builds and runs one language here, found once per call.
enum Tool {
    Rust(PathBuf),
    Cxx,
    Python(PathBuf),
    Java { javac: PathBuf, java: PathBuf },
}

/// Whether `program --version` (or `-version`) runs.
fn answers(program: &Path, flag: &str) -> bool {
    Command::new(program).arg(flag).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// The tool for `lang`, or why there is none.
fn find_tool(lang: &str) -> Result<Tool, String> {
    match lang {
        "rust" => {
            let rustc = PathBuf::from(std::env::var("RUSTC").unwrap_or_else(|_| "rustc".into()));
            if answers(&rustc, "--version") {
                Ok(Tool::Rust(rustc))
            } else {
                Err(format!("{} does not run (install Rust, or set RUSTC)", rustc.display()))
            }
        }
        "c++" => anvil_codegen::link::cxx_compiler().map(|_| Tool::Cxx),
        "python" => {
            let tries: Vec<String> = match std::env::var("PYTHON") {
                Ok(p) => vec![p],
                // Windows' `python3` may be a stub that opens the store, so `python` comes first there.
                Err(_) if cfg!(windows) => vec!["python".into(), "python3".into()],
                Err(_) => vec!["python3".into(), "python".into()],
            };
            tries
                .iter()
                .map(PathBuf::from)
                .find(|p| answers(p, "--version"))
                .map(Tool::Python)
                .ok_or_else(|| format!("none of {} runs (install Python 3, or set PYTHON)", tries.join(", ")))
        }
        "java" => {
            let (javac, java) = match std::env::var("JAVA_HOME") {
                Ok(home) => {
                    let bin = Path::new(&home).join("bin");
                    (bin.join(exe("javac")), bin.join(exe("java")))
                }
                Err(_) => (PathBuf::from("javac"), PathBuf::from("java")),
            };
            if answers(&javac, "-version") && answers(&java, "-version") {
                Ok(Tool::Java { javac, java })
            } else {
                Err(format!("{} does not run (install a JDK, or set JAVA_HOME)", javac.display()))
            }
        }
        _ => unreachable!("language {lang}"),
    }
}

/// Runs a compiler, which must succeed; its output is the error otherwise.
fn compile(mut cmd: Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| format!("cannot run the compiler for {what}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{what} did not compile ({}):\n{}{}",
            out.status,
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Builds the version of `source` in `lang` into `work`, as it ships.
fn build(tool: &Tool, source: &Path, work: &Path) -> Result<Runner, String> {
    std::fs::create_dir_all(work).map_err(|e| format!("cannot create {}: {e}", work.display()))?;
    let what = source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let plain = |p: PathBuf| Runner { program: p.into_os_string(), lead: Vec::new() };
    match tool {
        Tool::Rust(rustc) => {
            let out = work.join(exe("program"));
            let mut cmd = Command::new(rustc);
            cmd.current_dir(work)
                .args(["--edition", "2021", "-C", "opt-level=3", "-C", "codegen-units=1", "-o"])
                .arg(&out)
                .arg(source);
            compile(cmd, &what)?;
            Ok(plain(out))
        }
        Tool::Cxx => {
            let out = work.join(exe("program"));
            let (mut cmd, _) = anvil_codegen::link::cxx_compiler()?;
            cmd.current_dir(work);
            if cfg!(windows) {
                cmd.args(["/nologo", "/O2", "/EHsc", "/std:c++17", "/MT"])
                    .arg(source)
                    .arg(format!("/Fe:{}", out.display()));
            } else {
                cmd.args(["-O2", "-std=c++17", "-o"]).arg(&out).arg(source);
            }
            compile(cmd, &what)?;
            Ok(plain(out))
        }
        Tool::Python(python) => {
            let mut cmd = Command::new(python);
            // Compiled to check it, writing nothing (py_compile would leave __pycache__ beside it).
            cmd.args([
                "-B",
                "-c",
                "import sys; compile(open(sys.argv[1], encoding='utf-8').read(), sys.argv[1], 'exec')",
            ])
            .arg(source);
            compile(cmd, &what)?;
            Ok(Runner { program: python.clone().into_os_string(), lead: vec![source.as_os_str().to_owned()] })
        }
        Tool::Java { javac, java } => {
            let classes = work.join("classes");
            let mut cmd = Command::new(javac);
            cmd.arg("-d").arg(&classes).arg(source);
            compile(cmd, &what)?;
            if !classes.join("Main.class").is_file() {
                return Err(format!("{what} has no class `Main`: a Java version's program is `class Main`"));
            }
            // One processor: it runs on one, and the runtime sizes its threads to match.
            let lead = vec!["-XX:ActiveProcessorCount=1".into(), "-cp".into(), classes.into_os_string(), "Main".into()];
            Ok(Runner { program: java.clone().into_os_string(), lead })
        }
    }
}

/// One run: exit code, seconds charged, and whether it stayed on the processor.
fn run(
    r: &Runner,
    input: &Input,
    stdin: &Path,
    out: (Stdio, Stdio),
    place: Option<compare::Place>,
    limit: u64,
    name: &str,
) -> Result<(i32, f64, bool), String> {
    let mut command = Command::new(&r.program);
    command
        .args(&r.lead)
        .args(&input.args)
        .stdin(std::fs::File::open(stdin).map_err(|e| format!("cannot open the input: {e}"))?)
        .stdout(out.0)
        .stderr(out.1)
        .env("ANVIL_THREADS", "1");
    os::high_priority(&mut command);
    let mut child = command.spawn().map_err(|e| format!("cannot run the {name} version: {e}"))?;
    let pinned = place.is_some_and(|p| os::pin(&child, p.cpu));
    let started = Instant::now();
    loop {
        if let Some((code, seconds)) = os::ended(&mut child)? {
            return Ok((code, seconds, pinned));
        }
        if started.elapsed() > Duration::from_secs(limit) {
            os::stop(&mut child);
            return Err(format!("the {name} version ran past the limit of {limit} s; stopped it (--limit sets it)"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Output as compared: C++, Python and Java end lines with `\r\n` on Windows, which is not the program.
fn lines(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            continue;
        }
        out.push(b);
    }
    out
}

/// The first line where two outputs part, numbered from 1, with each side's text.
fn first_difference(a: &[u8], b: &[u8]) -> String {
    let (a, b) = (String::from_utf8_lossy(a), String::from_utf8_lossy(b));
    let (mut la, mut lb) = (a.lines(), b.lines());
    for n in 1.. {
        match (la.next(), lb.next()) {
            (Some(x), Some(y)) if x == y => continue,
            (x, y) => {
                return format!(
                    "line {n}: anvil printed {}, it printed {}",
                    x.map_or("nothing".to_string(), |x| format!("{x:?}")),
                    y.map_or("nothing".to_string(), |y| format!("{y:?}"))
                )
            }
        }
    }
    unreachable!()
}

fn approved_path(project: &Project, file: &str) -> PathBuf {
    project.root.join(&project.golden_dir).join(format!("{file}.bench"))
}

/// What one benchmark measured, and whether it holds against what was approved.
struct Measured {
    json: Value,
    text: String,
    ok: bool,
    /// Anvil's time over each language's, for those that ran.
    ratios: Vec<(&'static str, f64)>,
    /// Each language's verdict: whether Anvil was clearly faster, slower, or neither.
    verdicts: Vec<(&'static str, &'static str)>,
    /// The share of the machine other programs kept working just before the timing (`others_busy`).
    busy: Option<f64>,
}

/// Each benchmark and what measuring it gave.
type Results = Vec<(Bench, Result<Measured, String>)>;

struct Options {
    rounds: u64,
    limit: u64,
    quick: bool,
    /// The languages to time, and whether they were asked for by name (a missing tool then fails).
    langs: Vec<&'static str>,
    named: bool,
    tools: Vec<(&'static str, Result<Tool, String>)>,
    /// Approve even on a busy machine (`--busy`).
    busy_ok: bool,
}

fn measure_one(project: &Project, bench: &Bench, opt: &Options, scratch: &Path) -> Result<Measured, String> {
    let input = if opt.quick {
        let i = golden::read_input(project, &bench.file)?;
        if i.args.is_empty() && i.stdin.is_empty() {
            return Err(format!(
                "{} has no golden input to run quickly: `anvil golden add {} -- ARGS` gives it small arguments",
                bench.file, bench.file
            ));
        }
        i
    } else {
        Input { args: bench.args.clone(), stdin: Vec::new(), env: Vec::new(), at_most: None }
    };
    let stem = bench.file.strip_suffix(".anv").unwrap_or(&bench.file).to_string();
    let work = scratch.join(stem.replace('/', "_"));
    std::fs::create_dir_all(&work).map_err(|e| format!("cannot create {}: {e}", work.display()))?;
    // Anvil first, then each language with a version here and a tool to build it.
    let (_, program) = crate::with_main(&project.root, &bench.file)
        .map_err(|r| format!("{} does not build: {}", bench.file, r.stdout.lines().next().unwrap_or("").trim()))?;
    let anvil_exe = work.join(exe("anvil"));
    anvil_codegen::build_exe_release(&program, &anvil_exe, &work.join("anvil_work"))?;
    let mut sides: Vec<(&'static str, Runner)> =
        vec![("anvil", Runner { program: anvil_exe.into_os_string(), lead: Vec::new() })];
    let mut absent = Vec::new();
    let mut missing = Map::new();
    let mut ok = true;
    let mut text = format!("{} -- {}\n", bench.file, input.args.join(" "));
    for &(lang, ext) in LANGS.iter() {
        if !opt.langs.contains(&lang) {
            continue;
        }
        let version = project.root.join(format!("{stem}.{ext}"));
        if !version.is_file() {
            absent.push(lang);
            continue;
        }
        match &opt.tools.iter().find(|(l, _)| *l == lang).expect("every language probed").1 {
            Ok(tool) => sides.push((lang, build(tool, &version, &work.join(ext))?)),
            Err(why) => {
                missing.insert(lang.into(), json!(why));
                text.push_str(&format!("  {lang:<7} not run: {why}\n"));
                ok &= !opt.named;
            }
        }
    }
    let stdin = work.join("stdin");
    std::fs::write(&stdin, &input.stdin).map_err(|e| format!("cannot write the input: {e}"))?;
    let busy = compare::others_busy(WATCH);
    let place = os::place();
    let _idle = place.and_then(|p| p.sibling).map(Idle::on);
    let mut pinned = true;
    // The checking run of each: what it prints must be what Anvil prints, and it must succeed.
    let mut first = Vec::new();
    let mut printed: Vec<Vec<u8>> = Vec::new();
    for (lang, runner) in &sides {
        let out_path = work.join(format!("{}.stdout", lang.replace('+', "p")));
        let err_path = work.join(format!("{}.stderr", lang.replace('+', "p")));
        let out = std::fs::File::create(&out_path).map_err(|e| format!("cannot write the output: {e}"))?;
        let err = std::fs::File::create(&err_path).map_err(|e| format!("cannot write the output: {e}"))?;
        let (code, seconds, stayed) =
            run(runner, &input, &stdin, (Stdio::from(out), Stdio::from(err)), place, opt.limit, lang)?;
        pinned &= stayed;
        if code != 0 {
            let said = std::fs::read(&err_path).unwrap_or_default();
            let said = String::from_utf8_lossy(&said);
            return Err(format!(
                "the {lang} version of {} exited {code}{}",
                bench.file,
                said.lines().next().map(|l| format!(": {}", l.trim())).unwrap_or_default()
            ));
        }
        first.push(seconds);
        printed.push(lines(&std::fs::read(&out_path).map_err(|e| format!("cannot read the output: {e}"))?));
    }
    for (i, (lang, _)) in sides.iter().enumerate().skip(1) {
        if printed[i] != printed[0] {
            return Err(format!(
                "the {lang} version of {} prints something else: {}",
                bench.file,
                first_difference(&printed[0], &printed[i])
            ));
        }
    }
    let mut seconds: Vec<Vec<f64>> = vec![Vec::new(); sides.len()];
    for (i, s) in first.iter().enumerate() {
        if *s >= LONG {
            seconds[i].push(*s);
        }
    }
    for round in 0..opt.rounds as usize {
        // Each goes first as often as the others.
        for k in 0..sides.len() {
            let i = (k + round) % sides.len();
            if first[i] >= LONG {
                continue;
            }
            let (lang, runner) = &sides[i];
            let (code, time, stayed) =
                run(runner, &input, &stdin, (Stdio::null(), Stdio::null()), place, opt.limit, lang)?;
            pinned &= stayed;
            if code != 0 {
                return Err(format!("the {lang} version of {} exited 0 and then {code}", bench.file));
            }
            seconds[i].push(time);
        }
    }
    let approved: Option<Value> = std::fs::read_to_string(approved_path(project, &bench.file))
        .ok()
        .map(|t| serde_json::from_str(&t).map_err(|e| format!("{}.bench: {e}", bench.file)))
        .transpose()?;
    let approved_here = approved.as_ref().filter(|a| a["args"] == json!(bench.args));
    if !opt.quick {
        match &approved {
            None => text.push_str(&format!("  not approved yet: `anvil bench approve {}` keeps these\n", bench.file)),
            Some(_) if approved_here.is_none() => text.push_str(&format!(
                "  approved with other arguments: `anvil bench approve {}` keeps these\n",
                bench.file
            )),
            Some(_) => {}
        }
    }
    let anvil = &seconds[0];
    text.push_str(&format!("  {:<7} {:>8.3} s\n", "anvil", fastest(anvil)));
    let mut langs = Map::new();
    let mut ratios = Vec::new();
    let mut verdicts = Vec::new();
    for (i, (lang, _)) in sides.iter().enumerate().skip(1) {
        let theirs = &seconds[i];
        let noise = noise_of(anvil, theirs);
        let ratio = fastest(anvil) / fastest(theirs).max(os::TICK);
        let said = match verdict(anvil, theirs, noise) {
            Some("a") => "faster",
            Some(_) => "slower",
            None => "even",
        };
        ratios.push((*lang, ratio));
        verdicts.push((*lang, said));
        let mut entry = json!({
            "min": fastest(theirs), "median": median(theirs), "seconds": theirs,
            "ratio": ratio, "noise": noise, "anvil": said,
        });
        let shown = match said {
            "faster" => "anvil is faster",
            "slower" => "anvil is slower",
            _ => "no clear difference",
        };
        let mut line = format!(
            "  {lang:<7} {:>8.3} s  anvil takes {ratio:.2}x its time: {shown} (runs move {:.0}%)",
            fastest(theirs),
            noise * 100.0
        );
        if let (Some(a), false) = (approved_here, opt.quick) {
            if let Some(was) = a["ratios"][*lang].as_f64() {
                entry["approved"] = json!(was);
                let room = noise.max(TOLERANCE);
                if ratio > was * (1.0 + room) {
                    ok = false;
                    entry["change"] = json!("lost");
                    line.push_str(&format!("; LOST GROUND: approved {was:.2}x"));
                } else if ratio < was / (1.0 + room) {
                    entry["change"] = json!("gained");
                    line.push_str(&format!("; gained on the approved {was:.2}x (approve to keep it)"));
                }
            }
        }
        text.push_str(&line);
        text.push('\n');
        langs.insert(lang.to_string(), entry);
    }
    let json = json!({
        "file": bench.file,
        "args": input.args,
        "ok": ok,
        "anvil": { "min": fastest(anvil), "median": median(anvil), "seconds": anvil },
        "langs": langs,
        "no_version": absent,
        "not_run": missing,
        "pinned": pinned,
        "busy": busy,
    });
    Ok(Measured { json, text, ok, ratios, verdicts, busy })
}

/// Parses `--langs` into languages in the usual order; none given means all.
fn chosen_langs(langs: Option<&str>) -> Result<(Vec<&'static str>, bool), Report> {
    let Some(list) = langs else { return Ok((LANGS.iter().map(|(l, _)| *l).collect(), false)) };
    let names: Vec<&str> = list.split(',').map(str::trim).filter(|s| !s.is_empty()).collect();
    for n in &names {
        if !LANGS.iter().any(|(l, _)| l == n) {
            let all: Vec<&str> = LANGS.iter().map(|(l, _)| *l).collect();
            return Err(Report::usage(format!("--langs: no language `{n}`; the languages are {}", all.join(", "))));
        }
    }
    Ok((LANGS.iter().map(|(l, _)| *l).filter(|l| names.contains(l)).collect(), true))
}

#[allow(clippy::too_many_arguments)]
fn measure_all(
    root: &Path,
    file: Option<&str>,
    quick: bool,
    rounds: Option<u64>,
    langs: Option<&str>,
    limit: Option<u64>,
    approving: bool,
    busy_ok: bool,
) -> Result<(Project, Results, Options), Report> {
    let project = Project::discover(root).map_err(Report::usage)?;
    if project.benches.is_empty() {
        return Err(Report::usage(format!(
            "{} has no [[bench]]: add one per program to time, e.g.\n[[bench]]\nfile = \"bench/nbody.anv\"\nargs = [\"5000000\"]",
            crate::project::FILE
        )));
    }
    let benches: Vec<Bench> = match file {
        None => project.benches.clone(),
        Some(f) => {
            let f = project.relative(root, f).map_err(Report::usage)?;
            match project.benches.iter().find(|b| b.file == f) {
                Some(b) => vec![b.clone()],
                None => {
                    let all: Vec<&str> = project.benches.iter().map(|b| b.file.as_str()).collect();
                    return Err(Report::usage(format!("{f} is no [[bench]]; they are {}", all.join(", "))));
                }
            }
        }
    };
    let rounds = rounds.unwrap_or(DEFAULT_ROUNDS);
    if rounds < 3 {
        return Err(Report::usage("--rounds must be at least 3: fewer cannot tell a difference from noise"));
    }
    let limit = limit.unwrap_or(DEFAULT_LIMIT);
    if limit == 0 {
        return Err(Report::usage("--limit must be at least 1 second"));
    }
    let (langs, named) = chosen_langs(langs)?;
    // Approving on a busy machine would store its noise: say so before timing anything.
    if approving && !busy_ok {
        if let Some(b) = compare::others_busy(WATCH).filter(|b| *b > BUSY) {
            return Err(Report::failed(
                json!({ "ok": false, "busy": b, "busy_note": busy_note(b, true), "approved": [] }),
                format!("{}\nnothing approved\n", busy_note(b, true)),
                EXIT_FAILED,
            ));
        }
    }
    let tools = langs.iter().map(|l| (*l, find_tool(l))).collect();
    let opt = Options { rounds, limit, quick, langs, named, tools, busy_ok };
    let scratch = std::env::temp_dir().join(format!("anvil_bench_{}_{}", std::process::id(), crate::unique()));
    let mut out = Vec::new();
    for b in benches {
        let m = measure_one(&project, &b, &opt, &scratch);
        out.push((b, m));
    }
    let _ = std::fs::remove_dir_all(&scratch);
    Ok((project, out, opt))
}

/// Anvil's standing against each language over the benchmarks measured: the geometric mean of its
/// time over theirs, and how often it was clearly faster or slower.
fn summary(measured: &[&Measured], langs: &[&'static str]) -> (Value, String) {
    let mut v = Map::new();
    let mut text = String::new();
    for lang in langs {
        let rs: Vec<f64> =
            measured.iter().filter_map(|m| m.ratios.iter().find(|(l, _)| l == lang).map(|r| r.1)).collect();
        if rs.is_empty() {
            continue;
        }
        let said: Vec<&str> =
            measured.iter().filter_map(|m| m.verdicts.iter().find(|(l, _)| l == lang).map(|r| r.1)).collect();
        let mean = (rs.iter().map(|r| r.ln()).sum::<f64>() / rs.len() as f64).exp();
        let count = |w: &str| said.iter().filter(|s| **s == w).count();
        v.insert(
            lang.to_string(),
            json!({ "mean_ratio": mean, "faster": count("faster"), "slower": count("slower"), "even": count("even"), "of": rs.len() }),
        );
        text.push_str(&format!(
            "against {lang}: anvil takes {mean:.2}x its time (geometric mean); faster on {}, slower on {}, even on {} of {}\n",
            count("faster"),
            count("slower"),
            count("even"),
            rs.len()
        ));
    }
    (Value::Object(v), text)
}

/// Times every benchmark (or one) against the other languages' versions; with `quick`, under the
/// golden input, only to check that every version prints the same.
pub fn bench(
    root: &Path,
    file: Option<&str>,
    quick: bool,
    rounds: Option<u64>,
    langs: Option<&str>,
    limit: Option<u64>,
) -> Report {
    let (_, results, opt) = match measure_all(root, file, quick, rounds, langs, limit, false, false) {
        Ok(r) => r,
        Err(r) => return r,
    };
    finish(results, &opt, None)
}

/// What other programs kept the machine doing, and what it means for the times (or an approval).
fn busy_note(busy: f64, approving: bool) -> String {
    let said = format!("the machine was busy: other programs kept {:.0}% of its processors working", busy * 100.0);
    if approving {
        format!("{said}, so times taken now would store their noise; approve when it is quieter, or with --busy to approve anyway")
    } else {
        format!("{said} just before timing, so these times may mislead")
    }
}

/// Times as `bench` does, then stores Anvil's time over each language's as approved; not on a
/// busy machine unless `busy_ok`.
pub fn bench_approve(
    root: &Path,
    file: Option<&str>,
    rounds: Option<u64>,
    limit: Option<u64>,
    busy_ok: bool,
) -> Report {
    let (project, results, opt) = match measure_all(root, file, false, rounds, None, limit, true, busy_ok) {
        Ok(r) => r,
        Err(r) => return r,
    };
    finish(results, &opt, Some(&project))
}

fn finish(results: Results, opt: &Options, approve: Option<&Project>) -> Report {
    let mut text = String::new();
    let mut all = Vec::new();
    let mut ok = true;
    let mut measured = Vec::new();
    for (b, r) in &results {
        match r {
            Ok(m) => {
                text.push_str(&m.text);
                ok &= m.ok || approve.is_some();
                all.push(m.json.clone());
                measured.push(m);
            }
            Err(e) => {
                ok = false;
                text.push_str(&format!("{}: {e}\n", b.file));
                all.push(json!({ "file": b.file, "ok": false, "error": e }));
            }
        }
    }
    let (summary, said) = summary(&measured, &opt.langs);
    if !measured.is_empty() {
        text.push_str(&said);
    }
    let busiest =
        measured.iter().filter_map(|m| m.busy).fold(None, |a: Option<f64>, b| Some(a.map_or(b, |a| a.max(b))));
    let busy = busiest.filter(|b| *b > BUSY);
    if let Some(b) = busy {
        text.push_str(&busy_note(b, approve.is_some() && !opt.busy_ok));
        text.push('\n');
    }
    let mut approved = Vec::new();
    if approve.is_some() && busy.is_some() && !opt.busy_ok {
        ok = false;
        text.push_str("nothing approved\n");
    } else if let (Some(project), true) = (approve, ok) {
        for ((b, _), m) in results.iter().zip(all.iter()) {
            let ratios: Map<String, Value> = m["langs"]
                .as_object()
                .map(|l| l.iter().map(|(k, v)| (k.clone(), v["ratio"].clone())).collect())
                .unwrap_or_default();
            let path = approved_path(project, &b.file);
            let body = serde_json::to_string_pretty(&json!({ "args": b.args, "ratios": ratios })).unwrap() + "\n";
            if let Some(dir) = path.parent() {
                if let Err(e) = std::fs::create_dir_all(dir) {
                    return Report::error(format!("cannot create {}: {e}", dir.display()));
                }
            }
            if let Err(e) = std::fs::write(&path, body) {
                return Report::error(format!("cannot write {}: {e}", path.display()));
            }
            approved.push(format!("{}/{}.bench", project.golden_dir, b.file));
        }
        text.push_str(&format!("approved: {}\n", approved.join(", ")));
    } else if approve.is_some() {
        text.push_str("nothing approved: every benchmark must build, run and print what the Anvil version prints\n");
    }
    let pinned = all.iter().all(|m| m["pinned"].as_bool().unwrap_or(true));
    text.push_str(&format!(
        "{} of the time charged to each, {}\n",
        if opt.quick {
            "quick runs under each golden input, to check every version prints the same (runs this short say little): best"
                .to_string()
        } else {
            format!("best of {} rounds", opt.rounds)
        },
        if pinned {
            format!("on one fast processor {}", os::PRIORITY)
        } else {
            "NOT kept to one processor, so it may mislead".to_string()
        }
    ));
    let v = json!({
        "ok": ok,
        "quick": opt.quick,
        "rounds": opt.rounds,
        "benches": all,
        "summary": summary,
        "approved": approved,
        "busy": busiest,
        "busy_note": busy.map(|b| busy_note(b, approve.is_some() && !opt.busy_ok)),
    });
    if ok {
        Report::ok(v, text)
    } else {
        Report::failed(v, text, EXIT_FAILED)
    }
}

#[cfg(test)]
mod tests {
    use super::{chosen_langs, first_difference, lines};

    #[test]
    fn line_ends_compare_alike() {
        assert_eq!(lines(b"a\r\nb\r\n"), b"a\nb\n");
        assert_eq!(lines(b"a\rb\n"), b"a\rb\n");
        assert_eq!(lines(b"x\r"), b"x\r");
    }

    #[test]
    fn the_first_difference_is_named() {
        assert_eq!(first_difference(b"1\n2\n", b"1\n3\n"), "line 2: anvil printed \"2\", it printed \"3\"");
        assert_eq!(first_difference(b"1\n", b"1\n2\n"), "line 2: anvil printed nothing, it printed \"2\"");
    }

    #[test]
    fn languages_are_chosen_in_order() {
        assert_eq!(chosen_langs(None).ok().unwrap(), (vec!["rust", "c++", "python", "java"], false));
        assert_eq!(chosen_langs(Some("java, rust")).ok().unwrap(), (vec!["rust", "java"], true));
        assert!(chosen_langs(Some("go")).is_err());
    }
}
