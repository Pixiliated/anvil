// N-body, as bench/nbody.anv: eight generated bodies, N steps of 0.001, energy before and after.
import java.math.BigDecimal;
import java.math.RoundingMode;

class Main {
    static long x = 42;

    static double draw() {
        x = x * 6364136223846793005L + 1442695040888963407L;
        return (double) (x >>> 11) / 9007199254740992.0;
    }

    static String fixed(double v, int places) {
        return new BigDecimal(v).setScale(places, RoundingMode.HALF_EVEN).toPlainString();
    }

    static double[] px = new double[8], py = new double[8], pz = new double[8];
    static double[] vx = new double[8], vy = new double[8], vz = new double[8], mass = new double[8];

    static double energy() {
        int n = mass.length;
        double e = 0.0;
        for (int i = 0; i < n; i++) {
            e += 0.5 * mass[i] * (vx[i] * vx[i] + vy[i] * vy[i] + vz[i] * vz[i]);
            for (int j = i + 1; j < n; j++) {
                double dx = px[i] - px[j], dy = py[i] - py[j], dz = pz[i] - pz[j];
                e -= mass[i] * mass[j] / Math.sqrt(dx * dx + dy * dy + dz * dz + 0.01);
            }
        }
        return e;
    }

    public static void main(String[] args) {
        long steps = Long.parseLong(args[0]);
        for (int k = 0; k < 8; k++) {
            px[k] = draw() * 20.0 - 10.0;
            py[k] = draw() * 20.0 - 10.0;
            pz[k] = draw() * 20.0 - 10.0;
            vx[k] = draw() * 0.2 - 0.1;
            vy[k] = draw() * 0.2 - 0.1;
            vz[k] = draw() * 0.2 - 0.1;
            mass[k] = draw() * 0.9 + 0.1;
        }
        StringBuilder out = new StringBuilder();
        out.append(fixed(energy(), 9)).append('\n');
        int n = mass.length;
        double dt = 0.001;
        for (long s = 0; s < steps; s++) {
            for (int i = 0; i < n; i++) {
                for (int j = i + 1; j < n; j++) {
                    double dx = px[i] - px[j], dy = py[i] - py[j], dz = pz[i] - pz[j];
                    double d2 = dx * dx + dy * dy + dz * dz + 0.01;
                    double mag = dt / (d2 * Math.sqrt(d2));
                    vx[i] -= dx * mass[j] * mag;
                    vy[i] -= dy * mass[j] * mag;
                    vz[i] -= dz * mass[j] * mag;
                    vx[j] += dx * mass[i] * mag;
                    vy[j] += dy * mass[i] * mag;
                    vz[j] += dz * mass[i] * mag;
                }
            }
            for (int i = 0; i < n; i++) {
                px[i] += dt * vx[i];
                py[i] += dt * vy[i];
                pz[i] += dt * vz[i];
            }
        }
        out.append(fixed(energy(), 9)).append('\n');
        System.out.print(out);
    }
}
