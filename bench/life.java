// The Game of Life, as bench/life.anv.

class Main {
    public static void main(String[] args) {
        int side = Integer.parseInt(args[0]);
        boolean[][] grid = new boolean[side][side];
        long x = 17;
        for (int r = 0; r < side; r++) {
            for (int c = 0; c < side; c++) {
                x = x * 6364136223846793005L + 1442695040888963407L;
                grid[r][c] = (x >>> 62) == 0;
            }
        }
        int[] offsets = {-1, 0, 1};
        for (int gen = 0; gen < 20; gen++) {
            boolean[][] fresh = new boolean[side][side];
            for (int r = 0; r < side; r++) {
                for (int c = 0; c < side; c++) {
                    int n = 0;
                    for (int dr : offsets) {
                        for (int dc : offsets) {
                            if (dr != 0 || dc != 0) {
                                int rr = (r + dr + side) % side;
                                int cc = (c + dc + side) % side;
                                if (grid[rr][cc]) n++;
                            }
                        }
                    }
                    fresh[r][c] = n == 3 || (n == 2 && grid[r][c]);
                }
            }
            grid = fresh;
        }
        long alive = 0;
        for (boolean[] row : grid)
            for (boolean b : row)
                if (b) alive++;
        System.out.println(alive);
    }
}
