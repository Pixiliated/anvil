/* Anvil, freestanding: what a program built with --freestanding needs from the code that embeds
 * it (a kernel, firmware, a test harness), and what that code calls. The program's C, anvil_core.c
 * and anvil_free.c need no C library and no operating system: everything they ask of the outside
 * world is one of the hooks below.
 *
 * Compile them with the same compiler and these flags (build.json lists them, with the program's
 * own C files), which the generated C's meaning depends on: wrapping integers, no type-based alias
 * assumptions, no fused multiply-adds, and a square root that is one instruction; and no stack
 * protector, which would call the C library's __stack_chk_fail:
 *     -ffreestanding -fwrapv -fno-strict-aliasing -ffp-contract=off -fno-math-errno
 *     -fno-stack-protector -O2
 * With MSVC (for tests on Windows): /O2 /GS- /fp:precise. The build's anvil_platform.h already
 * defines what it needs (ANVIL_FREESTANDING, ANVIL_NO_CLOCK for a program that never reads the
 * clock, ANVIL_NO_PORTS for one that uses no I/O port, ANVIL_NO_FLOATS for one with no f64, which
 * then builds with -mgeneral-regs-only); add -DANVIL_ONE_CONTEXT or -DANVIL_CONTEXT()=... here if
 * you want them. `anvil build --target` compiles and links them itself.
 *
 * The runtime's state is per core: each core that runs Anvil code has a context of its own, and
 * Anvil values never pass from one core to another. */
#ifndef ANVIL_EMBED_H
#define ANVIL_EMBED_H

#include <stddef.h>
#include <stdint.h>

#ifndef ANVIL_FREESTANDING
#define ANVIL_FREESTANDING 1
#endif

#if defined(_MSC_VER) && !defined(__clang__)
#define ANVIL_NORETURN __declspec(noreturn)
#else
#define ANVIL_NORETURN _Noreturn
#endif

/* ---- the hooks: the embedder defines these ---- */

/* Memory for the runtime's pools and large objects, aligned to `align` (at most 64). NULL means
 * out of memory, which the runtime reports as a hosted build does ("anvil runtime error: out of
 * memory", 70). */
void *anvil_embed_alloc(size_t size, size_t align);
/* Gives back a block from anvil_embed_alloc, with the size it was asked for. */
void anvil_embed_free(void *block, size_t size);
/* Output. Stream 0 is print's, and arrives in buffered chunks; stream 1 is eprint's, panics' and
 * runtime errors'. Before anything goes to stream 1, what is waiting for stream 0 is written, so
 * the two keep the order a hosted build gives them. No line end is added. */
void anvil_embed_write(int stream, const char *bytes, size_t n);
/* Ends the program with `code`: its exit code, 101 after a panic, 70 after a runtime error.
 * `normal` is 1 when main returned or the program called exit(), where a leak check belongs
 * (anvil_live_objects() is 0 for a program that freed everything), and 0 otherwise. Output is
 * already written. Never returns. */
ANVIL_NORETURN void anvil_embed_halt(int code, int normal);
/* The calling core's context, as anvil_context_init was given it. Compile with
 * -DANVIL_CONTEXT()=expression to replace this call (it is on the path of every object made and
 * freed) with, say, a load through a per-core register; or with -DANVIL_ONE_CONTEXT when one core
 * runs Anvil code, which needs no context from the embedder at all. */
void *anvil_embed_context(void);
/* Needed only by programs that read the clock (`uses clock`; build.json says): monotonic
 * nanoseconds, counting from any point. The program sees the time since its core's context began
 * (anvil_context_init reads the clock once). */
int64_t anvil_embed_clock_ns(void);
/* Needed only by programs that use I/O ports (port_in8 ... port_out32; build.json says): read or
 * write `bits` (8, 16 or 32) at `port`. A kernel on x86-64 does `in` and `out`; the value written
 * fits in `bits`, and a read gives it zero-extended. */
uint64_t anvil_embed_port_in(uint16_t port, int bits);
void anvil_embed_port_out(uint16_t port, int bits, uint64_t value);

/* ---- the entry points: the embedder calls these ---- */

/* Once, before anything else. */
void anvil_init(void);
/* Bytes of runtime state per core (0 with ANVIL_ONE_CONTEXT). */
size_t anvil_context_size(void);
/* Once per core, on anvil_context_size() bytes the embedder owns, aligned to 16; with
 * ANVIL_ONE_CONTEXT, once, with NULL. */
void anvil_context_init(void *context);
/* Runs main, then halts with its exit code. */
ANVIL_NORETURN void anvil_run_main(void);
/* In a build of the program's tests: runs test `index` (0, 1, ... in the order `anvil test`
 * lists them), then halts with 0. An index with no test is a runtime error. */
ANVIL_NORETURN void anvil_run_test(int64_t index);
/* Writes out what print has buffered for stream 0. */
void anvil_flush(void);
/* Objects the calling core's context holds: made and not yet freed. */
int64_t anvil_live_objects(void);
/* Running out of stack, which the embedder detects (a guard page) and the program sees as the
 * panic the specification gives it. Call it from the fault handler on a stack of its own (on
 * x86-64, an interrupt stack table entry): the faulting one has no room left. */
ANVIL_NORETURN void anvil_stack_overflow(void);

/* ---- exported functions ---- */

/* Each `export fn` of the program's root file is a C function of its own name, taking and
 * returning int64_t and double as the Anvil one takes and returns i64 and f64 (build.json lists
 * them). Call one after anvil_init, on a core whose context anvil_context_init has made; it
 * returns like any C function, and a panic in it halts as a panic in main does. */

#endif
