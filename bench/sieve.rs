// Sieve of Eratosthenes, as bench/sieve.anv.

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).expect("the argument is the bound");
    let mut composite = vec![false; n];
    let mut i = 2;
    while i * i < n {
        if !composite[i] {
            let mut j = i * i;
            while j < n {
                composite[j] = true;
                j += i;
            }
        }
        i += 1;
    }
    let (mut count, mut sum) = (0i64, 0i64);
    for k in 2..n {
        if !composite[k] {
            count += 1;
            sum += k as i64;
        }
    }
    println!("{count} primes below {n}, summing to {sum}");
}
