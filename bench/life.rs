// The Game of Life, as bench/life.anv.

fn main() {
    let side: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the side of the grid");
    let mut grid: Vec<Vec<bool>> = Vec::new();
    let mut x: u64 = 17;
    for _ in 0..side {
        let mut row = Vec::new();
        for _ in 0..side {
            x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            row.push(x >> 62 == 0);
        }
        grid.push(row);
    }
    for _ in 0..20 {
        let mut fresh = Vec::new();
        for r in 0..side {
            let mut row = Vec::new();
            for c in 0..side {
                let mut n = 0;
                for dr in [-1i64, 0, 1] {
                    for dc in [-1i64, 0, 1] {
                        if dr != 0 || dc != 0 {
                            let rr = (r + dr + side) % side;
                            let cc = (c + dc + side) % side;
                            if grid[rr as usize][cc as usize] {
                                n += 1;
                            }
                        }
                    }
                }
                row.push(n == 3 || (n == 2 && grid[r as usize][c as usize]));
            }
            fresh.push(row);
        }
        grid = fresh;
    }
    let alive: usize = grid.iter().map(|r| r.iter().filter(|&&b| b).count()).sum();
    println!("{alive}");
}
