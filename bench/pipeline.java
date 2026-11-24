// A pipeline of functions passed as values, as bench/pipeline.anv.
import java.util.Arrays;

class Main {
    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        long[] xs = new long[n];
        long x = 11;
        for (int i = 0; i < n; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            xs[i] = x >>> 33;
        }
        long total = 0, evens = 0;
        for (long round = 0; round < 5; round++) {
            final long r = round;
            long[] ys = Arrays.stream(xs).map(v -> v * 3 + r).toArray();
            long[] zs = Arrays.stream(ys).filter(v -> v % 7 != 0).toArray();
            total += Arrays.stream(zs).reduce(0L, (a, v) -> a + v % 1000);
            evens += Arrays.stream(zs).filter(v -> v % 2 == 0).count();
        }
        System.out.println(total + " " + evens);
    }
}
