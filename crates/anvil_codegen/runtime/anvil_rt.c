/* Anvil runtime: the only code a compiled Anvil program links besides the C runtime.
 * Text formatting here has twins in anvil_front (ir.rs); the parity tests keep them identical.
 *
 * Heap objects (str, arrays and maps; a map is an array of key-value elements, see Maps below)
 * are reference counted. The layout is shared with the code
 * generator (anvil_codegen/src/lib.rs): rc at offset 0, kind at 8, length at 16; arrays keep
 * their capacity at 24, element layout at 32 and element storage at 40, which for a small array
 * made at its full size is the object's own end (above its kind's low byte, the kind field keeps
 * how many bytes the object has there). Static strings have
 * rc -1 and are never freed. Functions taking objects borrow them; returned objects are owned. */
#define _CRT_SECURE_NO_WARNINGS
#ifndef _WIN32
#define _POSIX_C_SOURCE 200809L /* clock_gettime */
#define _XOPEN_SOURCE 700       /* sigaltstack, SA_ONSTACK */
#define _DEFAULT_SOURCE         /* fwrite_unlocked */
#endif
#ifdef _MSC_VER
#pragma warning(disable : 4200) /* flexible array members are standard C99 */
#endif
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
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
#include <intrin.h>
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
#define ATOMIC_ADD(p, v) _InterlockedExchangeAdd64((volatile long long *)(p), (v))
#define ATOMIC_CAS(p, expected, desired) _InterlockedCompareExchange64((volatile long long *)(p), (desired), (expected))
#define ATOMIC_SET(p, v) _InterlockedExchange64((volatile long long *)(p), (v))
/* A read and a write no other thread's RMW waits on: on x64 a volatile access is an acquire load
 * or a release store (/volatile:ms), and takes no lock. */
#define ATOMIC_LOAD(p) (*(volatile const long long *)(p))
#define ATOMIC_STORE(p, v) (*(volatile long long *)(p) = (v))
#define THREAD_LOCAL __declspec(thread)
#else
#include <time.h>
#include <sys/stat.h>
#include <dirent.h>
#include <pthread.h>
#include <signal.h>
#include <unistd.h>
#include <sys/time.h>
#include <ucontext.h>
#define ATOMIC_ADD(p, v) __atomic_fetch_add((p), (v), __ATOMIC_SEQ_CST)
static int64_t atomic_cas(int64_t *p, int64_t expected, int64_t desired) {
    __atomic_compare_exchange_n(p, &expected, desired, 0, __ATOMIC_SEQ_CST, __ATOMIC_SEQ_CST);
    return expected;
}
#define ATOMIC_CAS(p, expected, desired) atomic_cas((p), (expected), (desired))
#define ATOMIC_SET(p, v) __atomic_store_n((p), (v), __ATOMIC_SEQ_CST)
#define ATOMIC_LOAD(p) __atomic_load_n((p), __ATOMIC_ACQUIRE)
#define ATOMIC_STORE(p, v) __atomic_store_n((p), (v), __ATOMIC_RELEASE)
#define THREAD_LOCAL _Thread_local
#endif

extern void anvil_program(void);

#define ANVIL_PANIC_EXIT 101
#define ANVIL_RUNTIME_ERROR_EXIT 70

/* KIND_TEXT: a str or bytes allocated with room to grow (text_room), which an append to the only
 * reference fills in place. It is a str like any other everywhere else. */
enum { KIND_STR = 0, KIND_ARR = 1, KIND_FN = 2, KIND_TEXT = 3, KIND_MAP = 4 };

typedef struct {
    int64_t rc;
    int64_t kind;
} AnvObj;

typedef struct {
    int64_t rc;
    int64_t kind;
    int64_t len;
    char bytes[];
} AnvStr;

/* Element layout: slot size in bytes, then the byte offsets of the pointers to release. */
typedef struct {
    int64_t elem_size;
    int64_t nptrs;
    int64_t offsets[];
} AnvTypeInfo;

typedef struct {
    int64_t rc;
    int64_t kind;
    int64_t len;
    int64_t cap;
    const AnvTypeInfo *ti;
    char *data;
} AnvArr;

/* One place in a big map's table: the key's hash and its element's position + 1 (0 = empty). */
typedef struct {
    uint32_t hash;
    uint32_t where;
} MapSlot;

/* A map is an array of (key, value) elements, the key in the first slots, and starts out sorted by
 * key. Its key shape says how many slots the key takes and which hold text: bit i set when slot i
 * is a str or bytes pointer, the slots less one from bit 32 on. So an i64 key is shape 0, a str
 * key shape 1, and a tuple key, (i64, str) say, ((2 - 1) << 32) | 2. From MAP_SMALL elements on it also has a table finding a key by its hash, and new elements
 * go on the end: only the first `sorted` are in order until anvil_map_settle, which anything that
 * walks the elements calls first. Elements keep their order otherwise, so what a program sees
 * never depends on the table or the hash. */
typedef struct {
    AnvArr a;
    int64_t key_shape;
    int64_t sorted;
    MapSlot *table;
    int64_t mask;
    uint32_t last_hash; /* of the key the last find on this map looked for */
    int64_t last_key;   /* that key, and where it was: a `get` and then a `set` find one key twice */
    int64_t last_at;
} AnvMap;

/* A function value: the layout of its captured values, its code, then the values. The code
 * takes the object itself first; static objects (refcount -1) capture nothing. */
typedef struct {
    int64_t rc;
    int64_t kind;
    const AnvTypeInfo *ti;
    void *code;
    char env[];
} AnvFn;

/* Objects allocated and not yet freed, counted and checked at exit only when ANVIL_CHECK_LEAKS is
 * set. Counted atomically, since parallel_map's workers allocate at once (reference counts are
 * not: workers never share an object). */
static int leak_checking = 0;
static int64_t live_objects = 0;
/* Elements up to this many bytes can live inside their array's object. */
#define ARR_INSIDE_LARGEST 64
#define KIND_OF(o) ((o)->kind & 255)

#define COUNT_OBJECTS(change)                                  \
    do {                                                       \
        if (leak_checking) ATOMIC_ADD(&live_objects, (change)); \
    } while (0)

/* What the program's objects ask of the heap, counted when ANVIL_MEASURE names a file (`anvil
 * measure`), which gets the totals at exit: bytes asked for, the most held at once, and objects
 * made. Runs that are measured use one worker (ANVIL_THREADS=1), so the numbers are the same on
 * every run. */
static int mem_measuring = 0;
static const char *mem_file = NULL;
static int64_t mem_allocated = 0, mem_live = 0, mem_peak = 0, mem_objects = 0;

/* `asked` bytes asked for, changing what is held by `change`. */
static void mem_note(int64_t asked, int64_t change) {
    if (!mem_measuring) return;
    ATOMIC_ADD(&mem_allocated, asked);
    int64_t live = ATOMIC_ADD(&mem_live, change) + change;
    if (live > mem_peak) mem_peak = live;
}

/* A new object of `size` bytes. */
static void mem_object(int64_t size) {
    if (!mem_measuring) return;
    ATOMIC_ADD(&mem_objects, 1);
    mem_note(size, size);
}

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
static void runtime_error(const char *what) {
    init_stdout();
    fflush(stdout);
    fprintf(stderr, "anvil runtime error: %s\n", what);
    fflush(stderr);
    exit(ANVIL_RUNTIME_ERROR_EXIT);
}

static void *xmalloc(size_t n) {
    void *p = malloc(n ? n : 1);
    if (!p) runtime_error("out of memory");
    return p;
}

/* Small objects and small element storage come from per-thread pools: a free list per size, 16
 * bytes apart, refilled from chunks that are never given back, so asking for memory is a few
 * instructions. Whoever frees a block keeps it. A worker's pool goes back to the spares when it
 * finishes, for the next worker. Every block's size is known when it is freed (see the callers).
 * A freed object's rc stays 0, so the checks in anvil_retain and anvil_release still see it. */
#define POOL_STEP 16
#define POOL_LARGEST 1024
#define POOL_CHUNK (256 * 1024)

typedef struct PoolFree {
    int64_t rc;
    struct PoolFree *next;
} PoolFree;

typedef struct Pool {
    char *bump, *end;
    PoolFree *free[POOL_LARGEST / POOL_STEP + 1];
    struct Pool *next_spare;
} Pool;

static THREAD_LOCAL Pool *my_pool = NULL;
static Pool *spare_pools = NULL;
static int64_t spare_lock = 0;

static void lock_spares(void) {
    while (ATOMIC_CAS(&spare_lock, 0, 1) != 0) {
    }
}

static Pool *pool_claim(void) {
    lock_spares();
    Pool *p = spare_pools;
    if (p) spare_pools = p->next_spare;
    ATOMIC_SET(&spare_lock, 0);
    if (!p) {
        p = xmalloc(sizeof(Pool));
        memset(p, 0, sizeof(Pool));
    }
    my_pool = p;
    return p;
}

static void pool_give_back(void) {
    Pool *p = my_pool;
    if (!p) return;
    my_pool = NULL;
    lock_spares();
    p->next_spare = spare_pools;
    spare_pools = p;
    ATOMIC_SET(&spare_lock, 0);
}

/* The pool while one thread is all that runs the program's code; `threads_started` is set (and
 * never cleared) by start_thread before any thread that could allocate starts. Until then that
 * one thread's objects come from here, not my_pool: a thread-local read on every object made and
 * freed cost about 5% of a program that makes many small ones (a line's fields). The thread that
 * claimed it has it as its my_pool too, so it goes on finding it there once threads start. */
static Pool *sole_pool = NULL;
static int threads_started = 0;

/* This thread's pool, the slow way; callers test for the sole pool first (POOL_HERE), as MSVC
 * would not inline even this much, and a call an object cost more than the read it saved. */
static Pool *pool_find(void) {
    if (!threads_started) return sole_pool ? sole_pool : (sole_pool = pool_claim());
    return my_pool ? my_pool : pool_claim();
}

#define POOL_HERE() (!threads_started && sole_pool ? sole_pool : pool_find())

static size_t pool_class(size_t n) { return n ? (n + POOL_STEP - 1) / POOL_STEP : 1; }

static void *pool_alloc(size_t n) {
    if (n > POOL_LARGEST) return xmalloc(n);
    size_t c = pool_class(n);
    Pool *p = POOL_HERE();
    PoolFree *f = p->free[c];
    if (f) {
        p->free[c] = f->next;
        return f;
    }
    size_t size = c * POOL_STEP;
    if ((size_t)(p->end - p->bump) < size) {
        p->bump = xmalloc(POOL_CHUNK);
        p->end = p->bump + POOL_CHUNK;
    }
    void *block = p->bump;
    p->bump += size;
    return block;
}

static void pool_free(void *block, size_t n) {
    if (n > POOL_LARGEST) {
        free(block);
        return;
    }
    size_t c = pool_class(n);
    Pool *p = POOL_HERE();
    PoolFree *f = block;
    f->rc = 0;
    f->next = p->free[c];
    p->free[c] = f;
}

/* `block` (may be NULL when old is 0) resized from `old` to `new_size` bytes. */
static void *pool_resize(void *block, size_t old, size_t new_size) {
    if (!block) return pool_alloc(new_size);
    if (old > POOL_LARGEST && new_size > POOL_LARGEST) {
        void *grown = realloc(block, new_size);
        if (!grown) runtime_error("out of memory");
        return grown;
    }
    if (old <= POOL_LARGEST && new_size <= POOL_LARGEST && pool_class(old) == pool_class(new_size)) return block;
    void *grown = pool_alloc(new_size);
    memcpy(grown, block, old < new_size ? old : new_size);
    pool_free(block, old);
    return grown;
}

static int64_t text_room(int64_t len);

void anvil_retain(AnvObj *o) {
    if (!o) return;
    /* -1 is static data's; below it, an object parallel_map's workers share (see `freeze`). */
    if (o->rc < 0) {
        if (o->rc < -1) ATOMIC_ADD(&o->rc, -1);
        return;
    }
    if (o->rc == 0) runtime_error("retain of a freed object");
    o->rc++;
}

void anvil_release(AnvObj *o) {
    if (!o) return;
    if (o->rc < 0) {
        if (o->rc < -1) ATOMIC_ADD(&o->rc, 1);
        return;
    }
    if (o->rc == 0) runtime_error("release of a freed object");
    if (--o->rc > 0) return;
    COUNT_OBJECTS(-1);
    if (KIND_OF(o) == KIND_ARR || KIND_OF(o) == KIND_MAP) {
        AnvArr *a = (AnvArr *)o;
        int64_t size = a->ti->elem_size, nptrs = a->ti->nptrs;
        if (nptrs) {
            for (int64_t i = 0; i < a->len; i++) {
                char *elem = a->data + i * size;
                for (int64_t k = 0; k < nptrs; k++) {
                    /* An element still held elsewhere (a piece of text an array of views shares,
                     * a word in two lists) only loses a count: no call for it. */
                    AnvObj *e = *(AnvObj **)(elem + a->ti->offsets[k]);
                    if (e && e->rc > 1)
                        e->rc--;
                    else if (e && e->rc != -1) /* a literal's text keeps no count */
                        anvil_release(e);
                }
            }
        }
        int64_t header = KIND_OF(o) == KIND_MAP ? (int64_t)sizeof(AnvMap) : (int64_t)sizeof(AnvArr);
        mem_note(0, -header - a->cap * size);
        if (a->data && a->data != (char *)(a + 1)) pool_free(a->data, (size_t)(a->cap * size));
        if (KIND_OF(o) == KIND_MAP && ((AnvMap *)o)->table) {
            AnvMap *m = (AnvMap *)o;
            mem_note(0, -(m->mask + 1) * (int64_t)sizeof(MapSlot));
            free(m->table);
        }
        pool_free(o, (size_t)header + (size_t)(o->kind >> 8));
    } else if (o->kind == KIND_FN) {
        AnvFn *f = (AnvFn *)o;
        for (int64_t k = 0; k < f->ti->nptrs; k++) anvil_release(*(AnvObj **)(f->env + f->ti->offsets[k]));
        mem_note(0, -(int64_t)sizeof(AnvFn) - f->ti->elem_size);
        pool_free(o, sizeof(AnvFn) + (size_t)f->ti->elem_size);
    } else {
        const AnvStr *s = (const AnvStr *)o;
        int64_t size = (int64_t)sizeof(AnvStr) + (o->kind == KIND_TEXT ? text_room(s->len) : s->len + 1);
        mem_note(0, -size);
        pool_free(o, (size_t)size);
    }
}

/* A closure: the generated code stores the captured values into env. */
AnvFn *anvil_fn_new(const AnvTypeInfo *ti, void *code) {
    AnvFn *f = pool_alloc(sizeof(AnvFn) + (size_t)ti->elem_size);
    f->rc = 1;
    f->kind = KIND_FN;
    f->ti = ti;
    f->code = code;
    mem_object((int64_t)sizeof(AnvFn) + ti->elem_size);
    COUNT_OBJECTS(1);
    return f;
}

/* ---- strings ---- */

static AnvStr *str_new(int64_t len) {
    AnvStr *s = pool_alloc(sizeof(AnvStr) + (size_t)len + 1);
    s->rc = 1;
    s->kind = KIND_STR;
    s->len = len;
    s->bytes[len] = 0;
    mem_object((int64_t)sizeof(AnvStr) + len + 1);
    COUNT_OBJECTS(1);
    return s;
}

static AnvStr *str_from(const char *p, int64_t len) {
    AnvStr *s = str_new(len);
    memcpy(s->bytes, p, (size_t)len);
    return s;
}

/* The room text of `len` bytes grows into: a power of two above it, at least 16; mirrors
 * ir::text_room. */
static int64_t text_room(int64_t len) {
    /* The smallest power of two at least len + 1, by spreading its top bit down: every append
     * asks, and a loop from 16 took 21 rounds per append once text reached 25 MB. */
    uint64_t need = (uint64_t)len;
    if (need < 16) return 16;
    need |= need >> 1;
    need |= need >> 2;
    need |= need >> 4;
    need |= need >> 8;
    need |= need >> 16;
    need |= need >> 32;
    return (int64_t)(need + 1);
}

/* `s = s + b` (both backends: ir::append_parts): takes the local's reference to `a` and the
 * reference to `b`. When `a` is the only reference and has room, b is copied onto its end;
 * when it lacks room, it doubles (realloc). Otherwise `a` is shared (or static, or was never
 * grown), so its text is copied into new growable text first: value semantics. */
static AnvStr *append_bytes(AnvStr *a, const char *p, int64_t n) {
    int64_t len = a->len + n;
    AnvStr *s;
    if (a->rc == 1 && a->kind == KIND_TEXT) {
        if (len + 1 > text_room(a->len)) {
            mem_note((int64_t)sizeof(AnvStr) + text_room(len), text_room(len) - text_room(a->len));
            s = pool_resize(a, sizeof(AnvStr) + (size_t)text_room(a->len), sizeof(AnvStr) + (size_t)text_room(len));
        } else {
            s = a;
        }
    } else {
        s = pool_alloc(sizeof(AnvStr) + (size_t)text_room(len));
        s->rc = 1;
        s->kind = KIND_TEXT;
        s->len = a->len;
        memcpy(s->bytes, a->bytes, (size_t)a->len);
        mem_object((int64_t)sizeof(AnvStr) + text_room(len));
        COUNT_OBJECTS(1);
        anvil_release((AnvObj *)a);
    }
    memcpy(s->bytes + s->len, p, (size_t)n);
    s->len = len;
    s->bytes[len] = 0;
    return s;
}

AnvStr *anvil_str_append(AnvStr *a, AnvStr *b) {
    AnvStr *s = append_bytes(a, b->bytes, b->len);
    anvil_release((AnvObj *)b);
    return s;
}

/* The same for a borrowed `b` (a literal, a local, an element of a held array): its reference
 * stays the caller's. Compiled code appends in place itself when `a` has room, so this is the
 * rest: `a` shared, static, or out of room. */
AnvStr *anvil_str_append_borrowed(AnvStr *a, const AnvStr *b) {
    return append_bytes(a, b->bytes, b->len);
}

/* n bytes from `from` to `to`, which do not overlap: compiled code's own appends (the release
 * build writes memcpy itself). */
void anvil_copy_bytes(char *to, const char *from, int64_t n) {
    memcpy(to, from, (size_t)n);
}

static char *i64_digits(int64_t v, char *end);

/* `s = s + "{n}"`: the digits written onto the end, with no text of their own in between. */
AnvStr *anvil_str_append_i64(AnvStr *a, int64_t v) {
    char buf[32];
    char *start = i64_digits(v, buf + sizeof buf);
    return append_bytes(a, start, buf + sizeof buf - start);
}

/* Interpolation: text of exactly `len` bytes, then each part copied in at its offset (taking the
 * part's reference), so an interpolation allocates its result once. */
AnvStr *anvil_str_alloc(int64_t len) {
    return str_new(len);
}

int64_t anvil_str_fill(AnvStr *s, int64_t at, AnvStr *part) {
    int64_t len = part->len;
    memcpy(s->bytes + at, part->bytes, (size_t)len);
    anvil_release((AnvObj *)part);
    return at + len;
}

AnvStr *anvil_str_concat(const AnvStr *a, const AnvStr *b) {
    AnvStr *s = str_new(a->len + b->len);
    memcpy(s->bytes, a->bytes, (size_t)a->len);
    memcpy(s->bytes + a->len, b->bytes, (size_t)b->len);
    return s;
}

/* Bytewise order: -1, 0 or 1. */
int64_t anvil_str_cmp(const AnvStr *a, const AnvStr *b) {
    int64_t n = a->len < b->len ? a->len : b->len;
    int c = memcmp(a->bytes, b->bytes, (size_t)n);
    if (c != 0) return c < 0 ? -1 : 1;
    if (a->len != b->len) return a->len < b->len ? -1 : 1;
    return 0;
}

/* The digits of `v` end at `end`; returns where they start. */
/* The digits of v written backwards from `end`, two at a time from a table of the hundred pairs:
 * half the divisions of one at a time (a million rows of numbers written 1.3x as fast). */
static const char DIGIT_PAIRS[201] =
    "00010203040506070809101112131415161718192021222324252627282930313233343536373839"
    "40414243444546474849505152535455565758596061626364656667686970717273747576777879"
    "8081828384858687888990919293949596979899";

static char *i64_digits(int64_t v, char *end) {
    uint64_t u = v < 0 ? 0 - (uint64_t)v : (uint64_t)v;
    /* Eight digits a step from the end, as four pairs of digits that do not wait on each other:
     * one long division a step, not one a pair (two million lines of a 9- and a 19-digit number
     * written 1.23x as fast). */
    while (u >= 100000000) {
        uint64_t q = u / 100000000;
        uint32_t r = (uint32_t)(u - q * 100000000), hi = r / 10000, lo = r % 10000;
        end -= 8;
        memcpy(end, DIGIT_PAIRS + 2 * (hi / 100), 2);
        memcpy(end + 2, DIGIT_PAIRS + 2 * (hi % 100), 2);
        memcpy(end + 4, DIGIT_PAIRS + 2 * (lo / 100), 2);
        memcpy(end + 6, DIGIT_PAIRS + 2 * (lo % 100), 2);
        u = q;
    }
    uint32_t w = (uint32_t)u;
    while (w >= 100) {
        unsigned pair = w % 100;
        w /= 100;
        end -= 2;
        memcpy(end, DIGIT_PAIRS + 2 * pair, 2);
    }
    if (w >= 10) {
        end -= 2;
        memcpy(end, DIGIT_PAIRS + 2 * w, 2);
    } else {
        *--end = (char)('0' + w);
    }
    if (v < 0) *--end = '-';
    return end;
}

AnvStr *anvil_str_from_i64(int64_t v) {
    char buf[32];
    char *start = i64_digits(v, buf + sizeof buf);
    return str_from(start, buf + sizeof buf - start);
}

AnvStr *anvil_str_from_bool(int64_t v) { return v ? str_from("true", 4) : str_from("false", 5); }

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

/* A panic in a worker: keep it, and stop this thread here without unwinding (the program
 * panics once the other workers are done, with the panic of the smallest index). */
static void panic_bytes(const char *p, int64_t len);

static void worker_panic(const char *p, int64_t len) {
    Job *job = current_job;
    /* The only worker, on the caller's thread: the program panics here, as a loop would. */
    if (job->on_caller) {
        current_job = NULL;
        panic_bytes(p, len);
    }
    job->message = xmalloc((size_t)len + 1);
    memcpy(job->message, p, (size_t)len);
    job->message_len = len;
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

static void panic_bytes(const char *p, int64_t len) {
    if (current_job) worker_panic(p, len);
    end_alone();
    init_stdout();
    fflush(stdout);
    fputs("panic: ", stderr);
    fwrite(p, 1, (size_t)len, stderr);
    fputc('\n', stderr);
    fflush(stderr);
    exit(ANVIL_PANIC_EXIT);
}

void anvil_panic(const AnvStr *message) { panic_bytes(message->bytes, message->len); }

/* panic(message): the message and where, as the interpreter words it. */
void anvil_panic_at(const AnvStr *message, const AnvStr *site) {
    size_t n = (size_t)message->len + (size_t)site->len + 3;
    char *buf = xmalloc(n);
    memcpy(buf, message->bytes, (size_t)message->len);
    memcpy(buf + message->len, " (", 2);
    memcpy(buf + message->len + 2, site->bytes, (size_t)site->len);
    buf[n - 1] = ')';
    panic_bytes(buf, (int64_t)n);
}

/* What a failed assert(a == b) says, worded as ir::failed_sides words it. */
static char *put_bytes(char *to, const char *from, size_t n) {
    memcpy(to, from, n);
    return to + n;
}

static char *put_text(char *to, const char *s) { return put_bytes(to, s, strlen(s)); }

static char *put_quoted(char *to, const char *s, int64_t n) {
    *to++ = '"';
    for (int64_t i = 0; i < n; i++) {
        switch (s[i]) {
        case '"': to = put_text(to, "\\\""); break;
        case '\\': to = put_text(to, "\\\\"); break;
        case '\n': to = put_text(to, "\\n"); break;
        case '\r': to = put_text(to, "\\r"); break;
        case '\t': to = put_text(to, "\\t"); break;
        default: *to++ = s[i];
        }
    }
    *to++ = '"';
    return to;
}

static char *put_part(char *to, const AnvStr *s, int64_t same) {
    int64_t from = same > 40 ? same - 40 : 0;
    if (from > s->len) from = s->len;
    while (from > 0 && from < s->len && ((unsigned char)s->bytes[from] & 0xC0) == 0x80) from--;
    int64_t end = from + 200 < s->len ? from + 200 : s->len;
    while (end > from && end < s->len && ((unsigned char)s->bytes[end] & 0xC0) == 0x80) end--;
    if (from > 0) to = put_text(to, "...");
    to = put_quoted(to, s->bytes + from, end - from);
    if (end < s->len) to = put_text(to, "...");
    return to;
}

void anvil_panic_sides(const AnvStr *message, const AnvStr *left, const AnvStr *right, int64_t text) {
    size_t room = (size_t)message->len + 2 * (size_t)left->len + 2 * (size_t)right->len + 200;
    char *buf = xmalloc(room);
    char *to = put_bytes(buf, message->bytes, (size_t)message->len);
    to = put_text(to, "\n  left:  ");
    if (!text) {
        to = put_bytes(to, left->bytes, (size_t)left->len);
        to = put_text(to, "\n  right: ");
        to = put_bytes(to, right->bytes, (size_t)right->len);
    } else if (left->len <= 300 && right->len <= 300) {
        to = put_quoted(to, left->bytes, left->len);
        to = put_text(to, "\n  right: ");
        to = put_quoted(to, right->bytes, right->len);
    } else {
        int64_t same = 0;
        while (same < left->len && same < right->len && left->bytes[same] == right->bytes[same]) same++;
        to = put_part(to, left, same);
        to = put_text(to, "\n  right: ");
        to = put_part(to, right, same);
        char tail[96];
        int n = snprintf(tail, sizeof tail, "\n  first difference at byte %lld, of %lld and %lld bytes", (long long)same,
                         (long long)left->len, (long long)right->len);
        to = put_bytes(to, tail, (size_t)n);
    }
    panic_bytes(buf, (int64_t)(to - buf));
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

/* Same text as ir::index_message. */
void anvil_panic_index(int64_t index, int64_t len, const AnvStr *site) {
    char buf[512];
    int n = snprintf(buf, sizeof buf, "index %lld out of bounds for length %lld at %.*s", (long long)index,
                     (long long)len, (int)site->len, site->bytes);
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    panic_bytes(buf, n);
}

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

/* main's i64 result becomes the exit code; outside 0..=255 is a panic (same text as ir::main_exit_message). */
void anvil_check_exit(int64_t code) {
    if (code < 0 || code > 255) {
        char buf[128];
        int n = snprintf(buf, sizeof buf, "main returned %lld, outside the exit code range 0..=255", (long long)code);
        panic_bytes(buf, n);
    }
}

/* ---- arrays ---- */

static void arr_init(AnvArr *a, const AnvTypeInfo *ti, int64_t cap, int64_t kind, int64_t header) {
    a->rc = 1;
    a->kind = kind;
    a->len = 0;
    a->cap = cap;
    a->ti = ti;
    a->data = cap ? pool_alloc((size_t)(cap * ti->elem_size)) : NULL;
    mem_object(header + cap * ti->elem_size);
    COUNT_OBJECTS(1);
}

AnvArr *anvil_arr_new(const AnvTypeInfo *ti, int64_t cap) {
    int64_t bytes = cap * ti->elem_size;
    if (cap > 0 && bytes <= ARR_INSIDE_LARGEST) {
        AnvArr *a = pool_alloc(sizeof(AnvArr) + (size_t)bytes);
        a->rc = 1;
        a->kind = KIND_ARR | (bytes << 8);
        a->len = 0;
        a->cap = cap;
        a->ti = ti;
        a->data = (char *)(a + 1);
        mem_object((int64_t)sizeof(AnvArr) + bytes);
        COUNT_OBJECTS(1);
        return a;
    }
    AnvArr *a = pool_alloc(sizeof(AnvArr));
    arr_init(a, ti, cap, KIND_ARR, (int64_t)sizeof(AnvArr));
    return a;
}

static AnvMap *map_clone(const AnvMap *m);

static void retain_elements(AnvArr *a) {
    /* Numbers have nothing to retain, and walking them would cost more than copying them did. */
    if (!a->ti->nptrs) return;
    for (int64_t i = 0; i < a->len; i++) {
        char *elem = a->data + i * a->ti->elem_size;
        for (int64_t k = 0; k < a->ti->nptrs; k++) anvil_retain(*(AnvObj **)(elem + a->ti->offsets[k]));
    }
}

/* Takes one reference to `a` and returns an array with a single owner: `a` itself if it has
 * no other owners, otherwise a copy (and `a` loses the reference). */
AnvArr *anvil_arr_unique(AnvArr *a) {
    if (a->rc == 1) return a;
    AnvArr *b = KIND_OF(a) == KIND_MAP ? &map_clone((const AnvMap *)a)->a : anvil_arr_new(a->ti, a->len);
    b->len = a->len;
    if (a->len) memcpy(b->data, a->data, (size_t)(a->len * a->ti->elem_size));
    retain_elements(b);
    /* Gives up its reference: one of several, a shared one (atomically), or static data's. */
    anvil_release((AnvObj *)a);
    return b;
}

/* Gives a uniquely owned array room for `need` elements, doubling its room until it fits. */
static void arr_reserve(AnvArr *a, int64_t need) {
    if (need <= a->cap) return;
    int64_t size = a->ti->elem_size ? a->ti->elem_size : 1;
    int64_t cap = a->cap ? a->cap : 4;
    while (cap < need) {
        if (cap > INT64_MAX / 2 / size) runtime_error("array too large");
        cap *= 2;
    }
    mem_note(cap * a->ti->elem_size, (cap - a->cap) * a->ti->elem_size);
    if (a->data == (char *)(a + 1)) {
        /* The object keeps its size; the elements move out of it for good. */
        char *data = pool_alloc((size_t)(cap * a->ti->elem_size));
        memcpy(data, a->data, (size_t)(a->len * a->ti->elem_size));
        a->data = data;
    } else {
        a->data = pool_resize(a->data, (size_t)(a->cap * a->ti->elem_size), (size_t)(cap * a->ti->elem_size));
    }
    a->cap = cap;
}

/* `filled(x: v, n: n)` for elements of one scalar (an i64, f64 or bool, `bits` its bits), as
 * compiled code calls it: n copies of v at once. A large array of zeros comes from calloc, whose
 * memory the system hands out already zero as it is first touched (a sieve's 30 million flags
 * were 14% of its run pushed one at a time). */
AnvArr *anvil_arr_filled(const AnvTypeInfo *ti, int64_t n, uint64_t bits) {
    int64_t size = ti->elem_size;
    if (n <= 0) return anvil_arr_new(ti, 0);
    if (n > INT64_MAX / size) runtime_error("array too large");
    int64_t bytes = n * size;
    AnvArr *a;
    if (bits == 0 && bytes > POOL_LARGEST) {
        a = pool_alloc(sizeof(AnvArr));
        arr_init(a, ti, 0, KIND_ARR, (int64_t)sizeof(AnvArr));
        a->data = calloc((size_t)bytes, 1);
        if (!a->data) runtime_error("out of memory");
        a->cap = n;
        mem_note(bytes, bytes);
    } else {
        a = anvil_arr_new(ti, n);
        if (size == 1) {
            memset(a->data, (int)(bits & 255), (size_t)n);
        } else {
            for (int64_t i = 0; i < n; i++) memcpy(a->data + i * 8, &bits, 8);
        }
    }
    a->len = n;
    return a;
}

/* Room for `more` elements past the end, exactly, before a loop that pushes them one a round
 * (compiled code's reserve_pushes), taking the reference to `a` and returning the array to push
 * to. One that others hold too, or static data's (`[]`), the first push would copy: the copy is
 * made here, with the room (a map's results pushed to `[]` grew by doubling, touching twice the
 * memory). Nothing for anything else (null, text, a map), which the pushes then handle as ever. */
AnvArr *anvil_arr_reserve(AnvArr *a, int64_t more) {
    if (!a || more <= 0 || KIND_OF(a) != KIND_ARR || more > INT64_MAX - a->len) return a;
    int64_t need = a->len + more, size = a->ti->elem_size;
    if (size == 0 || need > INT64_MAX / size) return a;
    if (a->rc != 1) {
        AnvArr *b = anvil_arr_new(a->ti, need);
        b->len = a->len;
        if (a->len) memcpy(b->data, a->data, (size_t)(a->len * size));
        retain_elements(b);
        anvil_release((AnvObj *)a);
        return b;
    }
    if (need <= a->cap) return a;
    mem_note(need * size, (need - a->cap) * size);
    if (a->data == (char *)(a + 1)) {
        char *data = pool_alloc((size_t)(need * size));
        memcpy(data, a->data, (size_t)(a->len * size));
        a->data = data;
    } else {
        a->data = pool_resize(a->data, (size_t)(a->cap * size), (size_t)(need * size));
    }
    a->cap = need;
    return a;
}

/* Appends an uninitialised slot to a uniquely owned array and returns its address. */
char *anvil_arr_push_slot(AnvArr *a) {
    if (a->rc != 1) runtime_error("push to a shared array");
    if (a->len == a->cap) arr_reserve(a, a->len + 1);
    return a->data + a->len++ * a->ti->elem_size;
}

/* `a + b` on arrays, taking both references: b's elements appended to a when a has no other
 * owner, else to a copy of it, so the result always has one owner. */
AnvArr *anvil_arr_concat(AnvArr *a, AnvArr *b) {
    a = anvil_arr_unique(a);
    if (b->len) {
        if (b->len > INT64_MAX - a->len) runtime_error("array too large");
        arr_reserve(a, a->len + b->len);
        int64_t size = a->ti->elem_size;
        char *at = a->data + a->len * size;
        memcpy(at, b->data, (size_t)(b->len * size));
        for (int64_t i = 0; a->ti->nptrs && i < b->len; i++) {
            for (int64_t k = 0; k < a->ti->nptrs; k++) anvil_retain(*(AnvObj **)(at + i * size + a->ti->offsets[k]));
        }
        a->len += b->len;
    }
    anvil_release((AnvObj *)b);
    return a;
}


/* Inserts an uninitialised slot at `pos` of a uniquely owned array and returns its address. */
static char *arr_insert_slot(AnvArr *a, int64_t pos) {
    if (pos < 0 || pos > a->len) runtime_error("insert outside an array");
    anvil_arr_push_slot(a);
    int64_t size = a->ti->elem_size;
    char *at = a->data + pos * size;
    memmove(at + size, at, (size_t)((a->len - 1 - pos) * size));
    return at;
}

/* Removes element `pos` of a uniquely owned array; the caller has released its references. */
static void arr_remove_slot(AnvArr *a, int64_t pos) {
    if (a->rc != 1 || pos < 0 || pos >= a->len) runtime_error("remove from a shared array or outside it");
    int64_t size = a->ti->elem_size;
    char *at = a->data + pos * size;
    memmove(at, at + size, (size_t)((a->len - 1 - pos) * size));
    a->len--;
}

/* ---- slices: same text as ir::slice_message and ir::slice_char_message ---- */

static void panic_slice(const char *what, int64_t from, int64_t to, int64_t len, const AnvStr *site) {
    char buf[512];
    int n = len < 0 ? snprintf(buf, sizeof buf, "slice %lld..%lld %s at %.*s", (long long)from, (long long)to, what,
                               (int)site->len, site->bytes)
                    : snprintf(buf, sizeof buf, "slice %lld..%lld %s %lld at %.*s", (long long)from, (long long)to,
                               what, (long long)len, (int)site->len, site->bytes);
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    panic_bytes(buf, n);
}

AnvArr *anvil_arr_slice(const AnvArr *a, int64_t from, int64_t to, const AnvStr *site) {
    if (from < 0 || to > a->len || from > to) panic_slice("out of bounds for length", from, to, a->len, site);
    AnvArr *b = anvil_arr_new(a->ti, to - from);
    b->len = to - from;
    if (b->len) memcpy(b->data, a->data + from * a->ti->elem_size, (size_t)(b->len * a->ti->elem_size));
    retain_elements(b);
    return b;
}

/* A byte that continues a UTF-8 sequence: slicing there would split a character. */
static int continues_char(const AnvStr *s, int64_t i) {
    return i < s->len && ((unsigned char)s->bytes[i] & 0xC0) == 0x80;
}

AnvStr *anvil_str_slice(const AnvStr *s, int64_t from, int64_t to, const AnvStr *site) {
    if (from < 0 || to > s->len || from > to) panic_slice("out of bounds for length", from, to, s->len, site);
    if (continues_char(s, from) || continues_char(s, to)) panic_slice("splits a character", from, to, -1, site);
    return str_from(s->bytes + from, to - from);
}

/* `out = out + s[from..to]` where the append may grow `out` in place (ir::concat_appends): the
 * range checked as anvil_str_slice checks it, then appended with no slice made. Takes `a`'s
 * reference; `s` is borrowed. While `a` is the only reference, `s` is another object. */
AnvStr *anvil_str_append_slice(AnvStr *a, const AnvStr *s, int64_t from, int64_t to, const AnvStr *site) {
    if (from < 0 || to > s->len || from > to) panic_slice("out of bounds for length", from, to, s->len, site);
    if (continues_char(s, from) || continues_char(s, to)) panic_slice("splits a character", from, to, -1, site);
    return append_bytes(a, s->bytes + from, to - from);
}

/* The same for bytes, which any offset splits. */
AnvStr *anvil_bytes_append_slice(AnvStr *a, const AnvStr *b, int64_t from, int64_t to, const AnvStr *site) {
    if (from < 0 || to > b->len || from > to) panic_slice("out of bounds for length", from, to, b->len, site);
    return append_bytes(a, b->bytes + from, to - from);
}

/* ---- str search and split ---- */

/* Byte offset of the first occurrence of t in s at or after `at`, or -1; an empty t is found at
 * once. Looks for t's first byte, then compares the rest. */
static int64_t find_at(const AnvStr *s, const AnvStr *t, int64_t at) {
    if (at + t->len > s->len) return -1;
    if (t->len == 0) return at;
    const char *p = s->bytes + at, *last = s->bytes + s->len - t->len;
    while (p <= last) {
        p = memchr(p, (unsigned char)t->bytes[0], (size_t)(last - p) + 1);
        if (!p) return -1;
        if (memcmp(p + 1, t->bytes + 1, (size_t)t->len - 1) == 0) return p - s->bytes;
        p++;
    }
    return -1;
}

int64_t anvil_str_find(const AnvStr *s, const AnvStr *t) { return find_at(s, t, 0); }

int64_t anvil_str_find_from(const AnvStr *s, const AnvStr *t, int64_t at, const AnvStr *site) {
    if (at < 0 || at > s->len) {
        char buf[512];
        int n = snprintf(buf, sizeof buf, "find from %lld out of bounds for length %lld at %.*s", (long long)at,
                         (long long)s->len, (int)site->len, site->bytes);
        if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
        panic_bytes(buf, n);
    }
    return find_at(s, t, at);
}

void anvil_panic_word_at(int64_t at, int64_t len, const AnvStr *site) {
    char buf[512];
    int n = snprintf(buf, sizeof buf, "word at %lld out of bounds for length %lld at %.*s", (long long)at, (long long)len,
                     (int)site->len, site->bytes);
    if (n >= (int)sizeof buf) n = (int)sizeof buf - 1;
    panic_bytes(buf, n);
}

int64_t anvil_str_starts(const AnvStr *s, const AnvStr *t) {
    return t->len <= s->len && memcmp(s->bytes, t->bytes, (size_t)t->len) == 0;
}

int64_t anvil_str_ends(const AnvStr *s, const AnvStr *t) {
    return t->len <= s->len && memcmp(s->bytes + s->len - t->len, t->bytes, (size_t)t->len) == 0;
}

/* `for piece in s.split(sep)`, a piece at a time (compiled code's split_loop): where the next sep
 * starts at or after `at`, or -1; and the piece s[from..to], a text of its own as split makes. */
int64_t anvil_split_find(const AnvStr *s, const AnvStr *sep, int64_t at) { return find_at(s, sep, at); }

AnvStr *anvil_str_piece(const AnvStr *s, int64_t from, int64_t to) { return str_from(s->bytes + from, to - from); }

AnvArr *anvil_str_split_views_range(AnvStr *s, int64_t from, int64_t to, const AnvStr *sep, const AnvTypeInfo *ti,
                                    const AnvStr *message);

/* How many separators of one byte a split view finds in one pass before it goes the general way. */
#define SPLIT_SEEN 16

/* anvil_retain n times (n > 0), as one change of the count when it is an ordinary one. */
static void retain_times(AnvObj *o, int64_t n) {
    if (o && o->rc > 0) {
        o->rc += n;
        return;
    }
    for (int64_t k = 0; k < n; k++) anvil_retain(o);
}

/* `split` for a local that is only indexed and its pieces only parsed or measured (compiled
 * code's split views): each element is (s, from, to), s counted once an element, so no piece is a
 * text of its own; released as any array of such tuples is. `ti` is that tuple's. */
/* find_at within s[..to]: an occurrence of t at or after `at` that ends by `to`, or -1; the search
 * stops at `to`, so a line's fields are found without reading the lines after it. */
static int64_t find_in(const AnvStr *s, const AnvStr *t, int64_t at, int64_t to) {
    if (at + t->len > to) return -1;
    if (t->len == 0) return at;
    const char *p = s->bytes + at, *last = s->bytes + to - t->len;
    while (p <= last) {
        p = memchr(p, (unsigned char)t->bytes[0], (size_t)(last - p) + 1);
        if (!p) return -1;
        if (memcmp(p + 1, t->bytes + 1, (size_t)t->len - 1) == 0) return p - s->bytes;
        p++;
    }
    return -1;
}

AnvArr *anvil_str_split_views(AnvStr *s, const AnvStr *sep, const AnvTypeInfo *ti, const AnvStr *message) {
    return anvil_str_split_views_range(s, 0, s->len, sep, ti, message);
}

/* anvil_str_split_views of s[from..to], a line a split loop did not make (compiled code's line
 * views): the pieces are views of s itself. */
AnvArr *anvil_str_split_views_range(AnvStr *s, int64_t from, int64_t to, const AnvStr *sep, const AnvTypeInfo *ti,
                                    const AnvStr *message) {
    if (sep->len == 0) anvil_panic(message);
    if (sep->len == 1) {
        /* A separator of one byte, the common case (a comma, a tab, a line end): one pass over
         * the bytes, the places kept as they are found, where memchr twice a field cost more
         * than a line's fields are long. More than SPLIT_SEEN of them goes the general way. */
        int64_t seen[SPLIT_SEEN], n = 0;
        const char *b = s->bytes, c = sep->bytes[0];
        for (int64_t i = from; i < to; i++) {
            if (b[i] == c) {
                if (n == SPLIT_SEEN) goto general;
                seen[n++] = i;
            }
        }
        AnvArr *out = anvil_arr_new(ti, n + 1);
        int64_t *slot = (int64_t *)out->data, start = from;
        retain_times((AnvObj *)s, n + 1);
        for (int64_t k = 0; k <= n; k++) {
            int64_t i = k < n ? seen[k] : to;
            slot[3 * k] = (int64_t)(intptr_t)s;
            slot[3 * k + 1] = start;
            slot[3 * k + 2] = i;
            start = i + 1;
        }
        out->len = n + 1;
        return out;
    }
general:;
    int64_t n = 1;
    for (int64_t i = find_in(s, sep, from, to); i >= 0; i = find_in(s, sep, i + sep->len, to)) n++;
    AnvArr *out = anvil_arr_new(ti, n);
    int64_t *slot = (int64_t *)out->data, start = from;
    for (int64_t k = 0; k < n; k++) {
        int64_t i = k + 1 < n ? find_in(s, sep, start, to) : to;
        anvil_retain((AnvObj *)s);
        slot[3 * k] = (int64_t)(intptr_t)s;
        slot[3 * k + 1] = start;
        slot[3 * k + 2] = i;
        start = i + sep->len;
    }
    out->len = n;
    return out;
}

/* The pieces between non-overlapping occurrences of sep, left to right (as Rust's str::split). */
AnvArr *anvil_str_split(const AnvStr *s, const AnvStr *sep, const AnvTypeInfo *ti, const AnvStr *message) {
    if (sep->len == 0) anvil_panic(message);
    AnvArr *out = anvil_arr_new(ti, 4);
    int64_t start = 0;
    for (int64_t i = find_at(s, sep, 0); i >= 0; i = find_at(s, sep, start)) {
        *(AnvStr **)anvil_arr_push_slot(out) = str_from(s->bytes + start, i - start);
        start = i + sep->len;
    }
    *(AnvStr **)anvil_arr_push_slot(out) = str_from(s->bytes + start, s->len - start);
    return out;
}

/* Equality for ==; null (an unused field of an enum variant) equals only null. */
int64_t anvil_str_eq(const AnvStr *a, const AnvStr *b) {
    if (a == b) return 1;
    if (!a || !b) return 0;
    return a->len == b->len && memcmp(a->bytes, b->bytes, (size_t)a->len) == 0;
}

/* ---- maps (see AnvMap) ---- */

#define MAP_SMALL 32

AnvArr *anvil_map_new(const AnvTypeInfo *ti, int64_t cap, int64_t key_shape) {
    AnvMap *m = pool_alloc(sizeof(AnvMap));
    arr_init(&m->a, ti, cap, KIND_MAP, (int64_t)sizeof(AnvMap));
    m->key_shape = key_shape;
    m->sorted = 0;
    m->table = NULL;
    m->mask = 0;
    m->last_hash = 0;
    m->last_key = 0;
    m->last_at = INT64_MAX;
    return &m->a;
}

static uint32_t hash_i64(int64_t key) {
    uint64_t h = (uint64_t)key;
    h ^= h >> 32;
    h *= 0x9E3779B97F4A7C15ull;
    return (uint32_t)(h ^ (h >> 29));
}

/* The hash of n bytes at p: a text key's, whether a str or bytes object holds them or they are a
 * slice of one (anvil_map_find_slice). */
static uint32_t hash_bytes(const char *p, int64_t n) {
    const uint64_t k = 0x9FB21C651E98DF25ull;
    uint64_t h = (uint64_t)n * k;
    for (; n >= 8; n -= 8, p += 8) {
        uint64_t word;
        memcpy(&word, p, 8);
        h = (h ^ word) * k;
        h ^= h >> 47;
    }
    if (n) {
        uint64_t word = 0;
        memcpy(&word, p, (size_t)n);
        h = (h ^ word) * k;
        h ^= h >> 47;
    }
    h *= k;
    return (uint32_t)(h ^ (h >> 32));
}

static uint32_t hash_str(const AnvStr *key) { return hash_bytes(key->bytes, key->len); }

#define SHAPE_I64 0
#define SHAPE_STR 1

static int64_t key_slots(int64_t shape) { return (shape >> 32) + 1; }

/* The hash of the key whose slots start at `key`. */
static uint32_t hash_key(int64_t shape, const char *key) {
    if (shape == SHAPE_I64) return hash_i64(*(const int64_t *)key);
    if (shape == SHAPE_STR) return hash_str(*(const AnvStr *const *)key);
    uint64_t h = 0x243F6A8885A308D3ull;
    for (int64_t i = 0, n = key_slots(shape); i < n; i++) {
        const char *at = key + i * 8;
        uint32_t part = (shape >> i) & 1 ? hash_str(*(const AnvStr *const *)at) : hash_i64(*(const int64_t *)at);
        h = (h ^ part) * 0x9E3779B97F4A7C15ull;
        h ^= h >> 29;
    }
    return (uint32_t)(h ^ (h >> 32));
}

/* Negative, zero or positive as key `a` comes before, is, or comes after key `b`: slot by slot,
 * the first that differs deciding, as tuples are ordered. */
static int64_t key_cmp(int64_t shape, const char *a, const char *b) {
    for (int64_t i = 0, n = key_slots(shape); i < n; i++) {
        const char *x = a + i * 8, *y = b + i * 8;
        int64_t c;
        if ((shape >> i) & 1) {
            c = anvil_str_cmp(*(const AnvStr *const *)x, *(const AnvStr *const *)y);
        } else {
            int64_t p = *(const int64_t *)x, q = *(const int64_t *)y;
            c = (p > q) - (p < q);
        }
        if (c) return c;
    }
    return 0;
}

static int key_eq(int64_t shape, const char *a, const char *b) {
    for (int64_t i = 0, n = key_slots(shape); i < n; i++) {
        const char *x = a + i * 8, *y = b + i * 8;
        if ((shape >> i) & 1 ? !anvil_str_eq(*(const AnvStr *const *)x, *(const AnvStr *const *)y)
                             : *(const int64_t *)x != *(const int64_t *)y)
            return 0;
    }
    return 1;
}

static uint32_t hash_at(const AnvMap *m, int64_t pos) {
    return hash_key(m->key_shape, m->a.data + pos * m->a.ti->elem_size);
}

static int key_before(const AnvMap *m, int64_t i, int64_t j) {
    const char *a = m->a.data + i * m->a.ti->elem_size, *b = m->a.data + j * m->a.ti->elem_size;
    if (m->key_shape == SHAPE_STR) return anvil_str_cmp(*(const AnvStr *const *)a, *(const AnvStr *const *)b) < 0;
    if (m->key_shape == SHAPE_I64) return *(const int64_t *)a < *(const int64_t *)b;
    return key_cmp(m->key_shape, a, b) < 0;
}

static void table_put(MapSlot *table, int64_t mask, uint32_t hash, uint32_t where) {
    int64_t i = (int64_t)hash & mask;
    while (table[i].where) i = (i + 1) & mask;
    table[i].hash = hash;
    table[i].where = where;
}

static MapSlot *table_new(int64_t slots) {
    mem_note(slots * (int64_t)sizeof(MapSlot), slots * (int64_t)sizeof(MapSlot));
    MapSlot *table = xmalloc((size_t)slots * sizeof(MapSlot));
    memset(table, 0, (size_t)slots * sizeof(MapSlot));
    return table;
}

/* Table with room for twice the elements. */
static void table_grow(AnvMap *m) {
    int64_t slots = (m->mask + 1) * 2;
    MapSlot *table = table_new(slots);
    for (int64_t i = 0; i <= m->mask; i++)
        if (m->table[i].where) table_put(table, slots - 1, m->table[i].hash, m->table[i].where);
    mem_note(0, -(m->mask + 1) * (int64_t)sizeof(MapSlot));
    free(m->table);
    m->table = table;
    m->mask = slots - 1;
}

/* A copy of the map without its elements' contents; the caller fills `len` elements. */
static AnvMap *map_clone(const AnvMap *m) {
    AnvMap *b = (AnvMap *)anvil_map_new(m->a.ti, m->a.len, m->key_shape);
    b->sorted = m->sorted;
    if (m->table) {
        b->table = table_new(m->mask + 1);
        memcpy(b->table, m->table, (size_t)(m->mask + 1) * sizeof(MapSlot));
        b->mask = m->mask;
    }
    return b;
}

/* Index of `key`, or a negative number: -(insertion point) - 1 while the map is small. */
int64_t anvil_map_find_i64(const AnvArr *a, int64_t key) {
    AnvMap *m = (AnvMap *)a;
    int64_t size = a->ti->elem_size;
    if (m->table) {
        /* Keys are unique, so whatever else has happened, a key found at that place is the one. */
        if (key == m->last_key && m->last_at < a->len && *(const int64_t *)(a->data + m->last_at * size) == key)
            return m->last_at;
        /* The key after the last one found: walking a map's keys in order and looking each up
         * finds them one place apart, with no search. The hash is kept, as a remove needs it. */
        if (m->last_at < a->len - 1 && *(const int64_t *)(a->data + (m->last_at + 1) * size) == key) {
            m->last_hash = hash_i64(key);
            m->last_key = key;
            return ++m->last_at;
        }
        uint32_t h = m->last_hash = hash_i64(key);
        m->last_key = key;
        m->last_at = INT64_MAX; /* a key not found has no place: last_hash is only theirs */
        for (int64_t i = (int64_t)h & m->mask;; i = (i + 1) & m->mask) {
            uint32_t where = m->table[i].where;
            if (!where) return -1;
            if (m->table[i].hash == h && *(const int64_t *)(a->data + (int64_t)(where - 1) * size) == key) return m->last_at = where - 1;
        }
    }
    int64_t lo = 0, hi = a->len;
    while (lo < hi) {
        int64_t mid = lo + (hi - lo) / 2;
        int64_t k = *(const int64_t *)(a->data + mid * size);
        if (k == key) return mid;
        if (k < key) lo = mid + 1;
        else hi = mid;
    }
    return -lo - 1;
}

int64_t anvil_map_find_str(const AnvArr *a, const AnvStr *key) {
    AnvMap *m = (AnvMap *)a;
    int64_t size = a->ti->elem_size;
    if (m->table) {
        /* The same object as last time, which may since be another text: the comparison decides. */
        if ((int64_t)(intptr_t)key == m->last_key && m->last_at < a->len && anvil_str_eq(*(const AnvStr *const *)(a->data + m->last_at * size), key))
            return m->last_at;
        /* The key after the last one found, as the same object (see anvil_map_find_i64): the
         * keys of `m.keys()` are the map's own, so looking each up in turn needs no search. */
        if (m->last_at < a->len - 1 && *(const AnvStr *const *)(a->data + (m->last_at + 1) * size) == key) {
            m->last_hash = hash_str(key);
            m->last_key = (int64_t)(intptr_t)key;
            return ++m->last_at;
        }
        uint32_t h = m->last_hash = hash_str(key);
        m->last_key = (int64_t)(intptr_t)key;
        m->last_at = INT64_MAX;
        for (int64_t i = (int64_t)h & m->mask;; i = (i + 1) & m->mask) {
            uint32_t where = m->table[i].where;
            if (!where) return -1;
            if (m->table[i].hash == h && anvil_str_eq(*(const AnvStr *const *)(a->data + (int64_t)(where - 1) * size), key))
                return m->last_at = where - 1;
        }
    }
    int64_t lo = 0, hi = a->len;
    while (lo < hi) {
        int64_t mid = lo + (hi - lo) / 2;
        int64_t c = anvil_str_cmp(*(const AnvStr *const *)(a->data + mid * size), key);
        if (c == 0) return mid;
        if (c < 0) lo = mid + 1;
        else hi = mid;
    }
    return -lo - 1;
}

/* anvil_map_find_i64 for a key of several slots (a tuple's), which start at `key`. */
int64_t anvil_map_find_key(const AnvArr *a, const char *key) {
    AnvMap *m = (AnvMap *)a;
    int64_t size = a->ti->elem_size, shape = m->key_shape;
    if (m->table) {
        /* The key last found is still where it was found: only remove and settle move keys, and
         * both forget the place. */
        if (m->last_at < a->len && key_eq(shape, a->data + m->last_at * size, key)) return m->last_at;
        uint32_t h = m->last_hash = hash_key(shape, key);
        m->last_at = INT64_MAX;
        for (int64_t i = (int64_t)h & m->mask;; i = (i + 1) & m->mask) {
            uint32_t where = m->table[i].where;
            if (!where) return -1;
            if (m->table[i].hash == h && key_eq(shape, a->data + (int64_t)(where - 1) * size, key))
                return m->last_at = where - 1;
        }
    }
    int64_t lo = 0, hi = a->len;
    while (lo < hi) {
        int64_t mid = lo + (hi - lo) / 2;
        int64_t c = key_cmp(shape, a->data + mid * size, key);
        if (c == 0) return mid;
        if (c < 0) lo = mid + 1;
        else hi = mid;
    }
    return -lo - 1;
}

/* anvil_str_slice's checks (anvil_bytes_slice's when `is_str` is 0) of s[from..to], for a key
 * written as that slice and looked up without making it, where the slice would be made. */
void anvil_text_range(const AnvStr *s, int64_t from, int64_t to, int64_t is_str, const AnvStr *site) {
    if (from < 0 || to > s->len || from > to) panic_slice("out of bounds for length", from, to, s->len, site);
    if (is_str && (continues_char(s, from) || continues_char(s, to))) panic_slice("splits a character", from, to, -1, site);
}

/* Bytewise order of a text and n bytes at p, as anvil_str_cmp orders two texts. */
static int64_t text_cmp(const AnvStr *a, const char *p, int64_t n) {
    int64_t least = a->len < n ? a->len : n;
    int c = memcmp(a->bytes, p, (size_t)least);
    if (c != 0) return c < 0 ? -1 : 1;
    if (a->len != n) return a->len < n ? -1 : 1;
    return 0;
}

static int same_text(const AnvStr *a, const char *p, int64_t n) {
    return a->len == n && memcmp(a->bytes, p, (size_t)n) == 0;
}

/* anvil_map_find_str for the key s[from..to] (anvil_text_range checked it), found without making
 * it: a lookup makes no key, and a set makes one only when the key is new. */
int64_t anvil_map_find_slice(const AnvArr *a, const AnvStr *s, int64_t from, int64_t to) {
    AnvMap *m = (AnvMap *)a;
    int64_t size = a->ti->elem_size, n = to - from;
    const char *p = s->bytes + from;
    if (m->table) {
        /* The key last found is still where it was found (see anvil_map_find_key). */
        if (m->last_at < a->len && same_text(*(const AnvStr *const *)(a->data + m->last_at * size), p, n)) return m->last_at;
        uint32_t h = m->last_hash = hash_bytes(p, n);
        m->last_key = 0; /* no object is this key */
        m->last_at = INT64_MAX;
        for (int64_t i = (int64_t)h & m->mask;; i = (i + 1) & m->mask) {
            uint32_t where = m->table[i].where;
            if (!where) return -1;
            if (m->table[i].hash == h && same_text(*(const AnvStr *const *)(a->data + (int64_t)(where - 1) * size), p, n))
                return m->last_at = where - 1;
        }
    }
    int64_t lo = 0, hi = a->len;
    while (lo < hi) {
        int64_t mid = lo + (hi - lo) / 2;
        int64_t c = text_cmp(*(const AnvStr *const *)(a->data + mid * size), p, n);
        if (c == 0) return mid;
        if (c < 0) lo = mid + 1;
        else hi = mid;
    }
    return -lo - 1;
}

/* A slot for a new key, right after a find on this map did not find it (`pos` from that find);
 * the caller fills it. `key` is the key: an i64 or a str pointer, or for a key of several slots
 * the address of its slots. */
char *anvil_map_insert_slot(AnvArr *a, int64_t pos, int64_t key) {
    AnvMap *m = (AnvMap *)a;
    const char *kp = key_slots(m->key_shape) == 1 ? (const char *)&key : (const char *)(intptr_t)key;
    uint32_t hash;
    if (!m->table) {
        if (a->len < MAP_SMALL) return arr_insert_slot(a, pos);
        int64_t slots = 128;
        while (slots < a->len * 4) slots *= 2;
        m->table = table_new(slots);
        m->mask = slots - 1;
        for (int64_t i = 0; i < a->len; i++) table_put(m->table, m->mask, hash_at(m, i), (uint32_t)(i + 1));
        m->sorted = a->len;
        hash = hash_key(m->key_shape, kp);
    } else {
        hash = m->last_hash;
    }
    if (a->len >= 0xFFFFFFFELL) runtime_error("map too large");
    /* Three quarters full at most: eight slots share a cache line, so a search seldom reads a
     * second, and a smaller table stays in cache longer (70,000 words: lookups 15-20% faster in
     * 131,072 slots than in 262,144, which half full at most made them). */
    if ((a->len + 1) * 4 > (m->mask + 1) * 3) table_grow(m);
    int64_t at = a->len;
    if (m->sorted == at) {
        const char *last = at ? a->data + (at - 1) * a->ti->elem_size : NULL;
        int after = !last || key_cmp(m->key_shape, last, kp) < 0;
        if (after) m->sorted = at + 1;
    }
    table_put(m->table, m->mask, hash, (uint32_t)(at + 1));
    return anvil_arr_push_slot(a);
}

/* The table place of element `pos`, whose key has `hash`. */
static int64_t table_place(const AnvMap *m, uint32_t hash, int64_t pos) {
    for (int64_t i = (int64_t)hash & m->mask;; i = (i + 1) & m->mask)
        if (m->table[i].where == (uint32_t)(pos + 1)) return i;
}

/* Removes element `pos`, right after a find on this map found it; the caller has released its
 * references. */
void anvil_map_remove_slot(AnvArr *a, int64_t pos) {
    AnvMap *m = (AnvMap *)a;
    if (!m->table) {
        arr_remove_slot(a, pos);
        return;
    }
    if (a->rc != 1 || pos < 0 || pos >= a->len) runtime_error("remove from a shared map or outside it");
    /* Empty its place, moving later entries of the run back so a search still reaches them. */
    int64_t hole = table_place(m, m->last_hash, pos), j = hole;
    for (;;) {
        j = (j + 1) & m->mask;
        if (!m->table[j].where) break;
        int64_t home = (int64_t)m->table[j].hash & m->mask;
        if (((j - home) & m->mask) >= ((j - hole) & m->mask)) {
            m->table[hole] = m->table[j];
            hole = j;
        }
    }
    m->table[hole].where = 0;
    /* The last element fills the gap. */
    int64_t last = a->len - 1;
    if (pos != last) {
        int64_t size = a->ti->elem_size;
        m->table[table_place(m, hash_at(m, last), last)].where = (uint32_t)(pos + 1);
        memcpy(a->data + pos * size, a->data + last * size, (size_t)size);
    }
    a->len = last;
    if (m->sorted > pos) m->sorted = pos;
    m->last_at = INT64_MAX; /* another key is there now, and last_hash is not its hash */
}

static void sort_positions(const AnvMap *m, int64_t *order, int64_t *room, int64_t n) {
    if (n < 2) return;
    int64_t half = n / 2, i = 0, j = half, k = 0;
    sort_positions(m, order, room, half);
    sort_positions(m, order + half, room, n - half);
    while (i < half && j < n) room[k++] = key_before(m, order[j], order[i]) ? order[j++] : order[i++];
    while (i < half) room[k++] = order[i++];
    while (j < n) room[k++] = order[j++];
    memcpy(order, room, (size_t)n * sizeof(int64_t));
}

/* A text key's first eight bytes as a number that orders as they do (memcmp's order), missing
 * bytes 0: two keys whose numbers differ are in that order; equal numbers need the whole keys. */
static uint64_t text_prefix(const AnvStr *k) {
    uint64_t w = 0;
    int64_t n = k->len < 8 ? k->len : 8;
    for (int64_t i = 0; i < n; i++) w = w << 8 | (unsigned char)k->bytes[i];
    return n ? w << (8 * (8 - n)) : 0;
}

typedef struct {
    uint64_t prefix;
    int64_t pos;
} Prefixed;

/* sort_positions for text keys: by prefix, reading the keys themselves only on a tie (sorting
 * 70,000 words' positions read two keys a comparison before). */
static void sort_prefixed(const AnvMap *m, Prefixed *order, Prefixed *room, int64_t n) {
    if (n < 2) return;
    int64_t half = n / 2, i = 0, j = half, k = 0;
    sort_prefixed(m, order, room, half);
    sort_prefixed(m, order + half, room, n - half);
    while (i < half && j < n) {
        const Prefixed *x = &order[i], *y = &order[j];
        int y_first = y->prefix != x->prefix ? y->prefix < x->prefix : key_before(m, y->pos, x->pos);
        room[k++] = y_first ? order[j++] : order[i++];
    }
    while (i < half) room[k++] = order[i++];
    while (j < n) room[k++] = order[j++];
    memcpy(order, room, (size_t)n * sizeof(Prefixed));
}

/* Puts the elements in key order. Changes nothing a program can see, so a shared map may be
 * settled; reference counts stay as they are. */
void anvil_map_settle(AnvArr *a) {
    AnvMap *m = (AnvMap *)a;
    /* Settled already: nothing is written, so parallel_map's workers may all call this. */
    if (!m->table || m->sorted == a->len) return;
    int64_t n = a->len, s = m->sorted;
    while (s < n && (s == 0 || key_before(m, s - 1, s))) s++;
    m->sorted = n;
    if (s == n) return;
    m->last_at = INT64_MAX; /* keys are about to change places */
    /* The new elements in order, then merged with the old ones. */
    int64_t t = n - s, size = a->ti->elem_size;
    int64_t *tail = xmalloc((size_t)(t * 2) * sizeof(int64_t));
    if (m->key_shape == SHAPE_STR) {
        Prefixed *pre = xmalloc((size_t)(t * 2) * sizeof(Prefixed));
        for (int64_t i = 0; i < t; i++) {
            pre[i].prefix = text_prefix(*(const AnvStr *const *)(a->data + (s + i) * size));
            pre[i].pos = s + i;
        }
        sort_prefixed(m, pre, pre + t, t);
        for (int64_t i = 0; i < t; i++) tail[i] = pre[i].pos;
        free(pre);
    } else {
        for (int64_t i = 0; i < t; i++) tail[i] = s + i;
        sort_positions(m, tail, tail + t, t);
    }
    int64_t *order = xmalloc((size_t)n * sizeof(int64_t));
    for (int64_t i = 0, j = 0, k = 0; k < n; k++) {
        if (i < s && (j == t || key_before(m, i, tail[j]))) order[k] = i++;
        else order[k] = tail[j++];
    }
    char *data = pool_alloc((size_t)(a->cap * size));
    uint32_t *place = xmalloc((size_t)n * sizeof(uint32_t));
    for (int64_t k = 0; k < n; k++) {
        memcpy(data + k * size, a->data + order[k] * size, (size_t)size);
        place[order[k]] = (uint32_t)(k + 1);
    }
    for (int64_t i = 0; i <= m->mask; i++)
        if (m->table[i].where) m->table[i].where = place[m->table[i].where - 1];
    pool_free(a->data, (size_t)(a->cap * size));
    a->data = data;
    free(place);
    free(order);
    free(tail);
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

/* SplitMix64 from seed 0; mirrors ir::Random. */
static uint64_t random_state = 0;

static uint64_t random_next(void) {
    random_state += 0x9E3779B97F4A7C15ull;
    uint64_t z = random_state;
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ull;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBull;
    return z ^ (z >> 31);
}

void anvil_random_seed(int64_t seed) { random_state = (uint64_t)seed; }

/* Same text as ir::random_below_message. */
int64_t anvil_random_below(int64_t n, const AnvStr *site) {
    if (n <= 0) {
        char buf[512];
        int len = snprintf(buf, sizeof buf, "random_below(%lld) needs a bound above 0 at %.*s", (long long)n,
                           (int)site->len, site->bytes);
        if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
        panic_bytes(buf, len);
    }
    uint64_t m = (uint64_t)n;
    uint64_t reject = (0 - m) % m;
    for (;;) {
        uint64_t x = random_next();
        if (x >= reject) return (int64_t)(x % m);
    }
}

double anvil_random_f64(void) { return (double)(random_next() >> 11) * (1.0 / 9007199254740992.0); }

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

/* Whether `s` is UTF-8 as Rust's from_utf8 accepts it: no overlong forms, no surrogates,
 * nothing above U+10FFFF. */
static int utf8_valid(const unsigned char *s, int64_t len) {
    int64_t i = 0;
    while (i < len) {
        unsigned c = s[i];
        if (c < 0x80) {
            i++;
            /* Text is mostly ASCII: eight bytes at a time until one is not. */
            while (i + 8 <= len) {
                uint64_t word;
                memcpy(&word, s + i, 8);
                if (word & 0x8080808080808080ull) break;
                i += 8;
            }
            continue;
        }
        int n;
        unsigned lo = 0x80, hi = 0xBF;
        if (c >= 0xC2 && c <= 0xDF) n = 1;
        else if (c == 0xE0) n = 2, lo = 0xA0;
        else if (c >= 0xE1 && c <= 0xEC) n = 2;
        else if (c == 0xED) n = 2, hi = 0x9F;
        else if (c >= 0xEE && c <= 0xEF) n = 2;
        else if (c == 0xF0) n = 3, lo = 0x90;
        else if (c >= 0xF1 && c <= 0xF3) n = 3;
        else if (c == 0xF4) n = 3, hi = 0x8F;
        else return 0;
        if (i + n >= len) return 0;
        for (int k = 1; k <= n; k++) {
            unsigned b = s[i + k];
            if (b < (k == 1 ? lo : 0x80) || b > (k == 1 ? hi : 0xBF)) return 0;
        }
        i += n + 1;
    }
    return 1;
}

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

/* ---- bytes (a bytes value is a str object whose bytes need not be UTF-8) ---- */

/* Same text as ir::byte_message. */
AnvStr *anvil_bytes_of(const AnvArr *xs, const AnvStr *site) {
    AnvStr *s = str_new(xs->len);
    for (int64_t i = 0; i < xs->len; i++) {
        int64_t v = *(const int64_t *)(xs->data + i * xs->ti->elem_size);
        if (v < 0 || v > 255) {
            anvil_release((AnvObj *)s);
            char buf[512];
            int len = snprintf(buf, sizeof buf, "bytes_of got %lld, which is not a byte (0..=255), at %.*s",
                               (long long)v, (int)site->len, site->bytes);
            if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
            panic_bytes(buf, len);
        }
        s->bytes[i] = (char)v;
    }
    return s;
}

/* x.to_byte() outside 0..=255: same text as ir::to_byte_message. */
static void to_byte_panic(int64_t v, const AnvStr *site) {
    char buf[512];
    int len = snprintf(buf, sizeof buf, "to_byte of %lld, which is not a byte (0..=255), at %.*s", (long long)v,
                       (int)site->len, site->bytes);
    if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
    panic_bytes(buf, len);
}

/* x.to_byte(): the one byte as bytes of its own. */
AnvStr *anvil_byte(int64_t v, const AnvStr *site) {
    if (v < 0 || v > 255) to_byte_panic(v, site);
    AnvStr *s = str_new(1);
    s->bytes[0] = (char)v;
    return s;
}

/* `out = out + x.to_byte()`: the byte written onto the end, as anvil_str_append writes text. */
AnvStr *anvil_bytes_append_byte(AnvStr *a, int64_t v, const AnvStr *site) {
    if (v < 0 || v > 255) {
        anvil_release((AnvObj *)a);
        to_byte_panic(v, site);
    }
    char c = (char)v;
    return append_bytes(a, &c, 1);
}

/* ws.word_bytes(n): the first n bytes of the words, each little-endian (as every target is, so the
   words' storage is those bytes in order). Same text as ir::word_bytes_message. */
AnvStr *anvil_word_bytes(const AnvArr *ws, int64_t n, const AnvStr *site) {
    if (n < 0 || n > ws->len * 8) {
        char buf[512];
        int len = snprintf(buf, sizeof buf, "word_bytes of %lld bytes out of bounds for %lld words at %.*s",
                           (long long)n, (long long)ws->len, (int)site->len, site->bytes);
        if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
        panic_bytes(buf, len);
    }
    AnvStr *s = str_new(n);
    if (n > 0) memcpy(s->bytes, ws->data, (size_t)n);
    return s;
}

/* The same object when it is UTF-8 (a str and bytes share their layout), else NULL. */
AnvStr *anvil_bytes_to_str(AnvStr *b) {
    if (!utf8_valid((const unsigned char *)b->bytes, b->len)) return NULL;
    anvil_retain((AnvObj *)b);
    return b;
}

/* ir::hex_text */
AnvStr *anvil_bytes_hex(const AnvStr *b) {
    static const char digits[] = "0123456789abcdef";
    AnvStr *s = str_new(b->len * 2);
    for (int64_t i = 0; i < b->len; i++) {
        unsigned char c = (unsigned char)b->bytes[i];
        s->bytes[2 * i] = digits[c >> 4];
        s->bytes[2 * i + 1] = digits[c & 15];
    }
    return s;
}

AnvArr *anvil_bytes_to_array(const AnvStr *b, const AnvTypeInfo *ti) {
    AnvArr *out = anvil_arr_new(ti, b->len);
    for (int64_t i = 0; i < b->len; i++) *(int64_t *)anvil_arr_push_slot(out) = (unsigned char)b->bytes[i];
    return out;
}

AnvStr *anvil_bytes_slice(const AnvStr *b, int64_t from, int64_t to, const AnvStr *site) {
    if (from < 0 || to > b->len || from > to) panic_slice("out of bounds for length", from, to, b->len, site);
    return str_from(b->bytes + from, to - from);
}

/* ---- text and array helpers (ir::case_text, fixed_text; the methods in SPEC, Text) ---- */

AnvStr *anvil_str_replace(const AnvStr *s, const AnvStr *old, const AnvStr *new_, const AnvStr *message) {
    if (old->len == 0) anvil_panic(message);
    int64_t count = 0;
    for (int64_t i = 0; i + old->len <= s->len;) {
        if (memcmp(s->bytes + i, old->bytes, (size_t)old->len) == 0) {
            count++;
            i += old->len;
        } else {
            i++;
        }
    }
    AnvStr *out = str_new(s->len + count * (new_->len - old->len));
    int64_t o = 0;
    for (int64_t i = 0; i < s->len;) {
        if (i + old->len <= s->len && memcmp(s->bytes + i, old->bytes, (size_t)old->len) == 0) {
            memcpy(out->bytes + o, new_->bytes, (size_t)new_->len);
            o += new_->len;
            i += old->len;
        } else {
            out->bytes[o++] = s->bytes[i++];
        }
    }
    return out;
}

AnvStr *anvil_str_case(const AnvStr *s, int64_t upper) {
    AnvStr *out = str_from(s->bytes, s->len);
    for (int64_t i = 0; i < s->len; i++) {
        char c = out->bytes[i];
        if (upper && c >= 'a' && c <= 'z') out->bytes[i] = (char)(c - 32);
        if (!upper && c >= 'A' && c <= 'Z') out->bytes[i] = (char)(c + 32);
    }
    return out;
}

/* Each character (a str is UTF-8, so its first byte gives its length). */
AnvArr *anvil_str_chars(const AnvStr *s, const AnvTypeInfo *ti) {
    AnvArr *out = anvil_arr_new(ti, s->len);
    for (int64_t i = 0; i < s->len;) {
        unsigned char c = (unsigned char)s->bytes[i];
        int64_t n = c < 0x80 ? 1 : c < 0xE0 ? 2 : c < 0xF0 ? 3 : 4;
        *(AnvStr **)anvil_arr_push_slot(out) = str_from(s->bytes + i, n);
        i += n;
    }
    return out;
}

AnvStr *anvil_arr_join(const AnvArr *xs, const AnvStr *sep) {
    int64_t len = 0;
    for (int64_t i = 0; i < xs->len; i++) len += (*(AnvStr **)(xs->data + i * xs->ti->elem_size))->len;
    if (xs->len > 1) len += (xs->len - 1) * sep->len;
    AnvStr *out = str_new(len);
    int64_t o = 0;
    for (int64_t i = 0; i < xs->len; i++) {
        if (i > 0) {
            memcpy(out->bytes + o, sep->bytes, (size_t)sep->len);
            o += sep->len;
        }
        const AnvStr *part = *(AnvStr **)(xs->data + i * xs->ti->elem_size);
        memcpy(out->bytes + o, part->bytes, (size_t)part->len);
        o += part->len;
    }
    return out;
}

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

/* A copy with each element's references counted again. */
static AnvArr *arr_copy(const AnvArr *a) {
    AnvArr *b = anvil_arr_new(a->ti, a->len);
    b->len = a->len;
    if (b->len) memcpy(b->data, a->data, (size_t)(b->len * a->ti->elem_size));
    retain_elements(b);
    return b;
}

/* An array whose reference the caller hands over, to change and return: the array itself when
 * nothing else holds it (a last use, as `let s = xs.sorted()` is), else a copy, the reference
 * given up. */
static AnvArr *taken(AnvArr *a) {
    if (a->rc == 1) return a;
    AnvArr *b = arr_copy(a);
    anvil_release((AnvObj *)a);
    return b;
}

AnvArr *anvil_arr_reversed(const AnvArr *a) {
    AnvArr *b = arr_copy(a);
    int64_t size = a->ti->elem_size;
    char *tmp = xmalloc((size_t)size);
    for (int64_t i = 0, j = b->len - 1; i < j; i++, j--) {
        memcpy(tmp, b->data + i * size, (size_t)size);
        memcpy(b->data + i * size, b->data + j * size, (size_t)size);
        memcpy(b->data + j * size, tmp, (size_t)size);
    }
    free(tmp);
    return b;
}

/* The element kinds `sorted` takes. */
enum { SORT_I64 = 0, SORT_F64 = 1, SORT_STR = 2 };

static int sort_before(const char *x, const char *y, int64_t kind) {
    switch (kind) {
    case SORT_I64: return *(const int64_t *)x < *(const int64_t *)y;
    case SORT_F64: return *(const double *)x < *(const double *)y;
    default: return anvil_str_cmp(*(AnvStr *const *)x, *(AnvStr *const *)y) < 0;
    }
}

/* Stable merge sort of 8-byte elements, as the interpreter's sort is stable. */
static void merge_sort(char *data, char *tmp, int64_t n, int64_t kind) {
    if (n < 2) return;
    int64_t half = n / 2;
    merge_sort(data, tmp, half, kind);
    merge_sort(data + half * 8, tmp, n - half, kind);
    int64_t i = 0, j = half, k = 0;
    while (i < half && j < n) {
        if (sort_before(data + j * 8, data + i * 8, kind)) memcpy(tmp + 8 * k++, data + 8 * j++, 8);
        else memcpy(tmp + 8 * k++, data + 8 * i++, 8);
    }
    while (i < half) memcpy(tmp + 8 * k++, data + 8 * i++, 8);
    while (j < n) memcpy(tmp + 8 * k++, data + 8 * j++, 8);
    memcpy(data, tmp, (size_t)(n * 8));
}

#define SIGN_BIT 0x8000000000000000ull

/* Sorts n keys as unsigned numbers whose top byte is taken xor `flip` (0x80 orders i64s, so they
 * need no pass of their own to flip the sign bit); b is room for n. First by the top byte into b,
 * then each bucket, which fits in cache, by the other seven bytes back into a: a byte a pass,
 * least significant first, skipping a byte the whole bucket shares. Passes over a bucket in cache
 * cost much less than passes over all n (5 million keys: 71 ms, against 88 for eight passes over
 * all). Stable, though equal keys are equal numbers here. */
static void sort_keys(uint64_t *a, uint64_t *b, int64_t n, uint64_t flip) {
    /* On the heap: parallel_map's workers sort at once. */
    int64_t *top = xmalloc(sizeof(int64_t) * (2 * 257 + 7 * 256));
    int64_t *at = top + 257, (*counts)[256] = (int64_t (*)[256])(top + 2 * 257);
    memset(top, 0, sizeof(int64_t) * 257);
    for (int64_t i = 0; i < n; i++) top[((a[i] >> 56) ^ flip) + 1]++;
    for (int v = 0; v < 256; v++) {
        top[v + 1] += top[v];
        at[v] = top[v];
    }
    for (int64_t i = 0; i < n; i++) {
        uint64_t k = a[i];
        b[at[(k >> 56) ^ flip]++] = k;
    }
    for (int v = 0; v < 256; v++) {
        int64_t lo = top[v], m = top[v + 1] - lo;
        if (m == 0) continue;
        uint64_t *src = b + lo, *dst = a + lo;
        memset(counts, 0, sizeof(int64_t) * 7 * 256);
        for (int64_t i = 0; i < m; i++) {
            uint64_t k = src[i];
            counts[0][k & 255]++;
            counts[1][(k >> 8) & 255]++;
            counts[2][(k >> 16) & 255]++;
            counts[3][(k >> 24) & 255]++;
            counts[4][(k >> 32) & 255]++;
            counts[5][(k >> 40) & 255]++;
            counts[6][(k >> 48) & 255]++;
        }
        for (int d = 0; d < 7; d++) {
            int shift = 8 * d;
            int64_t *c = counts[d];
            if (c[(src[0] >> shift) & 255] == m) continue;
            int64_t place = 0;
            for (int x = 0; x < 256; x++) {
                int64_t k = c[x];
                c[x] = place;
                place += k;
            }
            for (int64_t i = 0; i < m; i++) {
                uint64_t k = src[i];
                dst[c[(k >> shift) & 255]++] = k;
            }
            uint64_t *t = src;
            src = dst;
            dst = t;
        }
        if (src != a + lo) memcpy(a + lo, src, (size_t)m * 8);
    }
    free(top);
}

/* Numbers sorted by their bits, stable as merge_sort is: each is made a key that orders as the
 * number does, the keys sorted, and the numbers made back. i64: as they are, sort_keys flipping
 * the sign bit's byte as it sorts by it. f64: negatives' bits all flipped, others' sign bit; -0.0
 * and 0.0, which are equal and must keep their order, share 0.0's key, so the signs of the zeros
 * are kept in order and put back over them. */
static void radix_sort(char *data, char *tmp, int64_t n, int64_t kind) {
    uint64_t *v = (uint64_t *)data;
    if (kind == SORT_I64) {
        sort_keys(v, (uint64_t *)tmp, n, 0x80);
        return;
    }
    int64_t zeros = 0;
    for (int64_t i = 0; i < n; i++) zeros += (v[i] & ~SIGN_BIT) == 0;
    unsigned char *signs = xmalloc((size_t)zeros + 1);
    for (int64_t i = 0, z = 0; i < n; i++) {
        uint64_t x = v[i];
        if ((x & ~SIGN_BIT) == 0) {
            signs[z++] = (unsigned char)(x >> 63);
            x = 0;
        }
        v[i] = (x >> 63) ? ~x : x ^ SIGN_BIT;
    }
    sort_keys(v, (uint64_t *)tmp, n, 0);
    int64_t first = -1;
    for (int64_t i = 0; i < n; i++) {
        uint64_t k = v[i];
        v[i] = (k >> 63) ? k ^ SIGN_BIT : ~k;
        if (first < 0 && v[i] == 0) first = i;
    }
    for (int64_t z = 0; z < zeros; z++) v[first + z] = (uint64_t)signs[z] << 63;
    free(signs);
}

/* `sorted` on numbers and text; takes the array's reference (see `taken`). */
AnvArr *anvil_arr_sorted(AnvArr *a, int64_t kind, const AnvStr *message) {
    if (kind == SORT_F64)
        for (int64_t i = 0; i < a->len; i++)
            if (isnan(*(const double *)(a->data + i * 8))) anvil_panic(message);
    AnvArr *b = taken(a);
    char *tmp = xmalloc((size_t)(b->len * 8 + 8));
    /* Numbers by their bits, which beats comparing from about a thousand on; text by comparison. */
    if (kind != SORT_STR && b->len >= 1024) radix_sort(b->data, tmp, b->len, kind);
    else merge_sort(b->data, tmp, b->len, kind);
    free(tmp);
    return b;
}

/* Whether the element at a comes before the one at b: generated for each element type. */
typedef uint8_t (*AnvLess)(const char *a, const char *b);

/* Stable merge sort of n elements of `size` bytes by `less`: runs of 8 by insertion first. */
static void merge_sort_by(char *data, char *tmp, int64_t n, int64_t size, AnvLess less) {
    if (n <= 8) {
        for (int64_t i = 1; i < n; i++) {
            memcpy(tmp, data + i * size, (size_t)size);
            int64_t j = i;
            for (; j > 0 && less(tmp, data + (j - 1) * size); j--) memcpy(data + j * size, data + (j - 1) * size, (size_t)size);
            memcpy(data + j * size, tmp, (size_t)size);
        }
        return;
    }
    int64_t half = n / 2;
    merge_sort_by(data, tmp, half, size, less);
    merge_sort_by(data + half * size, tmp, n - half, size, less);
    /* Already in order across the halves: nothing to merge. */
    if (!less(data + half * size, data + (half - 1) * size)) return;
    int64_t i = 0, j = half, k = 0;
    while (i < half && j < n) {
        if (less(data + j * size, data + i * size)) memcpy(tmp + size * k++, data + size * j++, (size_t)size);
        else memcpy(tmp + size * k++, data + size * i++, (size_t)size);
    }
    while (i < half) memcpy(tmp + size * k++, data + size * i++, (size_t)size);
    memcpy(data, tmp, (size_t)(k * size));
}

/* `sorted` on tuples and arrays: in the order `less` gives, equal elements as they were; takes the
 * array's reference (see `taken`). */
AnvArr *anvil_arr_sorted_by(AnvArr *a, AnvLess less) {
    AnvArr *b = taken(a);
    int64_t size = b->ti->elem_size;
    char *tmp = xmalloc((size_t)((b->len + 1) * size));
    merge_sort_by(b->data, tmp, b->len, size, less);
    free(tmp);
    return b;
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

/* The amount of a shift, which must be in 0..=63; same text as ir::shift_message. */
int64_t anvil_check_shift(int64_t n, const AnvStr *site) {
    if (n < 0 || n > 63) {
        char buf[512];
        int len = snprintf(buf, sizeof buf, "shift by %lld at %.*s; shifts take 0..=63", (long long)n, (int)site->len,
                           site->bytes);
        if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
        panic_bytes(buf, len);
    }
    return n;
}

/* base to the power of n, stopping at INT64_MIN or INT64_MAX; a negative n panics with the text of
   ir::pow_message. Mirrors ir::saturating_pow. */
int64_t anvil_saturating_pow(int64_t base, int64_t n, const AnvStr *site) {
    if (n < 0) {
        char buf[512];
        int len = snprintf(buf, sizeof buf, "saturating_pow by %lld at %.*s; exponents take 0 or more", (long long)n,
                           (int)site->len, site->bytes);
        if (len >= (int)sizeof buf) len = (int)sizeof buf - 1;
        panic_bytes(buf, len);
    }
    if (base == 0 || base == 1) return n == 0 ? 1 : base;
    if (base == -1) return n % 2 == 0 ? 1 : -1;
    /* |base| >= 2, so the magnitude passes the end within 64 rounds and the loop is short. The
       negative end is one further than the positive: (-2) to the 63 is exactly INT64_MIN. */
    int negative = base < 0 && n % 2 == 1;
    uint64_t mag = base < 0 ? (uint64_t)0 - (uint64_t)base : (uint64_t)base;
    uint64_t limit = negative ? (uint64_t)1 << 63 : ((uint64_t)1 << 63) - 1;
    uint64_t acc = 1;
    for (int64_t k = 0; k < n; k++) {
        if (acc > limit / mag) return negative ? INT64_MIN : INT64_MAX;
        acc *= mag;
    }
    return negative ? (int64_t)((uint64_t)0 - acc) : (int64_t)acc;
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

/* ---- trim and parsing (ir::trim_text, parse_i64_text, parse_f64_text) ---- */

static int trimmed(char c) { return c == ' ' || c == '\t' || c == '\r' || c == '\n'; }

AnvStr *anvil_str_trim(const AnvStr *s) {
    int64_t a = 0, b = s->len;
    while (a < b && trimmed(s->bytes[a])) a++;
    while (b > a && trimmed(s->bytes[b - 1])) b--;
    return str_from(s->bytes + a, b - a);
}

/* Whether the last parse succeeded. */
static THREAD_LOCAL int64_t parse_ok = 0;

int64_t anvil_parse_ok(void) { return parse_ok; }

/* parse_i64 of the n bytes at p. */
static int64_t parse_i64_bytes(const char *p, int64_t n) {
    parse_ok = 0;
    int64_t i = 0;
    int neg = i < n && p[i] == '-';
    if (neg) i++;
    if (i == n) return 0;
    uint64_t limit = neg ? 9223372036854775808ull : 9223372036854775807ull;
    uint64_t v = 0;
    /* Up to 18 digits cannot pass the limit, so they need no test of it: a division a digit was
     * most of the cost of parsing. Longer ones test before each digit, against limit / 10 and the
     * last digit it allows. */
    if (n - i <= 18) {
        for (; i < n; i++) {
            unsigned d = (unsigned)(unsigned char)p[i] - '0';
            if (d > 9) return 0;
            v = v * 10 + d;
        }
    } else {
        uint64_t most = limit / 10, last = limit % 10;
        for (; i < n; i++) {
            unsigned d = (unsigned)(unsigned char)p[i] - '0';
            if (d > 9) return 0;
            if (v > most || (v == most && d > last)) return 0;
            v = v * 10 + d;
        }
    }
    parse_ok = 1;
    return neg ? (int64_t)(0 - v) : (int64_t)v;
}

int64_t anvil_str_parse_i64(const AnvStr *s) { return parse_i64_bytes(s->bytes, s->len); }

/* parse_i64 of s[from..to], a field of a split view (anvil_str_split_views): no text of its own. */
int64_t anvil_str_parse_i64_range(const AnvStr *s, int64_t from, int64_t to) {
    return parse_i64_bytes(s->bytes + from, to - from);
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
