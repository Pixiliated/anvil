// Pancake flips, as bench/fannkuch.anv: every permutation in lexicographic order.

fn advance(q: &mut [i64]) -> bool {
    let n = q.len();
    if n < 2 {
        return false;
    }
    let mut i = n as i64 - 2;
    while i >= 0 && q[i as usize] >= q[i as usize + 1] {
        i -= 1;
    }
    if i < 0 {
        return false;
    }
    let i = i as usize;
    let mut j = n - 1;
    while q[j] <= q[i] {
        j -= 1;
    }
    q.swap(i, j);
    q[i + 1..].reverse();
    true
}

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the number of pancakes");
    let mut perm: Vec<i64> = (0..n as i64).collect();
    let mut p = perm.clone();
    let (mut flips_most, mut checksum, mut k) = (0i64, 0i64, 0i64);
    loop {
        p.copy_from_slice(&perm);
        let mut flips = 0i64;
        while p[0] != 0 {
            let hi = p[0] as usize;
            p[..=hi].reverse();
            flips += 1;
        }
        flips_most = flips_most.max(flips);
        checksum += if k % 2 == 0 { flips } else { -flips };
        k += 1;
        if !advance(&mut perm) {
            break;
        }
    }
    println!("{checksum}");
    println!("Pfannkuchen({n}) = {flips_most}");
}
