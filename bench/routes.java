// Shortest routes, as bench/routes.anv.
import java.util.Arrays;
import java.util.PriorityQueue;

class Main {
    public static void main(String[] args) {
        int side = Integer.parseInt(args[0]);
        int cells = side * side;
        long[] cost = new long[cells];
        long x = 9;
        for (int i = 0; i < cells; i++) {
            x = x * 6364136223846793005L + 1442695040888963407L;
            cost[i] = (x >>> 60) + 1;
        }
        long[] dist = new long[cells];
        Arrays.fill(dist, Long.MAX_VALUE);
        dist[0] = 0;
        PriorityQueue<long[]> todo = new PriorityQueue<>((a, b) -> a[0] != b[0] ? Long.compare(a[0], b[0]) : Long.compare(a[1], b[1]));
        todo.add(new long[] {0, 0});
        while (!todo.isEmpty()) {
            long[] top = todo.poll();
            long d = top[0];
            int at = (int) top[1];
            if (d > dist[at]) continue;
            int r = at / side, c = at % side;
            for (int k = 0; k < 4; k++) {
                int nr = r, nc = c;
                if (k == 0) nr = r - 1;
                else if (k == 1) nr = r + 1;
                else if (k == 2) nc = c - 1;
                else nc = c + 1;
                if (nr >= 0 && nr < side && nc >= 0 && nc < side) {
                    int to = nr * side + nc;
                    long nd = d + cost[to];
                    if (nd < dist[to]) {
                        dist[to] = nd;
                        todo.add(new long[] {nd, to});
                    }
                }
            }
        }
        System.out.println(dist[cells - 1]);
    }
}
