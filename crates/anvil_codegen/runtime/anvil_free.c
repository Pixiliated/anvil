/* Anvil runtime, the freestanding platform: what anvil_host.c gives a hosted build, built on the
 * hooks of anvil_embed.h instead of a C library and an operating system. With anvil_core.c and
 * the program's C, it makes a program that needs nothing but those hooks.
 *
 * What it leaves out, a freestanding program cannot use (the checker says so, E0807): files,
 * args, env and stdin. Floats as text are anvil_core.c's, as in every build. parallel_map runs in order on the caller's core, which
 * the specification already allows: its result is the same. */
#define ANVIL_DEFINES_MEMORY
#include "anvil_platform.h"

/* ---- the memory functions a C compiler may call on its own ---- */

/* gcc turns a loop that copies or fills into a call to memcpy or memset, which here would call
 * itself; clang does not under -ffreestanding. */
#if defined(__GNUC__) && !defined(__clang__)
#define PLAIN_LOOPS __attribute__((optimize("no-tree-loop-distribute-patterns")))
#else
#define PLAIN_LOOPS
#endif

#ifdef _MSC_VER
#pragma function(memcpy, memset, memmove, memcmp)
#endif

/* On x86-64 a string instruction copies and fills fast (ERMSB) and is never made into a call. */
PLAIN_LOOPS void *memcpy(void *to, const void *from, size_t n) {
#if defined(_MSC_VER) && defined(_M_X64)
    __movsb((unsigned char *)to, (const unsigned char *)from, n);
#elif (defined(__GNUC__) || defined(__clang__)) && defined(__x86_64__)
    void *d = to;
    __asm__ volatile("rep movsb" : "+D"(d), "+S"(from), "+c"(n) : : "memory");
#else
    unsigned char *d = to;
    const unsigned char *s = from;
    while (n--) *d++ = *s++;
#endif
    return to;
}

PLAIN_LOOPS void *memset(void *to, int byte, size_t n) {
#if defined(_MSC_VER) && defined(_M_X64)
    __stosb((unsigned char *)to, (unsigned char)byte, n);
#elif (defined(__GNUC__) || defined(__clang__)) && defined(__x86_64__)
    void *d = to;
    __asm__ volatile("rep stosb" : "+D"(d), "+c"(n) : "a"(byte) : "memory");
#else
    unsigned char *d = to;
    while (n--) *d++ = (unsigned char)byte;
#endif
    return to;
}

/* Forward unless `to` starts inside `from`'s bytes: a forward copy is right whenever it does not. */
PLAIN_LOOPS void *memmove(void *to, const void *from, size_t n) {
    if ((uintptr_t)to - (uintptr_t)from >= n) return memcpy(to, from, n);
    unsigned char *d = (unsigned char *)to + n;
    const unsigned char *s = (const unsigned char *)from + n;
    while (n--) *--d = *--s;
    return to;
}

PLAIN_LOOPS int memcmp(const void *a, const void *b, size_t n) {
    const unsigned char *x = a, *y = b;
    for (size_t i = 0; i < n; i++)
        if (x[i] != y[i]) return x[i] < y[i] ? -1 : 1;
    return 0;
}

/* The core's other two, under the runtime's prefix (anvil_platform.h): no C compiler calls them on
 * its own, so they need not take the C library's names from the embedder. */
PLAIN_LOOPS void *memchr(const void *s, int byte, size_t n) {
    const unsigned char *p = s;
    for (size_t i = 0; i < n; i++)
        if (p[i] == (unsigned char)byte) return (void *)(p + i);
    return NULL;
}

PLAIN_LOOPS size_t strlen(const char *s) {
    size_t n = 0;
    while (s[n]) n++;
    return n;
}

/* ---- contexts ---- */

/* A context starts empty, and its clock at the hook's present reading: clock_ns is time since the
 * program started (docs/SPEC.md), wherever the embedder's clock counts from. */
static void context_start(AnvContext *c) {
    memset(c, 0, sizeof *c);
#ifndef ANVIL_NO_CLOCK
    c->clock_start = anvil_embed_clock_ns();
#endif
}

#ifdef ANVIL_ONE_CONTEXT
AnvContext anvil_rt_one_context;

size_t anvil_context_size(void) { return 0; }

void anvil_context_init(void *context) {
    (void)context;
    context_start(&anvil_rt_one_context);
}
#else
size_t anvil_context_size(void) { return sizeof(AnvContext); }

void anvil_context_init(void *context) { context_start(context); }
#endif

/* The program's data first holds no addresses: they are written in here, before main or any export
 * runs. */
void anvil_init(void) { anvil_program_init(); }

int64_t anvil_live_objects(void) { return ANVIL_HERE()->live; }

/* ---- output: print's bytes wait in the context, and go out a buffer at a time ---- */

void anvil_flush(void) {
    AnvContext *c = ANVIL_HERE();
    if (c->out_len) {
        anvil_embed_write(0, c->out, c->out_len);
        c->out_len = 0;
    }
}

static void out_bytes(const char *p, size_t n) {
    AnvContext *c = ANVIL_HERE();
    if (n > sizeof c->out - c->out_len) {
        anvil_flush();
        if (n >= sizeof c->out) {
            anvil_embed_write(0, p, n);
            return;
        }
    }
    memcpy(c->out + c->out_len, p, n);
    c->out_len += n;
}

/* Stream 1 is not buffered; what waits for stream 0 goes first. */
static void err_bytes(const char *p, size_t n) {
    anvil_flush();
    anvil_embed_write(1, p, n);
}

static void err_text(const char *s) { anvil_embed_write(1, s, strlen(s)); }

static void err_i64(int64_t v) {
    char digits[24];
    char *start = i64_digits(v, digits + sizeof digits);
    anvil_embed_write(1, start, (size_t)(digits + sizeof digits - start));
}

/* `stream` 0 is print's, 1 eprint's. */
static void put(int64_t stream, const char *p, size_t n) {
    if (stream) err_bytes(p, n);
    else out_bytes(p, n);
}

void anvil_print_raw(const AnvStr *s) { out_bytes(s->bytes, (size_t)s->len); }

void anvil_eprint_raw(const AnvStr *s) { err_bytes(s->bytes, (size_t)s->len); }

void anvil_print_line(const AnvStr *s, int64_t stream) {
    put(stream, s->bytes, (size_t)s->len);
    put(stream, "\n", 1);
}

void anvil_print_i64(int64_t v, int64_t stream) {
    char buf[32];
    buf[31] = '\n';
    char *start = i64_digits(v, buf + 31);
    put(stream, start, (size_t)(buf + sizeof buf - start));
}

void anvil_print_bool(int64_t v, int64_t stream) { put(stream, v ? "true\n" : "false\n", v ? 5 : 6); }

/* `unit` is the text after the digits: "" or " m/s". Left out with the runtime's other floating
 * point (ANVIL_NO_FLOATS). */
#ifndef ANVIL_NO_FLOATS
void anvil_print_f64(double v, const AnvStr *unit, int64_t stream) {
    char buf[32];
    put(stream, buf, (size_t)format_f64(v, buf));
    put(stream, unit->bytes, (size_t)unit->len);
    put(stream, "\n", 1);
}
#endif

/* ---- what the core asks of the system (anvil_platform.h) ---- */

void panic_start(void) {
    anvil_flush();
    anvil_embed_write(1, "panic: ", 7);
}

void panic_write(const char *p, size_t n) {
    if (n) anvil_embed_write(1, p, n);
}

void panic_finish(void) {
    anvil_embed_write(1, "\n", 1);
    anvil_embed_halt(ANVIL_PANIC_EXIT, 0);
}

void runtime_error(const char *what) {
    anvil_flush();
    err_text("anvil runtime error: ");
    err_text(what);
    err_text("\n");
    anvil_embed_halt(ANVIL_RUNTIME_ERROR_EXIT, 0);
}

/* Blocks aligned as malloc's are, so any object fits. */
void *xmalloc(size_t n) {
    void *p = anvil_embed_alloc(n ? n : 1, 16);
    if (!p) runtime_error("out of memory");
    return p;
}

void *xzalloc(size_t n) {
    void *p = xmalloc(n);
    memset(p, 0, n);
    return p;
}

void xfree(void *block, size_t n) {
    if (block) anvil_embed_free(block, n ? n : 1);
}

/* No resize hook: an embedder writes the least it can, and large blocks grow by doubling. */
void *xrealloc(void *block, size_t old, size_t n) {
    void *p = xmalloc(n);
    memcpy(p, block, old < n ? old : n);
    xfree(block, old);
    return p;
}

/* ---- the program's end ---- */

static ANVIL_NORETURN void halt(int code, int normal) {
    anvil_flush();
    anvil_embed_halt(code, normal);
}

/* main returned, or the program called exit() at its end: a leak check belongs here (the
 * embedder's halt does it). */
void anvil_exit(int64_t code) { halt((int)code, 1); }

static int64_t test_index = -1;
static int test_mode = 0;

/* Same texts as ir::exit_message and ir::exit_in_test_message. No leak check: the program's
 * objects are alive when it stops. */
void anvil_exit_now(int64_t code, const AnvStr *site) {
    if (test_mode || code < 0 || code > 255) {
        panic_start();
        err_text("exit(");
        err_i64(code);
        err_text(test_mode ? ") in a test at " : ") is outside the exit code range 0..=255 at ");
        panic_write(site->bytes, (size_t)site->len);
        if (test_mode) err_text("; a test ends by returning");
        panic_finish();
    }
    halt((int)code, 0);
}

ANVIL_NORETURN void anvil_stack_overflow(void) {
    anvil_flush();
    err_text("panic: stack overflow: calls nested too deeply\n");
    anvil_embed_halt(ANVIL_PANIC_EXIT, 0);
}

/* ---- the entry points ---- */

ANVIL_NORETURN void anvil_run_main(void) {
    anvil_program();
    halt(0, 1); /* the program ends through anvil_exit; this is only in case */
}

ANVIL_NORETURN void anvil_run_test(int64_t index) {
    test_index = index;
    anvil_program();
    halt(0, 1);
}

/* The generated entry of a build of tests asks which to run. */
int64_t anvil_test_index(void) {
    if (test_index < 0) runtime_error("a build of tests runs through anvil_run_test");
    test_mode = 1;
    return test_index;
}

void anvil_no_test(int64_t index) {
    static const char text[] = "no test with index ";
    char buf[sizeof text + 24];
    memcpy(buf, text, sizeof text - 1);
    char digits[24];
    char *start = i64_digits(index, digits + sizeof digits);
    size_t n = (size_t)(digits + sizeof digits - start);
    memcpy(buf + sizeof text - 1, start, n);
    buf[sizeof text - 1 + n] = 0;
    runtime_error(buf);
}

/* ---- the clock and parallel_map ---- */

/* Left out (ANVIL_NO_CLOCK, which the build sets) when the program never reads the clock, so
 * the embedder need not define the hook. */
#ifndef ANVIL_NO_CLOCK
int64_t anvil_clock_ns(void) { return anvil_embed_clock_ns() - ANVIL_HERE()->clock_start; }
#endif

/* ---- I/O ports and raw regions ---- */

/* The ports are the embedder's (a kernel's `in` and `out`, or a model of its devices); left out
 * (ANVIL_NO_PORTS, which the build sets) when the program uses none, so the hooks are needed only
 * then. */
#ifndef ANVIL_NO_PORTS
uint64_t anvil_port_in(uint64_t port, uint64_t bits) { return anvil_embed_port_in((uint16_t)port, (int)bits); }

void anvil_port_out(uint64_t port, uint64_t bits, uint64_t v) { anvil_embed_port_out((uint16_t)port, (int)bits, v); }
#endif

/* raw_region, from the allocation hook: zeroed and page-aligned, kept until the program ends. Not
 * an object, so no leak. A kernel takes its memory from the boot map instead. */
uint64_t anvil_raw_region(uint64_t bytes) {
    char *p = xzalloc((size_t)bytes + 4095);
    return ((uint64_t)(uintptr_t)p + 4095) & ~(uint64_t)4095;
}

typedef void (*AnvWorker)(void *f, AnvArr *in, AnvArr *out, int64_t base);

/* One worker, the caller: elements in order, each run before the next, as a loop would. A panic
 * ends the program where it happens, so no element after it runs. */
AnvArr *anvil_parallel_map(AnvArr *in, void *f, const AnvTypeInfo *out_ti, AnvWorker work) {
    int64_t n = in->len;
    AnvArr *out = anvil_arr_new(out_ti, n);
    if (n) memset(out->data, 0, (size_t)(n * out_ti->elem_size));
    out->len = n;
    if (n) work(f, in, out, 0);
    return out;
}

int64_t anvil_parallel_at(int64_t j) {
    (void)j;
    return 1;
}
