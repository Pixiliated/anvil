// Pancake flips, as bench/fannkuch.anv: every permutation in lexicographic order.
class Main {
    static boolean advance(long[] q) {
        int n = q.length;
        int i = n - 2;
        while (i >= 0 && q[i] >= q[i + 1]) i--;
        if (i < 0) return false;
        int j = n - 1;
        while (q[j] <= q[i]) j--;
        long t = q[i];
        q[i] = q[j];
        q[j] = t;
        for (int lo = i + 1, hi = n - 1; lo < hi; lo++, hi--) {
            long s = q[lo];
            q[lo] = q[hi];
            q[hi] = s;
        }
        return true;
    }

    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        long[] perm = new long[n], p = new long[n];
        for (int i = 0; i < n; i++) perm[i] = i;
        long flipsMost = 0, checksum = 0, k = 0;
        do {
            System.arraycopy(perm, 0, p, 0, n);
            long flips = 0;
            while (p[0] != 0) {
                for (int lo = 0, hi = (int) p[0]; lo < hi; lo++, hi--) {
                    long s = p[lo];
                    p[lo] = p[hi];
                    p[hi] = s;
                }
                flips++;
            }
            flipsMost = Math.max(flipsMost, flips);
            checksum += k % 2 == 0 ? flips : -flips;
            k++;
        } while (advance(perm));
        System.out.print(checksum + "\nPfannkuchen(" + n + ") = " + flipsMost + "\n");
    }
}
