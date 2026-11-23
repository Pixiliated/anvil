// Comma-separated numbers, as bench/csvsum.anv.
use std::fmt::Write;

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many rows");
    let mut text = String::new();
    let mut x: u64 = 7;
    for _ in 0..n {
        for c in 0..4 {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            let v = (x >> 34) as i64 - 500000000;
            if c > 0 {
                text.push(',');
            }
            write!(text, "{v}").unwrap();
        }
        text.push('\n');
    }
    let mut sums = [0i64; 4];
    let mut rows = 0i64;
    for line in text.split('\n') {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split(',').collect();
        for c in 0..4 {
            sums[c] += fields[c].parse::<i64>().expect("a field that is not a number");
        }
        rows += 1;
    }
    println!("{rows} rows, {} bytes; sums {} {} {} {}", text.len(), sums[0], sums[1], sums[2], sums[3]);
}
