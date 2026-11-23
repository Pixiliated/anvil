// Binary trees, as bench/binarytrees.anv.
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <memory>

struct Tree {
    std::unique_ptr<Tree> left, right;
};

static std::unique_ptr<Tree> make(int64_t depth) {
    auto t = std::make_unique<Tree>();
    if (depth > 0) {
        t->left = make(depth - 1);
        t->right = make(depth - 1);
    }
    return t;
}

static int64_t check(const Tree &t) {
    if (!t.left) return 1;
    return 1 + check(*t.left) + check(*t.right);
}

int main(int argc, char **argv) {
    if (argc < 2) return 2;
    int64_t n = std::atoll(argv[1]);
    {
        auto stretch = make(n + 1);
        std::printf("stretch tree of depth %lld: %lld nodes\n", (long long)(n + 1), (long long)check(*stretch));
    }
    auto long_lived = make(n);
    for (int64_t depth = 4; depth <= n; depth += 2) {
        int64_t rounds = (int64_t)1 << (n - depth + 4);
        int64_t nodes = 0;
        for (int64_t i = 0; i < rounds; i++) nodes += check(*make(depth));
        std::printf("%lld trees of depth %lld: %lld nodes\n", (long long)rounds, (long long)depth, (long long)nodes);
    }
    std::printf("long lived tree of depth %lld: %lld nodes\n", (long long)n, (long long)check(*long_lived));
    return 0;
}
