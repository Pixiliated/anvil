//! Freestanding builds (`anvil build --release --freestanding`): the release backend's C with a
//! prelude that needs no C library, and the runtime as source, for an embedder (a kernel, firmware,
//! a test harness) to compile and link with its own hooks (runtime/anvil_embed.h).

use crate::{c, compile, Compiled, Entry};
use anvil_front::ir::Program;

/// The runtime as an embedder compiles it, the same bytes for every program; the header is
/// written with the build's own settings first (see `header`).
const CORE: &str = include_str!("../runtime/anvil_core.c");
const FREE: &str = include_str!("../runtime/anvil_free.c");
const PLATFORM: &str = include_str!("../runtime/anvil_platform.h");
const EMBED: &str = include_str!("../runtime/anvil_embed.h");

/// The runtime functions only anvil_host.c defines, and what a program uses that needs them. A
/// freestanding build has none of them (docs/SPEC.md, "Freestanding builds").
pub const HOST_ONLY: &[(&str, &str)] = &[
    ("anvil_str_from_f64", "floats as text"),
    ("anvil_print_f64", "floats as text"),
    ("anvil_f64_fixed", "floats as text"),
    ("anvil_str_parse_f64", "floats as text"),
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
/// assumptions, no fused multiply-adds, sqrt with no errno), for gcc and clang; and for MSVC,
/// which Anvil's own tests on Windows build with.
pub const REQUIRED_FLAGS: &[&str] =
    &["-ffreestanding", "-fwrapv", "-fno-strict-aliasing", "-ffp-contract=off", "-fno-math-errno", "-O2"];
pub const REQUIRED_FLAGS_MSVC: &[&str] = &["/O2", "/GS-", "/fp:precise"];

/// A program built freestanding.
pub struct Freestanding {
    /// Each file the build writes, by name, in the order an embedder compiles the C ones.
    pub files: Vec<(String, String)>,
    /// The C files that need compiling: the program's, the runtime's and its extern C files'.
    pub c_files: Vec<String>,
    /// The hooks the embedder must define (anvil_embed.h); anvil_embed_context is not needed
    /// with -DANVIL_ONE_CONTEXT.
    pub hooks: Vec<&'static str>,
}

/// Builds `program`'s main freestanding. A program that uses what only a hosted build has is an
/// error naming those features.
pub fn freestanding(program: &Program) -> Result<Freestanding, String> {
    let Compiled { code, imports, .. } = compile(program, false, Entry::Main, true, false)?;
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
    let mut files = vec![
        ("program.c".to_string(), c::freestanding(&source)?),
        ("anvil_core.c".to_string(), CORE.to_string()),
        ("anvil_free.c".to_string(), FREE.to_string()),
        ("anvil_platform.h".to_string(), header(clock)),
        ("anvil_embed.h".to_string(), EMBED.to_string()),
    ];
    let mut c_files: Vec<String> = ["program.c", "anvil_core.c", "anvil_free.c"].map(String::from).to_vec();
    // The program's own C files, by their names alone, so none lands outside the directory.
    for f in &program.c_files {
        let base = f.name.rsplit(['/', '\\']).next().unwrap_or(&f.name);
        let name = format!("c/{base}");
        if c_files.contains(&name) {
            return Err(format!("two of the program's C files are named {base}; a freestanding build keeps them side by side"));
        }
        files.push((name.clone(), f.text.clone()));
        c_files.push(name);
    }
    let mut hooks = vec!["anvil_embed_alloc", "anvil_embed_free", "anvil_embed_write", "anvil_embed_halt", "anvil_embed_context"];
    if clock {
        hooks.push("anvil_embed_clock_ns");
    }
    Ok(Freestanding { files, c_files, hooks })
}

/// anvil_platform.h as this build writes it: the settings first, so the embedder needs no -D of its
/// own; ANVIL_NO_CLOCK leaves out the one function that needs the clock hook.
fn header(clock: bool) -> String {
    let mut out = String::from("/* Written by anvil build --freestanding for this program. */\n#define ANVIL_FREESTANDING 1\n");
    if !clock {
        out.push_str("#define ANVIL_NO_CLOCK 1 /* the program never reads the clock: no clock hook needed */\n");
    }
    out.push('\n');
    out.push_str(PLATFORM);
    out
}

/// "a", "a and b", "a, b and c".
fn list(items: &[&str]) -> String {
    match items {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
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
            let defined = [CORE, FREE].iter().any(|src| {
                src.lines().any(|l| {
                    let at_start = !l.starts_with([' ', '#', '/', '*']);
                    at_start && (l.contains(&format!(" {name}(")) || l.contains(&format!(" *{name}(")))
                })
            });
            let host_only = HOST_ONLY.iter().any(|(f, _)| f == name);
            assert!(defined != host_only, "{name}: defined freestanding {defined}, listed as host-only {host_only}");
        }
    }

    #[test]
    fn lists_read_as_english() {
        assert_eq!(list(&["files"]), "files");
        assert_eq!(list(&["files", "env"]), "files and env");
        assert_eq!(list(&["args", "env", "files"]), "args, env and files");
    }
}
