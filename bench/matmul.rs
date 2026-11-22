// Matrix multiplication, as bench/matmul.anv.

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the size");
    let mut x: u64 = 42;
    let mut draw = || {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (x >> 11) as f64 / 9007199254740992.0 - 0.5
    };
    let a: Vec<f64> = (0..n * n).map(|_| draw()).collect();
    let b: Vec<f64> = (0..n * n).map(|_| draw()).collect();
    let mut c = vec![0.0f64; n * n];
    for i in 0..n {
        for k in 0..n {
            let aik = a[i * n + k];
            for j in 0..n {
                c[i * n + j] += aik * b[k * n + j];
            }
        }
    }
    let mut sum = 0.0;
    for v in &c {
        sum += v;
    }
    println!("{sum:.6} {:.9}", c[n / 2 * n + n / 2]);
}
