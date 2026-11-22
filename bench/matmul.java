// Matrix multiplication, as bench/matmul.anv.
import java.math.BigDecimal;
import java.math.RoundingMode;

class Main {
    static long x = 42;

    static double draw() {
        x = x * 6364136223846793005L + 1442695040888963407L;
        return (double) (x >>> 11) / 9007199254740992.0 - 0.5;
    }

    static String fixed(double v, int places) {
        return new BigDecimal(v).setScale(places, RoundingMode.HALF_EVEN).toPlainString();
    }

    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        double[] a = new double[n * n], b = new double[n * n], c = new double[n * n];
        for (int i = 0; i < n * n; i++) a[i] = draw();
        for (int i = 0; i < n * n; i++) b[i] = draw();
        for (int i = 0; i < n; i++)
            for (int k = 0; k < n; k++) {
                double aik = a[i * n + k];
                for (int j = 0; j < n; j++) c[i * n + j] += aik * b[k * n + j];
            }
        double sum = 0.0;
        for (double v : c) sum += v;
        System.out.print(fixed(sum, 6) + " " + fixed(c[n / 2 * n + n / 2], 9) + "\n");
    }
}
