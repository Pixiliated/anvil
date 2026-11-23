// Binary trees, as bench/binarytrees.anv.

struct Tree {
    kids: Option<Box<(Tree, Tree)>>,
}

fn make(depth: i64) -> Tree {
    if depth == 0 {
        return Tree { kids: None };
    }
    Tree { kids: Some(Box::new((make(depth - 1), make(depth - 1)))) }
}

fn check(t: &Tree) -> i64 {
    match &t.kids {
        None => 1,
        Some(k) => 1 + check(&k.0) + check(&k.1),
    }
}

fn main() {
    let n: i64 = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the largest depth");
    let stretch = make(n + 1);
    println!("stretch tree of depth {}: {} nodes", n + 1, check(&stretch));
    drop(stretch);
    let long_lived = make(n);
    let mut depth = 4;
    while depth <= n {
        let rounds: i64 = 1 << (n - depth + 4);
        let mut nodes = 0i64;
        for _ in 0..rounds {
            nodes += check(&make(depth));
        }
        println!("{rounds} trees of depth {depth}: {nodes} nodes");
        depth += 2;
    }
    println!("long lived tree of depth {n}: {} nodes", check(&long_lived));
}
