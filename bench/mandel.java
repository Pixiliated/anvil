// Mandelbrot, as bench/mandel.anv.
class Main {
    public static void main(String[] args) {
        long n = Long.parseLong(args[0]);
        double side = (double) n;
        long total = 0, inside = 0;
        for (long y = 0; y < n; y++) {
            double ci = (double) y * 2.5 / side - 1.25;
            for (long x = 0; x < n; x++) {
                double cr = (double) x * 2.5 / side - 2.0;
                double zr = 0.0, zi = 0.0;
                long i = 0;
                while (i < 100 && zr * zr + zi * zi <= 4.0) {
                    double t = zr * zr - zi * zi + cr;
                    zi = 2.0 * zr * zi + ci;
                    zr = t;
                    i++;
                }
                total += i;
                if (i == 100) inside++;
            }
        }
        System.out.print(total + " rounds, " + inside + " inside\n");
    }
}
