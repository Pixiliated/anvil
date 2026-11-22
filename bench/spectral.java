// Spectral norm, as bench/spectral.anv.
import java.math.BigDecimal;
import java.math.RoundingMode;

class Main {
    static double a(long i, long j) {
        return 1.0 / (double) ((i + j) * (i + j + 1) / 2 + i + 1);
    }

    static double[] times(double[] v) {
        int n = v.length;
        double[] out = new double[n];
        for (int i = 0; i < n; i++) {
            double sum = 0.0;
            for (int j = 0; j < n; j++) sum += a(i, j) * v[j];
            out[i] = sum;
        }
        return out;
    }

    static double[] timesTransposed(double[] v) {
        int n = v.length;
        double[] out = new double[n];
        for (int i = 0; i < n; i++) {
            double sum = 0.0;
            for (int j = 0; j < n; j++) sum += a(j, i) * v[j];
            out[i] = sum;
        }
        return out;
    }

    public static void main(String[] args) {
        int n = Integer.parseInt(args[0]);
        double[] u = new double[n];
        java.util.Arrays.fill(u, 1.0);
        double[] v = new double[0];
        for (int k = 0; k < 10; k++) {
            v = timesTransposed(times(u));
            u = timesTransposed(times(v));
        }
        double vbv = 0.0, vv = 0.0;
        for (int i = 0; i < n; i++) {
            vbv += u[i] * v[i];
            vv += v[i] * v[i];
        }
        System.out.print(new BigDecimal(Math.sqrt(vbv / vv)).setScale(9, RoundingMode.HALF_EVEN).toPlainString() + "\n");
    }
}
