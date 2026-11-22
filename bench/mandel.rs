// Mandelbrot, as bench/mandel.anv.

fn main() {
    let n: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the grid's side");
    let side = n as f64;
    let (mut total, mut inside) = (0i64, 0i64);
    for y in 0..n {
        let ci = y as f64 * 2.5 / side - 1.25;
        for x in 0..n {
            let cr = x as f64 * 2.5 / side - 2.0;
            let (mut zr, mut zi) = (0.0f64, 0.0f64);
            let mut i = 0i64;
            while i < 100 && zr * zr + zi * zi <= 4.0 {
                let t = zr * zr - zi * zi + cr;
                zi = 2.0 * zr * zi + ci;
                zr = t;
                i += 1;
            }
            total += i;
            if i == 100 {
                inside += 1;
            }
        }
    }
    println!("{total} rounds, {inside} inside");
}
