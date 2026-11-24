// Records sorted by a comparison passed as a function, as bench/records.anv.
import java.util.Arrays;

class Main {
    record Rec(long key, long id) {}

    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        Rec[] xs = new Rec[n];
        long x = 5;
        for (int i = 0; i < n; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            xs[i] = new Rec(x >>> 40, i);
        }
        Arrays.sort(xs, (a, b) -> a.key() != b.key() ? Long.compare(a.key(), b.key()) : Long.compare(b.id(), a.id()));
        long h = 0;
        for (Rec r : xs) h = (h * 31 + r.key() + r.id()) % 1000000007L;
        System.out.println(h);
    }
}
