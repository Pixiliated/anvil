// Shortest routes, as bench/routes.anv.
use std::cmp::Reverse;
use std::collections::BinaryHeap;

fn main() {
    let side: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the side of the grid");
    let cells = (side * side) as usize;
    let mut cost = Vec::new();
    let mut x: u64 = 9;
    for _ in 0..cells {
        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        cost.push((x >> 60) as i64 + 1);
    }
    let mut dist = vec![i64::MAX; cells];
    dist[0] = 0;
    let mut todo = BinaryHeap::new();
    todo.push(Reverse((0i64, 0i64)));
    while let Some(Reverse((d, at))) = todo.pop() {
        if d > dist[at as usize] {
            continue;
        }
        let (r, c) = (at / side, at % side);
        for k in 0..4 {
            let (mut nr, mut nc) = (r, c);
            if k == 0 {
                nr = r - 1
            } else if k == 1 {
                nr = r + 1
            } else if k == 2 {
                nc = c - 1
            } else {
                nc = c + 1
            }
            if nr >= 0 && nr < side && nc >= 0 && nc < side {
                let to = nr * side + nc;
                let nd = d + cost[to as usize];
                if nd < dist[to as usize] {
                    dist[to as usize] = nd;
                    todo.push(Reverse((nd, to)));
                }
            }
        }
    }
    println!("{}", dist[cells - 1]);
}
