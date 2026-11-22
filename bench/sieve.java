// Sieve of Eratosthenes, as bench/sieve.anv.
class Main {
    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        boolean[] composite = new boolean[n];
        for (long i = 2; i * i < n; i++) {
            if (!composite[(int) i]) {
                for (long j = i * i; j < n; j += i) composite[(int) j] = true;
            }
        }
        long count = 0, sum = 0;
        for (int k = 2; k < n; k++) {
            if (!composite[k]) {
                count++;
                sum += k;
            }
        }
        System.out.print(count + " primes below " + n + ", summing to " + sum + "\n");
    }
}
