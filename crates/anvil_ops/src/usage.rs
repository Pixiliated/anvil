//! `anvil usage`: the steps, bytes allocated and bytes copied of each run of a file (main under
//! its golden's input, and each test) against the numbers approved in `golden/FILE.usage`. The
//! counts come from the interpreter, so they are the same on every machine: any growth is a
//! change someone should look at, and `verify` reports it. Less is reported too, so the gain can
//! be approved and kept.

use crate::golden::{self, Counts};
use crate::project::Project;
use crate::testing::Ran;
use crate::{Files, Report, EXIT_FAILED, EXIT_OK};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

/// What one run takes.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Usage {
    /// `main`, or `test "name"`.
    pub run: String,
    pub counts: [u64; 3],
    /// Where they went: each function's own counts, and a test's own body; empty when read from
    /// the approved file, which keeps only the totals.
    pub parts: Vec<(String, [u64; 3])>,
    /// A property test, whose inputs Anvil generates (unknown when read from the approved file).
    pub property: bool,
}

/// The line of an approved usage file that says which inputs its property tests were given.
const INPUTS: &str = "inputs: ";

/// The part of a test run that is the test's own body.
const TEST_BODY: &str = "the test's own body";

/// Each function's own counts in `funcs` (indexed by FuncId), where any, and what is left of
/// `total` as `rest` when that is something.
fn parts_of(names: &[String], funcs: &[(usize, [u64; 3])], total: [u64; 3], rest: &str) -> Vec<(String, [u64; 3])> {
    let mut out: Vec<(String, [u64; 3])> =
        funcs.iter().map(|(id, c)| (names.get(*id).cloned().unwrap_or_else(|| format!("#{id}")), *c)).collect();
    let left: [u64; 3] = std::array::from_fn(|k| total[k].saturating_sub(out.iter().map(|(_, c)| c[k]).sum::<u64>()));
    if left != [0; 3] {
        out.push((rest.to_string(), left));
    }
    out
}

fn golden_parts(names: &[String], c: &Counts) -> Vec<(String, [u64; 3])> {
    let funcs: Vec<(usize, [u64; 3])> = c
        .funcs
        .iter()
        .enumerate()
        .map(|(id, f)| (id, [f.self_steps, f.self_bytes, f.self_copied]))
        .filter(|(_, n)| *n != [0; 3])
        .collect();
    parts_of(names, &funcs, [c.steps, c.bytes, c.copied], "outside any function")
}

/// What `Usage::counts` holds, in order.
pub(crate) const UNITS: [&str; 3] = ["steps", "bytes", "copied"];
/// The index of `copied` in UNITS.
const COPIED: usize = 2;

/// The `anvil profile` command that runs `run` (as `measured` names runs) as usage measured it.
fn profile_command(file: &str, run: &str) -> Option<String> {
    if run == "main" {
        return Some(format!("anvil profile {file} --golden main"));
    }
    if let Some(case) = run.strip_prefix("main `").and_then(|r| r.strip_suffix('`')) {
        return Some(format!("anvil profile {file} --golden {case}"));
    }
    // A test's name is in quotes already, as the shell takes it.
    run.strip_prefix("test ").map(|name| format!("anvil profile {file} --test {name}"))
}

impl Usage {
    fn line(&self) -> String {
        let [s, b, c] = self.counts;
        format!("{}: {s} steps, {b} bytes, {c} copied", self.run)
    }

    fn parse(line: &str) -> Option<Usage> {
        let (run, rest) = line.rsplit_once(": ")?;
        let mut counts = [0; 3];
        let mut parts = rest.split(", ");
        for (c, unit) in counts.iter_mut().zip(UNITS) {
            let (n, u) = parts.next()?.split_once(' ')?;
            if u != unit {
                return None;
            }
            *c = n.parse().ok()?;
        }
        parts.next().is_none().then(|| Usage { run: run.to_string(), counts, parts: Vec::new(), property: false })
    }
}

/// The runs of a file that were measured, and those that exist but could not be (a failing test,
/// a main without a matching golden), which are left out of the comparison.
pub(crate) struct Measured {
    pub runs: Vec<Usage>,
    pub skipped: Vec<(String, String)>,
}

/// The runs measured from a file's tests and its golden run. `golden` is the golden check's
/// status and counts; `names` the program's functions, by FuncId.
pub(crate) fn measured(
    tests: &[Ran],
    golden: (&str, Option<&Counts>, &[(String, Counts)]),
    names: &[String],
    sources: &[(String, String)],
) -> Measured {
    let mut runs = Vec::new();
    let mut skipped = Vec::new();
    match golden {
        ("ok", Some(c), cases) => {
            runs.push(Usage {
                run: "main".into(),
                counts: [c.steps, c.bytes, c.copied],
                parts: golden_parts(names, c),
                property: false,
            });
            for (case, c) in cases {
                runs.push(Usage {
                    run: format!("main `{case}`"),
                    counts: [c.steps, c.bytes, c.copied],
                    parts: golden_parts(names, c),
                    property: false,
                });
            }
        }
        ("no_main", ..) => {}
        (status, ..) => skipped.push(("main".into(), format!("its golden check is {status}"))),
    }
    for t in tests {
        let run = format!("test \"{}\"", t.name);
        match &t.failure {
            None => {
                let mut parts = parts_of(names, &t.parts, t.usage, TEST_BODY);
                if let Some((_, h)) = sources.iter().find(|(n, _)| *n == t.name) {
                    parts.push((h.clone(), [0; 3]));
                }
                runs.push(Usage { run, counts: t.usage, parts, property: t.property })
            }
            Some(_) => skipped.push((run, "it fails".into())),
        }
    }
    Measured { runs, skipped }
}

/// One difference from the approved usage.
pub(crate) struct Change {
    /// `more`, `less`, `new`, `gone` or `renamed`.
    pub kind: &'static str,
    pub text: String,
    /// The run it is of.
    pub run: String,
    /// For `more`, how much it grew, in millionths of what was approved, so the biggest change
    /// of many can be named; 0 otherwise.
    pub grew: u64,
    /// For `more`, how much it grew, in its count's own unit; 0 otherwise. A run of 4 steps that
    /// takes 7 grew most by share, but round seventeen's 5504 more steps reading roads were the
    /// change that mattered.
    pub added: u64,
    /// For `more` and `less`, the approved count; 0 otherwise.
    pub old: u64,
    /// For `more` and `less`, which count (an index into UNITS).
    pub unit: Option<usize>,
    /// Where it changed, by part, when the approved run's parts were kept (`usage approve` keeps
    /// them in the record): the biggest moves first.
    pub moved: Vec<(String, i64)>,
}

impl Change {
    /// Whether it must be looked at: anything but less, or a count of a test whose own text
    /// changed since it was approved.
    pub fn regression(&self) -> bool {
        !matches!(self.kind, "less" | "test")
    }
}

/// The part that keeps a test's text, by its hash, beside where its counts went: a test edited
/// since approval measures another workload, so its counts are not compared as the program's.
const SOURCE_PART: &str = "the test's text, hashed: ";

/// Each test of `src` by name, with the hash of its text (FNV-1a, so it is the same everywhere).
pub(crate) fn test_sources(src: &anvil_front::span::SourceFile) -> Vec<(String, String)> {
    let Ok(ast) = anvil_front::parse(src) else { return Vec::new() };
    ast.items
        .iter()
        .filter_map(|i| match i {
            anvil_front::ast::Item::Test(t) => {
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                for b in src.slice(t.span).bytes() {
                    h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
                }
                Some((t.name.clone(), format!("{SOURCE_PART}{h:016x}")))
            }
            _ => None,
        })
        .collect()
}

/// The hash part of a run's parts, if it has one.
fn source_of(parts: &[(String, [u64; 3])]) -> Option<&str> {
    parts.iter().find(|(p, _)| p.starts_with(SOURCE_PART)).map(|(p, _)| p.as_str())
}

fn changes(approved: &[Usage], now: &Measured, inputs: u64) -> Vec<Change> {
    let mut out = Vec::new();
    // A property test approved with other inputs than Anvil now gives it can move with no change
    // to the program: said, so it is checked as that, though still approved by hand.
    let other_inputs = |u: &Usage| {
        if u.property && inputs < anvil_interp::INPUTS_VERSION {
            format!(
                "; its inputs are not those it was approved with (Anvil now generates others: inputs {inputs} \
                 -> {}), which can move its counts with no change here",
                anvil_interp::INPUTS_VERSION
            )
        } else {
            String::new()
        }
    };
    for u in &now.runs {
        let Some(a) = approved.iter().find(|a| a.run == u.run) else {
            out.push(Change {
                kind: "new",
                text: format!("{} is not approved yet", u.line()),
                run: u.run.clone(),
                grew: 0,
                added: 0,
                old: 0,
                unit: None,
                moved: Vec::new(),
            });
            continue;
        };
        for (k, ((old, new), unit)) in a.counts.iter().zip(&u.counts).zip(UNITS).enumerate() {
            if old == new {
                continue;
            }
            let (kind, sign, d) = if new > old { ("more", '+', new - old) } else { ("less", '-', old - new) };
            let pct = if *old == 0 { String::new() } else { format!(", {sign}{:.1}%", d as f64 * 100.0 / *old as f64) };
            let grew = if kind == "more" {
                (d as u128 * 1_000_000 / (*old).max(1) as u128).min(u64::MAX as u128) as u64
            } else {
                0
            };
            out.push(Change {
                kind,
                text: format!("{}: {old} -> {new} {unit} ({sign}{d}{pct}){}", u.run, other_inputs(u)),
                run: u.run.clone(),
                grew,
                added: if kind == "more" { d } else { 0 },
                old: *old,
                unit: Some(k),
                moved: Vec::new(),
            });
        }
    }
    for a in approved {
        let measured = now.runs.iter().any(|u| u.run == a.run);
        // Main not measured leaves its golden cases unmeasured too: they are not gone (round
        // seventeen's jobs had fifteen called so when one case's output differed).
        let skipped = now.skipped.iter().any(|(r, _)| *r == a.run || (r == "main" && a.run.starts_with("main `")));
        // A run gone and a new one with the same counts is one renamed (a test retitled, or
        // examples numbered anew): said as that, not as one lost and one added.
        let renamed = (!measured && !skipped)
            .then(|| {
                out.iter()
                    .position(|c| c.kind == "new" && now.runs.iter().any(|u| u.run == c.run && u.counts == a.counts))
            })
            .flatten();
        if let Some(i) = renamed {
            let to = out[i].run.clone();
            out[i] = Change {
                kind: "renamed",
                text: format!("{} is now {to}, with the same counts", a.run),
                run: to,
                grew: 0,
                added: 0,
                old: 0,
                unit: None,
                moved: Vec::new(),
            };
            continue;
        }
        if !measured && !skipped {
            out.push(Change {
                kind: "gone",
                text: format!("{}: approved, but it no longer runs", a.run),
                run: a.run.clone(),
                grew: 0,
                added: 0,
                old: 0,
                unit: None,
                moved: Vec::new(),
            });
        }
    }
    out
}

/// Whether a count grew by about as much in runs of every size, a cost each run pays once (round
/// eighteen's three new tally options: +3 steps in a run of 11, +56 in one of 1426, all of it
/// reading the arguments), or by about the same share, a cost that grows with the input: the
/// smallest and the largest run that grew, side by side, and what kind of growth they show. None
/// when fewer than two runs grew, or they are too alike in size to tell.
pub(crate) fn scaling(changes: &[Change], unit: usize) -> Option<(&'static str, String)> {
    let grew: Vec<&Change> = changes.iter().filter(|c| c.kind == "more" && c.unit == Some(unit) && c.old > 0).collect();
    let small = grew.iter().min_by_key(|c| c.old)?;
    let large = grew.iter().rev().max_by_key(|c| c.old)?;
    if large.old < small.old.saturating_mul(4) {
        return None;
    }
    let u = UNITS[unit];
    let share = |c: &Change| c.added as f64 / c.old as f64;
    let (s, l) = (share(small), share(large));
    let one = |c: &Change| format!("+{} ({:.1}%) in {}, a run of {} {u}", c.added, share(c) * 100.0, c.run, c.old);
    let both = format!("{}; {}", one(small), one(large));
    let (kind, text) = if l * 4.0 <= s {
        ("fixed", format!("{u} grew by about as much in small runs as in large ones ({both}): a cost each run pays once, not one that grows with the input"))
    } else if l >= s * 2.0 {
        ("faster", format!("{u} grew by a larger share in large runs than in small ones ({both}): a cost that grows faster than the input"))
    } else if l * 2.0 >= s {
        ("grows", format!("{u} grew by about the same share in small runs and large ones ({both}): a cost that grows with the input"))
    } else {
        ("mixed", format!("{u} grew in part by as much in every run and in part with its size ({both})"))
    };
    Some((kind, text))
}

pub(crate) fn path(project: &Project, file: &str) -> PathBuf {
    project.root.join(&project.golden_dir).join(format!("{file}.usage"))
}

pub(crate) fn approved(project: &Project, file: &str) -> Result<Option<Vec<Usage>>, String> {
    let p = path(project, file);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", p.display())),
    };
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if n == 0 && line.strip_prefix(INPUTS).is_some_and(|v| v.parse::<u64>().is_ok()) {
            continue;
        }
        match Usage::parse(line) {
            Some(u) => out.push(u),
            None => {
                return Err(format!(
                    "{}:{}: not a usage line (`RUN: N steps, N bytes, N copied`): {line}",
                    p.display(),
                    n + 1
                ))
            }
        }
    }
    Ok(Some(out))
}

/// A file's usage against its approved one: `none` (nothing runs, nothing approved), `ok`,
/// `less` (only less than approved), `missing` (runs, none approved) or `differs`.
pub(crate) struct Checked {
    pub file: String,
    pub measured: Measured,
    pub status: &'static str,
    pub changes: Vec<Change>,
}

/// Which inputs the approved file's property tests were given: its first line says, and a file
/// from before it did says nothing (1).
fn approved_inputs(project: &Project, file: &str) -> u64 {
    let text = std::fs::read_to_string(path(project, file)).unwrap_or_default();
    text.lines().next().and_then(|l| l.strip_prefix(INPUTS)).and_then(|v| v.parse().ok()).unwrap_or(1)
}

pub(crate) fn check(project: &Project, file: &str, measured: Measured) -> Result<Checked, String> {
    let (status, changes) = match approved(project, file)? {
        None if measured.runs.is_empty() => ("none", Vec::new()),
        None => ("missing", Vec::new()),
        Some(a) => {
            let mut c = changes(&a, &measured, approved_inputs(project, file));
            // Where each change happened, from the parts the approved runs kept in the record.
            let record = project
                .root
                .join(anvil_record::FILE)
                .is_file()
                .then(|| anvil_record::Record::open(&project.root).ok())
                .flatten();
            if let Some(r) = &record {
                locate(file, &mut c, &measured, r);
                // A test edited since approval: its counts moved with its own text.
                for ch in c.iter_mut().filter(|ch| ch.kind == "more" && ch.run.starts_with("test ")) {
                    let was = r.usage_parts(file, &ch.run).unwrap_or_default();
                    let now = measured.runs.iter().find(|u| u.run == ch.run).map(|u| u.parts.as_slice());
                    if let (Some(was), Some(now)) = (source_of(&was), now.and_then(source_of)) {
                        if was != now {
                            ch.kind = "test";
                        }
                    }
                }
            }
            let status = match (c.is_empty(), c.iter().any(Change::regression)) {
                (true, _) => "ok",
                (false, false) if c.iter().all(|ch| ch.kind == "less") => "less",
                (false, false) => "test",
                (false, true) => "differs",
            };
            (status, c)
        }
    };
    Ok(Checked { file: file.to_string(), measured, status, changes })
}

impl Checked {
    pub fn failed(&self) -> bool {
        matches!(self.status, "missing" | "differs")
    }

    pub fn to_json(&self) -> Value {
        let runs: Vec<Value> = self
            .measured
            .runs
            .iter()
            .map(|u| json!({ "run": u.run, "steps": u.counts[0], "bytes": u.counts[1], "copied": u.counts[2] }))
            .collect();
        let skipped: Vec<Value> =
            self.measured.skipped.iter().map(|(r, why)| json!({ "run": r, "why": why })).collect();
        let changes: Vec<Value> = self
            .changes
            .iter()
            .map(|c| {
                let moved: Vec<Value> = c.moved.iter().map(|(p, d)| json!({ "part": p, "by": d })).collect();
                json!({ "kind": c.kind, "text": c.text, "where": moved })
            })
            .collect();
        let scaling: Vec<Value> = (0..UNITS.len())
            .filter_map(|k| {
                scaling(&self.changes, k).map(|(kind, text)| json!({ "unit": UNITS[k], "kind": kind, "text": text }))
            })
            .collect();
        json!({
            "file": self.file, "status": self.status, "runs": runs, "skipped": skipped, "changes": changes,
            "scaling": scaling
        })
    }

    /// The findings `verify` reports for it.
    pub fn findings(&self) -> Vec<String> {
        let f = &self.file;
        match self.status {
            // A run that cannot be measured (a failing test, a golden not yet approved) is a
            // finding of its own, and usage is approved once everything runs; said now, so the
            // first `verify` lists all that stands in the way.
            "missing" if !self.measured.skipped.is_empty() => vec![format!(
                "{f} has no approved usage; once its tests and goldens pass, check it with `anvil usage {f}`, then \
                 `anvil usage approve {f}`"
            )],
            "missing" => vec![format!(
                "{f} has no approved usage; check it with `anvil usage {f}`, then `anvil usage approve {f}`"
            )],
            // One edit often moves many runs a little: one finding says how many, and the biggest
            // change, so the list stays short; `anvil usage FILE` shows each.
            "differs" => {
                let regressions: Vec<&Change> = self.changes.iter().filter(|c| c.regression()).collect();
                match regressions.as_slice() {
                    [c] => vec![format!(
                        "usage {}; if that is meant, `anvil usage approve {f}` (or `anvil verify --approve-usage`)",
                        c.text
                    )],
                    many => {
                        // The most added, and the most by share when that is another change.
                        let most = many.iter().max_by_key(|c| c.added).expect("more than one");
                        let share = many.iter().max_by_key(|c| c.grew).expect("more than one");
                        let most_text = if std::ptr::eq(*most, *share) || share.grew <= most.grew {
                            most.text.clone()
                        } else {
                            format!("{}; by share, {}", most.text, share.text)
                        };
                        let runs = {
                            let mut r: Vec<&str> = many.iter().map(|c| c.run.as_str()).collect();
                            r.dedup();
                            r.len()
                        };
                        // Whether the growth is a cost per run or per input, which the numbers of
                        // tiny runs (+27% of 11 steps) make hard to see.
                        let kind = match scaling(&self.changes, 0) {
                            Some(("fixed", _)) => {
                                "; the steps grew by about as much in every run, whatever its size: a \
                                                   cost per run, not per input"
                                    .to_string()
                            }
                            Some(("grows" | "faster", _)) => {
                                "; the steps grew with the runs' size: a cost that grows with the input".to_string()
                            }
                            _ => String::new(),
                        };
                        vec![format!(
                            "usage of {runs} run(s) differs from the approved ({} change(s)), the most {}{kind}; each \
                             is in `anvil usage {f}`; if that is meant, `anvil usage approve {f}` (or `anvil \
                             verify --approve-usage`)",
                            many.len(),
                            most_text
                        )]
                    }
                }
            }
            _ => Vec::new(),
        }
    }
}

/// Runs a file's tests and its golden in the interpreter, as `verify` does, and measures them.
pub(crate) fn measure(project: &Project, file: &str, max_steps: Option<u64>) -> Result<Measured, String> {
    let src = Files::disk(&project.root).load(file).map_err(|r| r.json["error"].as_str().unwrap_or("").to_string())?;
    let program = match anvil_front::compile_with(&src, &crate::loader(&project.root)) {
        (_, Ok(p)) => p,
        (_, Err(d)) => {
            return Err(format!(
                "{file} does not compile: {} error(s), the first {}: {}",
                d.len(),
                d[0].code,
                d[0].message
            ))
        }
    };
    let mut ffi = crate::c_functions(&program)?;
    let p2 = program.clone();
    let root = project.root.clone();
    let tests = anvil_interp::run_on_big_stack(move || {
        let mut rec = anvil_interp::Recorder::new(&p2);
        crate::testing::run_all(&p2, crate::PROPERTY_CASES, 0, max_steps, Some(&mut rec), &mut ffi, &root)
    });
    let names: Vec<String> = program.funcs.iter().map(|f| f.name.clone()).collect();
    let g = golden::check_file(project, &src, program, false, false, max_steps);
    Ok(measured(&tests, (g.status, g.counts.as_ref(), &g.cases), &names, &test_sources(&src)))
}

fn files(root: &Path, file: Option<&str>) -> Result<(Project, Vec<String>), Report> {
    let project = Project::discover(root).map_err(Report::usage)?;
    let files = crate::proj::select(&project, root, file).map_err(Report::usage)?;
    Ok((project, files))
}

fn show(c: &Checked, text: &mut String, all: bool) {
    text.push_str(&format!("{} ({})\n", c.file, c.status));
    if all || c.status == "missing" {
        for u in &c.measured.runs {
            text.push_str(&format!("    {}\n", u.line()));
        }
    }
    for (run, why) in &c.measured.skipped {
        text.push_str(&format!("    {run}: not measured, as {why}\n"));
    }
    for ch in &c.changes {
        let note = match ch.kind {
            "more" => " (more than approved)",
            "less" => " (less: approve it to keep the gain)",
            "test" => " (more, but the test itself was edited since it was approved: approve it to keep it)",
            _ => "",
        };
        text.push_str(&format!("  {}{note}\n", ch.text));
        if !ch.moved.is_empty() {
            let shown: Vec<String> = ch.moved.iter().take(4).map(|(p, d)| format!("{p} {d:+}")).collect();
            let more = if ch.moved.len() > 4 { format!(" and {} more", ch.moved.len() - 4) } else { String::new() };
            text.push_str(&format!("    where: {}{more}\n", shown.join(", ")));
        }
        // More copied: a value was still shared when something changed it. Round fifteen's filler
        // found the function, not the read that kept the value shared; profile names both.
        if ch.kind == "more" && ch.unit == Some(COPIED) {
            if let Some(cmd) = profile_command(&c.file, &ch.run) {
                text.push_str(&format!(
                    "    why: `{cmd}` names the calls that handed over a value still shared, and the later \
                     read that kept each\n"
                ));
            }
        }
    }
    for k in 0..UNITS.len() {
        if let Some((_, line)) = scaling(&c.changes, k) {
            text.push_str(&format!("  {line}\n"));
        }
    }
    // One edit often moves many runs a little: summed by function, it reads in a few lines.
    let located: Vec<&Change> = c.changes.iter().filter(|ch| !ch.moved.is_empty()).collect();
    if located.len() > 5 {
        for (k, unit) in UNITS.iter().enumerate() {
            let mut by_part: Vec<(String, i64, usize)> = Vec::new();
            for ch in located.iter().filter(|ch| ch.unit == Some(k)) {
                for (part, d) in &ch.moved {
                    match by_part.iter_mut().find(|(p, _, _)| p == part) {
                        Some(e) => {
                            e.1 += d;
                            e.2 += 1;
                        }
                        None => by_part.push((part.clone(), *d, 1)),
                    }
                }
            }
            if by_part.is_empty() {
                continue;
            }
            by_part.sort_by_key(|(p, d, _)| (std::cmp::Reverse(d.unsigned_abs()), p.clone()));
            let shown: Vec<String> =
                by_part.iter().take(6).map(|(p, d, n)| format!("{p} {d:+} in {n} run(s)")).collect();
            let more = if by_part.len() > 6 { format!(" and {} more", by_part.len() - 6) } else { String::new() };
            text.push_str(&format!("  {unit}, summed over the runs that moved: {}{more}\n", shown.join(", ")));
        }
    }
    if c.status == "missing" {
        text.push_str(&format!("  no approved usage; check these, then `anvil usage approve {}`\n", c.file));
    }
}

/// Keeps where each run of `c` spent its counts, as approved: `c` matches its approved usage, or
/// is about to be approved. A later change then says which functions moved.
pub(crate) fn keep_parts(project: &Project, c: &Checked) -> Result<(), String> {
    let parts: Vec<(String, anvil_record::Parts)> =
        c.measured.runs.iter().map(|u| (u.run.clone(), u.parts.clone())).collect();
    anvil_record::Record::open(&project.root).and_then(|mut r| r.set_usage_parts(&c.file, &parts))
}

/// Fills in where each change happened, from the parts its approved run kept in the record.
fn locate(file: &str, changes: &mut [Change], measured: &Measured, record: &anvil_record::Record) {
    for ch in changes {
        let Some(k) = ch.unit else { continue };
        let Ok(was) = record.usage_parts(file, &ch.run) else { continue };
        if was.is_empty() {
            continue;
        }
        let Some(now) = measured.runs.iter().find(|u| u.run == ch.run) else { continue };
        let mut moved: Vec<(String, i64)> = Vec::new();
        for (part, n) in &now.parts {
            let before = was.iter().find(|(p, _)| p == part).map_or(0, |(_, w)| w[k]);
            moved.push((part.clone(), n[k] as i64 - before as i64));
        }
        for (part, w) in &was {
            if !now.parts.iter().any(|(p, _)| p == part) {
                moved.push((part.clone(), -(w[k] as i64)));
            }
        }
        moved.retain(|(_, d)| *d != 0);
        moved.sort_by_key(|(p, d)| (std::cmp::Reverse(d.unsigned_abs()), p.clone()));
        ch.moved = moved;
    }
}

/// Every project file's usage (or one file's) against its approved one.
pub fn usage(root: &Path, file: Option<&str>, max_steps: Option<u64>) -> Report {
    let (project, files) = match files(root, file) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let mut results = Vec::new();
    let mut text = String::new();
    // Where approved runs' counts went is kept in the record, when there is one.
    let record = project
        .root
        .join(anvil_record::FILE)
        .is_file()
        .then(|| anvil_record::Record::open(&project.root).ok())
        .flatten();
    for f in &files {
        let c = match measure(&project, f, max_steps).and_then(|m| check(&project, f, m)) {
            Ok(c) => c,
            Err(e) => return Report::usage(e),
        };
        if c.status == "ok" && record.is_some() {
            let _ = keep_parts(&project, &c);
        }
        if c.status == "none" && file.is_none() {
            continue;
        }
        if file.is_some() || c.status != "ok" {
            show(&c, &mut text, file.is_some());
        }
        results.push(c);
    }
    let bad = results.iter().filter(|c| c.failed()).count();
    text.push_str(&format!(
        "{} of {} file(s) use no more than their approved usage\n",
        results.len() - bad,
        results.len()
    ));
    let json = json!({ "ok": bad == 0, "files": results.iter().map(Checked::to_json).collect::<Vec<_>>() });
    let exit = if bad == 0 { EXIT_OK } else { EXIT_FAILED };
    Report { json, stdout: text, stderr: String::new(), exit, failed: bad > 0 }
}

/// Writes what `c` measured as the approved usage of `f`, or removes the approved file when nothing
/// runs any more: what was done (`new`, `changed`, ...), or None when there is nothing to approve.
/// The caller has made sure every run was measured.
pub(crate) fn store(project: &Project, f: &str, c: &Checked) -> Result<Option<&'static str>, String> {
    let p = path(project, f);
    Ok(Some(match (c.status, c.measured.runs.is_empty()) {
        ("none", _) => return Ok(None),
        // Unchanged, but approved with older inputs: the counts hold for today's, so say so.
        ("ok", _)
            if !(c.measured.runs.iter().any(|u| u.property)
                && approved_inputs(project, f) < anvil_interp::INPUTS_VERSION) =>
        {
            return Ok(None)
        }
        (_, true) => {
            std::fs::remove_file(&p).map_err(|e| format!("cannot remove {}: {e}", p.display()))?;
            "removed: nothing runs any more"
        }
        _ => {
            let mut body: String = c.measured.runs.iter().map(|u| format!("{}\n", u.line())).collect();
            if c.measured.runs.iter().any(|u| u.property) {
                body.insert_str(0, &format!("{INPUTS}{}\n", anvil_interp::INPUTS_VERSION));
            }
            p.parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|_| std::fs::write(&p, body))
                .map_err(|e| format!("cannot write {}: {e}", p.display()))?;
            match c.status {
                "missing" => "new",
                "ok" => "unchanged, now noted as measured with today's inputs",
                _ => "changed",
            }
        }
    }))
}

/// What an approval of `f`'s usage says: each run as approved, then what had changed.
pub(crate) fn approved_text(f: &str, what: &str, c: &Checked) -> String {
    let mut text = format!("approved the usage of {f} ({what}):\n");
    for u in &c.measured.runs {
        text.push_str(&format!("    {}\n", u.line()));
    }
    // What changed is said as `usage` found it before this approval ("is not approved yet").
    if !c.changes.is_empty() {
        text.push_str("  as found before approving:\n");
    }
    for ch in &c.changes {
        text.push_str(&format!("  {}\n", ch.text));
    }
    text
}

/// Stores a file's current usage as approved (every project file's without one), or removes the
/// approved usage of a file where nothing runs any more. Refused while a run cannot be measured.
pub fn usage_approve(root: &Path, file: Option<&str>, max_steps: Option<u64>) -> Report {
    let (project, files) = match files(root, file) {
        Ok(x) => x,
        Err(r) => return r,
    };
    let mut text = String::new();
    let mut done = Vec::new();
    for f in &files {
        let c = match measure(&project, f, max_steps).and_then(|m| check(&project, f, m)) {
            Ok(c) => c,
            Err(e) => return Report::usage(e),
        };
        if let Some((run, why)) = c.measured.skipped.first() {
            let m = format!("{f}: {run} cannot be measured, as {why}; fix that before approving its usage");
            if file.is_some() {
                return Report::usage(m);
            }
            text.push_str(&format!("not approved: {m}\n"));
            continue;
        }
        if c.status == "none" && file.is_some() {
            return Report::usage(format!("{f} has no tests and no golden-checked main, so no usage to approve"));
        }
        if c.status != "none" {
            if let Err(e) = keep_parts(&project, &c) {
                text.push_str(&format!("could not keep where {f}'s counts went: {e}\n"));
            }
        }
        let what = match store(&project, f, &c) {
            Ok(Some(what)) => what,
            Ok(None) => continue,
            Err(e) => return Report::error(e),
        };
        text.push_str(&approved_text(f, what, &c));
        let mut json = c.to_json();
        json["approved"] = json!(what);
        json["path"] = json!(path(&project, f).display().to_string());
        done.push(json);
    }
    if done.is_empty() {
        text.push_str("nothing to approve: every usage is already approved\n");
    } else {
        // A last line that says it worked, as `golden approve` ends (round fifteen read the changes
        // listed last as a failure).
        text.push_str(&format!(
            "approved the usage of {} file(s); `anvil usage` now finds them as approved\n",
            done.len()
        ));
    }
    Report::ok(json!({ "ok": true, "approved": done }), text)
}
