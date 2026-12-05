//! `anvil hot`: where a compiled program's time goes. Builds the program as `build` does, runs it
//! with the runtime sampling where it is about every millisecond (ANVIL_SAMPLE), and names what
//! the samples landed in with the linker's symbols: the program's functions, and what the runtime does
//! for them. `profile` counts steps in the interpreter, exactly; this measures the real thing,
//! so its numbers differ from run to run and are never compared. Small functions are compiled into
//! their callers, so they show there. Built with its lines, each statement stores its line as it
//! starts, so a sample also names the line running then, inlined code included (round fourteen's
//! filler had one slow loop among several in one function). It also says which arrays the compiler
//! could not prove have one owner in a loop, since that keeps each round of the loop checking.

use crate::golden::{self, Input};
use crate::project::Project;
use crate::{ProgramInput, Report, EXIT_FAILED};
use anvil_front::ir::Program;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

/// What a runtime or C library function is doing, for someone who did not write it, and what can
/// be done about it.
const SYSTEM: (&str, &str) = ("the system: files, memory from the OS, waiting", "");
const LIBRARY: (&str, &str) = ("the C library", "");
const BYTES: (&str, &str) = (
    "copying and comparing bytes",
    "text and arrays being copied or compared; `anvil profile FILE` names where values are copied",
);
const COPYING: (&str, &str) = (
    "copying arrays and maps",
    "a write to something shared copies it first; `anvil profile FILE` names each copy and why",
);
const OBJECTS: (&str, &str) =
    ("making and freeing objects", "short-lived arrays and text; numbers in a flat array make none");
const MAPS: (&str, &str) = ("maps", "");
const SORTING: (&str, &str) = ("sorting", "");
const TEXT: (&str, &str) = ("text", "");
const PRINTING: (&str, &str) = ("printing", "");
const FILES: (&str, &str) = ("reading and writing files", "");

/// The group of a symbol that is not one of the program's functions. A runtime function one of
/// its files defines for another has the runtime's prefix, `anvil_rt_` (anvil_platform.h), and is
/// read without it: since v0.108 copying an array showed as the C library on Linux.
fn group_of(name: &str) -> (&'static str, &'static str) {
    let name = name.strip_prefix("anvil_rt_").unwrap_or(name);
    let starts = |prefixes: &[&str]| prefixes.iter().any(|p| name.starts_with(p));
    if matches!(
        name,
        "anvil_arr_unique" | "retain_elements" | "map_clone" | "deep_copy" | "slice_copy" | "anvil_arr_slice"
    ) {
        COPYING
    } else if starts(&["anvil_map_", "hash_", "table_", "key_before", "sort_positions", "sort_prefixed", "text_prefix"])
    {
        MAPS
    } else if starts(&[
        "pool_",
        "str_new",
        "str_from",
        "arr_init",
        "anvil_retain",
        "anvil_release",
        "anvil_arr_new",
        "anvil_fn_new",
        "anvil_arr_push_slot",
        "anvil_arr_reserve",
        "xmalloc",
        "malloc",
        "free",
        "realloc",
        "calloc",
        "_malloc",
        "_free",
        "_realloc",
        "_calloc",
        "_heap",
    ]) {
        OBJECTS
    } else if starts(&["anvil_arr_sorted", "merge_sort", "radix_sort", "sort_keys"]) {
        SORTING
    } else if starts(&[
        "anvil_print",
        "anvil_eprint",
        "fwrite",
        "_fwrite",
        "fputc",
        "_fputc",
        "_write",
        "fflush",
        "_fflush",
        "__stdio",
    ]) {
        PRINTING
    } else if starts(&["anvil_read", "anvil_write", "read_any", "fread", "_fread", "_read"]) {
        FILES
    } else if starts(&[
        "anvil_str",
        "anvil_bytes",
        "anvil_f64",
        "anvil_arr_join",
        "format_f64",
        "i64_digits",
        "find_at",
        "utf8_valid",
        "strtod",
        "snprintf",
    ]) {
        TEXT
    } else if starts(&[
        "mem",
        "__mem",
        "Mov",
        "Ymm",
        "Xmm",
        "mcmp",
        "__avx",
        "__sse",
        "_mem",
        "head_loop",
        "main_loop",
        "found",
    ]) {
        BYTES
    } else {
        LIBRARY
    }
}

/// The source name of a generated symbol (`anv12_name`), by its function's index.
fn program_function(program: &Program, symbol: &str) -> Option<String> {
    // The program's entry, where a C compiler may have put all of it.
    if symbol == "anvil_program" {
        return Some("main".to_string());
    }
    // The release backend's C puts its own number first: `F95_anv21_process`.
    let symbol = symbol.strip_prefix('F').and_then(|s| s.split_once('_')).map_or(symbol, |(_, name)| name);
    let rest = symbol.strip_prefix("anv")?;
    let digits = rest.find('_')?;
    let i: usize = rest[..digits].parse().ok()?;
    program.funcs.get(i).map(|f| f.name.clone())
}

/// Runs the program as tests do (writes stay in memory), sampling; returns the exit code.
/// Runs the program: its exit code and the processor time it was charged, in seconds.
fn run(exe: &Path, input: &Input, cwd: &Path, samples: &Path) -> Result<(i32, f64), String> {
    let mut child = Command::new(std::path::absolute(exe).map_err(|e| e.to_string())?)
        .args(&input.args)
        .current_dir(cwd)
        .env_clear()
        .envs(input.env.iter().map(|(k, v)| (k, v)))
        .env("ANVIL_FS", "memory")
        .env("ANVIL_SAMPLE", samples)
        // One worker, which runs on the main thread, so parallel_map's work is sampled.
        .env("ANVIL_THREADS", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    let mut pipe = child.stdin.take().expect("stdin is piped");
    let bytes = input.stdin.clone();
    let writer = std::thread::spawn(move || {
        // A program may exit without reading it all; that is not an error.
        let _ = pipe.write_all(&bytes);
    });
    let ended = crate::compare::wait_charged(&mut child).map_err(|e| format!("{}: {e}", exe.display()));
    let _ = writer.join();
    ended
}

/// Samples from the runtime's file: the address `anvil_program` had, then one per line, each an
/// address and the index of the line running then (-1 for none).
fn parse_samples(text: &str) -> Option<(u64, Vec<(u64, i64)>)> {
    let mut lines = text.lines();
    let base = u64::from_str_radix(lines.next()?, 16).ok()?;
    let samples = lines
        .map(|l| {
            let (at, line) = l.split_once(' ')?;
            Some((u64::from_str_radix(at, 16).ok()?, line.parse().ok()?))
        })
        .collect::<Option<Vec<_>>>()?;
    Some((base, samples))
}

/// The most lines `hot` lists.
const LINES_SHOWN: usize = 10;

/// The lines with the most samples, most first: where, the share of all samples, and the source.
fn line_rows(program: &Program, root: &Path, samples: &[(u64, i64)]) -> Vec<Value> {
    let mut counts: BTreeMap<usize, u64> = BTreeMap::new();
    for (_, line) in samples {
        if let Ok(i) = usize::try_from(*line) {
            *counts.entry(i).or_default() += 1;
        }
    }
    let total = samples.len().max(1) as f64;
    let mut rows: Vec<(usize, u64)> = counts.into_iter().filter(|(i, _)| *i < program.lines.len()).collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut sources: BTreeMap<String, Vec<String>> = BTreeMap::new();
    rows.iter()
        .take(LINES_SHOWN)
        .map(|(i, n)| {
            let at = &program.lines[*i];
            let (file, line) = at.rsplit_once(':').unwrap_or((at, "0"));
            let text = sources
                .entry(file.to_string())
                .or_insert_with(|| {
                    std::fs::read_to_string(root.join(file)).unwrap_or_default().lines().map(str::to_string).collect()
                })
                .get(line.parse::<usize>().unwrap_or(0).wrapping_sub(1))
                .map_or(String::new(), |t| t.trim().to_string());
            json!({ "at": at, "percent": (*n as f64 * 1000.0 / total).round() / 10.0, "text": text })
        })
        .collect()
}

/// One row per function of the program and per kind of runtime work, largest first.
fn rows(program: &Program, symbols: &[(u64, String)], base: u64, samples: &[u64]) -> Result<Vec<Value>, String> {
    let linked = symbols
        .iter()
        .find(|(_, n)| n == "anvil_program" || n == "_anvil_program")
        .ok_or("the linker's symbols do not name anvil_program")?
        .0;
    let last = symbols.last().map_or(0, |(a, _)| *a);
    // (what it is, hint), to (samples, samples per symbol).
    type Counts = BTreeMap<(String, String, &'static str), (u64, BTreeMap<String, u64>)>;
    let mut counts: Counts = BTreeMap::new();
    for s in samples {
        let at = (*s).wrapping_sub(base).wrapping_add(linked);
        let i = symbols.partition_point(|(a, _)| *a <= at);
        let found = (i > 0 && at <= last + (1 << 20)).then(|| symbols[i - 1].1.as_str());
        let (what, hint, kind, name) = match found {
            None => (SYSTEM.0.to_string(), SYSTEM.1.to_string(), "system", String::new()),
            Some(symbol) => match program_function(program, symbol) {
                Some(f) => (f, String::new(), "function", String::new()),
                None => {
                    let (g, h) = group_of(symbol);
                    (g.to_string(), h.to_string(), "runtime", symbol.to_string())
                }
            },
        };
        let e = counts.entry((what, hint, kind)).or_default();
        e.0 += 1;
        if !name.is_empty() {
            *e.1.entry(name).or_default() += 1;
        }
    }
    let total = samples.len().max(1) as f64;
    let percent = |n: u64| (n as f64 * 1000.0 / total).round() / 10.0;
    let mut out: Vec<(u64, Value)> = counts
        .into_iter()
        .map(|((what, hint, kind), (n, names))| {
            let mut names: Vec<(String, u64)> = names.into_iter().collect();
            names.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            let names: Vec<Value> =
                names.iter().take(4).map(|(s, c)| json!({ "symbol": s, "percent": percent(*c) })).collect();
            (n, json!({ "what": what, "kind": kind, "percent": percent(n), "symbols": names, "hint": hint }))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1["what"].as_str().cmp(&b.1["what"].as_str())));
    Ok(out.into_iter().map(|(_, v)| v).collect())
}

/// Where a compiled program's time goes.
pub fn hot(root: &Path, file: &str, input: &ProgramInput, release: bool) -> Report {
    if let Err(r) = crate::with_main(root, file) {
        return r;
    }
    // With its lines, so each sample says which line was running.
    let program = match crate::compile_lines(root, file) {
        Ok(program) => program,
        Err(r) => return r,
    };
    let run_input = if input.given() {
        let stdin = match input.file_bytes(root) {
            Ok(b) => b,
            Err(r) => return r,
        };
        Input { args: input.args.clone(), stdin: stdin.unwrap_or_default(), env: Vec::new(), at_most: None }
    } else {
        match Project::discover(root).map(|p| golden::read_input(&p, file)) {
            Ok(Ok(i)) => i,
            Ok(Err(e)) => return Report::error(e),
            Err(_) => Input::default(),
        }
    };
    let scratch = std::env::temp_dir().join(format!("anvil_hot_{}_{}", std::process::id(), crate::unique()));
    let result = (|| {
        std::fs::create_dir_all(&scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
        let exe = scratch.join(format!("program{}", std::env::consts::EXE_SUFFIX));
        let built = anvil_codegen::build_exe_with_symbols(&program, &exe, &scratch.join("work"), release)?;
        let sample_file = scratch.join("samples.txt");
        let started = std::time::Instant::now();
        let (code, charged) = run(&exe, &run_input, root, &sample_file)?;
        let ms = started.elapsed().as_millis() as u64;
        let cpu_ms = (charged * 1000.0).round() as u64;
        let text = std::fs::read_to_string(&sample_file).map_err(|e| format!("{file}: no samples: {e}"))?;
        let (base, samples) = parse_samples(&text).ok_or_else(|| format!("{file}: unreadable samples"))?;
        let at: Vec<u64> = samples.iter().map(|(a, _)| *a).collect();
        let table = rows(&program, &built.symbols, base, &at)?;
        let lines = line_rows(&program, root, &samples);
        // Each check's own line's share, which is what the check can cost at most: round sixteen's
        // route moved arrays out of a parameter for a function at 70% and gained nothing.
        let mut per_line: HashMap<&str, u64> = HashMap::new();
        for (_, line) in &samples {
            if let Some(at) = usize::try_from(*line).ok().and_then(|i| program.lines.get(i)) {
                *per_line.entry(at.as_str()).or_default() += 1;
            }
        }
        let line_share = |at: &str| {
            let line = at.rsplit_once(':').map_or(at, |(l, _)| l);
            (per_line.get(line).copied().unwrap_or(0) as f64 * 1000.0 / samples.len().max(1) as f64).round() / 10.0
        };
        let notes: Vec<Value> = built
            .notes
            .iter()
            .map(|n| {
                json!({
                    "function": n.function, "at": n.at, "local": n.local, "in_branch": n.branch,
                    "line_percent": line_share(&n.at),
                })
            })
            .collect();
        Ok::<_, String>(json!({
            "ok": true,
            "exit": code,
            "ms": ms,
            "cpu_ms": cpu_ms,
            "samples": samples.len(),
            "rows": table,
            "lines": lines,
            "unproved": notes
        }))
    })();
    let _ = std::fs::remove_dir_all(&scratch);
    let v = match result {
        Ok(v) => v,
        Err(e) => return Report::failed(json!({ "ok": false, "error": e }), format!("error: {e}\n"), EXIT_FAILED),
    };
    let mut text = format!(
        "{}: {} samples over a run of {} ms (starting and ending the process included), {} ms of it on a \
         processor (the rest it waited for one: a busy machine), exit code {}; time differs from run to run \
         (to time a change, `anvil compare` the old and the new)\n",
        file, v["samples"], v["ms"], v["cpu_ms"], v["exit"]
    );
    if v["samples"] == 0 {
        text.push_str(
            "its own work ended before the first sample, so most of that time was starting and ending the \
             process: give it a bigger input\n",
        );
    }
    for r in v["rows"].as_array().unwrap() {
        let names: Vec<String> = r["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| format!("{} {}%", s["symbol"].as_str().unwrap_or(""), s["percent"]))
            .collect();
        let detail = if names.is_empty() { String::new() } else { format!("  ({})", names.join(", ")) };
        text.push_str(&format!(
            "{:>5.1}%  {}{}\n",
            r["percent"].as_f64().unwrap_or(0.0),
            r["what"].as_str().unwrap_or(""),
            detail
        ));
        if let Some(h) = r["hint"].as_str().filter(|h| !h.is_empty()) {
            text.push_str(&format!("        {h}\n"));
        }
    }
    let lines = v["lines"].as_array().unwrap();
    if !lines.is_empty() {
        text.push_str(
            "\nBy line, the statement started last when the sample was taken (a call's time goes to the lines \
             it runs):\n",
        );
        for l in lines {
            text.push_str(&format!(
                "{:>5.1}%  {}  {}\n",
                l["percent"].as_f64().unwrap_or(0.0),
                l["at"].as_str().unwrap_or(""),
                l["text"].as_str().unwrap_or("")
            ));
        }
    }
    let unproved = v["unproved"].as_array().unwrap();
    if !unproved.is_empty() {
        // Each one's function's share of the time, so the ones worth a change come first.
        // A function's row is named by the function (`what`), not by symbols.
        let share = |function: &str| -> f64 {
            v["rows"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|r| r["kind"] == "function" && r["what"].as_str() == Some(function))
                .filter_map(|r| r["percent"].as_f64())
                .sum::<f64>()
                // An empty sum is -0.0.
                + 0.0
        };
        let mut listed: Vec<(&Value, f64, f64)> = unproved
            .iter()
            .map(|n| (n, n["line_percent"].as_f64().unwrap_or(0.0), share(n["function"].as_str().unwrap_or(""))))
            .collect();
        listed.sort_by(|a, b| (b.1, b.2).partial_cmp(&(a.1, a.2)).unwrap_or(std::cmp::Ordering::Equal));
        text.push_str(
            "\nArrays checked for a second owner on every round of a loop, by the share of the time on the line \
             of the check\n(the most it can cost) and of its function:\n",
        );
        let mut branches = false;
        for (n, line, pct) in listed {
            let in_branch = n["in_branch"].as_bool().unwrap_or(false);
            branches |= in_branch;
            text.push_str(&format!(
                "  {}  `{}` in {}: its line {line:.1}%, the function {pct:.1}%{}{}\n",
                n["at"].as_str().unwrap_or(""),
                n["local"].as_str().unwrap_or(""),
                n["function"].as_str().unwrap_or(""),
                if in_branch { ", written in a branch" } else { "" },
                if line < 5.0 { ", little to gain" } else { "" }
            ));
        }
        text.push_str("  An array made in the function, or returned new by a call, has one owner from the start;\n  a parameter or a copy of one does not until its first write, so write one element of it\n  before the loop (a write copies it only when it is shared).\n");
        if branches {
            text.push_str(
                "  A write in a branch only counts before the loop when it is not in a branch there either.\n",
            );
        }
    }
    Report::ok(v, text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn runtime_symbols_are_grouped_with_or_without_their_prefix() {
        for name in ["retain_elements", "anvil_rt_retain_elements"] {
            assert_eq!(super::group_of(name), super::COPYING, "{name}");
        }
        assert_eq!(super::group_of("anvil_rt_format_f64"), super::TEXT);
        assert_eq!(super::group_of("anvil_rt_xmalloc"), super::OBJECTS);
    }
}
