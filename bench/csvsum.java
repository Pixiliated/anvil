// Comma-separated numbers, as bench/csvsum.anv.

class Main {
    public static void main(String[] args) {
        long n = Long.parseLong(args[0]);
        StringBuilder sb = new StringBuilder();
        long x = 7;
        for (long r = 0; r < n; r++) {
            for (int c = 0; c < 4; c++) {
                x = x * 6364136223846793005L + 1442695040888963407L;
                long v = (x >>> 34) - 500000000L;
                if (c > 0) sb.append(',');
                sb.append(v);
            }
            sb.append('\n');
        }
        String text = sb.toString();
        long[] sums = new long[4];
        long rows = 0;
        for (String line : text.split("\n", -1)) {
            if (line.isEmpty()) continue;
            String[] fields = line.split(",", -1);
            for (int c = 0; c < 4; c++) sums[c] += Long.parseLong(fields[c]);
            rows++;
        }
        System.out.println(rows + " rows, " + text.length() + " bytes; sums " + sums[0] + " " + sums[1] + " " + sums[2] + " " + sums[3]);
    }
}
