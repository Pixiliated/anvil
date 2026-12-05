/* A host embedding of a freestanding build (anvil_embed.h): its hooks on the C library, and a
 * main that runs the program's main. `anvil golden check --freestanding` and `anvil fuzz
 * --freestanding` link each program with it, so the freestanding runtime runs the corpus as an
 * embedder would run it, and is held to the hosted build's stdout, stderr and exit code.
 *
 * It does what a hosted build does for a checked run, and nothing more:
 *   - ANVIL_CHECK_LEAKS: when main returns or the program calls exit(), objects still live are a
 *     runtime error, with the hosted build's text;
 *   - ANVIL_CLOCK=virtual: the n-th read of the clock gives n milliseconds;
 *   - running out of stack is the spec's panic, through anvil_stack_overflow().
 * It is an example of an embedding too: a kernel's hooks do the same on its own memory, console
 * and timer. */
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "anvil_embed.h"

#ifdef _WIN32
#include <fcntl.h>
#include <io.h>
#include <malloc.h>
#include <windows.h>
#else
#include <signal.h>
#include <time.h>
#endif

#define RUNTIME_ERROR_EXIT 70

static int leak_checking;
static int clock_virtual;
static void *context;

void *anvil_embed_alloc(size_t size, size_t align) {
#ifdef _WIN32
    return _aligned_malloc(size ? size : 1, align);
#else
    void *block = NULL;
    if (align < sizeof(void *)) align = sizeof(void *);
    return posix_memalign(&block, align, size ? size : 1) == 0 ? block : NULL;
#endif
}

void anvil_embed_free(void *block, size_t size) {
    (void)size;
#ifdef _WIN32
    _aligned_free(block);
#else
    free(block);
#endif
}

void anvil_embed_write(int stream, const char *bytes, size_t n) {
    fwrite(bytes, 1, n, stream ? stderr : stdout);
}

void anvil_embed_halt(int code, int normal) {
    fflush(stdout);
    if (normal && leak_checking && anvil_live_objects() != 0) {
        fprintf(stderr, "anvil runtime error: %lld objects leaked\n", (long long)anvil_live_objects());
        code = RUNTIME_ERROR_EXIT;
    }
    fflush(stderr);
    exit(code);
}

void *anvil_embed_context(void) { return context; }

static int64_t monotonic_ns(void) {
#ifdef _WIN32
    LARGE_INTEGER count, frequency;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&frequency);
    return (int64_t)((double)count.QuadPart * (1e9 / (double)frequency.QuadPart));
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + (int64_t)ts.tv_nsec;
#endif
}

/* The runtime reads the clock once when the context starts, and counts from there: so with the
 * virtual clock that read is 0, and the program's n-th read (from 0) gives n milliseconds. */
int64_t anvil_embed_clock_ns(void) {
    static int64_t reads = -1; /* the context's start is read -1 */
    if (!clock_virtual) return monotonic_ns();
    const int64_t n = reads++;
    return n < 0 ? 0 : n * 1000000;
}

/* Ports as the interpreter and a hosted build simulate them: each holds the last value written. */
static uint64_t ports[65536];

uint64_t anvil_embed_port_in(uint16_t port, int bits) { return ports[port] & (UINT64_MAX >> (64 - bits)); }

void anvil_embed_port_out(uint16_t port, int bits, uint64_t value) {
    (void)bits;
    ports[port] = value;
}

/* ---- running out of stack: the fault reaches a handler with room of its own, which ends the
 * program with the spec's panic. */
#define THREAD_STACK ((size_t)64 << 20)
#define STACK_RESERVE ((size_t)64 << 10)

#ifdef _WIN32
static LONG WINAPI on_exception(EXCEPTION_POINTERS *info) {
    if (info->ExceptionRecord->ExceptionCode == EXCEPTION_STACK_OVERFLOW) anvil_stack_overflow();
    return EXCEPTION_CONTINUE_SEARCH;
}

static void guard_stack(void) {
    ULONG reserve = (ULONG)STACK_RESERVE;
    SetThreadStackGuarantee(&reserve);
    AddVectoredExceptionHandler(1, on_exception);
}
#else
static uintptr_t stack_end;

static void on_fault(int sig, siginfo_t *info, void *unused) {
    (void)sig;
    (void)unused;
    const uintptr_t at = (uintptr_t)info->si_addr;
    /* In or just past the far end of the stack; anything else is what it always was. */
    if (at >= stack_end - ((uintptr_t)1 << 20) && at < stack_end + ((uintptr_t)1 << 18)) anvil_stack_overflow();
    signal(SIGSEGV, SIG_DFL);
}

static void guard_stack(void) {
    char here;
    stack_end = (uintptr_t)&here - THREAD_STACK;
    static char room[STACK_RESERVE];
    stack_t alt;
    alt.ss_sp = room;
    alt.ss_size = sizeof room;
    alt.ss_flags = 0;
    sigaltstack(&alt, NULL);
    struct sigaction action;
    memset(&action, 0, sizeof action);
    action.sa_sigaction = on_fault;
    action.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&action.sa_mask);
    sigaction(SIGSEGV, &action, NULL);
}
#endif

static void run(void) {
    context = anvil_embed_alloc(anvil_context_size(), 16);
    anvil_context_init(context);
    anvil_run_main();
}

#ifndef _WIN32
#include <pthread.h>
static void *run_thread(void *unused) {
    (void)unused;
    guard_stack();
    run();
    return NULL;
}
#endif

int main(void) {
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
    _setmode(_fileno(stderr), _O_BINARY);
#endif
    leak_checking = getenv("ANVIL_CHECK_LEAKS") != NULL;
    const char *mode = getenv("ANVIL_CLOCK");
    clock_virtual = mode != NULL && strcmp(mode, "virtual") == 0;
    anvil_init();
#ifdef _WIN32
    /* The executable is linked with as much stack as a hosted build's main thread has. */
    guard_stack();
    run();
#else
    /* A thread with a hosted build's stack, whose far end the fault handler knows. */
    pthread_attr_t attr;
    pthread_attr_init(&attr);
    pthread_attr_setstacksize(&attr, THREAD_STACK);
    pthread_t thread;
    if (pthread_create(&thread, &attr, run_thread, NULL) != 0) return RUNTIME_ERROR_EXIT;
    pthread_join(thread, NULL);
#endif
    return 0;
}
