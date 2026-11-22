// A map of numbers, as bench/intmap.anv.
import java.util.HashMap;

class Main {
    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        HashMap<Long, Long> counts = new HashMap<>();
        long x = 42;
        for (int i = 0; i < n; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            counts.merge((x >>> 1) % 1000000, 1L, Long::sum);
        }
        long found = 0;
        for (int i = 0; i < n; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            if (counts.containsKey((x >>> 1) % 2000000)) found++;
        }
        long low = 0;
        for (long k = 0; k < 1000; k++) low += counts.getOrDefault(k, 0L);
        System.out.print(counts.size() + " keys, " + found + " found, " + low + " below a thousand\n");
    }
}
