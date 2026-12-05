//! End-to-end tests through the real `anvil` binary.
//!
//! The repository is itself an Anvil project (anvil.toml): every program in tests/programs and
//! examples has an approved golden in golden/, and `anvil golden check --native` must pass, so
//! the interpreter and the native executable agree with each other and with the approved output.
//!
//! tests/errors: each file lists `// expect: CODE...`; `// resolve: mechanical` means applying
//! every mechanical fix must give a program that checks cleanly.

use std::collections::BTreeSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().unwrap()
}

fn anvil(args: &[&str]) -> Output {
    anvil_in(&root(), args)
}

fn anvil_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_anvil")).args(args).current_dir(dir).output().unwrap()
}

fn files(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root().join(dir))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter(|n| n.ends_with(".anv"))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    v.sort();
    assert!(!v.is_empty(), "no .anv files in {dir}");
    v
}

fn header<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().take_while(|l| l.starts_with("//")).find_map(|l| l.strip_prefix(&format!("// {key}: ")))
}

#[test]
fn every_program_matches_its_golden_on_both_backends() {
    let out = anvil(&["golden", "check", "--native", "--json"]);
    let v = json_of(&out);
    // Modules in tests/programs/lib and the standard library have no main; every other file is a
    // program with a golden.
    let bad: Vec<_> = v["results"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| {
            let module = ["/lib/", "anvil_front/std/"].iter().any(|d| r["file"].as_str().unwrap().contains(d));
            r["status"] != "ok" && !(r["status"] == "no_main" && module)
        })
        .collect();
    assert!(bad.is_empty() && out.status.success(), "{bad:#?}");
    // Every program of the corpus is in the project and has a main.
    assert_eq!(
        v["checked"].as_u64().unwrap() as usize,
        files("tests/programs").len() + files("examples").len() + files("bench").len()
    );
}

/// A package ships only what is inside its crate, so these files are copied there; the copies
/// must stay the repository's.
#[test]
fn packaged_copies_match_the_repository() {
    let r = root();
    let mut copies = vec![("docs/SPEC.md", "crates/anvil_ops/SPEC.md".to_string())];
    copies.push(("README.md", "crates/anvil_cli/README.md".to_string()));
    for c in ["front", "interp", "codegen", "record", "ops", "cli", "mcp"] {
        for f in ["LICENSE-MIT", "LICENSE-APACHE"] {
            copies.push((f, format!("crates/anvil_{c}/{f}")));
        }
    }
    for (from, copy) in copies {
        let same = std::fs::read(r.join(from)).unwrap() == std::fs::read(r.join(&copy)).unwrap();
        assert!(same, "{copy} differs from {from}: copy {from} over it");
    }
}

#[test]
fn run_reports_panics_exactly() {
    let out = anvil(&["run", "tests/programs/panic_index.anv"]);
    assert_eq!(out.status.code(), Some(101));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "0: 10
1: 20
2: 30
"
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "panic: index 3 out of bounds for length 3 at tests/programs/panic_index.anv:5:22
"
    );
    let out = anvil(&["run", "tests/programs/exit_code.anv"]);
    assert_eq!(out.status.code(), Some(7));
}

#[test]
fn native_build_is_deterministic() {
    let dir = std::env::temp_dir().join(format!("anvil_det_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let a = dir.join(format!("a{}", std::env::consts::EXE_SUFFIX));
    let b = dir.join(format!("b{}", std::env::consts::EXE_SUFFIX));
    // The second program links a C file, compiled in a fresh directory each time.
    for program in
        ["examples/projectile.anv", "tests/programs/ffi.anv", "tests/programs/checked.anv", "tests/programs/bits.anv"]
    {
        for exe in [&a, &b] {
            let out = anvil(&["build", program, "-o", exe.to_str().unwrap()]);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let same = std::fs::read(&a).unwrap() == std::fs::read(&b).unwrap();
        assert!(same, "two builds of {program} differ");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn release_builds_are_deterministic_and_do_what_native_builds_do() {
    let dir = std::env::temp_dir().join(format!("anvil_release_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let exe = |name: &str| dir.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    for program in [
        "examples/projectile.anv",
        "tests/programs/ffi.anv",
        "tests/programs/checked.anv",
        "tests/programs/bits.anv",
        "tests/programs/match_table.anv",
        "tests/programs/count_ones.anv",
        "tests/programs/enum_slots.anv",
        "tests/programs/bytes_build.anv",
        "tests/programs/tuples.anv",
        "tests/programs/ordered_arrays.anv",
    ] {
        for name in ["a", "b"] {
            let out = anvil(&["build", program, "--release", "-o", exe(name).to_str().unwrap()]);
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        }
        let same = std::fs::read(exe("a")).unwrap() == std::fs::read(exe("b")).unwrap();
        assert!(same, "two release builds of {program} differ");
        assert!(anvil(&["build", program, "-o", exe("native").to_str().unwrap()]).status.success());
        let release = Command::new(exe("a")).output().unwrap();
        let native = Command::new(exe("native")).output().unwrap();
        assert_eq!(release.status.code(), native.status.code(), "{program}");
        assert_eq!(release.stdout, native.stdout, "{program}");
    }
    // The C is there to read, as the machine code is for a native build.
    let v = json_of(&anvil(&[
        "build",
        "examples/projectile.anv",
        "--release",
        "--asm",
        "--json",
        "-o",
        exe("c").to_str().unwrap(),
    ]));
    assert_eq!(v["ok"], true, "{v}");
    let c = v["asm"].as_str().unwrap();
    assert!(c.contains("void anvil_program(void)") && c.contains("Generated by the Anvil compiler"), "{c}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn freestanding_builds_write_the_c_the_runtime_and_what_they_need() {
    let p = hello_project("freestanding");
    let read = |rel: &str| std::fs::read_to_string(p.0.join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"));
    let runtime = root().join("crates/anvil_codegen/runtime");
    let hooks = |v: &serde_json::Value| -> Vec<String> {
        v["build"]["hooks"].as_array().unwrap().iter().map(|h| h.as_str().unwrap().to_string()).collect()
    };
    // A program that reads the clock needs the clock's hook, and keeps the function that calls it.
    p.write("src/clock.anv", "fn main() uses io, clock {\n    let t: i64 = clock_ns();\n    print(t >= 0);\n}\n");
    let v = p.json(&["build", "src/clock.anv", "--release", "--freestanding", "-o", "out/clock"]);
    assert_eq!(v["ok"], true, "{v}");
    let program = read("out/clock/program.c");
    assert!(program.contains("--freestanding") && program.contains("void anvil_program(void)"), "{program}");
    assert!(!program.contains("#include <stdlib.h>") && !program.contains("#include <math.h>"));
    // The runtime is the compiler's own, byte for byte; the header begins with this build's settings.
    for f in ["anvil_core.c", "anvil_free.c", "anvil_embed.h", "anvil_hw.h"] {
        assert_eq!(read(&format!("out/clock/{f}")), std::fs::read_to_string(runtime.join(f)).unwrap(), "{f}");
    }
    let header = read("out/clock/anvil_platform.h");
    assert!(
        header.starts_with("/* Written by anvil build --freestanding")
            && header.contains("#define ANVIL_FREESTANDING 1")
    );
    assert!(!header.contains("#define ANVIL_NO_CLOCK"), "{header}");
    let manifest: serde_json::Value = serde_json::from_str(&read("out/clock/build.json")).unwrap();
    assert_eq!(manifest, v["build"]);
    assert_eq!(manifest["entry"], "anvil_run_main");
    assert_eq!(manifest["c_files"], serde_json::json!(["program.c", "anvil_core.c", "anvil_free.c"]));
    assert!(manifest["required_flags"].as_array().unwrap().iter().any(|f| f == "-fwrapv"), "{manifest}");
    assert!(hooks(&v).contains(&"anvil_embed_clock_ns".to_string()), "{v}");
    // One that does not needs no clock hook, and its runtime leaves out what would call it.
    let v = p.json(&["build", "src/hello.anv", "--release", "--freestanding", "-o", "out/hello"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(
        hooks(&v),
        ["anvil_embed_alloc", "anvil_embed_free", "anvil_embed_write", "anvil_embed_halt", "anvil_embed_context"]
    );
    assert!(read("out/hello/anvil_platform.h").contains("#define ANVIL_NO_CLOCK 1"));
    // Ports need their two hooks; raw memory needs none, and its intrinsics are inline in the C.
    p.write(
        "src/ports.anv",
        "fn main() uses io, hw {\n    let r: i64 = raw_region(8);\n    store8(at: r, value: 7);\n    port_out8(port: 128, value: load8(r));\n    print(port_in8(128));\n}\n",
    );
    let v = p.json(&["build", "src/ports.anv", "--release", "--freestanding", "-o", "out/ports"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(hooks(&v)[5..], ["anvil_embed_port_in", "anvil_embed_port_out"], "{v}");
    assert!(!read("out/ports/anvil_platform.h").contains("ANVIL_NO_PORTS"));
    assert!(read("out/hello/anvil_platform.h").contains("#define ANVIL_NO_PORTS 1"));
    assert!(read("out/ports/program.c").contains("#define ANV_HW_FN ANV_INLINE"));
    assert!(!read("out/hello/program.c").contains("ANV_HW_FN"));
    // What a freestanding build has not is an error naming it, and nothing is written; its f64
    // shown as text is not one.
    p.write(
        "src/float.anv",
        "fn main() uses io, fs {\n    print(1.5);\n    match write_file(path: \"x\", text: \"y\") {\n        Ok(value: _) => { print(\"wrote\"); }\n        Err(error: _) => { print(\"did not\"); }\n    }\n}\n",
    );
    let out = p.anvil(&["build", "src/float.anv", "--release", "--freestanding", "-o", "out/float"]);
    assert_eq!(out.status.code(), Some(1));
    let said = String::from_utf8_lossy(&out.stderr);
    assert!(!said.contains("print"), "{said}");
    assert!(said.contains("error[E0807]: `write_file` needs a file system"), "{said}");
    assert!(!p.0.join("out/float").exists());
    // Freestanding chooses the runtime; only the C backend has one.
    let out = p.anvil(&["build", "src/hello.anv", "--freestanding"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--release --freestanding"));
    assert_eq!(p.anvil(&["build", "src/hello.anv", "--release", "--freestanding", "--asm"]).status.code(), Some(2));
}

#[test]
fn exports_are_ordinary_functions_outside_freestanding_builds() {
    let p = hello_project("exports");
    p.write(
        "src/kernel.anv",
        "// Entries a kernel's assembly calls.\nexport fn syscall_entry(number: i64, a: i64, b: i64) -> i64 {\n    if number == 1 {\n        return a + b;\n    }\n    return 0 - 1;\n}\n\nexport fn halve(x: f64) -> f64 {\n    return x / 2.0;\n}\n\nfn main() uses io {\n    print(syscall_entry(number: 1, a: 2, b: 3));\n    print(halve(3.0) == 1.5);\n}\n\ntest \"entries\" {\n    assert(syscall_entry(number: 1, a: 40, b: 2) == 42);\n    assert(syscall_entry(number: 2, a: 0, b: 0) == 0 - 1);\n    assert(halve(1.0) == 0.5);\n}\n",
    );
    assert_eq!(p.anvil(&["fmt", "--check", "src/kernel.anv"]).status.code(), Some(0));
    let run = p.anvil(&["run", "src/kernel.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "5\ntrue\n");
    assert_eq!(p.json(&["test", "src/kernel.anv", "--native"])["passed"], 1);
    // Hosted executables call them as any function, under no name of their own.
    for release in [false, true] {
        let exe = p.0.join(format!("k{}{}", release, std::env::consts::EXE_SUFFIX));
        let mut args = vec!["build", "src/kernel.anv", "-o", exe.to_str().unwrap()];
        if release {
            args.push("--release");
        }
        assert!(p.anvil(&args).status.success());
        assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout), "5\ntrue\n");
    }
    // A freestanding build names them, with their C signatures.
    let v = p.json(&["build", "src/kernel.anv", "--release", "--freestanding", "-o", "out/kernel"]);
    assert_eq!(
        v["build"]["exports"],
        serde_json::json!([
            { "name": "syscall_entry", "params": ["i64", "i64", "i64"], "result": "i64" },
            { "name": "halve", "params": ["f64"], "result": "f64" },
        ])
    );
    let program = std::fs::read_to_string(p.0.join("out/kernel/program.c")).unwrap();
    assert!(program.contains("\nuint64_t syscall_entry(uint64_t a0, uint64_t a1, uint64_t a2) {"), "{program}");
}

#[test]
fn every_corpus_program_builds_freestanding_or_says_what_it_lacks() {
    let dir = std::env::temp_dir().join(format!("anvil_freestanding_corpus_{}", std::process::id()));
    let (mut built, mut refused) = (0, 0);
    for program in files("tests/programs") {
        let out_dir = dir.join(program.replace(['/', '.'], "_"));
        let out = anvil(&["build", &program, "--release", "--freestanding", "-o", out_dir.to_str().unwrap()]);
        let said = String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            assert!(out_dir.join("program.c").is_file() && out_dir.join("build.json").is_file(), "{program}");
            built += 1;
        } else {
            // The checker says where (E0807), and nothing is written.
            assert!(said.contains("error[E0807]: "), "{program}: {said}");
            assert!(!out_dir.exists(), "{program}");
            refused += 1;
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    // Most of the corpus is arithmetic, text and collections, which a freestanding build has.
    assert!(built > 3 * refused, "{built} built, {refused} refused");
}

/// Corpus programs whose goldens the suite checks on the freestanding backend: `anvil golden check
/// --freestanding` checks them all (198 build; the rest are skipped for what they lack).
const FREESTANDING_SAMPLE: &[&str] = &[
    "tests/programs/stack_overflow.anv",
    "tests/programs/panic_assert.anv",
    "tests/programs/panic_parallel.anv",
    "tests/programs/exit_early.anv",
    "tests/programs/big_maps.anv",
    "tests/programs/known_closures.anv",
    "tests/programs/parallel_shared_map.anv",
    "tests/programs/bytes_build.anv",
    "tests/programs/spec_contract.anv",
    "tests/programs/float_text.anv",
    "tests/programs/hw_memory.anv",
    "tests/programs/layouts.anv",
];

#[test]
fn goldens_hold_on_the_freestanding_backend_through_the_host_embedding() {
    let p = hello_project("golden_freestanding");
    // The virtual clock reaches through the embedding's clock hook: the n-th read is n ms.
    p.write(
        "src/clock.anv",
        "fn main() uses io, clock {\n    let a: i64 = clock_ns();\n    let b: i64 = clock_ns();\n    print(\"{a} {b - a}\");\n}\n",
    );
    p.write("src/args.anv", "fn main() uses io {\n    print(args().len());\n}\n");
    // Floats as text are in every build, with the hosted build's digits.
    p.write(
        "src/float.anv",
        "fn main() uses io {\n    print(2.5);\n    print(\"{0.1 + 0.2} {(1.0 / 3.0).fixed(4)}\");\n}\n",
    );
    // A function nothing calls is not in the build, so what it uses is not lacked (E0807 judges the
    // same functions); the fuzzer found the build holding one.
    p.write(
        "src/dead.anv",
        "fn shown() -> [str] uses io {\n    return args();\n}\n\nfn main() uses io {\n    print(\"alive\");\n}\n",
    );
    for f in ["src/hello.anv", "src/clock.anv", "src/args.anv", "src/float.anv", "src/dead.anv"] {
        assert!(p.anvil(&["golden", "approve", f]).status.success(), "{f}");
    }
    let out = p.anvil(&["golden", "check", "--freestanding"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
    // Skipped, never passed: the program and what its freestanding build would lack are named.
    assert!(
        text.contains("SKIPPED src/args.anv: freestanding: uses args, which a freestanding build does not have"),
        "{text}"
    );
    assert!(text.contains("4 of 5 program(s) match their goldens (interpreter and freestanding); 1 skipped"), "{text}");
    let v = p.json(&["build", "src/dead.anv", "--release", "--freestanding", "-o", "out/dead"]);
    assert_eq!(v["ok"], true, "{v}");
    let c = std::fs::read_to_string(p.0.join("out/dead/program.c")).unwrap();
    assert!(!c.contains("_shown("), "a function nothing calls was built");
    let v = p.json(&["golden", "check", "--freestanding"]);
    assert_eq!((v["freestanding"].as_bool(), v["skipped"].as_u64()), (Some(true), Some(1)), "{v}");
    // A sample of the corpus: panics, running out of stack, maps, closures, parallel_map, exits,
    // contracts, text and bytes, floats as text, each against its golden.
    for program in FREESTANDING_SAMPLE {
        let v = json_of(&anvil(&["golden", "check", program, "--freestanding", "--json"]));
        assert_eq!(v["results"][0]["status"], "ok", "{program}: {v}");
    }
}

#[test]
fn fuzzed_programs_agree_on_the_freestanding_backend() {
    let p = Scratch::new("fuzz_freestanding");
    let v = p.json(&["fuzz", "--seed", "1", "--count", "6", "--freestanding"]);
    assert_eq!((v["ok"].as_bool(), v["failed"].as_u64(), v["skipped"].as_u64()), (Some(true), Some(0), Some(0)), "{v}");
    // Fuzzed programs print f64s, which every build has: each ran on all three backends.
    let statuses: Vec<&str> = v["programs"].as_array().unwrap().iter().map(|r| r["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["same"; 6]);
}

#[test]
fn freestanding_checks_report_each_use_of_what_the_build_lacks() {
    let lines = |file: &str| -> Vec<u64> {
        let (ok, v) = check_json_with(file, &["--freestanding"]);
        assert!(!ok, "{file}: {v}");
        let ds = v["diagnostics"].as_array().unwrap();
        assert!(ds.iter().all(|d| d["code"] == "E0807"), "{file}: {v}");
        ds.iter().map(|d| d["range"]["start"]["line"].as_u64().unwrap()).collect()
    };
    // Every call of args, env, read_line, read_stdin and the five file functions.
    assert_eq!(lines("tests/errors/E0807_host_only.anv"), (4..=12).collect::<Vec<_>>());
    // The generic's `env` once, naming the instance it is reported for, and main's `args`; not
    // `words`, which nothing calls, nor the test: a freestanding build holds main and what it reaches.
    assert_eq!(lines("tests/errors/E0807_reach.anv"), [4, 13]);
    let (_, v) = check_json_with("tests/errors/E0807_reach.anv", &["--freestanding"]);
    let note = &v["diagnostics"][0]["notes"][0]["message"];
    assert!(note.as_str().unwrap().starts_with("in `tagged[f64]`, used at "), "{v}");
    // A hosted build has them all.
    assert!(check_json("tests/errors/E0807_host_only.anv").0);
    assert!(check_json("tests/errors/E0807_reach.anv").0);
}

#[test]
fn release_builds_clear_the_loops_they_can() {
    // Which loops get their checks tested ahead shows in the C, so this cannot quietly stop.
    let p = hello_project("cleared");
    let cleared = |body: &str| {
        p.write("src/l.anv", &format!("fn main() uses io {{\n    var a: [i64] = [1, 2, 3, 4];\n    var s: i64 = 0;\n    a[0] = 1;\n    s = s + 1;\n{body}    print(\"{{s}} {{a[0]}}\");\n}}\n"));
        let exe = p.0.join(format!("l{}", std::env::consts::EXE_SUFFIX));
        let v = json_of(&p.anvil(&["build", "src/l.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
        assert_eq!(v["ok"], true, "{v}");
        let c = v["asm"].as_str().unwrap().to_string();
        let at = c.find("/* cleared loops: ").unwrap() + 18;
        c[at..c[at..].find(' ').unwrap() + at].parse::<usize>().unwrap()
    };
    assert_eq!(cleared("    for i in 0..4 {\n        s = s + a[i];\n    }\n"), 1);
    assert_eq!(cleared("    for i in 0..3 {\n        a[i] = a[i + 1];\n    }\n"), 1);
    assert_eq!(
        cleared("    var i: i64 = 0;\n    while i < 4 {\n        s = s + a[i];\n        i = i + 1;\n    }\n"),
        1
    );
    assert_eq!(
        cleared("    var i: i64 = 0;\n    while i < 4 {\n        s = s + a[i];\n        i = i + 2;\n    }\n"),
        1
    );
    // A curve, an index that depends on what is read, and a loop inside a loop's body.
    assert_eq!(cleared("    for i in 0..2 {\n        s = s + a[i * i];\n    }\n"), 0);
    assert_eq!(cleared("    for i in 0..4 {\n        s = s + a[a[i] % 4];\n    }\n"), 1);
    assert_eq!(cleared("    for i in 0..2 {\n        s = s + a[i];\n        for j in 0..2 {\n            s = s + a[j];\n        }\n    }\n"), 1);
}

#[test]
fn release_builds_leave_out_the_checks_that_cannot_fail() {
    // How many sums are proved to fit shows in the C, so this cannot quietly stop.
    let p = hello_project("proved");
    let proved = |function: &str| {
        p.write("src/l.anv", &format!("{function}\nfn main() uses io {{\n    print(f(3));\n}}\n"));
        let exe = p.0.join(format!("l{}", std::env::consts::EXE_SUFFIX));
        let v = json_of(&p.anvil(&["build", "src/l.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
        assert_eq!(v["ok"], true, "{v}");
        let c = v["asm"].as_str().unwrap().to_string();
        let at = c.find("/* sums proved to fit: ").unwrap() + 23;
        c[at..c[at..].find(' ').unwrap() + at].parse::<usize>().unwrap()
    };
    assert_eq!(proved("fn f(n: i64) -> i64 {\n    return n + 1;\n}\n"), 0);
    assert_eq!(proved("fn f(n: i64) -> i64 {\n    if n < 10 {\n        return n + 1;\n    }\n    return n;\n}\n"), 1);
    // The guard says nothing about how low it can go.
    assert_eq!(proved("fn f(n: i64) -> i64 {\n    if n < 10 {\n        return n - 1;\n    }\n    return n;\n}\n"), 0);
    assert_eq!(proved("fn f(n: i64) -> i64 {\n    if n >= 0 {\n        return n - 1;\n    }\n    return n;\n}\n"), 1);
    // A local read while changing it: the guard's fact holds for the read.
    assert_eq!(proved("fn f(n: i64) -> i64 {\n    var i: i64 = n;\n    while i < 10 {\n        i = i + 1;\n    }\n    return i;\n}\n"), 1);
    // A byte, and a length, are small.
    assert_eq!(
        proved("fn f(n: i64) -> i64 {\n    let b: bytes = \"abc\".to_bytes();\n    return b[n % 3] + 1;\n}\n"),
        1
    );
    assert_eq!(
        proved("fn f(n: i64) -> i64 {\n    let b: bytes = \"abc\".to_bytes();\n    return b.len() + n * 0 + 1;\n}\n"),
        3
    );
}

fn check_json(path: &str) -> (bool, serde_json::Value) {
    check_json_with(path, &[])
}

/// `check_json` with more options, as an error file's `// check:` header gives them.
fn check_json_with(path: &str, options: &[&str]) -> (bool, serde_json::Value) {
    let out = anvil(&[&["check", path, "--json"], options].concat());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!("{path}: check --json printed invalid JSON ({e}): {}", String::from_utf8_lossy(&out.stdout))
    });
    (out.status.success(), v)
}

/// Applies every mechanical fix (edits by byte offset, last first).
fn apply_mechanical(text: &str, json: &serde_json::Value) -> String {
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for d in json["diagnostics"].as_array().unwrap() {
        for f in d["fixes"].as_array().unwrap() {
            if f["kind"] == "mechanical" {
                for e in f["edits"].as_array().unwrap() {
                    let r = &e["range"];
                    edits.push((
                        r["start"]["offset"].as_u64().unwrap() as usize,
                        r["end"]["offset"].as_u64().unwrap() as usize,
                        e["text"].as_str().unwrap().to_string(),
                    ));
                }
            }
        }
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0));
    let mut s = text.to_string();
    for (start, end, t) in edits {
        s.replace_range(start..end, &t);
    }
    s
}

#[test]
fn errors_have_expected_codes_and_fixes_resolve() {
    let tmp = std::env::temp_dir().join(format!("anvil_fix_{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("lib")).unwrap();
    // The modules the error files import, so fixed copies still find them.
    for e in std::fs::read_dir(root().join("tests/errors/lib")).unwrap() {
        let e = e.unwrap();
        std::fs::copy(e.path(), tmp.join("lib").join(e.file_name())).unwrap();
    }
    let mut problems = Vec::new();
    for rel in files("tests/errors") {
        let text = std::fs::read_to_string(root().join(&rel)).unwrap();
        let want: BTreeSet<&str> = header(&text, "expect").expect("missing // expect:").split_whitespace().collect();
        // What only a freestanding build lacks (E0807) is checked with `// check: --freestanding`.
        let options: Vec<&str> = header(&text, "check").unwrap_or("").split_whitespace().collect();
        let (ok, json) = check_json_with(&rel, &options);
        if ok {
            problems.push(format!("{rel}: checked cleanly, expected {want:?}"));
            continue;
        }
        let got: BTreeSet<&str> =
            json["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect();
        if got != want {
            problems.push(format!("{rel}: codes {got:?}, expected {want:?}"));
        }
        for d in json["diagnostics"].as_array().unwrap() {
            let explain = anvil(&["explain", d["code"].as_str().unwrap()]);
            assert!(explain.status.success());
        }
        if header(&text, "resolve") == Some("mechanical") {
            // Round by round, as `anvil fix` does: the layout fix (E0110) comes once the rest is fixed.
            let path = tmp.join(Path::new(&rel).file_name().unwrap());
            let (mut fixed, mut after) = (text.clone(), json.clone());
            let mut resolved = false;
            for _ in 0..3 {
                fixed = apply_mechanical(&fixed, &after);
                std::fs::write(&path, &fixed).unwrap();
                let (ok, next) = check_json(path.to_str().unwrap());
                after = next;
                if ok {
                    resolved = true;
                    break;
                }
            }
            if !resolved {
                problems.push(format!("{rel}: mechanical fixes did not resolve it:\n{fixed}\n{after}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&tmp);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn explanations_have_no_runs_of_spaces() {
    // A line continuation lost in an edit leaves the next line's indent inside the text.
    let out = anvil(&["explain", "--json"]);
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let spaced: Vec<&str> = all
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["explanation"].as_str().unwrap().contains("   "))
        .map(|e| e["code"].as_str().unwrap())
        .collect();
    assert!(spaced.is_empty(), "explanations with a run of spaces: {spaced:?}");
}

#[test]
fn every_program_keeps_its_approved_usage() {
    // The compiler's own changes show here first: a move lost, a count that grew.
    let out = anvil(&["usage"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{text}");
}

#[test]
fn every_error_code_has_a_test() {
    let out = anvil(&["explain", "--json"]);
    let all: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    // Lints come after the codes; verify_reports_untested_functions_and_stale_allows tests them.
    let all: BTreeSet<String> = all
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["code"].as_str().unwrap().to_string())
        .filter(|c| c.starts_with('E'))
        .collect();
    let mut tested = BTreeSet::new();
    for rel in files("tests/errors") {
        let text = std::fs::read_to_string(root().join(&rel)).unwrap();
        tested.extend(header(&text, "expect").unwrap().split_whitespace().map(String::from));
    }
    let untested: Vec<_> = all.difference(&tested).collect();
    let unknown: Vec<_> = tested.difference(&all).collect();
    assert!(untested.is_empty(), "error codes without a test in tests/errors: {untested:?}");
    assert!(unknown.is_empty(), "tests expect codes that do not exist: {unknown:?}");
}

#[test]
fn examples_check_and_pass_their_tests() {
    for rel in files("examples") {
        let check = anvil(&["check", &rel]);
        assert!(check.status.success(), "{rel}: {}", String::from_utf8_lossy(&check.stderr));
        // Natively too: the tests compiled into one executable must agree with the interpreter.
        let test = anvil(&["test", &rel, "--native", "--json"]);
        assert!(test.status.success(), "{rel}: {}", String::from_utf8_lossy(&test.stdout));
    }
}

#[test]
fn failing_test_blocks_are_reported() {
    let out = anvil(&["test", "tests/test_blocks.anv", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(v["passed"], 2);
    assert_eq!(v["failed"], 1);
    let failed = v["tests"].as_array().unwrap().iter().find(|t| t["ok"] == false).unwrap();
    assert_eq!(failed["name"], "deliberately wrong");
    assert_eq!(failed["output"], "about to fail\n");
    assert_eq!(
        failed["panic"],
        "assertion failed at tests/test_blocks.anv:16:5: double(2) == 5\n  left:  4\n  right: 5"
    );
}

#[test]
fn usage_errors_are_loud() {
    assert_eq!(anvil(&["frobnicate"]).status.code(), Some(2));
    assert_eq!(anvil(&["check", "examples/projectile.anv", "--verbose"]).status.code(), Some(2));
    assert_eq!(anvil(&["run", "does/not/exist.anv"]).status.code(), Some(2));
    assert_eq!(anvil(&["explain", "E9999"]).status.code(), Some(2));
    assert_eq!(anvil(&["type-at", "examples/orders.anv", "12"]).status.code(), Some(2));
    assert_eq!(anvil(&["type-at", "examples/orders.anv", "12", "x"]).status.code(), Some(2));
    assert_eq!(anvil(&["type-at", "examples/orders.anv", "999", "1"]).status.code(), Some(2));
    assert_eq!(anvil(&["build", "examples/orders.anv", "--max-steps", "3"]).status.code(), Some(2));
    // `run --json` keeps stdout for the program and reports on stderr.
    let no_main = anvil(&["run", "tests/test_blocks.anv", "--json"]);
    assert_eq!(no_main.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&no_main.stderr).contains("E0350"));
}

fn json_of(out: &Output) -> serde_json::Value {
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("not JSON ({e}): {}", String::from_utf8_lossy(&out.stdout)))
}

/// Column (1-based) of the first `needle` on 1-based `line` of `rel`.
fn col_of(rel: &str, line: usize, needle: &str) -> String {
    let text = std::fs::read_to_string(root().join(rel)).unwrap();
    let l = text.lines().nth(line - 1).unwrap();
    (l.find(needle).unwrap_or_else(|| panic!("`{needle}` not on line {line}: {l}")) + 1).to_string()
}

#[test]
fn type_at_names_types_and_declarations() {
    let f = "examples/orders.anv";
    let field = json_of(&anvil(&["type-at", f, "44", &col_of(f, 44, "weight"), "--json"]));
    assert_eq!(field["type"], "f64[kg]", "{field}");
    assert_eq!(field["declaration"]["name"], "Product.weight", "{field}");
    assert_eq!(field["declaration"]["kind"], "field", "{field}");
    assert_eq!(field["declaration"]["defined_at"]["line"], 7, "{field}");

    let binding = json_of(&anvil(&["type-at", f, "53", &col_of(f, 53, "max_weight"), "--json"]));
    assert_eq!(binding["type"], "f64[kg]", "{binding}");
    assert_eq!(binding["declaration"]["kind"], "local", "{binding}");
    assert_eq!(binding["declaration"]["defined_at"]["line"], 52, "{binding}");

    // Inside an interpolation: the innermost expression is the call, the name is the function.
    let call = json_of(&anvil(&["type-at", f, "84", &col_of(f, 84, "money"), "--json"]));
    assert_eq!(call["text"], "money(value)", "{call}");
    assert_eq!(call["type"], "str", "{call}");
    assert_eq!(call["declaration"]["kind"], "fn", "{call}");
    assert_eq!(call["declaration"]["detail"], "fn money(cents: i64) -> str", "{call}");

    let nothing = anvil(&["type-at", f, "1", "1", "--json"]);
    assert_eq!(nothing.status.code(), Some(1));
}

#[test]
fn type_at_works_in_files_with_type_errors() {
    let v = json_of(&anvil(&["type-at", "tests/errors/E0400_missing_arm.anv", "19", "20", "--json"]));
    assert_eq!(v["declaration"]["name"], "Dir.South", "{v}");
    assert_eq!(v["errors_in_file"], 1, "{v}");
}

#[test]
fn refs_list_every_use() {
    let f = "examples/orders.anv";
    let text = std::fs::read_to_string(root().join(f)).unwrap();
    let money = json_of(&anvil(&["refs", f, "money", "--json"]));
    let uses = money["declarations"][0]["uses"].as_array().unwrap();
    assert_eq!(uses.len(), text.matches("money(").count() - 1, "{money}");
    let weight = json_of(&anvil(&["refs", f, "Product.weight", "--json"]));
    let lines: Vec<i64> =
        weight["declarations"][0]["uses"].as_array().unwrap().iter().map(|u| u["line"].as_i64().unwrap()).collect();
    assert_eq!(lines, vec![44, 92, 93, 94], "{weight}");
    let courier = json_of(&anvil(&["refs", f, "Shipping.Courier", "--json"]));
    let lines: Vec<i64> =
        courier["declarations"][0]["uses"].as_array().unwrap().iter().map(|u| u["line"].as_i64().unwrap()).collect();
    assert_eq!(lines, vec![52, 104, 106], "{courier}");
    let unit = json_of(&anvil(&["refs", f, "kg", "--json"]));
    assert_eq!(unit["declarations"][0]["kind"], "unit", "{unit}");

    let missing = anvil(&["refs", f, "mony", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    let v = json_of(&missing);
    assert!(v["declared"].as_array().unwrap().iter().any(|n| n == "money"), "{v}");
    assert_eq!(v["suggestion"], "money", "{v}");
}

#[test]
fn queries_follow_imports_into_modules() {
    let f = "tests/programs/modules.anv";
    let call = json_of(&anvil(&["type-at", f, "17", &col_of(f, 17, "area("), "--json"]));
    assert_eq!(call["declaration"]["file"], "tests/programs/lib/geometry.anv", "{call}");
    assert_eq!(call["declaration"]["detail"], "pub fn area(s: Shape) -> f64[m^2]", "{call}");
    // An imported name: declared in the module, used here (its import counts).
    let area = json_of(&anvil(&["refs", f, "area", "--json"]));
    let lines: Vec<i64> =
        area["declarations"][0]["uses"].as_array().unwrap().iter().map(|u| u["line"].as_i64().unwrap()).collect();
    assert_eq!(lines, vec![2, 17], "{area}");
    let variant = json_of(&anvil(&["type-at", f, "15", &col_of(f, 15, "Circle"), "--json"]));
    assert_eq!(variant["declaration"]["name"], "Shape.Circle", "{variant}");
    assert_eq!(variant["declaration"]["file"], "tests/programs/lib/geometry.anv", "{variant}");
    // By position: a loop variable, which a name alone could not pick out.
    let sh = json_of(&anvil(&["refs", f, &format!("16:{}", col_of(f, 16, "sh")), "--json"]));
    assert_eq!(sh["declarations"][0]["kind"], "local", "{sh}");
    assert_eq!(sh["declarations"][0]["uses"].as_array().unwrap().len(), 4, "{sh}");
    // Generic types lead to their declaration too.
    let g = "tests/programs/generics.anv";
    let text = std::fs::read_to_string(root().join(g)).unwrap();
    let line = text.lines().position(|l| l.contains("Pair {") && !l.starts_with("struct")).unwrap() + 1;
    let pair = json_of(&anvil(&["type-at", g, &line.to_string(), &col_of(g, line, "Pair {"), "--json"]));
    assert_eq!(pair["declaration"]["kind"], "type", "{pair}");
}

const SHAPES: &str = "struct Point {
    x: i64,
    y: i64,
}

enum Dir {
    Up,
    Down,
}

fn f(p: Point, names: [str], ages: Map[str, i64]) -> i64 {
    let total: i64 = names.len() + ages.len();
    return p.
}

fn g() -> Dir {
    return Dir.
}

fn h(s: str) -> bool {
    return s.st
}
";

#[test]
fn complete_lists_what_fits_at_a_position() {
    let p = Scratch::new("complete");
    p.write("src/shapes.anv", SHAPES);
    let labels = |v: &serde_json::Value| -> Vec<String> {
        v["items"].as_array().unwrap().iter().map(|i| i["label"].as_str().unwrap().to_string()).collect()
    };
    // Three items are half-written; each completes, the others left out.
    let fields = p.json(&["complete", "src/shapes.anv", "13", "14"]);
    assert_eq!(fields["context"], "member", "{fields}");
    assert_eq!(fields["receiver_type"], "Point", "{fields}");
    assert_eq!(labels(&fields), ["x", "y"], "{fields}");
    let variants = p.json(&["complete", "src/shapes.anv", "17", "16"]);
    assert_eq!(variants["context"], "variant", "{variants}");
    assert_eq!(labels(&variants), ["Down", "Up"], "{variants}");
    let methods = p.json(&["complete", "src/shapes.anv", "21", "16"]);
    assert_eq!(methods["prefix"], "st", "{methods}");
    assert_eq!(labels(&methods), ["starts_with"], "{methods}");
    // Elsewhere: names in scope first (the local only after its declaration), keywords last.
    p.write("src/names.anv", &SHAPES.replace("return p.", "return total;"));
    let names = p.json(&["complete", "src/names.anv", "13", "5"]);
    let all = labels(&names);
    assert_eq!(&all[..4], &["total", "ages", "names", "p"], "{names}");
    assert!(all.contains(&"Point".to_string()) && all.contains(&"print".to_string()), "{names}");
    assert_eq!(all.last().unwrap(), "while", "{names}");
    // The two broken items left out, and `p` now unused (E0340).
    assert_eq!(names["errors_in_file"], 3, "{names}");
    let before = p.json(&["complete", "src/names.anv", "12", "5"]);
    assert!(!labels(&before).contains(&"total".to_string()), "{before}");
    // A typed prefix narrows; a map's methods have its types filled in.
    p.write("src/maps.anv", "fn f(ages: Map[str, [i64]]) {\n    ages.\n}\n");
    let map = p.json(&["complete", "src/maps.anv", "2", "10"]);
    let get = map["items"].as_array().unwrap().iter().find(|i| i["label"] == "get").unwrap().clone();
    assert_eq!(get["detail"], "get(key: str) -> Option[[i64]]", "{map}");
    // Where the cursor's own item does not parse, completion fails loudly.
    p.write("src/broken.anv", "fn f(p: i64) -> i64 {\n    let x: i64 = (p +\n    return x;\n}\n");
    let broken = p.anvil(&["complete", "src/broken.anv", "3", "5"]);
    assert_eq!(broken.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&broken.stderr).contains("fix the syntax error first"));
}

#[test]
fn lsp_serves_over_stdio() {
    use std::io::{Read, Write};
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .arg("lsp")
        .current_dir(root())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for body in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ] {
        write!(input, "Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    }
    drop(input);
    let mut out = String::new();
    child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
    assert!(child.wait().unwrap().success(), "{out}");
    assert!(out.contains(r#""positionEncoding":"utf-16""#), "{out}");
    assert!(out.contains(r#""id":2,"jsonrpc":"2.0","result":null"#), "{out}");
}

#[test]
fn outline_lists_items_without_checking() {
    let v = json_of(&anvil(&["outline", "examples/orders.anv", "--json"]));
    let items = v["items"].as_array().unwrap();
    let names: Vec<&str> = items.iter().map(|i| i["name"].as_str().unwrap()).collect();
    assert_eq!(&names[..4], &["kg", "Product", "Line", "Shipping"], "{v}");
    let f = items.iter().find(|i| i["name"] == "line_total").unwrap();
    assert_eq!(f["signature"], "fn line_total(catalog: [Product], line: Line) -> Result[i64, str]");
    // A file with type errors still has an outline.
    assert!(anvil(&["outline", "tests/errors/E0400_missing_arm.anv"]).status.success());
}

#[test]
fn fix_applies_mechanical_fixes_until_clean() {
    let tmp = std::env::temp_dir().join(format!("anvil_cli_fix_{}", std::process::id()));
    std::fs::create_dir_all(&tmp).unwrap();
    let clean = tmp.join("clean.anv");
    std::fs::copy(root().join("tests/errors/E0303_print_args.anv"), &clean).unwrap();
    let out = anvil(&["fix", clean.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stdout));
    assert!(anvil(&["check", clean.to_str().unwrap()]).status.success());
    // Errors that need a decision stay, and fix says so.
    let stuck = tmp.join("stuck.anv");
    std::fs::copy(root().join("tests/errors/E0400_missing_arm.anv"), &stuck).unwrap();
    let before = std::fs::read(&stuck).unwrap();
    let out = anvil(&["fix", stuck.to_str().unwrap(), "--json"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(json_of(&out)["diagnostics"][0]["code"], "E0400");
    assert_eq!(std::fs::read(&stuck).unwrap(), before, "a changes_meaning fix was applied");
    let _ = std::fs::remove_dir_all(&tmp);
}

/// A long chain of `||` is checked and run: each `||` is one level of nesting, and 300 of them
/// overflowed the checker's stack until v0.106.
#[test]
fn long_chains_do_not_overflow_the_stack() {
    let terms: Vec<String> = (0..3000).map(|i| format!("m == \"w{i}\"")).collect();
    let text = format!(
        "fn f(m: str) -> bool {{\n    return {};\n}}\n\nfn main() uses io {{\n    print(\"{{f(\"w2999\")}}\");\n}}\n",
        terms.join(" || ")
    );
    let dir = std::env::temp_dir().join(format!("anvil-long-chain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("chain.anv");
    std::fs::write(&path, text).unwrap();
    let p = path.to_str().unwrap();
    let checked = anvil(&["check", p]);
    assert!(checked.status.success(), "check: {}", String::from_utf8_lossy(&checked.stderr));
    let ran = anvil(&["run", p]);
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "true\n", "run: {}", String::from_utf8_lossy(&ran.stderr));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn run_stops_at_the_step_limit() {
    let out = anvil(&["run", "tests/programs/panic_index.anv", "--max-steps", "5"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("step limit"));
    let out = anvil(&["test", "tests/test_blocks.anv", "--max-steps", "1", "--json"]);
    assert_eq!(json_of(&out)["passed"], 0);
}

/// A scratch project in the temp directory.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("anvil_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        Scratch(dir)
    }
    fn write(&self, rel: &str, text: &str) {
        let path = self.0.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    fn anvil(&self, args: &[&str]) -> Output {
        anvil_in(&self.0, args)
    }
    fn json(&self, args: &[&str]) -> serde_json::Value {
        let mut a = args.to_vec();
        a.push("--json");
        json_of(&self.anvil(&a))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const HELLO: &str = "fn main() uses io {\n    print(\"hello\");\n}\n";

fn hello_project(name: &str) -> Scratch {
    let p = Scratch::new(name);
    p.write("anvil.toml", "[project]\nname = \"hello\"\nfiles = [\"src/*.anv\"]\n");
    p.write("src/hello.anv", HELLO);
    p.write(
        "src/maths.anv",
        "fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"twice\" {\n    assert(twice(2) == 4);\n}\n",
    );
    p.write("docs/ROADMAP.md", "# Roadmap\n\n## M1: Start\n- [x] Hello\n\n## M2: Next\n- [ ] Maths\n- [ ] More\n");
    p
}

#[test]
fn hardware_code_runs_on_raw_memory_it_made_and_sealed_functions_are_listed() {
    let p = hello_project("hardware");
    // The interpreter's raw memory is the regions made, with a free page after each: reading past
    // one is a panic naming the address, where native code would read whatever is there.
    p.write(
        "src/over.anv",
        "fn main() uses io, hw {\n    let r: i64 = raw_region(4096);\n    store8(at: r + 4095, value: 1);\n    print(load8(r + 4095));\n    print(load16(r + 4095));\n}\n",
    );
    let out = p.anvil(&["run", "src/over.anv"]);
    assert_eq!(out.status.code(), Some(101));
    assert_eq!(String::from_utf8_lossy(&out.stdout), "1\n");
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(
        err.contains(
            "panic: load16 at 0x10000fff, which is not raw memory (raw_region makes it), at src/over.anv:5:11"
        ),
        "{err}"
    );
    std::fs::remove_file(p.0.join("src/over.anv")).unwrap();
    // A sealed function's callers need not declare hw; verify lists it to be read.
    p.write(
        "src/dev.anv",
        "sealed fn status(regs: i64) -> i64 {\n    return load32(regs + 16);\n}\n\ntest \"status reads its register\" uses hw {\n    let regs: i64 = raw_region(32);\n    store32(at: regs + 16, value: 5);\n    assert(status(regs) == 5);\n}\n",
    );
    let outline = p.json(&["outline", "src/dev.anv"]);
    assert_eq!(outline["items"][0]["sealed"], true, "{outline}");
    let out = p.anvil(&["verify", "--json"]);
    let v = json_of(&out);
    assert_eq!(v["sealed"], serde_json::json!([{ "file": "src/dev.anv", "at": "1:11", "function": "status" }]), "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["verify"]).stdout).to_string();
    assert!(
        text.contains("sealed: src/dev.anv:1:11 `status` uses hw behind a signature that does not say so"),
        "{text}"
    );
}

/// `--target` compiles a freestanding build, its assembly with it, and links it: with a linker script
/// into an ELF that runs on Linux with no C library (the embedding is tests/freestanding's, one of the
/// program's own C files); without one into a single object, with only the hooks undefined. gcc
/// builds for its own machine, and GNU ld links, as clang and ld.lld would for another.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn freestanding_builds_compile_and_link_for_a_target() {
    let p = hello_project("target");
    let start = std::fs::read_to_string(root().join("tests/freestanding/no_libc_start.c")).unwrap();
    p.write("src/start.c", &format!("{start}\nint64_t embed_ready(void) {{ return 1; }}\n"));
    p.write("src/add.S", "    .text\n    .globl add3\nadd3:\n    lea (%rdi,%rsi), %rax\n    add %rdx, %rax\n    ret\n");
    p.write(
        "src/kernel.ld",
        "ENTRY(_start)\nSECTIONS\n{\n    . = 0x400000;\n    .text : { *(.text .text.*) }\n    .rodata : { *(.rodata .rodata.*) }\n    \
         .data : { *(.data .data.*) }\n    .bss : { *(.bss .bss.*) *(COMMON) }\n}\n",
    );
    let main = "extern \"add.S\" fn add3(a: i64, b: i64, c: i64) -> i64;\n\nfn main() uses io {\n    print(add3(a: 1, b: 2, c: 3));\n}\n";
    p.write("src/k.anv", &format!("extern \"start.c\" fn embed_ready() -> i64;\n\n{main}"));
    let build = |file: &str, out: &str, link: bool, cflags: &str| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_anvil"));
        cmd.current_dir(&p.0).env("CC", "cc").env("LD", "ld");
        cmd.args(["build", file, "--release", "--freestanding", "--target", "x86_64-unknown-none-elf", "-o", out]);
        cmd.args(["--cflags", cflags, "--json"]);
        if link {
            cmd.args(["--link", "src/kernel.ld"]);
        }
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        serde_json::from_slice::<serde_json::Value>(&out.stdout).unwrap()
    };
    let v = build("src/k.anv", "out/k", true, "-mno-red-zone");
    assert_eq!(v["linked"]["undefined"], serde_json::json!([]), "{v}");
    let run = Command::new(p.0.join("out/k/program.elf")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "6\n");
    assert_eq!(run.status.code(), Some(0));
    // With no script, one object: what it needs from outside is the hooks. Built as a kernel is, with
    // no floating point: a program with no f64 has a runtime with none (ANVIL_NO_FLOATS).
    p.write("src/m.anv", main);
    let v = build("src/m.anv", "out/m", false, "-mcmodel=kernel -mno-red-zone -mgeneral-regs-only");
    assert!(std::fs::read_to_string(p.0.join("out/m/anvil_platform.h")).unwrap().contains("#define ANVIL_NO_FLOATS 1"));
    assert!(p.0.join("out/m/program.o").is_file());
    let hooks: Vec<&str> = v["build"]["hooks"].as_array().unwrap().iter().map(|h| h.as_str().unwrap()).collect();
    let undefined: Vec<&str> =
        v["linked"]["undefined"].as_array().unwrap().iter().map(|h| h.as_str().unwrap()).collect();
    let mut want = hooks.clone();
    want.sort();
    assert_eq!(undefined, want, "{v}");
}

#[test]
fn kernel_lints_hold_kernel_modules_and_hardware_files() {
    let p = Scratch::new("kernel_lints");
    p.write(
        "anvil.toml",
        "[project]\nname = \"k\"\nfiles = [\"src/*.anv\"]\n\n[kernel]\nfiles = [\"src/core.anv\"]\nhardware = [\"src/mmio.anv\"]\n",
    );
    p.write(
        "src/mmio.anv",
        "pub fn status(regs: i64) -> i64 uses hw noalloc {\n    return load32(regs + 16);\n}\n\ntest \"status\" uses hw {\n    assert(status(raw_region(32)) == 0);\n}\n",
    );
    p.write(
        "src/core.anv",
        "pub fn depth(n: i64) -> i64 noalloc {\n    if n == 0 {\n        return 0;\n    }\n    return depth(n - 1) + 1;\n}\n\n\
         pub fn half(a: i64) -> i64 noalloc {\n    return to_i64(to_f64(a) * 0.5);\n}\n\n\
         pub fn grown(xs: [i64]) -> [i64] {\n    return xs + [1];\n}\n\n\
         fn peek(at: i64) -> i64 uses hw noalloc {\n    return load64(at);\n}\n\n\
         allow recursion \"a tree three levels deep\"\nfn walk(n: i64) -> i64 noalloc {\n    if n > 2 {\n        return n;\n    }\n    return walk(n + 1);\n}\n\n\
         allow float \"none here\"\nfn plain(n: i64) -> i64 noalloc {\n    return n;\n}\n\n\
         test \"all\" uses hw {\n    assert(depth(2) == 2 && half(4) == 2 && grown([]).len() == 1);\n    \
         assert(peek(raw_region(8)) == 0 && walk(0) == 3 && plain(1) == 1);\n}\n",
    );
    // Not a kernel module: recursion is fine here, raw access is not.
    p.write(
        "src/app.anv",
        "fn count(n: i64) -> i64 {\n    if n == 0 {\n        return 0;\n    }\n    return count(n - 1) + 1;\n}\n\n\
         fn byte(at: i64) -> i64 uses hw {\n    return load8(at);\n}\n\n\
         test \"app\" uses hw {\n    assert(count(3) == 3 && byte(raw_region(1)) == 0);\n}\n",
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let open: Vec<(String, String, String, String)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            let s = |k: &str| f[k].as_str().unwrap_or("").to_string();
            (s("check"), s("file"), s("at"), s("message"))
        })
        // The kernel lints and stale allows; the fresh project's usage, API and docs are its own.
        .filter(|f| ["recursion", "float", "allocating", "unbounded", "hardware", "allow"].contains(&f.0.as_str()))
        .collect();
    let has = |check: &str, file: &str, at: &str, words: &str| {
        open.iter().any(|(c, f, a, m)| c == check && f == file && a == at && m.contains(words))
    };
    assert!(has("recursion", "src/core.anv", "1:8", "(depth -> depth)"), "{open:?}");
    assert!(has("float", "src/core.anv", "8:8", "`half` uses f64"), "{open:?}");
    assert!(has("allocating", "src/core.anv", "12:8", "`grown` is pub and does not promise noalloc"), "{open:?}");
    assert!(has("unbounded", "src/core.anv", "12:8", "`grown` is pub and has no `steps` bound"), "{open:?}");
    assert!(has("unbounded", "src/core.anv", "1:8", "`depth` is pub"), "{open:?}");
    assert!(has("hardware", "src/core.anv", "16:4", "`peek` calls `load64`"), "{open:?}");
    assert!(has("allow", "src/core.anv", "29:4", "`allow float`"), "{open:?}");
    assert!(has("hardware", "src/app.anv", "8:4", "`byte` calls `load8`"), "{open:?}");
    // What the lints leave alone: an allowed recursion, recursion outside the kernel, the hardware file.
    assert!(
        !open.iter().any(|o| o.3.contains("`walk`") || o.3.contains("`count`") || o.1 == "src/mmio.anv"),
        "{open:?}"
    );
    // depth, half and grown are pub with no steps bound.
    assert_eq!(open.len(), 9, "{open:?}");
    // The lists name project files.
    p.write("anvil.toml", "[project]\nname = \"k\"\nfiles = [\"src/*.anv\"]\n\n[kernel]\nfiles = [\"lib/core.anv\"]\n");
    let out = p.anvil(&["verify"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("[kernel] files `lib/core.anv` matches no file"), "{out:?}");
}

#[test]
fn bounds_are_held_on_every_call_the_tests_make() {
    // Generated arguments cannot stand in for memory, so these bounds are checked only where the
    // tests call the functions: `total`'s holds, `slow`'s is broken on its second call.
    let p = Scratch::new("bounds_in_tests");
    p.write("anvil.toml", "[project]\nname = \"k\"\nfiles = [\"src/*.anv\"]\n\n[kernel]\nfiles = [\"src/k.anv\"]\n");
    p.write(
        "src/k.anv",
        r#"/// The sum of the first `n` words at `base`.
pub fn total(base: i64, n: i64) -> i64 uses hw noalloc
    steps 10 * n + 10
{
    var sum: i64 = 0;
    for i in 0..n {
        sum = sum + load64(base + 8 * i);
    }
    return sum;
}

/// The same, promising too little.
pub fn slow(base: i64, n: i64) -> i64 uses hw noalloc
    steps n + 3
{
    var sum: i64 = 0;
    for i in 0..n {
        sum = sum + load64(base + 8 * i);
    }
    return sum;
}

test "tables" uses hw {
    let t: i64 = raw_region(64);
    assert(total(base: t, n: 4) == 0 && total(base: t, n: 8) == 0);
    assert(slow(base: t, n: 0) == 0 && slow(base: t, n: 3) == 0);
}
"#,
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/k.anv").unwrap().clone();
    let contract =
        |name: &str| file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == name).unwrap().clone();
    let total = contract("total");
    assert_eq!(total["status"], "tested", "{total}");
    assert_eq!(total["calls"], 2, "{total}");
    let slow = contract("slow");
    assert_eq!(slow["status"], "exceeded", "{slow}");
    assert_eq!(
        (slow["test"].as_str(), slow["call"].as_u64(), slow["bound"].as_u64()),
        (Some("tables"), Some(2), Some(6))
    );
    let found: Vec<String> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "contract" || f["check"] == "unbounded")
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].contains("`slow` used 9 steps in test \"tables\" (its 2nd call there, for base: "), "{found:?}");
    assert!(found[0].contains(", n: 3), over its steps bound of 6"), "{found:?}");
    // With a bound that holds, nothing is found; the counts the tests report are what they were.
    let before = file["usage"].clone();
    p.write(
        "src/k.anv",
        &std::fs::read_to_string(p.0.join("src/k.anv")).unwrap().replace("steps n + 3", "steps 10 * n + 10"),
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    assert!(!v["open"].as_array().unwrap().iter().any(|f| f["check"] == "contract"), "{v}");
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/k.anv").unwrap().clone();
    assert_eq!(file["usage"], before);
}

#[test]
fn layouts_are_imported_like_types_and_outlined() {
    let p = hello_project("layouts");
    p.write(
        "src/dev.anv",
        "pub layout Desc {\n    addr: 64 at 0,\n    len: 32 at 8,\n}\n\npub bits Flags {\n    ready: 1 at 0,\n}\n\nbits Hidden {\n    x: 1 at 0,\n}\n",
    );
    p.write(
        "src/main.anv",
        "import dev.{Desc, Flags};\n\nfn main() uses io, hw {\n    let at: i64 = raw_region(Desc.size());\n    Desc.set_len(at: at, value: Flags.with_ready(word: 40, value: 1));\n    print(Desc.len(at));\n}\n",
    );
    let out = p.anvil(&["run", "src/main.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "41\n", "{}", String::from_utf8_lossy(&out.stderr));
    // A layout that is not pub stays in its module.
    p.write("src/peek.anv", "import dev.{Hidden};\n\nfn main() uses io {\n    print(Hidden.x(1));\n}\n");
    let (ok, v) = check_json(p.0.join("src/peek.anv").to_str().unwrap());
    assert!(!ok && v["diagnostics"][0]["code"] == "E0603", "{v}");
    let outline = p.json(&["outline", "src/dev.anv"]);
    let items = outline["items"].as_array().unwrap();
    assert_eq!((items[0]["kind"].as_str(), items[1]["kind"].as_str()), (Some("layout"), Some("bits")), "{outline}");
    assert_eq!(items[0]["fields"][1], serde_json::json!({ "name": "len", "width": 32, "offset": 8 }));
}

#[test]
fn goldens_record_and_review_on_a_project() {
    let p = hello_project("project");
    let list = p.json(&["list"]);
    assert_eq!(list["files"].as_array().unwrap().len(), 2, "{list}");

    // No golden yet: a loud failure that says how to approve one.
    let missing = p.anvil(&["golden", "check", "--json"]);
    assert_eq!(missing.status.code(), Some(1));
    assert_eq!(json_of(&missing)["results"][0]["status"], "missing");
    let approved = p.json(&["golden", "approve", "src/hello.anv"]);
    assert_eq!(approved["stdout"], "hello\n", "{approved}");
    assert_eq!(approved["change"], "new");
    assert!(p.anvil(&["golden", "check"]).status.success());

    // Clean verify, then a regression opens a finding and fixing it resolves it.
    assert!(p.anvil(&["usage", "approve"]).status.success());
    assert!(p.anvil(&["verify"]).status.success());
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"hullo\");\n}\n");
    let broken = p.anvil(&["verify", "--json"]);
    assert_eq!(broken.status.code(), Some(1));
    let v = json_of(&broken);
    assert_eq!(v["open"][0]["check"], "golden", "{v}");
    assert!(v["open"][0]["message"].as_str().unwrap().contains("printed `hullo`, approved `hello`"), "{v}");
    let id = v["open"][0]["id"].clone();
    p.write("src/hello.anv", HELLO);
    let fixed = p.json(&["verify"]);
    assert_eq!(fixed["findings"]["resolved"], serde_json::json!([id]), "{fixed}");

    // Compile errors become findings with their code and position.
    p.write("src/maths.anv", "fn twice(n: i64) -> i64 {\n    return n * 2.0;\n}\n");
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let open = v["open"].as_array().unwrap();
    assert_eq!(open.len(), 1, "{v}");
    assert_eq!((open[0]["check"].as_str(), open[0]["at"].as_str()), (Some("E0300"), Some("2:12")));
    let findings = p.json(&["record", "query", "findings"]);
    assert_eq!(findings["findings"].as_array().unwrap().len(), 2, "the resolved one stays in the history");
    assert_eq!(p.json(&["record", "query", "--open"])["findings"].as_array().unwrap().len(), 1);
    assert_eq!(p.json(&["record", "query", "runs"])["runs"].as_array().unwrap().len(), 4);

    // Milestones from the roadmap, a decision, and the export.
    let imported = p.json(&["record", "import-roadmap"]);
    assert_eq!(imported["current"]["id"], "M2", "{imported}");
    assert!(p.anvil(&["record", "status", "M2.2", "dropped"]).status.success());
    assert_eq!(p.anvil(&["record", "status", "M9", "done"]).status.code(), Some(2));
    assert_eq!(p.anvil(&["record", "status", "M2.1", "finished"]).status.code(), Some(2));
    assert!(p.anvil(&["record", "decide", "Keep it small", "One file per idea."]).status.success());
    let md = String::from_utf8(p.anvil(&["record", "export"]).stdout).unwrap();
    assert!(md.contains("- [-] M2.2 More"), "{md}");
    assert!(md.contains("Keep it small.** One file per idea."), "{md}");
    assert!(md.contains("[E0300]"), "{md}");

    // The review sheet: written to out/review.md, failing while a finding is open.
    let review = p.anvil(&["review", "--json"]);
    assert_eq!(review.status.code(), Some(1));
    let sheet = std::fs::read_to_string(p.0.join("out/review.md")).unwrap();
    for want in
        ["# hello: review sheet", "current milestone: M2 Next", "`src/maths.anv`", "## Sign-off", "Keep it small"]
    {
        assert!(sheet.contains(want), "review sheet lacks `{want}`:\n{sheet}");
    }
}

#[test]
fn project_files_are_loud() {
    let p = hello_project("loud");
    let out = p.anvil(&["golden", "check", "../elsewhere.anv"]);
    assert_eq!(out.status.code(), Some(2));
    p.write("anvil.toml", "[project]\nname = \"x\"\nfiles = [\"src/*.anv\"]\nfiels = []\n");
    let out = p.anvil(&["list"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fiels"), "{}", String::from_utf8_lossy(&out.stderr));
    p.write("anvil.toml", "[project]\nname = \"x\"\nfiles = [\"lib/*.anv\"]\n");
    assert!(String::from_utf8_lossy(&p.anvil(&["list"]).stderr).contains("matches no file"));
    std::fs::remove_file(p.0.join("anvil.toml")).unwrap();
    let out = p.anvil(&["verify"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("[project]"), "the error shows a starting anvil.toml");
}

#[test]
fn trace_shows_calls_returns_and_prints_in_order() {
    let v = json_of(&anvil(&["trace", "examples/projectile.anv", "--limit", "6", "--json"]));
    let e = &v["events"];
    assert_eq!((e[0]["call"].as_str(), e[0]["depth"].as_u64()), (Some("main"), Some(1)), "{v}");
    assert_eq!(e[1]["call"], "flight_steps");
    assert_eq!(e[1]["args"], "start: Body { mass: 0.43[kg], height: 0.0[m], speed: 20.0[m/s] }, dt: 0.01[s]");
    assert_eq!((e[3]["return"].as_str(), e[3]["value"].as_str()), (Some("weight"), Some("-4.2183[kg*m/s^2]")));
    assert_eq!(e.as_array().unwrap().len(), 6);
    assert_eq!((v["limit"].as_u64(), v["dropped"].as_u64()), (Some(6), Some(1630)), "{v}");
    assert_eq!(v["end"], serde_json::json!({ "exit": 0 }));
    // Steps, not time: the same trace every run.
    assert_eq!(json_of(&anvil(&["trace", "examples/projectile.anv", "--limit", "6", "--json"])), v);

    // `only` keeps those functions' calls; prints are always kept. A test can be traced too.
    let v = json_of(&anvil(&["trace", "examples/orders.anv", "--only", "money", "--json"]));
    let events = v["events"].as_array().unwrap();
    assert!(events.iter().all(|e| e.get("call").is_none_or(|c| c == "money")), "{v}");
    assert!(events.iter().any(|e| e.get("call").is_some()) && events.iter().any(|e| e.get("print").is_some()), "{v}");
    let t = json_of(&anvil(&["trace", "examples/orders.anv", "--test", "pickup is free", "--json"]));
    assert_eq!(t["run"], "test \"pickup is free\"");
    assert_eq!(t["end"], serde_json::json!({ "passed": true }));

    // A panic ends the timeline; it is what was observed, not a failure of trace.
    let out = anvil(&["trace", "tests/programs/panic_index.anv"]);
    assert!(out.status.success());
    let text = String::from_utf8(out.stdout).unwrap();
    assert!(text.contains("       5    | 0: 10\n"), "{text}");
    assert!(text.ends_with("end: panic: index 3 out of bounds for length 3 at tests/programs/panic_index.anv:5:22\n"));

    // Loud about what it cannot do.
    for (args, want) in [
        (
            vec!["trace", "examples/orders.anv", "--test", "nope"],
            "no test \"nope\"; its tests: \"money keeps two digits\"",
        ),
        (vec!["trace", "examples/orders.anv", "--only", "fnd"], "did you mean `find`?"),
        (vec!["trace", "examples/orders.anv", "--limit", "0"], "at least 1"),
        (vec!["profile", "tests/programs/arith.anv", "--test", "x"], "its tests: it has none"),
    ] {
        let out = anvil(&args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(err.contains(want), "{args:?}: {err}");
    }
}

#[test]
fn trace_writes_values_as_anvil_source_and_cuts_long_ones() {
    let p = Scratch::new("values");
    p.write(
        "v.anv",
        r#"enum Shape {
    Circle(radius: f64),
    Rect(width: f64, height: f64),
    Empty,
}

struct Box {
    label: str,
    sizes: [i64],
    shape: Shape,
}

fn keep(b: Box, maybe: Option[i64], shapes: [Shape]) -> Result[i64, str] {
    match maybe {
        Some(value) => {
            if value == shapes.len() {
                return Ok(value);
            }
        }
        None => {}
    }
    return Err(b.label);
}

fn main() {
    var sizes: [i64] = [];
    for i in 0..20 {
        sizes.push(i);
    }
    let b: Box = Box { label: "a \"quoted\"\nlabel", sizes: sizes, shape: Shape.Circle(1.5) };
    let shapes: [Shape] = [Shape.Rect(width: 1.0, height: 2.0), Shape.Empty];
    let r: Result[i64, str] = keep(b: b, maybe: Some(3), shapes: shapes);
    match r {
        Ok(value: _) => {}
        Err(error: _) => {}
    }
}
"#,
    );
    let v = p.json(&["trace", "v.anv", "--only", "keep"]);
    assert_eq!(
        v["events"][0]["args"],
        r#"b: Box { label: "a \"quoted\"\nlabel", sizes: [0, 1, 2, 3, 4, 5, 6, 7, ... 12 more], shape: Shape.Circle(1.5) }, maybe: Some(3), shapes: [Shape.Rect(width: 1.0, height: 2.0), Shape.Empty]"#,
        "{v}"
    );
    assert_eq!(v["events"][1]["value"], r#"Err("a \"quoted\"\nlabel")"#);

    p.write(
        "long.anv",
        r#"fn echo(s: str) -> str {
    return s;
}

fn main() -> i64 {
    var s: str = "";
    for _i in 0..300 {
        s = s + "x";
    }
    let t: str = echo(s);
    return t.len() - 300;
}
"#,
    );
    let v = p.json(&["trace", "long.anv", "--only", "echo"]);
    assert_eq!(v["events"][0]["args"], format!("s: \"{}\" ... 220 more bytes", "x".repeat(80)), "{v}");

    p.write(
        "map.anv",
        r#"fn total(m: Map[str, i64]) -> i64 {
    var sum: i64 = 0;
    for v in m.values() {
        sum = sum + v;
    }
    return sum;
}

fn main() -> i64 {
    let empty: Map[str, i64] = [:];
    return total(["b": 2, "a": 1]) - 3 + total(empty);
}
"#,
    );
    let v = p.json(&["trace", "map.anv", "--only", "total"]);
    assert_eq!(v["events"][0]["args"], r#"m: ["a": 1, "b": 2]"#, "{v}");
    assert_eq!(v["events"][2]["args"], "m: [:]", "{v}");
}

#[test]
fn profile_counts_calls_and_steps_per_function() {
    let v = json_of(&anvil(&["profile", "tests/programs/recursion.anv", "--json"]));
    let f = |name: &str| v["functions"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap().clone();
    assert_eq!((f("fib")["calls"].as_u64(), f("fib")["steps"].as_u64()), (Some(21891), Some(43782)), "{v}");
    // A recursive function's own nested calls count once in its total; main's total is the run.
    assert_eq!(f("main")["steps"], v["steps"]);
    assert_eq!(v["steps"], 53842);
    let own: u64 = v["functions"].as_array().unwrap().iter().map(|f| f["self_steps"].as_u64().unwrap()).sum();
    assert_eq!(own, 53842, "own steps add up to the whole run");
    assert_eq!(v["functions"][0]["name"], "fib", "most expensive first");
    let t = json_of(&anvil(&["profile", "examples/orders.anv", "--test", "money keeps two digits", "--json"]));
    assert_eq!(t["functions"].as_array().unwrap().len(), 1, "{t}");
    assert!(t["not_run"].as_array().unwrap().contains(&serde_json::json!("find")));
}

#[test]
fn profile_and_trace_run_a_property_test_on_its_cases() {
    // Round twelve: run once with no inputs, `xs.len()` met an empty value and the interpreter
    // crashed ("len of Void").
    let p = hello_project("property_profile");
    p.write(
        "src/sum.anv",
        r#"fn total(xs: [i64]) -> i64 {
    var t: i64 = 0;
    for x in xs {
        t = t.wrapping_add(x);
    }
    return t;
}

test "the total of a list and its double" for all xs: [i64] {
    assert(total(xs + xs) == total(xs).wrapping_mul(2));
    assert(xs.len() >= 0);
}
"#,
    );
    let name = "the total of a list and its double";
    let v = json_of(&p.anvil(&["profile", "src/sum.anv", "--test", name, "--json"]));
    assert_eq!(v["end"], serde_json::json!({ "passed": true, "cases": 100 }), "{v}");
    let total = v["functions"].as_array().unwrap().iter().find(|f| f["name"] == "total").unwrap().clone();
    assert_eq!(total["calls"], 200, "two calls in each of the 100 cases: {v}");
    let out = p.anvil(&["trace", "src/sum.anv", "--test", name, "--limit", "3"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("the test passed on 100 generated cases"), "{text}");
}

#[test]
fn a_failed_assert_says_where_values_part_and_which_part_of_an_and() {
    // Round thirteen: bytes in a struct were cut at 8 on both sides, before where they part, and
    // `assert(a && b)` did not say which was false.
    let p = hello_project("assert_where");
    p.write(
        "src/where.anv",
        r#"struct Report {
    out: bytes,
    code: i64,
}

fn report(s: str) -> Report {
    return Report { out: s.to_bytes(), code: 0 };
}

test "bytes in a struct" {
    assert(report("-\n.\n/\n0\n9\nZ\n_\na\nab\n") == report("-\n.\n/\n0\n9\nZ\n_\nb\nab\n"));
}

test "a map" {
    let m: Map[str, i64] = ["a": 1, "b": 2];
    assert(m == ["a": 1, "b": 3]);
}

test "an and" {
    let n: i64 = 812;
    assert(n > 0 && n == 811 && n < 1000);
}

test "an and stops at the first false part" {
    var xs: [i64] = [1];
    assert(xs.len() == 2 && xs.pop() == 1);
}

test "bytes in order" {
    assert(b"b" < b"a");
}
"#,
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/where.anv"]).stdout).to_string();
    assert!(out.contains(r#"first difference at field out, byte 14: ...b".\n/\n0\n9\nZ\n_\na\nab\n" and ...b".\n/\n0\n9\nZ\n_\nb\nab\n""#), "{out}");
    assert!(out.contains("first difference at key \"b\": 2 and 3"), "{out}");
    assert!(out.contains("assertion failed at src/where.anv:21:5: n == 811, in n > 0 && n == 811 && n < 1000\n  left:  812\n  right: 811"), "{out}");
    assert!(out.contains("xs.len() == 2, in xs.len() == 2 && xs.pop() == 1\n  left:  1\n  right: 2"), "{out}");
    // An assert compares bytes in their order: this one is false.
    assert!(out.contains("FAIL \"bytes in order\""), "{out}");
    // Natively each part runs too: the backends agree on which tests fail.
    let native = String::from_utf8_lossy(&p.anvil(&["test", "src/where.anv", "--native"]).stdout).to_string();
    assert!(!native.contains("disagree") && native.contains("0 passed, 5 failed"), "{native}");
}

#[test]
fn smaller_things_round_fourteen_asked_for() {
    let p = hello_project("round_fourteen");
    // A failure inside a helper also says where in the test it was called from.
    p.write(
        "src/helper.anv",
        "fn hits(n: i64) -> i64 {\n    if n < 0 {\n        panic(\"a bad pattern in a test\");\n    }\n    return n;\n}\n\n\
         test \"many calls\" {\n    assert(hits(1) == 1);\n    assert(hits(-2) == 0);\n}\n",
    );
    p.write(
        "src/pick.anv",
        "pub fn pick(fold: bool) -> i64 {\n    if fold {\n        return 1;\n    }\n    return 0;\n}\n\n\
         test \"pick\" {\n    assert(pick(true) == 1);\n}\n",
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/helper.anv"]).stdout).to_string();
    assert!(out.contains("called from the test at src/helper.anv:10:12"), "{out}");
    // A condition with no operator is negated by mutate.
    let v = json_of(&p.anvil(&["mutate", "src/pick.anv", "--json"]));
    let negated = v["mutants"].as_array().unwrap().iter().find(|m| m["from"] == "fold" && m["to"] == "!fold");
    assert_eq!(negated.map(|m| m["status"].clone()), Some(serde_json::json!("killed")), "{v}");
    // Each case not approved yet is listed with what it is given and what it prints now.
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"{args().len()} {read_stdin().len()}\");\n}\n");
    assert!(p.anvil(&["golden", "add", "src/hello.anv", "two", "--", "a", "b"]).status.success());
    assert!(p.anvil(&["golden", "add", "src/hello.anv", "fed", "--stdin-text", "abc"]).status.success());
    let out = String::from_utf8_lossy(&p.anvil(&["golden", "check", "src/hello.anv"]).stdout).to_string();
    assert!(out.contains("  case `two`: `a` `b`\n"), "{out}");
    assert!(out.contains("  case `fed`: no arguments, 3 byte(s) of stdin\n"), "{out}");
    assert!(out.contains("    | 2 0\n") && out.contains("    | 0 3\n"), "{out}");
    // One program timed in two modes is told apart by its arguments.
    let out = String::from_utf8_lossy(
        &p.anvil(&["compare", "src/hello.anv", "src/hello.anv", "--rounds", "3", "--", "x", "--", "y", "z"]).stdout,
    )
    .to_string();
    assert!(out.contains("src/hello.anv -- x: ") && out.contains("src/hello.anv -- y z: "), "{out}");
}

/// The sums of `lens`, built in what it is handed, and callers that read what they handed it again:
/// at the top of a loop, in an `else`, and after an `if` whose other branch reads it.
const LATER_READ: &str = "// The sums of lens, built in what it is handed.\nfn breaks(lens: [i64]) -> [i64] {\n    var acc: [i64] = lens;\n    for i in 1..acc.len() {\n        acc[i] = acc[i] + acc[i - 1];\n    }\n    return acc;\n}\n\nfn main() uses io {\n    let lens: [i64] = [3, 1, 4, 1, 5, 9, 2, 6];\n    var total: i64 = 0;\n    for round in 0..args().len() {\n        total = total + lens[round];\n        let sums: [i64] = breaks(lens);\n        total = total + sums[7];\n    }\n    let other: [i64] = [1, 2];\n    let s2: [i64] = breaks(other);\n    if total > 5 {\n        print(\"big\");\n    } else {\n        print(\"{other[0]}\");\n    }\n    if total > 1000 {\n        print(\"{lens[0]}\");\n    } else {\n        let s3: [i64] = breaks(lens);\n        print(\"{s3[0]}\");\n    }\n    print(\"{total} {s2[1]} {lens[1]}\");\n}\n";

#[test]
fn what_round_fifteen_left() {
    let p = hello_project("round_fifteen_left");
    // Bytes take text, numbers and single bytes onto their end; a byte out of range panics on
    // both backends with one message.
    p.write(
        "src/out.anv",
        "fn main() uses io {\n    var out: bytes = b\"\";\n    for i in 0..3 {\n        out = out + \"{i * 10}\" + (250 + i).to_byte();\n    }\n    let one: bytes = 65.to_byte() + \"bc\";\n    print(out.hex());\n    print(one.hex());\n    let n: i64 = out.len() * 100;\n    let bad: bytes = n.to_byte();\n    print(\"never {bad.len()}\");\n}\n",
    );
    let out = p.anvil(&["run", "src/out.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "30fa3130fb3230fc\n416263\n");
    let panic = "to_byte of 800, which is not a byte (0..=255), at src/out.anv:10:22";
    assert!(String::from_utf8_lossy(&out.stderr).contains(panic), "{out:?}");
    assert!(p.anvil(&["build", "src/out.anv", "-o", "out/out.exe"]).status.success());
    let native = Command::new(p.0.join("out/out.exe")).output().unwrap();
    assert_eq!(native.stdout, out.stdout);
    assert!(String::from_utf8_lossy(&native.stderr).contains(panic), "{native:?}");
    // Variants of one i64 each share one slot: 10,000 of them peak at 16 bytes each, not 48.
    p.write(
        "src/ops.anv",
        "enum Op {\n    Push(n: i64),\n    Jump(to: i64),\n    Load(at: i64),\n    Store(at: i64),\n    Halt,\n}\n\nfn main() uses io {\n    var ops: [Op] = [];\n    for i in 0..10000 {\n        ops.push(Op.Push(i));\n    }\n    print(\"{ops.len()}\");\n}\n",
    );
    let v = p.json(&["measure", "src/ops.anv", "--native-only"]);
    let peak = v["programs"][0]["native"]["peak"].as_u64().unwrap();
    assert!((16 * 10000..20 * 16384).contains(&peak), "{v}");
    // profile names the line that reads a value again, in an `else` and in a loop's next round;
    // `--golden` runs main as a case does.
    p.write("src/later.anv", LATER_READ);
    assert!(p.anvil(&["golden", "add", "src/later.anv", "two", "--", "a", "b"]).status.success());
    let out = String::from_utf8_lossy(&p.anvil(&["profile", "src/later.anv", "--golden", "two"]).stdout).to_string();
    assert!(
        out.contains(
            "`lens` is not moved there: it is read again later, at src/later.anv:14 (in the loop's next round): \
             total = total + lens[round];"
        ),
        "{out}"
    );
    assert!(
        out.contains("`other` is not moved there: it is read again later, at src/later.anv:23: print(\"{other[0]}\");"),
        "{out}"
    );
    // Not the read in the `if`'s other branch, which this call's branch never reaches.
    assert!(
        out.contains(
            "`lens` is not moved there: it is read again later, at src/later.anv:31: \
             print(\"{total} {s2[1]} {lens[1]}\");"
        ),
        "{out}"
    );
    let v = p.json(&["profile", "src/later.anv", "--golden", "two"]);
    assert!(v.to_string().contains("\"read_again_at\":\"src/later.anv:23\""), "{v}");
    // Without the case's arguments the loop does not run, and nothing is copied there.
    let out = String::from_utf8_lossy(&p.anvil(&["profile", "src/later.anv"]).stdout).to_string();
    assert!(!out.contains("lens[round]"), "{out}");
    let out = p.anvil(&["profile", "src/later.anv", "--golden", "nope"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("no golden case `nope`; its cases: two"), "{out:?}");
    // usage gives that command for a run that copies more than approved: approved while the
    // `else` did not read `other`, so `breaks` could take it over.
    p.write("src/later.anv", &LATER_READ.replace("print(\"{other[0]}\");", "print(\"small\");"));
    assert!(p.anvil(&["golden", "approve", "src/later.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve", "src/later.anv"]).status.success());
    p.write("src/later.anv", LATER_READ);
    assert!(p.anvil(&["golden", "approve", "src/later.anv"]).status.success());
    let out = String::from_utf8_lossy(&p.anvil(&["usage", "src/later.anv"]).stdout).to_string();
    assert!(
        out.contains(
            "    why: `anvil profile src/later.anv --golden two` names the calls that handed over a value still \
             shared, and the later read that kept each"
        ),
        "{out}"
    );
    assert!(out.contains("why: `anvil profile src/later.anv --golden main`"), "{out}");
}

#[test]
fn what_round_fifteen_asked_for() {
    let p = hello_project("round_fifteen");
    // A keyword where a name goes says so, once per item.
    p.write(
        "src/kw.anv",
        "fn f(n: i64) -> i64 {\n    var unit: i64 = -1;\n    if n > 2 {\n        unit = n * 2;\n    }\n    return unit + 1;\n}\n",
    );
    let v = p.json(&["check", "src/kw.anv"]);
    let ds = v["diagnostics"].as_array().unwrap();
    assert_eq!(ds.len(), 1, "{v}");
    assert!(ds[0]["message"].as_str().unwrap().contains("`unit`, which is a keyword and cannot be a name"), "{v}");
    assert!(ds[0].to_string().contains("it declares a unit of measure"), "{v}");
    // E0003 says how to write the least i64.
    p.write("src/least.anv", "fn main() uses io {\n    let x: i64 = -9223372036854775808;\n    print(\"{x}\");\n}\n");
    let v = p.json(&["check", "src/least.anv"]);
    assert!(v.to_string().contains("the least i64 is `-9223372036854775807 - 1`"), "{v}");
    // A passing test shows what it printed.
    p.write(
        "src/probe.anv",
        "fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"probe\" uses io {\n    print(\"found {twice(21)}\");\n    eprint(\"note\");\n    assert(twice(1) == 2);\n}\n",
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/probe.anv"]).stdout).to_string();
    assert!(out.contains("\"probe\" passed, and printed:\n  | found 42\n  ! note\n"), "{out}");
    let v = p.json(&["test", "src/probe.anv"]);
    assert_eq!(v["tests"][0]["output"], "found 42\n", "{v}");
    // E0303 offers the missing named arguments, with plain values, in parameter order.
    p.write(
        "src/args.anv",
        "fn fill(text: str, width: i64, prefix: str, justify: bool) -> i64 {\n    if justify {\n        return width + text.len() + prefix.len();\n    }\n    return width;\n}\n\nfn main() uses io {\n    let a: i64 = fill(width: 3, justify: true);\n    let b: i64 = fill(text: \"a\", width: 3);\n    print(\"{a} {b}\");\n}\n",
    );
    let v = p.json(&["check", "src/args.anv"]);
    let src = std::fs::read_to_string(p.0.join("src/args.anv")).unwrap();
    // Two left out at one place come as one edit, so no order of applying them swaps them.
    let wants = [
        "fill(text: \"\", width: 3, prefix: \"\", justify: true)",
        "fill(text: \"a\", width: 3, prefix: \"\", justify: false)",
    ];
    for (k, want) in wants.iter().enumerate() {
        let fix = &v["diagnostics"][k]["fixes"][0];
        let mut fixed = src.clone();
        let mut edits: Vec<&serde_json::Value> = fix["edits"].as_array().unwrap().iter().collect();
        edits.sort_by_key(|e| std::cmp::Reverse(e["range"]["start"]["offset"].as_u64().unwrap()));
        for e in edits {
            let (a, b) = (
                e["range"]["start"]["offset"].as_u64().unwrap() as usize,
                e["range"]["end"]["offset"].as_u64().unwrap() as usize,
            );
            fixed.replace_range(a..b, e["text"].as_str().unwrap());
        }
        assert!(fixed.contains(want), "{fixed}");
    }
    // eprint_raw writes bytes to stderr as they are.
    p.write("src/raw.anv", "fn main() uses io {\n    eprint_raw(b\"bad \\xff\\n\");\n}\n");
    let out = p.anvil(&["run", "src/raw.anv"]);
    assert_eq!(out.stderr, b"bad \xff\n");
    // A golden argument with a blank at an end is quoted, and runs as it was given.
    p.write("src/echo.anv", "fn main() uses io {\n    for a in args() {\n        print(\"[{a}]\");\n    }\n}\n");
    assert!(p.anvil(&["golden", "add", "src/echo.anv", "quoted", "--", "> ", "plain", "two\nlines"]).status.success());
    let input = std::fs::read_to_string(p.0.join("golden/src/echo.anv.quoted.in")).unwrap();
    assert_eq!(input, "arg-quoted: \"> \"\narg: plain\narg-quoted: \"two\\nlines\"\n");
    let out = String::from_utf8_lossy(&p.anvil(&["golden", "approve", "src/echo.anv"]).stdout).to_string();
    assert!(out.contains("[> ]\n[plain]\n[two\nlines]\n"), "{out}");
    // usage approve ends saying it approved.
    let out = String::from_utf8_lossy(&p.anvil(&["usage", "approve", "src/echo.anv"]).stdout).to_string();
    assert!(
        out.trim_end().ends_with("approved the usage of 1 file(s); `anvil usage` now finds them as approved"),
        "{out}"
    );
    // A doc above an allow whose reason goes on is kept; one above a run of constants covers it.
    p.write(
        "src/docs.anv",
        "// A machine about to run.\nallow mutants \"zeros only to have a value\"\n    \"and more\"\npub fn start(n: i64) -> i64 {\n    return n + 1;\n}\n\n// Instruction kinds.\npub const POP: i64 = 1;\npub const DUP: i64 = 2;\n\npub const LONE: i64 = 3;\n\ntest \"start\" {\n    assert(start(POP + DUP + LONE) == 7);\n}\n",
    );
    let out = String::from_utf8_lossy(&p.anvil(&["outline", "src/docs.anv"]).stdout).to_string();
    assert!(out.contains("// A machine about to run."), "{out}");
    let out = String::from_utf8_lossy(&p.anvil(&["verify"]).stdout).to_string();
    assert!(out.contains("[undocumented] pub const `LONE`"), "{out}");
    assert!(!out.contains("`DUP` has no doc") && !out.contains("`start` has no doc"), "{out}");
    // hot samples a parallel_map's work: it runs one worker, on the main thread.
    p.write(
        "src/par.anv",
        "fn work(n: i64) -> i64 {\n    var t: i64 = 0;\n    for i in 0..n {\n        t = (t * 31 + i) % 1000003;\n    }\n    return t;\n}\n\nfn main() uses io {\n    let xs: [i64] = [60000000, 60000000, 60000000, 60000000];\n    let ys: [i64] = xs.parallel_map(fn(n: i64) -> i64 {\n        return work(n);\n    });\n    print(\"{ys[0]}\");\n}\n",
    );
    let v = p.json(&["hot", "src/par.anv"]);
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows[0]["kind"], "function", "{v}");
    assert!(rows[0]["percent"].as_f64().unwrap() > 50.0, "{v}");
}

#[test]
fn what_round_fourteen_left() {
    let p = hello_project("round_fourteen_left");
    // A golden shows the bytes of each small file a run wrote: hex beside ASCII, or text.
    p.write(
        "src/pack.anv",
        "fn main() uses io, fs {\n    let _a: i64 = write_bytes(path: \"a.bin\", data: b\"LZS1\\x00\\xff\") else {\n        panic(\"a.bin\");\n    };\n    let _b: i64 = write_file(path: \"b.txt\", text: \"one\\n\\ttwo\\n\") else {\n        panic(\"b.txt\");\n    };\n    print(\"done\");\n}\n",
    );
    let out = p.anvil(&["golden", "approve", "src/pack.anv"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let golden = std::fs::read_to_string(p.0.join("golden/src/pack.anv.out")).unwrap();
    assert!(golden.contains("wrote: a.bin (6 bytes, fnv "), "{golden}");
    assert!(golden.contains(&format!("bytes: {:<47}  |LZS1..|\n", "4c 5a 53 31 00 ff")), "{golden}");
    assert!(golden.contains("text: one\ntext: \ttwo\n"), "{golden}");
    let ok = p.anvil(&["golden", "check", "src/pack.anv", "--native"]);
    assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stdout));
    // The bytes shown are checked against the length and hash: a hand edit fails loudly.
    std::fs::write(p.0.join("golden/src/pack.anv.out"), golden.replace("text: one", "text: One")).unwrap();
    let out = p.anvil(&["golden", "check", "src/pack.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("byte(s) shown for b.txt are not the file its length and hash name"), "{text}");
    // truncate needs a var and an array.
    p.write(
        "src/cut.anv",
        "fn main() uses io {\n    let xs: [i64] = [1, 2];\n    xs.truncate(1);\n    var s: str = \"ab\";\n    s.truncate(1);\n    print(\"{xs.len()} {s}\");\n}\n",
    );
    let v = p.json(&["check", "src/cut.anv"]);
    let codes: Vec<&str> = v["diagnostics"].as_array().unwrap().iter().filter_map(|d| d["code"].as_str()).collect();
    assert!(codes.contains(&"E0310") && codes.contains(&"E0406"), "{v}");
    // hot names the lines the time goes to, with their source.
    p.write(
        "src/spin.anv",
        "fn main() uses io {\n    let n: i64 = args()[0].parse_i64() else {\n        panic(\"a number\");\n    };\n    var t: i64 = 0;\n    for i in 0..n {\n        t = (t * 31 + i) % 1000003;\n    }\n    print(\"{t}\");\n}\n",
    );
    for release in [false, true] {
        let mut args = vec!["hot", "--json", "src/spin.anv"];
        if release {
            args.push("--release");
        }
        args.extend(["--", "300000000"]);
        let v = json_of(&p.anvil(&args));
        assert_eq!(v["ok"], true, "{v}");
        let top = &v["lines"][0];
        assert_eq!(top["at"], "src/spin.anv:7", "{v}");
        assert_eq!(top["text"], "t = (t * 31 + i) % 1000003;", "{v}");
        assert!(top["percent"].as_f64().unwrap() > 50.0, "{v}");
    }
    let out = String::from_utf8_lossy(&p.anvil(&["hot", "src/spin.anv", "--", "30000000"]).stdout).to_string();
    assert!(out.contains("By line,") && out.contains("src/spin.anv:7  t = (t * 31 + i) % 1000003;"), "{out}");
    // mutate says how long the unchanged runs took, and promises no time for the rest.
    let out = p.anvil(&["mutate", "src/maths.anv"]);
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(
        err.contains("the unchanged runs took ") && err.contains("every 15 s a line says how long is left"),
        "{err}"
    );
    assert!(!err.contains("at most about"), "{err}");
    // measure says its time is a wall clock, and gives the processor time beside it.
    let out =
        String::from_utf8_lossy(&p.anvil(&["measure", "src/spin.anv", "--native-only", "--", "10"]).stdout).to_string();
    assert!(out.contains("`ms` is a wall clock") && out.contains("cpu ms"), "{out}");
}

#[test]
fn mutate_lists_survivors_by_kind() {
    // Round thirteen read 86 survivors in one list to find the six that were real gaps.
    let p = hello_project("survivor_kinds");
    p.write(
        "src/kinds.anv",
        r#"pub fn noisy(n: i64) -> i64 {
    return n * 3;
}

pub fn label(n: i64) -> i64 {
    if n > 100 {
        return 1;
    }
    return 0;
}

pub fn unused(n: i64) -> i64 {
    return n + 7;
}

test "some" {
    let seen: i64 = noisy(3);
    assert(seen > 0);
    assert(label(5) == 0);
}
"#,
    );
    let out = p.anvil(&["mutate", "src/kinds.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let lost = text.find("whose value differed, but no test or golden looked at it").expect(&text);
    let never = text.find("whose value never differed in any test").expect(&text);
    let unreached = text.find("that no test or golden runs").expect(&text);
    assert!(lost < never && never < unreached, "the likeliest gaps first: {text}");
    let v = json_of(&p.anvil(&["mutate", "src/kinds.anv", "--json"]));
    for kind in ["lost", "never_differed", "unreached"] {
        assert!(v["survivor_kinds"][kind].as_u64().unwrap() > 0, "{kind}: {v}");
    }
    // Each in its own: `n * 3` gives another value no test asserts on; `n > 100` gives the same for
    // every input a test gives; `unused` runs in no test.
    let kind_of = |function: &str, from: &str| {
        v["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["function"] == function && m["from"] == from && m["status"] == "survived")
            .map(|m| m["kind"].as_str().unwrap().to_string())
    };
    assert_eq!(kind_of("noisy", "*").as_deref(), Some("lost"), "{v}");
    assert_eq!(kind_of("label", ">").as_deref(), Some("never_differed"), "{v}");
    assert_eq!(kind_of("unused", "+").as_deref(), Some("unreached"), "{v}");
}

#[test]
fn an_allow_reason_goes_on_over_several_lines() {
    // Round twelve: reasons of 180-230 columns, which the layout left on one line.
    let p = hello_project("allow_lines");
    let src = "allow untested \"kept for the next milestone, which reads it\"\n    \"from the record\"\n\
               pub fn half(n: i64) -> i64 {\n    return n / 2;\n}\n";
    p.write("src/half.anv", src);
    assert!(p.anvil(&["fmt", "--check", "src/half.anv"]).status.success(), "the pieces' layout is canonical");
    let v = p.json(&["outline", "src/half.anv"]);
    let reason = v.to_string();
    assert!(reason.contains("kept for the next milestone, which reads it from the record"), "{v}");
    // A piece not indented is laid out under the first.
    p.write("src/half.anv", &src.replace("\n    \"from", "\n\"from"));
    assert!(p.anvil(&["fmt", "src/half.anv"]).status.success());
    assert_eq!(std::fs::read_to_string(p.0.join("src/half.anv")).unwrap(), src);
}

#[test]
fn spec_prints_a_section_or_the_lines_about_a_topic() {
    // Round twelve: the 1439-line spec could only be read in pieces through a file.
    let v = json_of(&anvil(&["spec", "moves", "--json"]));
    assert_eq!(v["sections"], serde_json::json!(["Moves"]), "{v}");
    let text = v["spec"].as_str().unwrap();
    assert!(text.starts_with("### Moves\n") && !text.contains("\n### Function values"), "{text}");
    // A section holds its subsections, so one that matches too ("Building text" in "Text") is
    // not printed twice.
    let text = json_of(&anvil(&["spec", "text", "--json"]));
    assert_eq!(text["sections"], serde_json::json!(["Text", "Text of values"]), "{text}");
    assert_eq!(text["spec"].as_str().unwrap().matches("### Building text").count(), 1);
    // No heading holds it: the lines that do, under their sections.
    let found = json_of(&anvil(&["spec", "read_stdin", "--json"]));
    let sections: Vec<&str> =
        found["lines"].as_array().unwrap().iter().map(|l| l["section"].as_str().unwrap()).collect();
    assert!(sections.contains(&"Built-in functions"), "{found}");
    let none = anvil(&["spec", "zzqx"]);
    assert_eq!(none.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&none.stderr).contains("its sections: Files and items, Modules"));
}

#[test]
fn test_says_each_tests_steps_and_names_a_slow_one() {
    // Round twelve: a property test took two minutes and nothing said which.
    let p = hello_project("slow_test");
    p.write(
        "src/slow.anv",
        "test \"quick\" {\n    assert(1 + 1 == 2);\n}\n\ntest \"slow\" {\n    var n: i64 = 0;\n    \
         for i in 0..600000 {\n        n = n + i % 2;\n    }\n    assert(n == 300000);\n}\n",
    );
    let out = p.anvil(&["test", "src/slow.anv"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("slowest: \"slow\", 1200003 of the 1200004 steps the tests took (99%)"), "{text}");
    let v = json_of(&p.anvil(&["test", "src/slow.anv", "--json"]));
    let steps: Vec<u64> = v["tests"].as_array().unwrap().iter().map(|t| t["steps"].as_u64().unwrap()).collect();
    assert_eq!(steps, [1, 1200003], "{v}");
    // Below a million steps in all, nothing is named.
    let quiet = p.anvil(&["test", "src/maths.anv"]);
    assert!(!String::from_utf8_lossy(&quiet.stdout).contains("slowest"));
}

#[test]
fn usage_of_a_test_edited_since_approval_is_said_but_is_no_regression() {
    // Round twelve: one assert added to a test failed verify as if the program were slower.
    let p = hello_project("usage_test_edited");
    let maths = |test_extra: &str, func_extra: &str| {
        format!(
            "fn twice(n: i64) -> i64 {{\n{func_extra}    return n * 2;\n}}\n\ntest \"twice\" {{\n    assert(twice(2) == 4);\n\
             {test_extra}}}\n\ntest \"twice again\" {{\n    assert(twice(3) == 6);\n}}\n"
        )
    };
    p.write("src/maths.anv", &maths("", ""));
    assert!(p.anvil(&["usage", "approve", "src/maths.anv"]).status.success());
    // The test grew by its own edit: said, not failed.
    p.write("src/maths.anv", &maths("    assert(twice(5) == 10);\n", ""));
    let out = p.anvil(&["usage", "src/maths.anv", "--json"]);
    let v = json_of(&out);
    assert!(out.status.success(), "{v}");
    assert_eq!(v["files"][0]["status"], "test", "{v}");
    assert_eq!(v["files"][0]["changes"][0]["kind"], "test", "{v}");
    // The program costlier, the tests as approved: still a regression in every run.
    p.write("src/maths.anv", &maths("", "    for _k in 0..2 {}\n"));
    let out = p.anvil(&["usage", "src/maths.anv", "--json"]);
    let v = json_of(&out);
    assert!(!out.status.success(), "{v}");
    assert_eq!(v["files"][0]["status"], "differs", "{v}");
    let kinds: Vec<&str> =
        v["files"][0]["changes"].as_array().unwrap().iter().map(|c| c["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["more", "more"], "{v}");
}

#[test]
fn verify_reports_untested_functions_and_stale_allows() {
    let p = hello_project("untested");
    p.write(
        "src/maths.anv",
        r#"fn twice(n: i64) -> i64 {
    return n * 2;
}

fn thrice(n: i64) -> i64 {
    return n * 3;
}

allow untested "kept for the next milestone"
fn half(n: i64) -> i64 {
    return n / 2;
}

test "twice" {
    assert(twice(2) == 4);
}
"#,
    );
    assert!(p.anvil(&["usage", "approve"]).status.success());
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let open: Vec<(&str, &str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["check"].as_str().unwrap(), f["file"].as_str().unwrap(), f["at"].as_str().unwrap()))
        .collect();
    // main is left to its golden (missing here); `half` is allowed; `thrice` never runs.
    assert_eq!(open, [("golden", "src/hello.anv", ""), ("untested", "src/maths.anv", "5:4")], "{v}");

    p.write(
        "src/maths.anv",
        "allow untested \"stale\"\nfn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"twice\" {\n    assert(twice(2) == 4);\n}\n",
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let stale = v["open"].as_array().unwrap().iter().find(|f| f["check"] == "allow").unwrap();
    assert!(stale["message"].as_str().unwrap().contains("`twice` runs"), "{v}");
    let outline = p.json(&["outline", "src/maths.anv"]);
    assert_eq!(outline["items"][0]["allows"], serde_json::json!([{ "lint": "untested", "reason": "stale" }]));
    assert!(String::from_utf8(anvil(&["explain", "untested"]).stdout).unwrap().starts_with("untested: "));
}

#[test]
fn verify_reports_unreached_branches_and_stale_allows() {
    let p = hello_project("unreached");
    p.write(
        "src/maths.anv",
        r#"enum Shape {
    Dot,
    Line(n: i64),
}

fn classify(n: i64) -> str {
    if n < 0 {
        return "negative";
    } else {
        return "other";
    }
}

fn size(s: Shape) -> i64 {
    var out: i64 = 0;
    match s {
        Dot => {}
        Line(n) => { out = n; }
    }
    return out;
}

fn total(xs: [i64]) -> i64 {
    var t: i64 = 0;
    for x in xs {
        t = t + x;
    }
    return t;
}

fn pick[T](xs: [T], first: bool) -> T {
    if first {
        return xs[0];
    }
    return xs[xs.len() - 1];
}

fn apply(n: i64) -> i64 {
    let f: fn(i64) -> i64 = fn(v: i64) -> i64 {
        if v > 100 {
            return 0;
        }
        return v;
    };
    return f(n);
}

allow unreached "kept for later"
fn sign(n: i64) -> i64 {
    if n < 0 {
        return -1;
    }
    return 1;
}

test "some branches" {
    assert(classify(5) == "other");
    assert(size(Shape.Dot) == 0);
    assert(total([]) == 0);
    assert(pick(xs: [1, 2], first: false) == 2);
    assert(apply(3) == 3);
    assert(sign(-2) == -1);
}
"#,
    );
    assert!(p.anvil(&["usage", "approve"]).status.success());
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let mut open: Vec<(&str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["file"] == "src/maths.anv")
        .map(|f| (f["check"].as_str().unwrap(), f["at"].as_str().unwrap()))
        .collect();
    open.sort();
    // The `if` never true, the arm never matched, the loop never entered, the branch of a
    // generic and of a function literal; the empty `Dot` arm is no branch; `sign` is allowed,
    // but all of its branches run.
    assert_eq!(
        open,
        [
            ("allow", "49:4"),
            ("unreached", "18:20"),
            ("unreached", "25:17"),
            ("unreached", "32:14"),
            ("unreached", "40:20"),
            ("unreached", "7:14")
        ],
        "{v}"
    );
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/maths.anv").unwrap();
    assert_eq!(file["branches"], serde_json::json!({ "total": 7, "taken": 2 }), "{file}");
    assert_eq!(file["unreached"][0]["function"], "classify", "{file}");
    let msg = v["open"].as_array().unwrap().iter().find(|f| f["at"] == "40:20").unwrap()["message"].clone();
    assert!(msg.as_str().unwrap().contains("in `apply`"), "a literal's branch belongs to its function: {msg}");
    assert!(String::from_utf8(anvil(&["explain", "unreached"]).stdout).unwrap().starts_with("unreached: "));
}

#[test]
fn mutate_reports_what_no_test_notices() {
    let p = hello_project("mutate");
    p.write(
        "src/maths.anv",
        r#"pub fn is_adult(age: i64) -> bool {
    return age >= 18;
}

allow mutants "nothing survives here"
pub fn double(n: i64) -> i64 {
    return n * 2;
}

test "ages and doubles" {
    assert(is_adult(30));
    assert(!is_adult(5));
    assert(double(3) == 6);
}
"#,
    );
    let survivors = |v: &serde_json::Value| -> Vec<(String, String, String)> {
        v["mutants"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["status"] == "survived")
            .map(|m| {
                (m["at"].as_str().unwrap().into(), m["from"].as_str().unwrap().into(), m["to"].as_str().unwrap().into())
            })
            .collect()
    };
    // No test asks about 18 itself, so neither >= to > nor 18 to 19 is noticed; `double`'s allow
    // excuses nothing.
    let out = p.anvil(&["mutate", "src/maths.anv", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let v = json_of(&out);
    let want = |a: &str, f: &str, t: &str| (a.to_string(), f.to_string(), t.to_string());
    assert_eq!(survivors(&v), [want("2:16", ">=", ">"), want("2:19", "18", "19")], "{v}");
    assert_eq!(v["stale_allows"][0]["function"], "double", "{v}");
    assert_eq!((v["killed"].as_u64(), v["score"].as_u64()), (Some(2), Some(50)), "{v}");

    // A file that imports it and prints is_adult(18) under a golden notices both.
    p.write("src/app.anv", "import maths.{is_adult};\n\nfn main() uses io {\n    print(\"{is_adult(18)}\");\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/app.anv"]).status.success());
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    assert!(survivors(&v).is_empty(), "{v}");
    assert_eq!(v["against"], serde_json::json!(["src/maths.anv", "src/app.anv"]), "{v}");
    assert_eq!(v["mutants"][0]["by"], "the golden of src/app.anv", "{v}");
    assert_eq!(v["mutants"][2]["by"], "test \"ages and doubles\" in src/maths.anv", "{v}");
    assert_eq!(v["ok"], false, "the stale allow still fails it: {v}");
    let fixed = std::fs::read_to_string(p.0.join("src/maths.anv"))
        .unwrap()
        .replace("allow mutants \"nothing survives here\"\n", "");
    p.write("src/maths.anv", &fixed);
    assert!(p.anvil(&["mutate", "src/maths.anv"]).status.success());

    // An equivalent mutant is excused by an allow with its reason.
    p.write("src/app.anv", "fn main() uses io {\n    print(\"ok\");\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/app.anv"]).status.success());
    p.write("src/maths.anv", &format!("allow mutants \"18 is never asked about\"\n{fixed}"));
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--only", "is_adult", "--json"]));
    assert_eq!(
        (v["ok"].as_bool(), v["allowed"].as_u64(), v["mutants"].as_array().unwrap().len()),
        (Some(true), Some(2), 2),
        "{v}"
    );

    // Loud, never silent: an unknown function, or tests that fail before any change.
    assert_eq!(p.anvil(&["mutate", "src/maths.anv", "--only", "nope"]).status.code(), Some(2));
    p.write("src/maths.anv", "fn one() -> i64 {\n    return 1;\n}\n\ntest \"one\" {\n    assert(one() == 2);\n}\n");
    let out = p.anvil(&["mutate", "src/maths.anv"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("fails before any change"));
}

/// A struct whose sample fn says what a valid one is: the contract lint, property tests and their
/// shrinking all use it, so a function that needs a valid board is not reported for made-up ones.
const BOARD: &str = r#"// Eight squares and whose turn it is.
struct Board {
    squares: [i64],
    side: i64,
}

// The empty board.
fn start() -> Board {
    var squares: [i64] = [];
    for _i in 0..8 {
        squares.push(0);
    }
    return Board { squares: squares, side: 0 };
}

// Boards a game can reach: a piece put on each square the moves name, in turn.
sample fn reached(moves: [i64]) -> Board {
    var b: Board = start();
    for m in moves {
        b.squares[(m % 8 + 8) % 8] = 1 + b.side;
        b.side = 1 - b.side;
    }
    return b;
}

// How many squares hold a piece of `side`.
fn count(b: Board, side: i64) -> i64
    requires side == 0 || side == 1
    ensures result >= 0 && result <= 8
{
    var n: i64 = 0;
    for i in 0..8 {
        if b.squares[i] == side + 1 {
            n = n + 1;
        }
    }
    return n;
}

test "boards have eight squares" for all b: Board {
    assert(b.squares.len() == 8);
    assert(count(b: b, side: 0) + count(b: b, side: 1) <= 8);
}

test "the start is empty" {
    assert(count(b: start(), side: 1) == 0);
}
"#;

#[test]
fn sample_fns_make_the_values_checks_generate() {
    let p = hello_project("samples");
    p.write("src/board.anv", BOARD);
    let v = p.json(&["verify"]);
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/board.anv").unwrap().clone();
    let status =
        |name: &str| file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == name).unwrap().clone();
    // Made-up boards would index past an empty `squares`: made ones never do.
    assert_eq!(status("count")["status"], "held", "{file}");
    assert!(status("count")["checked"].as_u64().unwrap() >= 50, "{file}");
    // The sample fn is checked too: it must make a board from any moves.
    assert_eq!(status("reached")["status"], "held", "{file}");
    let open = |v: &serde_json::Value, check: &str| -> Vec<String> {
        v["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == check)
            .map(|f| f["message"].as_str().unwrap().to_string())
            .collect()
    };
    assert!(open(&v, "contract").is_empty() && open(&v, "test").is_empty(), "{v}");

    // A sample fn that fails for some arguments is a finding of its own, shrunk; what it could not
    // make fails loudly where it was needed.
    p.write("src/board.anv", &BOARD.replace("[(m % 8 + 8) % 8]", "[abs(m) % 8]"));
    let v = p.json(&["verify"]);
    let contract = open(&v, "contract");
    assert!(
        contract
            .iter()
            .any(|m| m
                .starts_with("sample fn `reached` fails for moves: [-9223372036854775808]: integer overflow in `abs`")),
        "{v}"
    );
    assert!(contract.iter().any(|m| m.starts_with("`count` could not be checked: sample fn `reached` panics")), "{v}");
    assert!(
        open(&v, "test").iter().any(|m| m.contains("an input could not be made: sample fn `reached` panics")),
        "{v}"
    );

    // A failing property test shrinks the moves, so its counterexample is still a board a game reaches.
    p.write(
        "src/board.anv",
        &format!("{BOARD}\ntest \"one piece each\" for all b: Board {{\n    assert(count(b: b, side: 0) < 2);\n}}\n"),
    );
    let out = p.anvil(&["test", "src/board.anv"]);
    let text = String::from_utf8(out.stdout).unwrap();
    let shown = text.lines().find(|l| l.trim_start().starts_with("for all: b: Board {")).expect(&text);
    let squares = shown.split("squares: [").nth(1).unwrap().split(']').next().unwrap();
    assert_eq!(squares.split(", ").count(), 8, "{text}");
    assert_eq!(squares.split(", ").filter(|s| *s == "1").count(), 2, "{text}");
    let shrunk = text.split("shrunk ").nth(1).and_then(|t| t.split(' ').next()).unwrap();
    assert!(shrunk.parse::<u64>().unwrap() > 0, "the moves shrink: {text}");

    // Sample fns that need each other's types cannot make either, and say so.
    p.write(
        "src/ring.anv",
        "struct Egg {
    n: i64,
}

struct Hen {
    n: i64,
}

sample fn laid(h: Hen) -> Egg {
    return Egg { n: h.n };
}

sample fn hatched(e: Egg) -> Hen {
    return Hen { n: e.n };
}

test \"eggs\" for all e: Egg {
    assert(e.n == e.n);
}
",
    );
    let out = String::from_utf8(p.anvil(&["test", "src/ring.anv"]).stdout).unwrap();
    assert!(out.contains("an input could not be made: no Egg can be made: making one needs a Egg"), "{out}");
}

#[test]
fn sample_fns_keep_their_layout_and_show_in_outlines() {
    let p = hello_project("sample_layout");
    let text = "// A point.\npub struct Point {\n    x: i64,\n}\n\n// Any point.\nallow untested \"made for the checks\"\npub sample fn any(x: i64) -> Point {\n    return Point { x: x };\n}\n";
    p.write("src/point.anv", text);
    assert!(p.anvil(&["fmt", "--check", "src/point.anv"]).status.success());
    let outline = p.json(&["outline", "src/point.anv"]);
    let any = outline["items"].as_array().unwrap().iter().find(|f| f["name"] == "any").unwrap().clone();
    assert_eq!(any["sample"], true, "{outline}");
    assert!(any["signature"].as_str().unwrap().starts_with("pub sample fn any("), "{any}");
}

#[test]
fn goldens_have_named_cases() {
    let p = hello_project("golden_cases");
    p.write(
        "src/greet.anv",
        "fn greeting(name: str) -> str {\n    if name == \"\" {\n        return \"hello, nobody\";\n    }\n    return \"hello {name}\";\n}\n\nfn main() uses io {\n    let argv: [str] = args();\n    if argv.len() == 0 {\n        eprint(\"usage: greet NAME\");\n        exit(2);\n    }\n    print(greeting(argv[0]));\n}\n",
    );
    p.write("golden/src/greet.anv.in", "arg: Ada\n---\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["golden", "approve", "src/greet.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    // One golden leaves greeting's branch for an empty name unreached.
    let v = p.json(&["verify"]);
    let unreached =
        |v: &serde_json::Value| v["open"].as_array().unwrap().iter().filter(|f| f["check"] == "unreached").count();
    assert_eq!(unreached(&v), 1, "{v}");

    // A case is named by its input. Before it is approved, verify names every such case at once and
    // writes what each prints now, to read first; approving the file approves every case.
    p.write("golden/src/greet.anv.no-name.in", "---\n");
    p.write("golden/src/greet.anv.blank.in", "arg: \n---\n");
    let v = p.json(&["verify"]);
    let missing = v["open"].as_array().unwrap().iter().find(|f| f["check"] == "golden").unwrap()["message"].clone();
    assert!(missing.as_str().unwrap().contains("2 case(s) have no approved output: `blank`, `no-name`"), "{v}");
    assert_eq!(
        std::fs::read_to_string(p.0.join("out/golden/src/greet.anv.no-name.out")).unwrap(),
        "exit: 2\nstderr: usage: greet NAME\n---\n"
    );
    let approved = p.json(&["golden", "approve", "src/greet.anv"]);
    assert_eq!(approved["stdout"], "hello Ada\n", "{approved}");
    assert_eq!(approved["cases"][0]["case"], "blank", "{approved}");
    assert_eq!(approved["cases"][0]["stdout"], "hello, nobody\n", "{approved}");
    assert_eq!(approved["cases"][1]["case"], "no-name", "{approved}");
    assert_eq!(approved["cases"][1]["exit"], 2, "{approved}");
    assert_eq!(
        std::fs::read_to_string(p.0.join("golden/src/greet.anv.no-name.out")).unwrap(),
        "exit: 2\nstderr: usage: greet NAME\n---\n"
    );
    assert!(p.anvil(&["golden", "check", "--native"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    assert!(std::fs::read_to_string(p.0.join("golden/src/greet.anv.usage")).unwrap().contains("main `no-name`: "));
    let v = p.json(&["verify"]);
    assert_eq!(unreached(&v), 0, "{v}");
    assert_eq!(v["ok"], true, "{v}");

    // A case that no longer matches is named, with its input.
    p.write("golden/src/greet.anv.no-name.out", "exit: 2\nstderr: usage: greet WHO\n---\n");
    let checked = p.json(&["golden", "check"]);
    let detail = checked["results"].as_array().unwrap().iter().find(|r| r["file"] == "src/greet.anv").unwrap()
        ["detail"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(
        detail.starts_with("case `no-name` (golden/src/greet.anv.no-name.in): interpreter stderr line 1"),
        "{detail}"
    );

    // An output without its input, or a name that cannot be a case, is not read, and says so.
    p.write("golden/src/greet.anv.no-name.out", "exit: 2\nstderr: usage: greet NAME\n---\n");
    p.write("golden/src/greet.anv.lost.out", "exit: 0\n---\n");
    p.write("golden/src/greet.anv.two.words.in", "---\n");
    let v = p.json(&["verify"]);
    let golden: Vec<&str> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "golden")
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert!(
        golden
            .iter()
            .any(|m| m.contains("greet.anv.lost.out is not read: a case of src/greet.anv is named by its input")),
        "{v}"
    );
    assert!(golden.iter().any(|m| m.contains("`two.words` is not a case name for src/greet.anv")), "{v}");
}

#[test]
fn verify_checks_contracts_on_generated_arguments() {
    let p = hello_project("contracts");
    p.write(
        "src/maths.anv",
        r#"fn half_up(n: i64) -> i64
    ensures result * 2 >= n
{
    return n / 2;
}

fn second(xs: [i64]) -> i64
    requires xs.len() > 0
{
    return xs[1];
}

allow contract "kept"
fn first(xs: [i64]) -> i64
    requires xs.len() > 0
{
    return xs[0];
}

fn exact(n: i64) -> i64
    requires n == 12345
{
    return n;
}

fn spin(n: i64) -> i64
    requires n >= 0
{
    var i: i64 = 0;
    while i < n {
        i = i + 1;
    }
    return i;
}

fn shout(s: str) uses io
    requires s.len() > 0
{
    print(s);
}

fn grow(n: i64) -> i64
    ensures result > n
{
    return n + 1;
}
"#,
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let found: Vec<(&str, &str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "contract" || f["check"] == "allow")
        .map(|f| (f["check"].as_str().unwrap(), f["at"].as_str().unwrap(), f["message"].as_str().unwrap()))
        .collect();
    let at: Vec<(&str, &str)> = found.iter().map(|(c, a, _)| (*c, *a)).collect();
    // half_up breaks its ensures, second panics within its requires, first's allow is stale,
    // exact's requires admits nothing generated, spin runs too long; shout has effects and is
    // not checked, and grow only overflows, which counts as outside its contract.
    assert_eq!(
        at,
        [("contract", "1:4"), ("contract", "7:4"), ("allow", "14:4"), ("contract", "20:4"), ("contract", "26:4")],
        "{v}"
    );
    assert!(
        found[0].2.starts_with("`half_up` breaks its contract for n: 1: ensures failed at src/maths.anv:2:13"),
        "{v}"
    );
    assert!(found[1].2.contains("for xs: [0]: index 1 out of bounds"), "{v}");
    assert!(found[3].2.contains("checked on none of 500 generated inputs"), "{v}");
    assert!(found[4].2.contains("runs past 1000000 steps for n: 9223372036854775807"), "{v}");
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/maths.anv").unwrap();
    let status = |name: &str| {
        let c = file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == name).unwrap().clone();
        c
    };
    assert_eq!(status("shout")["status"], "unchecked", "{file}");
    assert_eq!(status("grow")["status"], "held", "{file}");
    assert!(status("grow")["overflowed"].as_u64().unwrap() > 0, "{file}");
    assert!(String::from_utf8(anvil(&["explain", "contract"]).stdout).unwrap().starts_with("contract: "));
}

#[test]
fn doc_comments_are_shown_checked_and_required() {
    let p = hello_project("docs");
    p.write(
        "src/maths.anv",
        r#"// Twice n.
// example: twice(4) == 8
pub fn twice(n: i64) -> i64 {
    return n * 2;
}

pub struct Pair {
    a: i64,
    b: i64,
}

// Half of n, rounded toward zero.
// example: half(7) == 4
allow undocumented "kept to see it reported stale"
pub fn half(n: i64) -> i64 {
    return n / 2;
}

test "twice" {
    assert(twice(2) == 4);
}
"#,
    );
    // outline, type-at and complete show the doc with the signature.
    let outline = p.json(&["outline", "src/maths.anv"]);
    assert_eq!(outline["items"][0]["doc"], "Twice n.\nexample: twice(4) == 8", "{outline}");
    assert_eq!(outline["items"][1]["doc"], serde_json::Value::Null, "{outline}");
    let at = p.json(&["type-at", "src/maths.anv", "20", "12"]);
    assert_eq!(at["declaration"]["doc"], "Twice n.\nexample: twice(4) == 8", "{at}");
    let std = json_of(&anvil(&["std", "math", "--json"]));
    let pow = std["modules"][0]["items"].as_array().unwrap().iter().find(|i| i["name"] == "pow").unwrap().clone();
    assert!(pow["doc"].as_str().unwrap().starts_with("base to the power exp"), "{pow}");

    // The examples are tests: twice's holds, half's does not (7 / 2 is 3).
    let t = p.json(&["test", "src/maths.anv"]);
    let names: Vec<&str> = t["tests"].as_array().unwrap().iter().map(|r| r["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["twice", "example 1 of twice", "example 1 of half"], "{t}");
    let failing: Vec<&str> = t["tests"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|r| r["ok"] == false)
        .map(|r| r["name"].as_str().unwrap())
        .collect();
    assert_eq!(failing, ["example 1 of half"], "{t}");

    // verify: the failing example, Pair without a doc, half's stale allow, and the usage to approve
    // once the tests pass (named with the rest since v0.58).
    assert!(p.anvil(&["api", "approve", "src/maths.anv"]).status.success());
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let found: Vec<(&str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["file"] == "src/maths.anv")
        .map(|f| (f["check"].as_str().unwrap(), f["at"].as_str().unwrap()))
        .collect();
    assert_eq!(found, [("test", ""), ("undocumented", "7:12"), ("allow", "15:8"), ("usage", "")], "{v}");
    assert!(String::from_utf8(anvil(&["explain", "undocumented"]).stdout).unwrap().starts_with("undocumented: "));

    // A broken example is a syntax error where it is written.
    p.write(
        "src/maths.anv",
        "// Twice n.\n// example: twice(4) +\npub fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n",
    );
    let c = p.json(&["check", "src/maths.anv"]);
    assert_eq!(c["diagnostics"][0]["code"], "E0100", "{c}");
    assert_eq!(c["diagnostics"][0]["range"]["start"]["line"], 2, "{c}");
}

#[test]
fn public_apis_are_approved_like_goldens() {
    let p = hello_project("api");
    let shapes = "// The area of a w by h rectangle.\npub fn area(w: i64, h: i64) -> i64 {\n    return w * h;\n}\n\n\
                  test \"area\" {\n    assert(area(w: 2, h: 3) == 6);\n}\n";
    p.write("src/shapes.anv", shapes);
    p.write("src/app.anv", "import shapes.{area};\n\nfn main() uses io {\n    print(\"{area(w: 2, h: 5)}\");\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/app.anv"]).status.success());
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let api_findings = |v: &serde_json::Value| -> Vec<String> {
        v["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == "api")
            .map(|f| f["message"].as_str().unwrap().to_string())
            .collect()
    };

    // A public API never approved is a finding; `api` lists it.
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let found = api_findings(&v);
    assert_eq!(found.len(), 1, "{v}");
    assert!(found[0].starts_with("src/shapes.anv has pub items but no approved API"), "{v}");
    let out = p.anvil(&["api", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let a = json_of(&out);
    assert_eq!(a["files"][0]["api"], serde_json::json!(["fn area(w: i64, h: i64) -> i64"]), "{a}");
    let approved = p.json(&["api", "approve", "src/shapes.anv"]);
    assert_eq!(approved["approved"], "new", "{approved}");
    assert_eq!(
        std::fs::read_to_string(p.0.join("golden/src/shapes.anv.api")).unwrap(),
        "fn area(w: i64, h: i64) -> i64\n"
    );
    assert!(api_findings(&json_of(&p.anvil(&["verify", "--json"]))).is_empty());

    // A doc is not API; an added function is a change that breaks no one.
    p.write(
        "src/shapes.anv",
        &format!(
            "// Twice x.\npub fn double(x: i64) -> i64 {{\n    return x * 2;\n}}\n\n{}",
            shapes.replace("The area", "The whole area")
        ),
    );
    let found = api_findings(&json_of(&p.anvil(&["verify", "--json"])));
    assert_eq!(
        found,
        ["the public API added `fn double(x: i64) -> i64`; if that is meant, `anvil api approve src/shapes.anv`"]
    );

    // Renaming a parameter changes the API (calls name their arguments) and breaks app.anv.
    p.write(
        "src/shapes.anv",
        &shapes.replace("w: i64", "width: i64").replace("w * h", "width * h").replace("area(w: 2", "area(width: 2"),
    );
    let found = api_findings(&json_of(&p.anvil(&["verify", "--json"])));
    assert_eq!(
        found,
        ["the public API changed `fn area(w: i64, h: i64) -> i64` to `fn area(width: i64, h: i64) -> i64`; \
          it breaks the files that use it: src/app.anv; if that is meant, `anvil api approve src/shapes.anv`"]
    );
    let approved = p.json(&["api", "approve", "src/shapes.anv"]);
    assert_eq!(approved["approved"], "changed", "{approved}");
    assert_eq!(approved["changes"][0]["kind"], "changed", "{approved}");

    // With no pub items left, approving removes the approved API.
    p.write("src/shapes.anv", &shapes.replace("pub fn", "fn"));
    let approved = p.json(&["api", "approve", "src/shapes.anv"]);
    assert_eq!(approved["changes"][0]["kind"], "removed", "{approved}");
    assert!(!p.0.join("golden/src/shapes.anv.api").exists());
    assert_eq!(p.anvil(&["api", "approve", "src/shapes.anv"]).status.code(), Some(2));
}

#[test]
fn steps_bounds_are_checked_on_generated_arguments() {
    let p = hello_project("steps");
    p.write(
        "src/maths.anv",
        r#"// The total of xs.
fn total(xs: [i64]) -> i64
    steps 2 * xs.len() + 3
{
    var t: i64 = 0;
    for x in xs {
        t = t + x;
    }
    return t;
}

// Whether xs has a repeat, comparing every pair: more than its linear bound.
fn has_repeat(xs: [i64]) -> bool
    steps 4 * xs.len() + 3
{
    for i in 0..xs.len() {
        for j in 0..i {
            if xs[i] == xs[j] {
                return true;
            }
        }
    }
    return false;
}

// 0 + 1 + ... + (n - 1), one step at a time; `steps` is still a name.
fn count_to(n: i64) -> i64
    requires n >= 0
    steps 2 * n + 3
{
    var steps: i64 = 0;
    for i in 0..n {
        steps = steps + i;
    }
    return steps;
}

test "they work" {
    assert(total([1, 2]) == 3 && has_repeat([1, 1]) && count_to(4) == 6);
}
"#,
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let found: Vec<(&str, &str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "contract")
        .map(|f| (f["check"].as_str().unwrap(), f["at"].as_str().unwrap(), f["message"].as_str().unwrap()))
        .collect();
    assert_eq!(found.len(), 1, "{v}");
    assert_eq!(found[0].1, "13:4", "{v}");
    assert!(found[0].2.contains("takes more than"), "{v}");
    assert!(found[0].2.contains("past its steps bound at src/maths.anv:14:11: 4 * xs.len() + 3"), "{v}");
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/maths.anv").unwrap();
    let contract =
        |name: &str| file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == name).unwrap().clone();
    assert_eq!(contract("total")["status"], "held", "{file}");
    // count_to's bound for its largest inputs is more than a check may run: those are not run.
    assert_eq!(contract("count_to")["status"], "held", "{file}");
    assert!(
        contract("count_to")["beyond"].as_u64().unwrap() + contract("count_to")["overflowed"].as_u64().unwrap() > 0,
        "{file}"
    );
    // The bound is part of the signature: outline shows it, and fmt keeps it.
    let outline = p.json(&["outline", "src/maths.anv"]);
    assert_eq!(outline["items"][0]["signature"], "fn total(xs: [i64]) -> i64 steps 2 * xs.len() + 3", "{outline}");
    assert!(p.anvil(&["fmt", "src/maths.anv", "--check"]).status.success());

    // The bound is an i64 of the parameters, and the last clause.
    let code = |text: &str| {
        p.write("src/bad.anv", text);
        p.json(&["check", "src/bad.anv"])["diagnostics"][0]["code"].as_str().unwrap().to_string()
    };
    assert_eq!(code("fn f(n: i64) -> i64\n    steps n > 0\n{\n    return n;\n}\n"), "E0300");
    assert_eq!(code("fn f(n: i64) -> i64\n    steps result\n{\n    return n;\n}\n"), "E0322");
    assert_eq!(code("fn f(n: i64) -> i64\n    steps n\n    ensures result == n\n{\n    return n;\n}\n"), "E0100");
}

#[test]
fn cost_measures_growth_and_suggests_bounds_that_hold() {
    let p = hello_project("cost");
    p.write(
        "src/maths.anv",
        r#"// The total of xs.
fn total(xs: [i64]) -> i64 {
    var t: i64 = 0;
    for x in xs {
        t = t + x;
    }
    return t;
}

// How many pairs of xs are equal, comparing every pair.
fn equal_pairs(xs: [i64]) -> i64
    steps 40 * xs.len() + 3
{
    var n: i64 = 0;
    for i in 0..xs.len() {
        for j in 0..i {
            if xs[i] == xs[j] {
                n = n + 1;
            }
        }
    }
    return n;
}

// The larger of a and b.
fn bigger(a: i64, b: i64) -> i64 {
    if a > b {
        return a;
    }
    return b;
}

// Prints xs.
fn show(xs: [i64]) uses io {
    print("{xs.len()}");
}

test "they work" {
    assert(total([1, 2]) == 3 && equal_pairs([1, 1]) == 1 && bigger(a: 1, b: 2) == 2);
}
"#,
    );
    let v = p.json(&["cost", "src/maths.anv"]);
    let f = |name: &str| v["functions"].as_array().unwrap().iter().find(|f| f["function"] == name).unwrap().clone();
    let steps = |name: &str| f(name)["steps"].clone();
    assert_eq!(
        (steps("total")["growth"].as_str(), steps("total")["size"].as_str()),
        (Some("linear"), Some("xs.len()")),
        "{v}"
    );
    assert_eq!(steps("total")["suggested"], "steps 2 * xs.len() + 3", "{v}");
    assert_eq!(f("total")["bytes"]["suggested"], "allocs 0", "{v}");
    assert_eq!(steps("bigger")["growth"], "constant", "{v}");
    assert_eq!(steps("equal_pairs")["growth"], "quadratic", "{v}");
    assert_eq!(steps("equal_pairs")["outgrows_bound"], true, "its linear bound holds up to 40 items: {v}");
    assert_eq!(f("show")["skipped"], "it has effects", "{v}");

    // verify reports the bound that grows slower than the work.
    let out = json_of(&p.anvil(&["verify", "--json"]));
    let contract: Vec<&str> = out["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "contract")
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(contract.len(), 1, "{out}");
    assert!(contract[0].contains("keeps its steps bound for every size checked, but its steps are quadratic in xs.len() and its bound only linear in xs.len()"), "{out}");

    // The suggested clauses, written into the functions, are bounds verify accepts.
    let suggested = |name: &str| f(name)["steps"]["suggested"].as_str().unwrap().to_string();
    let text = std::fs::read_to_string(p.0.join("src/maths.anv"))
        .unwrap()
        .replace("fn total(xs: [i64]) -> i64 {", &format!("fn total(xs: [i64]) -> i64\n    {}\n{{", suggested("total")))
        .replace("    steps 40 * xs.len() + 3\n", &format!("    {}\n", suggested("equal_pairs")));
    p.write("src/maths.anv", &text);
    assert!(p.anvil(&["fmt", "src/maths.anv", "--check"]).status.success(), "{text}");
    let out = json_of(&p.anvil(&["verify", "--json"]));
    assert!(out["open"].as_array().unwrap().iter().all(|f| f["check"] != "contract"), "{out}");
    let v = p.json(&["cost", "src/maths.anv", "--only", "total"]);
    assert_eq!(v["functions"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(p.anvil(&["cost", "src/maths.anv", "--only", "nope"]).status.code(), Some(2));
}

#[test]
fn memory_is_counted_bounded_and_measured() {
    let p = hello_project("memory");
    p.write(
        "src/maths.anv",
        r#"// xs with 1 after it: xs is shared with the caller, so the push copies it first.
fn grow(xs: [i64]) -> [i64]
    allocs 8 * xs.len() + 8
{
    var ys: [i64] = xs;
    ys.push(1);
    return ys;
}

// "a" n times, each put before all that came before: each copies it all.
fn dashes(n: i64) -> str
    requires n >= 0
    allocs 2 * n
{
    var out: str = "";
    for _i in 0..n {
        out = "a" + out;
    }
    return out;
}

// "a" n times, each put after: the text grows in place into room that doubles.
fn tail(n: i64) -> str
    requires n >= 0
    allocs 3 * n
{
    var out: str = "";
    for _i in 0..n {
        out = out + "a";
    }
    return out;
}

// n ones, each added by a call that is handed the only reference: nothing is copied.
fn stack(n: i64) -> [i64]
    requires n >= 0
    allocs 8 * n
{
    var xs: [i64] = [];
    for _i in 0..n {
        xs = grow(xs);
    }
    return xs;
}

struct Bag {
    items: [i64],
}

// n ones in a field, each added by a call handed the field's only reference.
fn bagged(n: i64) -> Bag
    requires n >= 0
    allocs 8 * n
{
    var b: Bag = Bag { items: [] };
    for _i in 0..n {
        b.items = grow(b.items);
    }
    return b;
}

// n ones in the first of two arrays, each added in place the same way.
fn rows(n: i64) -> [[i64]]
    requires n >= 0
    allocs 8 * n + 16
{
    var r: [[i64]] = [[], []];
    for _i in 0..n {
        r[0] = grow(r[0]);
    }
    return r;
}

// s with a mark after it: handed s, it appends in place.
fn bang(s: str) -> str {
    return s + "!";
}

// n marks, each added by a call handed the text: linear, as `out = out + "!"` is.
fn bangs(n: i64) -> str
    requires n >= 0
    allocs 3 * n
{
    var out: str = "";
    for _i in 0..n {
        out = bang(out);
    }
    return out;
}

// "abcdef" has no room to grow, so the first append copies it: 6 + (6 + the end).
fn once(end: str) -> str {
    let a: str = "abc" + "def";
    var s: str = a;
    s = s + end;
    return s;
}

// n, in one step more than its bound says.
fn same(n: i64) -> i64
    steps 0
{
    return n;
}

test "they work" {
    assert(grow([2]) == [2, 1] && dashes(3) == "aaa" && tail(3) == "aaa" && stack(2) == [1, 1] && same(4) == 4);
    assert(bagged(2).items == [1, 1] && rows(1) == [[1], []]);
    assert(bangs(2) == "!!" && once("g") == "abcdefg");
}
"#,
    );
    // cost: a shared array is copied before the push; concatenating one at a time is triangular.
    let v = p.json(&["cost", "src/maths.anv"]);
    let f = |name: &str| v["functions"].as_array().unwrap().iter().find(|f| f["function"] == name).unwrap().clone();
    assert_eq!(f("grow")["bytes"]["suggested"], "allocs 8 * xs.len() + 8", "{v}");
    assert_eq!(f("grow")["bytes"]["bound_holds"], true, "{v}");
    assert_eq!(f("dashes")["bytes"]["growth"], "quadratic", "{v}");
    assert_eq!(f("dashes")["bytes"]["suggested"], "allocs n * (n + 1) / 2", "{v}");
    assert_eq!(f("dashes")["bytes"]["bound_holds"], false, "{v}");
    // Appending grows in place: linear, within its bound of three bytes a character.
    assert_eq!(f("tail")["bytes"]["growth"], "linear", "{v}");
    assert_eq!(f("tail")["bytes"]["bound_holds"], true, "{v}");
    // Handed over on its last read, the array is pushed to in place: linear, not quadratic.
    assert_eq!(f("stack")["bytes"]["growth"], "linear", "{v}");
    assert_eq!(f("stack")["bytes"]["suggested"], "allocs 8 * n", "{v}");
    assert_eq!(f("stack")["bytes"]["bound_holds"], true, "{v}");
    // Text handed to a call and given back grows in place; the first append to text without room
    // copies it, as the native code does.
    assert_eq!(f("bangs")["bytes"]["growth"], "linear", "{v}");
    assert_eq!(f("bangs")["bytes"]["bound_holds"], true, "{v}");
    assert_eq!(f("once")["bytes"]["suggested"], "allocs end.len() + 12", "{v}");
    // The same in a field and in an element: taken on the last read, so linear too.
    for (name, clause) in [("bagged", "allocs 8 * n"), ("rows", "allocs 8 * n + 16")] {
        assert_eq!(f(name)["bytes"]["growth"], "linear", "{name}: {v}");
        assert_eq!(f(name)["bytes"]["suggested"], clause, "{name}: {v}");
        assert_eq!(f(name)["bytes"]["bound_holds"], true, "{name}: {v}");
    }
    assert_eq!(f("same")["steps"]["bound_holds"], false, "one step past `steps 0`: {v}");

    // verify: the allocs bound and the steps bound one step short, each shrunk.
    let out = json_of(&p.anvil(&["verify", "--json"]));
    let found: Vec<(&str, &str)> = out["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "contract")
        .map(|f| (f["at"].as_str().unwrap(), f["message"].as_str().unwrap()))
        .collect();
    assert_eq!(found.len(), 2, "{out}");
    assert!(found[0].1.starts_with("`dashes` breaks its contract for n: 4: allocates 10 bytes, more than 8"), "{out}");
    assert!(found[1].1.starts_with("`same` breaks its contract for n: 0: takes more than 0 steps"), "{out}");

    // profile shows the bytes each function allocated.
    p.write(
        "src/hello.anv",
        "// xs with 1 after it.\nfn grow(xs: [i64]) -> [i64] {\n    var ys: [i64] = xs;\n    ys.push(1);\n    return ys;\n}\n\n\
         fn main() uses io {\n    let ys: [i64] = grow([1, 2, 3]);\n    print(\"{ys.len()}\");\n}\n",
    );
    let prof = p.json(&["profile", "src/hello.anv"]);
    let row = |name: &str| prof["functions"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap().clone();
    // grow is given main's literal, which nothing else holds, and moves it into ys, so the
    // push (8) needs no copy; main makes the literal (24) and the interpolated "4" (1); the
    // format text itself is static.
    assert_eq!((row("grow")["bytes"].as_u64(), row("grow")["self_bytes"].as_u64()), (Some(8), Some(8)), "{prof}");
    assert_eq!((row("main")["bytes"].as_u64(), row("main")["self_bytes"].as_u64()), (Some(33), Some(25)), "{prof}");
    assert_eq!(prof["bytes"], 33, "{prof}");
    assert_eq!((prof["copied"].as_u64(), row("grow")["self_copied"].as_u64()), (Some(0), Some(0)), "{prof}");

    // Kept by main after the call, xs is shared when grow pushes to it: copied (24), and said so.
    p.write(
        "src/hello.anv",
        "// xs with 1 after it.\nfn grow(xs: [i64]) -> [i64] {\n    var ys: [i64] = xs;\n    ys.push(1);\n    return ys;\n}\n\n\
         fn main() uses io {\n    let xs: [i64] = [1, 2, 3];\n    let ys: [i64] = grow(xs);\n    print(\"{xs.len()} {ys.len()}\");\n}\n",
    );
    let prof = p.json(&["profile", "src/hello.anv"]);
    let row = |name: &str| prof["functions"].as_array().unwrap().iter().find(|f| f["name"] == name).unwrap().clone();
    assert_eq!(
        (row("grow")["self_bytes"].as_u64(), row("grow")["self_copied"].as_u64()),
        (Some(32), Some(24)),
        "{prof}"
    );
    assert_eq!(prof["copied"], 24, "{prof}");
    let text = String::from_utf8_lossy(&p.anvil(&["profile", "src/hello.anv"]).stdout).to_string();
    assert!(text.contains("24 of those bytes copied values still shared"), "{text}");
    // ... and where: the push in grow, handed the shared xs by the call in main.
    let copies = prof["copies"].as_array().unwrap();
    assert_eq!(copies.len(), 1, "{prof}");
    let c = &copies[0];
    assert!(c["at"].as_str().unwrap().ends_with("hello.anv:4:5"), "{prof}");
    assert_eq!((c["function"].as_str(), c["line"].as_str()), (Some("grow"), Some("ys.push(1);")), "{prof}");
    assert_eq!((c["bytes"].as_u64(), c["times"].as_u64()), (Some(24), Some(1)), "{prof}");
    let from = &c["from"][0];
    assert!(from["at"].as_str().unwrap().ends_with("hello.anv:10:21"), "{prof}");
    assert_eq!(from["line"], "let ys: [i64] = grow(xs);", "{prof}");
    // ... and why: xs is not moved into the call, as main reads it again, on line 11.
    assert_eq!(
        from["args"],
        serde_json::json!([{
            "value": "xs",
            "moved": false,
            "kept": "it is read again later",
            "read_again_at": "src/hello.anv:11",
            "next_round": false,
        }]),
        "{prof}"
    );
    assert!(text.contains("`xs` is not moved there: it is read again later"), "{text}");
    assert!(text.contains("in grow: ys.push(1);") && text.contains(":10:21: let ys: [i64] = grow(xs);"), "{text}");

    // The clauses are ordered after requires and ensures, one of each.
    let code = |text: &str| {
        p.write("src/bad.anv", text);
        p.json(&["check", "src/bad.anv"])["diagnostics"][0]["code"].as_str().unwrap().to_string()
    };
    assert_eq!(code("fn f(n: i64) -> i64\n    allocs 0\n    allocs 1\n{\n    return n;\n}\n"), "E0100");
    assert_eq!(code("fn f(n: i64) -> i64\n    allocs 0\n    requires n > 0\n{\n    return n;\n}\n"), "E0100");
    assert_eq!(code("fn f(n: i64) -> i64\n    allocs true\n{\n    return n;\n}\n"), "E0300");
}

#[test]
fn a_differing_golden_leaves_the_actual_output_and_a_diff() {
    let p = hello_project("golden_diff");
    let program = |second: &str| {
        format!("fn main() uses io {{\n    print(\"one\");\n    print(\"{second}\");\n    print(\"three\");\n}}\n")
    };
    p.write("src/hello.anv", &program("two"));
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    p.write("src/hello.anv", &program("2"));
    let v = json_of(&p.anvil(&["golden", "check", "--json"]));
    let detail = v["results"][0]["detail"].as_str().unwrap();
    assert!(
        detail.ends_with("actual output in out/golden/src/hello.anv.out, diff in out/golden/src/hello.anv.diff"),
        "{v}"
    );
    let read = |rel: &str| std::fs::read_to_string(p.0.join(rel)).unwrap();
    assert_eq!(read("out/golden/src/hello.anv.out"), "exit: 0\n---\none\n2\nthree\n");
    assert_eq!(read("out/golden/src/hello.anv.diff"), "...\n  ---\n  one\n- two\n+ 2\n  three\n");
    // Matching again removes them, so out/golden never shows a stale failure.
    p.write("src/hello.anv", &program("two"));
    assert!(p.anvil(&["golden", "check"]).status.success());
    assert!(!p.0.join("out/golden/src/hello.anv.out").exists());
}

#[test]
fn watch_verifies_again_after_a_change() {
    use std::io::{BufRead, BufReader};
    let p = hello_project("watch");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["watch", "--runs", "2", "--json"])
        .current_dir(&p.0)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || -> serde_json::Value { serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap() };
    let first = next();
    assert_eq!(first["ok"], true, "{first}");
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"hullo there\");\n}\n");
    let second = next();
    assert_eq!(
        (second["ok"].as_bool(), second["open"][0]["check"].as_str()),
        (Some(false), Some("golden")),
        "{second}"
    );
    assert_eq!(next(), serde_json::json!({ "ok": false, "runs": 2 }));
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn fmt_and_check_agree_on_the_layout() {
    let p = hello_project("fmt");
    let messy = "fn main() uses io {\n  print(\"hello\");   // greet\n}\n";
    p.write("src/hello.anv", messy);
    // An unformatted file is an error everywhere a file is checked, with the layout as its fix.
    let v = p.json(&["check", "src/hello.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0110", "{v}");
    assert_eq!(v["diagnostics"][0]["fixes"][0]["kind"], "mechanical");
    assert_eq!(p.anvil(&["build", "src/hello.anv"]).status.code(), Some(1));
    // `run` and `test` go on, and give the layout after what they print.
    let ran = p.anvil(&["run", "src/hello.anv"]);
    assert_eq!(ran.status.code(), Some(0));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "hello\n");
    let err = String::from_utf8_lossy(&ran.stderr).to_string();
    assert!(
        err.contains("E0110") && err.contains("this ran anyway, but `check`, `build` and `verify` refuse it"),
        "{err}"
    );
    let tested = p.anvil(&["test", "src/hello.anv"]);
    assert_eq!(tested.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&tested.stderr).contains("this ran anyway"));

    let checked = p.anvil(&["fmt", "--check", "--json"]);
    assert_eq!(checked.status.code(), Some(1));
    let v = json_of(&checked);
    assert_eq!(
        v["files"],
        serde_json::json!([{ "file": "src/hello.anv", "changed": true }, { "file": "src/maths.anv", "changed": false }])
    );
    assert_eq!(std::fs::read_to_string(p.0.join("src/hello.anv")).unwrap(), messy, "--check writes nothing");

    assert!(p.anvil(&["fmt"]).status.success());
    let formatted = "fn main() uses io {\n    print(\"hello\"); // greet\n}\n";
    assert_eq!(std::fs::read_to_string(p.0.join("src/hello.anv")).unwrap(), formatted);
    assert!(p.anvil(&["check", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["fmt", "--check"]).status.success());

    // `fix` applies the layout too, once the other errors are fixed.
    p.write("src/hello.anv", "fn main() -> i64 {\n  var x: i64 = 1;\n  return x;\n}\n");
    let v = p.json(&["fix", "src/hello.anv"]);
    assert_eq!(v["ok"], true, "{v}");
    let codes: Vec<&str> = v["applied"].as_array().unwrap().iter().map(|a| a["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["E0341", "E0110"], "{v}");
    assert_eq!(
        std::fs::read_to_string(p.0.join("src/hello.anv")).unwrap(),
        "fn main() -> i64 {\n    let x: i64 = 1;\n    return x;\n}\n"
    );

    // A comment with no place in the layout is an error, never dropped.
    p.write("src/hello.anv", "fn main() -> i64 {\n    return 1 + // one\n        2;\n}\n");
    let out = p.anvil(&["fmt", "src/hello.anv"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stdout).contains("E0111"));
}

#[test]
fn syntax_errors_are_reported_one_per_item() {
    let p = Scratch::new("syntax");
    p.write(
        "bad.anv",
        "fn a() -> i64 {\n    let x: i64 = ;\n    return x;\n}\n\nfn b() -> i64 {\n    return 1 +;\n}\n\n\
         struct S { x i64 }\n\nfn main() -> i64 {\n    return 0;\n}\n",
    );
    let v = p.json(&["check", "bad.anv"]);
    let found: Vec<(&str, u64)> = v["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["code"].as_str().unwrap(), d["range"]["start"]["line"].as_u64().unwrap()))
        .collect();
    assert_eq!(found, [("E0100", 2), ("E0100", 7), ("E0100", 10)], "{v}");
}

#[test]
fn modules_import_by_name_and_share_coverage() {
    let p = Scratch::new("modules");
    std::fs::create_dir_all(p.0.join("src/text")).unwrap();
    p.write("anvil.toml", "[project]\nname = \"m\"\nfiles = [\"src/*.anv\", \"src/text/*.anv\"]\n");
    p.write(
        "src/text/words.anv",
        "// s, shouted.\npub fn shout(s: str) -> str {\n    return s + \"!\";\n}\n\n// s, quietly.\npub fn whisper(s: str) -> str {\n    return s;\n}\n\n\
         test \"shout\" {\n    assert(shout(\"a\") == \"a!\");\n}\n",
    );
    p.write("src/main.anv", "import text.words.{shout};\n\nfn main() uses io {\n    print(shout(\"hey\"));\n}\n");
    let run = p.anvil(&["run", "src/main.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "hey!\n");
    // A module is also a file of its own: its tests run when it is the root.
    assert!(p.anvil(&["test", "src/text/words.anv"]).status.success());
    let outline = p.json(&["outline", "src/main.anv"]);
    assert_eq!(outline["items"][0]["file"], "src/text/words.anv", "{outline}");
    let trace = p.json(&["trace", "src/main.anv", "--only", "text.words.shout"]);
    assert_eq!(trace["events"][0]["call"], "text.words.shout", "{trace}");

    // Coverage counts every project file's runs: shout runs under main's golden, whisper nowhere.
    assert!(p.anvil(&["golden", "approve", "src/main.anv"]).status.success());
    assert!(p.anvil(&["api", "approve", "src/text/words.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    let v = p.json(&["verify"]);
    let open: Vec<(&str, &str)> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| (f["check"].as_str().unwrap(), f["file"].as_str().unwrap()))
        .collect();
    assert_eq!(open, [("untested", "src/text/words.anv")], "{v}");
    assert!(v["open"][0]["message"].as_str().unwrap().contains("`whisper`"), "{v}");

    // An error inside a module names the module's file, and fix leaves other files alone.
    p.write("src/text/words.anv", "pub fn shout(s: str) -> str {\n    return s + 1;\n}\n");
    let v = p.json(&["check", "src/main.anv"]);
    assert_eq!(
        (v["diagnostics"][0]["code"].as_str(), v["diagnostics"][0]["file"].as_str()),
        (Some("E0302"), Some("src/text/words.anv")),
        "{v}"
    );
    let before = std::fs::read_to_string(p.0.join("src/text/words.anv")).unwrap();
    assert_eq!(p.anvil(&["fix", "src/main.anv"]).status.code(), Some(1));
    assert_eq!(std::fs::read_to_string(p.0.join("src/text/words.anv")).unwrap(), before);
}

#[test]
fn generics_are_instantiated_named_and_covered() {
    let p = hello_project("generics");
    p.write(
        "src/hello.anv",
        r#"fn first[T](xs: [T]) -> Option[T] {
    if xs.len() == 0 {
        return None;
    }
    return Some(xs[0]);
}

fn never[T: ordered](a: T, b: T) -> bool {
    return a < b;
}

fn main() uses io {
    let none: [i64] = [];
    print("{first([3, 4]) == Some(3)} {first(["a"]) == Some("a")} {first(none) == None}");
}
"#,
    );
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/hello.anv"]).stdout), "true true true\n");
    // One instance per type, named by its types.
    let v = p.json(&["profile", "src/hello.anv"]);
    let mut names: Vec<&str> = v["functions"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    names.sort();
    assert_eq!(names, ["first[i64]", "first[str]", "main"], "{v}");
    let outline = p.json(&["outline", "src/hello.anv"]);
    assert_eq!(outline["items"][1]["signature"], "fn never[T: ordered](a: T, b: T) -> bool");
    // A generic that nothing instantiates is untested; one that runs for any type is tested, and
    // its branches count over all its instances.
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    let v = p.json(&["verify"]);
    let open: Vec<&str> = v["open"].as_array().unwrap().iter().map(|f| f["message"].as_str().unwrap()).collect();
    assert_eq!(open.len(), 1, "{v}");
    assert!(open[0].starts_with("`never` never runs"), "{v}");
    // Constraint errors carry the constraint as a fix that changes meaning.
    p.write("src/maths.anv", "fn bigger[T](a: T, b: T) -> bool {\n    return a > b;\n}\n\ntest \"bigger\" {\n    assert(bigger(a: 2, b: 1));\n}\n");
    let v = p.json(&["check", "src/maths.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0703", "{v}");
    assert_eq!(v["diagnostics"][0]["fixes"][0]["kind"], "changes_meaning");
    assert_eq!(v["diagnostics"][0]["fixes"][0]["edits"][0]["text"], ": ordered");
}

#[test]
fn property_tests_find_small_counterexamples_and_native_tests_agree() {
    let p = Scratch::new("properties");
    p.write(
        "p.anv",
        r#"fn largest(xs: [i64]) -> i64 {
    var best: i64 = 0;
    for x in xs {
        if x > best {
            best = x;
        }
    }
    return best;
}

test "the largest is in the array" for all xs: [i64] {
    if xs.len() > 0 {
        var found: bool = false;
        for x in xs {
            if x == largest(xs) {
                found = true;
            }
        }
        assert(found);
    }
}

test "plain and passing" {
    assert(largest([1, 5, 2]) == 5);
}

test "plain and failing" {
    assert(largest([-3]) == -3);
}
"#,
    );
    let v = p.json(&["test", "p.anv"]);
    let t = &v["tests"][0];
    // Seeded and shrunk: the same small counterexample every run.
    assert_eq!((t["ok"].as_bool(), t["inputs"].as_str()), (Some(false), Some("xs: [-1]")), "{v}");
    assert_eq!(p.json(&["test", "p.anv"])["tests"][0], *t, "runs repeat");
    assert_eq!(v["cases"], 100);
    let other_seed = p.json(&["test", "p.anv", "--seed", "7", "--cases", "300"]);
    assert_eq!(other_seed["cases"], 300);
    assert_eq!(other_seed["tests"][0]["ok"], false, "{other_seed}");

    // Natively the plain tests run again and must agree, panics included.
    let v = p.json(&["test", "p.anv", "--native"]);
    assert_eq!(v["tests"][1]["native"], "ok", "{v}");
    let failing = &v["tests"][2];
    assert_eq!(failing["native"].as_str().unwrap(), format!("panic: {}", failing["panic"].as_str().unwrap()));
    assert!(v["tests"][0].get("native").is_none(), "property tests run in the interpreter only");
}

#[test]
fn c_functions_are_traced_and_their_failures_are_loud() {
    let p = Scratch::new("ffi");
    std::fs::create_dir_all(p.0.join("src/c")).unwrap();
    p.write("src/c/twice.c", "#include <stdint.h>\nint64_t twice(int64_t n) { return n * 2; }\n");
    p.write(
        "src/main.anv",
        "extern \"c/twice.c\" fn twice(n: i64) -> i64;\n\nfn main() uses io {\n    print(twice(21));\n}\n",
    );
    let v = p.json(&["trace", "src/main.anv"]);
    let calls: Vec<String> = v["events"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| match (e["call"].as_str(), e["return"].as_str()) {
            (Some(f), _) => Some(format!("call {f}({})", e["args"].as_str().unwrap())),
            (_, Some(f)) => Some(format!("{f} returned {}", e["value"].as_str().unwrap())),
            _ => None,
        })
        .collect();
    assert_eq!(calls, ["call main()", "call twice(n: 21)", "twice returned 42", "main returned nothing"], "{v}");

    // C that does not compile stops the run, with the compiler's own message.
    p.write("src/c/twice.c", "int64_t twice(int64_t n) { return n * ; }\n");
    for args in [&["run", "src/main.anv"][..], &["build", "src/main.anv"][..]] {
        let out = p.anvil(args);
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(!out.status.success() && err.contains("could not compile") && err.contains("twice.c"), "{err}");
    }

    // An executable refuses a clock it does not know.
    p.write("src/c/twice.c", "#include <stdint.h>\nint64_t twice(int64_t n) { return n * 2; }\n");
    let exe = p.0.join(format!("main{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/main.anv", "-o", exe.to_str().unwrap()]).status.success());
    let out = Command::new(&exe).env("ANVIL_CLOCK", "fast").output().unwrap();
    assert_eq!(out.status.code(), Some(70));
    assert!(String::from_utf8_lossy(&out.stderr).contains("ANVIL_CLOCK must be unset"), "{out:?}");
    let out = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "42\n");
}

const ECHO: &str = "fn main() -> i64 uses io, fs {
    for a in args() {
        print(\"arg [{a}]\");
    }
    var n: i64 = 0;
    var more: bool = true;
    while more {
        match read_line() {
            Some(value: line) => {
                print(\"line [{line}]\");
                n = n + 1;
            }
            None => { more = false; }
        }
    }
    match write_file(path: \"out.txt\", text: \"{n} lines\") {
        Ok(value: _) => {}
        Err(error: _) => { return 1; }
    }
    match read_file(\"out.txt\") {
        Ok(value: t) => { print(\"file [{t}]\"); }
        Err(error: _) => { return 2; }
    }
    return 0;
}

test \"t\" {
    assert(true);
}
";

/// Runs `program` in `dir` with `stdin` and `env`, and returns what it did.
fn run_with(program: &Path, args: &[&str], dir: &Path, stdin: &[u8], env: &[(&str, &str)]) -> Output {
    let mut child = Command::new(program)
        .args(args)
        .current_dir(dir)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(stdin).unwrap();
    child.wait_with_output().unwrap()
}

#[test]
fn programs_take_arguments_stdin_and_files() {
    let p = Scratch::new("input");
    p.write("src/echo.anv", ECHO);
    let written = p.0.join("out.txt");
    let take_written = || {
        let text = std::fs::read_to_string(&written).ok();
        let _ = std::fs::remove_file(&written);
        text
    };

    // `anvil run`: the arguments after `--`, its own stdin ("\r\n" ends a line too), real files.
    let anvil_exe = Path::new(env!("CARGO_BIN_EXE_anvil"));
    let out = run_with(anvil_exe, &["run", "src/echo.anv", "--", "h\u{e9}llo", "a b"], &p.0, b"one\r\ntwo", &[]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert_eq!(text, "arg [h\u{e9}llo]\narg [a b]\nline [one]\nline [two]\nfile [2 lines]\n", "{out:?}");
    assert_eq!(take_written().as_deref(), Some("2 lines"));
    p.write("in.txt", "x\n");
    let out = p.anvil(&["run", "src/echo.anv", "--input", "in.txt"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "line [x]\nfile [1 lines]\n");
    assert_eq!(take_written().as_deref(), Some("1 lines"));

    // Checked runs never write to the disk: a trace keeps its writes in memory.
    // `--json` goes before `--`: everything after it is the program's.
    let v = json_of(&p.anvil(&["trace", "src/echo.anv", "--input", "in.txt", "--json", "--", "z"]));
    let prints: Vec<&str> = v["events"].as_array().unwrap().iter().filter_map(|e| e["print"].as_str()).collect();
    assert_eq!(prints, ["arg [z]", "line [x]", "file [1 lines]"], "{v}");
    assert_eq!(take_written(), None);
    let out = p.anvil(&["trace", "src/echo.anv", "--test", "t", "--", "z"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("tests run without them"), "{out:?}");

    // An executable: real arguments (UTF-16 on Windows, kept as UTF-8), stdin and files.
    let exe = p.0.join(format!("echo{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/echo.anv", "-o", exe.to_str().unwrap()]).status.success());
    let out = run_with(&exe, &["h\u{e9}llo", ""], &p.0, b"three\n", &[]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "arg [h\u{e9}llo]\narg []\nline [three]\nfile [1 lines]\n");
    assert_eq!(take_written().as_deref(), Some("1 lines"));
    // ANVIL_FS=memory keeps writes off the disk, as in goldens; any other value is loud.
    let out = run_with(&exe, &[], &p.0, b"", &[("ANVIL_FS", "memory")]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "file [0 lines]\n");
    assert_eq!(take_written(), None);
    let out = run_with(&exe, &[], &p.0, b"", &[("ANVIL_FS", "disk")]);
    assert_eq!(out.status.code(), Some(70));
    assert!(String::from_utf8_lossy(&out.stderr).contains("ANVIL_FS must be unset"), "{out:?}");

    // A golden's input file gives it arguments and stdin, on both backends.
    p.write("anvil.toml", "[project]\nname = \"io\"\nfiles = [\"src/*.anv\"]\n");
    std::fs::create_dir_all(p.0.join("golden/src")).unwrap();
    p.write("golden/src/echo.anv.in", "arg: g\n---\nl1\n");
    let v = p.json(&["golden", "approve", "src/echo.anv"]);
    assert_eq!(v["stdout"], "arg [g]\nline [l1]\nfile [1 lines]\n", "{v}");
    let v = p.json(&["golden", "check", "--native"]);
    assert_eq!(v["results"][0]["status"], "ok", "{v}");
    assert_eq!(take_written(), None);
    p.write("golden/src/echo.anv.in", "arg g\n---\n");
    let v = p.json(&["golden", "check"]);
    assert!(v["results"][0]["detail"].as_str().unwrap().contains("unknown line `arg g`"), "{v}");
}

#[test]
fn fuzzed_programs_agree_on_both_backends() {
    let p = Scratch::new("fuzz");
    let v = p.json(&["fuzz", "--seed", "1", "--count", "3"]);
    assert_eq!((v["ok"].as_bool(), v["failed"].as_u64()), (Some(true), Some(0)), "{v}");
    let statuses: Vec<&str> = v["programs"].as_array().unwrap().iter().map(|r| r["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["same", "same", "same"]);
}

#[test]
fn usage_is_approved_and_growth_is_found() {
    let p = hello_project("usage");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let usage_findings = |v: &serde_json::Value| -> Vec<String> {
        v["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == "usage")
            .map(|f| f["message"].as_str().unwrap().to_string())
            .collect()
    };
    let twice = "fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"twice\" {\n    assert(twice(2) == 4);\n}\n";

    // Never approved: a finding for each file that runs, saying how to approve it.
    let found = usage_findings(&json_of(&p.anvil(&["verify", "--json"])));
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(
        found[1].starts_with("src/maths.anv has no approved usage; check it with `anvil usage src/maths.anv`"),
        "{found:?}"
    );
    let out = p.anvil(&["usage", "src/maths.anv", "--json"]);
    assert_eq!(out.status.code(), Some(1));
    let u = json_of(&out);
    let run = &u["files"][0]["runs"][0];
    assert_eq!(run["run"], "test \"twice\"", "{u}");
    let steps = run["steps"].as_u64().unwrap();
    assert!(steps > 0, "{u}");
    let approved = p.json(&["usage", "approve"]);
    assert_eq!(approved["approved"].as_array().unwrap().len(), 2, "{approved}");
    let file = std::fs::read_to_string(p.0.join("golden/src/maths.anv.usage")).unwrap();
    assert_eq!(file, format!("test \"twice\": {steps} steps, 0 bytes, 0 copied\n"));
    assert!(usage_findings(&json_of(&p.anvil(&["verify", "--json"]))).is_empty());
    assert!(p.anvil(&["usage"]).status.success());

    // More work: a finding with the numbers, and how to accept it.
    p.write(
        "src/maths.anv",
        &twice.replace(
            "return n * 2;",
            "var r: i64 = 0;\n    for _i in 0..2 {\n        r = r + n;\n    }\n    return r;",
        ),
    );
    let found = usage_findings(&json_of(&p.anvil(&["verify", "--json"])));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with(&format!("usage test \"twice\": {steps} -> ")), "{found:?}");
    assert!(found[0].contains(" steps (+"), "{found:?}");
    assert!(
        found[0].ends_with("if that is meant, `anvil usage approve src/maths.anv` (or `anvil verify --approve-usage`)"),
        "{found:?}"
    );
    assert_eq!(p.anvil(&["usage"]).status.code(), Some(1));
    assert_eq!(p.json(&["usage", "approve", "src/maths.anv"])["approved"][0]["approved"], "changed");

    // Less: listed, not a finding; approving keeps the gain.
    p.write("src/maths.anv", twice);
    let out = p.anvil(&["usage", "src/maths.anv"]);
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("(less)") && text.contains("approve it to keep the gain"), "{text}");
    assert!(usage_findings(&json_of(&p.anvil(&["verify", "--json"]))).is_empty());
    assert!(p.anvil(&["usage", "approve", "src/maths.anv"]).status.success());

    // A new test is not approved yet; a failing one is not measured, and cannot be approved.
    p.write("src/maths.anv", &format!("{twice}\ntest \"again\" {{\n    assert(twice(3) == 6);\n}}\n"));
    let found = usage_findings(&json_of(&p.anvil(&["verify", "--json"])));
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].starts_with("usage test \"again\": ") && found[0].contains("is not approved yet"), "{found:?}");
    p.write("src/maths.anv", &format!("{twice}\ntest \"again\" {{\n    assert(twice(3) == 7);\n}}\n"));
    let out = p.anvil(&["usage", "approve", "src/maths.anv"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("test \"again\" cannot be measured, as it fails"), "{out:?}");
}

/// Measures a program natively: (heap bytes asked for, the most held at once, objects).
fn heap_of(p: &Scratch, src: &str) -> (u64, u64, u64) {
    p.write("src/hello.anv", src);
    let v = p.json(&["measure", "src/hello.anv"]);
    assert_eq!(v["ok"], true, "{v}");
    let h = &v["programs"][0]["native"];
    (h["allocated"].as_u64().unwrap(), h["peak"].as_u64().unwrap(), h["objects"].as_u64().unwrap())
}

#[test]
fn workers_out_of_stack_at_once_say_so_once() {
    // They reach the end of their stacks together. It happened in 4% of runs, and 10% on a busy machine.
    let p = hello_project("overflow_once");
    p.write(
        "src/deep.anv",
        "fn deep(n: i64) -> i64 {\n    return 1 + deep(n + 1);\n}\n\nfn main() uses io {\n    var xs: [i64] = [];\n    for i in 0..64 {\n        xs.push(i);\n    }\n    print(xs.parallel_map(deep).len());\n}\n",
    );
    let exe = p.0.join(format!("deep{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/deep.anv", "--out", exe.to_str().unwrap()]).status.success());
    for _ in 0..60 {
        let o = Command::new(&exe).output().unwrap();
        assert_eq!(o.status.code(), Some(101));
        assert_eq!(String::from_utf8_lossy(&o.stderr).trim_end(), "panic: stack overflow: calls nested too deeply");
    }
}

#[test]
fn a_loop_copies_only_what_it_would_have_written() {
    // The check for a second owner moves ahead of a loop only when the first round is sure to write.
    let p = hello_project("owner_ahead");
    let bytes = |round: &str| {
        heap_of(&p, &format!("fn main() uses io {{\n    var xs: [i64] = [];\n    for i in 0..100000 {{\n        xs.push(i);\n    }}\n    var ys: [i64] = xs;\n{round}    print(\"{{xs[0]}} {{ys[0]}} {{ys.len()}}\");\n}}\n")).0
    };
    let none = bytes("    if xs[0] > 5 {\n        ys[0] = 1;\n    }\n");
    let wrote = bytes("    for i in 0..3 {\n        ys[i] = 1;\n    }\n");
    assert!(wrote >= none + 700_000, "a sure write copies once: {none} then {wrote}");
    assert!(wrote <= none + 1_000_000, "a sure write copies once: {none} then {wrote}");
    for (what, round) in [
        ("no rounds", "    for i in 0..0 {\n        ys[0] = i;\n    }\n"),
        ("backwards", "    for i in 5..2 {\n        ys[0] = i;\n    }\n"),
        ("nothing to walk", "    let e: [i64] = [];\n    for x in e {\n        ys[0] = x;\n    }\n"),
        (
            "a false condition",
            "    var n: i64 = 0;\n    while n > 0 {\n        ys[0] = n;\n        n = n - 1;\n    }\n",
        ),
        (
            "continue first",
            "    for i in 0..3 {\n        if i >= 0 {\n            continue;\n        }\n        ys[0] = i;\n    }\n",
        ),
        (
            "break first",
            "    for i in 0..3 {\n        if i >= 0 {\n            break;\n        }\n        ys[0] = i;\n    }\n",
        ),
        ("a write not taken", "    for i in 0..3 {\n        if i > 5 {\n            ys[0] = i;\n        }\n    }\n"),
    ] {
        // An empty array of its own is a few bytes; a copy would be hundreds of thousands.
        let got = bytes(round);
        assert!(got < none + 1000, "{what} made a copy: {none} then {got}");
    }
}

#[test]
fn native_memory_is_measured() {
    let p = hello_project("measure");
    const ADD: &str =
        "fn add(xs: [i64], x: i64) -> [i64] {\n    var ys: [i64] = xs;\n    ys.push(x);\n    return ys;\n}\n\n";
    let updates = |n: u64, keep: &str, read: &str| {
        format!("{ADD}fn main() uses io {{\n    var xs: [i64] = [];\n    var total: i64 = 0;\n    for i in 0..{n} {{\n{keep}        xs = add(xs: xs, x: i);\n        total = total + 1{read};\n    }}\n    print(\"{{xs.len()}} {{total}}\");\n}}\n")
    };

    // An update handed the only reference does not copy, natively: doubling n doubles the bytes.
    let (one, ..) = heap_of(&p, &updates(1000, "", ""));
    let (two, ..) = heap_of(&p, &updates(2000, "", ""));
    assert!(two <= one * 9 / 4, "moved updates grow faster than n: {one} then {two}");
    // A copy kept each round makes it quadratic: doubling n quadruples them, far above the rest.
    let keep = "        let kept: [i64] = xs;\n";
    let (kept_one, ..) = heap_of(&p, &updates(1000, keep, " + kept.len()"));
    let (kept_two, ..) = heap_of(&p, &updates(2000, keep, " + kept.len()"));
    assert!(kept_two >= kept_one * 7 / 2, "kept copies do not grow quadratically: {kept_one} then {kept_two}");
    assert!(kept_one >= one * 20, "kept copies cost too little: {kept_one} against {one}");
    // A copy nothing reads again lets go at once, so it costs nothing.
    let (dead, ..) = heap_of(&p, &updates(1000, "        let _dead: [i64] = xs;\n", ""));
    assert_eq!(dead, one, "a dead copy still costs");

    // The same for text in a field.
    let field = |n: u64| {
        format!("struct Page {{\n    title: str,\n}}\n\nfn main() uses io {{\n    var p: Page = Page {{ title: \"\" }};\n    for _i in 0..{n} {{\n        p.title = p.title + \"x\";\n    }}\n    print(\"{{p.title.len()}}\");\n}}\n")
    };
    let (text_one, ..) = heap_of(&p, &field(4000));
    let (text_two, ..) = heap_of(&p, &field(8000));
    assert!(text_two <= text_one * 9 / 4, "text in a field grows faster than n: {text_one} then {text_two}");

    // Peak: what a loop's temporary holds is given back each round.
    let temps = format!(
        "{ADD}fn big(n: i64) -> [i64] {{\n    var xs: [i64] = [];\n    for i in 0..n {{\n        xs = add(xs: xs, x: i);\n    }}\n    return xs;\n}}\n\n\
         fn main() uses io {{\n    var total: i64 = 0;\n    for _r in 0..100 {{\n        total = total + big(1000).len();\n    }}\n    print(\"{{total}}\");\n}}\n"
    );
    let (allocated, peak, _) = heap_of(&p, &temps);
    assert!(allocated >= peak * 50, "the temporaries were not given back: {allocated} asked for, {peak} at most");

    // A local goes when nothing reads it again: two big arrays in turn peak at one, wherever the
    // first was last read, while two read together peak at both.
    const BUILD: &str = "fn build(n: i64) -> [i64] {\n    var xs: [i64] = [];\n    for i in 0..n {\n        xs.push(i);\n    }\n    return xs;\n}\n\n";
    let main = |body: &str| format!("{BUILD}fn main() uses io {{\n{body}}}\n");
    let (_, single, _) = heap_of(&p, &main("    let a: [i64] = build(100000);\n    print(a.len());\n"));
    let then_b = "    let b: [i64] = build(100000);\n    print(b.len());\n";
    let (_, both, _) = heap_of(&p, &main(&format!("    let a: [i64] = build(100000);\n{then_b}    print(a.len());\n")));
    assert!(both >= single * 19 / 10, "two read together should peak at both: {both} against {single}");
    let at_most_one = |what: &str, body: &str| {
        let (_, peak, _) = heap_of(&p, &main(&format!("{body}{then_b}")));
        assert!(peak <= single * 11 / 10, "{what}: {peak} at most, against {single} for one");
    };
    at_most_one("after a statement", "    let a: [i64] = build(100000);\n    print(a.len());\n");
    at_most_one("named twice", "    let a: [i64] = build(100000);\n    print(a[0] + a[1]);\n");
    at_most_one(
        "in a condition",
        "    let a: [i64] = build(100000);\n    if a.len() == 0 {\n        print(0);\n    }\n",
    );
    at_most_one("in a range", "    let a: [i64] = build(100000);\n    for i in 0..a.len() {\n        if i < 0 {\n            print(i);\n        }\n    }\n");
    at_most_one("after a loop", "    let a: [i64] = build(100000);\n    var t: i64 = 0;\n    for x in a {\n        t = t + x;\n    }\n    print(t);\n");
    at_most_one(
        "in another branch",
        "    let a: [i64] = build(100000);\n    let c: bool = 1 > 2;\n    if c {\n        print(a.len());\n    }\n",
    );
    at_most_one(
        "out of a match",
        "    let o: Option[[i64]] = Some(build(100000));\n    match o {\n        Some(value) => { print(value.len()); }\n        None => { print(0); }\n    }\n",
    );
    // A payload whose scrutinee is dead is not shared with it: changed in place, in both backends.
    let src = "fn grow(o: Option[[i64]]) -> i64 {\n    match o {\n        Some(value) => {\n            var v: [i64] = value;\n            v.push(1);\n            return v.len();\n        }\n        None => { return 0; }\n    }\n}\n\nfn make() -> Option[[i64]] {\n    return Some([1, 2, 3]);\n}\n\nfn twice() -> Option[i64] {\n    var v: [i64] = make()?;\n    v.push(1);\n    return Some(v.len());\n}\n\nfn main() uses io {\n    print(grow(make()));\n    match twice() {\n        Some(value) => { print(value); }\n        None => { print(0); }\n    }\n}\n";
    p.write("src/hello.anv", src);
    let v = p.json(&["measure", "src/hello.anv"]);
    assert_eq!(v["programs"][0]["copied"], 0, "{v}");

    // Exactly: two numbers' text and one result, each with its 24-byte header; the literal is static.
    let exact = "fn main() uses io {\n    let a: i64 = 12;\n    let b: i64 = 345;\n    let s: str = \"{a}-{b}\";\n    print(s);\n}\n";
    assert_eq!(heap_of(&p, exact), (86, 86, 3));

    // A program without a main has nothing to measure; a project measures those that do.
    assert_eq!(p.anvil(&["measure", "src/maths.anv"]).status.code(), Some(2));
    let all = p.json(&["measure"]);
    assert_eq!(all["programs"].as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all["programs"][0]["file"], "src/hello.anv", "{all}");
}

// ---- what fresh agents found writing real programs (M37) ----

#[test]
fn odd_characters_are_errors_not_crashes() {
    let p = hello_project("characters");
    // A byte-order mark: a mechanical fix removes it.
    std::fs::write(p.0.join("src/hello.anv"), format!("\u{feff}{HELLO}")).unwrap();
    let out = p.anvil(&["check", "src/hello.anv"]);
    assert_eq!(out.status.code(), Some(1), "{out:?}");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("E0001")
            || String::from_utf8_lossy(&out.stdout).contains("E0001"),
        "{out:?}"
    );
    assert!(p.anvil(&["fix", "src/hello.anv"]).status.success());
    assert_eq!(std::fs::read_to_string(p.0.join("src/hello.anv")).unwrap(), HELLO);
    // Anywhere else, in any width of character, next to any other.
    for c in ["\u{e9}", "\u{2192}", "\u{1f600}"] {
        for shape in ["{c}", "+{c}", "x {c} y", "={c}="] {
            let code = shape.replace("{c}", c);
            p.write("src/hello.anv", &format!("fn main() -> i64 {{\n    return 1 {code};\n}}\n"));
            let out = p.anvil(&["check", "src/hello.anv"]);
            assert_eq!(out.status.code(), Some(1), "{code}: {out:?}");
        }
    }
}

#[test]
fn golden_files_of_no_program_are_found() {
    let p = hello_project("orphans");
    p.write(
        "src/maths.anv",
        "fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"twice\" {\n    assert(twice(2) == 4);\n}\n",
    );
    std::fs::create_dir_all(p.0.join("golden/src")).unwrap();
    p.write("golden/src/hello.in", "arg: x\n---\n");
    p.write("golden/src/gone.anv.out", "exit: 0\n---\n");
    let v = p.json(&["verify"]);
    let found: Vec<String> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["message"].as_str().unwrap().contains("is not read"))
        .map(|f| f["message"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(
        found,
        [
            "golden/src/gone.anv.out is not read: no project file is named src/gone.anv",
            "golden/src/hello.in is not read: for src/hello.anv it would be golden/src/hello.anv.in",
        ],
        "{v}"
    );
}

#[test]
fn contracts_on_two_arguments_are_reached_and_their_allows_kept() {
    let p = hello_project("reach");
    p.write(
        "src/maths.anv",
        r#"fn swapped(xs: [i64], a: i64, b: i64) -> i64
    requires 0 <= a && a < xs.len()
    requires 0 <= b && b < xs.len()
{
    return xs[a] + xs[b];
}

allow contract "only one value is allowed, and nothing generates it"
fn exact(n: i64) -> i64
    requires n == 123456
{
    return n;
}

test "both" {
    assert(swapped(xs: [1, 2], a: 0, b: 1) == 3);
    assert(exact(123456) == 123456);
}
"#,
    );
    let v = p.json(&["verify"]);
    let contracts = |name: &str| {
        let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/maths.anv").unwrap();
        file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == name).unwrap().clone()
    };
    assert!(contracts("swapped")["checked"].as_u64().unwrap() >= 50, "{v}");
    // Nothing to check it on, so the allow is doing its job: neither finding is reported.
    assert_eq!(contracts("exact")["checked"], 0, "{v}");
    let about: Vec<&serde_json::Value> =
        v["open"].as_array().unwrap().iter().filter(|f| f["check"] == "contract" || f["check"] == "allow").collect();
    assert!(about.is_empty(), "{v}");
}

#[test]
fn mutate_runs_every_golden_case_and_leaves_sample_fns_alone() {
    let p = hello_project("mutate_cases");
    p.write(
        "src/greet.anv",
        r#"struct Name {
    text: str,
}

// Names made for the property test.
sample fn named(n: i64) -> Name {
    return Name { text: "n{n % 100}" };
}

fn main() uses io {
    let argv: [str] = args();
    if argv.len() == 0 {
        eprint("usage: greet NAME");
        exit(2);
    }
    print("hello {argv[0]}");
}

test "names are not empty" for all n: Name {
    assert(n.text.len() > 1);
}
"#,
    );
    p.write(
        "golden/src/greet.anv.in",
        "arg: Ada
---
",
    );
    p.write(
        "golden/src/greet.anv.no-args.in",
        "---
",
    );
    assert!(p.anvil(&["golden", "approve", "src/greet.anv"]).status.success());
    let v = json_of(&p.anvil(&["mutate", "src/greet.anv", "--json"]));
    let mutants = v["mutants"].as_array().unwrap();
    // The usage error runs only under the case, which notices its exit code changing.
    let exit = mutants.iter().find(|m| m["from"] == "2" && m["to"] == "3").expect("the exit code is mutated");
    assert_eq!(exit["by"], "the golden of src/greet.anv, case `no-args`", "{v}");
    // Nothing in the sample fn is mutated: other names would be just as valid.
    assert!(mutants.iter().all(|m| m["function"] == "main"), "{v}");
    assert_eq!(v["survived"], 0, "{v}");
    // Asked for by name, it is said to have nothing to mutate, and the rest still run.
    let v = json_of(&p.anvil(&["mutate", "src/greet.anv", "--only", "named,main", "--json"]));
    assert_eq!(v["nothing_to_mutate"], serde_json::json!(["named"]), "{v}");
    assert!(!v["mutants"].as_array().unwrap().is_empty(), "{v}");
}

#[test]
fn mutate_kills_by_usage_and_leaves_test_helpers_alone() {
    let p = hello_project("mutate_usage");
    p.write(
        "src/tri.anv",
        r#"// The n-th triangular number, 0 for none.
pub fn tri(n: i64) -> i64 {
    if n <= 0 {
        return 0;
    }
    var t: i64 = 0;
    for i in 1..n + 1 {
        t = t + i;
    }
    return t;
}

// Checks tri against the formula.
fn check_tri(n: i64) {
    assert(tri(n) == n * (n + 1) / 2);
}

test "tri" {
    assert(tri(0) == 0);
    assert(tri(1) == 1);
    check_tri(4);
    check_tri(10);
}
"#,
    );
    // `n <= 0` to `n < 0` gives the same answers, the long way round for 0.
    let slower = |v: &serde_json::Value| -> serde_json::Value {
        v["mutants"].as_array().unwrap().iter().find(|m| m["from"] == "<=").expect("`<=` is mutated").clone()
    };
    let out = p.anvil(&["mutate", "src/tri.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("has no approved usage, so a mutant that only makes it slower survives"), "{text}");
    let v = json_of(&p.anvil(&["mutate", "src/tri.anv", "--json"]));
    assert_eq!(slower(&v)["status"], "survived", "{v}");
    // The helper only tests use is left alone, and said to be.
    assert_eq!(v["test_helpers"], serde_json::json!(["check_tri"]), "{v}");
    assert!(v["mutants"].as_array().unwrap().iter().all(|m| m["function"] == "tri"), "{v}");
    // With its usage approved, the slower mutant is what verify would report: killed.
    assert!(p.anvil(&["usage", "approve", "src/tri.anv"]).status.success());
    let v = json_of(&p.anvil(&["mutate", "src/tri.anv", "--json"]));
    let m = slower(&v);
    assert_eq!(m["status"], "killed", "{v}");
    assert_eq!(m["by_usage"], true, "{v}");
    let by = m["by"].as_str().unwrap();
    assert!(by.starts_with("the approved usage of test \"tri\" in src/tri.anv ("), "{by}");
    assert!(by.contains(" steps, approved "), "{by}");
    assert_eq!(v["killed_by_usage"], 1, "{v}");
    // A mutant a test fails is still killed by the test.
    let wrong = v["mutants"].as_array().unwrap().iter().find(|m| m["from"] == "+" && m["to"] == "-").unwrap();
    assert_eq!(wrong["by_usage"], false, "{v}");
    assert_eq!(v["survived"], 0, "{v}");
    // Asked for by name, a helper is not "nothing to mutate", and not an unknown name.
    let v = json_of(&p.anvil(&["mutate", "src/tri.anv", "--only", "check_tri", "--json"]));
    assert_eq!(v["nothing_to_mutate"], serde_json::json!([]), "{v}");
    assert_eq!(v["test_helpers"], serde_json::json!(["check_tri"]), "{v}");
    // Growth that was there before the mutant is not its doing: with every approved number below
    // what the unchanged runs take, a mutant that takes no more still survives.
    let mut text = std::fs::read_to_string(p.0.join("src/tri.anv")).unwrap();
    text.push_str(
        "\n// The larger of the two.\npub fn larger(a: i64, b: i64) -> i64 {\n    if a >= b {\n        return a;\n    }\n    \
         return b;\n}\n\ntest \"larger\" {\n    assert(larger(a: 1, b: 2) == 2);\n    assert(larger(a: 3, b: 1) == 3);\n}\n",
    );
    p.write("src/tri.anv", &text);
    assert!(p.anvil(&["usage", "approve", "src/tri.anv"]).status.success());
    let usage = p.0.join("golden/src/tri.anv.usage");
    let low: String = std::fs::read_to_string(&usage)
        .unwrap()
        .lines()
        .map(|l| format!("{}: 1 steps, 0 bytes, 0 copied\n", l.rsplit_once(": ").unwrap().0))
        .collect();
    std::fs::write(&usage, low).unwrap();
    let v = json_of(&p.anvil(&["mutate", "src/tri.anv", "--only", "larger", "--json"]));
    let same = v["mutants"].as_array().unwrap().iter().find(|m| m["from"] == ">=").expect("`>=` is mutated");
    assert_eq!(same["status"], "survived", "{v}");
}

#[test]
fn api_changes_to_promises_do_not_break_users() {
    let p = hello_project("api_promises");
    let lib = "// Halves an even count.\npub fn half(n: i64) -> i64\n    requires n >= 0\n{\n    return n / 2;\n}\n\
               \ntest \"half\" {\n    assert(half(4) == 2);\n}\n";
    p.write("src/lib.anv", lib);
    p.write("src/app.anv", "import lib.{half};\n\nfn main() uses io {\n    print(\"{half(8)}\");\n}\n");
    assert!(p.anvil(&["api", "approve", "src/lib.anv"]).status.success());
    // A steps bound and an ensures: promises verify holds it to; callers write nothing for them.
    p.write(
        "src/lib.anv",
        &lib.replace("    requires n >= 0\n", "    requires n >= 0\n    ensures result >= 0\n    steps 10\n"),
    );
    let v = json_of(&p.anvil(&["api", "src/lib.anv", "--json"]));
    let changes = &v["files"][0]["changes"];
    assert_eq!(changes[0]["kind"], "promised", "{v}");
    let found = json_of(&p.anvil(&["verify", "--json"]));
    let api: Vec<&str> = found["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "api" && f["file"] == "src/lib.anv")
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(api.len(), 1, "{api:?}");
    assert!(api[0].contains("changed what `half` promises") && api[0].contains("need no change"), "{api:?}");
    // A requires changes what callers may pass: that breaks them.
    p.write("src/lib.anv", &lib.replace("requires n >= 0", "requires n >= 2"));
    let v = json_of(&p.anvil(&["api", "src/lib.anv", "--json"]));
    assert_eq!(v["files"][0]["changes"][0]["kind"], "changed", "{v}");
}

#[test]
fn usage_regressions_of_a_file_are_one_finding() {
    let p = hello_project("usage_grouped");
    let maths = "fn twice(n: i64) -> i64 {\n    return n * 2;\n}\n\ntest \"twice\" {\n    assert(twice(2) == 4);\n}\n\
                 \ntest \"twice more\" {\n    assert(twice(twice(1)) == 4);\n}\n";
    p.write("src/maths.anv", maths);
    assert!(p.anvil(&["usage", "approve", "src/maths.anv"]).status.success());
    p.write(
        "src/maths.anv",
        &maths.replace(
            "return n * 2;",
            "var r: i64 = 0;\n    for _i in 0..2 {\n        r = r + n;\n    }\n    return r;",
        ),
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let found: Vec<&str> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "usage" && f["file"] == "src/maths.anv")
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(
        found[0]
            .starts_with("usage of 2 run(s) differs from the approved (2 change(s)), the most test \"twice more\": "),
        "{found:?}"
    );
    assert!(found[0].contains("each is in `anvil usage src/maths.anv`"), "{found:?}");
    // `anvil usage` still lists each.
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/maths.anv"]).stdout).to_string();
    assert!(text.contains("test \"twice\": ") && text.contains("test \"twice more\": "), "{text}");
}

#[test]
fn cost_says_when_the_size_explains_little() {
    let p = hello_project("cost_explains");
    p.write(
        "src/walk.anv",
        r#"// Steps of the Collatz walk from n down to 1: they follow n's value, not its size.
pub fn collatz(n: i64) -> i64
    requires n >= 1 && n <= 400
{
    var k: i64 = 0;
    var x: i64 = n;
    while x != 1 {
        if x % 2 == 0 {
            x = x / 2;
        } else {
            x = 3 * x + 1;
        }
        k = k + 1;
    }
    return k;
}

// The sum of xs: its steps follow its length.
pub fn total(xs: [i64]) -> i64 {
    var t: i64 = 0;
    for x in xs {
        t = t.wrapping_add(x);
    }
    return t;
}
"#,
    );
    let v = p.json(&["cost", "src/walk.anv"]);
    let of = |name: &str| {
        v["functions"].as_array().unwrap().iter().find(|f| f["function"] == name).unwrap()["steps"].clone()
    };
    let walk = of("collatz");
    assert_ne!(walk["growth"], "constant", "{v}");
    assert!(walk["explains_percent"].as_u64().unwrap() < 50, "{v}");
    let sum = of("total");
    assert_eq!(sum["growth"], "linear", "{v}");
    assert!(sum["explains_percent"].as_u64().unwrap() >= 90, "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["cost", "src/walk.anv"]).stdout).to_string();
    let most = walk["most"].as_u64().unwrap();
    assert!(text.contains("but n explains little of it"), "{text}");
    assert!(text.contains(&format!("`steps {most}` holds for every call measured")), "{text}");
    assert_eq!(text.matches("explains little").count(), 1, "{text}");
}

#[test]
fn layout_errors_say_how_the_line_is_laid_out() {
    let p = hello_project("layout_notes");
    p.write(
        "src/lib.anv",
        "// One.\npub fn one() -> i64 {\n    return 1;\n}\n\n// A pair.\npub struct Pair {\n    a: i64,\n}\n",
    );
    p.write(
        "src/app.anv",
        "import lib.{one, Pair};\n\nfn main() uses io {\n    let p: Pair = Pair { a: one() };\n    print(\"{p.a}\");\n}\n",
    );
    let notes = |file: &str| -> Vec<String> {
        let v = p.json(&["check", file]);
        v["diagnostics"][0]["notes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["message"].as_str().unwrap().to_string())
            .collect()
    };
    let n = notes("src/app.anv");
    assert!(n.contains(&"laid out, line 1 reads: import lib.{Pair, one};".to_string()), "{n:?}");
    assert!(n.iter().any(|m| m.starts_with("imported names are listed in byte order")), "{n:?}");
    p.write("src/hello.anv", "fn main() uses io {\r\n    print(\"hello\");\r\n}\r\n");
    let n = notes("src/hello.anv");
    assert!(n.iter().any(|m| m.starts_with("its lines end in CRLF")), "{n:?}");
}

#[test]
fn mutate_runs_what_reaches_the_function_and_says_how_far_it_is() {
    let p = hello_project("reaching");
    p.write(
        "src/maths.anv",
        r#"fn count(n: i64) -> i64 {
    var i: i64 = 0;
    while i < n {
        i = i + 1;
    }
    return i;
}

fn other(n: i64) -> i64 {
    return n * 2;
}

test "count" {
    assert(count(3) == 3);
}

test "other" {
    assert(other(2) == 4);
}
"#,
    );
    let out = p.anvil(&["mutate", "src/maths.anv", "--json"]);
    let v = json_of(&out);
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("mutate: "), "{out:?}");
    let by = |to: &str| -> String {
        let m = v["mutants"].as_array().unwrap().iter().find(|m| m["to"] == to).unwrap();
        m["by"].as_str().unwrap_or("").to_string()
    };
    // Each is noticed by the test that reaches it, whatever the order, and a loop that no longer
    // ends runs out of a budget set by its own test.
    assert_eq!(by("/"), "test \"other\" in src/maths.anv", "{v}");
    assert_eq!(by("-"), "test \"count\" in src/maths.anv (it ran out of steps)", "{v}");
    // The same answers over and over, whatever the threads.
    let again = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    assert_eq!(v["mutants"], again["mutants"]);
}

#[test]
fn measure_takes_a_programs_input() {
    let p = hello_project("measure_input");
    p.write("input.txt", "abc\n");
    p.write(
        "src/hello.anv",
        "fn main() uses io {\n    let all: bytes = read_stdin();\n    print(\"{all.len()} {args().len()}\");\n}\n",
    );
    let v = json_of(&p.anvil(&["measure", "src/hello.anv", "--json", "--input", "input.txt", "--", "x", "y"]));
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["programs"][0]["steps"].as_u64().unwrap() > 0, "{v}");
    assert_eq!(p.anvil(&["measure", "--input", "input.txt"]).status.code(), Some(2));
}

#[test]
fn help_is_not_an_error() {
    for word in ["--help", "-h", "help"] {
        let out = anvil(&[word]);
        assert_eq!(out.status.code(), Some(0), "{word}");
        assert!(String::from_utf8_lossy(&out.stdout).starts_with("usage: anvil"), "{word}");
        let after = anvil(&["fuzz", word]);
        assert!(word == "help" || after.status.code() == Some(0), "fuzz {word}");
    }
}

#[test]
fn text_built_on_a_call_and_arguments_read_twice_do_not_copy() {
    let p = hello_project("handed_last");
    let quoted = |n: u64| {
        format!("fn quoted(s: str) -> str {{\n    return s + \"x\";\n}}\n\nfn main() uses io {{\n    var s: str = \"\";\n    for _i in 0..{n} {{\n        s = quoted(s) + \", \";\n    }}\n    print(\"{{s.len()}}\");\n}}\n")
    };
    let (one, ..) = heap_of(&p, &quoted(4000));
    let (two, ..) = heap_of(&p, &quoted(8000));
    assert!(two <= one * 9 / 4, "text on a call's result grows faster than n: {one} then {two}");
    let v = p.json(&["measure", "src/hello.anv"]);
    assert_eq!(v["programs"][0]["copied"], 0, "{v}");

    let read_twice = |n: u64| {
        format!("fn grown(xs: [i64], n: i64) -> [i64] {{\n    var ys: [i64] = xs;\n    ys.push(n);\n    return ys;\n}}\n\nfn main() uses io {{\n    var xs: [i64] = [];\n    for _i in 0..{n} {{\n        xs = grown(xs: xs, n: xs.len());\n    }}\n    print(\"{{xs.len()}}\");\n}}\n")
    };
    let (one, ..) = heap_of(&p, &read_twice(1000));
    let (two, ..) = heap_of(&p, &read_twice(2000));
    assert!(two <= one * 9 / 4, "an argument read twice grows faster than n: {one} then {two}");
    let v = p.json(&["measure", "src/hello.anv"]);
    assert_eq!(v["programs"][0]["copied"], 0, "{v}");
}

#[test]
fn names_used_side_by_side_are_told_apart() {
    let p = hello_project("side_by_side");
    p.write(
        "src/maths.anv",
        "fn f(o: Option[i64], r: Option[str]) -> i64 {\n    var t: i64 = 0;\n    match o {\n        Some(x) => { t = t + x; }\n        None => {}\n    }\n    match r {\n        Some(x) => { t = t + x.len(); }\n        None => {}\n    }\n    return t;\n}\n\ntest \"both\" {\n    assert(f(o: Some(1), r: Some(\"ab\")) == 3);\n    assert(f(o: None, r: None) == 0);\n}\n",
    );
    assert!(p.anvil(&["test", "src/maths.anv"]).status.success());
    // Each has its own type, from where it is written.
    let first = p.json(&["type-at", "src/maths.anv", "4", "14"]);
    let second = p.json(&["type-at", "src/maths.anv", "8", "14"]);
    assert_eq!(first["declaration"]["detail"], "i64", "{first}");
    assert_eq!(second["declaration"]["detail"], "str", "{second}");
    // Named by a position, references stay with the one declared there.
    let refs = p.json(&["refs", "src/maths.anv", "4:14"]);
    let uses = refs["declarations"][0]["uses"].as_array().unwrap();
    let lines: Vec<u64> = uses.iter().map(|r| r["line"].as_u64().unwrap()).collect();
    assert_eq!(lines, [4], "{refs}");
}

// The budget was once the last test's steps alone, so any bigger test "noticed" every mutant.
#[test]
fn a_big_test_does_not_notice_mutants_it_never_reaches() {
    let p = hello_project("budget");
    p.write(
        "src/maths.anv",
        r#"fn busy(n: i64) -> i64 {
    var i: i64 = 0;
    while i < n {
        i = i + 1;
    }
    return i;
}

fn loose(a: i64, b: bool) -> bool {
    return a >= 0 || b;
}

test "big" {
    assert(busy(50000) == 50000);
}

test "small, and last" {
    assert(loose(a: 1, b: true));
}
"#,
    );
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    let m = v["mutants"].as_array().unwrap().iter().find(|m| m["from"] == "||").unwrap();
    assert_eq!(m["status"], "survived", "{v}");
}

#[test]
fn a_for_loop_over_an_array_nothing_else_holds_copies_nothing() {
    let v = json_of(&anvil(&[
        "profile",
        "tests/programs/for_hands_out.anv",
        "--test",
        "what the loop hands out can be changed without copying",
        "--json",
    ]));
    assert_eq!(v["copied"], 0, "{v}");
    // The rows are read again after the loop: each is copied when changed.
    let v = json_of(&anvil(&["profile", "tests/programs/for_hands_out.anv", "--json"]));
    let sites: Vec<&str> = v["copies"].as_array().unwrap().iter().map(|c| c["line"].as_str().unwrap()).collect();
    assert_eq!(sites, ["row.push(1);"], "{v}");
}

#[test]
fn profile_counts_by_line_without_changing_the_run() {
    let p = hello_project("lines");
    p.write(
        "src/lines.anv",
        r#"fn work(n: i64) -> i64 {
    var total: i64 = 0;
    for i in 0..n {
        total = total + i;
    }
    return total;
}

fn main() uses io {
    let a: i64 = work(1000);
    print(a);
    print("{a}{a}");
}
"#,
    );
    let v = json_of(&p.anvil(&["profile", "src/lines.anv", "--json"]));
    let lines = v["lines"].as_array().unwrap();
    let at = |n: &str| lines.iter().find(|l| l["at"] == n).unwrap().clone();
    assert_eq!(at("src/lines.anv:4")["text"], "total = total + i;");
    assert_eq!(at("src/lines.anv:4")["steps"], 1000);
    // The loop's own rounds are on its line, not the last line of its body.
    assert_eq!(lines[0]["at"], "src/lines.anv:3", "{v}");
    assert_eq!(lines[0]["steps"], 1001, "{v}");
    // A call's work is on the callee's lines; the rest of the caller's line is its own.
    assert_eq!(at("src/lines.anv:10")["steps"], 1);
    assert!(at("src/lines.anv:12")["bytes"].as_u64().unwrap() > 0, "{v}");
    // Every step is on a line, and the run took as many as ever.
    let sum: u64 = lines.iter().map(|l| l["steps"].as_u64().unwrap()).sum();
    assert_eq!(v["steps"], sum, "{v}");
    let plain = json_of(&p.anvil(&["measure", "src/lines.anv", "--json"]));
    assert_eq!(plain["programs"][0]["steps"], v["steps"], "{plain}");
    assert_eq!(plain["programs"][0]["bytes"], v["bytes"], "{plain}");
    assert!(String::from_utf8_lossy(&p.anvil(&["profile", "src/lines.anv"]).stdout).contains("the costliest lines"));
}

#[test]
fn a_copy_names_the_call_further_up_that_kept_a_reference() {
    let p = hello_project("kept");
    p.write(
        "src/kept.anv",
        r#"fn add(xs: [i64]) -> [i64] {
    var out: [i64] = xs;
    out.push(1);
    return out;
}

fn pass(xs: [i64]) -> [i64] {
    return add(xs);
}

fn main() uses io {
    let xs: [i64] = [1, 2, 3];
    let ys: [i64] = pass(xs);
    print(xs.len() + ys.len());
}
"#,
    );
    let v = json_of(&p.anvil(&["profile", "src/kept.anv", "--json"]));
    let c = &v["copies"][0];
    assert_eq!(c["line"], "out.push(1);", "{v}");
    // `add` and `pass` were each handed theirs to keep; main kept its own.
    assert_eq!(c["from"][0]["args"][0]["moved"], true, "{v}");
    assert_eq!(c["kept_up"][0]["line"], "let ys: [i64] = pass(xs);", "{v}");
    assert_eq!(c["kept_up"][0]["args"][0]["kept"], "it is read again later", "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["profile", "src/kept.anv"]).stdout).to_string();
    assert!(text.contains("further up"), "{text}");
    assert!(text.contains("`xs` keeps a reference there"), "{text}");
}

#[test]
fn cost_sees_struct_fields_generic_instances_and_logarithms() {
    let p = hello_project("costs");
    p.write(
        "src/costs.anv",
        r#"struct Stack {
    items: [i64],
    tags: [i64],
}

fn total(s: Stack) -> i64
    requires s.items.len() == s.tags.len()
{
    var sum: i64 = 0;
    for i in 0..s.items.len() {
        sum = sum.wrapping_add(s.items[i].wrapping_mul(s.tags[i]));
    }
    return sum;
}

fn halvings(n: i64) -> i64
    requires n >= 0
{
    var left: i64 = n;
    var count: i64 = 0;
    while left > 0 {
        left = left / 2;
        count = count + 1;
    }
    return count;
}

fn first[T, U](xs: [T], _y: U) -> i64 {
    return xs.len();
}

test "all" {
    assert(total(Stack { items: [2], tags: [3] }) == 6);
    assert(halvings(8) == 4);
    assert(first(xs: [1], _y: "a") == 1);
    assert(first(xs: ["a"], _y: 1) == 1);
}
"#,
    );
    let v = json_of(&p.anvil(&["cost", "src/costs.anv", "--only", "total,halvings", "--json"]));
    let f = |name: &str| v["functions"].as_array().unwrap().iter().find(|f| f["function"] == name).unwrap().clone();
    let total = f("total");
    assert_eq!(total["steps"]["growth"], "linear", "{total}");
    assert!(total["steps"]["size"].as_str().unwrap().starts_with("s."), "{total}");
    assert!(total["measured"].as_u64().unwrap() >= 150, "{total}");
    let halvings = f("halvings");
    assert_eq!(halvings["steps"]["growth"], "logarithmic", "{halvings}");
    assert!(halvings["steps"]["suggested"].as_str().unwrap().contains("n.bit_len()"), "{halvings}");
    // By the generic's name, every instance; by the instance's, one, commas and all.
    let all = json_of(&p.anvil(&["cost", "src/costs.anv", "--only", "first", "--json"]));
    assert_eq!(all["functions"].as_array().unwrap().len(), 2, "{all}");
    let one = json_of(&p.anvil(&["cost", "src/costs.anv", "--only", "first[i64, str],halvings", "--json"]));
    assert_eq!(one["functions"].as_array().unwrap().len(), 2, "{one}");
    assert!(one["functions"].as_array().unwrap().iter().any(|f| f["function"] == "first[i64, str]"), "{one}");
}

#[test]
fn a_suggested_logarithmic_bound_holds() {
    let p = hello_project("logbound");
    p.write(
        "src/log.anv",
        r#"fn halvings(n: i64) -> i64
    requires n >= 0
    steps 3 * n.bit_len() + 4
{
    var left: i64 = n;
    var count: i64 = 0;
    while left > 0 {
        left = left / 2;
        count = count + 1;
    }
    return count;
}

test "halves" {
    assert(halvings(8) == 4);
}
"#,
    );
    let v = json_of(&p.anvil(&["cost", "src/log.anv", "--json"]));
    assert_eq!(v["functions"][0]["steps"]["bound_holds"], true, "{v}");
    assert_eq!(v["functions"][0]["steps"]["outgrows_bound"], false, "{v}");
}

#[test]
fn measure_can_leave_the_interpreter_out() {
    let p = hello_project("nativeonly");
    let v = json_of(&p.anvil(&["measure", "src/hello.anv", "--native-only", "--json"]));
    let row = &v["programs"][0];
    assert_eq!(row["steps"], serde_json::Value::Null, "{v}");
    assert!(row["native"]["allocated"].as_u64().is_some(), "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["measure", "src/hello.anv", "--native-only"]).stdout).to_string();
    assert!(text.contains(" - "), "{text}");
}

#[test]
fn constants_are_part_of_outlines_and_apis() {
    let v = json_of(&anvil(&["outline", "tests/programs/lib/limits.anv", "--json"]));
    let items = v["items"].as_array().unwrap();
    assert!(items.iter().any(|i| i["kind"] == "const" && i["name"] == "MOST" && i["pub"] == true), "{v}");
    let api = String::from_utf8_lossy(&anvil(&["api", "tests/programs/lib/limits.anv"]).stdout).to_string();
    assert!(api.contains("const MOST: i64 = 100"), "{api}");
    let refs = json_of(&anvil(&["refs", "tests/programs/constants.anv", "MOST", "--json"]));
    assert!(!refs["declarations"][0]["uses"].as_array().unwrap().is_empty(), "{refs}");
}

#[test]
fn a_constant_is_mutated_like_the_literal_it_replaces() {
    let p = hello_project("mutconst");
    p.write(
        "src/maths.anv",
        r#"const LIMIT: i64 = 10;
const UNSEEN: i64 = LIMIT * 2;

fn limit() -> i64 {
    return LIMIT;
}

fn unseen() -> bool {
    return UNSEEN > 0;
}

test "it" {
    assert(limit() == 10);
    assert(unseen());
}
"#,
    );
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    let mutants = v["mutants"].as_array().unwrap();
    let of = |f: &str, from: &str| {
        mutants.iter().find(|m| m["function"] == f && m["from"] == from).unwrap_or_else(|| panic!("{v}"))["status"]
            .clone()
    };
    assert_eq!(of("LIMIT", "10"), "killed", "{v}");
    assert_eq!(of("UNSEEN", "*"), "survived", "{v}");
}

#[test]
fn a_failed_assert_shows_both_sides_on_both_backends() {
    let v = json_of(&anvil(&["golden", "check", "tests/programs/assert_sides_number.anv", "--native", "--json"]));
    assert_eq!(v["ok"], true, "{v}");
    let text = std::fs::read_to_string("golden/tests/programs/assert_sides_number.anv.out")
        .or_else(|_| std::fs::read_to_string("../../golden/tests/programs/assert_sides_number.anv.out"))
        .unwrap();
    assert!(text.contains("  left:  3.0 m"), "{text}");
    assert!(text.contains("  right: 3.5 m"), "{text}");
    // And a test says it too.
    let p = hello_project("sides");
    p.write(
        "src/sides.anv",
        r#"fn f() -> str {
    return "a";
}

test "differs" {
    assert(f() == "b");
}
"#,
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/sides.anv"]).stdout).to_string();
    assert!(out.contains("left:  \"a\""), "{out}");
    assert!(out.contains("right: \"b\""), "{out}");
}

#[test]
fn a_statement_can_allow_its_mutants() {
    let p = hello_project("stmtallow");
    p.write(
        "src/maths.anv",
        r#"fn f(a: i64) -> i64 {
    var out: i64 = 0;
    allow mutants "the start is overwritten before it is read"
    out = 0;
    out = a + 1;
    return out;
}

test "it" {
    assert(f(1) == 2);
}
"#,
    );
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    let m = v["mutants"].as_array().unwrap();
    let at = |line: &str| {
        m.iter()
            .filter(|x| x["at"].as_str().unwrap().starts_with(line))
            .map(|x| x["status"].clone())
            .collect::<Vec<_>>()
    };
    assert!(at("4:").iter().all(|s| s == "allowed"), "{v}");
    assert!(!at("4:").is_empty(), "{v}");
    assert!(at("2:").iter().all(|s| s == "survived"), "{v}");
    assert_eq!(v["stale_allows"].as_array().unwrap().len(), 0, "{v}");
    // The formatter keeps it, and once nothing survives there it is stale.
    assert!(p.anvil(&["fmt", "src/maths.anv"]).status.success());
    p.write(
        "src/kept.anv",
        r#"fn g(a: i64) -> i64 {
    allow mutants "nothing survives here"
    return a + 1;
}

test "it" {
    assert(g(1) == 2);
}
"#,
    );
    let v = json_of(&p.anvil(&["mutate", "src/kept.anv", "--json"]));
    assert_eq!(v["stale_allows"].as_array().unwrap().len(), 1, "{v}");
}

#[test]
fn errors_saying_the_same_thing_are_counted() {
    let p = hello_project("same");
    let mut src = String::from("fn main() {\n");
    for i in 0..10 {
        src.push_str(&format!("    let _a{i}: bool = [\"x\"].contains(\"y\");\n"));
    }
    src.push_str("}\n");
    p.write("src/same.anv", &src);
    let out = String::from_utf8_lossy(&p.anvil(&["check", "src/same.anv"]).stderr).to_string();
    let out = if out.is_empty() {
        String::from_utf8_lossy(&p.anvil(&["check", "src/same.anv"]).stdout).to_string()
    } else {
        out
    };
    assert!(out.contains("... and 8 more error[E0406]"), "{out}");
    assert!(out.contains("10 error(s)"), "{out}");
    assert_eq!(json_of(&p.anvil(&["check", "src/same.anv", "--json"]))["diagnostics"].as_array().unwrap().len(), 10);
}

#[test]
fn first_usage_can_be_read_before_it_is_approved() {
    let p = hello_project("firstusage");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let out = String::from_utf8_lossy(&p.anvil(&["usage", "src/hello.anv"]).stdout).to_string();
    assert!(out.contains("(missing)") && out.contains(" steps, "), "{out}");
}

#[test]
fn a_golden_input_at_the_wrong_depth_is_named_when_approving() {
    let p = hello_project("inpath");
    p.write("golden/hello.anv.in", "arg: x\n");
    let v = json_of(&p.anvil(&["golden", "approve", "src/hello.anv", "--json"]));
    let unread = v["unread"].as_array().unwrap();
    assert_eq!(unread.len(), 1, "{v}");
    assert!(unread[0].as_str().unwrap().contains("it would be golden/src/hello.anv.in"), "{v}");
}

#[test]
fn coverage_waits_while_a_test_fails() {
    let p = hello_project("waits");
    p.write(
        "src/two.anv",
        r#"fn f(a: i64) -> i64 {
    if a > 0 {
        return 1;
    }
    return 0;
}

test "stops early" {
    assert(f(0) == 1);
    assert(f(1) == 1);
}
"#,
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    assert_eq!(v["coverage_judged"], false, "{v}");
    let open = v["open"].as_array().unwrap();
    assert!(open.iter().all(|f| f["check"] != "unreached" && f["check"] != "untested"), "{v}");
    assert!(open.iter().any(|f| f["check"] == "test"), "{v}");
}

#[test]
fn a_failed_assert_on_values_says_what_they_were_in_a_test() {
    let p = hello_project("compared");
    p.write(
        "src/rows.anv",
        r#"struct P {
    name: str,
    at: i64,
}

fn rows() -> [i64] {
    return [1, 2, 3, 4, 5, 6, 7, 8, 9, 10];
}

fn point() -> P {
    return P { name: "a", at: 1 };
}

test "arrays part" {
    assert(rows() == [1, 2, 3, 4, 5, 6, 7, 8, 9, 11]);
}

test "arrays of two lengths" {
    assert(rows()[0..2] == [1]);
}

test "structs" {
    assert(point() == P { name: "b", at: 1 });
}

test "options" {
    assert("a".find("b") == Some(1));
}
"#,
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/rows.anv"]).stdout).to_string();
    assert!(out.contains("first difference at element 9: 10 and 11"), "{out}");
    assert!(out.contains("lengths 2 and 1"), "{out}");
    assert!(out.contains("left:  P { name: \"a\", at: 1 }") || out.contains("left:  P"), "{out}");
    assert!(out.contains("right: Some(1)"), "{out}");
    // The panic itself is the same natively; the values are the interpreter's to add.
    let v = json_of(&p.anvil(&["test", "src/rows.anv", "--native", "--json"]));
    for t in v["tests"].as_array().unwrap() {
        assert!(!t["panic"].as_str().unwrap().contains("disagree"), "{v}");
        assert!(t["sides"].is_string(), "{v}");
    }
}

#[test]
fn a_test_kit_is_not_an_api() {
    let p = hello_project("kit");
    p.write(
        "src/testkit.anv",
        r#"pub fn doubled(x: i64) -> i64 {
    return x * 2;
}

test "it doubles" {
    assert(doubled(2) == 4);
}
"#,
    );
    p.write(
        "src/uses.anv",
        r#"import testkit.{doubled};

fn one() -> i64 {
    return 1;
}

test "with a helper" {
    assert(doubled(one()) == 2);
}
"#,
    );
    let v = json_of(&p.anvil(&["verify", "--json"]));
    let open = v["open"].as_array().unwrap();
    assert!(
        open.iter().all(|f| f["file"] != "src/testkit.anv" || (f["check"] != "api" && f["check"] != "undocumented")),
        "{v}"
    );
}

#[test]
fn mutants_of_statements_no_run_runs_are_told_apart() {
    let p = hello_project("notrun");
    p.write(
        "src/maths.anv",
        r#"fn f(a: i64) -> i64 {
    if a > 0 {
        return a + 1;
    }
    return a * 2;
}

test "it" {
    assert(f(-2) == -4);
}
"#,
    );
    let v = json_of(&p.anvil(&["mutate", "src/maths.anv", "--json"]));
    let m = v["mutants"].as_array().unwrap();
    let inside = m.iter().find(|x| x["from"] == "+").unwrap();
    assert_eq!(inside["status"], "survived", "{v}");
    assert_eq!(inside["reached"], false, "{v}");
    let run = m.iter().find(|x| x["from"] == ">").unwrap();
    assert_eq!(run["reached"], true, "{v}");
    let out = String::from_utf8_lossy(&p.anvil(&["mutate", "src/maths.anv"]).stdout).to_string();
    assert!(out.contains("no test or golden runs this statement"), "{out}");
}

#[test]
fn verify_says_the_same_on_one_thread_and_on_many() {
    let run = |threads: &str| {
        let mut c = std::process::Command::new(env!("CARGO_BIN_EXE_anvil"));
        c.args(["verify", "--json"]).env("ANVIL_THREADS", threads);
        let v: serde_json::Value = serde_json::from_slice(&c.output().unwrap().stdout).unwrap();
        let files: Vec<serde_json::Value> = v["files"].as_array().unwrap().clone();
        // When a finding was last seen is the one thing that differs from run to run.
        let mut open = v["open"].clone();
        for finding in open.as_array_mut().unwrap() {
            finding.as_object_mut().unwrap().remove("last_seen");
        }
        (files, open)
    };
    let one = run("1");
    assert_eq!(one, run("8"));
}

#[test]
fn hot_says_where_a_compiled_programs_time_goes() {
    let p = hello_project("hot");
    p.write(
        "src/spin.anv",
        "fn churn(xs: [i64], n: i64) -> i64 {\n    var ys: [i64] = xs;\n    var total: i64 = 0;\n    for i in 0..n {\n        if i % 3 != 9 {\n            ys[i % 4] = i;\n        }\n        total = total + ys[(i + 1) % 4] % 7;\n    }\n    return total;\n}\n\nfn main() uses io {\n    let xs: [i64] = [1, 2, 3, 4];\n    let n: i64 = args()[0].parse_i64() else {\n        panic(\"a number\");\n    };\n    print(\"{churn(xs: xs, n: n)} {xs[0]}\");\n}\n",
    );
    let v = json_of(&p.anvil(&["hot", "--json", "src/spin.anv", "--", "200000000"]));
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["exit"], 0, "{v}");
    assert!(v["samples"].as_u64().unwrap() > 0, "{v}");
    let rows = v["rows"].as_array().unwrap();
    // `churn` may be compiled into `main`; either way the program's own code leads.
    assert_eq!(rows[0]["kind"], "function", "{v}");
    assert!(["churn", "main"].contains(&rows[0]["what"].as_str().unwrap()), "{v}");
    assert!(rows[0]["percent"].as_f64().unwrap() > 50.0, "{v}");
    let unproved = v["unproved"].as_array().unwrap();
    assert!(unproved.iter().any(|n| n["local"] == "ys" && n["function"] == "churn"), "{v}");
    let out = String::from_utf8_lossy(&p.anvil(&["hot", "src/spin.anv", "--", "200000000"]).stdout).to_string();
    assert!(out.contains("samples over") && out.contains("`ys` in churn: its line"), "{out}");
    // Its share is the function's own row (it was 0.0% for every function).
    if v["rows"][0]["what"] == "churn" {
        assert!(!out.contains("the function 0.0%"), "{out}");
    }
    // With the share of the check's own line, the most it can cost, and that it is in a branch.
    let ys = unproved.iter().find(|n| n["local"] == "ys").unwrap();
    assert_eq!(ys["in_branch"], true, "{v}");
    // The write runs on nearly every round, so its line has samples of its own.
    assert!(ys["line_percent"].as_f64().unwrap() > 0.0, "{v}");
    assert!(out.contains("written in a branch"), "{out}");
    // A release build is sampled too, and its functions keep their names.
    let v = json_of(&p.anvil(&["hot", "--json", "src/spin.anv", "--release", "--", "200000000"]));
    assert_eq!(v["ok"], true, "{v}");
    let rows = v["rows"].as_array().unwrap();
    assert_eq!(rows[0]["kind"], "function", "{v}");
    assert!(["churn", "main"].contains(&rows[0]["what"].as_str().unwrap()), "{v}");
    // Writing to a shared array shows as copying. Its elements are text, as what `memcpy` does is in
    // the C library on Linux, outside what the program's symbols can name.
    p.write(
        "src/copies.anv",
        "fn main() uses io {\n    var xs: [str] = [];\n    for _i in 0..4000 {\n        xs.push(\"a\");\n    }\n    var total: i64 = 0;\n    for _i in 0..40000 {\n        var ys: [str] = xs;\n        ys[0] = \"bc\";\n        total = total + ys[0].len();\n    }\n    print(\"{total} {xs[0]}\");\n}\n",
    );
    let v = p.json(&["hot", "src/copies.anv"]);
    let rows = v["rows"].as_array().unwrap();
    assert!(
        rows.iter().any(|r| r["kind"] == "runtime" && r["what"] == "copying arrays and maps"
            || r["what"] == "copying and comparing bytes"),
        "{v}"
    );
    // A program that fails to compile says so, as any command does.
    p.write("src/broken.anv", "fn main() {\n    let x: i64 = \"text\";\n}\n");
    assert!(!p.anvil(&["hot", "src/broken.anv"]).status.success());
}

#[test]
fn compare_says_which_program_is_faster_and_when_it_cannot_tell() {
    let p = hello_project("compare");
    // Rounds taken from the arguments unless named, and the same output whatever the count.
    let source = |rounds: &str, end: &str| {
        format!("fn main() uses io {{\n    let argv: [str] = args();\n    let n: i64 = {rounds};\n    var total: i64 = argv.len();\n    for i in 0..n {{\n        total = (total + i * i) % 1000003;\n    }}\n    print(\"{end} {{total >= 0}}\");\n}}\n")
    };
    p.write("src/short.anv", &source("60000000", "same"));
    p.write("src/long.anv", &source("240000000", "same"));
    p.write("src/other.anv", &source("60000000", "not the same"));
    p.write("src/given.anv", &source("argv[0].parse_i64() else {\n        panic(\"a number\");\n    }", "same"));

    // Other work on the machine can make any one comparison wrong, or unable to tell. A verdict that
    // comes out wrong five times running is not the machine.
    let called = |args: &[&str], want: Option<&str>| {
        let mut last = serde_json::Value::Null;
        for _ in 0..5 {
            last = json_of(&p.anvil(args));
            if last["faster"].as_str() == want {
                return last;
            }
        }
        panic!("five runs of {args:?} did not call {want:?}: {last}");
    };

    // A difference far beyond the noise is called, and named by file.
    let v = called(&["compare", "--json", "src/long.anv", "src/short.anv", "--rounds", "3"], Some("b"));
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["faster"], "b", "{v}");
    assert!(v["ratio"].as_f64().unwrap() > 1.5, "{v}");
    assert_eq!(v["same_output"], true, "{v}");
    assert_eq!(v["a"]["seconds"].as_array().unwrap().len(), 3, "{v}");
    assert!(v["a"]["min"].as_f64().unwrap() > v["b"]["min"].as_f64().unwrap(), "{v}");
    let said = |out: &str| out.contains("src/short.anv is ") && out.contains("as fast as src/long.anv");
    let mut out = String::new();
    for _ in 0..5 {
        out = String::from_utf8_lossy(&p.anvil(&["compare", "src/short.anv", "src/long.anv", "--rounds", "3"]).stdout)
            .to_string();
        if said(&out) {
            break;
        }
    }
    assert!(said(&out), "{out}");

    // Release builds compare the same way.
    let v = called(&["compare", "--json", "src/long.anv", "src/short.anv", "--rounds", "3", "--release"], Some("b"));
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["release"], true, "{v}");
    assert_eq!(v["faster"], "b", "{v}");

    // A program against itself is no difference, and arguments reach it.
    let v = called(&["compare", "--json", "src/given.anv", "src/given.anv", "--rounds", "5", "--", "60000000"], None);
    assert_eq!(v["ok"], true, "{v}");
    assert!(v["faster"].is_null(), "the same program was called faster: {v}");
    assert!(v["ratio"].is_null(), "{v}");
    assert!(v["a"]["min"].as_f64().unwrap() > 0.01, "the argument did not reach it: {v}");
    assert!(v["noise"].as_f64().unwrap() >= 0.02, "{v}");

    // Programs that print different things are not two ways of doing one job: loud, with the times.
    let o = p.anvil(&["compare", "src/short.anv", "src/other.anv", "--rounds", "3"]);
    assert!(!o.status.success());
    let text = String::from_utf8_lossy(&o.stderr).to_string() + &String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("output differs") && text.contains("s at best"), "{text}");

    // A run that does not end is stopped at the limit, as an error, and takes nothing else with it.
    p.write("src/stuck.anv", &source("9000000000000", "same"));
    let o = p.anvil(&["compare", "src/short.anv", "src/stuck.anv", "--rounds", "3", "--limit", "1"]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr).to_string() + &String::from_utf8_lossy(&o.stdout);
    assert!(err.contains("src/stuck.anv ran past the limit of 1 s"), "{err}");

    // Bad requests say so.
    assert!(!p.anvil(&["compare", "src/short.anv", "src/long.anv", "--rounds", "2"]).status.success());
    assert!(!p.anvil(&["compare", "src/short.anv", "src/long.anv", "--limit", "0"]).status.success());
    assert!(!p.anvil(&["compare", "src/short.anv"]).status.success());
    assert!(!p.anvil(&["compare", "src/short.anv", "src/absent.anv"]).status.success());
}

#[test]
fn files_of_any_size_read_back_whole() {
    // Text around the pools' largest block, and bytes that are not text, from disk and from stdin.
    let p = hello_project("read_rest");
    let body = "fn main() uses io, fs {\n    let argv: [str] = args();\n    let n: i64 = argv.len();\n    for i in 0..n {\n        match read_bytes(argv[i]) {\n            Ok(value: b) => { print(\"{b.len()} {b.hex().len()}\"); }\n            Err(error: _e) => { print(\"no {argv[i]}\"); }\n        }\n    }\n    let rest: bytes = read_stdin();\n    print(\"stdin {rest.len()}\");\n}\n";
    p.write("src/reader.anv", body);
    let names = ["a", "b", "c", "d", "e"];
    let sizes = [0usize, 1, 975, 1200, 300_000];
    for (n, s) in names.iter().zip(sizes) {
        p.write(&format!("src/{n}.dat"), &"x".repeat(s));
    }
    let args: Vec<String> =
        names.iter().map(|n| format!("src/{n}.dat")).chain(["src/missing.dat".to_string()]).collect();
    let mut cmd: Vec<&str> = vec!["run", "src/reader.anv", "--"];
    cmd.extend(args.iter().map(String::as_str));
    let ran = p.anvil(&cmd);
    let interp = String::from_utf8_lossy(&ran.stdout).to_string();
    assert!(interp.contains("300000 600000"), "{ran:?}");
    let exe = p.0.join(format!("reader_out{}", std::env::consts::EXE_SUFFIX));
    let built = p.anvil(&["build", "src/reader.anv", "--out", exe.to_str().unwrap()]);
    assert!(built.status.success(), "{built:?}");
    let run = std::process::Command::new(&exe)
        .current_dir(&p.0)
        .args(&args)
        .env("ANVIL_CHECK_LEAKS", "1")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), interp, "{run:?}");
    assert!(run.status.success(), "{run:?}");
}

#[test]
fn golden_check_shows_every_case_before_the_first_is_approved() {
    let p = hello_project("golden_cases_first");
    p.write("golden/src/hello.anv.in", "---\n");
    p.write("golden/src/hello.anv.loud.in", "arg: x\n---\n");
    p.write("golden/src/hello.anv.quiet.in", "---\n");
    let out = p.anvil(&["golden", "check", "src/hello.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("nor have its 2 case(s) `loud`, `quiet`"), "{text}");
    for case in ["", ".loud", ".quiet"] {
        let shown = p.0.join(format!("out/golden/src/hello.anv{case}.out"));
        assert!(std::fs::read_to_string(&shown).unwrap().contains("hello"), "{case} was not run");
    }
}

#[test]
fn every_brace_error_in_a_file_is_reported_at_once_and_fixed_at_once() {
    let p = hello_project("braces");
    p.write(
        "src/braces.anv",
        "fn main() uses io {\n    print(\"}\");\n    print(\"{}\");\n    print(\"a { b\");\n    print(\"{1 + 1}\");\n}\n",
    );
    let v = p.json(&["check", "src/braces.anv"]);
    let codes: Vec<&str> = v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["E0004", "E0004", "E0004"], "{v}");
    assert!(p.anvil(&["fix", "src/braces.anv"]).status.success());
    let fixed = std::fs::read_to_string(p.0.join("src/braces.anv")).unwrap();
    assert!(fixed.contains("print(\"}}\");\n    print(\"{{}}\");\n    print(\"a {{ b\");"), "{fixed}");
    let run = p.anvil(&["run", "src/braces.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "}\n{}\na { b\n2\n");
}

#[test]
fn a_constant_can_allow_its_mutants_and_takes_no_other_allow() {
    let p = hello_project("const_allow");
    p.write(
        "src/tags.anv",
        r#"allow mutants "tags are only compared with each other"
const RED: i64 = 1;

const BLUE: i64 = 2;

pub fn is_red(t: i64) -> bool {
    return t == RED;
}

test "red" {
    assert(is_red(RED));
    assert(!is_red(BLUE));
}
"#,
    );
    assert!(p.anvil(&["fmt", "--check"]).status.success());
    let v = p.json(&["mutate", "src/tags.anv"]);
    // BLUE's mutant survives (nothing excuses it); RED's is killed, so its allow is stale.
    assert_eq!(v["survived"], 1, "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/tags.anv"]).stdout).to_string();
    assert!(text.contains("src/tags.anv:2:7 stale: every mutant of `RED` is killed"), "{text}");
    p.write("src/bad.anv", "allow untested \"no\"\nconst A: i64 = 1;\n\npub fn a() -> i64 {\n    return A;\n}\n");
    let v = p.json(&["check", "src/bad.anv"]);
    assert!(v["diagnostics"][0]["message"].as_str().unwrap().contains("only `allow mutants` can go before a `const`"));
}

#[test]
fn interpreted_appends_take_linear_time() {
    // 16 MB in 1 KB appends: a copy per append would move 128 GB and take minutes.
    let p = hello_project("appends");
    p.write(
        "src/build.anv",
        "fn main() uses io {\n    var line: str = \"\";\n    for _i in 0..1000 {\n        line = line + \"x\";\n    }\n    var out: str = \"\";\n    var b: bytes = \"\".to_bytes();\n    for _i in 0..16000 {\n        out = out + line;\n        b = b + line.to_bytes();\n    }\n    print(out.len() + b.len());\n}\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["run", "src/build.anv"])
        .current_dir(&p.0)
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let started = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if started.elapsed().as_secs() >= 20 {
            let _ = child.kill();
            panic!("appending 32 MB took more than 20 s");
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    let run = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8_lossy(&run.stdout), "32000000\n");
}

#[test]
fn compare_says_when_the_runs_it_timed_failed() {
    let p = hello_project("compare_fails");
    p.write("src/a.anv", "fn main() -> i64 uses io {\n    eprint(\"nothing to read\");\n    return 3;\n}\n");
    p.write("src/b.anv", "fn main() -> i64 uses io {\n    eprint(\"nothing to read\");\n    return 3;\n}\n");
    let out = p.anvil(&["compare", "src/a.anv", "src/b.anv", "--rounds", "3"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("src/a.anv exited 3: nothing to read"), "{text}");
    assert!(text.contains("src/b.anv exited 3: nothing to read"), "{text}");
}

#[test]
fn small_messages_from_round_six() {
    let p = hello_project("round_six");
    // `+` joins arrays (since v0.57; it named the ways to join them before).
    p.write("src/join.anv", "pub fn both(a: [i64], b: [i64]) -> [i64] {\n    return a + b;\n}\n");
    let v = p.json(&["check", "src/join.anv"]);
    assert_eq!(v["ok"], true, "{v}");
    // `else` on an assignment takes the value as a `let` does (since v0.67; it said to bind a
    // name before).
    p.write("src/assign.anv", "pub fn f(o: Option[i64]) -> i64 {\n    var x: i64 = 0;\n    x = o else {\n        return 0;\n    };\n    return x;\n}\n");
    let v = p.json(&["check", "src/assign.anv"]);
    assert_eq!(v["ok"], true, "{v}");
    // An unused loop counter is renamed by `fix`; a popped value may be dropped.
    p.write(
        "src/count.anv",
        "pub fn f() -> i64 {\n    var n: i64 = 0;\n    var xs: [i64] = [1, 2];\n    for i in 0..3 {\n        n = n + 1;\n    }\n    xs.pop();\n    return n + xs.len();\n}\n",
    );
    assert!(p.anvil(&["fix", "src/count.anv"]).status.success());
    let fixed = std::fs::read_to_string(p.0.join("src/count.anv")).unwrap();
    assert!(fixed.contains("for _i in 0..3"), "{fixed}");
    assert!(p.anvil(&["check", "src/count.anv"]).status.success());
    // A CRLF file is told so, without notes about the line it happens to be on.
    p.write(
        "src/crlf.anv",
        "import std.math.{min};\r\n\r\npub fn f() -> i64 {\r\n    return min(a: 1, b: 2);\r\n}\r\n",
    );
    let v = p.json(&["check", "src/crlf.anv"]);
    let all = v.to_string();
    assert!(all.contains("CRLF") && !all.contains("byte order"), "{all}");
}

#[test]
fn goldens_show_the_files_a_program_writes() {
    let p = hello_project("golden_files");
    p.write(
        "src/save.anv",
        r#"// Writes a small report of its argument count.
pub fn report(n: i64) -> str {
    return "{n} argument(s)\n";
}

fn main() -> i64 uses io, fs {
    let n: i64 = args().len();
    let _written: i64 = write_file(path: "out/report.txt", text: report(n)) else {
        return 2;
    };
    return 0;
}

test "report" {
    assert(report(1).len() > 0);
}
"#,
    );
    std::fs::create_dir_all(p.0.join("out")).unwrap();
    assert!(p.anvil(&["golden", "approve", "src/save.anv"]).status.success());
    let approved = std::fs::read_to_string(p.0.join("golden/src/save.anv.out")).unwrap();
    assert!(approved.contains("wrote: out/report.txt (14 bytes, fnv "), "{approved}");
    assert!(!p.0.join("out/report.txt").exists(), "a golden run never writes the disk");
    let v = p.json(&["golden", "check", "src/save.anv", "--native"]);
    assert_eq!(v["ok"], true, "{v}");
    // A mutant that changes only what is written is killed by the golden.
    let v = p.json(&["mutate", "src/save.anv", "--only", "report"]);
    assert_eq!(v["survived"], 0, "{v}");
    p.write(
        "src/save.anv",
        &std::fs::read_to_string(p.0.join("src/save.anv")).unwrap().replace("argument(s)", "argument"),
    );
    let out = p.anvil(&["golden", "check", "src/save.anv"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("writes out/report.txt as 11 bytes"), "{text}");
}

#[test]
fn usage_names_the_functions_whose_counts_moved() {
    let p = hello_project("usage_where");
    p.write(
        "src/work.anv",
        "fn spin(n: i64) -> i64 {\n    var t: i64 = 0;\n    for i in 0..n {\n        t = t + i;\n    }\n    return t;\n}\n\npub fn work(n: i64) -> i64 {\n    return spin(n) + spin(2);\n}\n\ntest \"work\" {\n    assert(work(10) == 46);\n}\n",
    );
    assert!(p.anvil(&["usage", "approve", "src/work.anv"]).status.success());
    p.write(
        "src/work.anv",
        "fn spin(n: i64) -> i64 {\n    var t: i64 = 0;\n    for i in 0..n {\n        t = t + i;\n    }\n    return t;\n}\n\npub fn work(n: i64) -> i64 {\n    return spin(n) + spin(2) + spin(0) * spin(1);\n}\n\ntest \"work\" {\n    assert(work(10) == 46);\n}\n",
    );
    let out = p.anvil(&["usage", "src/work.anv"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success());
    let line = text.lines().find(|l| l.trim_start().starts_with("where:")).unwrap_or_else(|| panic!("{text}"));
    assert!(line.contains("spin +8"), "{text}");
    // Renaming a test keeps its counts: said as a rename.
    p.write(
        "src/work.anv",
        &std::fs::read_to_string(p.0.join("src/work.anv"))
            .unwrap()
            .replace("spin(2) + spin(0) * spin(1)", "spin(2)")
            .replace("test \"work\"", "test \"work adds\""),
    );
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/work.anv"]).stdout).to_string();
    assert!(text.contains("test \"work\" is now test \"work adds\", with the same counts"), "{text}");
}

#[test]
fn list_profile_and_names_from_round_six() {
    let p = hello_project("round_six_more");
    p.write("golden/src/hello.anv.in", "---\n");
    p.write("golden/src/hello.anv.loud.in", "arg: x\n---\n");
    let text = String::from_utf8_lossy(&p.anvil(&["list"]).stdout).to_string();
    assert!(text.contains("src/hello.anv  1 fn, 0 test(s), main, 1 case(s): loud"), "{text}");
    // `profile` names only the program's own functions as not run.
    p.write(
        "src/sets.anv",
        "import std.math.{gcd};

fn unused() -> i64 {
    return 1;
}

fn main() uses io {
    print(gcd(a: 4, b: 6));
}

test \"unused\" {
    assert(unused() == 1);
}
",
    );
    let out = p.anvil(&["profile", "src/sets.anv"]);
    let text = String::from_utf8_lossy(&out.stdout);
    let not_run = text.lines().find(|l| l.starts_with("not run: ")).unwrap_or_else(|| panic!("{text}"));
    assert!(not_run.contains("unused") && !not_run.contains("std."), "{not_run}");
    // A parameter named like a function says why and how to rename it.
    p.write(
        "src/clash.anv",
        "fn balance() -> i64 {\n    return 1;\n}\n\npub fn f(balance: i64) -> i64 {\n    return balance;\n}\n",
    );
    let v = p.json(&["check", "src/clash.anv"]);
    assert!(v.to_string().contains("callers name it too"), "{v}");
}

#[test]
fn golden_check_names_a_changed_case_beside_new_ones_and_approve_counts_them() {
    let p = hello_project("golden_changed_and_new");
    p.write("golden/src/hello.anv.in", "---\n");
    p.write("golden/src/hello.anv.loud.in", "arg: x\n---\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    // An approved case changes, and a new case comes: the change is not hidden behind the new one.
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"hello there\");\n}\n");
    p.write("golden/src/hello.anv.quiet.in", "---\n");
    let out = p.anvil(&["golden", "check", "src/hello.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("DIFFERS") && text.contains("and 1 case(s) have no approved output yet: `quiet`"), "{text}");
    let out = p.anvil(&["golden", "approve", "src/hello.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("approved 3 golden(s) of src/hello.anv: 1 new, 2 changed, 0 unchanged"), "{text}");
    let out = p.anvil(&["golden", "approve", "src/hello.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("approved src/hello.anv, case `loud` (unchanged)\n"), "{text}");
    assert!(!text.contains("---"), "unchanged goldens are not shown in full: {text}");
}

#[test]
fn build_makes_its_directory_and_refuses_code_names_for_the_executable() {
    let p = hello_project("build_dirs");
    let out = p.anvil(&["build", "src/hello.anv", "-o", "out/bin/hello.exe"]);
    assert!(out.status.success(), "{out:?}");
    assert!(p.0.join("out/bin/hello.exe").is_file());
    let out = p.anvil(&["build", "src/hello.anv", "--asm", "--release", "-o", "out/hello.c"]);
    assert_eq!(out.status.code(), Some(2));
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("anvil build src/hello.anv --asm --release > out/hello.c"), "{err}");
    assert!(!p.0.join("out/hello.c").exists());
}

#[test]
fn mutate_lists_each_survivor_once() {
    let p = hello_project("mutate_once");
    p.write(
        "src/weak.anv",
        "pub fn f(x: i64) -> i64 {\n    return x + 1;\n}\n\ntest \"f\" {\n    assert(f(1) > 0);\n}\n",
    );
    let out = p.anvil(&["mutate", "src/weak.anv"]);
    let all = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert_eq!(all.matches(" survived: `").count(), 1, "{all}");
}

#[test]
fn property_tests_pair_the_edge_integers_first() {
    let p = hello_project("edge_pairs");
    p.write(
        "src/pairs.anv",
        "const MIN: i64 = -9_223_372_036_854_775_807 - 1;\n\npub fn odd_pair(a: i64, b: i64) -> bool {\n    return a == -1 && b == MIN;\n}\n\ntest \"the odd pair\" for all a: i64, b: i64 {\n    assert(!odd_pair(a: a, b: b));\n}\n",
    );
    // 36 cases are the edge pairs and nothing more: drawn at random, this pair would rarely come.
    let out = p.anvil(&["test", "src/pairs.anv", "--cases", "36"]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("a: -1, b: -9223372036854775808"), "{text}");
}

#[test]
fn golden_check_compares_output_that_is_not_utf8_byte_for_byte() {
    let p = hello_project("golden_bytes");
    p.write("src/hello.anv", "fn main() uses io {\n    print_raw(bytes_of([104, 255, 10]));\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let golden = std::fs::read(p.0.join("golden/src/hello.anv.out")).unwrap();
    assert!(golden.ends_with(&[b'-', b'-', b'-', b'\n', 104, 255, 10]), "{golden:?}");
    assert!(p.anvil(&["golden", "check", "src/hello.anv", "--native"]).status.success());
    // Another invalid byte reads the same as text (U+FFFD), but is not the same output.
    p.write("src/hello.anv", "fn main() uses io {\n    print_raw(bytes_of([104, 254, 10]));\n}\n");
    let out = p.anvil(&["golden", "check", "src/hello.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!out.status.success(), "{text}");
    assert!(text.contains("output byte 1 (line 1;") && text.contains("printed 0xfe, approved 0xff"), "{text}");
}

#[test]
fn an_arm_of_several_variants_binds_the_names_every_one_binds() {
    let p = hello_project("or_bindings");
    let head = "enum Step {\n    Key(name: str, end: i64),\n    Index(n: i64, end: i64),\n}\n\nfn f(s: Step) -> i64 {\n    match s {\n";
    let tail = "    }\n}\n\nfn main() uses io {\n    print(\"{f(Step.Index(n: 1, end: 2))}\");\n}\n";
    let arm = |a: &str| format!("{head}        {a} => {{\n            return 1;\n        }}\n{tail}");
    p.write("src/or.anv", &arm("Key(name: _, end) | Index(n: _, end: e)"));
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/or.anv"]).stderr).to_string();
    assert!(text.contains("`Index` does not bind `end`, which `Key` binds"), "{text}");
    assert!(text.contains("`Index` binds `e`, which `Key` does not"), "{text}");
    p.write("src/or.anv", &arm("Key(name: end, end: _) | Index(n: _, end)"));
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/or.anv"]).stderr).to_string();
    assert!(text.contains("`end` is str in `Key` but i64 in `Index`"), "{text}");
    // Unused, it is ignored in every variant at once.
    p.write("src/or.anv", &arm("Key(name: _, end) | Index(n: _, end)"));
    let v = p.json(&["check", "src/or.anv"]);
    let unused = v["diagnostics"].as_array().unwrap().iter().find(|d| d["code"] == "E0340").unwrap().clone();
    assert_eq!(unused["fixes"][0]["edits"].as_array().unwrap().len(), 2, "{unused}");
}

#[test]
fn fix_parenthesises_two_compared_comparisons_and_counts_fixes() {
    let p = hello_project("chained_fix");
    p.write("src/med.anv", "fn med(a: i64, b: i64, c: i64) -> bool {\n    return a < b == b < c;\n}\n\ntest \"med\" {\n    assert(med(a: 1, b: 2, c: 3));\n}\n");
    let out = p.anvil(&["fix", "src/med.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success() && text.contains("applied 1 fix(es)"), "{text}");
    assert!(std::fs::read_to_string(p.0.join("src/med.anv")).unwrap().contains("return (a < b) == (b < c);"));
    p.write("src/range.anv", "fn inside(a: i64, b: i64, c: i64) -> bool {\n    return a < b < c;\n}\n");
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/range.anv"]).stderr).to_string();
    assert!(text.contains("for a range, write a < b && b < c"), "{text}");
}

#[test]
fn check_says_what_passed() {
    let p = hello_project("check_ok");
    let out = p.anvil(&["check", "src/maths.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "src/maths.anv: ok (1 function(s), 1 test(s))\n");
}

#[test]
fn mutate_leaves_a_panic_that_marks_what_cannot_happen_alone() {
    let p = hello_project("mutate_panic");
    p.write(
        "src/ops.anv",
        "pub enum Op {\n    Add,\n    Neg,\n}\n\npub fn apply(o: Op, x: i64) -> i64 {\n    match o {\n        Add => { return x + 1; }\n        Neg => { panic(\"the lexer makes no Neg\"); }\n    }\n}\n\ntest \"add\" {\n    assert(apply(o: Op.Add, x: 1) == 2);\n}\n",
    );
    let out = p.anvil(&["mutate", "src/ops.anv"]);
    let all = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && all.contains("2 mutant(s): 2 killed, 0 survived"), "{all}");
}

#[test]
fn arrays_join_with_plus_but_only_arrays_of_one_type() {
    let p = hello_project("array_plus");
    p.write("src/bad.anv", "fn f(xs: [i64], ys: [str]) -> [i64] {\n    return xs + ys;\n}\n");
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/bad.anv"]).stderr).to_string();
    assert!(text.contains("is not defined for [i64] and [str]"), "{text}");
    p.write("src/quiet.anv", "fn f(xs: [i64]) -> [i64]\n    noalloc\n{\n    return xs + xs;\n}\n");
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/quiet.anv"]).stderr).to_string();
    assert!(text.contains("joining arrays may allocate, but this function is noalloc"), "{text}");
}

#[test]
fn the_spec_names_every_pub_function_of_the_standard_library() {
    let spec = std::fs::read_to_string(root().join("docs/SPEC.md")).unwrap();
    let listing = String::from_utf8_lossy(&anvil(&["std"]).stdout).to_string();
    let mut module = String::new();
    let mut missing = Vec::new();
    for line in listing.lines() {
        if let Some(m) = line.strip_prefix("import ").and_then(|l| l.strip_suffix(".{...}")) {
            module = m.to_string();
        } else if let Some(f) = line.trim_start().strip_prefix("pub fn ") {
            // `Set[T: key].has` is listed as `has`; `map[T, U]` as `map`.
            let name = f.split('(').next().unwrap().rsplit('.').next().unwrap().split('[').next().unwrap();
            let row = spec.lines().find(|l| l.starts_with(&format!("| `{module}` |"))).unwrap_or("");
            if !row.contains(&format!("`{name}`")) && !row.contains(&format!("`{name}(")) {
                missing.push(format!("{module}.{name}"));
            }
        }
    }
    assert!(!module.is_empty(), "{listing}");
    assert!(missing.is_empty(), "the spec's table of the standard library leaves out {missing:?}");
}

#[test]
fn mutate_leaves_values_no_path_reads_and_names_starting_values() {
    let p = hello_project("mutate_unread");
    // Every branch sets `s`, so its starting 7 is read by nothing: no mutant of it.
    p.write(
        "src/sign.anv",
        "pub fn sign(x: i64) -> i64 {\n    var s: i64 = 7;\n    if x < 0 {\n        s = -1;\n    } else {\n        s = 1;\n    }\n    return s;\n}\n\npub fn last(xs: [i64]) -> i64 {\n    var x: i64 = 0;\n    for v in xs {\n        x = v;\n    }\n    return x;\n}\n\ntest \"sign\" {\n    assert(sign(-3) == -1);\n    assert(sign(0) == 1);\n    assert(sign(4) == 1);\n}\n\ntest \"last\" {\n    assert(last([1, 2, 3]) == 3);\n}\n",
    );
    let v = p.json(&["mutate", "src/sign.anv"]);
    assert_eq!(v["unread_values"], 1, "{v}");
    let out = p.anvil(&["mutate", "src/sign.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("1 mutant(s) of values no path reads left out"), "{text}");
    // `last`'s 0 is read when xs is empty, which no test tries: a survivor, told for what it is.
    assert!(
        text.contains("survived: `0` to `1` in `last`") && text.contains("it is the starting value of `x`"),
        "{text}"
    );
}

#[test]
fn mutate_says_when_approving_usage_could_kill_a_survivor() {
    let p = hello_project("mutate_unmeasured");
    p.write(
        "src/two.anv",
        "pub fn f(x: i64) -> i64 {\n    return x * 2;\n}\n\ntest \"f\" {\n    assert(f(2) == 4);\n}\n",
    );
    assert!(p.anvil(&["usage", "approve", "src/two.anv"]).status.success());
    // A new function and a weak test whose run has no approved usage yet.
    p.write(
        "src/two.anv",
        "pub fn f(x: i64) -> i64 {\n    return x * 2;\n}\n\npub fn g(x: i64) -> i64 {\n    return x + 1;\n}\n\ntest \"f\" {\n    assert(f(2) == 4);\n}\n\ntest \"g\" {\n    assert(g(1) > 0);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/two.anv"]).stdout).to_string();
    assert!(text.contains("survived: `1` to `2` in `g`"), "{text}");
    assert!(text.contains("1 run(s) reaching it have no approved usage yet"), "{text}");
}

#[test]
fn function_literals_are_named_by_place_not_line() {
    let p = hello_project("literal_names");
    let program = |above: &str| {
        format!("fn main() uses io {{\n{above}    let twice: fn(i64) -> i64 = fn(x: i64) -> i64 {{\n        return x * 2;\n    }};\n    print(\"{{twice(4)}}\");\n}}\n")
    };
    p.write("src/lit.anv", &program(""));
    let first = String::from_utf8_lossy(&p.anvil(&["profile", "src/lit.anv"]).stdout).to_string();
    assert!(first.contains("main/fn#1"), "{first}");
    // Lines added above keep the name, so usage does not see one function go and another come.
    p.write("src/lit.anv", &program("    print(\"a\");\n    print(\"b\");\n"));
    let moved = String::from_utf8_lossy(&p.anvil(&["profile", "src/lit.anv"]).stdout).to_string();
    assert!(moved.contains("main/fn#1"), "{moved}");
}

#[test]
fn verify_lists_missing_usage_with_the_first_findings() {
    let p = hello_project("usage_up_front");
    p.write(
        "src/hello.anv",
        "fn main() uses io {
    print(\"hi\");
}

test \"t\" {
    assert(1 + 1 == 2);
}
",
    );
    // No golden approved yet, so main is not measured; usage is named now, not after approval.
    let v = p.json(&["verify"]);
    let all = v.to_string();
    assert!(all.contains("src/hello.anv has no approved usage; once its tests and goldens pass"), "{all}");
}

#[test]
fn release_code_says_which_loops_were_cleared_and_what_stays_checked() {
    let p = hello_project("release_notes");
    p.write(
        "src/l.anv",
        "fn main() uses io {\n    let a: [i64] = [1, 2, 3, 4];\n    var s: i64 = 0;\n    for i in 0..4 {\n        s = s + a[i];\n    }\n    print(\"{s}\");\n}\n",
    );
    let exe = p.0.join(format!("l{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/l.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap().to_string();
    assert!(c.contains("/*   the loop indexing at src/l.anv:5:17 */"), "{}", &c[..c.len().min(3000)]);
    // `s + a[i]` can overflow, so it keeps its check, and says where; the counter's `+ 1` does not.
    assert!(c.contains("/* operators in loops still checked for overflow: 1 */"), "{}", &c[..c.len().min(3000)]);
    assert!(c.contains("/*   `+` at src/l.anv:5:13 */"), "{}", &c[..c.len().min(3000)]);
    // A counter stepped by hand within its limit is unchecked, and not listed.
    p.write(
        "src/l.anv",
        "fn main() uses io {\n    let a: [i64] = [1, 2, 3, 4];\n    var s: i64 = 0;\n    var i: i64 = 0;\n    while i < 4 {\n        s = s + a[i];\n        i = i + 1;\n    }\n    print(\"{s}\");\n}\n",
    );
    let v = json_of(&p.anvil(&["build", "src/l.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap().to_string();
    assert!(c.contains("/* operators in loops still checked for overflow: 1 */"), "{}", &c[..c.len().min(3000)]);
    assert!(!c.contains("at src/l.anv:7:13"), "{}", &c[..c.len().min(3000)]);
}

#[test]
fn an_index_held_in_a_let_clears_its_loop_like_one_written_inline() {
    let p = hello_project("let_index");
    let program = |n: i64, index: &str| {
        format!(
            "import std.list.{{filled}};\n\nfn sums(h: [i64], n: i64, stride: i64) -> i64 {{\n    var t: i64 = 0;\n    for i in stride..n {{\n{index}        t = t + h[up] + h[down];\n    }}\n    return t;\n}}\n\nfn main() uses io {{\n    let h: [i64] = filled(x: 1, n: 100);\n    print(sums(h: h, n: {n}, stride: 3));\n}}\n"
        )
    };
    let lets = "        let up: i64 = 2 * (i - stride);\n        let down: i64 = up + 1;\n";
    let exe = p.0.join(format!("l{}", std::env::consts::EXE_SUFFIX));
    let build = |text: &str| {
        p.write("src/l.anv", text);
        let v = json_of(&p.anvil(&["build", "src/l.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
        v["asm"].as_str().unwrap().to_string()
    };
    let c = build(&program(40, lets));
    assert!(c.contains("/*   the loop indexing at src/l.anv:8:17, src/l.anv:8:25 */"), "{}", &c[..c.len().min(3000)]);
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout), "74\n");
    // Past the end, the loop runs as written and stops where the interpreter does, saying the same.
    build(&program(60, lets));
    let native = Command::new(&exe).output().unwrap();
    let interp = p.anvil(&["run", "src/l.anv"]);
    assert_eq!(native.status.code(), interp.status.code());
    let said = String::from_utf8_lossy(&native.stderr).to_string();
    assert!(said.contains("out of bounds") && said == String::from_utf8_lossy(&interp.stderr), "{said}");
    // A local the loop changes after its start is no line in the counter: its loop stays checked.
    let c = build(&program(
        40,
        "        var up: i64 = 2 * (i - stride);\n        up = up + 0;\n        let down: i64 = up + 1;\n",
    ));
    // (std.list's own loops may be cleared: the count is the whole program's.)
    assert!(!c.contains("the loop indexing at src/l.anv"), "{}", &c[..c.len().min(3000)]);
}

#[test]
fn allow_mutants_at_a_column_excuses_only_the_mutant_there() {
    let p = hello_project("allow_at");
    let file = |at: usize, tests: &str| {
        format!("// Whether x is a digit's value.\npub fn inside(x: i64) -> bool {{\n    allow mutants at {at} \"ten is never asked about\"\n    return x >= 0 && x < 10;\n}}\n\ntest \"inside\" {{\n    assert({tests});\n}}\n")
    };
    let few = "inside(5) && !inside(-5) && !inside(20)";
    p.write("src/i.anv", &file(24, few));
    assert!(p.anvil(&["fmt", "--check", "src/i.anv"]).status.success());
    let v = p.json(&["mutate", "src/i.anv"]);
    let status = |at: &str| v["mutants"].as_array().unwrap().iter().find(|m| m["at"] == at).unwrap()["status"].clone();
    assert_eq!(status("4:24"), "allowed", "{v}");
    // The statement's other survivors are not excused: the allow is as wide as its reason.
    assert_eq!(status("4:14"), "survived", "{v}");
    assert_eq!(status("4:26"), "survived", "{v}");
    // A column no mutant starts at says which columns would do.
    p.write("src/i.anv", &file(25, few));
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/i.anv"]).stdout).to_string();
    assert!(
        text.contains("no mutant of this statement starts at column 25 (its mutants start at: 14, 17, 19, 24, 26)"),
        "{text}"
    );
    // Once a test kills the mutant there, the allow is stale.
    p.write("src/i.anv", &file(24, "inside(5) && !inside(-5) && !inside(20) && !inside(10)"));
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/i.anv"]).stdout).to_string();
    assert!(text.contains("every mutant at column 24 of this statement is killed"), "{text}");
    // Before a function, an allow covers all of it, so a column there is an error.
    p.write("src/b.anv", "allow mutants at 4 \"why\"\npub fn f() -> i64 {\n    return 1;\n}\n");
    let err = String::from_utf8_lossy(&p.anvil(&["check", "src/b.anv"]).stderr).to_string();
    assert!(err.contains("`allow mutants at` goes before a statement, not before a function"), "{err}");
}

#[test]
fn mutate_says_where_a_survivor_differs_or_that_it_never_does() {
    let p = hello_project("survivor_differs");
    p.write(
        "src/i.anv",
        "// The byte of the first set bit, for k in 0..8.\npub fn byte_of(k: i64) -> i64 {\n    let tz: i64 = 8 * k + 7;\n    return tz / 8;\n}\n\n// Whether x is odd, through a mask of its low bits.\npub fn odd(x: i64, s: i64) -> bool {\n    let m: i64 = (1 << s) - 1;\n    return (x & m) % 2 == 1;\n}\n\n// The bytes of n words.\npub fn bytes(n: i64) -> i64 {\n    let words: i64 = n * 64 / 8;\n    return words;\n}\n\ntest \"byte_of\" for all k: i64 in 0..8 {\n    assert(byte_of(k) == k);\n}\n\ntest \"odd\" for all x: i64 in 0..1000, s: i64 in 1..20 {\n    assert(odd(x: x, s: s) == (x % 2 == 1));\n}\n\ntest \"bytes\" for all n: i64 in 0..100 {\n    assert(bytes(n) >= 0);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/i.anv"]).stdout).to_string();
    let line =
        |at: &str| text.lines().find(|l| l.starts_with(&format!("src/i.anv:{at} survived"))).unwrap_or("").to_string();
    // `/ 9` for `/ 8` of 8k + 7: alike for every k the test gives, which no test could tell apart.
    assert!(
        line("4:17")
            .contains("its value never differed from the original's: the 1 test(s) running it computed it 100 time(s)"),
        "{text}"
    );
    // A mask with more low bits: different, but nothing computed from it is.
    let mask = line("9:19");
    assert!(
        mask.contains("case 1, for all: x: 0, s: 1: at src/i.anv:9, the value is 3 where the original's is 1"),
        "{text}"
    );
    assert!(mask.contains("nothing computed elsewhere differed"), "{text}");
    // A wrong size: an input where it differs, and where that shows next, which no test asserts on.
    let size = line("15:29");
    assert!(size.contains("for all: n: 1: at src/i.anv:15, the value is 512 where the original's is 8"), "{text}");
    assert!(size.contains("then at src/i.anv:16, where it returns 512 for the original's 8"), "{text}");
    let v = p.json(&["mutate", "src/i.anv"]);
    let m = v["mutants"].as_array().unwrap().iter().find(|m| m["at"] == "15:29").unwrap().clone();
    assert_eq!(m["differs"]["inputs"], "n: 1", "{m}");
    assert_eq!(m["differs"]["then"]["mutant"], "512", "{m}");
}

#[test]
fn mutate_says_where_paths_part_and_whether_they_join_again() {
    let p = hello_project("survivor_paths");
    p.write(
        "src/i.anv",
        "fn full_eq(x: i64, y: i64) -> bool {\n    let d: bool = x == y;\n    return d;\n}\n\n// Whether x and y are equal, checking their low digits first.\npub fn same(x: i64, y: i64) -> bool {\n    let quick: bool = x % 1000 == y % 1000 && full_eq(x: x, y: y);\n    return quick;\n}\n\n// The larger of x and y, plus one.\npub fn bigger(x: i64, y: i64) -> i64 {\n    var m: i64 = y;\n    if x > y {\n        m = x;\n    }\n    return m + 1;\n}\n\ntest \"same\" for all x: i64 in 0..1000, y: i64 in 0..1000 {\n    assert(same(x: x, y: y) == (x == y));\n}\n\ntest \"bigger\" {\n    assert(bigger(x: 5, y: 3) > 0);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/i.anv"]).stdout).to_string();
    let line =
        |at: &str| text.lines().find(|l| l.starts_with(&format!("src/i.anv:{at} survived"))).unwrap_or("").to_string();
    // `||` skips the full check: the runs part ways, though the first value each goes on to is
    // a `true` in a `let`; they are told apart by where they are, and join again.
    let skip = line("8:44");
    assert!(
        skip.contains("there the paths part: the original goes on to src/i.anv:2, the mutant to src/i.anv:8"),
        "{text}"
    );
    assert!(skip.contains("but they join again and nothing computed after differs"), "{text}");
    // A different value the statement returns leaves it: it is not lost, whatever comes after.
    assert!(line("18:14").contains("it returns 4 where the original's is 6, which its caller is given"), "{text}");
}

#[test]
fn a_test_that_loops_forever_is_stopped_and_named() {
    let p = hello_project("test_limit");
    p.write(
        "src/l.anv",
        "test \"loops\" {\n    var i: i64 = 0;\n    while i < 10 {\n        i = i * 1;\n    }\n}\n\ntest \"ends\" {\n    assert(1 + 1 == 2);\n}\n",
    );
    // No --max-steps: the test stops at the default limit and says how to raise it; the rest run.
    let out = p.anvil(&["test", "src/l.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        text.contains("FAIL \"loops\": stopped after 100000000 steps (the step limit)")
            && text.contains("a test runs at most 100000000 steps unless --max-steps gives another limit")
            && text.contains("1 passed, 1 failed"),
        "{text}"
    );
    // A limit given is the limit, with nothing added.
    let text = String::from_utf8_lossy(&p.anvil(&["test", "src/l.anv", "--max-steps", "5000"]).stdout).to_string();
    assert!(text.contains("stopped after 5000 steps") && !text.contains("unless --max-steps"), "{text}");
}

#[test]
fn golden_add_writes_a_case_and_compare_times_a_second_mode() {
    let p = hello_project("golden_add");
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"{args().len()}\");\n}\n");
    assert!(p.anvil(&["golden", "add", "src/hello.anv", "two", "--", "a", "b c"]).status.success());
    let written = std::fs::read_to_string(p.0.join("golden/src/hello.anv.two.in")).unwrap();
    assert_eq!(written, "arg: a\narg: b c\n");
    // It is never written over, and a case is a name.
    let again = p.anvil(&["golden", "add", "src/hello.anv", "two", "--", "x"]);
    assert!(String::from_utf8_lossy(&again.stderr).contains("golden/src/hello.anv.two.in is already there"));
    let bad = p.anvil(&["golden", "add", "src/hello.anv", "a b", "--", "x"]);
    assert!(String::from_utf8_lossy(&bad.stderr).contains("a case is named with letters, digits"));
    // No case: the input of the file's own golden run (round twelve wrote it by hand).
    p.write("stdin.txt", "ignored\n");
    let own = p.anvil(&["golden", "add", "src/hello.anv", "--stdin", "stdin.txt", "--", "one"]);
    assert!(own.status.success(), "{}", String::from_utf8_lossy(&own.stderr));
    let written = std::fs::read_to_string(p.0.join("golden/src/hello.anv.in")).unwrap();
    assert_eq!(written, "arg: one\n---\nignored\n");
    // A short stdin given inline, as it is (round thirteen wrote a file for each one-line JSON).
    let inline = p.anvil(&["golden", "add", "src/hello.anv", "json", "--stdin-text", "{\"a\": 1}"]);
    assert!(inline.status.success(), "{}", String::from_utf8_lossy(&inline.stderr));
    let written = std::fs::read_to_string(p.0.join("golden/src/hello.anv.json.in")).unwrap();
    assert_eq!(written, "---\n{\"a\": 1}");
    let both = p.anvil(&["golden", "add", "src/hello.anv", "both", "--stdin", "stdin.txt", "--stdin-text", "x"]);
    assert_eq!(both.status.code(), Some(2), "{}", String::from_utf8_lossy(&both.stderr));
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let out = std::fs::read_to_string(p.0.join("golden/src/hello.anv.two.out")).unwrap();
    assert!(out.ends_with("2\n"), "{out}");
    let own = std::fs::read_to_string(p.0.join("golden/src/hello.anv.out")).unwrap();
    assert!(own.ends_with("1\n"), "{own}");
    // One program in two modes: a second `--` gives the second side its own arguments, and the
    // outputs, which differ, are not compared.
    let v = json_of(&p.anvil(&[
        "compare",
        "src/hello.anv",
        "src/hello.anv",
        "--rounds",
        "3",
        "--json",
        "--",
        "a",
        "--",
        "a",
        "b",
    ]));
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["same_output"], false, "{v}");
    assert_eq!(v["b_args"], serde_json::json!(["a", "b"]), "{v}");
    // A program misnamed is run as an executable, and the error says why.
    p.write("src/v2.anv.txt", "fn main() uses io {\n    print(\"1\");\n}\n");
    let err = String::from_utf8_lossy(&p.anvil(&["compare", "src/hello.anv", "src/v2.anv.txt"]).stderr).to_string();
    assert!(err.contains("src/v2.anv.txt (it does not end in .anv, so it was run as an executable)"), "{err}");
}

#[test]
fn a_field_taken_while_another_is_read_later_is_moved_not_copied() {
    let p = hello_project("field_moves");
    // As the life maintainer wrote it: `cols` is read after the arrays are taken out of `w`.
    p.write(
        "src/w.anv",
        "import std.list.{filled};\n\nstruct Work {\n    cur: [i64],\n    nxt: [i64],\n    cols: i64,\n}\n\nfn step(w: Work) -> Work {\n    let cur: [i64] = w.cur;\n    var nxt: [i64] = w.nxt;\n    for i in 0..cur.len() {\n        nxt[i] = cur[i] + 1;\n    }\n    return Work { cur: nxt, nxt: cur, cols: w.cols + 1 };\n}\n\ntest \"steps\" {\n    var w: Work = Work { cur: filled(x: 0, n: 1000), nxt: filled(x: 0, n: 1000), cols: 0 };\n    for _k in 0..300 {\n        w = step(w);\n    }\n    assert(w.cur[0] == 300 && w.cols == 300);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/w.anv"]).stdout).to_string();
    let line = text.lines().find(|l| l.contains("test \"steps\"")).unwrap_or("").to_string();
    // Shared, the arrays were copied at their first write each round: 2.4 MB in all.
    assert!(line.ends_with(" 0 copied"), "{text}");
}

#[test]
fn parallel_workers_share_what_they_capture() {
    let p = hello_project("parallel_share");
    // A table of 200,000 numbers (1.6 MB) read by 8 workers: copied for each, the peak would be
    // eight tables; shared, it stays near one.
    p.write(
        "src/share.anv",
        "import std.list.{filled};\n\nfn main() uses io {\n    let table: [i64] = filled(x: 3, n: 200000);\n    let picks: [i64] = filled(x: 7, n: 64);\n    let got: [i64] = picks.parallel_map(fn(i: i64) -> i64 {\n        return table[i] + table.len();\n    });\n    print(\"{got[0]} {got.len()}\");\n}\n",
    );
    let exe = p.0.join(format!("share{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/share.anv", "-o", exe.to_str().unwrap()]).status.success());
    let report = p.0.join("heap.txt");
    let out = Command::new(&exe)
        .env("ANVIL_THREADS", "8")
        .env("ANVIL_MEASURE", &report)
        .env("ANVIL_CHECK_LEAKS", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "200003 64\n");
    let heap = std::fs::read_to_string(&report).unwrap();
    let peak: i64 = heap.split_whitespace().nth(1).unwrap().parse().unwrap();
    assert!(peak < 3 * 1_600_000, "peak heap {peak} bytes: the workers copied the table");
}

#[test]
fn approved_usage_says_which_inputs_its_property_tests_had() {
    let p = hello_project("usage_inputs");
    p.write(
        "src/prop.anv",
        "pub fn twice(x: i64) -> i64 {\n    return x.wrapping_mul(2);\n}\n\ntest \"twice is even\" for all x: i64 {\n    assert(twice(x) % 2 == 0);\n}\n",
    );
    assert!(p.anvil(&["usage", "approve", "src/prop.anv"]).status.success());
    let file = p.0.join("golden/src/prop.anv.usage");
    let approved = std::fs::read_to_string(&file).unwrap();
    assert!(approved.starts_with("inputs: 2\n"), "{approved}");
    // As approved by an older Anvil: no stamp, and counts its other inputs gave.
    let old = approved.replace("inputs: 2\n", "");
    let line = old.lines().next().unwrap().to_string();
    let steps: u64 = line.split(": ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
    std::fs::write(&file, old.replace(&format!(": {steps} steps"), &format!(": {} steps", steps - 5))).unwrap();
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/prop.anv"]).stdout).to_string();
    assert!(
        text.contains("its inputs are not those it was approved with (Anvil now generates others: inputs 1 -> 2)"),
        "{text}"
    );
    // Unchanged but unstamped: approving notes today's inputs.
    std::fs::write(&file, approved.replace("inputs: 2\n", "")).unwrap();
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "approve", "src/prop.anv"]).stdout).to_string();
    assert!(text.contains("unchanged, now noted as measured with today's inputs"), "{text}");
    assert!(std::fs::read_to_string(&file).unwrap().starts_with("inputs: 2\n"));
}

#[test]
fn golden_check_names_every_case_that_differs_and_writes_the_new_ones() {
    let p = hello_project("golden_every_case");
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"hi {args().len()}\");\n}\n");
    p.write("golden/src/hello.anv.in", "---\n");
    p.write("golden/src/hello.anv.one.in", "arg: x\n---\n");
    p.write("golden/src/hello.anv.two.in", "arg: x\narg: y\n---\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    // main and both approved cases change, and a new case comes.
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"hello {args().len()}\");\n}\n");
    p.write("golden/src/hello.anv.three.in", "arg: a\narg: b\narg: c\n---\n");
    let text = String::from_utf8_lossy(&p.anvil(&["golden", "check", "src/hello.anv"]).stdout).to_string();
    assert!(text.contains("case(s) `one`, `two` differ too"), "{text}");
    assert!(text.contains("1 case(s) have no approved output yet: `three`"), "{text}");
    for f in ["hello.anv.one.out", "hello.anv.two.diff", "hello.anv.three.out"] {
        assert!(p.0.join("out/golden/src").join(f).is_file(), "{f} not written: {text}");
    }
    let v = p.json(&["golden", "check", "src/hello.anv"]);
    let cases: Vec<(String, String)> = v["results"][0]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| (c["case"].as_str().unwrap().to_string(), c["status"].as_str().unwrap().to_string()))
        .collect();
    assert!(
        cases.contains(&("two".into(), "differs".into())) && cases.contains(&("three".into(), "missing".into())),
        "{v}"
    );
}

#[test]
fn a_literal_alone_in_braces_is_an_error_with_a_fix() {
    let p = hello_project("literal_braces");
    p.write("src/lit.anv", "fn main() uses io {\n    let n: i64 = 2;\n    print(\"a{2} b{n} c{-1} d{true}\");\n}\n");
    let text = String::from_utf8_lossy(&p.anvil(&["check", "src/lit.anv"]).stderr).to_string();
    assert_eq!(text.matches("error[E0004]").count(), 3, "{text}");
    assert!(text.contains("`{2}` in a string interpolates the literal 2"), "{text}");
    assert!(p.anvil(&["fix", "src/lit.anv"]).status.success());
    let out = p.anvil(&["run", "src/lit.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "a{2} b2 c{-1} d{true}\n");
}

#[test]
fn bytes_of_gives_an_empty_array_its_type() {
    let p = hello_project("bytes_of_empty");
    p.write("src/b.anv", "fn main() uses io {\n    var out: bytes = bytes_of([]);\n    out = out + bytes_of([104, 10]);\n    print_raw(out);\n}\n");
    let out = p.anvil(&["run", "src/b.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "h\n", "{}", String::from_utf8_lossy(&out.stderr));
}

#[test]
fn mutate_lists_what_it_allowed_and_says_when_only_usage_killed() {
    let p = hello_project("mutate_allows");
    p.write(
        "src/m.anv",
        "allow mutants \"rounds only repeat the same work\"\nconst ROUNDS: i64 = 2;\n\npub fn last(x: i64) -> i64 {\n    var t: i64 = 0;\n    for _k in 0..ROUNDS {\n        t = x;\n    }\n    return t;\n}\n\nallow mutants \"zero is never asked about\"\npub fn positive(x: i64) -> bool {\n    return x > 0;\n}\n\ntest \"last\" {\n    assert(last(5) == 5);\n}\n\ntest \"positive\" {\n    assert(positive(5) && !positive(-5));\n}\n",
    );
    assert!(p.anvil(&["usage", "approve", "src/m.anv"]).status.success());
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/m.anv"]).stdout).to_string();
    assert!(text.contains("allowed: `>` to `>=` in `positive`"), "{text}");
    // ROUNDS + 1 only repeats the work: the approved steps notice it, nothing else could.
    // And it names what killed them: the approved usage of the test.
    assert!(text.contains("every mutant of `ROUNDS` is killed (by the approved usage of test \"last\""), "{text}");
    assert!(text.contains("(1 only by usage"), "{text}");
}

#[test]
fn unreached_names_if_values_and_let_else_blocks_as_written() {
    let p = hello_project("unreached_words");
    p.write(
        "src/u.anv",
        "pub fn pick(x: i64) -> i64 {\n    return if x > 0 { x } else { -x };\n}\n\npub fn first(xs: [i64]) -> i64 {\n    let i: i64 = xs.len().checked_sub(1) else {\n        return 0;\n    };\n    return xs[i];\n}\n\npub fn capped(x: i64) -> i64 {\n    return if x > 100 { 100 } else { x };\n}\n\ntest \"capped\" {\n    assert(capped(3) == 3);\n}\n\ntest \"pick\" {\n    assert(pick(3) == 3);\n}\n\ntest \"first\" {\n    assert(first([4, 5]) == 5);\n}\n",
    );
    let all = p.json(&["verify"]).to_string();
    assert!(all.contains("the `else` value of the `if` expression"), "{all}");
    assert!(all.contains("the first value of the `if` expression"), "{all}");
    assert!(all.contains("the `else` block of the `let ... else`"), "{all}");
}

#[test]
fn a_file_that_does_not_compile_keeps_its_other_findings_open() {
    let p = hello_project("record_keeps");
    p.write(
        "src/k.anv",
        "pub fn f(x: i64) -> i64 {\n    return x + 1;\n}\n\ntest \"f\" {\n    assert(f(1) == 2);\n}\n",
    );
    let ids = |v: &serde_json::Value| -> Vec<i64> {
        v["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["file"] == "src/k.anv" && f["check"] == "usage")
            .map(|f| f["id"].as_i64().unwrap())
            .collect()
    };
    let before = ids(&p.json(&["verify"]));
    assert_eq!(before.len(), 1);
    p.write("src/k.anv", "pub fn f(x: i64) -> i64 {\n    return x + ;\n}\n");
    let _ = p.json(&["verify"]);
    p.write(
        "src/k.anv",
        "pub fn f(x: i64) -> i64 {\n    return x + 1;\n}\n\ntest \"f\" {\n    assert(f(1) == 2);\n}\n",
    );
    assert_eq!(ids(&p.json(&["verify"])), before, "the usage finding came back under a new number");
}

#[test]
fn compare_times_a_change_against_the_verified_version_and_an_executable() {
    let p = hello_project("compare_sides");
    let before = "fn main() uses io {\n    var s: i64 = 0;\n    for i in 0..2000000 {\n        s = s + i % 7;\n    }\n    print(\"{s}\");\n}\n";
    p.write("src/hello.anv", before);
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    assert!(p.anvil(&["verify"]).status.success());
    // A slower version printing the same: compared with what verify found clean.
    p.write(
        "src/hello.anv",
        "fn main() uses io {\n    var s: i64 = 0;\n    for i in 0..2000000 {\n        s = s + i % 7;\n        s = s + 0 * (i % 3);\n    }\n    print(\"{s}\");\n}\n",
    );
    let v = p.json(&["compare", "src/hello.anv@verified", "src/hello.anv", "--rounds", "3"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["a"]["file"], "src/hello.anv@verified", "{v}");
    // An executable built elsewhere is run as it is.
    let exe = p.0.join(format!("ref{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/hello.anv", "-o", exe.to_str().unwrap()]).status.success());
    let name = format!("ref{}", std::env::consts::EXE_SUFFIX);
    let v = p.json(&["compare", &name, "src/hello.anv", "--rounds", "3"]);
    assert_eq!(v["ok"], true, "{v}");
    let out = p.anvil(&["compare", "src/maths.anv@verified", "src/hello.anv"]);
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(err.contains("src/maths.anv has no verified version yet") || err.contains("no main"), "{err}");
}

// Wall time: run alone (`--include-ignored`), as the break harness does; beside the whole
// suite the machine is too busy to time anything.
#[test]
#[ignore = "timing: run alone"]
fn parallel_map_keeps_its_threads_between_calls() {
    let p = hello_project("parallel_wake");
    p.write(
        "src/pm.anv",
        "import std.list.{range};\n\nfn main() uses io {\n    let ids: [i64] = range(from: 0, to: 4);\n    var total: i64 = 0;\n    for round in 0..1000 {\n        let out: [i64] = ids.parallel_map(fn(x: i64) -> i64 {\n            return x * 2;\n        });\n        total = total + out[round % 4];\n    }\n    print(total);\n}\n",
    );
    let exe = p.0.join(format!("pm{}", std::env::consts::EXE_SUFFIX));
    assert!(p.anvil(&["build", "src/pm.anv", "-o", exe.to_str().unwrap()]).status.success());
    // Polling with a sleep of one tick cost about 16 ms a call on Windows, and starting threads for
    // each call about 3 ms: 1000 calls, three seconds. Handed to threads kept, about a twentieth of
    // that; the limit leaves room for a busy machine, which slows a hand-over less than a start.
    let started = std::time::Instant::now();
    let out = Command::new(&exe).env("ANVIL_THREADS", "4").output().unwrap();
    let took = started.elapsed();
    assert_eq!(String::from_utf8_lossy(&out.stdout), "3000\n");
    assert!(took < std::time::Duration::from_millis(2000), "1000 parallel maps took {took:?}");
}

#[test]
fn a_ranged_input_draws_across_its_range_and_shrinks_to_its_edge() {
    let p = hello_project("ranged_inputs");
    p.write(
        "src/r.anv",
        "const TOP: i64 = 10000;\n\ntest \"below five thousand\" for all y: i64 in 1..TOP {\n    assert(y < 5000);\n}\n\ntest \"not in the middle\" for all y: i64 in 1..TOP {\n    assert(y < 4000 || y > 6000);\n}\n\ntest \"ends\" for all a: i64 in -3..8, b: i64 in 100..200 {\n    assert(a < 7 || b < 199);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["test", "src/r.anv", "--cases", "30"]).stdout).to_string();
    assert!(text.contains("for all: y: 5000"), "{text}");
    // Only a draw from the middle of the range fails this one, and it shrinks to 4000.
    assert!(text.contains("for all: y: 4000"), "{text}");
    assert!(text.contains("for all: a: 7, b: 199"), "{text}");
    // A range's last value is tried first, where 30 draws from a million would miss it; and no
    // value outside the range is tried at all.
    p.write(
        "src/e.anv",
        "test \"top\" for all n: i64 in 0..1000000 {\n    assert(n != 999999);\n}\n\ntest \"inside\" for all n: i64 in 5..10 {\n    assert(n >= 5 && n < 10);\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["test", "src/e.anv", "--cases", "30"]).stdout).to_string();
    assert!(text.contains("for all: n: 999999") && text.contains("1 passed, 1 failed"), "{text}");
    p.write("src/bad.anv", "test \"t\" for all s: str in 1..3, n: i64 in 5..5 {\n    assert(s == s && n == n);\n}\n");
    let err = String::from_utf8_lossy(&p.anvil(&["check", "src/bad.anv"]).stderr).to_string();
    assert!(err.contains("a range draws i64 inputs, not str") && err.contains("the range has no values"), "{err}");
}

#[test]
fn compare_reaches_the_verified_version_before_the_last() {
    let p = hello_project("verified_versions");
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"one\");\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    assert!(p.anvil(&["usage", "approve"]).status.success());
    assert!(p.anvil(&["verify"]).status.success());
    // A second version verifies clean too: the first is still there, one back.
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"o\" + \"ne\");\n}\n");
    assert!(p.anvil(&["usage", "approve"]).status.success());
    assert!(p.anvil(&["verify"]).status.success());
    let v = p.json(&["compare", "src/hello.anv@verified~1", "src/hello.anv@verified", "--rounds", "3"]);
    assert_eq!(v["ok"], true, "{v}");
    let out = p.anvil(&["compare", "src/hello.anv@verified~5", "src/hello.anv"]);
    let err = String::from_utf8_lossy(&out.stderr).to_string();
    assert!(err.contains("has no verified version 5 before the last"), "{err}");
}

#[test]
fn layout_errors_say_what_differs() {
    let p = hello_project("layout_says_what");
    let note = |text: &str| {
        p.write("src/l.anv", text);
        String::from_utf8_lossy(&p.anvil(&["check", "src/l.anv"]).stderr).to_string()
    };
    let t = note("fn main() uses io {\n    print(\"a\");\n}");
    assert!(t.contains("the file does not end with a line break"), "{t}");
    let t = note("fn main() uses io {  \n    print(\"a\");\n}\n");
    assert!(t.contains("the line ends in spaces"), "{t}");
    let t = note("import std.list.{\n    range,\n    sum\n};\n\nfn main() uses io {\n    print(sum(range(from: 1, to: 4)));\n}\n");
    assert!(t.contains("an import is written on one line") && !t.contains("byte order"), "{t}");
    let t = note("import std.list.{sum, range};\n\nfn main() uses io {\n    print(sum(range(from: 1, to: 4)));\n}\n");
    assert!(t.contains("imported names are listed in byte order"), "{t}");
}

#[test]
fn unreached_leaves_a_test_helpers_failure_path_alone() {
    let p = hello_project("helper_unreached");
    p.write(
        "src/h.anv",
        "// Half of x, toward zero.\npub fn half(x: i64) -> i64 {\n    return x / 2;\n}\n\nfn agrees(xs: [i64]) -> bool {\n    for x in xs {\n        if half(x) * 2 + x % 2 != x {\n            return false;\n        }\n    }\n    return true;\n}\n\ntest \"half\" for all xs: [i64] {\n    assert(agrees(xs));\n}\n",
    );
    let v = p.json(&["verify"]);
    let all = v.to_string();
    // The tests pass, so coverage is judged: the helper's `return false` is left alone.
    assert_eq!(v["coverage_judged"], true, "{all}");
    assert!(!all.contains("in `agrees` never runs"), "{all}");
}

#[test]
fn a_golden_input_without_stdin_needs_no_separator() {
    let p = hello_project("golden_no_separator");
    p.write("src/hello.anv", "fn main() uses io {\n    print(\"{args().len()} {args()[0]}\");\n}\n");
    p.write("golden/src/hello.anv.in", "arg: x\narg: y\n");
    assert!(p.anvil(&["golden", "approve", "src/hello.anv"]).status.success());
    let golden = std::fs::read_to_string(p.0.join("golden/src/hello.anv.out")).unwrap();
    assert!(golden.ends_with("---\n2 x\n"), "{golden}");
}

#[test]
fn usage_sums_where_many_runs_moved_by_function() {
    let p = hello_project("usage_summary");
    let tests: String = (1..=6).map(|k| format!("test \"t{k}\" {{\n    assert(work({k}) >= 0);\n}}\n\n")).collect();
    let body = |extra: &str| {
        format!("pub fn work(n: i64) -> i64 {{\n    var s: i64 = 0;\n    for i in 0..n {{\n        s = s + i;\n{extra}    }}\n    return s;\n}}\n\n{}", tests.trim_end().to_string() + "\n")
    };
    p.write("src/w.anv", &body(""));
    assert!(p.anvil(&["usage", "approve", "src/w.anv"]).status.success());
    p.write("src/w.anv", &body("        s = s + 0;\n"));
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/w.anv"]).stdout).to_string();
    assert!(text.contains("steps, summed over the runs that moved: work +21 in 6 run(s)"), "{text}");
}

#[test]
fn what_round_sixteen_found() {
    let p = hello_project("round_sixteen_found");
    // `result` names a field or a method; only a value cannot be named so.
    p.write(
        "src/acc.anv",
        "struct Acc {\n    result: i64,\n}\n\nfn Acc.twice(self) -> i64 {\n    return self.result * 2;\n}\n\nstruct Total {\n    n: i64,\n}\n\nfn Total.result(self) -> i64 {\n    return self.n;\n}\n\nfn main() uses io {\n    let a: Acc = Acc { result: 4 };\n    let t: Total = Total { n: 3 };\n    print(\"{a.twice()} {a.result} {t.result()}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/acc.anv"]).status.success());
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/acc.anv"]).stdout), "8 4 3\n");
    p.write("src/local.anv", "fn main() uses io {\n    let result: i64 = 1;\n    print(\"{result}\");\n}\n");
    let v = p.json(&["check", "src/local.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0100", "{v}");
    std::fs::remove_file(p.0.join("src/local.anv")).unwrap();
    // A golden case is not named after the record files beside the goldens.
    for case in ["usage", "api"] {
        let out = p.anvil(&["golden", "add", "src/acc.anv", case]);
        assert!(!out.status.success());
        let err = String::from_utf8_lossy(&out.stderr).to_string() + &String::from_utf8_lossy(&out.stdout);
        assert!(err.contains(&format!("a case cannot be named `{case}`")), "{err}");
    }
    assert!(!p.0.join("golden/src/acc.anv.usage.in").exists());
    // A carriage return or other control character written as itself in a literal is an error,
    // and `fix` writes it as an escape.
    p.write(
        "src/cr.anv",
        "fn main() uses io {\n    print(\"a\rb\");\n    let b: bytes = b\"x\u{1}\";\n    print(b.hex());\n}\n",
    );
    let v = p.json(&["check", "src/cr.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0002", "{v}");
    let message = v["diagnostics"][0]["message"].as_str().unwrap();
    assert!(message.contains("a carriage return (CR) written as itself in a string literal; write it as `\\r`"), "{v}");
    assert!(p.anvil(&["fix", "src/cr.anv"]).status.success());
    assert_eq!(
        std::fs::read_to_string(p.0.join("src/cr.anv")).unwrap(),
        "fn main() uses io {\n    print(\"a\\rb\");\n    let b: bytes = b\"x\\x01\";\n    print(b.hex());\n}\n"
    );
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/cr.anv"]).stdout), "a\rb\n7801\n");
    // One allow before the first of a run of constants covers the run.
    let tags = "allow mutants \"tags are only compared with each other\"\nconst RED: i64 = 1;\nconst GREEN: i64 = 2;\nconst BLUE: i64 = 3;\n\npub fn is_red(t: i64) -> bool {\n    return t == RED;\n}\n\ntest \"red\" {\n    assert(is_red(RED));\n    assert(!is_red(GREEN));\n    assert(!is_red(BLUE));\n}\n";
    p.write("src/tags.anv", tags);
    assert!(p.anvil(&["fmt", "--check", "src/tags.anv"]).status.success());
    let v = p.json(&["mutate", "src/tags.anv"]);
    assert_eq!(v["survived"], 0, "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/tags.anv"]).stdout).to_string();
    assert!(text.contains("in `GREEN`") && text.contains("in `BLUE`") && !text.contains("stale"), "{text}");
    // Once a test kills every mutant of the run, the allow is stale, and says which test did it.
    p.write(
        "src/tags.anv",
        &tags.replace("    assert(!is_red(BLUE));\n", "    assert(RED + GREEN * 10 + BLUE * 100 == 321);\n"),
    );
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/tags.anv"]).stdout).to_string();
    assert!(
        text.contains(
            "src/tags.anv:2:7 stale: every mutant of the run of constants `RED`, `GREEN` and `BLUE` is killed (by test \"red\" in src/tags.anv)"
        ),
        "{text}"
    );
    // A requires tying two arrays' lengths together still gets half its calls checked.
    p.write(
        "src/dot.anv",
        "fn dot(xs: [i64], ys: [i64]) -> i64\n    requires xs.len() == ys.len()\n{\n    var t: i64 = 0;\n    for i in 0..xs.len() {\n        t = t + xs[i] % 100 * (ys[i] % 100);\n    }\n    return t;\n}\n\ntest \"dot\" {\n    assert(dot(xs: [1, 2], ys: [3, 4]) == 11);\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/dot.anv"]).status.success());
    let v = p.json(&["verify"]);
    let file = v["files"].as_array().unwrap().iter().find(|f| f["file"] == "src/dot.anv").unwrap().clone();
    let dot = file["contracts"].as_array().unwrap().iter().find(|c| c["function"] == "dot").unwrap().clone();
    assert_eq!(dot["status"], "held", "{file}");
    assert!(dot["checked"].as_u64().unwrap() >= 50, "{file}");
}

#[test]
fn what_round_sixteen_asked_for() {
    let p = hello_project("round_sixteen_asked");
    // Tuples: their mistakes are said as tuples, and they lay out as written.
    p.write(
        "src/parts.anv",
        "fn pair() -> (i64, bool) {\n    return (1, true);\n}\n\nfn main() uses io {\n    let (a, b, c): (i64, bool) = pair();\n    let q: (i64, bool) = pair();\n    print(\"{q.2}\");\n    let o: bool = (1, true) < (2, false);\n    var (x, y): (i64, bool) = pair();\n    x = 3;\n    print(\"{x} {y} {o}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/parts.anv"]).status.success());
    let v = p.json(&["check", "src/parts.anv"]);
    let diags = v["diagnostics"].as_array().unwrap();
    let said = |code: &str| -> Vec<String> {
        diags.iter().filter(|d| d["code"] == code).map(|d| d["message"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(said("E0300"), ["`(a, b, c)` takes 3 parts, but (i64, bool) has 2"], "{v}");
    assert_eq!(said("E0306"), ["tuple `(i64, bool)` has no part `2`"], "{v}");
    assert_eq!(said("E0302"), ["`<` is not defined for (i64, bool)"], "{v}");
    // `var` covers every name, so changing it to `let` is not offered for one of them.
    let unchanged = diags.iter().find(|d| d["code"] == "E0341").unwrap();
    assert!(unchanged["message"].as_str().unwrap().starts_with("`y` is declared var"), "{v}");
    assert!(unchanged["fixes"].as_array().is_none_or(|f| f.is_empty()), "{v}");
    std::fs::remove_file(p.0.join("src/parts.anv")).unwrap();
    // A failing test shows a tuple as it is written, and where two differ by part.
    p.write(
        "src/shown.anv",
        "fn pair() -> (i64, str) {\n    return (1, \"a\");\n}\n\ntest \"shown\" {\n    assert(pair() == (2, \"b\"));\n}\n",
    );
    let out = String::from_utf8_lossy(&p.anvil(&["test", "src/shown.anv"]).stdout).to_string();
    assert!(out.contains("left:  (1, \"a\")") && out.contains("first difference at part 0: 1 and 2"), "{out}");
    std::fs::remove_file(p.0.join("src/shown.anv")).unwrap();
    // A heap from std, ordered by a tuple's parts; the tuples program on all three backends.
    assert!(String::from_utf8_lossy(&anvil(&["std"]).stdout).contains("std.heap"));
    let g = anvil(&["golden", "check", "tests/programs/tuples.anv", "--release"]);
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stdout));
    // A loop that writes an array only when a test it never changes holds checks its owner once,
    // before the loop, and only when the test holds: a copy only where the first round makes one.
    let bytes = |keep: &str, first: &str| {
        let kw = if first.is_empty() { "let" } else { "var" };
        heap_of(&p, &format!("fn main() uses io {{\n    var xs: [i64] = [];\n    for i in 0..100000 {{\n        xs.push(i);\n    }}\n    var ys: [i64] = xs;\n    {kw} keep: bool = {keep};\n    var odd: i64 = 0;\n    for i in 0..1000 {{\n{first}        if keep {{\n            ys[i] = 1;\n        }}\n        odd = odd + i % 2;\n    }}\n    print(\"{{xs[0]}} {{ys[0]}} {{odd}} {{keep}}\");\n}}\n")).0
    };
    let kept = bytes("xs[1] == 1", "");
    let not_kept = bytes("xs[1] == 2", "");
    assert!(not_kept + 700_000 <= kept && kept <= not_kept + 1_000_000, "{not_kept} then {kept}");
    // A test the loop changes is not worked out ahead: here it holds before the loop, never in it.
    let changed = bytes("xs[1] == 1", "        keep = false;\n");
    assert!(changed < not_kept + 1000, "a test the loop changes made a copy: {not_kept} then {changed}");
    // So the loop's write is not among those `hot` says are checked on every round; it is when the
    // loop changes the test.
    let unproved = |first: &str| {
        let kw = if first.is_empty() { "let" } else { "var" };
        p.write("src/hello.anv", &format!("fn main() uses io {{\n    let xs: [i64] = [0, 0, 0];\n    var ys: [i64] = xs;\n    {kw} keep: bool = ys.len() == 3;\n    var odd: i64 = 0;\n    for i in 0..200000000 {{\n{first}        if keep {{\n            ys[i % 3] = i;\n        }}\n        odd = odd + i % 2;\n    }}\n    print(\"{{xs[0]}} {{ys[0]}} {{odd}} {{keep}}\");\n}}\n"));
        let v = p.json(&["hot", "src/hello.anv"]);
        assert_eq!(v["ok"], true, "{v}");
        v["unproved"].as_array().unwrap().iter().any(|n| n["local"] == "ys")
    };
    assert!(!unproved(""));
    assert!(unproved("        keep = keep && odd >= 0;\n"));
    // The heap's own tests.
    assert!(anvil(&["test", "crates/anvil_front/std/heap.anv"]).status.success());
    // `verify --approve-usage` approves the usage it measures, as `usage approve` would, and says what.
    let q = Scratch::new("approve_usage");
    q.write("anvil.toml", "[project]\nname = \"sums\"\nfiles = [\"src/*.anv\"]\n");
    let sums = "fn total(n: i64) -> i64 {\n    var t: i64 = 0;\n    for k in 0..n {\n        t = t + k;\n    }\n    return t;\n}\n\ntest \"sums\" {\n    assert(total(10) == 45);\n}\n";
    q.write("src/sums.anv", sums);
    assert!(!q.anvil(&["verify"]).status.success());
    let out = q.anvil(&["verify", "--approve-usage"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success(), "{text}");
    assert!(text.starts_with("approved the usage of src/sums.anv (new):\n    test \"sums\": "), "{text}");
    q.write("src/sums.anv", &sums.replace("t = t + k;\n", "t = t + k;\n        t = t + 0;\n"));
    let out = q.anvil(&["verify"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(!out.status.success() && text.contains("(or `anvil verify --approve-usage`)"), "{text}");
    let v = q.json(&["verify", "--approve-usage"]);
    assert_eq!(v["ok"], true, "{v}");
    assert_eq!(v["files"][0]["usage"], "approved", "{v}");
    let said = v["files"][0]["usage_approved"].as_str().unwrap();
    assert!(said.contains("(changed)") && said.contains("as found before approving"), "{said}");
    assert!(q.anvil(&["verify"]).status.success());
    // Without the flag nothing is approved.
    q.write("src/sums.anv", &sums.replace("t = t + k;\n", "t = t + k;\n        t = t + 0;\n        t = t - 0;\n"));
    assert!(!q.anvil(&["verify"]).status.success());
    assert!(!q.anvil(&["verify"]).status.success());
}

#[test]
fn what_round_seventeen_found() {
    let p = hello_project("round_seventeen_found");
    // An unknown escape before a character of more than one byte is an error, not a crash.
    for (text, part) in [("print(\"\\\u{e9}\");", "unknown escape"), ("print(\"a\\x\u{e9}\");", "`\\x` in a str")] {
        p.write("src/esc.anv", &format!("fn main() uses io {{\n    {text}\n}}\n"));
        for cmd in ["check", "fmt", "test"] {
            let out = p.anvil(&[cmd, "src/esc.anv"]);
            assert_eq!(out.status.code(), Some(1), "{cmd}: {}", String::from_utf8_lossy(&out.stderr));
        }
        let v = p.json(&["check", "src/esc.anv"]);
        assert_eq!(v["diagnostics"][0]["code"], "E0002", "{v}");
        assert!(v["diagnostics"][0]["message"].as_str().unwrap().contains(part), "{v}");
    }
    std::fs::remove_file(p.0.join("src/esc.anv")).unwrap();
    // A tuple is taken apart by `let ... else` too.
    let parts = "fn find(xs: [i64], x: i64) -> Option[(i64, i64)] {\n    for i in 0..xs.len() {\n        if xs[i] == x {\n            return Some((i, xs[i] * 10));\n        }\n    }\n    return None;\n}\n\nfn half(n: i64) -> Result[(i64, bool), str] {\n    if n < 0 {\n        return Err(\"below zero\");\n    }\n    return Ok((n / 2, n % 2 == 1));\n}\n\nfn main() uses io {\n    for x in [7, 9] {\n        let (at, ten): (i64, i64) = find(xs: [5, 7], x: x) else {\n            print(\"no {x}\");\n            continue;\n        };\n        print(\"{x} at {at}, {ten}\");\n    }\n    for n in [5, -1] {\n        var (h, odd): (i64, bool) = half(n) else why {\n            print(why);\n            break;\n        };\n        h = h + 100;\n        odd = !odd;\n        print(\"{h} {odd}\");\n    }\n}\n";
    p.write("src/parts.anv", parts);
    assert!(p.anvil(&["fmt", "--check", "src/parts.anv"]).status.success());
    let out = p.anvil(&["run", "src/parts.anv"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "7 at 1, 70\nno 9\n102 false\nbelow zero\n");
    // The native build agrees.
    assert!(p.anvil(&["golden", "approve", "src/parts.anv"]).status.success());
    assert!(p.anvil(&["golden", "check", "src/parts.anv", "--native"]).status.success());
    std::fs::remove_file(p.0.join("golden/src/parts.anv.out")).unwrap();
    p.write("src/parts.anv", "fn main() uses io {\n    let (a, b): (i64, i64) = (1, 2) else {\n        return;\n    };\n    print(\"{a}{b}\");\n}\n");
    let v = p.json(&["check", "src/parts.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0352", "{v}");
    std::fs::remove_file(p.0.join("src/parts.anv")).unwrap();
    // A missing import says so, and nothing about the names used under it.
    p.write(
        "src/import.anv",
        "fn main() uses io {\n    var at: i64 = -1;\n    let text: str = \"b\";\n    match index_of(xs: [\"a\", \"b\"], x: text) {\n        Some(i) => {\n            at = i;\n        }\n        None => {}\n    }\n    print(\"{at}\");\n}\n",
    );
    let v = p.json(&["check", "src/import.anv"]);
    let codes: Vec<&str> = v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap()).collect();
    assert_eq!(codes, ["E0200"], "{v}");
    std::fs::remove_file(p.0.join("src/import.anv")).unwrap();
    // A mutant an allow on another constant lets survive says which allow that is.
    p.write(
        "src/tags.anv",
        "allow mutants \"tags are only compared with each other\"\nconst RED: i64 = 1;\nconst GREEN: i64 = 2;\n\npub fn is_red(t: i64) -> bool {\n    return t == RED;\n}\n\ntest \"red\" {\n    assert(is_red(RED));\n    assert(!is_red(GREEN));\n}\n",
    );
    let text = String::from_utf8_lossy(&p.anvil(&["mutate", "src/tags.anv"]).stdout).to_string();
    assert!(text.contains("in `GREEN` (by the allow on `RED`, which covers its run of constants"), "{text}");
    assert!(!text.contains("in `RED` (by"), "{text}");
    std::fs::remove_file(p.0.join("src/tags.anv")).unwrap();
    // An empty golden argument is written quoted, as an editor could strip the space after `arg:`.
    p.write("src/echo.anv", "fn main() uses io {\n    for a in args() {\n        print(\"[{a}]\");\n    }\n}\n");
    assert!(p.anvil(&["golden", "add", "src/echo.anv", "empty", "--", "", "x"]).status.success());
    let input = std::fs::read_to_string(p.0.join("golden/src/echo.anv.empty.in")).unwrap();
    assert_eq!(input, "arg-quoted: \"\"\narg: x\n");
    let out = String::from_utf8_lossy(&p.anvil(&["golden", "approve", "src/echo.anv"]).stdout).to_string();
    assert!(out.contains("[]\n[x]\n"), "{out}");
    // While a golden differs, its cases are not measured, and not called gone.
    assert!(p.anvil(&["usage", "approve", "src/echo.anv"]).status.success());
    p.write("src/echo.anv", "fn main() uses io {\n    for a in args() {\n        print(\"<{a}>\");\n    }\n}\n");
    let text = String::from_utf8_lossy(&p.anvil(&["usage", "src/echo.anv"]).stdout).to_string();
    assert!(text.contains("main: not measured") && !text.contains("no longer runs"), "{text}");
    // A golden keeps stderr byte for byte: a byte that is not UTF-8 is not its replacement character.
    p.write("src/raw.anv", "fn main() uses io {\n    eprint_raw(b\"b\\xffc\\n\");\n    eprint(\"ok\");\n}\n");
    assert!(p.anvil(&["golden", "approve", "src/raw.anv"]).status.success());
    let golden = std::fs::read_to_string(p.0.join("golden/src/raw.anv.out")).unwrap();
    assert_eq!(golden, "exit: 0\nstderr-bytes: 62 ff 63\nstderr: ok\n---\n");
    assert!(p.anvil(&["golden", "check", "src/raw.anv", "--native"]).status.success());
    p.write("src/raw.anv", "fn main() uses io {\n    eprint(\"b\u{fffd}c\");\n    eprint(\"ok\");\n}\n");
    let out = p.anvil(&["golden", "check", "src/raw.anv"]);
    assert!(!out.status.success());
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(text.contains("stderr differs in bytes that are not UTF-8"), "{text}");
    std::fs::remove_file(p.0.join("src/raw.anv")).unwrap();
    // hot says how much of its run the program was on a processor.
    p.write(
        "src/spin.anv",
        "fn main() uses io {\n    var t: i64 = 0;\n    for i in 0..60000000 {\n        t = (t * 31 + i) % 1000003;\n    }\n    print(\"{t}\");\n}\n",
    );
    let v = p.json(&["hot", "src/spin.anv"]);
    assert_eq!(v["ok"], true, "{v}");
    let (cpu, ms) = (v["cpu_ms"].as_u64().unwrap(), v["ms"].as_u64().unwrap());
    assert!(cpu > 0 && cpu <= ms + 50, "{v}");
    let text = String::from_utf8_lossy(&p.anvil(&["hot", "src/spin.anv"]).stdout).to_string();
    assert!(text.contains(" ms of it on a processor (the rest it waited for one"), "{text}");
    std::fs::remove_file(p.0.join("src/spin.anv")).unwrap();
    // When usage grows in many runs, the finding names the most added, and the most by share
    // when that is another run.
    let count = "pub fn count(n: i64) -> i64 {\n    var t: i64 = 0;\n    for i in 0..n {\n        t = t + i;\n    }\n    return t;\n}\n\ntest \"small\" {\n    assert(count(1) == 0);\n}\n\ntest \"big\" {\n    assert(count(1000) == 499500);\n}\n";
    p.write("src/count.anv", count);
    assert!(p.anvil(&["usage", "approve", "src/count.anv"]).status.success());
    p.write(
        "src/count.anv",
        &count
            .replace(
                "    var t: i64 = 0;\n",
                "    var t: i64 = 0;\n    t = t + 0;\n    t = t + 0;\n    t = t + 0;\n    t = t + 0;\n",
            )
            .replace("        t = t + i;\n", "        t = t + i;\n        t = t + 0;\n"),
    );
    let v = p.json(&["verify"]);
    let found: Vec<&str> = v["open"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|f| f["check"] == "usage" && f["file"] == "src/count.anv")
        .map(|f| f["message"].as_str().unwrap())
        .collect();
    assert_eq!(found.len(), 1, "{v}");
    assert!(
        found[0].contains("the most test \"big\": ") && found[0].contains("; by share, test \"small\": "),
        "{found:?}"
    );
}

#[test]
fn what_round_seventeen_asked_for() {
    let p = hello_project("round_seventeen_asked_for");
    // Arrays of ordered values are ordered, as text is: element by element, a prefix first.
    p.write(
        "src/rows.anv",
        "import std.list.{sort_by_key};\n\nfn main() uses io {\n    let rows: [[str]] = [[\"b\"], [\"a\", \"z\"], [\"a\"], []];\n    let sorted: [[str]] = sort_by_key(xs: rows, key: fn(r: [str]) -> [str] {\n        return r;\n    });\n    for r in sorted {\n        print(\"{r.len()}\");\n    }\n    print(\"{[1, 2] < [1, 2, 0]} {[[3]] > [[2, 9]]}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/rows.anv"]).status.success());
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/rows.anv"]).stdout), "0\n1\n2\n1\ntrue true\n");
    assert!(p.anvil(&["golden", "approve", "src/rows.anv"]).status.success());
    assert!(p.anvil(&["golden", "check", "src/rows.anv", "--native"]).status.success());
    // The ordered arrays program on all three backends.
    let g = anvil(&["golden", "check", "tests/programs/ordered_arrays.anv", "--release"]);
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stdout));
    // An array of what is not ordered is not ordered.
    p.write("src/flags.anv", "fn main() uses io {\n    let a: [bool] = [true];\n    print(\"{a < a}\");\n}\n");
    let v = p.json(&["check", "src/flags.anv"]);
    assert_eq!(v["diagnostics"][0]["code"], "E0302", "{v}");
    std::fs::remove_file(p.0.join("src/flags.anv")).unwrap();
    // A golden case can bound its steps by another run's.
    p.write(
        "src/work.anv",
        "fn main() uses io {\n    let args: [str] = args();\n    var t: i64 = 0;\n    for i in 0..args.len() * 100 {\n        t = t + i;\n    }\n    print(\"{t}\");\n}\n",
    );
    for (case, n) in [("one", 1), ("two", 2), ("five", 5)] {
        let args: Vec<String> = (0..n).map(|k| k.to_string()).collect();
        let mut cmd = vec!["golden", "add", "src/work.anv", case, "--"];
        cmd.extend(args.iter().map(String::as_str));
        assert!(p.anvil(&cmd).status.success());
    }
    assert!(p.anvil(&["golden", "approve", "src/work.anv"]).status.success());
    let bound = |case: &str, line: &str| {
        let at = p.0.join(format!("golden/src/work.anv.{case}.in"));
        let text = std::fs::read_to_string(&at).unwrap();
        let kept: String =
            text.lines().filter(|l| !l.starts_with("steps-at-most:")).map(|l| format!("{l}\n")).collect();
        std::fs::write(&at, format!("{line}{kept}")).unwrap();
    };
    bound("two", "steps-at-most: 2.5 x one\n");
    assert!(p.anvil(&["golden", "check", "src/work.anv"]).status.success());
    bound("five", "steps-at-most: 2 x two\n");
    let v = p.json(&["golden", "check", "src/work.anv"]);
    let detail = v["results"][0]["detail"].as_str().unwrap_or_default().to_string();
    assert!(
        detail.starts_with("case `five` took ")
            && detail.contains("steps, more than 2 x the ")
            && detail.contains("of case `two`"),
        "{v}"
    );
    bound("five", "steps-at-most: 2 x three\n");
    let v = p.json(&["golden", "check", "src/work.anv"]);
    let detail = v["results"][0]["detail"].as_str().unwrap_or_default().to_string();
    assert!(detail.contains("bounds its steps by `three`, which is not a run of src/work.anv"), "{v}");
    // Arguments that must agree are made together by a sample fn returning the tuple of their types.
    let words = "/// The length of the last word of `text`, whose words end at `ends`.\npub fn last_word(text: str, ends: [i64]) -> i64\n    requires ends_fit(text: text, ends: ends)\n{\n    let n: i64 = ends.len();\n    return ends[n - 1] - ends[n - 2];\n}\n\n/// Whether `ends` rise from above 0 to the end of `text`, two of them at least.\npub fn ends_fit(text: str, ends: [i64]) -> bool {\n    if ends.len() < 2 || ends[ends.len() - 1] != text.len() {\n        return false;\n    }\n    var last: i64 = 0;\n    for e in ends {\n        if e <= last {\n            return false;\n        }\n        last = e;\n    }\n    return true;\n}\n\ntest \"the last word\" {\n    assert(last_word(text: \"abcde\", ends: [2, 5]) == 3);\n    assert(!ends_fit(text: \"ab\", ends: [2]));\n    assert(!ends_fit(text: \"ab\", ends: [1, 3]));\n    assert(!ends_fit(text: \"ab\", ends: [1, 1, 2]));\n}\n";
    let contract = |text: &str| -> Vec<String> {
        p.write("src/words.anv", text);
        let v = p.json(&["verify"]);
        v["open"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["check"] == "contract" && f["file"] == "src/words.anv")
            .map(|f| f["message"].as_str().unwrap().to_string())
            .collect()
    };
    let found = contract(words);
    assert!(found.len() == 1 && found[0].contains("last_word"), "{found:?}");
    let made = format!(
        "{words}\n/// Words and where each ends.\nsample fn split(parts: [str]) -> (str, [i64]) {{\n    var text: str = \"a\";\n    var ends: [i64] = [1];\n    for w in parts {{\n        text = text + w + \"x\";\n        ends.push(text.len());\n    }}\n    if ends.len() == 1 {{\n        text = text + \"b\";\n        ends.push(2);\n    }}\n    return (text, ends);\n}}\n"
    );
    assert_eq!(contract(&made), Vec::<String>::new());
    std::fs::remove_file(p.0.join("src/words.anv")).unwrap();
    bound("five", "steps-at-most: twice x two\n");
    let out = p.anvil(&["golden", "check", "src/work.anv"]);
    let text = String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr);
    assert!(text.contains("is not `steps-at-most: K x RUN`"), "{text}");
}

#[test]
fn what_round_eighteen_found() {
    let p = hello_project("round_eighteen_found");
    let codes = |file: &str| -> Vec<String> {
        let v = p.json(&["check", file]);
        v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_string()).collect()
    };
    // An array of tuples taken apart in `for`, alike on all three backends.
    p.write(
        "src/pairs.anv",
        "fn main() uses io {\n    let xs: [(str, i64)] = [(\"a\", 1), (\"skip\", 10), (\"b\", 100)];\n    var sum: i64 = 0;\n    for (name, n) in xs {\n        if name != \"skip\" {\n            sum = sum + n;\n        }\n    }\n    let ws: [(str, [i64])] = [(\"x\", [1, 2]), (\"y\", [3])];\n    for (_, v) in ws {\n        sum = sum + v.len();\n    }\n    for (w, _) in ws {\n        print(w);\n    }\n    print(\"{sum}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/pairs.anv"]).status.success());
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/pairs.anv"]).stdout), "x\ny\n104\n");
    assert!(p.anvil(&["golden", "approve", "src/pairs.anv"]).status.success());
    let g = p.anvil(&["golden", "check", "src/pairs.anv", "--release"]);
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stdout));
    // Names that do not match the parts are one error, not unused names as well.
    p.write(
        "src/parts_wrong.anv",
        "fn main() uses io {\n    let xs: [(str, i64)] = [(\"a\", 1)];\n    for (a, b, c) in xs {\n        print(a);\n    }\n}\n",
    );
    assert_eq!(codes("src/parts_wrong.anv"), ["E0300"]);
    let v = p.json(&["check", "src/parts_wrong.anv"]);
    assert!(v.to_string().contains("takes 3 parts, but the elements, (str, i64), have 2"), "{v}");
    p.write("src/parts_range.anv", "fn main() {\n    for (a, b) in 0..3 {\n    }\n}\n");
    let v = p.json(&["check", "src/parts_range.anv"]);
    assert!(v.to_string().contains("a range hands out one number at a time"), "{v}");
    // A name declared twice is one error: its later uses add none (round eighteen's `start`).
    p.write(
        "src/twice.anv",
        "fn main() uses io {\n    let start: [i64] = [1, 2];\n    if start.len() > 1 {\n        let start: i64 = 5;\n        for x in start {\n            print(\"{x}\");\n        }\n        print(\"{start + 1}\");\n    }\n}\n",
    );
    assert_eq!(codes("src/twice.anv"), ["E0202"]);
    // A parameter named like a function: the note reads as one sentence.
    p.write(
        "src/clash.anv",
        "fn opts() -> i64 {\n    return 1;\n}\n\npub fn f(opts: i64) -> i64 {\n    return opts + opts();\n}\n",
    );
    let v = p.json(&["check", "src/clash.anv"]);
    assert!(
        v.to_string().contains(
            "give the parameter a name for what it holds; callers name it too, so rename it there as well (`anvil refs"
        ),
        "{v}"
    );
    for f in ["parts_wrong", "parts_range", "twice", "clash"] {
        std::fs::remove_file(p.0.join(format!("src/{f}.anv"))).unwrap();
    }
    // `sort_order` gives the indices that sort the keys, ties by index, natively as well.
    p.write(
        "src/order.anv",
        "import std.list.{sort_order};\n\nfn main() uses io {\n    let o: [i64] = sort_order([30, -1, 30, 7, -9223372036854775807 - 1, 256, 255]);\n    for i in o {\n        print(\"{i}\");\n    }\n    print(\"{sort_order([]).len()} {sort_order([5, 5, 5]) == [0, 1, 2]}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/order.anv"]).status.success());
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/order.anv"]).stdout), "4\n1\n3\n0\n2\n6\n5\n0 true\n");
    assert!(p.anvil(&["golden", "approve", "src/order.anv"]).status.success());
    let g = p.anvil(&["golden", "check", "src/order.anv", "--release"]);
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stdout));
    // `measure` gives the processor time a run was charged beside its wall clock.
    let v = p.json(&["measure", "src/order.anv"]);
    assert!(v["programs"][0]["native"]["cpu_ms"].is_u64(), "{v}");
    let v = p.json(&["measure", "src/order.anv", "--native-only"]);
    assert!(v["programs"][0]["native"]["cpu_ms"].is_u64(), "{v}");
    let out = p.anvil(&["measure", "src/order.anv"]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("cpu ms"));
}

#[test]
fn what_round_eighteen_asked_for() {
    let p = hello_project("round_eighteen_asked");
    let codes = |file: &str| -> Vec<String> {
        let v = p.json(&["check", file]);
        v["diagnostics"].as_array().unwrap().iter().map(|d| d["code"].as_str().unwrap().to_string()).collect()
    };
    // Tuples of keys are keys, in maps and sets; a part that is no key is named.
    p.write(
        "src/keys.anv",
        "import std.set.{Set, set_of};\n\nfn main() uses io {\n    var m: Map[(i64, str), i64] = [(2, \"a\"): 1, (1, \"b\"): 2];\n    m.set(key: (1, \"a\"), value: 3);\n    for (n, t) in m.keys() {\n        print(\"{n}{t}\");\n    }\n    let s: Set[(bytes, i64)] = set_of([(b\"x\", 1), (b\"x\", 1)]);\n    print(\"{s.len()} {[b\"b\", b\"a\"].sorted() == [b\"a\", b\"b\"]}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/keys.anv"]).status.success());
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/keys.anv"]).stdout), "1a\n1b\n2a\n1 true\n");
    assert!(p.anvil(&["golden", "approve", "src/keys.anv"]).status.success());
    let g = p.anvil(&["golden", "check", "src/keys.anv", "--release"]);
    assert!(g.status.success(), "{}", String::from_utf8_lossy(&g.stdout));
    p.write(
        "src/bad_key.anv",
        "fn main() uses io {\n    let m: Map[(i64, f64), i64] = [:];\n    print(\"{m.len()}\");\n}\n",
    );
    assert_eq!(codes("src/bad_key.anv"), ["E0408"]);
    let v = p.json(&["check", "src/bad_key.anv"]);
    assert!(v.to_string().contains("a tuple key's parts are keys too: (i64, f64) holds f64"), "{v}");
    p.write("src/bad_key.anv", "fn main() uses io {\n    let m: Map[f64, i64] = [:];\n    print(\"{m.len()}\");\n}\n");
    let v = p.json(&["check", "src/bad_key.anv"]);
    assert!(v.to_string().contains("map keys are i64, str, bytes or tuples of them, not f64"), "{v}");
    std::fs::remove_file(p.0.join("src/bad_key.anv")).unwrap();
    // A key written as a slice is looked up in place: the release build calls the slice lookup.
    p.write(
        "src/slices.anv",
        "fn main() uses io {\n    let d: bytes = b\"ab ab cd\";\n    var m: Map[bytes, i64] = [:];\n    for i in 0..3 {\n        let n: i64 = m.get_or_set(key: d[3 * i..3 * i + 2], value: 0);\n        m.set(key: d[3 * i..3 * i + 2], value: n + 1);\n    }\n    print(\"{m.len()} {m.has(d[0..2])} {m.has(d[1..3])}\");\n}\n",
    );
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/slices.anv"]).stdout), "2 true false\n");
    let exe = p.0.join(format!("slices{}", std::env::consts::EXE_SUFFIX));
    let v =
        json_of(&p.anvil(&["build", "src/slices.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    // A call, not the declaration every build carries.
    assert!(c.contains("= anvil_map_find_slice("), "{}", &c[..c.len().min(2000)]);
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout), "2 true false\n");
    // parallel_map's workers write no shared count: a closure borrows what it only reads, and a
    // field of it passed to a reader goes with no count.
    p.write(
        "src/workers.anv",
        "import std.list.{range};\n\nstruct Index {\n    text: bytes,\n    starts: [i64],\n}\n\nfn count(text: bytes, from: i64, to: i64) -> i64 {\n    var n: i64 = 0;\n    for i in from..to {\n        if text[i] == 97 {\n            n = n + 1;\n        }\n    }\n    return n;\n}\n\nfn main() uses io {\n    let index: Index = Index { text: b\"abacab\", starts: [0, 3] };\n    let out: [i64] = range(from: 0, to: 2).parallel_map(fn(q: i64) -> i64 {\n        let a: i64 = index.starts[q];\n        return count(text: index.text, from: a, to: a + 3) + index.starts[1 - q];\n    });\n    print(\"{out[0]} {out[1]}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/workers.anv"]).status.success());
    let exe = p.0.join(format!("workers{}", std::env::consts::EXE_SUFFIX));
    let v =
        json_of(&p.anvil(&["build", "src/workers.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    let at = c.find("main_fn_1(uint64_t a0, uint64_t a1) {").expect("the closure's body");
    let body = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(!body.contains("anvil_retain(") && !body.contains("anvil_release("), "{body}");
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout), "5 1\n");
    // A field of a function's own local goes to a reader with no count, even beside a number
    // read for the last time.
    p.write(
        "src/own.anv",
        "struct Index {\n    text: bytes,\n    starts: [i64],\n}\n\nfn count(text: bytes, from: i64, to: i64) -> i64 {\n    var n: i64 = 0;\n    for i in from..to {\n        if text[i] == 97 {\n            n = n + 1;\n        }\n    }\n    return n;\n}\n\nfn make(n: i64) -> Index {\n    return Index { text: b\"abacab\", starts: [n] };\n}\n\nfn total(n: i64) -> i64 {\n    let index: Index = make(n);\n    var t: i64 = 0;\n    for q in 0..n {\n        let a: i64 = q % 3;\n        t = t + count(text: index.text, from: a, to: 3);\n    }\n    return t + index.starts[0];\n}\n\nfn main() uses io {\n    print(\"{total(4)}\");\n}\n",
    );
    assert!(p.anvil(&["fmt", "--check", "src/own.anv"]).status.success());
    let exe = p.0.join(format!("own{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/own.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    let at = c.find("_total(uint64_t a0) {").expect("total's body");
    let body = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(!body.contains("anvil_retain("), "{body}");
    assert_eq!(String::from_utf8_lossy(&Command::new(&exe).output().unwrap().stdout), "10\n");
    // A function that returns a function: laid out with the returned type in parentheses.
    p.write(
        "src/pick.anv",
        "fn twice(x: i64) -> i64 {\n    return x * 2;\n}\n\nfn pick() -> fn(i64) -> i64 {\n    return twice;\n}\n\nfn main() uses io {\n    let f: fn(i64) -> i64 = pick();\n    print(\"{f(4)}\");\n}\n",
    );
    assert_eq!(codes("src/pick.anv"), ["E0110"]);
    assert!(p.anvil(&["fmt", "src/pick.anv"]).status.success());
    assert!(std::fs::read_to_string(p.0.join("src/pick.anv")).unwrap().contains("fn pick() -> (fn(i64) -> i64) {"));
    assert_eq!(String::from_utf8_lossy(&p.anvil(&["run", "src/pick.anv"]).stdout), "8\n");
    for f in ["keys", "slices", "workers", "own", "pick"] {
        std::fs::remove_file(p.0.join(format!("src/{f}.anv"))).unwrap();
        let _ = std::fs::remove_file(p.0.join(format!("golden/src/{f}.anv.out")));
    }
    // usage says whether a growth is paid once per run or grows with the input.
    let file = |extra: &str, inner: &str| {
        format!(
            "pub fn work(n: i64) -> i64 {{\n    var t: i64 = 0;\n{extra}    for i in 0..n {{\n        t = t + i;\n{inner}    }}\n    return t;\n}}\n\ntest \"small\" {{\n    assert(work(5) >= 10);\n}}\n\ntest \"large\" {{\n    assert(work(2000) >= 1999000);\n}}\n"
        )
    };
    p.write("src/sz.anv", &file("", ""));
    assert!(p.anvil(&["usage", "approve", "src/sz.anv"]).status.success());
    p.write("src/sz.anv", &file("    for k in 0..6 {\n        t = t + k - k;\n    }\n", ""));
    let out = String::from_utf8_lossy(&p.anvil(&["usage", "src/sz.anv"]).stdout).to_string();
    assert!(
        out.contains("steps grew by about as much in small runs as in large ones")
            && out.contains("a cost each run pays once"),
        "{out}"
    );
    let v = p.json(&["usage", "src/sz.anv"]);
    assert!(v.to_string().contains("\"kind\":\"fixed\""), "{v}");
    p.write("src/sz.anv", &file("", "        t = t + 0;\n"));
    let out = String::from_utf8_lossy(&p.anvil(&["usage", "src/sz.anv"]).stdout).to_string();
    assert!(out.contains("a cost that grows with the input"), "{out}");
    let v = p.json(&["verify"]);
    assert!(v.to_string().contains("the steps grew with the runs' size"), "{v}");
}

/// `anvil bench`: a program's release build against its versions in other languages, which must
/// print the same; approved ratios make a loss of ground fail. Uses Rust and Python, which every
/// machine that builds Anvil and runs these tests has.
#[test]
fn bench_times_anvil_against_other_languages() {
    let p = hello_project("bench_langs");
    p.write(
        "anvil.toml",
        "[project]\nname = \"hello\"\nfiles = [\"src/*.anv\"]\n\n[[bench]]\nfile = \"src/sum.anv\"\nargs = [\"3000000\"]\n",
    );
    p.write(
        "src/sum.anv",
        "fn main() uses io {\n    let n: i64 = args()[0].parse_i64() else {\n        panic(\"a count\");\n    };\n    var t: i64 = 0;\n    for i in 0..n {\n        t = t + i % 7;\n    }\n    print(t);\n}\n",
    );
    p.write(
        "src/sum.rs",
        "fn main() {\n    let n: i64 = std::env::args().nth(1).unwrap().parse().unwrap();\n    let mut t = 0i64;\n    for i in 0..n {\n        t += std::hint::black_box(i) % 7;\n    }\n    println!(\"{t}\");\n}\n",
    );
    p.write("src/sum.py", "import sys\n\nn = int(sys.argv[1])\nt = 0\nfor i in range(n):\n    t += i % 7\nprint(t)\n");
    // A quick run needs small arguments: the golden input's.
    let v = p.json(&["bench", "--quick", "--langs", "rust,python"]);
    assert!(v.to_string().contains("has no golden input to run quickly"), "{v}");
    assert!(p.anvil(&["golden", "add", "src/sum.anv", "--", "100"]).status.success());
    let v = p.json(&["bench", "--quick", "--langs", "rust,python"]);
    assert_eq!(v["ok"], true, "{v}");
    let b = &v["benches"][0];
    assert_eq!(b["args"], serde_json::json!(["100"]), "{v}");
    for lang in ["rust", "python"] {
        assert!(b["langs"][lang]["ratio"].as_f64().unwrap() > 0.0, "{v}");
    }
    assert_eq!(b["no_version"], serde_json::json!([]), "{v}");
    // A version that prints something else is not the same program.
    p.write("src/sum.py", "import sys\n\nprint(int(sys.argv[1]) + 1)\n");
    let out = p.anvil(&["bench", "--quick", "--langs", "python"]);
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && text.contains("the python version of src/sum.anv prints something else: line 1: anvil printed \"295\", it printed \"101\""), "{text}");
    std::fs::remove_file(p.0.join("src/sum.py")).unwrap();
    // A language with no version beside the program is listed; one not known is a usage error.
    let v = p.json(&["bench", "--quick", "--langs", "rust,python"]);
    assert_eq!(v["benches"][0]["no_version"], serde_json::json!(["python"]), "{v}");
    let out = p.anvil(&["bench", "--langs", "cobol"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("--langs: no language `cobol`"), "{out:?}");
    // A language asked for by name whose tool is missing fails; unasked, it is only said.
    p.write("src/sum.java", "class Main { public static void main(String[] a) { System.out.println(0); } }\n");
    let missing = p.0.join("no_jdk_here");
    let out = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["bench", "--quick", "--langs", "java"])
        .env("JAVA_HOME", &missing)
        .current_dir(&p.0)
        .output()
        .unwrap();
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(
        !out.status.success() && text.contains("java    not run:") && text.contains("install a JDK, or set JAVA_HOME"),
        "{text}"
    );
    let out = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["bench", "--quick", "--langs", "rust", "--json"])
        .env("JAVA_HOME", &missing)
        .current_dir(&p.0)
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    std::fs::remove_file(p.0.join("src/sum.java")).unwrap();
    // A busy machine: approving is refused before anything is timed, and `bench` says so.
    let out = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["bench", "approve", "--json"])
        .env("ANVIL_BUSY", "0.9")
        .current_dir(&p.0)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(
        !out.status.success() && text.contains("\"approved\":[]") && text.contains("--busy to approve anyway"),
        "{text}"
    );
    assert!(!p.0.join("golden/src/sum.anv.bench").exists());
    // Refused before timing anything: no benchmark was run.
    assert!(!text.contains("\"benches\""), "{text}");
    let out = Command::new(env!("CARGO_BIN_EXE_anvil"))
        .args(["bench", "--quick", "--langs", "rust"])
        .env("ANVIL_BUSY", "0.5")
        .current_dir(&p.0)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    assert!(out.status.success() && text.contains("kept 50% of its processors working just before timing"), "{text}");
    // Approved ratios: a later run that loses ground fails. The approved ratio is made far
    // better than any run could be, so the loss is certain whatever this machine is doing, and
    // `--busy` approves whatever it is doing.
    let v = p.json(&["bench", "approve", "--rounds", "3", "--busy"]);
    assert_eq!(v["approved"], serde_json::json!(["golden/src/sum.anv.bench"]), "{v}");
    let approved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(p.0.join("golden/src/sum.anv.bench")).unwrap()).unwrap();
    assert_eq!(approved["args"], serde_json::json!(["3000000"]), "{approved}");
    assert!(approved["ratios"]["rust"].as_f64().unwrap() > 0.0, "{approved}");
    p.write("golden/src/sum.anv.bench", "{\"args\": [\"3000000\"], \"ratios\": {\"rust\": 0.0001}}\n");
    let out = p.anvil(&["bench", "--langs", "rust"]);
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(!out.status.success() && text.contains("LOST GROUND: approved 0.00x"), "{text}");
    // And one far worse than any run could be shows as ground gained, to approve.
    p.write("golden/src/sum.anv.bench", "{\"args\": [\"3000000\"], \"ratios\": {\"rust\": 10000.0}}\n");
    let out = p.anvil(&["bench", "--langs", "rust"]);
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(out.status.success() && text.contains("gained on the approved 10000.00x"), "{text}");
    // A [[bench]] that is not a project file is refused when the project loads.
    p.write(
        "anvil.toml",
        "[project]\nname = \"hello\"\nfiles = [\"src/*.anv\"]\n\n[[bench]]\nfile = \"other/sum.anv\"\nargs = []\n",
    );
    let out = p.anvil(&["bench"]);
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("[[bench]] file `other/sum.anv` is not a project file"),
        "{out:?}"
    );
}

/// Release builds keep a version of a small arithmetic function for small arguments, with no
/// overflow checks, beside the whole one, and run float loops two elements at a time; what a
/// program prints, panics included, is what the interpreter gives.
#[test]
fn release_builds_version_functions_and_pair_float_loops() {
    let p = hello_project("release_versions");
    p.write(
        "src/spec.anv",
        "import std.list.{filled};\n\nfn a(i: i64, j: i64) -> f64 {\n    return 1.0 / to_f64((i + j) * (i + j + 1) / 2 + i + 1);\n}\n\nfn main() uses io {\n    var t: f64 = 0.0;\n    for i in 0..300 {\n        for j in 0..300 {\n            t = t + a(i: i, j: j);\n        }\n    }\n    print(t);\n    print(a(i: 3000000000, j: 1));\n    var xs: [f64] = filled(x: 1.5, n: 7);\n    let ys: [f64] = filled(x: 0.25, n: 7);\n    for k in 0..7 {\n        xs[k] = xs[k] * 2.0 - ys[k] / 3.0;\n    }\n    print(\"{xs[0]} {xs[6]}\");\n    var run: [f64] = filled(x: 0.5, n: 9);\n    let back: i64 = 0 - 1;\n    for k in 1..9 {\n        run[k] = run[back + k] + run[k];\n    }\n    print(run[8]);\n    print(a(i: 4000000000, j: 0));\n}\n",
    );
    let run = p.anvil(&["run", "src/spec.anv"]);
    let exe = p.0.join(format!("spec{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/spec.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    // The small version: none of the function's arithmetic checked.
    let at = c.find("_a_small(uint64_t a0, uint64_t a1) {").expect("a small-argument version");
    let small = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(!small.contains("anv_sadd(") && !small.contains("anv_smul("), "{small}");
    // The whole version keeps its checks, and the choice is inlined into callers.
    let at = c.find("_a_whole(uint64_t a0, uint64_t a1) {").expect("the whole version");
    assert!(c[at..at + c[at..].find("\n}\n").unwrap()].contains("anv_smul("));
    let defined = |tail: &str| c.lines().find(|l| l.ends_with(tail)).unwrap_or_default().to_string();
    assert!(defined("_a(uint64_t a0, uint64_t a1) {").starts_with("ANV_INLINE double"), "{}", &c[..3000]);
    assert!(defined("_a_whole(uint64_t a0, uint64_t a1) {").starts_with("ANV_NOINLINE double"));
    // The loop over j tests once that i and every j are small, then calls the small version itself.
    let at = c.find("_main(void) {").expect("main");
    let main = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(main.contains("_a_small(v"), "{main}");
    // The float loop, eight elements a round while eight are left (four pairs, each worked out
    // before any is stored), then two at a time: five stores of pairs in all.
    assert!(c.contains("= anv_load2(") && c.contains("anv_store2("));
    assert_eq!(main.matches("anv_store2(").count(), 5, "{main}");
    let built = Command::new(&exe).output().unwrap();
    assert_eq!(built.stdout, run.stdout, "{}", String::from_utf8_lossy(&built.stdout));
    assert_eq!(built.stderr, run.stderr);
    assert_eq!(built.status.code(), run.status.code());
    let out = String::from_utf8_lossy(&run.stdout).to_string();
    // The running sum reads the round before, so it stays one round at a time.
    assert!(out.contains("2.9166666666666665 2.9166666666666665\n4.5\n"), "{out}");
    assert!(String::from_utf8_lossy(&run.stderr).contains("integer overflow in `*`"), "{run:?}");
    // A tuple with a float in it has no order `sorted` can trust (a NaN), so it is refused.
    p.write(
        "src/floats.anv",
        "fn main() uses io {\n    let xs: [(f64, i64)] = [(1.5, 1)];\n    print(xs.sorted().len());\n}\n",
    );
    let v = p.json(&["check", "src/floats.anv"]);
    assert!(
        v.to_string().contains(
            "sorted on arrays of numbers, text and bytes, and of tuples and arrays of them with no f64 inside"
        ),
        "{v}"
    );
}

/// The programs written for what only a release build does (a loop calling small-argument
/// versions, sorting by buckets, text appended in place) match their goldens built for release,
/// panics and the rounds they come at included: `cargo test` checks goldens natively elsewhere.
#[test]
fn release_builds_match_the_goldens_of_what_only_they_do() {
    for program in [
        "tests/programs/small_calls_in_loops.anv",
        "tests/programs/small_calls_moving.anv",
        "tests/programs/map_walk_lookups.anv",
        "tests/programs/sorted_buckets.anv",
        "tests/programs/appends_in_place.anv",
        "tests/programs/filled_scalars.anv",
        "tests/programs/recursion_small.anv",
        "tests/programs/split_loops.anv",
        "tests/programs/number_text.anv",
        "tests/programs/else_facts.anv",
        "tests/programs/else_below.anv",
        "tests/programs/else_edge.anv",
        "tests/programs/empty_arrays.anv",
        "tests/programs/split_views.anv",
        "tests/programs/line_views.anv",
        "tests/programs/known_closures.anv",
        "tests/programs/counted_steps.anv",
        "tests/programs/kept_in_place.anv",
        "tests/programs/pushed_to_empty.anv",
        "tests/programs/sorted_by_runs.anv",
        "tests/programs/plain_tests.anv",
        "tests/programs/heap_sinks.anv",
        "tests/programs/constant_loops.anv",
        "tests/programs/search_loops.anv",
        "tests/programs/once_lets.anv",
        "tests/programs/index_ranges.anv",
        "tests/programs/summed_calls.anv",
        "tests/programs/stepped_loops.anv",
        "tests/programs/float_loops_eight.anv",
        "tests/programs/multiples.anv",
        "tests/programs/panic_multiple_of_zero.anv",
        "tests/programs/pushes_kept.anv",
        "tests/programs/counted_steps_back.anv",
        "tests/programs/panic_stepped_after.anv",
        "tests/programs/panic_stepped_back.anv",
        "tests/programs/panic_stepped_continue.anv",
        "tests/programs/panic_stepped_twice.anv",
        "tests/programs/sorted_in_fours.anv",
        "tests/programs/short_of_length.anv",
        "tests/programs/panic_short_past_end.anv",
        "tests/programs/panic_short_shrunk.anv",
        "tests/programs/panic_short_below_zero.anv",
        "tests/programs/panic_short_popped_in_test.anv",
        "tests/programs/panic_short_copied.anv",
        "tests/programs/panic_short_met.anv",
        "tests/programs/panic_short_checked_once.anv",
        "tests/programs/panic_short_stepped.anv",
        "tests/programs/grid_products.anv",
        "tests/programs/panic_product_unworked.anv",
        "tests/programs/panic_product_whole.anv",
        "tests/programs/panic_product_far.anv",
        "tests/programs/panic_product_negative.anv",
        "tests/programs/panic_product_at_most.anv",
        "tests/programs/panic_product_skipped.anv",
        "tests/programs/panic_product_one_branch.anv",
        "tests/programs/panic_product_changed.anv",
        "tests/programs/panic_product_looped.anv",
        "tests/programs/panic_product_one_side.anv",
        "tests/programs/panic_product_both_negative.anv",
    ] {
        let out = anvil(&["golden", "check", program, "--release"]);
        assert!(
            out.status.success(),
            "{program}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

/// A split only indexed, its pieces only parsed or measured, keeps where they lie and makes none;
/// one whose pieces are used otherwise (here looped over) keeps the pieces.
#[test]
fn split_fields_are_read_where_they_lie() {
    let p = hello_project("split_views");
    p.write(
        "src/fields.anv",
        "fn main() uses io {\n    let row: [str] = \"3,-4,x\".split(\",\");\n    var t: i64 = row.len();\n    for c in 0..2 {\n        t = t + row[c].len();\n        let v: i64 = row[c].parse_i64() else {\n            continue;\n        };\n        t = t + v;\n    }\n    let words: [str] = \"a,bb\".split(\",\");\n    for w in words {\n        t = t + w.len();\n    }\n    print(t);\n}\n",
    );
    let run = p.anvil(&["run", "src/fields.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "8\n");
    let exe = p.0.join(format!("fields{}", std::env::consts::EXE_SUFFIX));
    let v =
        json_of(&p.anvil(&["build", "src/fields.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    assert_eq!(c.matches("= anvil_str_split_views(").count(), 1, "{c}");
    assert_eq!(c.matches("= anvil_str_split(").count(), 1, "{c}");
    assert!(c.contains("anvil_str_parse_i64_range("), "{c}");
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
    // A split loop whose line is only measured and split into a view makes no line: its fields
    // are views of the text itself.
    p.write(
        "src/lines.anv",
        "fn main() uses io {\n    var t: i64 = 0;\n    for line in \"1,2\\n3,4\".split(\"\\n\") {\n        t = t + line.len();\n        let cells: [str] = line.split(\",\");\n        let v: i64 = cells[1].parse_i64() else {\n            continue;\n        };\n        t = t + v;\n    }\n    print(t);\n}\n",
    );
    let run = p.anvil(&["run", "src/lines.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "12\n");
    let exe = p.0.join(format!("lines{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/lines.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    assert!(!c.contains("= anvil_str_piece(") && c.contains("= anvil_str_split_views_range("), "{c}");
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
}

/// An element of an array a parameter holds, passed on to a function that only reads it, takes no
/// count of its own: a tree walked through its children counts nothing up or down.
#[test]
fn elements_passed_to_readers_take_no_count() {
    let p = hello_project("borrowed_elements");
    p.write(
        "src/walk.anv",
        "struct T {\n    kids: [T],\n}\n\nfn size(t: T) -> i64 {\n    var n: i64 = 1;\n    for k in 0..t.kids.len() {\n        n = n + size(t.kids[k]);\n    }\n    return n;\n}\n\nfn main() uses io {\n    let t: T = T { kids: [T { kids: [] }, T { kids: [T { kids: [] }] }] };\n    print(size(t));\n}\n",
    );
    let run = p.anvil(&["run", "src/walk.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "4\n");
    let exe = p.0.join(format!("walk{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/walk.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    let at = c.find("_size(uint64_t a0) {").expect("size");
    let size = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(!size.contains("anvil_retain(") && !size.contains("anvil_release("), "{size}");
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
}

/// In a loop over constants written out once for each, a `let` whose remainder every copy works
/// out the same is worked out once and taken by the other copies; one that reads what the body
/// changes is not. What the program prints is what the interpreter gives.
#[test]
fn remainders_are_worked_out_once_in_written_out_loops() {
    let p = hello_project("once_lets");
    let count = |p: &Scratch, src: &str| {
        p.write("src/near.anv", src);
        let run = p.anvil(&["run", "src/near.anv"]);
        let exe = p.0.join(format!("near{}", std::env::consts::EXE_SUFFIX));
        let v =
            json_of(&p.anvil(&["build", "src/near.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
        let c = v["asm"].as_str().unwrap().to_string();
        assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout, "{c}");
        let at = c.find("/* lets worked out once for a written-out loop: ").unwrap_or_else(|| panic!("{c}"));
        let n: usize = c[at..].split(": ").nth(1).unwrap().split(' ').next().unwrap().parse().unwrap();
        (String::from_utf8_lossy(&run.stdout).to_string(), n)
    };
    let (out, n) = count(
        &p,
        "fn near(r: f64, side: i64) -> i64 {\n    var n: i64 = 0;\n    let base: i64 = to_i64(r);\n    for d in [-1, 0, 1] {\n        let row: i64 = (base + side) % side;\n        n = n + row * d + d;\n    }\n    return n;\n}\n\nfn main() uses io {\n    print(near(r: 7.0, side: 5));\n}\n",
    );
    assert_eq!((out.as_str(), n), ("0\n", 1));
    let (out, n) = count(
        &p,
        "fn near(r: f64, side: i64) -> i64 {\n    var n: i64 = 0;\n    var at: i64 = to_i64(r);\n    for d in [-1, 0, 1] {\n        at = at + 1;\n        let row: i64 = (at + side) % side;\n        n = n + row * d;\n    }\n    return n;\n}\n\nfn main() uses io {\n    print(near(r: 7.0, side: 5));\n}\n",
    );
    assert_eq!((out.as_str(), n), ("-3\n", 0));
    // The column, read with the inner constant, is shared by the outer copies for each constant.
    let (out, n) = count(
        &p,
        "fn near(r: f64, side: i64) -> i64 {\n    var n: i64 = 0;\n    let base: i64 = to_i64(r);\n    for dr in [-1, 0, 1] {\n        for dc in [-1, 0, 1] {\n            let row: i64 = (base + dr + side) % side;\n            let col: i64 = (base + dc + side) % side;\n            n = n * 3 + row + col;\n        }\n    }\n    return n;\n}\n\nfn main() uses io {\n    print(near(r: 7.0, side: 5));\n}\n",
    );
    assert_eq!(n, 4, "a row for each `dr`, a column shared by them all");
    assert_eq!(out, "23844\n");
}

/// A loop over constants makes no array: three are written out, five are one static array. A
/// search that returns from inside its loop tests its bounds once, before it. What the program
/// prints is what the interpreter gives.
#[test]
fn constant_loops_make_no_array_and_searches_are_cleared() {
    let p = hello_project("constant_loops");
    p.write(
        "src/scan.anv",
        "fn find(xs: [i64], want: i64) -> i64 {\n    for k in 0..xs.len() {\n        if xs[k] == want {\n            return k;\n        }\n    }\n    return -1;\n}\n\nfn spread(x: i64) -> i64 {\n    var n: i64 = 0;\n    for d in [-1, 0, 1] {\n        n = n + (x + d) * d;\n    }\n    for d in [1, 2, 3, 4, 5] {\n        n = n + d;\n    }\n    return n;\n}\n\nfn main() uses io {\n    print(\"{find(xs: [5, 6, 7], want: 7)} {spread(10)}\");\n}\n",
    );
    let run = p.anvil(&["run", "src/scan.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "2 17\n");
    let exe = p.0.join(format!("scan{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/scan.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    assert!(c.contains("/* cleared loops: 1 */"), "{c}");
    let at = c.match_indices("_spread(").map(|(i, _)| i).find(|i| c[*i..].split('\n').next().unwrap().ends_with(") {"));
    let at = at.unwrap_or_else(|| panic!("spread: {c}"));
    let spread = &c[at..at + c[at..].find("\n}\n").unwrap()];
    assert!(!spread.contains("anvil_arr_new(") && spread.contains("anvil_const_"), "{spread}");
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
}

/// A loop whose locals step by one at most once a round is cleared by a test before it, at where
/// they start and as far as the rounds take them: a walk read before and after its step, a
/// count down in a while, a merge from both ends. One whose steps the rounds do not bound (a
/// `continue` that skips the count, two steps a round, a step in a match arm) stays checked.
#[test]
fn locals_stepped_once_a_round_are_cleared() {
    let program = "tests/programs/stepped_loops.anv";
    let v = json_of(&anvil(&["build", program, "--release", "--asm", "--json", "-o", "target/stepped_loops_test.exe"]));
    let c = v["asm"].as_str().unwrap();
    let notes = &c[c.find("/* cleared loops:").unwrap()..c.find("/* sums proved").unwrap()];
    let src = std::fs::read_to_string(root().join(program)).unwrap();
    // The line of each function's loop, and the next function's start.
    let lines = |from: &str, to: &str| {
        let a = src[..src.find(from).unwrap()].lines().count() + 1;
        let b = src[..src.find(to).unwrap()].lines().count();
        a..=b
    };
    let sites_in = |range: std::ops::RangeInclusive<usize>| {
        range.filter(|l| notes.contains(&format!("stepped_loops.anv:{l}:"))).count()
    };
    assert!(sites_in(lines("fn walk(", "fn back(")) == 3, "walk: {notes}");
    assert!(sites_in(lines("fn back(", "fn merged(")) == 2, "back: {notes}");
    assert!(sites_in(lines("fn merged(", "fn shown(")) == 6, "merged: {notes}");
    for (from, to) in [("fn by_sign(", "fn skipping("), ("fn skipping(", "fn twice("), ("fn twice(", "fn main(")] {
        assert_eq!(sites_in(lines(from, to)), 0, "{from}: {notes}");
    }
}

/// Release builds test `x % d == 0` and `!= 0` for a constant `d` with no division (1, -1 and
/// the least i64 left to the remainder), and a loop whose only use of an array is one push a
/// round keeps the array's length as it goes; a round that reads the array, or pushes twice, does
/// not. The C's notes count both, and what the programs print is what the interpreter gives.
#[test]
fn multiples_take_no_division_and_pushes_keep_the_length() {
    let v = json_of(&anvil(&[
        "build",
        "tests/programs/multiples.anv",
        "--release",
        "--asm",
        "--json",
        "-o",
        "target/multiples_test.exe",
    ]));
    let c = v["asm"].as_str().unwrap();
    assert!(
        c.contains("/* multiples tested with no division: 18 */"),
        "{}",
        &c[c.find("/* cleared loops:").unwrap()..][..600]
    );
    let main = &c[c.find("_main(void) {").unwrap()..];
    assert_eq!(main.matches("anv_srem(").count(), 2, "only `% 1` and `% least i64` divide");
    let p = hello_project("kept_lengths");
    p.write(
        "src/k.anv",
        "fn ups(n: i64) -> [i64] {
    var out: [i64] = [];
    for i in 0..n {
        out.push(i);
    }
    return out;
}

fn reads(n: i64) -> [i64] {
    var out: [i64] = [];
    for i in 0..n {
        out.push(out.len() + i);
    }
    return out;
}

fn twice(xs: [i64]) -> [i64] {
    var out: [i64] = [];
    for x in xs {
        out.push(x);
        out.push(x);
    }
    return out;
}

fn main() uses io {
    print(ups(3).len() + reads(3).len() + twice(ups(2)).len());
}
",
    );
    let exe = p.0.join(format!("k{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/k.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    assert!(c.contains("/* pushes keeping the length: 1 */"), "{}", &c[c.find("/* cleared loops:").unwrap()..][..600]);
    let built = Command::new(&exe).output().unwrap();
    assert_eq!(
        String::from_utf8_lossy(&built.stdout),
        "10
"
    );
}

/// A release build leaves out the bounds checks a test against the length already made: a heap's
/// walk down to the lesser child keeps none in its loop, and std.heap's `settle` keeps only those
/// of the climb back up and the stores after the walk.
#[test]
fn tests_against_the_length_leave_out_bounds_checks() {
    // The C function whose definition line names `name`, up to its closing brace.
    fn defined<'a>(c: &'a str, name: &str) -> &'a str {
        let line = c.lines().find(|l| l.contains(name) && l.ends_with(") {")).unwrap();
        let from = c.find(line).unwrap();
        &c[from..from + c[from..].find("\n}\n").unwrap()]
    }
    let v = json_of(&anvil(&[
        "build",
        "tests/programs/short_of_length.anv",
        "--release",
        "--asm",
        "--json",
        "-o",
        "target/short_of_length_test.exe",
    ]));
    let c = v["asm"].as_str().unwrap();
    assert!(
        c.contains("/* bounds checks a test against the length left out: 12 */"),
        "{}",
        &c[c.find("/* cleared loops:").unwrap()..][..900]
    );
    // Only the store under `if last < n` and the last store are checked, once a call.
    let walk = defined(c, "_walk(");
    assert_eq!(walk.matches("anvil_panic_index(").count(), 2, "{walk}");
    let p = hello_project("settled_heap");
    p.write(
        "src/h.anv",
        "import std.heap.{Heap, heap_of};\n\nfn main() uses io {\n    var h: Heap[i64] = heap_of([5, 3, 8, 1, 9, 2]);\n    h = h.remove_least();\n    for x in h.sorted() {\n        print(x);\n    }\n}\n",
    );
    let exe = p.0.join(format!("h{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/h.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    // The climb's read and store, and the two stores after the walk down.
    let settle = defined(c, "_settle_");
    assert_eq!(settle.matches("anvil_panic_index(").count(), 4, "{settle}");
    let built = Command::new(&exe).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&built.stdout), "2\n3\n5\n8\n9\n");
}

/// A grid's place `r * w + c` needs no overflow check once `r` and `c` are known to be inside a
/// grid whose `h * w` was worked out before: by `for` loops over the sides or by tests of a
/// neighbour. What is not known so stays checked (the panic_product_* goldens).
#[test]
fn places_inside_a_product_worked_out_are_not_checked() {
    // The C function whose definition line names `name`, up to its closing brace.
    fn defined<'a>(c: &'a str, name: &str) -> &'a str {
        let line = c.lines().find(|l| l.contains(name) && l.ends_with(") {")).unwrap();
        let from = c.find(line).unwrap();
        &c[from..from + c[from..].find("\n}\n").unwrap()]
    }
    let v = json_of(&anvil(&[
        "build",
        "tests/programs/grid_products.anv",
        "--release",
        "--asm",
        "--json",
        "-o",
        "target/grid_products_test.exe",
    ]));
    let c = v["asm"].as_str().unwrap();
    assert!(
        c.contains("/* operators below a product worked out before: 9 */"),
        "{}",
        &c[c.find("/* cleared loops:").unwrap()..][..900]
    );
    // The whole versions: only `h * w` itself is checked in `last`, and in `walk` the place in the
    // loops is not (its sums are).
    let last = defined(c, "_last_whole(");
    assert_eq!(last.matches("anv_smul(").count(), 1, "{last}");
    assert_eq!(last.matches("anv_sadd(").count(), 0, "{last}");
    // `h * w` and `total * 1000`, and the sum and `+ cells`: not `r * w + c`.
    let walk = defined(c, "_walk_whole(");
    assert_eq!((walk.matches("anv_smul(").count(), walk.matches("anv_sadd(").count()), (2, 2), "{walk}");
    // `side * side`, `total * 100` and `total * 10`, and their sums: not the neighbour's place.
    let around = defined(c, "_around_whole(");
    assert_eq!((around.matches("anv_smul(").count(), around.matches("anv_sadd(").count()), (3, 2), "{around}");
}

/// Tuples of numbers are ordered, and `&&` and `||` whose right side only compares numbers at hand
/// are worked out, with no branch: a sort's comparison of random keys would mispredict half the
/// time. What the program prints is what the interpreter gives.
#[test]
fn number_tuples_and_plain_tests_take_no_branch() {
    let p = hello_project("plain_tests");
    p.write(
        "src/cmp.anv",
        "fn later(a: (f64, f64), b: (f64, f64)) -> bool {\n    return a < b;\n}\n\nfn either(x: f64, y: f64, z: f64) -> bool {\n    return x < y || (x == y && z > 0.0);\n}\n\nfn main() uses io {\n    print(\"{later(a: (1.0, 2.0), b: (1.0, 3.0))} {either(x: 2.0, y: 2.0, z: 1.0)}\");\n}\n",
    );
    let run = p.anvil(&["run", "src/cmp.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "true true\n");
    let exe = p.0.join(format!("cmp{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/cmp.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    for name in ["_later(", "_either("] {
        let at = c.match_indices(name).map(|(i, _)| i).find(|i| c[*i..].split('\n').next().unwrap().ends_with(") {"));
        let at = at.unwrap_or_else(|| panic!("{name}: {c}"));
        let f = &c[at..at + c[at..].find("\n}\n").unwrap()];
        assert!(!f.contains("if ("), "{f}");
    }
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
}

/// A function literal handed to a function that only calls it goes to a copy of that function
/// which calls the literal's code itself, with no call through a pointer, so the C compiler can
/// inline it; a count in a branch adds its condition with no branch; and a loop pushing to `[]`
/// makes its room once, so the array never grows by doubling. What the programs print is what
/// the interpreter gives.
#[test]
fn literals_are_called_where_known_counts_take_no_branch_and_empty_arrays_get_room() {
    let p = hello_project("known_literals");
    p.write(
        "src/pipe.anv",
        "import std.list.{count, map};\n\nfn main() uses io {\n    let k: i64 = 3;\n    let ys: [i64] = map(xs: [1, 2, 3, 4], f: fn(v: i64) -> i64 {\n        return v * k;\n    });\n    print(count(xs: ys, holds: fn(v: i64) -> bool {\n        return v % 2 == 0;\n    }));\n}\n",
    );
    let run = p.anvil(&["run", "src/pipe.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "2\n");
    let exe = p.0.join(format!("pipe{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/pipe.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    // A copy's definition: its name runs on from `name` to the `(`.
    let copy = |name: &str| {
        let at = c.find(name).unwrap_or_else(|| panic!("no copy {name}: {c}"));
        let full = &c[at..at + c[at..].find('(').unwrap()];
        let at = c.find(&format!("{full}(uint64_t a0, uint64_t a1) {{")).unwrap_or_else(|| panic!("{full}: {c}"));
        c[at..at + c[at..].find("\n}\n").unwrap()].to_string()
    };
    let (map, count) = (copy("_std_list_map_i64__i64__with_1f"), copy("_std_list_count_i64__with_1f"));
    for f in [&map, &count] {
        assert!(!f.contains("(*)(") && f.contains("_main_fn_"), "{f}");
    }
    // The count's step is the condition's 1 or 0.
    assert!(count.contains(" ? "), "{count}");
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
    // 100,000 numbers pushed to `[]` in a loop over an array ask for their 800,000 bytes once,
    // not each size doubling reaches on the way to 1,048,576 (and so do the 100,000 before them).
    p.write(
        "src/room.anv",
        "fn main() uses io {\n    var ns: [i64] = [];\n    for i in 0..100000 {\n        ns.push(i);\n    }\n    var xs: [i64] = [];\n    for n in ns {\n        xs.push(n * 2);\n    }\n    print(xs.len());\n}\n",
    );
    let v = p.json(&["measure", "src/room.anv", "--native-only"]);
    let asked = v["programs"][0]["native"]["allocated"].as_u64().unwrap();
    assert!((1600000..1700000).contains(&asked), "{v}");
}

/// Compiled code appends a borrowed piece onto text in place itself, with no reference count and
/// no call while there is room; gives an array the room for every round before a loop that surely
/// pushes once a round (and none before one that can break); and branches on `&&` with no truth
/// value made. What the program prints is what the interpreter gives.
#[test]
fn compiled_code_appends_reserves_and_branches_itself() {
    let p = hello_project("compiled_itself");
    p.write(
        "src/own.anv",
        "fn main() uses io {\n    let parts: [str] = [\"ab\", \"cde\"];\n    var s: str = \"\";\n    for i in 0..20 {\n        s = s + parts[i % 2];\n    }\n    print(s);\n    var xs: [i64] = [];\n    for i in 0..1000 {\n        xs.push(i);\n    }\n    var ys: [i64] = [];\n    for i in 0..1000 {\n        if i == 10 {\n            break;\n        }\n        ys.push(i);\n    }\n    var k: i64 = 0;\n    while k < 50 && xs[k] != 40 {\n        k = k + 1;\n    }\n    print(\"{xs.len()} {ys.len()} {k}\");\n}\n",
    );
    let run = p.anvil(&["run", "src/own.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), format!("{}\n1000 10 40\n", "abcde".repeat(10)));
    let exe = p.0.join(format!("own{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/own.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap();
    let at = c.find("_main(void) {").expect("main");
    let main = &c[at..at + c[at..].find("\n}\n").unwrap()];
    // The append: bytes copied here, the runtime's borrowed append only when out of room.
    assert!(main.contains("memcpy((void *)(uintptr_t)") && main.contains("anvil_str_append_borrowed("), "{main}");
    assert!(!main.contains("anvil_str_append(") && !main.contains("anvil_retain("), "{main}");
    // Room made once, for the loop that cannot break.
    assert_eq!(main.matches("anvil_arr_reserve(").count(), 1, "{main}");
    // `k < 50 && xs[k] != 40` is two jumps: no byte holding the `&&`'s value. The only bytes
    // carried to a block are the kept-length push's test of the room, once each way.
    assert!(c.contains("/* pushes keeping the length: 1 */"), "{c}");
    assert_eq!(main.matches("{ uint8_t t0 = ").count(), 2, "{main}");
    let built = Command::new(&exe).output().unwrap();
    assert_eq!(built.stdout, run.stdout);
    let native = p.0.join(format!("own_native{}", std::env::consts::EXE_SUFFIX));
    p.anvil(&["build", "src/own.anv", "-o", native.to_str().unwrap()]);
    assert_eq!(Command::new(&native).output().unwrap().stdout, run.stdout);
}

/// A local given a number that was a good index when it got it is 0 or more and below a length,
/// at the top of the next round too: a heap's sink keeps no overflow check, nor the neighbours of
/// a place divided by any number of columns. One that may have skipped its index, right of `||`,
/// keeps its checks, inside the `if` and after it. What the program prints is the interpreter's.
#[test]
fn indices_bound_the_locals_given_them() {
    let p = hello_project("index_ranges");
    let src = "fn sink(xs: [i64], at: i64) -> [i64] {
    var ys: [i64] = xs;
    let n: i64 = ys.len();
    let x: i64 = ys[at];
    var i: i64 = at;
    while 2 * i + 1 < n {
        var child: i64 = 2 * i + 1;
        if child + 1 < n && ys[child + 1] < ys[child] {
            child = child + 1;
        }
        if !(ys[child] < x) {
            break;
        }
        ys[i] = ys[child];
        i = child;
    }
    ys[i] = x;
    return ys;
}

fn near(xs: [i64], places: [i64], side: i64) -> i64 {
    var t: i64 = 0;
    for at in places {
        if xs[at] > 0 {
            let r: i64 = at / side;
            let c: i64 = at % side;
            t = t + r - 1 + (c + 1);
        }
    }
    return t;
}

fn skipped(xs: [i64], start: i64) -> i64 {
    var k: i64 = start;
    var t: i64 = 0;
    while t < 3 {
        if k < 0 || xs[k] > 0 {
            t = t + 1;
            k = k + 1;
        }
        k = k * 2;
    }
    return k;
}

fn main() uses io {
    let h: [i64] = sink(xs: [9, 1, 2, 3, 4, 5, 6], at: 0);
    print(\"{h[0]} {h[1]} {h[2]} {near(xs: [1, 2, 3, 4, 5, 6], places: [0, 5, 3], side: -4)} {skipped(xs: [1, 1, 1, 1, 1, 1, 1, 1], start: 0)}\");
}
";
    p.write("src/h.anv", src);
    let run = p.anvil(&["run", "src/h.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "1 3 2 3 14\n");
    let exe = p.0.join(format!("h{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/h.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap().to_string();
    assert_eq!(Command::new(&exe).output().unwrap().stdout, run.stdout);
    let kept: Vec<&str> = c.lines().filter(|l| l.starts_with("/*   `") && l.contains("src/h.anv")).collect();
    // The sum into `t` can overflow (its `c + 1` cannot); nothing of `sink` can; `skipped`'s
    // `k + 1` and `k * 2` can.
    let want = [
        "/*   `+` at src/h.anv:27:17 */",
        "/*   `-` at src/h.anv:27:17 */",
        "/*   `+` at src/h.anv:39:17 */",
        "/*   `*` at src/h.anv:41:13 */",
    ];
    assert_eq!(kept, want, "{c}");
    // A local given something else is no longer a good index; nor, in a loop, is one the loop
    // changes, at the start of the next round. `y * 4` overflows, and the build stops there too.
    for (name, body) in [
        ("after", "    var i: i64 = 0;\n    let t: i64 = xs[i];\n    i = big;\n    let y: i64 = i + 1;\n    return t + y * 4;"),
        (
            "later",
            "    var i: i64 = 0;\n    var t: i64 = xs[i];\n    var n: i64 = 0;\n    while n < 2 {\n        let y: i64 = i + 1;\n        t = t + y * 4;\n        i = big;\n        n = n + 1;\n    }\n    return t;",
        ),
    ] {
        let file = format!("src/{name}.anv");
        p.write(
            &file,
            &format!("fn {name}(xs: [i64], big: i64) -> i64 {{\n{body}\n}}\n\nfn main() uses io {{\n    print({name}(xs: [5], big: 4000000000000000000));\n}}\n"),
        );
        let run = p.anvil(&["run", &file]);
        assert!(String::from_utf8_lossy(&run.stderr).contains("integer overflow in `*`"), "{name}");
        let exe = p.0.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
        p.anvil(&["build", &file, "--release", "-o", exe.to_str().unwrap()]);
        let native = Command::new(&exe).output().unwrap();
        assert_eq!((native.status.code(), native.stderr), (run.status.code(), run.stderr), "{name}");
    }
}

/// A pure function returning a part plus a call of itself, holding only numbers and flags, sums
/// those calls in a loop in a release build; one that prints, holds an array or only sums inside
/// a loop does not. A total that overflows only with the last value panics where the calls as
/// written do.
#[test]
fn calls_of_themselves_are_summed_in_a_loop() {
    let p = hello_project("summed");
    let src = "fn count(n: i64) -> i64 {
    if n == 0 {
        return 0;
    }
    return 1 + count(n - 1);
}

fn said(n: i64) -> i64 uses io {
    if n == 0 {
        return 0;
    }
    print(n);
    return n + said(n - 1);
}

fn held(xs: [i64], n: i64) -> i64 {
    if n == 0 {
        return 0;
    }
    return xs[0] + held(xs: xs, n: n - 1);
}

fn looped(n: i64) -> i64 {
    var k: i64 = 0;
    while k < 1 {
        if n > 0 {
            return 2 + looped(n - 1);
        }
        k = k + 1;
    }
    return 0;
}

fn big(n: i64) -> i64 {
    if n == 0 {
        return 0;
    }
    return n * 1000000000000 + big(n - 1);
}

fn edge(n: i64) -> i64 {
    if n == 0 {
        return 9223372036854775000;
    }
    return n + edge(n - 1);
}

fn main() uses io {
    print(\"{count(5000)} {said(2)} {held(xs: [3], n: 4)} {looped(5)} {big(4000)} {edge(39)}\");
    print(edge(40));
}
";
    p.write("src/s.anv", src);
    let run = p.anvil(&["run", "src/s.anv"]);
    assert_eq!(String::from_utf8_lossy(&run.stdout), "2\n1\n5000 3 12 10 8002000000000000000 9223372036854775780\n");
    // Only the last value takes the sum past the largest `i64`.
    assert!(String::from_utf8_lossy(&run.stderr).contains("integer overflow in `+` at src/s.anv:45:12"), "{run:?}");
    let exe = p.0.join(format!("s{}", std::env::consts::EXE_SUFFIX));
    let v = json_of(&p.anvil(&["build", "src/s.anv", "--release", "--asm", "--json", "-o", exe.to_str().unwrap()]));
    let c = v["asm"].as_str().unwrap().to_string();
    let native = Command::new(&exe).output().unwrap();
    assert_eq!((native.status.code(), &native.stdout, &native.stderr), (run.status.code(), &run.stdout, &run.stderr));
    let at = c.find("/* functions summing calls of themselves in a loop: ").expect("the note");
    let summed: Vec<&str> = c[at..].lines().skip(1).take_while(|l| l.starts_with("/*   `")).collect();
    assert_eq!(summed, ["/*   `count` */", "/*   `big` */", "/*   `edge` */"], "{c}");
    assert!(c.contains("/* functions summing calls of themselves in a loop: 3 */"));
}
