// Sorting, as bench/sort.anv.
class Main {
    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        long[] xs = new long[n];
        long x = 42;
        for (int i = 0; i < n; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            xs[i] = x;
        }
        java.util.Arrays.sort(xs);
        long check = 0;
        for (int i = 0; i < n; i++) check += (xs[i] >> 32) * (i % 7);
        System.out.print(xs[0] + " " + xs[n / 2] + " " + xs[n - 1] + " " + check + "\n");
    }
}
