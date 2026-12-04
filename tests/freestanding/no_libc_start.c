/* An embedding with no C library at all, for Linux x86-64: the hooks are raw system calls and a
 * static arena, and _start runs main on one context. The repository's test links a freestanding
 * build with it, `-nostdlib -static`, so nothing but this file and the build's own C is there to
 * call: a function the runtime needs from a C library would leave the link undefined.
 *
 * It does what a checked run needs: a normal end with objects still live is a runtime error, and
 * the clock is the virtual one (the n-th read of the program gives n milliseconds). Memory is
 * never given back: the arena is enough for the test's programs. */
#include "anvil_embed.h"

static long sys3(long n, long a, long b, long c) {
    long r;
    __asm__ volatile("syscall" : "=a"(r) : "a"(n), "D"(a), "S"(b), "d"(c) : "rcx", "r11", "memory");
    return r;
}

static _Alignas(64) unsigned char arena[64 << 20];
static size_t used;

void *anvil_embed_alloc(size_t size, size_t align) {
    used = (used + align - 1) & ~(align - 1);
    if (size > sizeof arena - used) return 0;
    void *block = arena + used;
    used += size;
    return block;
}

void anvil_embed_free(void *block, size_t size) {
    (void)block;
    (void)size;
}

void anvil_embed_write(int stream, const char *bytes, size_t n) {
    while (n) {
        const long wrote = sys3(1 /* write */, stream ? 2 : 1, (long)bytes, (long)n);
        if (wrote <= 0) return;
        bytes += wrote;
        n -= (size_t)wrote;
    }
}

void anvil_embed_halt(int code, int normal) {
    if (normal && anvil_live_objects() != 0) {
        static const char text[] = "anvil runtime error: objects leaked\n";
        anvil_embed_write(1, text, sizeof text - 1);
        code = 70;
    }
    for (;;) sys3(231 /* exit_group */, code, 0, 0);
}

static void *context;

void *anvil_embed_context(void) { return context; }

/* The context's start reads the clock first, at 0. */
int64_t anvil_embed_clock_ns(void) {
    static int64_t reads = -1;
    const int64_t n = reads++;
    return n < 0 ? 0 : n * 1000000;
}

void start_c(void) {
    anvil_init();
    context = anvil_embed_alloc(anvil_context_size(), 16);
    anvil_context_init(context);
    anvil_run_main();
}

/* The process starts here, with no C library to set anything up: a 16-byte aligned stack. */
__asm__(".globl _start\n_start:\n  xor %ebp, %ebp\n  and $-16, %rsp\n  call start_c\n  hlt\n");
