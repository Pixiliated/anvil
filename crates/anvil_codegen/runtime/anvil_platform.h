/* Anvil runtime: the only code a compiled Anvil program links besides the C runtime, in files
 * that share this header. anvil_core.c holds the objects and everything that only touches memory;
 * what it needs of the system (memory, a panic's output, the end of the program) it asks of the
 * platform below it. That is anvil_host.c in hosted builds, which also holds what needs an
 * operating system (output, threads, files, the clock, main), and anvil_free.c in
 * freestanding ones (ANVIL_FREESTANDING), which builds the same on the hooks of anvil_embed.h. A
 * symbol one file defines for another is renamed below into the runtime's reserved prefix,
 * anvil_rt_, so it cannot meet a C function of the program's own.
 *
 * Heap objects (str, arrays and maps; a map is an array of key-value elements, see Maps in
 * anvil_core.c) are reference counted. The layout is shared with the code
 * generator (anvil_codegen/src/lib.rs): rc at offset 0, kind at 8, length at 16; arrays keep
 * their capacity at 24, element layout at 32 and element storage at 40, which for a small array
 * made at its full size is the object's own end (above its kind's low byte, the kind field keeps
 * how many bytes the object has there). Static strings have
 * rc -1 and are never freed. Functions taking objects borrow them; returned objects are owned. */
#ifndef ANVIL_PLATFORM_H
#define ANVIL_PLATFORM_H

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
#include <stddef.h>
#ifdef ANVIL_FREESTANDING
/* No C library: anvil_free.c defines the four memory functions a C compiler may call on its own,
 * and the rest under the runtime's prefix. With gcc and clang the core's calls go through the
 * builtins, which -ffreestanding (it implies -fno-builtin) would otherwise make real calls. */
#include "anvil_embed.h"
void *memcpy(void *to, const void *from, size_t n);
void *memmove(void *to, const void *from, size_t n);
void *memset(void *to, int byte, size_t n);
int memcmp(const void *a, const void *b, size_t n);
#if (defined(__GNUC__) || defined(__clang__)) && !defined(ANVIL_DEFINES_MEMORY)
#define memcpy(to, from, n) __builtin_memcpy((to), (from), (n))
#define memmove(to, from, n) __builtin_memmove((to), (from), (n))
#define memset(to, byte, n) __builtin_memset((to), (byte), (n))
#define memcmp(a, b, n) __builtin_memcmp((a), (b), (n))
#elif defined(_MSC_VER) && !defined(ANVIL_DEFINES_MEMORY)
#pragma intrinsic(memcpy, memset, memcmp)
#endif
#define memchr anvil_rt_memchr
#define strlen anvil_rt_strlen
void *memchr(const void *s, int byte, size_t n);
size_t strlen(const char *s);
#define isnan(x) ((x) != (x))
#else
#include <stdlib.h>
#include <string.h>
#include <math.h>
#endif
#ifdef _WIN32
#include <intrin.h>
#define ATOMIC_ADD(p, v) _InterlockedExchangeAdd64((volatile long long *)(p), (v))
#define ATOMIC_CAS(p, expected, desired) _InterlockedCompareExchange64((volatile long long *)(p), (desired), (expected))
#define ATOMIC_SET(p, v) _InterlockedExchange64((volatile long long *)(p), (v))
/* A read and a write no other thread's RMW waits on: on x64 a volatile access is an acquire load
 * or a release store (/volatile:ms), and takes no lock. */
#define ATOMIC_LOAD(p) (*(volatile const long long *)(p))
#define ATOMIC_STORE(p, v) (*(volatile long long *)(p) = (v))
#define THREAD_LOCAL __declspec(thread)
#else
#define ATOMIC_ADD(p, v) __atomic_fetch_add((p), (v), __ATOMIC_SEQ_CST)
static inline int64_t atomic_cas(int64_t *p, int64_t expected, int64_t desired) {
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
/* The generated code's data, made ready before anything runs (release and freestanding builds). */
extern void anvil_program_init(void);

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

/* Elements up to this many bytes can live inside their array's object. */
#define ARR_INSIDE_LARGEST 64
#define KIND_OF(o) ((o)->kind & 255)

/* Small objects and small element storage come from pools: a free list per size, POOL_STEP bytes
 * apart (see anvil_core.c). */
#define POOL_LARGEST 1024
#define POOL_STEP 16

typedef struct PoolFree {
    int64_t rc;
    struct PoolFree *next;
} PoolFree;

typedef struct Pool {
    char *bump, *end;
    PoolFree *free[POOL_LARGEST / POOL_STEP + 1];
    struct Pool *next_spare;
} Pool;

#ifdef ANVIL_FREESTANDING
/* What one core's program code changes as it runs. Anvil values never cross cores, so a core's
 * objects come from its own pool and are counted in its own context; the embedder gives each core
 * one (anvil_context_init) and says which is the caller's (anvil_embed_context). Hosted builds keep
 * the same state in globals and thread-locals instead. */
#ifndef ANVIL_OUT_BUFFER
#define ANVIL_OUT_BUFFER 4096
#endif
typedef struct {
    Pool pool;
    int64_t parse_ok;
    uint64_t random_state;
    int64_t live;        /* objects made and not yet freed */
    int64_t clock_start; /* the clock hook's reading when the context began: clock_ns counts from it */
    size_t out_len; /* print's bytes waiting in out */
    char out[ANVIL_OUT_BUFFER];
} AnvContext;

/* The context lookup is on the path of every object made and freed: an embedder can make it one
 * instruction with -DANVIL_CONTEXT()=..., or nothing at all with -DANVIL_ONE_CONTEXT. */
#if defined(ANVIL_CONTEXT)
#elif defined(ANVIL_ONE_CONTEXT)
extern AnvContext anvil_rt_one_context;
#define ANVIL_CONTEXT() (&anvil_rt_one_context)
#else
#define ANVIL_CONTEXT() anvil_embed_context()
#endif
#define ANVIL_HERE() ((AnvContext *)(ANVIL_CONTEXT()))
#define parse_ok (ANVIL_HERE()->parse_ok)
#define COUNT_OBJECTS(change) (ANVIL_HERE()->live += (change))
#else
#define COUNT_OBJECTS(change)                                  \
    do {                                                       \
        if (leak_checking) ATOMIC_ADD(&live_objects, (change)); \
    } while (0)
#define parse_ok anvil_rt_parse_ok
#endif

/* Defined in one half of the runtime and used in the other (or in anvil_free.c), under the
 * runtime's reserved prefix. */
#define panic_bytes anvil_rt_panic_bytes
#define panic_start anvil_rt_panic_start
#define panic_write anvil_rt_panic_write
#define panic_finish anvil_rt_panic_finish
#define runtime_error anvil_rt_runtime_error
#define xmalloc anvil_rt_xmalloc
#define xzalloc anvil_rt_xzalloc
#define xrealloc anvil_rt_xrealloc
#define xfree anvil_rt_xfree
#define i64_digits anvil_rt_i64_digits
#define mem_object anvil_rt_mem_object
#define pool_give_back anvil_rt_pool_give_back
#define retain_elements anvil_rt_retain_elements
#define str_from anvil_rt_str_from
#define format_f64 anvil_rt_format_f64
#define utf8_valid anvil_rt_utf8_valid
#define leak_checking anvil_rt_leak_checking
#define live_objects anvil_rt_live_objects
#define mem_measuring anvil_rt_mem_measuring
#define mem_file anvil_rt_mem_file
#define mem_allocated anvil_rt_mem_allocated
#define mem_live anvil_rt_mem_live
#define mem_peak anvil_rt_mem_peak
#define mem_objects anvil_rt_mem_objects
#define threads_started anvil_rt_threads_started

/* In anvil_core.c. */
extern int leak_checking;
extern int64_t live_objects;
extern int mem_measuring;
extern const char *mem_file;
extern int64_t mem_allocated, mem_live, mem_peak, mem_objects;
extern int threads_started;
#ifndef ANVIL_FREESTANDING
extern THREAD_LOCAL int64_t parse_ok;
#endif
/* A panic: `panic: `, the message, a line end, on the error stream; then the program ends (101). */
void panic_bytes(const char *p, int64_t len);
void mem_object(int64_t size);
void pool_give_back(void);
void anvil_retain(AnvObj *o);
void anvil_release(AnvObj *o);
AnvStr *str_from(const char *p, int64_t len);
char *i64_digits(int64_t v, char *end);
/* v as print writes it (docs/SPEC.md, "Text of values"), into out, which holds 32 bytes. */
int format_f64(double v, char *out);
int64_t anvil_str_cmp(const AnvStr *a, const AnvStr *b);
void anvil_panic(const AnvStr *message);
AnvArr *anvil_arr_new(const AnvTypeInfo *ti, int64_t cap);
void retain_elements(AnvArr *a);
char *anvil_arr_push_slot(AnvArr *a);
void anvil_map_settle(AnvArr *a);
int utf8_valid(const unsigned char *s, int64_t len);

/* In anvil_host.c, and in anvil_free.c for freestanding builds: what the core asks of the system. */

/* A panic's message, written in pieces so that saying it allocates nothing: panic_start, then
 * panic_write for each piece, then panic_finish, which does not return. The platform writes the
 * `panic: ` before and the line end after. */
void panic_start(void);
void panic_write(const char *p, size_t n);
void panic_finish(void);
/* A bug in Anvil itself, never in the program: says so and ends the program (70). */
void runtime_error(const char *what);
/* Memory, never NULL (running out is a runtime error). xzalloc's is zero; a block is freed (or
 * resized) with the size it was asked for. */
void *xmalloc(size_t n);
void *xzalloc(size_t n);
void *xrealloc(void *block, size_t old, size_t n);
void xfree(void *block, size_t n);

#endif
