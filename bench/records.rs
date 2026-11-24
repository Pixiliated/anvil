// Records sorted by a comparison passed as a function, as bench/records.anv.

fn main() {
    let n: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many records");
    let mut xs: Vec<(i64, i64)> = Vec::new();
    let mut x: u64 = 5;
    for i in 0..n {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        xs.push(((x >> 40) as i64, i));
    }
    xs.sort_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
    let mut h: i64 = 0;
    for &(key, id) in &xs {
        h = (h * 31 + key + id) % 1000000007;
    }
    println!("{h}");
}
