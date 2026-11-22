// Sorting, as bench/sort.anv.

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is how many numbers");
    let mut xs: Vec<i64> = Vec::with_capacity(n);
    let mut x: u64 = 42;
    for _ in 0..n {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        xs.push(x as i64);
    }
    xs.sort_unstable();
    let mut check = 0i64;
    for (i, v) in xs.iter().enumerate() {
        check += (v >> 32) * (i % 7) as i64;
    }
    println!("{} {} {} {}", xs[0], xs[n / 2], xs[n - 1], check);
}
