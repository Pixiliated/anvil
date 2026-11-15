//! The values a run computed, in order, so two runs of nearly the same program can be told apart:
//! `mutate` runs a test on the original and on a surviving mutant and finds where they first
//! differ, if they ever do. Each `let`, assignment, condition, match and return is kept, by the
//! line it is on, as a hash of the whole value: keeping the value would share it, and change how
//! the run copies.

use crate::Value;
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};

/// A line index for a value computed where no line is known.
pub const NO_LINE: u32 = u32::MAX;

/// What a kept value was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    /// The value a `let` or an assignment gave.
    Value,
    /// A condition of an `if` or a `while`, or the variant a `match` took.
    Condition,
    /// What a `return` returned.
    Return,
    /// The start of a property test's case (its number): its inputs are in `Values::cases`.
    Case(u64),
}

/// One kept value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Seen {
    /// The line it was computed on, an index in `Program::lines`, or `NO_LINE`.
    pub line: u32,
    pub hash: u64,
    pub what: What,
}

/// The values of a run, at most `limit` of them.
#[derive(Debug, Default)]
pub struct Values {
    pub seen: Vec<Seen>,
    pub limit: usize,
    /// Whether values went unkept once `limit` was reached.
    pub full: bool,
    /// The entries to keep as text too, and their text once reached.
    pub shown: BTreeMap<usize, Option<String>>,
    /// Each case's start (its index in `seen`) and its inputs, as a failure shows them.
    pub cases: Vec<(usize, String)>,
}

impl Values {
    /// Keeps at most `limit` values, and the text of the entries in `show`.
    pub fn new(limit: usize, show: &[usize]) -> Values {
        Values { limit, shown: show.iter().map(|k| (*k, None)).collect(), ..Values::default() }
    }

    /// Keeps one value; `text` is asked for only when its entry is to be shown.
    pub fn keep(&mut self, line: u32, v: &Value, what: What, text: impl FnOnce() -> String) {
        if self.seen.len() >= self.limit {
            self.full = true;
            return;
        }
        let mut h = DefaultHasher::new();
        hash_value(v, &mut h);
        let at = self.seen.len();
        self.seen.push(Seen { line, hash: h.finish(), what });
        if let Some(slot) = self.shown.get_mut(&at) {
            *slot = Some(text());
        }
    }

    /// Marks the start of a property test's case.
    pub fn case(&mut self, case: u64, inputs: String) {
        if self.seen.len() >= self.limit {
            self.full = true;
            return;
        }
        self.cases.push((self.seen.len(), inputs));
        self.seen.push(Seen { line: NO_LINE, hash: case, what: What::Case(case) });
    }

    /// The case running at entry `at`, and its inputs: None outside a property test.
    pub fn case_at(&self, at: usize) -> Option<(u64, &str)> {
        let (start, inputs) = self.cases.iter().rev().find(|(start, _)| *start <= at)?;
        let What::Case(case) = self.seen[*start].what else { return None };
        Some((case, inputs.as_str()))
    }
}

/// The whole value: two values with the same hash are, all but surely, the same value. A function
/// hashes alike whatever it is, since nothing compares functions.
fn hash_value(v: &Value, h: &mut DefaultHasher) {
    match v {
        Value::Void => 0u8.hash(h),
        Value::I64(n) => (1u8, n).hash(h),
        Value::F64(f) => (2u8, f.to_bits()).hash(h),
        Value::Bool(b) => (3u8, b).hash(h),
        Value::Str(s) => (4u8, s.as_bytes()).hash(h),
        Value::Bytes(b) => (5u8, b.as_slice()).hash(h),
        Value::Struct(fields) => {
            (6u8, fields.len()).hash(h);
            fields.iter().for_each(|f| hash_value(f, h));
        }
        Value::Array(items) => {
            (7u8, items.len()).hash(h);
            items.iter().for_each(|x| hash_value(x, h));
        }
        Value::Enum(tag, fields) => {
            (8u8, tag, fields.len()).hash(h);
            fields.iter().for_each(|f| hash_value(f, h));
        }
        Value::Map(entries) => {
            (9u8, entries.len()).hash(h);
            for (k, x) in entries.iter() {
                hash_value(k, h);
                hash_value(x, h);
            }
        }
        Value::Fn(_) => 10u8.hash(h),
    }
}
