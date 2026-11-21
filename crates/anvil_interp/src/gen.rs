//! Inputs for property tests (`test "name" for all xs: [i64] { ... }`): values of any concrete
//! type, from a seeded generator, so the same test sees the same cases on every run; and
//! smaller versions of a failing input, so a failure is reported with a small counterexample.
//!
//! A struct or enum with a `sample fn` is not made up field by field: its sample fn is called on
//! generated arguments, so every value is one the program can make. What is generated is then a
//! recipe (`Gen`), shrunk by shrinking those arguments, and made into a value by `realize`.

use crate::{key_order, Fields, Value};
use anvil_front::ir::{FuncId, Program, Ty, TyDisplay, OPTION_NONE};
use std::rc::Rc;

/// A generated value, or how to make one. Everything without a sample fn in it is `Plain`, generated
/// and shrunk exactly as before sample fns existed.
#[derive(Clone, Debug, PartialEq)]
pub enum Gen {
    Plain(Value),
    Array(Vec<Gen>),
    /// Entries in key order; keys are i64, str, bytes or tuples of them, which no sample fn makes.
    Map(Vec<(Value, Gen)>),
    Struct(Vec<Gen>),
    Enum(usize, Vec<Gen>),
    /// What sample fn `FuncId` returns for these arguments.
    Made(FuncId, Vec<Gen>),
    /// A value of this type (shown) whose sample fns need one to make one.
    Endless(String),
}

/// The sample fns that make values of `ty`, in the order they are declared.
pub fn samplers(ty: &Ty, program: &Program) -> Vec<FuncId> {
    (0..program.funcs.len()).filter(|f| program.funcs[*f].sample && program.funcs[*f].ret == *ty).collect()
}

/// Whether a value of `ty` can hold one that a sample fn makes.
fn needs_making(ty: &Ty, program: &Program, seen: &mut Vec<Ty>) -> bool {
    match ty {
        Ty::Array(e) => needs_making(e, program, seen),
        Ty::Map(_, v) => needs_making(v, program, seen),
        Ty::Struct(_) | Ty::Enum(_) if seen.contains(ty) => false,
        Ty::Struct(id) => {
            seen.push(ty.clone());
            !samplers(ty, program).is_empty()
                || program.structs[*id].fields.iter().any(|(_, t)| needs_making(t, program, seen))
        }
        Ty::Enum(id) => {
            seen.push(ty.clone());
            !samplers(ty, program).is_empty()
                || program.enums[*id]
                    .variants
                    .iter()
                    .flat_map(|v| &v.fields)
                    .any(|(_, t)| needs_making(t, program, seen))
        }
        _ => false,
    }
}

/// Makes the value of a sample fn's call: the function and its arguments, made first.
pub type Make<'a> = dyn FnMut(FuncId, &[Value]) -> Result<Value, String> + 'a;

/// The value a recipe makes, calling `make` for each sample fn's value, innermost first. An error
/// says what could not be made.
pub fn realize(g: &Gen, make: &mut Make) -> Result<Value, String> {
    fn all(gs: &[Gen], make: &mut Make) -> Result<Vec<Value>, String> {
        gs.iter().map(|g| realize(g, make)).collect()
    }
    Ok(match g {
        Gen::Plain(v) => v.clone(),
        Gen::Array(items) => Value::Array(Rc::new(all(items, make)?)),
        Gen::Map(entries) => {
            let mut out = Vec::new();
            for (k, v) in entries {
                out.push((k.clone(), realize(v, make)?));
            }
            Value::Map(Rc::new(out))
        }
        Gen::Struct(fields) => Value::Struct(all(fields, make)?.into()),
        Gen::Enum(tag, fields) => Value::Enum(*tag, all(fields, make)?.into()),
        Gen::Made(f, args) => {
            let args = all(args, make)?;
            make(*f, &args)?
        }
        Gen::Endless(shown) => {
            return Err(format!(
                "no {shown} can be made: making one needs a {shown}, through the sample fns' parameters"
            ));
        }
    })
}

/// SplitMix64: small, fast and the same everywhere.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// Uniform in 0..n (n > 0).
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    fn chance(&mut self, one_in: u64) -> bool {
        self.below(one_in) == 0
    }
}

/// The seed of a property test: its name hashed (FNV-1a), mixed with the run's seed.
pub fn test_seed(name: &str, run_seed: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes() {
        h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    h ^ run_seed.wrapping_mul(0x9e37_79b9_7f4a_7c15)
}

/// Makes generated arguments more likely to meet requires like `0 <= i && i < xs.len()`: each
/// integer among them becomes small and not negative, below the length of the longest array or
/// text among them if there is one. Integers inside structs become small too.
/// What a sample fn makes is left as it is: its arguments are its own.
pub fn fit_numbers(inputs: &mut [Gen]) {
    fn length(g: &Gen) -> Option<i64> {
        match g {
            Gen::Plain(Value::Array(a)) => Some(a.len() as i64),
            Gen::Plain(Value::Str(s)) => Some(s.len() as i64),
            Gen::Plain(Value::Bytes(b)) => Some(b.len() as i64),
            Gen::Array(a) => Some(a.len() as i64),
            _ => None,
        }
    }
    fn fit(v: &mut Value, limit: i64) {
        match v {
            Value::I64(n) => *n = n.rem_euclid(limit),
            Value::Struct(fields) => fields.make_mut().iter_mut().for_each(|f| fit(f, 8)),
            _ => {}
        }
    }
    fn fit_gen(g: &mut Gen, limit: i64) {
        match g {
            Gen::Plain(v) => fit(v, limit),
            Gen::Struct(fields) => fields.iter_mut().for_each(|f| fit_gen(f, 8)),
            _ => {}
        }
    }
    let limit = inputs.iter().filter_map(length).max().filter(|n| *n > 0).unwrap_or(8);
    inputs.iter_mut().for_each(|g| fit_gen(g, limit));
}

/// Makes generated arguments more likely to meet requires like `keys.len() == items.len()`: the
/// arrays among the arguments, and among each struct's fields, are cut to the shortest of them.
pub fn fit_lengths(inputs: &mut [Gen]) {
    fn level_values<'v>(values: impl Iterator<Item = &'v mut Value>) {
        let mut arrays = Vec::new();
        for v in values {
            match v {
                Value::Array(a) => arrays.push(a),
                Value::Struct(fields) => level_values(fields.make_mut().iter_mut()),
                _ => {}
            }
        }
        if let Some(shortest) = arrays.iter().map(|a| a.len()).min() {
            for a in arrays {
                Rc::make_mut(a).truncate(shortest);
            }
        }
    }
    fn level<'g>(gens: impl Iterator<Item = &'g mut Gen>) {
        let (mut plain, mut made) = (Vec::new(), Vec::new());
        for g in gens {
            match g {
                Gen::Plain(Value::Array(a)) => plain.push(a),
                Gen::Plain(Value::Struct(fields)) => level_values(fields.make_mut().iter_mut()),
                Gen::Array(items) => made.push(items),
                Gen::Struct(fields) => level(fields.iter_mut()),
                _ => {}
            }
        }
        if let Some(n) = plain.iter().map(|a| a.len()).chain(made.iter().map(|a| a.len())).min() {
            plain.into_iter().for_each(|a| Rc::make_mut(a).truncate(n));
            made.into_iter().for_each(|a| a.truncate(n));
        }
    }
    level(inputs.iter_mut());
}

/// The integers generated more often than the rest, where arithmetic goes wrong.
pub const EDGE_INTS: &[i64] = &[0, 1, -1, 2, i64::MAX, i64::MIN];
/// Characters of generated text: mostly ASCII, some that take two or three bytes.
const CHARS: &[char] = &['a', 'b', 'c', 'x', 'y', 'z', 'A', 'Z', '0', '9', ' ', ',', '.', '-', 'é', '漢'];

/// A value of `ty`, or the recipe for one. `size` bounds lengths and magnitudes; nested values get
/// half, so recursive types (which nest through arrays) end. Arrays have at most 8 items and maps
/// 6, which keeps property tests quick. A sample fn's arguments get the whole size, since they
/// stand for the whole value it makes.
pub fn generate(ty: &Ty, program: &Program, rng: &mut Rng, size: u64) -> Gen {
    generate_with(ty, program, rng, size, false)
}

/// `generate`, or with `wide`, arrays and maps as long as `size` allows: what measuring how a
/// function's work grows needs.
pub fn generate_with(ty: &Ty, program: &Program, rng: &mut Rng, size: u64, wide: bool) -> Gen {
    recipe(ty, program, rng, size, wide, &mut Vec::new())
}

/// `making` holds the types whose sample fns are being given arguments, innermost last.
fn recipe(ty: &Ty, program: &Program, rng: &mut Rng, size: u64, wide: bool, making: &mut Vec<Ty>) -> Gen {
    if !needs_making(ty, program, &mut Vec::new()) {
        return Gen::Plain(value(ty, program, rng, size, wide));
    }
    let mut go = |ty: &Ty, rng: &mut Rng, size: u64| recipe(ty, program, rng, size, wide, making);
    match ty {
        Ty::Array(elem) => {
            let n = rng.below(if wide { size } else { size.min(8) } + 1);
            Gen::Array((0..n).map(|_| go(elem, rng, size / 2)).collect())
        }
        Ty::Map(k, v) => {
            let n = rng.below(if wide { size } else { size.min(6) } + 1);
            let mut entries: Vec<(Value, Gen)> = Vec::new();
            for _ in 0..n {
                let key = value(k, program, rng, size, wide);
                let made = go(v, rng, size / 2);
                match entries.binary_search_by(|(e, _)| key_order(e, &key)) {
                    Ok(at) => entries[at].1 = made,
                    Err(at) => entries.insert(at, (key, made)),
                }
            }
            Gen::Map(entries)
        }
        Ty::Struct(_) | Ty::Enum(_) if !samplers(ty, program).is_empty() => {
            if making.contains(ty) {
                return Gen::Endless(TyDisplay { ty, structs: &program.structs, enums: &program.enums }.to_string());
            }
            let makers = samplers(ty, program);
            let f = makers[rng.below(makers.len() as u64) as usize];
            let def = &program.funcs[f];
            making.push(ty.clone());
            let args =
                def.params.iter().map(|p| recipe(&def.locals[*p].ty, program, rng, size, wide, making)).collect();
            making.pop();
            Gen::Made(f, args)
        }
        Ty::Struct(id) => Gen::Struct(
            program.structs[*id].fields.iter().map(|(_, t)| go(t, rng, if wide { size } else { size / 2 })).collect(),
        ),
        Ty::Enum(id) => {
            let variants = &program.enums[*id].variants;
            let tag = rng.below(variants.len() as u64) as usize;
            Gen::Enum(tag, variants[tag].fields.iter().map(|(_, t)| go(t, rng, size / 2)).collect())
        }
        _ => unreachable!("{ty:?} holds nothing a sample fn makes"),
    }
}

/// A value of `ty` made up as it comes, for types without a sample fn in them.
fn value(ty: &Ty, program: &Program, rng: &mut Rng, size: u64, wide: bool) -> Value {
    let generate = |ty: &Ty, rng: &mut Rng, size: u64| value(ty, program, rng, size, wide);
    match ty {
        Ty::I64 => {
            if rng.chance(8) {
                Value::I64(EDGE_INTS[rng.below(EDGE_INTS.len() as u64) as usize])
            } else {
                let span = 10 * size.max(1);
                Value::I64(rng.below(2 * span + 1) as i64 - span as i64)
            }
        }
        // Finite floats in quarters, so counterexamples print briefly.
        Ty::F64(_) => {
            if rng.chance(8) {
                Value::F64([0.0, -0.0, 1.0, -1.0][rng.below(4) as usize])
            } else {
                let span = 4 * size.max(1) as i64;
                Value::F64((rng.below(2 * span as u64 + 1) as i64 - span) as f64 / 4.0)
            }
        }
        Ty::Bool => Value::Bool(rng.chance(2)),
        Ty::Str => {
            let n = rng.below(size + 1);
            let s: String = (0..n).map(|_| CHARS[rng.below(CHARS.len() as u64) as usize]).collect();
            Value::Str(s.into())
        }
        // Mostly small values, sometimes the extremes.
        Ty::Bytes => {
            let n = rng.below(size + 1);
            let b: Vec<u8> = (0..n)
                .map(|_| if rng.chance(4) { [0, 255][rng.below(2) as usize] } else { rng.below(64) as u8 })
                .collect();
            Value::Bytes(b.into())
        }
        Ty::Array(elem) => {
            let n = rng.below(if wide { size } else { size.min(8) } + 1);
            Value::Array(Rc::new((0..n).map(|_| generate(elem, rng, size / 2)).collect()))
        }
        Ty::Map(k, v) => {
            let n = rng.below(if wide { size } else { size.min(6) } + 1);
            let mut entries: Vec<(Value, Value)> = Vec::new();
            for _ in 0..n {
                let key = generate(k, rng, size);
                let value = generate(v, rng, size / 2);
                match crate::find_key(&entries, &key) {
                    Ok(at) => entries[at].1 = value,
                    Err(at) => entries.insert(at, (key, value)),
                }
            }
            Value::Map(Rc::new(entries))
        }
        // Wide, a struct's arrays grow as a parameter's would: recursion still goes through arrays.
        Ty::Struct(id) => Value::Struct(
            program.structs[*id]
                .fields
                .iter()
                .map(|(_, t)| generate(t, rng, if wide { size } else { size / 2 }))
                .collect(),
        ),
        Ty::Enum(id) => {
            let variants = &program.enums[*id].variants;
            let tag = rng.below(variants.len() as u64) as usize;
            Value::Enum(tag, variants[tag].fields.iter().map(|(_, t)| generate(t, rng, size / 2)).collect())
        }
        // The checker refuses property tests over functions (E0414).
        Ty::Void | Ty::Fn(_) | Ty::Param(_) | Ty::Error => unreachable!("no generated values of {ty:?}"),
    }
}

/// Smaller versions of recipe `g`, most promising first. Each is strictly simpler, so shrinking
/// ends. What a sample fn makes shrinks by its arguments, so it stays a value the program makes.
pub fn shrink(g: &Gen, ty: &Ty, program: &Program) -> Vec<Gen> {
    let each = |items: &[Gen], at: usize, ty: &Ty, wrap: &dyn Fn(Vec<Gen>) -> Gen, out: &mut Vec<Gen>| {
        for smaller in shrink(&items[at], ty, program) {
            let mut changed = items.to_vec();
            changed[at] = smaller;
            out.push(wrap(changed));
        }
    };
    let mut out = Vec::new();
    match (g, ty) {
        (Gen::Plain(v), _) => return shrink_value(v, ty, program).into_iter().map(Gen::Plain).collect(),
        (Gen::Made(f, args), _) => {
            let def = &program.funcs[*f];
            for i in 0..args.len() {
                each(args, i, &def.locals[def.params[i]].ty, &|a| Gen::Made(*f, a), &mut out);
            }
        }
        (Gen::Array(items), Ty::Array(elem)) if !items.is_empty() => {
            out.push(Gen::Array(Vec::new()));
            if items.len() > 1 {
                out.push(Gen::Array(items[..items.len() / 2].to_vec()));
            }
            for i in 0..items.len() {
                let mut fewer = items.clone();
                fewer.remove(i);
                out.push(Gen::Array(fewer));
            }
            for i in 0..items.len() {
                each(items, i, elem, &Gen::Array, &mut out);
            }
        }
        (Gen::Map(entries), Ty::Map(_, vt)) if !entries.is_empty() => {
            out.push(Gen::Map(Vec::new()));
            for i in 0..entries.len() {
                let mut fewer = entries.clone();
                fewer.remove(i);
                out.push(Gen::Map(fewer));
            }
            for i in 0..entries.len() {
                for smaller in shrink(&entries[i].1, vt, program) {
                    let mut changed = entries.clone();
                    changed[i].1 = smaller;
                    out.push(Gen::Map(changed));
                }
            }
        }
        (Gen::Struct(fields), Ty::Struct(id)) => {
            let types = &program.structs[*id].fields;
            for (i, (_, t)) in types.iter().enumerate().take(fields.len()) {
                each(fields, i, t, &Gen::Struct, &mut out);
            }
        }
        (Gen::Enum(tag, fields), Ty::Enum(id)) => {
            let def = &program.enums[*id];
            let is_option = def.name.starts_with("Option[");
            if is_option && *tag != OPTION_NONE {
                out.push(Gen::Enum(OPTION_NONE, Vec::new()));
            }
            for (k, v) in def.variants.iter().enumerate().take(*tag) {
                if v.fields.is_empty() && !(is_option && k == OPTION_NONE) {
                    out.push(Gen::Enum(k, Vec::new()));
                }
            }
            let types = &def.variants[*tag].fields;
            for (i, (_, t)) in types.iter().enumerate().take(fields.len()) {
                each(fields, i, t, &|f| Gen::Enum(*tag, f), &mut out);
            }
        }
        _ => {}
    }
    out
}

/// Smaller versions of `v`, most promising first. Each is strictly simpler, so shrinking ends.
fn shrink_value(v: &Value, ty: &Ty, program: &Program) -> Vec<Value> {
    let mut out = Vec::new();
    match (v, ty) {
        (Value::I64(x), _) => {
            for c in [0, x / 2, x - x.signum()] {
                if c != *x && c.unsigned_abs() < x.unsigned_abs() && !out.contains(&Value::I64(c)) {
                    out.push(Value::I64(c));
                }
            }
        }
        (Value::F64(x), _) => {
            for c in [0.0, x.trunc(), x / 2.0] {
                if c.abs() < x.abs() && !out.contains(&Value::F64(c)) {
                    out.push(Value::F64(c));
                }
            }
        }
        (Value::Bool(true), _) => out.push(Value::Bool(false)),
        (Value::Str(s), _) if !s.is_empty() => {
            let chars: Vec<char> = s.chars().collect();
            out.push(Value::Str(String::new().into()));
            if chars.len() > 1 {
                out.push(Value::Str(chars[..chars.len() / 2].iter().collect::<String>().into()));
                out.push(Value::Str(chars[1..].iter().collect::<String>().into()));
                out.push(Value::Str(chars[..chars.len() - 1].iter().collect::<String>().into()));
            }
            // Simpler characters: everything as `a`.
            let plain: String = chars.iter().map(|_| 'a').collect();
            if plain != **s {
                out.push(Value::Str(plain.into()));
            }
        }
        (Value::Bytes(b), _) if !b.is_empty() => {
            out.push(Value::Bytes(Rc::new(Vec::new())));
            if b.len() > 1 {
                out.push(Value::Bytes(b[..b.len() / 2].to_vec().into()));
                out.push(Value::Bytes(b[1..].to_vec().into()));
                out.push(Value::Bytes(b[..b.len() - 1].to_vec().into()));
            }
            if b.iter().any(|x| *x != 0) {
                out.push(Value::Bytes(vec![0u8; b.len()].into()));
            }
        }
        (Value::Array(items), Ty::Array(elem)) if !items.is_empty() => {
            out.push(Value::Array(Rc::new(Vec::new())));
            if items.len() > 1 {
                out.push(Value::Array(Rc::new(items[..items.len() / 2].to_vec())));
            }
            for i in 0..items.len() {
                let mut fewer = (**items).clone();
                fewer.remove(i);
                out.push(Value::Array(Rc::new(fewer)));
            }
            for i in 0..items.len() {
                for smaller in shrink_value(&items[i], elem, program) {
                    let mut changed = (**items).clone();
                    changed[i] = smaller;
                    out.push(Value::Array(Rc::new(changed)));
                }
            }
        }
        (Value::Map(entries), Ty::Map(_, vt)) if !entries.is_empty() => {
            out.push(Value::Map(Rc::new(Vec::new())));
            for i in 0..entries.len() {
                let mut fewer = (**entries).clone();
                fewer.remove(i);
                out.push(Value::Map(Rc::new(fewer)));
            }
            for i in 0..entries.len() {
                for smaller in shrink_value(&entries[i].1, vt, program) {
                    let mut changed = (**entries).clone();
                    changed[i].1 = smaller;
                    out.push(Value::Map(Rc::new(changed)));
                }
            }
        }
        (Value::Struct(fields), Ty::Struct(id)) => {
            let types = &program.structs[*id].fields;
            for i in 0..fields.len() {
                for smaller in shrink_value(&fields[i], &types[i].1, program) {
                    let mut changed = fields.to_vec();
                    changed[i] = smaller;
                    out.push(Value::Struct(changed.into()));
                }
            }
        }
        (Value::Enum(tag, fields), Ty::Enum(id)) => {
            let def = &program.enums[*id];
            // Option: Some(x) can become None.
            let is_option = def.name.starts_with("Option[");
            if is_option && *tag != OPTION_NONE {
                out.push(Value::Enum(OPTION_NONE, Fields::default()));
            }
            // An earlier variant without fields is simpler.
            for (k, v) in def.variants.iter().enumerate().take(*tag) {
                if v.fields.is_empty() && !(is_option && k == OPTION_NONE) {
                    out.push(Value::Enum(k, Fields::default()));
                }
            }
            let types = &def.variants[*tag].fields;
            for i in 0..fields.len() {
                for smaller in shrink_value(&fields[i], &types[i].1, program) {
                    let mut changed = fields.to_vec();
                    changed[i] = smaller;
                    out.push(Value::Enum(*tag, changed.into()));
                }
            }
        }
        _ => {}
    }
    out
}
