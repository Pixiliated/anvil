//! Approved program output. `<golden dir>/<file>.out` holds what a program printed, its exit
//! code and any panic. `golden check` runs every project file that has a main and compares: on
//! the interpreter, and with `native` also as an executable, which must free every object it
//! made. Only `golden approve` writes a golden, one file at a time, after a person or agent has
//! looked at the output. When a program differs, its actual output and a line diff are written
//! to `out/golden/<file>.out` and `.diff` (`.native.out` and `.native.diff` for the executable).
//!
//! ```text
//! exit: 101
//! panic: index 3 out of bounds for length 3 at src/main.anv:7:22
//! panic: (each further line of a panic's text says `panic:` too)
//! stderr: a line the program wrote with eprint
//! stderr-bytes: 62 ff 63 (a line of stderr that is not UTF-8, in hex)
//! wrote: out/small.bin (5 bytes, fnv 4a02723deb580229)
//! bytes: 4c 5a 53 31 00                                   |LZS1.|
//! ---
//! everything the program printed, byte for byte
//! ```
//!
//! A program that reads its arguments or stdin is given them by `<golden dir>/<file>.in`, which a
//! person writes; without one it runs with neither. Runs read files under the project root and
//! keep their writes in memory.
//!
//! A program can have more goldens, each a named case: `<file>.<case>.in` gives a run its input
//! and `<file>.<case>.out` holds what it did, so an error path is approved beside the main one.
//! The functions taking a golden's `name` take `<file>` for the first and `<file>.<case>` for a case.
//!
//! ```text
//! arg: --verbose
//! arg: two words
//! env: HOME=/home/ada
//! ---
//! the program's stdin, byte for byte
//! ```

use crate::project::Project;
use anvil_front::ir::{Program, PANIC_EXIT_CODE};
use anvil_front::span::SourceFile;
use anvil_interp::{FuncStats, Recorder};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// What a golden run is given: its arguments and its stdin.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub args: Vec<String>,
    pub stdin: Vec<u8>,
    /// The environment the run sees: nothing else.
    pub env: Vec<(String, String)>,
    /// `steps-at-most: 2 x plain`: the most steps this run may take, as a multiple of another
    /// run's (a case by name, or `main` for the file's own golden run). Round seventeen's routes
    /// were asked that a `via` question cost at most twice a plain one, and nothing kept it.
    pub at_most: Option<(f64, String)>,
}

impl Input {
    pub fn parse(bytes: &[u8]) -> Result<Input, String> {
        let mut args = Vec::new();
        let mut env = Vec::new();
        let mut at_most = None;
        let mut rest = bytes;
        loop {
            // Without a `---` line, the arguments and environment are all there is: no stdin.
            if rest.is_empty() {
                return Ok(Input { args, stdin: Vec::new(), env, at_most });
            }
            let end = rest.iter().position(|&b| b == b'\n').unwrap_or(rest.len());
            let line = std::str::from_utf8(&rest[..end]).map_err(|_| "a line before `---` is not UTF-8")?;
            rest = &rest[(end + 1).min(rest.len())..];
            if line == "---" {
                return Ok(Input { args, stdin: rest.to_vec(), env, at_most });
            }
            if let Some(a) = line.strip_prefix("arg: ") {
                args.push(a.to_string());
            } else if let Some(q) = line.strip_prefix("arg-quoted: ") {
                args.push(unquote(q).map_err(|e| format!("`{line}`: {e}"))?);
            } else if let Some(bound) = line.strip_prefix("steps-at-most: ") {
                let parsed = bound.split_once(" x ").and_then(|(k, run)| {
                    let k: f64 = k.trim().parse().ok().filter(|k: &f64| k.is_finite() && *k > 0.0)?;
                    let run = run.trim();
                    (!run.is_empty() && !run.contains(' ')).then(|| (k, run.to_string()))
                });
                let Some(parsed) = parsed else {
                    return Err(format!(
                        "`{line}` is not `steps-at-most: K x RUN` (K a number above 0, RUN a case or `main`)"
                    ));
                };
                if at_most.replace(parsed).is_some() {
                    return Err("`steps-at-most:` is given twice".to_string());
                }
            } else if let Some(kv) = line.strip_prefix("env: ") {
                let Some((k, v)) = kv.split_once('=').filter(|(k, _)| !k.is_empty()) else {
                    return Err(format!("`{line}` is not `env: NAME=value`"));
                };
                env.push((k.to_string(), v.to_string()));
            } else {
                return Err(format!(
                    "unknown line `{line}`; expected `arg: `, `arg-quoted: `, `env: `, `steps-at-most: ` or `---`"
                ));
            }
        }
    }
}

/// The line an input file gives an argument on: `arg: VALUE` as it is, or `arg-quoted: "..."` when
/// VALUE is empty, has blanks at an end or control characters, which an editor could strip (the
/// space after `arg:` included) or no line could hold (round fifteen's `-p '> '` rested on a
/// trailing space, round seventeen's `--avoid ""` on the space after `arg:`).
pub fn arg_line(a: &str) -> String {
    let blank_end = a.is_empty() || a.starts_with([' ', '\t']) || a.ends_with([' ', '\t']);
    if !blank_end && !a.chars().any(char::is_control) {
        return format!("arg: {a}\n");
    }
    let mut q = String::from("arg-quoted: \"");
    for c in a.chars() {
        match c {
            '"' => q.push_str("\\\""),
            '\\' => q.push_str("\\\\"),
            '\n' => q.push_str("\\n"),
            '\r' => q.push_str("\\r"),
            '\t' => q.push_str("\\t"),
            c if c.is_control() => q.push_str(&format!("\\u{{{:x}}}", c as u32)),
            c => q.push(c),
        }
    }
    q.push_str("\"\n");
    q
}

/// The text of `"..."` with `\"`, `\\`, `\n`, `\r`, `\t` and `\u{HEX}` escapes.
fn unquote(q: &str) -> Result<String, String> {
    let inner = q
        .strip_prefix('"')
        .and_then(|r| r.strip_suffix('"'))
        .filter(|_| q.len() >= 2)
        .ok_or("the value must be in double quotes")?;
    let mut out = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '"' {
            return Err("a `\"` inside must be written `\\\"`".into());
        }
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('"') => out.push('"'),
            Some('\\') => out.push('\\'),
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some('t') => out.push('\t'),
            Some('u') => {
                let rest: String = chars.by_ref().take_while(|&c| c != '}').collect();
                let code = rest
                    .strip_prefix('{')
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .and_then(char::from_u32)
                    .ok_or("`\\u` takes a character's number in hex in braces: `\\u{1b}`")?;
                out.push(code);
            }
            other => {
                return Err(format!(
                    "unknown escape `\\{}`; the escapes are \\\" \\\\ \\n \\r \\t \\u{{HEX}}",
                    other.map_or(String::new(), String::from)
                ))
            }
        }
    }
    Ok(out)
}

/// The files of the golden directory that belong to no project file, each with what is wrong.
/// A wrongly named input is otherwise a program quietly run with none.
pub fn orphans(project: &Project) -> Vec<String> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                walk(&p, out);
            } else {
                out.push(p);
            }
        }
    }
    let dir = project.root.join(&project.golden_dir);
    let mut found = Vec::new();
    walk(&dir, &mut found);
    found.sort();
    let mut out = Vec::new();
    for p in found {
        let Ok(rel) = p.strip_prefix(&dir) else { continue };
        let rel = rel.to_string_lossy().replace('\\', "/");
        let Some((base, kind)) = rel.rsplit_once('.') else { continue };
        if !matches!(kind, "out" | "in" | "usage" | "api") || project.files.iter().any(|f| f == base) {
            continue;
        }
        // A case's input and output: its input names it, so an output without one is not read.
        if let Some(file) = project.files.iter().find(|f| case_of(base, f).is_some()) {
            let has_input = dir.join(format!("{base}.in")).is_file();
            if kind == "in" || (kind == "out" && has_input) {
                continue;
            }
            let shown = format!("{}/{rel}", project.golden_dir);
            out.push(match kind {
                "out" => format!(
                    "{shown} is not read: a case of {file} is named by its input, and there is no {}/{base}.in",
                    project.golden_dir
                ),
                _ => format!("{shown} is not read: a case of {file} has an input and an output only"),
            });
            continue;
        }
        let shown = format!("{}/{rel}", project.golden_dir);
        if let Some(file) = project.files.iter().find(|f| base.starts_with(&format!("{f}."))) {
            let case = &base[file.len() + 1..];
            out.push(format!(
                "{shown} is not read: `{case}` is not a case name for {file}, which is letters, digits, `_` and `-`"
            ));
            continue;
        }
        // The file it was meant for: `main` or `main.anv`, wherever in the project that is.
        let name = base.rsplit('/').next().unwrap_or(base);
        let name = if name.ends_with(".anv") { name.to_string() } else { format!("{name}.anv") };
        let meant = project.files.iter().find(|f| f.rsplit('/').next() == Some(name.as_str()));
        out.push(match meant {
            Some(source) => {
                format!("{shown} is not read: for {source} it would be {}/{source}.{kind}", project.golden_dir)
            }
            None => format!("{shown} is not read: no project file is named {base}"),
        });
    }
    out
}

/// The case a golden name is of `file`: `error` for `src/main.anv.error`; None for the first golden
/// or another file's. A case name is letters, digits, `_` and `-`.
pub fn case_of<'n>(name: &'n str, file: &str) -> Option<&'n str> {
    let case = name.strip_prefix(file)?.strip_prefix('.')?;
    let ok = !case.is_empty() && case.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    ok.then_some(case)
}

/// The names of a file's goldens: the file itself, then a case for each `<file>.<case>.in`, in
/// order of name.
pub fn names(project: &Project, file: &str) -> Vec<String> {
    let mut out = vec![file.to_string()];
    let dir = project.root.join(&project.golden_dir);
    let at = dir.join(file);
    let (Some(parent), Some(base)) = (at.parent(), at.file_name()) else { return out };
    let Ok(entries) = std::fs::read_dir(parent) else { return out };
    let mut cases: Vec<String> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let stem = name.strip_suffix(".in")?;
            let case = case_of(stem, &base.to_string_lossy())?;
            Some(format!("{file}.{case}"))
        })
        .collect();
    cases.sort();
    out.extend(cases);
    out
}

/// Where a program's input lives: `<golden dir>/<file>.in` (`<file>.<case>.in` for a case).
pub fn input_path(project: &Project, file: &str) -> PathBuf {
    project.root.join(&project.golden_dir).join(format!("{file}.in"))
}

/// The program's input, or none when it has no `.in` file.
pub fn read_input(project: &Project, file: &str) -> Result<Input, String> {
    let p = input_path(project, file);
    match std::fs::read(&p) {
        Ok(b) => Input::parse(&b).map_err(|e| format!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Input::default()),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Output {
    pub exit: i32,
    pub panic: Option<String>,
    /// Byte for byte: output that is not UTF-8 is compared as it is.
    pub stdout: Vec<u8>,
    /// What eprint wrote (the panic message is apart), byte for byte: round seventeen's `b\xffc`
    /// and `b\u{fffd}c` were one golden while it was kept as text.
    pub stderr: Vec<u8>,
    /// The files the run wrote (kept in memory), by path.
    pub files: Vec<Written>,
}

/// The most bytes of a written file a golden shows beside its length and hash, to be read when it
/// is approved (round fourteen checked a compressor's 74 bytes against a hash by hand).
pub const SHOWN_BYTES: u64 = 512;

/// A file a run wrote: its path, length and FNV-1a hash, and its bytes when there are few enough to
/// show. Two are the same when path, length and hash are: a native run lists no bytes.
#[derive(Clone, Debug)]
pub struct Written {
    pub path: String,
    pub len: u64,
    pub hash: u64,
    pub bytes: Option<Vec<u8>>,
}

impl PartialEq for Written {
    fn eq(&self, other: &Written) -> bool {
        (&self.path, self.len, self.hash) == (&other.path, other.len, other.hash)
    }
}

impl Written {
    fn of(path: &str, b: &[u8]) -> Written {
        let shown = (b.len() as u64 <= SHOWN_BYTES && !b.is_empty()).then(|| b.to_vec());
        Written { path: path.to_string(), len: b.len() as u64, hash: anvil_front::ir::fnv64(b), bytes: shown }
    }

    fn summary(&self) -> String {
        format!("{} bytes, fnv {:016x}", self.len, self.hash)
    }

    /// The header lines that show the bytes: `text:` lines for text that ends with a newline and
    /// has no control characters but tabs, `bytes:` lines of 16 in hex for anything else.
    fn shown_lines(&self) -> Vec<String> {
        let Some(b) = &self.bytes else { return Vec::new() };
        match std::str::from_utf8(b) {
            Ok(t) if t.ends_with('\n') && !t.chars().any(|c| c.is_control() && c != '\n' && c != '\t') => {
                t[..t.len() - 1].split('\n').map(|l| format!("text: {l}")).collect()
            }
            // Beside the hex, the bytes as ASCII (`.` for the rest), which reading leaves out.
            _ => b
                .chunks(16)
                .map(|c| {
                    let hex = c.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ");
                    let ascii: String =
                        c.iter().map(|&x| if (0x20..0x7f).contains(&x) { x as char } else { '.' }).collect();
                    format!("bytes: {hex:<47}  |{ascii}|")
                })
                .collect(),
        }
    }
}

impl Output {
    /// The golden file: the header, `---`, then the output byte for byte.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut b = self.header().into_bytes();
        b.extend_from_slice(&self.stdout);
        b
    }

    /// The golden as text to read; bytes that are not UTF-8 show as U+FFFD.
    pub fn to_text(&self) -> String {
        String::from_utf8_lossy(&self.to_bytes()).into_owned()
    }

    fn header(&self) -> String {
        let mut s = format!("exit: {}\n", self.exit);
        if let Some(p) = &self.panic {
            for line in p.split('\n') {
                s.push_str(&format!("panic: {line}\n"));
            }
        }
        // Lines as `str::lines` makes them (a CR before each LF dropped); one that is not UTF-8 is
        // given in hex, so no byte is lost.
        let mut lines: Vec<&[u8]> = self.stderr.split(|&b| b == b'\n').collect();
        if lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        for line in lines {
            match std::str::from_utf8(line) {
                Ok(t) => s.push_str(&format!("stderr: {}\n", t.strip_suffix('\r').unwrap_or(t))),
                Err(_) => s.push_str(&format!(
                    "stderr-bytes: {}\n",
                    line.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
                )),
            }
        }
        for w in &self.files {
            s.push_str(&format!("wrote: {} ({})\n", w.path, w.summary()));
            for line in w.shown_lines() {
                s.push_str(&line);
                s.push('\n');
            }
        }
        s.push_str("---\n");
        s
    }

    pub fn parse(bytes: &[u8]) -> Result<Output, String> {
        // The first `---` line ends the header, which is text.
        let at = (0..bytes.len().saturating_sub(3))
            .find(|&i| &bytes[i..i + 4] == b"---\n" && (i == 0 || bytes[i - 1] == b'\n'))
            .ok_or("no `---` line separating the header from the output")?;
        let head = std::str::from_utf8(&bytes[..at]).map_err(|_| "the header before `---` is not UTF-8")?;
        let stdout = &bytes[at + 4..];
        let mut exit = None;
        let mut panic = None;
        let mut stderr: Vec<u8> = Vec::new();
        let mut files: Vec<Written> = Vec::new();
        // Whether each file's bytes are shown as text (`text:`) or not (`bytes:`), once seen.
        let mut forms: Vec<Option<bool>> = Vec::new();
        for line in head.lines() {
            if let Some(v) = line.strip_prefix("exit: ") {
                exit = Some(v.parse().map_err(|_| format!("bad exit code `{v}`"))?);
            } else if let Some(v) = line.strip_prefix("panic: ") {
                panic = Some(match panic {
                    Some(before) => format!("{before}\n{v}"),
                    None => v.to_string(),
                });
            } else if let Some(v) = line.strip_prefix("stderr: ") {
                stderr.extend_from_slice(v.as_bytes());
                stderr.push(b'\n');
            } else if let Some(v) = line.strip_prefix("stderr-bytes: ") {
                for x in v.split_whitespace() {
                    stderr.push(u8::from_str_radix(x, 16).map_err(|_| format!("bad byte `{x}` in `{line}`"))?);
                }
                stderr.push(b'\n');
            } else if let Some(v) = line.strip_prefix("wrote: ") {
                files.push(written_line(v).ok_or_else(|| format!("bad `wrote:` line `{line}`"))?);
                forms.push(None);
            } else if let Some(v) = line.strip_prefix("text:").or_else(|| line.strip_prefix("bytes:")) {
                let text = line.starts_with("text:");
                let (Some(w), Some(form)) = (files.last_mut(), forms.last_mut()) else {
                    return Err(format!(
                        "`{line}` comes before any `wrote:` line; it shows the bytes of the file above it"
                    ));
                };
                if form.is_some_and(|f| f != text) {
                    return Err(format!("the bytes of {} are shown both as `text:` and `bytes:` lines", w.path));
                }
                *form = Some(text);
                let b = w.bytes.get_or_insert_with(Vec::new);
                if text {
                    b.extend_from_slice(v.strip_prefix(' ').unwrap_or(v).as_bytes());
                    b.push(b'\n');
                } else {
                    let hex = v.split_once('|').map_or(v, |(h, _)| h);
                    for x in hex.split_whitespace() {
                        b.push(u8::from_str_radix(x, 16).map_err(|_| format!("bad byte `{x}` in `{line}`"))?);
                    }
                }
            } else {
                return Err(format!(
                    "unknown header line `{line}`; expected `exit:`, `panic:`, `stderr:`, `stderr-bytes:`, `wrote:`, `text:` or \
                     `bytes:`"
                ));
            }
        }
        // What is shown must be what the length and hash name: a hand edit is caught, not trusted.
        for w in &files {
            if let Some(b) = &w.bytes {
                if b.len() as u64 != w.len || anvil_front::ir::fnv64(b) != w.hash {
                    return Err(format!(
                        "the {} byte(s) shown for {} are not the file its length and hash name ({})",
                        b.len(),
                        w.path,
                        w.summary()
                    ));
                }
            }
        }
        Ok(Output { exit: exit.ok_or("no `exit:` line")?, panic, stdout: stdout.to_vec(), stderr, files })
    }

    pub fn to_json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|w| {
                let mut f = json!({ "path": w.path, "bytes": w.len, "fnv": format!("{:016x}", w.hash) });
                if let Some(b) = &w.bytes {
                    f["hex"] = json!(b.iter().map(|x| format!("{x:02x}")).collect::<String>());
                }
                f
            })
            .collect();
        let mut j = json!({
            "exit": self.exit,
            "panic": self.panic,
            "stdout": String::from_utf8_lossy(&self.stdout),
            "stderr": String::from_utf8_lossy(&self.stderr),
            "files": files
        });
        if std::str::from_utf8(&self.stderr).is_err() {
            j["stderr_hex"] = json!(self.stderr.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        // Output that is not UTF-8 is also given exactly.
        if std::str::from_utf8(&self.stdout).is_err() {
            j["stdout_hex"] = json!(self.stdout.iter().map(|b| format!("{b:02x}")).collect::<String>());
        }
        j
    }
}

/// `PATH (N bytes, fnv HASH)` of a `wrote:` line.
fn written_line(v: &str) -> Option<Written> {
    let (path, rest) = v.rsplit_once(" (")?;
    let rest = rest.strip_suffix(')')?;
    let (len, hash) = rest.split_once(" bytes, fnv ")?;
    Some(Written {
        path: path.to_string(),
        len: len.parse().ok()?,
        hash: u64::from_str_radix(hash, 16).ok()?,
        bytes: None,
    })
}

/// What a run wrote, as a golden shows it, from the files kept in memory.
fn files_of<'a>(written: impl Iterator<Item = (&'a String, &'a [u8])>) -> Vec<Written> {
    let mut files: Vec<Written> = written.map(|(p, b)| Written::of(p, b)).collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// How `got` differs from `want`, or None when they are the same.
pub fn difference(want: &Output, got: &Output) -> Option<String> {
    if want.panic != got.panic {
        return Some(match (&want.panic, &got.panic) {
            (Some(w), Some(g)) => format!("panics with `{g}`, approved `{w}`"),
            (None, Some(g)) => format!("panics with `{g}`; the approved run did not panic"),
            (Some(w), None) => format!("does not panic; the approved run panicked with `{w}`"),
            (None, None) => unreachable!(),
        });
    }
    if want.exit != got.exit {
        return Some(format!("exits with {}, approved {}", got.exit, want.exit));
    }
    output_differs(&want.stdout, &got.stdout)
        .or_else(|| {
            (want.stderr != got.stderr).then(|| {
                let (w, g) = (String::from_utf8_lossy(&want.stderr), String::from_utf8_lossy(&got.stderr));
                lines_differ("stderr", &w, &g).unwrap_or_else(|| {
                    "stderr differs in bytes that are not UTF-8 (see its `stderr-bytes:` lines)".into()
                })
            })
        })
        .or_else(|| files_differ(&want.files, &got.files))
}

/// The first file written differently from the approved run: other bytes, or written by only one.
fn files_differ(want: &[Written], got: &[Written]) -> Option<String> {
    for w in want {
        match got.iter().find(|g| g.path == w.path) {
            None => return Some(format!("does not write {}; the approved run wrote it ({})", w.path, w.summary())),
            Some(g) if g != w => {
                return Some(format!("writes {} as {}, approved {}", w.path, w.summary_beside(g), w.summary()))
            }
            Some(_) => {}
        }
    }
    got.iter()
        .find(|g| !want.iter().any(|w| w.path == g.path))
        .map(|g| format!("writes {} ({}), which the approved run did not", g.path, g.summary()))
}

impl Written {
    /// `got`'s length and hash, and where its bytes first differ from these when both are shown.
    fn summary_beside(&self, got: &Written) -> String {
        let mut s = got.summary();
        if let (Some(a), Some(b)) = (&self.bytes, &got.bytes) {
            let i = a.iter().zip(b).position(|(x, y)| x != y).unwrap_or(a.len().min(b.len()));
            let byte = |v: Option<&u8>| v.map_or("nothing".to_string(), |x| format!("0x{x:02x}"));
            s.push_str(&format!(" (byte {i} is {}, approved {})", byte(b.get(i)), byte(a.get(i))));
        }
        s
    }
}

/// How the output differs: by line when both are UTF-8, else at the first byte that differs.
fn output_differs(want: &[u8], got: &[u8]) -> Option<String> {
    if want == got {
        return None;
    }
    if let (Ok(w), Ok(g)) = (std::str::from_utf8(want), std::str::from_utf8(got)) {
        return lines_differ("output", w, g);
    }
    let i = want.iter().zip(got).position(|(a, b)| a != b).unwrap_or(want.len().min(got.len()));
    let line = got[..i].iter().filter(|&&b| b == b'\n').count() + 1;
    let byte = |b: Option<&u8>| b.map_or("nothing".to_string(), |b| format!("0x{b:02x}"));
    Some(format!(
        "output byte {i} (line {line}; the output is not UTF-8, so bytes are compared): printed {}, approved {}",
        byte(got.get(i)),
        byte(want.get(i))
    ))
}

/// The first line where `got` differs from `want`.
fn lines_differ(what: &str, want: &str, got: &str) -> Option<String> {
    if want == got {
        return None;
    }
    let (w, g): (Vec<&str>, Vec<&str>) = (want.split('\n').collect(), got.split('\n').collect());
    for i in 0..w.len().max(g.len()) {
        match (w.get(i), g.get(i)) {
            (Some(a), Some(b)) if a == b => continue,
            (Some(a), Some(b)) => return Some(format!("{what} line {}: printed `{b}`, approved `{a}`", i + 1)),
            (Some(a), None) => return Some(format!("{what} stops before line {}; approved `{a}`", i + 1)),
            (None, Some(b)) => return Some(format!("{what} has an extra line {}: `{b}`", i + 1)),
            (None, None) => unreachable!(),
        }
    }
    None
}

/// What one interpreted run cost: its steps and, per function, calls and steps.
#[derive(Clone, Debug)]
pub struct Counts {
    pub steps: u64,
    /// Bytes allocated and bytes copied, by the interpreter's model.
    pub bytes: u64,
    pub copied: u64,
    pub funcs: Vec<FuncStats>,
    /// Runs of each branch, by BranchId.
    pub branches: Vec<u64>,
}

impl Counts {
    pub fn of(rec: &Recorder) -> Counts {
        Counts {
            steps: rec.steps,
            bytes: rec.bytes,
            copied: rec.copied,
            funcs: rec.funcs.clone(),
            branches: rec.branches.clone(),
        }
    }
}

/// Runs main in the interpreter, given `input`, with files under `root`; Err when the step limit
/// stops it.
pub fn interpret(
    program: Program,
    max_steps: Option<u64>,
    root: &Path,
    input: &Input,
) -> Result<(Output, Counts), String> {
    interpret_reaching(program, max_steps, root, input).map(|(out, counts, _)| (out, counts))
}

/// The lines of statements a run ran (`file:line`), for a program compiled with its lines.
pub(crate) fn lines_run(program: &Program, rec: &Recorder) -> HashSet<String> {
    program.lines.iter().zip(&rec.lines).filter(|(_, n)| n[0] > 0).map(|(at, _)| at.clone()).collect()
}

/// `interpret`, and the lines the run ran.
pub(crate) fn interpret_reaching(
    program: Program,
    max_steps: Option<u64>,
    root: &Path,
    input: &Input,
) -> Result<(Output, Counts, HashSet<String>), String> {
    let mut ffi = crate::c_functions(&program)?;
    let (root, input) = (root.to_path_buf(), input.clone());
    let (outcome, bytes, err, counts, entered) = anvil_interp::run_on_big_stack(move || {
        let mut buf = Vec::new();
        let mut err = Vec::new();
        let mut rec = Recorder::new(&program);
        let mut stdin = std::io::Cursor::new(input.stdin.as_slice());
        let host = crate::checked_host(&mut ffi, &root, &input.args, Some(&mut stdin), &mut err, &input.env);
        let o = anvil_interp::run_main_recorded(&program, &mut buf, max_steps, Some(&mut rec), host);
        let files = files_of(rec.written.iter().map(|(p, b)| (p, b.as_slice())));
        (o, buf, err, (Counts::of(&rec), files), lines_run(&program, &rec))
    });
    let (counts, files) = counts;
    let stdout = bytes;
    let stderr = err;
    match outcome {
        anvil_interp::Outcome::Exit(exit) => Ok((Output { exit, panic: None, stdout, stderr, files }, counts, entered)),
        anvil_interp::Outcome::Panicked(m) => {
            Ok((Output { exit: PANIC_EXIT_CODE, panic: Some(m), stdout, stderr, files }, counts, entered))
        }
        anvil_interp::Outcome::OutOfSteps(n) => Err(anvil_interp::step_limit_message(n)),
    }
}

/// A line diff of two texts: `  ` in both, `- ` only in `want`, `+ ` only in `got`. Long runs of
/// equal lines are cut to two lines of context on each side.
pub fn diff_lines(want: &str, got: &str) -> String {
    let w: Vec<&str> = want.split_inclusive('\n').collect();
    let g: Vec<&str> = got.split_inclusive('\n').collect();
    let mut ops: Vec<(char, &str)> = Vec::new();
    if w.len().saturating_mul(g.len()) > 4_000_000 {
        // Too long for the table below: show both sides whole.
        ops.extend(w.iter().map(|l| ('-', *l)));
        ops.extend(g.iter().map(|l| ('+', *l)));
    } else {
        // lcs[i][j]: longest common subsequence of w[i..] and g[j..].
        let mut lcs = vec![vec![0u32; g.len() + 1]; w.len() + 1];
        for i in (0..w.len()).rev() {
            for j in (0..g.len()).rev() {
                lcs[i][j] = if w[i] == g[j] { lcs[i + 1][j + 1] + 1 } else { lcs[i + 1][j].max(lcs[i][j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < w.len() || j < g.len() {
            if i < w.len() && j < g.len() && w[i] == g[j] {
                ops.push((' ', w[i]));
                i += 1;
                j += 1;
            } else if i < w.len() && (j == g.len() || lcs[i + 1][j] >= lcs[i][j + 1]) {
                // What was approved goes first, then what was printed instead.
                ops.push(('-', w[i]));
                i += 1;
            } else {
                ops.push(('+', g[j]));
                j += 1;
            }
        }
    }
    let changed: Vec<usize> = ops.iter().enumerate().filter(|(_, (k, _))| *k != ' ').map(|(i, _)| i).collect();
    let near = |i: usize| changed.iter().any(|&c| c.abs_diff(i) <= 2);
    let mut out = String::new();
    let mut skipped = false;
    for (i, (kind, line)) in ops.iter().enumerate() {
        if !near(i) {
            skipped = true;
            continue;
        }
        if skipped {
            out.push_str("...\n");
            skipped = false;
        }
        out.push(*kind);
        out.push(' ');
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n(no newline at the end)\n");
        }
    }
    if skipped {
        out.push_str("...\n");
    }
    out
}

fn out_dir(project: &Project) -> PathBuf {
    project.root.join("out").join("golden")
}

/// Writes the actual output and its diff against the golden; returns where, for the message.
fn write_actual(project: &Project, file: &str, suffix: &str, want: &Output, got: &Output) -> String {
    let out = out_dir(project).join(format!("{file}{suffix}.out"));
    let diff = out_dir(project).join(format!("{file}{suffix}.diff"));
    let written = out.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| {
        std::fs::write(&out, got.to_bytes())?;
        std::fs::write(&diff, diff_lines(&want.to_text(), &got.to_text()))
    });
    match written {
        Ok(()) => format!("; actual output in {}, diff in {}", rel(project, &out), rel(project, &diff)),
        Err(e) => format!("; could not write {}: {e}", out.display()),
    }
}

fn rel(project: &Project, p: &Path) -> String {
    p.strip_prefix(&project.root).unwrap_or(p).display().to_string().replace('\\', "/")
}

/// Removes what `write_actual` left for a file, so out/golden never shows a stale failure.
pub fn clear_actual(project: &Project, file: &str) {
    for suffix in [".out", ".diff", ".native.out", ".native.diff", ".release.out", ".release.diff"] {
        let _ = std::fs::remove_file(out_dir(project).join(format!("{file}{suffix}")));
    }
}

/// Builds and runs main natively with the leak check on, given `input`, in `root`; Err for a
/// build failure or a runtime error (a leak or a refcount fault, which are bugs in Anvil, not in
/// the program).
pub fn native(program: &Program, scratch: &Path, name: &str, root: &Path, input: &Input) -> Result<Output, String> {
    native_as(program, scratch, name, root, input, false)
}

/// Like `native`, built by the release backend (through C) when `release`.
pub fn native_as(
    program: &Program,
    scratch: &Path,
    name: &str,
    root: &Path,
    input: &Input,
    release: bool,
) -> Result<Output, String> {
    built_as(program, scratch, name, root, input, if release { Backend::Release } else { Backend::Native })
}

/// The backends a program is built by to run as an executable.
#[derive(Clone, Copy, PartialEq)]
pub enum Backend {
    /// Cranelift's native code.
    Native,
    /// Through C and the platform's optimizing compiler.
    Release,
    /// The release backend's C with the freestanding runtime, linked with the host embedding
    /// (runtime/anvil_embed_host.c). The program must build freestanding (`lacks_freestanding`).
    Freestanding,
}

/// Builds `program` by `backend` in `scratch`, runs it as `native` does, and reads what it did.
pub fn built_as(
    program: &Program,
    scratch: &Path,
    name: &str,
    root: &Path,
    input: &Input,
    backend: Backend,
) -> Result<Output, String> {
    std::fs::create_dir_all(scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
    let exe = scratch.join(format!("{}{}", name.replace(['/', '\\', '.'], "_"), std::env::consts::EXE_SUFFIX));
    let work = scratch.join("work");
    match backend {
        Backend::Native => anvil_codegen::build_exe(program, &exe, &work, false).map(|_| ())?,
        Backend::Release => anvil_codegen::build_exe_release(program, &exe, &work)?,
        Backend::Freestanding => anvil_codegen::build_exe_freestanding(program, &exe, &work)?,
    }
    let args: Vec<&str> = input.args.iter().map(String::as_str).collect();
    let result = run_native(&exe, &args, root, &input.stdin, &input.env);
    let _ = std::fs::remove_file(&exe);
    result
}

/// Runs a built executable as a checked run (the leak check on, the virtual clock, writes kept in
/// memory) in `cwd` with `stdin`, and reads what it did. Err for a runtime error (a leak or
/// refcount fault: a bug in Anvil, not in the program) or odd stderr.
pub(crate) fn run_native(
    exe: &Path,
    args: &[&str],
    cwd: &Path,
    stdin: &[u8],
    env: &[(String, String)],
) -> Result<Output, String> {
    Ok(run_native_charged(exe, args, cwd, stdin, env, false)?.0)
}

/// `run_native`, and with `charge` the seconds of processor time the run was charged, which a busy
/// machine does not inflate as it does the wall clock (round eighteen timed by hand for want of it).
pub(crate) fn run_native_charged(
    exe: &Path,
    args: &[&str],
    cwd: &Path,
    stdin: &[u8],
    env: &[(String, String)],
    charge: bool,
) -> Result<(Output, Option<f64>), String> {
    let exe = std::path::absolute(exe).map_err(|e| format!("cannot find {}: {e}", exe.display()))?;
    // What the run writes is listed here at its end (`wrote:` lines).
    let list = std::env::temp_dir().join(format!("anvil_written_{}_{}", std::process::id(), crate::unique()));
    let _ = std::fs::remove_file(&list);
    // The environment is what the run is given and nothing else, as in the interpreter.
    let mut child = Command::new(&exe)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k, v)))
        .env("ANVIL_CHECK_LEAKS", "1")
        .env("ANVIL_CLOCK", "virtual")
        .env("ANVIL_FS", "memory")
        .env("ANVIL_FS_LIST", &list)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
    // Written from a thread, so a program that prints before it reads cannot block on a full pipe.
    let mut pipe = child.stdin.take().expect("stdin is piped");
    let bytes = stdin.to_vec();
    let writer = std::thread::spawn(move || {
        // A program may exit without reading it all; that is not an error.
        let _ = pipe.write_all(&bytes);
    });
    let (stdout, mut err, exit, charged) = if charge {
        let drain = |mut r: Box<dyn std::io::Read + Send>| {
            std::thread::spawn(move || {
                let mut v = Vec::new();
                let _ = r.read_to_end(&mut v);
                v
            })
        };
        let out = drain(Box::new(child.stdout.take().expect("stdout is piped")));
        let err = drain(Box::new(child.stderr.take().expect("stderr is piped")));
        let (exit, cpu) = crate::compare::wait_charged(&mut child)?;
        let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
        (out, err, exit, Some(cpu))
    } else {
        let out = child.wait_with_output().map_err(|e| format!("cannot run {}: {e}", exe.display()))?;
        (out.stdout, out.stderr, out.status.code().ok_or("the executable was killed")?, None)
    };
    let _ = writer.join();
    const RUNTIME: &[u8] = b"anvil runtime error: ";
    if let Some(at) = err.windows(RUNTIME.len()).position(|w| w == RUNTIME) {
        return Err(format!("runtime error: {}", String::from_utf8_lossy(&err[at + RUNTIME.len()..]).trim_end()));
    }
    // A panic is the last line of stderr; what eprint wrote comes before it, byte for byte.
    let mut panic = None;
    if exit == PANIC_EXIT_CODE {
        let body = err.strip_suffix(b"\n").unwrap_or(&err);
        // A panic's text can run over several lines, and comes last.
        let start = body
            .windows(8)
            .rposition(|w| w == b"\npanic: ")
            .map(|i| i + 1)
            .or(body.starts_with(b"panic: ").then_some(0));
        if let Some(start) = start {
            panic = Some(String::from_utf8_lossy(&body[start + "panic: ".len()..]).into_owned());
            err.truncate(start);
        }
    }
    let listed = std::fs::read_to_string(&list).unwrap_or_default();
    let _ = std::fs::remove_file(&list);
    let mut files = Vec::new();
    for line in listed.lines() {
        let mut parts = line.splitn(3, ' ');
        let (Some(len), Some(hash), Some(path)) = (parts.next(), parts.next(), parts.next()) else {
            return Err(format!("the list of files written has a bad line `{line}`"));
        };
        let len = len.parse().map_err(|_| format!("the list of files written has a bad length in `{line}`"))?;
        let hash = u64::from_str_radix(hash, 16)
            .map_err(|_| format!("the list of files written has a bad hash in `{line}`"))?;
        files.push(Written { path: path.to_string(), len, hash, bytes: None });
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok((Output { exit, panic, stdout, stderr: err, files }, charged))
}

pub fn path(project: &Project, file: &str) -> PathBuf {
    project.root.join(&project.golden_dir).join(format!("{file}.out"))
}

pub fn read(project: &Project, file: &str) -> Result<Option<Output>, String> {
    let p = path(project, file);
    match std::fs::read(&p) {
        // Byte for byte: .gitattributes keeps git from rewriting line endings in goldens.
        Ok(t) => Output::parse(&t).map(Some).map_err(|e| format!("{}: {e}", p.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot read {}: {e}", p.display())),
    }
}

pub fn write(project: &Project, file: &str, out: &Output) -> Result<PathBuf, String> {
    let p = path(project, file);
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    }
    std::fs::write(&p, out.to_bytes()).map_err(|e| format!("cannot write {}: {e}", p.display()))?;
    Ok(p)
}

/// One file's golden result: `status` is ok, no_main, missing, differs, stopped or error, for the
/// first of its goldens that is not ok.
pub struct Checked {
    pub file: String,
    pub status: &'static str,
    pub detail: Option<String>,
    /// The interpreted run of main, when there was one.
    pub counts: Option<Counts>,
    /// The interpreted run of main for each case that matched its golden, by case name.
    pub cases: Vec<(String, Counts)>,
    /// Each golden of the file and how it went: `{case, status, detail}`, main as case "".
    pub each: Vec<Value>,
}

impl Checked {
    /// "skipped" is a program a freestanding build cannot hold (E0807), checked on every other
    /// backend asked for; it is listed, not failed.
    pub fn failed(&self) -> bool {
        !matches!(self.status, "ok" | "no_main" | "skipped")
    }
    pub fn to_json(&self) -> Value {
        let steps = self.counts.as_ref().map(|c| c.steps);
        json!({ "file": self.file, "status": self.status, "detail": self.detail, "steps": steps, "cases": self.each })
    }
}

/// The first `steps-at-most:` bound of a file's goldens that its runs break (true), or that names
/// no run there is (false), with what to say. Steps are the interpreter's, so they are the same on
/// every machine.
fn bounds_broken(project: &Project, file: &str, all: &[String], done: &Checked) -> Option<(bool, String)> {
    let steps_of = |run: &str| -> Option<u64> {
        if run == "main" {
            done.counts.as_ref().map(|c| c.steps)
        } else {
            done.cases.iter().find(|(c, _)| c == run).map(|(_, c)| c.steps)
        }
    };
    for name in all {
        let Ok(Input { at_most: Some((k, other)), .. }) = read_input(project, name) else { continue };
        let me = case_of(name, file).map_or("main".to_string(), |c| format!("case `{c}`"));
        let at = rel(project, &input_path(project, name));
        let Some(theirs) = steps_of(&other) else {
            let cases: Vec<&str> = done.cases.iter().map(|(c, _)| c.as_str()).collect();
            return Some((
                false,
                format!(
                    "{me} ({at}) bounds its steps by `{other}`, which is not a run of {file} that matched its golden \
                     (`main`, or a case: {})",
                    if cases.is_empty() { "none".to_string() } else { cases.join(", ") }
                ),
            ));
        };
        let mine = steps_of(case_of(name, file).unwrap_or("main")).unwrap_or(0);
        if mine as f64 > k * theirs as f64 {
            let them = if other == "main" { "main".to_string() } else { format!("case `{other}`") };
            return Some((
                true,
                format!(
                    "{me} took {mine} steps, more than {k} x the {theirs} of {them} that {at} allows ({:.2}x)",
                    mine as f64 / theirs.max(1) as f64
                ),
            ));
        }
    }
    None
}

/// Checks one compiled project file against its goldens: the first, then each case, all of them,
/// so every one that changed is named and has its output written.
pub fn check_file(
    project: &Project,
    src: &SourceFile,
    program: Program,
    native_too: bool,
    release: bool,
    max_steps: Option<u64>,
) -> Checked {
    check_file_on(project, src, program, native_too, release, false, max_steps)
}

/// `check_file`, and with `freestanding` the freestanding backend too: each program built
/// freestanding and linked with the host embedding, or skipped, naming what it lacks.
pub fn check_file_on(
    project: &Project,
    src: &SourceFile,
    program: Program,
    native_too: bool,
    release: bool,
    freestanding: bool,
    max_steps: Option<u64>,
) -> Checked {
    let file = src.name.clone();
    if program.main.is_none() {
        return Checked { file, status: "no_main", detail: None, counts: None, cases: Vec::new(), each: Vec::new() };
    }
    let all = names(project, &file);
    // Every case without an approved output is named at once, not one per run of verify.
    let unapproved: Vec<&str> =
        all.iter().filter(|n| !path(project, n).is_file()).filter_map(|n| case_of(n, &file)).collect();
    let shown: Vec<String> = unapproved.iter().map(|c| format!("`{c}`")).collect();
    let mut main: Option<Checked> = None;
    let mut matched: Vec<(String, Counts)> = Vec::new();
    // Approved cases that do not match, with their status and detail, in order.
    let mut changed: Vec<(String, &'static str, String)> = Vec::new();
    let mut each: Vec<Value> = Vec::new();
    for name in &all {
        let case = case_of(name, &file);
        if let Some(c) = case.filter(|c| unapproved.contains(c)) {
            each.push(json!({ "case": c, "status": "missing", "detail": null }));
            continue;
        }
        let c = check_golden(project, &file, name, program.clone(), (native_too, release, freestanding), max_steps);
        each.push(json!({ "case": case.unwrap_or(""), "status": c.status, "detail": c.detail }));
        match case {
            None => main = Some(c),
            Some(case) if c.failed() => {
                let at = rel(project, &input_path(project, name));
                changed.push((
                    case.to_string(),
                    c.status,
                    format!("case `{case}` ({at}): {}", c.detail.unwrap_or_default()),
                ));
            }
            Some(case) => matched.push((case.to_string(), c.counts.expect("a matching run was counted"))),
        }
    }
    // Every case without an approved output is run, so what it prints can be read before approving.
    for case in &unapproved {
        let _ = preview(project, &format!("{file}.{case}"), program.clone(), max_steps);
    }
    let mut done = main.expect("every file has a first golden");
    done.cases = matched;
    done.each = each;
    let new_ones = if unapproved.is_empty() {
        String::new()
    } else {
        format!(
            "; and {} case(s) have no approved output yet: {} (what each prints now is in out/golden/{file}.<case>.out)",
            unapproved.len(),
            shown.join(", ")
        )
    };
    let others = |from: usize| -> String {
        let rest: Vec<String> = changed[from..].iter().map(|(c, _, _)| format!("`{c}`")).collect();
        if rest.is_empty() {
            String::new()
        } else {
            format!("; case(s) {} differ too, each with its output and diff in out/golden", rest.join(", "))
        }
    };
    if done.failed() {
        let detail = done.detail.take().unwrap_or_default();
        let detail = if done.status == "missing" && !unapproved.is_empty() {
            // Approving the file approves its cases too, so each is shown before that.
            let (head, _) = detail.split_once("; check what it prints").unwrap_or((&detail, ""));
            format!(
                "{head}; nor have its {} case(s) {}, whose outputs are in out/golden/{file}.<case>.out; check what \
                 each prints, then `anvil golden approve {file}`{}",
                unapproved.len(),
                shown.join(", "),
                others(0)
            )
        } else {
            format!("{detail}{}{new_ones}", others(0))
        };
        done.detail = Some(detail);
        done.cases.clear();
        return done;
    }
    if let Some((_, status, detail)) = changed.first() {
        done.status = status;
        done.detail = Some(format!("{detail}{}{new_ones}", others(1)));
        done.cases.clear();
        return done;
    }
    // Every run matched: each bound one sets on its steps by another's is checked.
    if let Some(broken) = bounds_broken(project, &file, &all, &done) {
        done.status = if broken.0 { "differs" } else { "error" };
        done.detail = Some(broken.1);
        done.cases.clear();
        return done;
    }
    if !unapproved.is_empty() {
        done.status = "missing";
        done.detail = Some(format!(
            "{} case(s) have no approved output: {}; what each prints now is in out/golden/{file}.<case>.out; check \
             it, then `anvil golden approve {file}`",
            unapproved.len(),
            shown.join(", ")
        ));
        done.cases.clear();
    }
    done
}

/// Lines printed now in each output shown for a case not approved yet.
const PREVIEW_LINES: usize = 3;

/// For `golden check`: each case of `file` with no approved output, a line or few of its own, with
/// what it is given and the start of what it prints now (round fourteen read 14 such cases off one
/// 900-character line, then each file by hand).
pub(crate) fn unapproved_lines(project: &Project, file: &str, cases: &[String]) -> String {
    let mut out = String::new();
    for case in cases {
        let name = format!("{file}.{case}");
        let given = match read_input(project, &name) {
            Ok(i) => {
                let args: Vec<String> = i.args.iter().map(|a| format!("`{a}`")).collect();
                let args = if args.is_empty() { "no arguments".to_string() } else { args.join(" ") };
                if i.stdin.is_empty() {
                    args
                } else {
                    format!("{args}, {} byte(s) of stdin", i.stdin.len())
                }
            }
            Err(e) => e,
        };
        out.push_str(&format!(
            "  case `{case}`: {given}
"
        ));
        let now = out_dir(project).join(format!("{name}.out"));
        if let Ok(text) = std::fs::read(&now) {
            let text = String::from_utf8_lossy(&text);
            let lines: Vec<&str> = text.lines().collect();
            for l in lines.iter().take(PREVIEW_LINES) {
                let shown: String = l.chars().take(100).collect();
                out.push_str(&format!(
                    "    | {shown}
"
                ));
            }
            if lines.len() > PREVIEW_LINES {
                out.push_str(&format!(
                    "    | ... {} more line(s) in {}\n",
                    lines.len() - PREVIEW_LINES,
                    rel(project, &now)
                ));
            }
        }
    }
    out
}

/// Runs a golden that has no approved output yet and writes what it prints to out/golden, so it
/// can be read before it is approved; says where, or why it could not.
fn preview(project: &Project, name: &str, program: Program, max_steps: Option<u64>) -> String {
    let input = match read_input(project, name) {
        Ok(i) => i,
        Err(e) => return format!(" ({e})"),
    };
    let got = match interpret(program, max_steps, &project.root, &input) {
        Ok((o, _)) => o,
        Err(m) => return format!(" (running it now stops: {m})"),
    };
    let out = out_dir(project).join(format!("{name}.out"));
    let written =
        out.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::write(&out, got.to_bytes()));
    match written {
        Ok(()) => format!("; what it prints now is in {}", rel(project, &out)),
        Err(e) => format!(" (could not write {}: {e})", out.display()),
    }
}

/// Checks the golden `name` of `file` (the file itself, or one of its cases).
fn check_golden(
    project: &Project,
    file: &str,
    name: &str,
    program: Program,
    (native_too, release, freestanding): (bool, bool, bool),
    max_steps: Option<u64>,
) -> Checked {
    let done = |status, detail: Option<String>| Checked {
        file: file.to_string(),
        status,
        detail,
        counts: None,
        cases: Vec::new(),
        each: Vec::new(),
    };
    let want = match read(project, name) {
        Ok(Some(w)) => w,
        Ok(None) => {
            let now = preview(project, name, program, max_steps);
            return done(
                "missing",
                Some(format!("no approved output{now}; check what it prints, then `anvil golden approve {file}`")),
            );
        }
        Err(e) => return done("error", Some(e)),
    };
    let input = match read_input(project, name) {
        Ok(i) => i,
        Err(e) => return done("error", Some(e)),
    };
    let native_program = (native_too || release || freestanding).then(|| program.clone());
    let (got, counts) = match interpret(program, max_steps, &project.root, &input) {
        Ok(o) => o,
        Err(m) => return done("stopped", Some(m)),
    };
    let with = |status, detail: Option<String>| Checked { counts: Some(counts.clone()), ..done(status, detail) };
    clear_actual(project, name);
    if let Some(d) = difference(&want, &got) {
        let written = write_actual(project, name, "", &want, &got);
        return with("differs", Some(format!("interpreter {d}{written}")));
    }
    if let Some(p) = native_program {
        let mut backends: Vec<(Backend, &str)> = Vec::new();
        if native_too || release {
            backends.push((Backend::Native, "native"));
        }
        if release {
            backends.push((Backend::Release, "release"));
        }
        if freestanding {
            if let Some(lacks) = lacks_freestanding(&p) {
                // Every other backend asked for still runs first.
                for (backend, label) in backends {
                    if let Err(c) = run_backend(project, name, &p, &input, &want, backend, label) {
                        return with(c.0, Some(c.1));
                    }
                }
                return with("skipped", Some(format!("freestanding: {lacks}")));
            }
            backends.push((Backend::Freestanding, "freestanding"));
        }
        for (backend, label) in backends {
            if let Err(c) = run_backend(project, name, &p, &input, &want, backend, label) {
                return with(c.0, Some(c.1));
            }
        }
    }
    with("ok", None)
}

/// What a freestanding build of `program` lacks, as `golden check` and `fuzz` say it when they
/// skip it (E0807 says where); None when it builds freestanding.
pub(crate) fn lacks_freestanding(program: &Program) -> Option<String> {
    // The host embedding compiles with the platform's C compiler, and a program's assembly may be a
    // kernel's: what links assembly is built (`anvil build --release --freestanding`), not run here.
    if program.funcs.iter().any(|f| program.in_assembly(f)) {
        return Some("links assembly, which the host embedding does not run".to_string());
    }
    let used: Vec<&str> = anvil_front::freestanding_uses(program).iter().map(|h| h.feature).collect();
    // In one order, so the same lack always reads the same.
    let features: Vec<&str> = ["args", "env", "stdin", "files"].into_iter().filter(|f| used.contains(f)).collect();
    if features.is_empty() {
        return None;
    }
    let list = match features.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        None => unreachable!(),
    };
    Some(format!("uses {list}, which a freestanding build does not have (E0807)"))
}

/// Builds and runs one golden on `backend` and compares it with what was approved: Err with the
/// status and detail when it differs or cannot run.
fn run_backend(
    project: &Project,
    name: &str,
    p: &Program,
    input: &Input,
    want: &Output,
    backend: Backend,
    label: &str,
) -> Result<(), (&'static str, String)> {
    let scratch = std::env::temp_dir().join(format!("anvil_golden_{}_{}", std::process::id(), crate::unique()));
    let result = built_as(p, &scratch, name, &project.root, input, backend);
    let _ = std::fs::remove_dir_all(&scratch);
    match result {
        Ok(n) => match difference(want, &n) {
            Some(d) => {
                let written = write_actual(project, name, &format!(".{label}"), want, &n);
                Err(("differs", format!("{label} {d}{written}")))
            }
            None => Ok(()),
        },
        Err(e) => Err(("error", format!("{label}: {e}"))),
    }
}
