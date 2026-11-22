// N-body, as bench/nbody.anv: eight generated bodies, N steps of 0.001, energy before and after.

fn next(x: u64) -> u64 {
    x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407)
}

fn unit(x: u64) -> f64 {
    (x >> 11) as f64 / 9007199254740992.0
}

struct Bodies {
    px: Vec<f64>,
    py: Vec<f64>,
    pz: Vec<f64>,
    vx: Vec<f64>,
    vy: Vec<f64>,
    vz: Vec<f64>,
    mass: Vec<f64>,
}

fn energy(b: &Bodies) -> f64 {
    let n = b.mass.len();
    let mut e = 0.0;
    for i in 0..n {
        e += 0.5 * b.mass[i] * (b.vx[i] * b.vx[i] + b.vy[i] * b.vy[i] + b.vz[i] * b.vz[i]);
        for j in i + 1..n {
            let dx = b.px[i] - b.px[j];
            let dy = b.py[i] - b.py[j];
            let dz = b.pz[i] - b.pz[j];
            e -= b.mass[i] * b.mass[j] / (dx * dx + dy * dy + dz * dz + 0.01).sqrt();
        }
    }
    e
}

fn main() {
    let steps: u64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the number of steps");
    let mut b = Bodies { px: vec![], py: vec![], pz: vec![], vx: vec![], vy: vec![], vz: vec![], mass: vec![] };
    let mut x: u64 = 42;
    let mut draw = || {
        x = next(x);
        unit(x)
    };
    for _ in 0..8 {
        b.px.push(draw() * 20.0 - 10.0);
        b.py.push(draw() * 20.0 - 10.0);
        b.pz.push(draw() * 20.0 - 10.0);
        b.vx.push(draw() * 0.2 - 0.1);
        b.vy.push(draw() * 0.2 - 0.1);
        b.vz.push(draw() * 0.2 - 0.1);
        b.mass.push(draw() * 0.9 + 0.1);
    }
    println!("{:.9}", energy(&b));
    let n = b.mass.len();
    let dt = 0.001;
    for _ in 0..steps {
        for i in 0..n {
            for j in i + 1..n {
                let dx = b.px[i] - b.px[j];
                let dy = b.py[i] - b.py[j];
                let dz = b.pz[i] - b.pz[j];
                let d2 = dx * dx + dy * dy + dz * dz + 0.01;
                let mag = dt / (d2 * d2.sqrt());
                b.vx[i] -= dx * b.mass[j] * mag;
                b.vy[i] -= dy * b.mass[j] * mag;
                b.vz[i] -= dz * b.mass[j] * mag;
                b.vx[j] += dx * b.mass[i] * mag;
                b.vy[j] += dy * b.mass[i] * mag;
                b.vz[j] += dz * b.mass[i] * mag;
            }
        }
        for i in 0..n {
            b.px[i] += dt * b.vx[i];
            b.py[i] += dt * b.vy[i];
            b.pz[i] += dt * b.vz[i];
        }
    }
    println!("{:.9}", energy(&b));
}
