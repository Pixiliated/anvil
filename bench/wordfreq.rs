// Word counts, as bench/wordfreq.anv.
use std::collections::HashMap;

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many words");
    let syllables =
        ["ka", "lo", "mi", "ne", "ru", "so", "ta", "vi", "bel", "dor", "fen", "gal", "hor", "jun", "kel", "mar"];
    let mut text = String::new();
    let mut x: u64 = 42;
    for w in 0..n {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        if w > 0 {
            text.push(' ');
        }
        let parts = (x >> 62) + 1;
        for k in 0..parts {
            text.push_str(syllables[((x >> (20 + 4 * k)) & 15) as usize]);
        }
    }
    let mut counts: HashMap<&str, i64> = HashMap::new();
    for word in text.split(' ') {
        *counts.entry(word).or_insert(0) += 1;
    }
    let mut entries: Vec<(i64, &str)> = counts.iter().map(|(w, c)| (-c, *w)).collect();
    entries.sort_unstable();
    println!("{} different words", counts.len());
    for (c, word) in entries.iter().take(10) {
        println!("{word} {}", -c);
    }
}
