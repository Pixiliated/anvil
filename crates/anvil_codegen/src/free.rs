//! Freestanding builds (`anvil build --release --freestanding`): the release backend's C with a
//! prelude that needs no C library, and the runtime as source, for an embedder (a kernel, firmware,
//! a test harness) to compile and link with its own hooks (runtime/anvil_embed.h).

use crate::{c, compile, link, Compiled, Entry};
use anvil_front::ir::{Program, Ty};
use std::path::{Path, PathBuf};
use std::process::Command;

/// The runtime as an embedder compiles it, the same bytes for every program; the header is
/// written with the build's own settings first (see `header`).
const CORE: &str = include_str!("../runtime/anvil_core.c");
const FREE: &str = include_str!("../runtime/anvil_free.c");
const PLATFORM: &str = include_str!("../runtime/anvil_platform.h");
const EMBED: &str = include_str!("../runtime/anvil_embed.h");
const HW: &str = include_str!("../runtime/anvil_hw.h");
/// The host embedding goldens and fuzzing link a freestanding build with: its hooks on the C
/// library, the hosted build's leak check and virtual clock.
const EMBED_HOST: &str = include_str!("../runtime/anvil_embed_host.c");

/// The runtime functions only anvil_host.c defines, and what a program uses that needs them. A
/// freestanding build has none of them (docs/SPEC.md, "Freestanding builds").
pub const HOST_ONLY: &[(&str, &str)] = &[
    ("anvil_args", "args"),
    ("anvil_env", "env"),
    ("anvil_read_stdin", "stdin"),
    ("anvil_read_line", "stdin"),
    ("anvil_read_file", "files"),
    ("anvil_read_bytes", "files"),
    ("anvil_write_file", "files"),
    ("anvil_file_error", "files"),
    ("anvil_list_dir", "files"),
];

/// The C flags the generated code's meaning depends on (wrapping integers, no type-based alias
/// assumptions, no fused multiply-adds, sqrt with no errno), and those that keep it from needing a
/// C library (no stack protector, which many Linux compilers turn on and which calls the C
/// library's `__stack_chk_fail`), for gcc and clang; and for MSVC, which Anvil's own tests on
/// Windows build with (`/GS-` is MSVC's stack protector).
pub const REQUIRED_FLAGS: &[&str] = &[
    "-ffreestanding",
    "-fwrapv",
    "-fno-strict-aliasing",
    "-ffp-contract=off",
    "-fno-math-errno",
    "-fno-stack-protector",
    "-O2",
];
pub const REQUIRED_FLAGS_MSVC: &[&str] = &["/O2", "/GS-", "/fp:precise"];

/// A program built freestanding.
pub struct Freestanding {
    /// Each file the build writes, by name, in the order an embedder compiles the C ones.
    pub files: Vec<(String, String)>,
    /// The C files that need compiling: the program's, the runtime's and its extern C files'.
    pub c_files: Vec<String>,
    /// The program's extern files of assembly (`.S`, `.s`), under `c/` too: they need a gcc or a
    /// clang, which assemble them with the same command.
    pub asm_files: Vec<String>,
    /// The hooks the embedder must define (anvil_embed.h); anvil_embed_context is not needed
    /// with -DANVIL_ONE_CONTEXT.
    pub hooks: Vec<&'static str>,
    /// Each `export fn`: its name (its C symbol), its parameters' types and its result's, as C
    /// sees them ("i64" or "f64"; no result is None).
    pub exports: Vec<(String, Vec<&'static str>, Option<&'static str>)>,
}

/// Builds `program`'s main freestanding. A program that uses what only a hosted build has is an
/// error naming those features: the checker reports each use as E0807 first
/// (`anvil_front::freestanding_errors`), so this is the backstop, which a test holds to agree.
pub fn freestanding(program: &Program) -> Result<Freestanding, String> {
    let Compiled { code, imports, .. } = compile(program, false, Entry::Freestanding, true, false)?;
    let mut lacking: Vec<&str> =
        HOST_ONLY.iter().filter(|(f, _)| imports.contains(*f)).map(|(_, feature)| *feature).collect();
    lacking.dedup();
    if !lacking.is_empty() {
        return Err(format!(
            "this program cannot be built freestanding: it uses {}, which a freestanding build does not have",
            list(&lacking)
        ));
    }
    let source = String::from_utf8(code).map_err(|e| e.to_string())?;
    let clock = imports.contains("anvil_clock_ns");
    let ports = imports.contains("anvil_port_in") || imports.contains("anvil_port_out");
    let mut files = vec![
        ("program.c".to_string(), c::freestanding(&source)?),
        ("anvil_core.c".to_string(), CORE.to_string()),
        ("anvil_free.c".to_string(), FREE.to_string()),
        ("anvil_platform.h".to_string(), header(clock, ports, anvil_front::ir::uses_floats(program))),
        ("anvil_embed.h".to_string(), EMBED.to_string()),
        ("anvil_hw.h".to_string(), HW.to_string()),
    ];
    let mut c_files: Vec<String> = ["program.c", "anvil_core.c", "anvil_free.c"].map(String::from).to_vec();
    let mut asm_files: Vec<String> = Vec::new();
    // The program's own C files, by their names alone, so none lands outside the directory.
    for f in &program.c_files {
        let base = f.name.rsplit(['/', '\\']).next().unwrap_or(&f.name);
        let name = format!("c/{base}");
        if c_files.contains(&name) || asm_files.contains(&name) {
            return Err(format!(
                "two of the program's C files are named {base}; a freestanding build keeps them side by side"
            ));
        }
        files.push((name.clone(), f.text.clone()));
        if anvil_front::ir::is_assembly(&f.name) {
            asm_files.push(name);
        } else {
            c_files.push(name);
        }
    }
    let mut hooks =
        vec!["anvil_embed_alloc", "anvil_embed_free", "anvil_embed_write", "anvil_embed_halt", "anvil_embed_context"];
    if clock {
        hooks.push("anvil_embed_clock_ns");
    }
    if ports {
        hooks.extend(["anvil_embed_port_in", "anvil_embed_port_out"]);
    }
    let c_type = |t: &Ty| if matches!(t, Ty::F64(_)) { "f64" } else { "i64" };
    let exports = program
        .exported
        .iter()
        .map(|&id| {
            let f = &program.funcs[id];
            let params = f.params.iter().map(|p| c_type(&f.locals[*p].ty)).collect();
            (f.name.clone(), params, (f.ret != Ty::Void).then(|| c_type(&f.ret)))
        })
        .collect();
    Ok(Freestanding { files, c_files, asm_files, hooks, exports })
}

/// anvil_platform.h as this build writes it: the settings first, so the embedder needs no -D of its
/// own; ANVIL_NO_CLOCK leaves out the one function that needs the clock hook, ANVIL_NO_PORTS the two
/// that need the port hooks, ANVIL_NO_FLOATS the runtime's floating point.
fn header(clock: bool, ports: bool, floats: bool) -> String {
    let mut out =
        String::from("/* Written by anvil build --freestanding for this program. */\n#define ANVIL_FREESTANDING 1\n");
    if !clock {
        out.push_str("#define ANVIL_NO_CLOCK 1 /* the program never reads the clock: no clock hook needed */\n");
    }
    if !ports {
        out.push_str("#define ANVIL_NO_PORTS 1 /* the program uses no I/O port: no port hooks needed */\n");
    }
    if !floats {
        out.push_str(
            "#define ANVIL_NO_FLOATS 1 /* the program has no f64: no floating point, so -mgeneral-regs-only builds it */\n",
        );
    }
    out.push('\n');
    out.push_str(PLATFORM);
    out
}

/// How `anvil build --release --freestanding --target TRIPLE` compiles and links a build.
pub struct Target<'a> {
    /// The machine, as clang names it: `x86_64-unknown-none-elf`.
    pub triple: &'a str,
    /// More flags for every file, after the required ones: `-mcmodel=kernel -mno-red-zone`.
    pub cflags: &'a [String],
    /// A linker script: link a final ELF (program.elf) rather than one relocatable object (program.o).
    pub script: Option<&'a Path>,
}

/// What a build for a target made: the linked file, the tools, and the symbols it still needs from
/// outside (in a relocatable object, the hooks and whatever else the embedder defines).
pub struct Linked {
    pub output: PathBuf,
    pub compiler: String,
    pub linker: String,
    pub undefined: Vec<String>,
}

/// Compiles the freestanding build `freestanding` wrote to `dir`, its C and its assembly, for
/// `target` with `CC` (default clang, which takes `--target`; a gcc must build for that machine
/// itself) and the required flags, not position-independent; then links the objects with `LD`
/// (default ld.lld, else ld) into one relocatable object, or with the script into a final ELF.
pub fn compile_and_link(dir: &Path, built: &Freestanding, target: &Target) -> Result<Linked, String> {
    let triple = target.triple;
    let cc = std::env::var("CC").unwrap_or_else(|_| "clang".to_string());
    let version = Command::new(&cc).arg("--version").output().map_err(|e| {
        format!("--target compiles with {cc}, which cannot be run ({e}): install clang, or set CC to a C compiler for {triple}")
    })?;
    let clang = String::from_utf8_lossy(&version.stdout).contains("clang");
    if !clang {
        let machine = Command::new(&cc).arg("-dumpmachine").output().map_err(|e| format!("cannot run {cc}: {e}"))?;
        let host = String::from_utf8_lossy(&machine.stdout).trim().to_string();
        let arch = |t: &str| t.split('-').next().unwrap_or("").to_string();
        if arch(&host) != arch(triple) {
            return Err(format!(
                "{cc} compiles for {host}, not {triple}: use clang (CC=clang), or set CC to a compiler for {triple}"
            ));
        }
    }
    let objects_dir = dir.join("obj");
    std::fs::create_dir_all(&objects_dir).map_err(|e| format!("cannot create {}: {e}", objects_dir.display()))?;
    let mut objects = Vec::new();
    for (i, f) in built.c_files.iter().chain(&built.asm_files).enumerate() {
        let base = f.rsplit('/').next().unwrap_or(f);
        let object = objects_dir.join(format!("{i}_{base}.o"));
        let mut cmd = Command::new(&cc);
        if clang {
            cmd.arg(format!("--target={triple}"));
        }
        cmd.args(REQUIRED_FLAGS).args(["-fno-pic", "-fno-pie"]).args(target.cflags);
        cmd.arg(format!("-I{}", dir.display())).arg("-c").arg(dir.join(f)).arg("-o").arg(&object);
        link::run_compiler(&mut cmd, &cc, f)?;
        objects.push(object);
    }
    let runs = |l: &str| Command::new(l).arg("--version").output().is_ok_and(|o| o.status.success());
    let ld = match std::env::var("LD") {
        Ok(l) => l,
        Err(_) => ["ld.lld", "ld"].into_iter().find(|l| runs(l)).map(String::from).ok_or_else(|| {
            "--target links with ld.lld or ld, and neither can be run: install lld, or set LD".to_string()
        })?,
    };
    let output = dir.join(if target.script.is_some() { "program.elf" } else { "program.o" });
    let mut cmd = Command::new(&ld);
    match target.script {
        Some(script) => cmd.arg("-T").arg(script).args(["-static", "-nostdlib"]),
        None => cmd.arg("-r"),
    };
    cmd.args(&objects).arg("-o").arg(&output);
    link::run_compiler(&mut cmd, &ld, "the link")?;
    let bytes = std::fs::read(&output).map_err(|e| format!("cannot read {}: {e}", output.display()))?;
    let undefined = undefined_symbols(&bytes)?;
    Ok(Linked { output, compiler: cc, linker: ld, undefined })
}

/// The undefined global symbols of a 64-bit little-endian ELF file, sorted: what a relocatable
/// object still needs from what it is linked with.
pub fn undefined_symbols(elf: &[u8]) -> Result<Vec<String>, String> {
    let bad = || "the linked file is not a 64-bit little-endian ELF file".to_string();
    if elf.len() < 64 || &elf[..4] != b"\x7fELF" || elf[4] != 2 || elf[5] != 1 {
        return Err(bad());
    }
    let word = |at: usize, n: usize| -> Result<u64, String> {
        let b = elf.get(at..at + n).ok_or_else(bad)?;
        Ok(b.iter().rev().fold(0u64, |v, x| (v << 8) | *x as u64))
    };
    let (shoff, shentsize, shnum) = (word(0x28, 8)? as usize, word(0x3a, 2)? as usize, word(0x3c, 2)? as usize);
    let mut out = Vec::new();
    for i in 0..shnum {
        let sh = shoff + i * shentsize;
        // SHT_SYMTAB, with its names in the string table its sh_link names.
        if word(sh + 4, 4)? != 2 {
            continue;
        }
        let (off, size, entsize) =
            (word(sh + 0x18, 8)? as usize, word(sh + 0x20, 8)? as usize, word(sh + 0x38, 8)? as usize);
        let strings = word(shoff + word(sh + 0x28, 4)? as usize * shentsize + 0x18, 8)? as usize;
        for k in 1..size / entsize.max(1) {
            let s = off + k * entsize;
            let (name, info, shndx) = (word(s, 4)? as usize, word(s + 4, 1)?, word(s + 6, 2)?);
            // Undefined (section 0), and global or weak.
            if name == 0 || shndx != 0 || !matches!(info >> 4, 1 | 2) {
                continue;
            }
            let from = strings + name;
            let end = elf[from..].iter().position(|b| *b == 0).ok_or_else(bad)?;
            out.push(String::from_utf8_lossy(&elf[from..from + end]).into_owned());
        }
    }
    out.sort();
    out.dedup();
    Ok(out)
}

/// "a", "a and b", "a, b and c".
fn list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Compiles a freestanding build that `freestanding` wrote to `dir` (its `c_files`, with the
/// required flags) and the `embedding`'s C files, which define the hooks and call the entry points
/// and may use the C library, with the platform's C compiler; then links them into `out`. For
/// Anvil's own tests, on the host: an embedder compiles for its own target.
pub fn link_embedded(dir: &Path, c_files: &[String], embedding: &[PathBuf], out: &Path) -> Result<(), String> {
    let windows = cfg!(windows);
    let mut objects = Vec::new();
    let sources = c_files.iter().map(|f| (dir.join(f), true)).chain(embedding.iter().map(|f| (f.clone(), false)));
    for (i, (source, free)) in sources.enumerate() {
        let object = dir.join(if windows { format!("o{i}.obj") } else { format!("o{i}.o") });
        let (mut cmd, name) = link::c_compiler()?;
        if windows {
            cmd.args(["/nologo", "/W0", "/MT"]).args(REQUIRED_FLAGS_MSVC);
            cmd.arg(format!("/I{}", dir.display())).arg("/c").arg(&source).arg(format!("/Fo{}", object.display()));
        } else {
            let flags = if free { REQUIRED_FLAGS } else { &["-O2"][..] };
            cmd.args(flags).arg("-w").arg(format!("-I{}", dir.display())).arg("-c").arg(&source).arg("-o").arg(&object);
        }
        link::run_compiler(&mut cmd, &name, &source.display().to_string())?;
        objects.push(object);
    }
    let (mut cmd, name) = link::c_compiler()?;
    if windows {
        // Deep recursion: as much stack as a hosted build's main thread has.
        cmd.arg("/nologo").args(&objects).arg(format!("/Fe{}", out.display())).args(["/link", "/STACK:67108864"]);
    } else {
        cmd.args(&objects).arg("-o").arg(out);
    }
    link::run_compiler(&mut cmd, &name, "the embedding")
}

/// Builds `program` freestanding into `work` and links it with the host embedding
/// (runtime/anvil_embed_host.c) into the executable `out`: the freestanding runtime, run as a
/// hosted build is, for goldens and fuzzing to hold to the other backends.
pub fn build_exe_freestanding(program: &Program, out: &Path, work: &Path) -> Result<(), String> {
    let built = freestanding(program)?;
    std::fs::create_dir_all(work.join("c")).map_err(|e| format!("cannot create {}: {e}", work.display()))?;
    for (name, text) in built.files.iter().chain([&("anvil_embed_host.c".to_string(), EMBED_HOST.to_string())]) {
        let path = work.join(name);
        std::fs::write(&path, text).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    link_embedded(work, &built.c_files, &[work.join("anvil_embed_host.c")], out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every runtime function the generated code may call is defined by the freestanding runtime or
    /// listed as host-only: a new runtime function cannot be forgotten in anvil_free.c.
    #[test]
    fn every_runtime_function_is_freestanding_or_host_only() {
        for (name, _, _) in crate::RUNTIME {
            // A definition starts its line with the result type: `void anvil_x(` or `AnvStr *anvil_x(`.
            // The hardware intrinsics are anvil_hw.h's, which anvil_core.c includes.
            let defined = [CORE, FREE, HW].iter().any(|src| {
                src.lines().any(|l| {
                    let at_start = !l.starts_with([' ', '#', '/', '*']);
                    at_start && (l.contains(&format!(" {name}(")) || l.contains(&format!(" *{name}(")))
                })
            });
            let host_only = HOST_ONLY.iter().any(|(f, _)| f == name);
            assert!(defined != host_only, "{name}: defined freestanding {defined}, listed as host-only {host_only}");
        }
    }

    /// A C embedding: the hooks on the C library, then calls of the program's exports before main
    /// runs, then main.
    const CALLER: &str = r#"#include <stdio.h>
#include <stdlib.h>
#include "anvil_embed.h"
#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <malloc.h>
#define ALLOC(size, align) _aligned_malloc((size), (align))
#define FREE(block) _aligned_free(block)
#define BINARY() (_setmode(_fileno(stdout), _O_BINARY), _setmode(_fileno(stderr), _O_BINARY))
#else
#define BINARY() 0
static void *ALLOC(size_t size, size_t align) { void *p = NULL; return posix_memalign(&p, align < sizeof(void *) ? sizeof(void *) : align, size) ? NULL : p; }
#define FREE(block) free(block)
#endif

int64_t syscall_entry(int64_t number, int64_t a, int64_t b);
double scale(double x, double by);
void tick(void);

static void *context;
void *anvil_embed_alloc(size_t size, size_t align) { return ALLOC(size, align); }
void anvil_embed_free(void *block, size_t size) { (void)size; FREE(block); }
void anvil_embed_write(int stream, const char *bytes, size_t n) { fwrite(bytes, 1, n, stream ? stderr : stdout); }
void anvil_embed_halt(int code, int normal) { (void)normal; fflush(stdout); exit(code); }
void *anvil_embed_context(void) { return context; }

int main(void) {
    (void)BINARY();
    anvil_init();
    context = ALLOC(anvil_context_size(), 16);
    anvil_context_init(context);
    printf("C: %lld %lld %g\n", (long long)syscall_entry(1, 40, 2), (long long)syscall_entry(7, 0, 0), scale(1.5, 4.0));
    fflush(stdout);
    tick();
    anvil_flush();
    printf("C: %lld live\n", (long long)anvil_live_objects());
    fflush(stdout);
    anvil_run_main();
}
"#;

    /// An export is a C function of its own name, callable before main runs (anvil_init made the
    /// program's data ready); in the interpreter it is an ordinary function.
    #[test]
    fn exports_are_called_from_c_by_their_names() {
        let src = "const ANSWER: i64 = 42;\n\nexport fn syscall_entry(number: i64, a: i64, b: i64) -> i64 {\n    if number == 1 {\n        return a + b;\n    }\n    return 0 - 1;\n}\n\nexport fn scale(x: f64, by: f64) -> f64 {\n    return x * by;\n}\n\nfn double(n: i64) -> i64 {\n    return n * 2;\n}\n\nexport fn tick() uses io {\n    let f: fn(i64) -> i64 = double;\n    print(\"tick {ANSWER} {f(21)}\");\n}\n\nfn main() uses io {\n    print(syscall_entry(number: 1, a: 2, b: 3));\n    tick();\n}\n";
        let source = anvil_front::span::SourceFile::new("k.anv", src.to_string());
        let program = anvil_front::compile(&source).unwrap_or_else(|d| panic!("{d:?}"));
        let built = freestanding(&program).unwrap();
        let exports: Vec<(&str, Vec<&str>, Option<&str>)> =
            built.exports.iter().map(|(n, p, r)| (n.as_str(), p.clone(), *r)).collect();
        assert_eq!(
            exports,
            [
                ("syscall_entry", vec!["i64", "i64", "i64"], Some("i64")),
                ("scale", vec!["f64", "f64"], Some("f64")),
                ("tick", vec![], None),
            ]
        );
        // A named function as a value is data that holds its address, written in by
        // anvil_program_init: an export called before main must find it there.
        let program_c = &built.files[0].1;
        let init = &program_c[program_c.find("void anvil_program_init(void) {").unwrap()..];
        assert!(init[..init.find("\n}").unwrap()].contains("uintptr_t"), "nothing for anvil_program_init to do");
        let dir = std::env::temp_dir().join(format!("anvil_exports_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, text) in &built.files {
            std::fs::write(dir.join(name), text).unwrap();
        }
        std::fs::write(dir.join("caller.c"), CALLER).unwrap();
        let exe = dir.join(format!("caller{}", std::env::consts::EXE_SUFFIX));
        link_embedded(&dir, &built.c_files, &[dir.join("caller.c")], &exe).unwrap_or_else(|e| panic!("{e}"));
        let out = std::process::Command::new(&exe).output().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "C: 42 -1 6\ntick 42 42\nC: 0 live\n5\ntick 42 42\n");
    }

    /// The checker's E0807 (`HostUse`) and the build's backstop (`HOST_ONLY`) name the same
    /// features for every corpus program: neither can miss what the other sees.
    #[test]
    fn the_checker_and_the_build_agree_on_what_each_corpus_program_lacks() {
        use anvil_front::span::SourceFile;
        use std::collections::BTreeSet;
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let load = |name: &str| std::fs::read_to_string(root.join(name)).map_err(|e| e.to_string());
        let mut programs = vec![PathBuf::from("tests/programs")];
        let (mut seen, mut lacking) = (0, 0);
        while let Some(p) = programs.pop() {
            if root.join(&p).is_dir() {
                for e in std::fs::read_dir(root.join(&p)).unwrap() {
                    programs.push(p.join(e.unwrap().file_name()));
                }
                continue;
            }
            let name = p.to_string_lossy().replace('\\', "/");
            if !name.ends_with(".anv") {
                continue;
            }
            let src = SourceFile::new(name.clone(), load(&name).unwrap());
            let Ok(program) = anvil_front::compile_with(&src, &load).1 else { continue };
            if program.main.is_none() {
                continue;
            }
            let checker: BTreeSet<&str> = anvil_front::freestanding_uses(&program).iter().map(|h| h.feature).collect();
            let Compiled { imports, .. } = compile(&program, false, Entry::Freestanding, true, false).unwrap();
            let build: BTreeSet<&str> =
                HOST_ONLY.iter().filter(|(f, _)| imports.contains(*f)).map(|(_, feature)| *feature).collect();
            assert_eq!(checker, build, "{name}: the checker's E0807 and the build disagree");
            seen += 1;
            lacking += !checker.is_empty() as usize;
        }
        assert!(seen > 200 && lacking >= 5, "{seen} programs, {lacking} lacking something");
    }

    /// A freestanding build linked with no C library at all (`-nostdlib -static`) against
    /// tests/freestanding/no_libc_start.c, whose hooks are raw system calls: before the link only
    /// the hooks are undefined, and the program runs, with what it printed, its panic and its exit
    /// code as a hosted build gives them.
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    #[test]
    fn links_with_no_c_library_on_linux_and_runs() {
        use anvil_front::span::SourceFile;
        use std::process::Command;
        const PROGRAMS: &[(&str, &str, &str, i32)] = &[
            (
                "fn apply(f: fn(i64) -> i64, x: i64) -> i64 {\n    return f(f(x));\n}\n\nfn main() uses io, clock {\n    \
                 let add: fn(i64) -> i64 = fn(v: i64) -> i64 {\n        return v + 3;\n    };\n    var xs: [i64] = [];\n    \
                 for i in 0..5 {\n        xs.push(i * i);\n    }\n    let ys: [i64] = xs.parallel_map(add);\n    \
                 let s: str = \"ab\" + \"cd\";\n    let t0: i64 = clock_ns();\n    let t1: i64 = clock_ns();\n    \
                 print(\"{apply(f: add, x: 1)} {xs.len()} {ys[4]} {s} {t1 - t0}\");\n}\n",
                "7 5 19 abcd 1000000\n",
                "",
                0,
            ),
            (
                "fn main() uses io {\n    print(\"before\");\n    let xs: [i64] = [1, 2];\n    let i: i64 = 5;\n    \
                 print(xs[i]);\n}\n",
                "before\n",
                "panic: index 5 out of bounds for length 2 at p.anv:5:11\n",
                101,
            ),
        ];
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let run = |cmd: &mut Command| {
            let out = cmd.output().unwrap_or_else(|e| panic!("cannot run {cmd:?}: {e}"));
            assert!(out.status.success(), "{cmd:?}: {}", String::from_utf8_lossy(&out.stderr));
            out
        };
        for (i, (source, stdout, stderr, code)) in PROGRAMS.iter().enumerate() {
            let program = anvil_front::compile(&SourceFile::new("p.anv", *source)).expect("the program checks");
            let built = freestanding(&program).unwrap();
            let dir = std::env::temp_dir().join(format!("anvil_no_libc_{}_{i}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            for (name, text) in &built.files {
                std::fs::write(dir.join(name), text).unwrap();
            }
            let mut objects = Vec::new();
            for f in &built.c_files {
                let object = dir.join(format!("{f}.o"));
                run(Command::new("cc")
                    .args(REQUIRED_FLAGS)
                    .arg("-w")
                    .arg("-I")
                    .arg(&dir)
                    .arg("-c")
                    .arg(dir.join(f))
                    .arg("-o")
                    .arg(&object));
                objects.push(object);
            }
            // The build's own C, linked together: what is left undefined is what the embedder gives.
            let all = dir.join("all.o");
            run(Command::new("ld").arg("-r").args(&objects).arg("-o").arg(&all));
            let undefined = String::from_utf8(run(Command::new("nm").arg("-u").arg(&all)).stdout).unwrap();
            let names: Vec<&str> = undefined.lines().filter_map(|l| l.split_whitespace().last()).collect();
            assert!(names.iter().all(|n| built.hooks.contains(n)), "undefined beyond the hooks: {names:?}");
            let start = dir.join("start.o");
            run(Command::new("cc")
                .args(REQUIRED_FLAGS)
                .arg("-I")
                .arg(&dir)
                .arg("-c")
                .arg(root.join("tests/freestanding/no_libc_start.c"))
                .arg("-o")
                .arg(&start));
            let exe = dir.join("program");
            run(Command::new("cc").args(["-nostdlib", "-static"]).arg(&all).arg(&start).arg("-o").arg(&exe));
            let out = Command::new(&exe).output().unwrap();
            assert_eq!(String::from_utf8_lossy(&out.stdout), *stdout, "program {i}");
            assert_eq!(String::from_utf8_lossy(&out.stderr), *stderr, "program {i}");
            assert_eq!(out.status.code(), Some(*code), "program {i}");
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn lists_read_as_english() {
        assert_eq!(list(&["files"]), "files");
        assert_eq!(list(&["files", "env"]), "files and env");
        assert_eq!(list(&["args", "env", "files"]), "args, env and files");
    }
}
