// Spectral norm, as bench/spectral.anv.

fn a(i: i64, j: i64) -> f64 {
    1.0 / ((i + j) * (i + j + 1) / 2 + i + 1) as f64
}

fn times(v: &[f64]) -> Vec<f64> {
    let n = v.len();
    (0..n)
        .map(|i| {
            let mut sum = 0.0;
            for j in 0..n {
                sum += a(i as i64, j as i64) * v[j];
            }
            sum
        })
        .collect()
}

fn times_transposed(v: &[f64]) -> Vec<f64> {
    let n = v.len();
    (0..n)
        .map(|i| {
            let mut sum = 0.0;
            for j in 0..n {
                sum += a(j as i64, i as i64) * v[j];
            }
            sum
        })
        .collect()
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the size");
    let mut u = vec![1.0; n];
    let mut v = vec![];
    for _ in 0..10 {
        v = times_transposed(&times(&u));
        u = times_transposed(&times(&v));
    }
    let (mut vbv, mut vv) = (0.0, 0.0);
    for i in 0..n {
        vbv += u[i] * v[i];
        vv += v[i] * v[i];
    }
    println!("{:.9}", (vbv / vv).sqrt());
}
