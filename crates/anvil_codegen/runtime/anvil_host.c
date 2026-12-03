/* Anvil runtime, the half that needs an operating system: output, panics and exit, the workers of
 * parallel_map, the stack guard, sampling for `anvil hot`, the clock, arguments, the environment,
 * stdin and files, floats as text, measuring, and main. The objects themselves are anvil_core.c's
 * (see anvil_platform.h for what the two share). Text formatting here has twins in anvil_front
 * (ir.rs); the parity tests keep them identical. */
#include "anvil_platform.h"
#include <stdio.h>
#include <errno.h>
#ifdef _WIN32
#include <io.h>
#include <fcntl.h>
#include <wchar.h>
__declspec(dllimport) int __stdcall QueryPerformanceCounter(int64_t *count);
__declspec(dllimport) int __stdcall QueryPerformanceFrequency(int64_t *frequency);
__declspec(dllimport) int __stdcall MultiByteToWideChar(unsigned int code_page, unsigned long flags, const char *s,
                                                         int n, wchar_t *w, int wn);
__declspec(dllimport) int __stdcall WideCharToMultiByte(unsigned int code_page, unsigned long flags, const wchar_t *w,
                                                         int wn, char *s, int n, const char *fallback, int *used);
__declspec(dllimport) unsigned long __stdcall GetFileAttributesW(const wchar_t *path);
__declspec(dllimport) int __stdcall GetConsoleMode(void *console, unsigned long *mode);
#include <process.h>
__declspec(dllimport) unsigned long __stdcall GetActiveProcessorCount(unsigned short group);
__declspec(dllimport) void __stdcall Sleep(unsigned long ms);
__declspec(dllimport) int __stdcall CloseHandle(void *handle);
__declspec(dllimport) void *__stdcall AddVectoredExceptionHandler(unsigned long first, long(__stdcall *handler)(void *));
__declspec(dllimport) void *__stdcall OpenThread(unsigned long access, int inherit, unsigned long id);
__declspec(dllimport) unsigned long __stdcall GetCurrentThreadId(void);
__declspec(dllimport) unsigned long __stdcall SuspendThread(void *thread);
__declspec(dllimport) unsigned long __stdcall ResumeThread(void *thread);
__declspec(dllimport) int __stdcall GetThreadContext(void *thread, void *context);
__declspec(dllimport) void *__stdcall CreateWaitableTimerExW(void *attributes, const wchar_t *name, unsigned long flags, unsigned long access);
__declspec(dllimport) int __stdcall SetWaitableTimer(void *timer, const int64_t *due, long period, void *routine, void *arg, int resume);
__declspec(dllimport) unsigned long __stdcall WaitForSingleObject(void *handle, unsigned long ms);
__declspec(dllimport) void *__stdcall CreateEventA(void *attributes, int manual_reset, int initial, const char *name);
__declspec(dllimport) int __stdcall SetEvent(void *event);
__declspec(dllimport) int __stdcall SetThreadStackGuarantee(unsigned long *size);
#else
#include <time.h>
#include <sys/stat.h>
#include <dirent.h>
#include <pthread.h>
#include <signal.h>
#include <unistd.h>
#include <sys/time.h>
#include <ucontext.h>
#endif

static void mem_report(void) {
    FILE *f = fopen(mem_file, "w");
    if (!f) {
        fprintf(stderr, "anvil runtime error: cannot write %s\n", mem_file);
        fflush(stderr);
        _Exit(ANVIL_RUNTIME_ERROR_EXIT);
    }
    fprintf(f, "%lld %lld %lld\n", (long long)mem_allocated, (long long)mem_peak, (long long)mem_objects);
    fclose(f);
}

static void init_measure(void) {
    leak_checking = getenv("ANVIL_CHECK_LEAKS") != NULL;
    mem_file = getenv("ANVIL_MEASURE");
    if (mem_file) {
        mem_measuring = 1;
        atexit(mem_report);
    }
}

/* Only the main thread prints (a worker's function is pure), so streams need no locks. */
#ifdef _WIN32
#define WRITE_BYTES _fwrite_nolock
#define WRITE_CHAR _fputc_nolock
#else
#define WRITE_BYTES fwrite_unlocked
#define WRITE_CHAR putc_unlocked
#endif

/* Output is byte-exact on every platform: no newline translation. Output that goes to a file or a
 * pipe is written in larger pieces; everything that must show first flushes it. */
static void init_stdout(void) {
    static int done = 0;
    if (done) return;
    done = 1;
#ifdef _WIN32
    _setmode(_fileno(stdout), _O_BINARY);
    _setmode(_fileno(stderr), _O_BINARY);
    /* Not _isatty: it also says yes for NUL, which then pays for a system call on every write. */
    unsigned long console_mode;
    if (!GetConsoleMode((void *)_get_osfhandle(_fileno(stdout)), &console_mode)) setvbuf(stdout, NULL, _IOFBF, 1 << 16);
#else
    if (!isatty(fileno(stdout))) setvbuf(stdout, NULL, _IOFBF, 1 << 16);
#endif
}

/* A bug in Anvil itself, never in the program: loud, with its own exit code. */
void runtime_error(const char *what) {
    init_stdout();
    fflush(stdout);
    fprintf(stderr, "anvil runtime error: %s\n", what);
    fflush(stderr);
    exit(ANVIL_RUNTIME_ERROR_EXIT);
}

void *xmalloc(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) runtime_error("out of memory");
    return p;
}

void *xzalloc(size_t n) {
    void *p = calloc(n ? n : 1, 1);
    if (!p) runtime_error("out of memory");
    return p;
}

void *xrealloc(void *block, size_t old, size_t n) {
    (void)old;
    void *p = realloc(block, n ? n : 1);
    if (!p) runtime_error("out of memory");
    return p;
}

void xfree(void *block, size_t n) {
    (void)n;
    free(block);
}

/* Shortest digits that round-trip, then Anvil's layout (see docs/SPEC.md, "Text of values").
 * out must hold 64 bytes. Mirrors ir::format_f64. */
static int format_f64(double v, char *out) {
    if (isnan(v)) return snprintf(out, 64, "nan");
    if (isinf(v)) return snprintf(out, 64, v < 0 ? "-inf" : "inf");
    char sci[64];
    int prec;
    for (prec = 1; prec <= 17; prec++) {
        snprintf(sci, sizeof sci, "%.*e", prec - 1, v);
        if (strtod(sci, NULL) == v) break;
    }
    /* sci looks like [-]d[.ddd]e[+-]xx */
    char digits[32];
    int nd = 0, neg = 0;
    const char *p = sci;
    if (*p == '-') { neg = 1; p++; }
    while (*p && *p != 'e') { if (*p != '.') digits[nd++] = *p; p++; }
    int exp10 = atoi(p + 1);
    while (nd > 1 && digits[nd - 1] == '0') nd--;
    int n = 0;
    if (neg) out[n++] = '-';
    if (exp10 >= -5 && exp10 < 17) {
        if (exp10 < 0) {
            out[n++] = '0'; out[n++] = '.';
            for (int i = 0; i < -exp10 - 1; i++) out[n++] = '0';
            for (int i = 0; i < nd; i++) out[n++] = digits[i];
        } else {
            int i;
            for (i = 0; i <= exp10; i++) out[n++] = i < nd ? digits[i] : '0';
            out[n++] = '.';
            if (i >= nd) out[n++] = '0';
            for (; i < nd; i++) out[n++] = digits[i];
        }
    } else {
        out[n++] = digits[0];
        out[n++] = '.';
        if (nd == 1) out[n++] = '0';
        for (int i = 1; i < nd; i++) out[n++] = digits[i];
        n += snprintf(out + n, 64 - n, "e%d", exp10);
    }
    out[n] = 0;
    return n;
}

AnvStr *anvil_str_from_f64(double v) {
    char buf[64];
    int n = format_f64(v, buf);
    return str_from(buf, n);
}

/* `stream` 0 is stdout (print), 1 stderr (eprint). */
static FILE *stream_of(int64_t stream) {
    init_stdout();
    return stream ? stderr : stdout;
}

void anvil_print_raw(const AnvStr *s) {
    init_stdout();
    WRITE_BYTES(s->bytes, 1, (size_t)s->len, stdout);
}

void anvil_eprint_raw(const AnvStr *s) {
    FILE *f = stream_of(1);
    WRITE_BYTES(s->bytes, 1, (size_t)s->len, f);
}

void anvil_print_line(const AnvStr *s, int64_t stream) {
    FILE *f = stream_of(stream);
    WRITE_BYTES(s->bytes, 1, (size_t)s->len, f);
    WRITE_CHAR('\n', f);
}

/* print of a number or a bool writes its text straight out: print never allocates. */
void anvil_print_i64(int64_t v, int64_t stream) {
    char buf[32];
    buf[31] = '\n';
    char *start = i64_digits(v, buf + 31);
    WRITE_BYTES(start, 1, (size_t)(buf + sizeof buf - start), stream_of(stream));
}

void anvil_print_bool(int64_t v, int64_t stream) { fputs(v ? "true\n" : "false\n", stream_of(stream)); }

/* `unit` is the text after the digits: "" or " m/s". */
void anvil_print_f64(double v, const AnvStr *unit, int64_t stream) {
    char buf[64];
    int n = format_f64(v, buf);
    FILE *f = stream_of(stream);
    fwrite(buf, 1, (size_t)n, f);
    fwrite(unit->bytes, 1, (size_t)unit->len, f);
    fputc('\n', f);
}

/* ---- the workers of parallel_map ---- */

typedef void (*AnvWorker)(void *f, AnvArr *in, AnvArr *out, int64_t base);

/* How a worker tells the thread waiting for it that it finished or panicked, so that thread
 * sleeps until then rather than polling: a `Sleep(1)` on Windows sleeps a whole timer tick, about
 * 16 ms, which once cost every parallel_map that much however little it did. */
typedef struct {
#ifdef _WIN32
    void *event; /* auto-reset */
#else
    pthread_mutex_t lock;
    pthread_cond_t cond;
    int64_t signals;
#endif
} Wake;

static void wake_init(Wake *w) {
#ifdef _WIN32
    w->event = CreateEventA(NULL, 0, 0, NULL);
    if (!w->event) runtime_error("cannot make an event for the workers");
#else
    pthread_mutex_init(&w->lock, NULL);
    pthread_cond_init(&w->cond, NULL);
    w->signals = 0;
#endif
}

static void wake_signal(Wake *w) {
#ifdef _WIN32
    SetEvent(w->event);
#else
    pthread_mutex_lock(&w->lock);
    w->signals++;
    pthread_cond_signal(&w->cond);
    pthread_mutex_unlock(&w->lock);
#endif
}

/* Waits until a worker signals after `*seen` (a count taken before the caller last looked), or
 * `ms` pass, which only guards against a signal lost some other way. */
static void wake_wait(Wake *w, int64_t *seen, int ms) {
#ifdef _WIN32
    (void)seen;
    WaitForSingleObject(w->event, (unsigned long)ms);
#else
    pthread_mutex_lock(&w->lock);
    if (w->signals == *seen) {
        struct timespec until;
        clock_gettime(CLOCK_REALTIME, &until);
        until.tv_nsec += (long)ms * 1000000L;
        until.tv_sec += until.tv_nsec / 1000000000L;
        until.tv_nsec %= 1000000000L;
        pthread_cond_timedwait(&w->cond, &w->lock, &until);
    }
    *seen = w->signals;
    pthread_mutex_unlock(&w->lock);
#endif
}

static int64_t wake_seen(Wake *w) {
#ifdef _WIN32
    (void)w;
    return 0;
#else
    pthread_mutex_lock(&w->lock);
    int64_t n = w->signals;
    pthread_mutex_unlock(&w->lock);
    return n;
#endif
}

static void wake_free(Wake *w) {
#ifdef _WIN32
    CloseHandle(w->event);
#else
    pthread_cond_destroy(&w->cond);
    pthread_mutex_destroy(&w->lock);
#endif
}

/* One worker's share: the function and elements base.. (shared, frozen while the workers run),
 * and where a panic it met is kept. */
typedef struct {
    AnvWorker work;
    void *f;
    AnvArr *in;
    AnvArr *out;
    int64_t base;
    int64_t done;        /* 1 once finished or parked */
    int64_t panic_index; /* -1: none */
    char *message;
    int64_t message_len;
    int64_t *first_panic; /* the smallest index that panicked so far */
    Wake *wake;           /* signalled once finished or parked */
    int on_caller;        /* run by the thread that called parallel_map: a panic is its own */
    /* The element being worked on, written by its worker for every element: on a cache line of
     * its own, which no worker reading its own Job (the next one's, in `jobs`) shares. */
    char apart[64];
    int64_t current;
    char after[64];
} Job;

static THREAD_LOCAL Job *current_job = NULL;

/* Waits for the thread that is ending the program to end it. */
static void park(void) {
    for (;;) {
#ifdef _WIN32
        Sleep(0xFFFFFFFFul);
#else
        pause();
#endif
    }
}

/* Workers can run out of stack in the same moment: only the first says so. */
static void end_alone(void) {
    static int64_t ending = 0;
    static THREAD_LOCAL int mine = 0;
    if (mine) _Exit(ANVIL_PANIC_EXIT); /* failed while ending: say nothing more */
    mine = 1;
    if (ATOMIC_CAS(&ending, 0, 1) != 0) park();
}

/* A panic in a worker, once its message is kept: stop this thread here without unwinding (the
 * program panics once the other workers are done, with the panic of the smallest index). */
static void worker_stop(void) {
    Job *job = current_job;
    job->panic_index = job->current;
    for (;;) {
        int64_t seen = ATOMIC_ADD(job->first_panic, 0);
        if (job->current >= seen || ATOMIC_CAS(job->first_panic, seen, job->current) == seen) break;
    }
    current_job = NULL;
    Wake *wake = job->wake;
    ATOMIC_SET(&job->done, 1);
    wake_signal(wake);
    park();
}

/* ---- panics and exit ---- */

/* A panic's message arrives in pieces (anvil_core.c). It goes to stderr, or, in a worker, is kept
 * until the workers stop: the only place a panic allocates. */
void panic_start(void) {
    /* The only worker, on the caller's thread: the program panics here, as a loop would. */
    if (current_job && current_job->on_caller) current_job = NULL;
    if (current_job) return;
    end_alone();
    init_stdout();
    fflush(stdout);
    fputs("panic: ", stderr);
}

void panic_write(const char *p, size_t n) {
    Job *job = current_job;
    if (n == 0) return;
    if (!job) {
        fwrite(p, 1, n, stderr);
        return;
    }
    char *grown = realloc(job->message, (size_t)job->message_len + n);
    if (!grown) runtime_error("out of memory");
    memcpy(grown + job->message_len, p, n);
    job->message = grown;
    job->message_len += (int64_t)n;
}

void panic_finish(void) {
    if (current_job) worker_stop();
    fputc('\n', stderr);
    fflush(stderr);
    exit(ANVIL_PANIC_EXIT);
}

/* ---- running out of stack: a panic like any other, where the system would end the program
 * with no word (the text is the interpreter's). It runs on what is kept for it: a stack of its
 * own on POSIX, the room SetThreadStackGuarantee keeps on Windows. */

static void fs_list_report(void);

static void stack_overflow(void) {
    static const char text[] = "panic: stack overflow: calls nested too deeply\n";
    end_alone();
    init_stdout();
    fflush(stdout);
    fwrite(text, 1, sizeof text - 1, stderr);
    fflush(stderr);
    if (mem_measuring) mem_report();
    fs_list_report();
    _Exit(ANVIL_PANIC_EXIT);
}

#define THREAD_STACK ((size_t)64 << 20)
#define STACK_RESERVE ((size_t)64 << 10)

#ifdef _WIN32
static long __stdcall on_exception(void *info) {
    const unsigned long code = **(const unsigned long **)info; /* EXCEPTION_POINTERS, EXCEPTION_RECORD */
    if (code == 0xC00000FDul) stack_overflow();
    return 0; /* look further */
}

static void guard_stack(void) {
    unsigned long reserve = (unsigned long)STACK_RESERVE;
    SetThreadStackGuarantee(&reserve);
}

static void init_stack_guard(void) { AddVectoredExceptionHandler(1, on_exception); }
#else
static THREAD_LOCAL uintptr_t stack_end = 0;

static void on_fault(int sig, siginfo_t *info, void *context) {
    (void)sig;
    (void)context;
    const uintptr_t at = (uintptr_t)info->si_addr;
    /* In or just past the page at the far end of this thread's stack. */
    if (stack_end && at >= stack_end - ((uintptr_t)1 << 20) && at < stack_end + ((uintptr_t)1 << 18)) stack_overflow();
    signal(SIGSEGV, SIG_DFL); /* anything else is what it always was */
}

static void guard_stack(void) {
    char here;
    stack_end = (uintptr_t)&here - THREAD_STACK;
    stack_t alt;
    alt.ss_sp = xmalloc(STACK_RESERVE);
    alt.ss_size = STACK_RESERVE;
    alt.ss_flags = 0;
    if (sigaltstack(&alt, NULL) != 0) runtime_error("cannot set up the stack guard");
}

static void init_stack_guard(void) {
    struct sigaction action;
    memset(&action, 0, sizeof action);
    action.sa_sigaction = on_fault;
    action.sa_flags = SA_SIGINFO | SA_ONSTACK;
    sigemptyset(&action.sa_mask);
    if (sigaction(SIGSEGV, &action, NULL) != 0) runtime_error("cannot set up the stack guard");
}
#endif

/* Called by the generated main after anvil_main returns, so buffered output is never lost. */
/* ---- sampling: `anvil hot` sets ANVIL_SAMPLE to a file, which gets the address `anvil_program` has
 * and then where the program was about every millisecond, in hexadecimal, a line each, with the
 * index of the source line it was on (-1 for none). On Windows a thread stops the main thread to
 * look (it must not allocate: the main thread may hold the heap's lock); elsewhere a profiling
 * timer interrupts whichever thread is running. ---- */

/* A program built with its lines stores here the line of each statement it starts. */
volatile int64_t anvil_hot_line[1] = {-1};

#define SAMPLES_MAX (1 << 21)
static uint64_t *samples = NULL;
static int64_t *sample_lines = NULL;
static volatile int64_t sample_count = 0;
static const char *sample_file = NULL;

static void write_samples(void) {
    FILE *f = fopen(sample_file, "w");
    if (!f) {
        fprintf(stderr, "anvil runtime error: cannot write %s\n", sample_file);
        fflush(stderr);
        _Exit(ANVIL_RUNTIME_ERROR_EXIT);
    }
    fprintf(f, "%llx\n", (unsigned long long)(uintptr_t)&anvil_program);
    for (int64_t i = 0; i < sample_count; i++)
        fprintf(f, "%llx %lld\n", (unsigned long long)samples[i], (long long)sample_lines[i]);
    fclose(f);
}

#ifdef _WIN32
static volatile int64_t sampling_stops = 0, sampling_stopped = 0;

static unsigned __stdcall sample_main(void *main_thread) {
    /* An x64 CONTEXT: its flags at 0x30, the instruction pointer at 0xF8. */
    __declspec(align(16)) static char context[1232];
    void *timer = CreateWaitableTimerExW(NULL, NULL, 2 /* high resolution */, 0x1F0003);
    while (!ATOMIC_ADD(&sampling_stops, 0)) {
        int64_t due = -10000;
        if (timer && SetWaitableTimer(timer, &due, 0, NULL, NULL, 0)) WaitForSingleObject(timer, 100);
        else Sleep(1);
        if (SuspendThread(main_thread) == 0xFFFFFFFFul) break;
        *(unsigned long *)(context + 0x30) = 0x100001; /* CONTEXT_CONTROL */
        int got = GetThreadContext(main_thread, context);
        int64_t line = anvil_hot_line[0];
        ResumeThread(main_thread);
        if (got && sample_count < SAMPLES_MAX) {
            samples[sample_count] = *(uint64_t *)(context + 0xF8);
            sample_lines[sample_count++] = line;
        }
    }
    ATOMIC_SET(&sampling_stopped, 1);
    return 0;
}

static void finish_sampling(void) {
    ATOMIC_SET(&sampling_stops, 1);
    while (!ATOMIC_ADD(&sampling_stopped, 0)) Sleep(1);
    write_samples();
}

static void init_sampling(void) {
    sample_file = getenv("ANVIL_SAMPLE");
    if (!sample_file) return;
    samples = xmalloc(sizeof(uint64_t) * SAMPLES_MAX);
    sample_lines = xmalloc(sizeof(int64_t) * SAMPLES_MAX);
    void *me = OpenThread(0x1FFFFF, 0, GetCurrentThreadId());
    if (!me || !_beginthreadex(NULL, 0, sample_main, me, 0, NULL)) runtime_error("cannot start sampling");
    atexit(finish_sampling);
}
#elif defined(__linux__) && (defined(__x86_64__) || defined(__aarch64__))
static void on_sample(int sig, siginfo_t *info, void *context) {
    (void)sig;
    (void)info;
    ucontext_t *u = context;
    int64_t at = sample_count;
    if (at >= SAMPLES_MAX) return;
    sample_count = at + 1;
    sample_lines[at] = anvil_hot_line[0];
#ifdef __x86_64__
    samples[at] = (uint64_t)u->uc_mcontext.gregs[16]; /* REG_RIP */
#else
    samples[at] = (uint64_t)u->uc_mcontext.pc;
#endif
}

static void finish_sampling(void) {
    struct itimerval off = {{0, 0}, {0, 0}};
    setitimer(ITIMER_PROF, &off, NULL);
    write_samples();
}

static void init_sampling(void) {
    sample_file = getenv("ANVIL_SAMPLE");
    if (!sample_file) return;
    samples = xmalloc(sizeof(uint64_t) * SAMPLES_MAX);
    sample_lines = xmalloc(sizeof(int64_t) * SAMPLES_MAX);
    struct sigaction action;
    memset(&action, 0, sizeof action);
    action.sa_sigaction = on_sample;
    action.sa_flags = SA_SIGINFO | SA_RESTART;
    sigemptyset(&action.sa_mask);
    struct itimerval every = {{0, 1000}, {0, 1000}};
    if (sigaction(SIGPROF, &action, NULL) != 0 || setitimer(ITIMER_PROF, &every, NULL) != 0) runtime_error("cannot start sampling");
    atexit(finish_sampling);
}
#else
static void init_sampling(void) {
    sample_file = getenv("ANVIL_SAMPLE");
    if (sample_file) runtime_error("sampling is not available on this platform");
}
#endif

void anvil_exit(int64_t code) {
    fflush(stdout);
    if (leak_checking && live_objects != 0) {
        char buf[64];
        snprintf(buf, sizeof buf, "%lld objects leaked", (long long)live_objects);
        runtime_error(buf);
    }
    exit((int)code);
}

/* ---- the clock and the random sequence (docs/SPEC.md, Effects) ---- */

/* With ANVIL_CLOCK=virtual (tests and goldens set it), the n-th read gives n milliseconds, as in
 * the interpreter (ir::VIRTUAL_TICK_NS); otherwise reads count from the start of the program. */
static int clock_virtual = 0;
static int64_t clock_reads = 0;
static int64_t clock_start = 0;

static int64_t monotonic_ns(void) {
#ifdef _WIN32
    int64_t count, frequency;
    QueryPerformanceCounter(&count);
    QueryPerformanceFrequency(&frequency);
    return (int64_t)((double)count * (1e9 / (double)frequency));
#else
    struct timespec ts;
    clock_gettime(CLOCK_MONOTONIC, &ts);
    return (int64_t)ts.tv_sec * 1000000000 + (int64_t)ts.tv_nsec;
#endif
}

static void init_clock(void) {
    const char *mode = getenv("ANVIL_CLOCK");
    if (mode && strcmp(mode, "virtual") != 0) runtime_error("ANVIL_CLOCK must be unset or \"virtual\"");
    clock_virtual = mode != NULL;
    clock_start = clock_virtual ? 0 : monotonic_ns();
}

int64_t anvil_clock_ns(void) {
    int64_t reads = clock_reads++;
    if (clock_virtual) return reads * 1000000;
    return monotonic_ns() - clock_start;
}

/* ---- the entry point ---- */

/* Generated: the program's main, or (in a test executable) the test argv[1] names. */

static int saved_argc = 0;
static char **saved_argv = NULL;

/* Test executables leave args() empty: their one argument picks the test. */
static int test_mode = 0;

/* Test executables: `exe N` runs test N. */
int64_t anvil_test_index(void) {
    if (saved_argc != 2) runtime_error("a test executable takes one argument, the index of the test to run");
    char *end;
    long long v = strtoll(saved_argv[1], &end, 10);
    if (*saved_argv[1] == 0 || *end != 0 || v < 0) runtime_error("the test index must be a whole number");
    test_mode = 1;
    return (int64_t)v;
}

void anvil_no_test(int64_t index) {
    char buf[64];
    snprintf(buf, sizeof buf, "no test with index %lld", (long long)index);
    runtime_error(buf);
}

/* ---- input and files (docs/SPEC.md, Input and files) ---- */

AnvArr *anvil_args(const AnvTypeInfo *ti) {
    int64_t n = test_mode || saved_argc < 1 ? 0 : saved_argc - 1;
    AnvArr *out = anvil_arr_new(ti, n);
    for (int64_t i = 1; i <= n; i++) {
        const char *a = saved_argv[i];
        int64_t len = (int64_t)strlen(a);
        if (!utf8_valid((const unsigned char *)a, len)) {
            char buf[64];
            int m = snprintf(buf, sizeof buf, "argument %lld is not UTF-8 text", (long long)i);
            panic_bytes(buf, m);
        }
        *(AnvStr **)anvil_arr_push_slot(out) = str_from(a, len);
    }
    return out;
}

/* The next line of stdin without "\n" or "\r\n"; NULL at the end. Mirrors the interpreter. */
static void init_stdin(void) {
    static int ready = 0;
    if (!ready) {
        ready = 1;
#ifdef _WIN32
        _setmode(_fileno(stdin), _O_BINARY);
#endif
    }
    init_stdout();
    fflush(stdout); /* a prompt shows before the program waits */
}

/* The size of a file just opened, or 0 when it cannot say. Not for stdin: moving around in it can
 * lose what is buffered. */
static size_t size_to_read(FILE *f) {
    int64_t end = 0;
#ifdef _WIN32
    if (_fseeki64(f, 0, SEEK_END) == 0) end = _ftelli64(f);
    if (_fseeki64(f, 0, SEEK_SET) != 0) runtime_error("cannot rewind a file");
#else
    if (fseeko(f, 0, SEEK_END) == 0) end = (int64_t)ftello(f);
    if (fseeko(f, 0, SEEK_SET) != 0) runtime_error("cannot rewind a file");
#endif
    clearerr(f);
    return end > 0 ? (size_t)end : 0;
}

/* All that is left to read from `f` as new text, read straight into it: with `expected` right, no
 * growing, and no second copy of what may be most of the program's memory. */
static AnvStr *read_rest(FILE *f, size_t expected) {
    size_t cap = expected ? expected + 1 : 4096, len = 0;
    AnvStr *s = xmalloc(sizeof(AnvStr) + cap + 1);
    for (;;) {
        if (len == cap) {
            cap *= 2;
            AnvStr *grown = realloc(s, sizeof(AnvStr) + cap + 1);
            if (!grown) runtime_error("out of memory");
            s = grown;
        }
        size_t got = fread(s->bytes + len, 1, cap - len, f);
        len += got;
        if (got == 0) break;
    }
    /* Too small for the pools' sizes to matter only above their largest: anvil_release frees those. */
    if (sizeof(AnvStr) + len + 1 <= POOL_LARGEST) {
        AnvStr *small = str_from(s->bytes, (int64_t)len);
        free(s);
        return small;
    }
    s->rc = 1;
    s->kind = KIND_STR;
    s->len = (int64_t)len;
    s->bytes[len] = 0;
    mem_object((int64_t)sizeof(AnvStr) + (int64_t)len + 1);
    COUNT_OBJECTS(1);
    return s;
}

AnvStr *anvil_read_stdin(void) {
    init_stdin();
    fflush(stdout); /* a prompt shows before the program waits */
    return read_rest(stdin, 0);
}

AnvStr *anvil_read_line(const AnvStr *message) {
    init_stdin();
    size_t cap = 128, len = 0;
    char *buf = xmalloc(cap);
    int c;
    while ((c = getc(stdin)) != EOF) {
        if (len == cap) {
            cap *= 2;
            char *grown = realloc(buf, cap);
            if (!grown) runtime_error("out of memory");
            buf = grown;
        }
        buf[len++] = (char)c;
        if (c == '\n') break;
    }
    if (len == 0) {
        free(buf);
        return NULL;
    }
    if (buf[len - 1] == '\n') {
        len--;
        if (len > 0 && buf[len - 1] == '\r') len--;
    }
    if (!utf8_valid((const unsigned char *)buf, (int64_t)len)) {
        free(buf);
        anvil_panic(message);
    }
    AnvStr *s = str_from(buf, (int64_t)len);
    free(buf);
    return s;
}

/* With ANVIL_FS=memory (tests and goldens set it) writes are kept here for the run and read back
 * by the same path, as in the interpreter; the disk is only read. */
typedef struct {
    char *key;
    char *text;
    int64_t len;
} MemFile;

static int fs_memory = 0;
static MemFile *mem_files = NULL;
static int64_t mem_count = 0, mem_cap = 0;

/* The FileError variant of the last failed read_file or write_file (ir::FILE_ERRORS). */
enum { FILE_NOT_FOUND = 0, FILE_IS_DIRECTORY = 1, FILE_DENIED = 2, FILE_NOT_TEXT = 3, FILE_FAILED = 4 };
static int64_t last_file_error = 0;

int64_t anvil_file_error(void) { return last_file_error; }

/* With ANVIL_FS_LIST too (goldens set it), the files written in memory are listed in that file at
 * exit, one a line: the length, the FNV-1a hash in 16 hex digits, and the path (ir::fnv64). */
static const char *fs_list_file = NULL;

static uint64_t fnv64(const char *p, int64_t len) {
    uint64_t h = 0xcbf29ce484222325ULL;
    for (int64_t i = 0; i < len; i++) {
        h ^= (unsigned char)p[i];
        h *= 0x100000001b3ULL;
    }
    return h;
}

static void fs_list_report(void) {
    if (!fs_list_file) return;
    FILE *f = fopen(fs_list_file, "wb");
    if (!f) return;
    for (int64_t i = 0; i < mem_count; i++) {
        fprintf(f, "%lld %016llx %s\n", (long long)mem_files[i].len,
                (unsigned long long)fnv64(mem_files[i].text, mem_files[i].len), mem_files[i].key);
    }
    fclose(f);
}

static void init_files(void) {
    const char *mode = getenv("ANVIL_FS");
    if (mode && strcmp(mode, "memory") != 0) runtime_error("ANVIL_FS must be unset or \"memory\"");
    fs_memory = mode != NULL;
    fs_list_file = getenv("ANVIL_FS_LIST");
    if (fs_list_file) {
        if (!fs_memory) runtime_error("ANVIL_FS_LIST needs ANVIL_FS=memory");
        atexit(fs_list_report);
    }
}

/* A NUL-terminated copy of the path; `\` read as `/` when `key` (ir::memory_file_key). */
static char *path_copy(const AnvStr *p, int key) {
    char *s = xmalloc((size_t)p->len + 1);
    for (int64_t i = 0; i < p->len; i++) s[i] = key && p->bytes[i] == '\\' ? '/' : p->bytes[i];
    s[p->len] = 0;
    return s;
}

static MemFile *mem_find(const char *key, int64_t key_len) {
    for (int64_t i = 0; i < mem_count; i++)
        if ((int64_t)strlen(mem_files[i].key) == key_len && memcmp(mem_files[i].key, key, (size_t)key_len) == 0)
            return &mem_files[i];
    return NULL;
}

#ifdef _WIN32
/* Paths are UTF-8 in Anvil and UTF-16 to Windows. */
static wchar_t *wide(const char *s) {
    int n = MultiByteToWideChar(65001 /* CP_UTF8 */, 0, s, -1, NULL, 0);
    wchar_t *w = xmalloc(sizeof(wchar_t) * (size_t)(n > 0 ? n : 1));
    if (n <= 0 || MultiByteToWideChar(65001, 0, s, -1, w, n) <= 0) w[0] = 0;
    return w;
}
#endif

static int is_directory(const char *path, int64_t len) {
    if ((int64_t)strlen(path) != len) return 0; /* a NUL in the path names nothing */
#ifdef _WIN32
    wchar_t *w = wide(path);
    unsigned long attrs = GetFileAttributesW(w);
    free(w);
    return attrs != 0xFFFFFFFFul && (attrs & 0x10 /* FILE_ATTRIBUTE_DIRECTORY */) != 0;
#else
    struct stat st;
    return stat(path, &st) == 0 && S_ISDIR(st.st_mode);
#endif
}

static FILE *open_file(const char *path, int64_t len, int write) {
    if ((int64_t)strlen(path) != len) {
        errno = EINVAL;
        return NULL;
    }
#ifdef _WIN32
    wchar_t *w = wide(path);
    FILE *f = _wfopen(w, write ? L"wb" : L"rb");
    free(w);
    return f;
#else
    return fopen(path, write ? "wb" : "rb");
#endif
}

static int64_t errno_file_error(void) {
    if (errno == ENOENT) return FILE_NOT_FOUND;
    if (errno == EACCES || errno == EPERM) return FILE_DENIED;
    return FILE_FAILED;
}

/* The whole file; NULL with last_file_error set when it fails. With `text`, it must be UTF-8. */
static AnvStr *read_any(const AnvStr *path, int text) {
    if (path->len == 0) {
        last_file_error = FILE_NOT_FOUND;
        return NULL;
    }
    if (fs_memory) {
        char *key = path_copy(path, 1);
        MemFile *m = mem_find(key, path->len);
        free(key);
        if (m) {
            if (text && !utf8_valid((const unsigned char *)m->text, m->len)) {
                last_file_error = FILE_NOT_TEXT;
                return NULL;
            }
            return str_from(m->text, m->len);
        }
    }
    char *p = path_copy(path, 0);
    if (is_directory(p, path->len)) {
        free(p);
        last_file_error = FILE_IS_DIRECTORY;
        return NULL;
    }
    FILE *f = open_file(p, path->len, 0);
    free(p);
    if (!f) {
        last_file_error = errno_file_error();
        return NULL;
    }
    AnvStr *s = read_rest(f, size_to_read(f));
    int failed = ferror(f);
    fclose(f);
    if (failed) last_file_error = FILE_FAILED;
    else if (text && !utf8_valid((const unsigned char *)s->bytes, s->len)) last_file_error = FILE_NOT_TEXT;
    else return s;
    anvil_release((AnvObj *)s);
    return NULL;
}

AnvStr *anvil_read_file(const AnvStr *path) { return read_any(path, 1); }

AnvStr *anvil_read_bytes(const AnvStr *path) { return read_any(path, 0); }

AnvStr *anvil_f64_fixed(double v, int64_t n, const AnvStr *message) {
    if (n < 0 || n > 17) anvil_panic(message);
    if (isnan(v)) return str_from("nan", 3);
    if (isinf(v)) return v > 0 ? str_from("inf", 3) : str_from("-inf", 4);
    char small[64];
    int len = snprintf(small, sizeof small, "%.*f", (int)n, v);
    if (len < (int)sizeof small) return str_from(small, len);
    char *big = xmalloc((size_t)len + 1);
    snprintf(big, (size_t)len + 1, "%.*f", (int)n, v);
    AnvStr *s = str_from(big, len);
    free(big);
    return s;
}

/* ---- parallel_map: a map on worker threads, with the result of a map in order ---- */

/* What the workers share is frozen while they run, not copied for each: a count c is kept as
 * -(1 + c). The generated code changes only positive counts itself and hands the rest to the
 * runtime, which changes a frozen count atomically (-1 stays static data's). Copy-on-write sees
 * such an object shared, as it is, so no worker changes it in place. Afterwards each count is
 * put back, with the references the workers kept or gave up. */
typedef struct {
    AnvObj **items;
    int64_t len, cap;
} Frozen;

static void freeze_one(AnvObj *o, Frozen *fz) {
    if (!o || o->rc <= 0) return; /* static, or frozen already */
    o->rc = -1 - o->rc;
    if (fz->len == fz->cap) {
        fz->cap = fz->cap ? fz->cap * 2 : 64;
        AnvObj **grown = realloc(fz->items, sizeof(AnvObj *) * (size_t)fz->cap);
        if (!grown) runtime_error("out of memory");
        fz->items = grown;
    }
    fz->items[fz->len++] = o;
}

/* Freezes `o` and everything it holds, by a list rather than recursion, which deep values
 * would run out of stack for. */
static void freeze(AnvObj *o, Frozen *fz) {
    int64_t from = fz->len;
    freeze_one(o, fz);
    for (int64_t at = from; at < fz->len; at++) {
        AnvObj *x = fz->items[at];
        /* In key order now, while one thread has it: a worker reading its keys would settle it,
         * and two settling one map at once free its elements under each other. */
        if (KIND_OF(x) == KIND_MAP) anvil_map_settle((AnvArr *)x);
        if (KIND_OF(x) == KIND_ARR || KIND_OF(x) == KIND_MAP) {
            const AnvArr *a = (const AnvArr *)x;
            for (int64_t i = 0; a->ti->nptrs && i < a->len; i++) {
                char *elem = a->data + i * a->ti->elem_size;
                for (int64_t k = 0; k < a->ti->nptrs; k++) freeze_one(*(AnvObj **)(elem + a->ti->offsets[k]), fz);
            }
        } else if (x->kind == KIND_FN) {
            const AnvFn *f = (const AnvFn *)x;
            for (int64_t k = 0; k < f->ti->nptrs; k++) freeze_one(*(AnvObj **)(f->env + f->ti->offsets[k]), fz);
        }
    }
}

static void thaw(Frozen *fz) {
    for (int64_t i = 0; i < fz->len; i++) fz->items[i]->rc = -1 - fz->items[i]->rc;
    free(fz->items);
}

/* Elements from..to of `a`, sharing them (one more reference each). */
static AnvArr *slice_shared(const AnvArr *a, int64_t from, int64_t to) {
    AnvArr *part = anvil_arr_new(a->ti, to - from);
    part->len = to - from;
    if (part->len) memcpy(part->data, a->data + from * a->ti->elem_size, (size_t)(part->len * a->ti->elem_size));
    retain_elements(part);
    return part;
}

/* Called by the generated worker before element j of its share: 0 when an element before it
 * has panicked, so this one need not run. Every worker calls it for every element, so it takes no
 * lock: a locked read of the one `first_panic` all of them share made each element's call wait
 * on the others' (4 million trivial elements took 3.8 s of processor time on 12 workers, 0.3 s on
 * one). A worker that reads `first_panic` a moment late runs one more element, as one that read
 * it just before the panic would. */
int64_t anvil_parallel_at(int64_t j) {
    Job *job = current_job;
    int64_t i = job->base + j;
    if (i > ATOMIC_LOAD(job->first_panic)) return 0;
    ATOMIC_STORE(&job->current, i);
    return 1;
}

#ifdef _WIN32
#define THREAD_MAIN(name) static unsigned __stdcall name(void *arg)
#else
#define THREAD_MAIN(name) static void *name(void *arg)
#endif

/* Ends a job: the waiting thread is told after its Job is last read, as it may free it then. */
static void job_done(Job *job) {
    Wake *wake = job->wake;
    ATOMIC_SET(&job->done, 1);
    wake_signal(wake);
}

/* A thread started for one job: a parallel_map called from inside a worker. */
THREAD_MAIN(job_main) {
    Job *job = arg;
    current_job = job;
    guard_stack();
    job->work(job->f, job->in, job->out, job->base);
    current_job = NULL;
    pool_give_back();
    job_done(job);
    return 0;
}

static void start_thread(void *arg, int helper);

/* The threads a parallel_map from outside the workers hands its jobs to: started as first
 * needed and kept, so a call costs a hand-over rather than starting threads (about 3 ms a call
 * on Windows, which a program calling it once a generation pays every generation). */
typedef struct {
    Wake wake;   /* signalled when a job is handed over */
    int64_t job; /* the Job handed over, as an address; 0 while idle */
} Helper;

static Helper *helpers[64];
static int64_t helper_count = 0;
static Wake helpers_done; /* signalled by a helper once its job is finished or parked */

THREAD_MAIN(helper_main) {
    Helper *h = arg;
    guard_stack();
    int64_t seen = wake_seen(&h->wake);
    for (;;) {
        Job *job = (Job *)(intptr_t)ATOMIC_ADD(&h->job, 0);
        if (!job) {
            wake_wait(&h->wake, &seen, 1000);
            continue;
        }
        current_job = job;
        job->work(job->f, job->in, job->out, job->base);
        current_job = NULL;
        /* Idle before done: once done, the next call may hand this helper another job. */
        ATOMIC_SET(&h->job, 0);
        job_done(job);
    }
#ifndef _WIN32
    return NULL; /* never reached; gcc asks for it all the same (-Wreturn-type) */
#endif
}

/* Helpers 0..n-1, started as needed. Only the main thread calls this. */
static void need_helpers(int64_t n) {
    if (helper_count == 0) wake_init(&helpers_done);
    while (helper_count < n) {
        Helper *h = xmalloc(sizeof(Helper));
        wake_init(&h->wake);
        h->job = 0;
        helpers[helper_count++] = h;
        start_thread(h, 1);
    }
}

static void start_thread(void *arg, int helper) {
    /* Before the thread exists, so it never sees the pool of the one thread that ran till now. */
    threads_started = 1;
#ifdef _WIN32
    uintptr_t h = _beginthreadex(NULL, (unsigned)(64u << 20), helper ? helper_main : job_main, arg, 0x10000 /* reserve */, NULL);
    if (h == 0) runtime_error("cannot start a worker thread");
    CloseHandle((void *)h);
#else
    pthread_attr_t attr;
    pthread_t thread;
    if (pthread_attr_init(&attr) != 0 || pthread_attr_setstacksize(&attr, (size_t)64 << 20) != 0 ||
        pthread_attr_setdetachstate(&attr, PTHREAD_CREATE_DETACHED) != 0 ||
        pthread_create(&thread, &attr, helper ? helper_main : job_main, arg) != 0)
        runtime_error("cannot start a worker thread");
    pthread_attr_destroy(&attr);
#endif
}

/* Workers to start: ANVIL_THREADS when set (1..=64), else the machine's processors (at most 64). */
static int64_t thread_count(void) {
    const char *given = getenv("ANVIL_THREADS");
    if (given) {
        char *end;
        long long v = strtoll(given, &end, 10);
        if (*given == 0 || *end != 0 || v < 1 || v > 64) runtime_error("ANVIL_THREADS must be a whole number in 1..=64");
        return v;
    }
#ifdef _WIN32
    int64_t n = (int64_t)GetActiveProcessorCount(0xFFFF);
#else
    int64_t n = (int64_t)sysconf(_SC_NPROCESSORS_ONLN);
#endif
    return n < 1 ? 1 : n > 64 ? 64 : n;
}

AnvArr *anvil_parallel_map(AnvArr *in, void *f, const AnvTypeInfo *out_ti, AnvWorker work) {
    int64_t n = in->len;
    AnvArr *out = anvil_arr_new(out_ti, n);
    if (n) memset(out->data, 0, (size_t)(n * out_ti->elem_size));
    out->len = n;
    if (n == 0) return out;
    int64_t workers = thread_count();
    if (workers > n) workers = n;
    Job *jobs = xmalloc(sizeof(Job) * (size_t)workers);
    int64_t first_panic = INT64_MAX;
    /* One worker runs on the calling thread, so `anvil hot` (which samples the main thread on
     * Windows) sees the work, and nothing waits on a hand-over. */
    int on_caller = workers == 1;
    /* A worker can itself call parallel_map: it starts threads of its own and waits for them like
     * the main thread does, since the helpers may all be busy with the call it is part of. */
    Job *outer = current_job;
    current_job = NULL;
    Wake own;
    Wake *wake = &helpers_done;
    if (on_caller) {
        wake = NULL;
    } else if (outer) {
        wake_init(&own);
        wake = &own;
    } else {
        need_helpers(workers);
    }
    Frozen frozen = {NULL, 0, 0};
    freeze((AnvObj *)f, &frozen);
    for (int64_t i = 0; in->ti->nptrs && i < n; i++) {
        char *elem = in->data + i * in->ti->elem_size;
        for (int64_t k = 0; k < in->ti->nptrs; k++) freeze(*(AnvObj **)(elem + in->ti->offsets[k]), &frozen);
    }
    for (int64_t k = 0; k < workers; k++) {
        int64_t lo = n * k / workers, hi = n * (k + 1) / workers;
        anvil_retain((AnvObj *)f);
        Job job = {.work = work, .f = f, .in = slice_shared(in, lo, hi), .out = out, .base = lo, .current = lo,
                   .done = 0, .panic_index = -1, .message = NULL, .message_len = 0, .first_panic = &first_panic,
                   .wake = wake, .on_caller = on_caller};
        jobs[k] = job;
    }
    if (on_caller) {
        current_job = &jobs[0];
        work(f, jobs[0].in, out, 0);
        current_job = outer;
        thaw(&frozen);
        anvil_release((AnvObj *)jobs[0].in);
        anvil_release((AnvObj *)jobs[0].f);
        free(jobs);
        return out;
    }
    int64_t seen = wake_seen(wake);
    for (int64_t k = 0; k < workers; k++) {
        if (outer) {
            start_thread(&jobs[k], 0);
        } else {
            ATOMIC_SET(&helpers[k]->job, (int64_t)(intptr_t)&jobs[k]);
            wake_signal(&helpers[k]->wake);
        }
    }
    /* Wait until every worker is finished or parked, or works past an element that panicked
     * (what it would do no longer counts: a loop would have stopped at that panic). */
    for (;;) {
        int64_t panicked = ATOMIC_ADD(&first_panic, 0), waiting = 0;
        for (int64_t k = 0; k < workers; k++)
            if (!ATOMIC_ADD(&jobs[k].done, 0) && ATOMIC_ADD(&jobs[k].current, 0) <= panicked) waiting++;
        if (waiting == 0) break;
        if (panicked == INT64_MAX) {
            /* Until a panic, only a worker finishing changes anything: sleep until one does. */
            wake_wait(wake, &seen, 50);
        } else {
            /* After one, a worker moving past the panicked element counts too, which nothing
             * signals: look again shortly. */
#ifdef _WIN32
            Sleep(1);
#else
            struct timespec ms = {0, 1000000};
            nanosleep(&ms, NULL);
#endif
        }
    }
    current_job = outer;
    /* Every worker is finished, or parked past a panic that ends the program below. */
    thaw(&frozen);
    const Job *failed = NULL;
    for (int64_t k = 0; k < workers; k++)
        if (jobs[k].panic_index >= 0 && (!failed || jobs[k].panic_index < failed->panic_index)) failed = &jobs[k];
    /* Workers past the panic may still run; exit ends them (and its Wake with them). */
    if (failed) panic_bytes(failed->message, failed->message_len);
    if (outer) wake_free(&own);
    for (int64_t k = 0; k < workers; k++) {
        anvil_release((AnvObj *)jobs[k].in);
        anvil_release((AnvObj *)jobs[k].f);
    }
    free(jobs);
    return out;
}

/* Whether the directory a path goes in exists (a path without one goes in the working directory). */
static int parent_exists(const char *path, int64_t len) {
    int64_t cut = -1;
    for (int64_t i = 0; i < len; i++) {
        if (path[i] == '/') cut = i;
#ifdef _WIN32
        if (path[i] == '\\') cut = i;
#endif
    }
    if (cut < 0) return 1;
    if (cut == 0) return 1; /* the root */
    char *dir = xmalloc((size_t)cut + 1);
    memcpy(dir, path, (size_t)cut);
    dir[cut] = 0;
    int yes = is_directory(dir, cut);
    free(dir);
    return yes;
}

/* Replaces the file's contents: the bytes written, or -1 with last_file_error set. */
int64_t anvil_write_file(const AnvStr *path, const AnvStr *text) {
    if (path->len == 0) {
        last_file_error = FILE_NOT_FOUND;
        return -1;
    }
    char *p = path_copy(path, 0);
    if (is_directory(p, path->len)) {
        free(p);
        last_file_error = FILE_IS_DIRECTORY;
        return -1;
    }
    if (fs_memory) {
        int there = parent_exists(p, path->len);
        free(p);
        if (!there) {
            last_file_error = FILE_NOT_FOUND;
            return -1;
        }
        char *key = path_copy(path, 1);
        char *copy = xmalloc((size_t)text->len + 1);
        memcpy(copy, text->bytes, (size_t)text->len);
        MemFile *m = mem_find(key, path->len);
        if (m) {
            free(key);
            free(m->text);
        } else {
            if (mem_count == mem_cap) {
                mem_cap = mem_cap ? mem_cap * 2 : 8;
                MemFile *grown = realloc(mem_files, sizeof(MemFile) * (size_t)mem_cap);
                if (!grown) runtime_error("out of memory");
                mem_files = grown;
            }
            m = &mem_files[mem_count++];
            m->key = key;
        }
        m->text = copy;
        m->len = text->len;
        return text->len;
    }
    FILE *f = open_file(p, path->len, 1);
    free(p);
    if (!f) {
        last_file_error = errno_file_error();
        return -1;
    }
    size_t put = fwrite(text->bytes, 1, (size_t)text->len, f);
    int closed = fclose(f);
    if (put != (size_t)text->len || closed != 0) {
        last_file_error = FILE_FAILED;
        return -1;
    }
    return text->len;
}

static int64_t digits_at(const AnvStr *s, int64_t i) {
    int64_t start = i;
    while (i < s->len && s->bytes[i] >= '0' && s->bytes[i] <= '9') i++;
    return i - start;
}

double anvil_str_parse_f64(const AnvStr *s) {
    parse_ok = 0;
    int64_t i = s->len > 0 && s->bytes[0] == '-' ? 1 : 0;
    int64_t n = digits_at(s, i);
    if (n == 0) return 0.0;
    i += n;
    if (i < s->len && s->bytes[i] == '.') {
        n = digits_at(s, i + 1);
        if (n == 0) return 0.0;
        i += 1 + n;
    }
    if (i < s->len && (s->bytes[i] == 'e' || s->bytes[i] == 'E')) {
        i++;
        if (i < s->len && (s->bytes[i] == '+' || s->bytes[i] == '-')) i++;
        n = digits_at(s, i);
        if (n == 0) return 0.0;
        i += n;
    }
    if (i != s->len) return 0.0;
    char *text = path_copy(s, 0);
    double v = strtod(text, NULL);
    free(text);
    if (!isfinite(v)) return 0.0;
    parse_ok = 1;
    return v;
}

/* ---- the system: exit, env and list_dir (docs/SPEC.md, Input and files) ---- */

/* Same texts as ir::exit_message and ir::exit_in_test_message. No leak check: the program's
 * objects are alive when it stops. */
void anvil_exit_now(int64_t code, const AnvStr *site) {
    char buf[512];
    int len = -1;
    if (test_mode)
        len = snprintf(buf, sizeof buf, "exit(%lld) in a test at %.*s; a test ends by returning", (long long)code,
                       (int)site->len, site->bytes);
    else if (code < 0 || code > 255)
        len = snprintf(buf, sizeof buf, "exit(%lld) is outside the exit code range 0..=255 at %.*s", (long long)code,
                       (int)site->len, site->bytes);
    if (len >= 0) {
        if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
        panic_bytes(buf, len);
    }
    init_stdout();
    fflush(stdout);
    fflush(stderr);
    exit((int)code);
}

/* The variable's value, NULL when unset, not UTF-8, or named ANVIL_ (ir::RESERVED_ENV_PREFIX). */
AnvStr *anvil_env(const AnvStr *name) {
    if (name->len == 0 || (name->len >= 6 && memcmp(name->bytes, "ANVIL_", 6) == 0)) return NULL;
    char *n = path_copy(name, 0);
    if ((int64_t)strlen(n) != name->len) {
        free(n);
        return NULL;
    }
#ifdef _WIN32
    wchar_t *w = wide(n);
    free(n);
    const wchar_t *v = _wgetenv(w);
    free(w);
    if (!v) return NULL;
    int len = WideCharToMultiByte(65001, 0, v, -1, NULL, 0, NULL, NULL);
    if (len <= 0) return NULL;
    char *u = xmalloc((size_t)len);
    WideCharToMultiByte(65001, 0, v, -1, u, len, NULL, NULL);
    AnvStr *s = str_from(u, len - 1);
    free(u);
    return s;
#else
    const char *v = getenv(n);
    free(n);
    if (!v || !utf8_valid((const unsigned char *)v, (int64_t)strlen(v))) return NULL;
    return str_from(v, (int64_t)strlen(v));
#endif
}

static int exists(const char *path, int64_t len) {
    if ((int64_t)strlen(path) != len) return 0;
#ifdef _WIN32
    wchar_t *w = wide(path);
    unsigned long attrs = GetFileAttributesW(w);
    free(w);
    return attrs != 0xFFFFFFFFul;
#else
    struct stat st;
    return stat(path, &st) == 0;
#endif
}

static int by_bytes(const void *a, const void *b) {
    return (int)anvil_str_cmp(*(AnvStr *const *)a, *(AnvStr *const *)b);
}

/* Appends `name` unless it is there already. */
static void add_name(AnvArr *out, const char *name, int64_t len) {
    for (int64_t i = 0; i < out->len; i++) {
        const AnvStr *s = *(AnvStr **)(out->data + i * 8);
        if (s->len == len && memcmp(s->bytes, name, (size_t)len) == 0) return;
    }
    *(AnvStr **)anvil_arr_push_slot(out) = str_from(name, len);
}

/* The names in a directory, sorted bytewise, NULL with last_file_error set when it fails. With
 * writes in memory, the files this run wrote into it too (as the interpreter's list_dir). */
AnvArr *anvil_list_dir(const AnvStr *path, const AnvTypeInfo *ti) {
    if (path->len == 0) {
        last_file_error = FILE_NOT_FOUND;
        return NULL;
    }
    char *p = path_copy(path, 0);
    if (exists(p, path->len) && !is_directory(p, path->len)) {
        free(p);
        last_file_error = 5; /* NotDirectory */
        return NULL;
    }
    AnvArr *out = anvil_arr_new(ti, 8);
#ifdef _WIN32
    char *pattern = xmalloc((size_t)path->len + 3);
    memcpy(pattern, p, (size_t)path->len);
    memcpy(pattern + path->len, "\\*", 3);
    wchar_t *w = wide(pattern);
    free(pattern);
    struct _wfinddata64_t fd;
    intptr_t h = (int64_t)strlen(p) == path->len ? _wfindfirst64(w, &fd) : -1;
    free(w);
    if (h == -1) {
        last_file_error = errno_file_error();
        free(p);
        anvil_release((AnvObj *)out);
        return NULL;
    }
    do {
        if (wcscmp(fd.name, L".") == 0 || wcscmp(fd.name, L"..") == 0) continue;
        int len = WideCharToMultiByte(65001, 0, fd.name, -1, NULL, 0, NULL, NULL);
        char *u = xmalloc((size_t)(len > 0 ? len : 1));
        if (len <= 0 || WideCharToMultiByte(65001, 0, fd.name, -1, u, len, NULL, NULL) <= 0) len = 1, u[0] = 0;
        add_name(out, u, len - 1);
        free(u);
    } while (_wfindnext64(h, &fd) == 0);
    _findclose(h);
#else
    DIR *d = (int64_t)strlen(p) == path->len ? opendir(p) : NULL;
    if (!d) {
        last_file_error = errno_file_error();
        free(p);
        anvil_release((AnvObj *)out);
        return NULL;
    }
    struct dirent *e;
    while ((e = readdir(d)) != NULL) {
        if (strcmp(e->d_name, ".") == 0 || strcmp(e->d_name, "..") == 0) continue;
        int64_t len = (int64_t)strlen(e->d_name);
        if (!utf8_valid((const unsigned char *)e->d_name, len)) {
            closedir(d);
            free(p);
            anvil_release((AnvObj *)out);
            last_file_error = FILE_NOT_TEXT;
            return NULL;
        }
        add_name(out, e->d_name, len);
    }
    closedir(d);
#endif
    free(p);
    if (fs_memory) {
        char *dir = path_copy(path, 1);
        int64_t dl = path->len;
        while (dl > 0 && dir[dl - 1] == '/') dl--;
        int dot = dl == 1 && dir[0] == '.';
        for (int64_t i = 0; i < mem_count; i++) {
            const char *k = mem_files[i].key;
            int64_t kl = (int64_t)strlen(k);
            const char *name = k;
            if (!dot) {
                if (kl <= dl + 1 || memcmp(k, dir, (size_t)dl) != 0 || k[dl] != '/') continue;
                name = k + dl + 1;
            }
            if (*name && !strchr(name, '/')) add_name(out, name, (int64_t)strlen(name));
        }
        free(dir);
    }
    qsort(out->data, (size_t)out->len, 8, by_bytes);
    return out;
}

#ifdef _WIN32
/* The linker gives the main thread 64 MiB of stack (/STACK). wmain: arguments arrive as UTF-16
 * and are kept as UTF-8. */
int wmain(int argc, wchar_t **wargv) {
    char **argv = xmalloc(sizeof(char *) * ((size_t)argc + 1));
    for (int i = 0; i < argc; i++) {
        int n = WideCharToMultiByte(65001 /* CP_UTF8 */, 0, wargv[i], -1, NULL, 0, NULL, NULL);
        argv[i] = xmalloc((size_t)(n > 0 ? n : 1));
        if (n <= 0 || WideCharToMultiByte(65001, 0, wargv[i], -1, argv[i], n, NULL, NULL) <= 0) argv[i][0] = 0;
    }
    argv[argc] = NULL;
    saved_argc = argc;
    saved_argv = argv;
    init_clock();
    init_files();
    init_measure();
    init_sampling();
    init_stack_guard();
    guard_stack();
    anvil_program();
    return 0;
}
#else
static void *run_program(void *unused) {
    (void)unused;
    guard_stack();
    anvil_program();
    return NULL;
}

/* The main thread's stack is the process limit (often 8 MiB), so the program runs on a thread
 * with 64 MiB, as on Windows: deep recursion behaves alike on every platform. */
int main(int argc, char **argv) {
    saved_argc = argc;
    saved_argv = argv;
    init_clock();
    init_files();
    init_measure();
    init_sampling();
    init_stack_guard();
    pthread_attr_t attr;
    pthread_t thread;
    if (pthread_attr_init(&attr) != 0 || pthread_attr_setstacksize(&attr, (size_t)64 << 20) != 0 ||
        pthread_create(&thread, &attr, run_program, NULL) != 0)
        runtime_error("cannot start the program's thread");
    pthread_join(thread, NULL);
    return 0;
}
#endif
