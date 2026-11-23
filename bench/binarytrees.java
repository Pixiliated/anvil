// Binary trees, as bench/binarytrees.anv.

class Main {
    static final class Tree {
        final Tree left, right;

        Tree(Tree left, Tree right) {
            this.left = left;
            this.right = right;
        }
    }

    static Tree make(long depth) {
        if (depth == 0) return new Tree(null, null);
        return new Tree(make(depth - 1), make(depth - 1));
    }

    static long check(Tree t) {
        if (t.left == null) return 1;
        return 1 + check(t.left) + check(t.right);
    }

    public static void main(String[] args) {
        long n = Long.parseLong(args[0]);
        Tree stretch = make(n + 1);
        System.out.println("stretch tree of depth " + (n + 1) + ": " + check(stretch) + " nodes");
        stretch = null;
        Tree longLived = make(n);
        for (long depth = 4; depth <= n; depth += 2) {
            long rounds = 1L << (n - depth + 4);
            long nodes = 0;
            for (long i = 0; i < rounds; i++) nodes += check(make(depth));
            System.out.println(rounds + " trees of depth " + depth + ": " + nodes + " nodes");
        }
        System.out.println("long lived tree of depth " + n + ": " + check(longLived) + " nodes");
    }
}
