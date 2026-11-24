// A pipeline of functions passed as values, as bench/pipeline.anv.

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many numbers");
    let mut xs: Vec<i64> = Vec::new();
    let mut x: u64 = 11;
    for _ in 0..n {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        xs.push((x >> 33) as i64);
    }
    let (mut total, mut evens) = (0i64, 0i64);
    for round in 0..5i64 {
        let ys: Vec<i64> = xs.iter().map(|v| v * 3 + round).collect();
        let zs: Vec<i64> = ys.into_iter().filter(|v| v % 7 != 0).collect();
        total += zs.iter().fold(0i64, |a, v| a + v % 1000);
        evens += zs.iter().filter(|v| *v % 2 == 0).count() as i64;
    }
    println!("{total} {evens}");
}
