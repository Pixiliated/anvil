// A map of numbers, as bench/intmap.anv.
use std::collections::HashMap;

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many keys");
    let mut counts: HashMap<i64, i64> = HashMap::new();
    let mut x: u64 = 42;
    let mut next = || {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        x
    };
    for _ in 0..n {
        let key = ((next() >> 1) % 1000000) as i64;
        *counts.entry(key).or_insert(0) += 1;
    }
    let mut found = 0i64;
    for _ in 0..n {
        if counts.contains_key(&(((next() >> 1) % 2000000) as i64)) {
            found += 1;
        }
    }
    let low: i64 = (0..1000).filter_map(|k| counts.get(&k)).sum();
    println!("{} keys, {found} found, {low} below a thousand", counts.len());
}
