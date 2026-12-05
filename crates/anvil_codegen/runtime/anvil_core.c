/* Anvil runtime, the half that only touches memory: reference counting, text, arrays, maps,
 * sorting, integers as text, the random sequence and the panics those raise. It uses no output,
 * no threads and no files, and no C library beyond the memory functions; what it needs of the
 * system it asks the platform for (anvil_host.c, or anvil_free.c in a freestanding build; see
 * anvil_platform.h). */
#include "anvil_platform.h"
/* The hardware intrinsics on raw memory, as functions the native backend calls. */
#include "anvil_hw.h"

/* Objects allocated and not yet freed, counted and checked at exit only when ANVIL_CHECK_LEAKS is
 * set. Counted atomically, since parallel_map's workers allocate at once (reference counts are
 * not: workers never share an object). */
int leak_checking = 0;
int64_t live_objects = 0;
/* What the program's objects ask of the heap, counted when ANVIL_MEASURE names a file (`anvil
 * measure`), which gets the totals at exit: bytes asked for, the most held at once, and objects
 * made. Runs that are measured use one worker (ANVIL_THREADS=1), so the numbers are the same on
 * every run. */
int mem_measuring = 0;
const char *mem_file = NULL;
int64_t mem_allocated = 0, mem_live = 0, mem_peak = 0, mem_objects = 0;

/* `asked` bytes asked for, changing what is held by `change`. */
static void mem_note(int64_t asked, int64_t change) {
    if (!mem_measuring) return;
    ATOMIC_ADD(&mem_allocated, asked);
    int64_t live = ATOMIC_ADD(&mem_live, change) + change;
    if (live > mem_peak) mem_peak = live;
}

/* A new object of `size` bytes. */
void mem_object(int64_t size) {
    if (!mem_measuring) return;
    ATOMIC_ADD(&mem_objects, 1);
    mem_note(size, size);
}

/* Small objects and small element storage come from pools (anvil_platform.h): a free list per
 * size, refilled from chunks that are never given back, so asking for memory is a few
 * instructions. Whoever frees a block keeps it. Every block's size is known when it is freed (see
 * the callers). A freed object's rc stays 0, so the checks in anvil_retain and anvil_release
 * still see it. Hosted builds keep a pool per thread, and a worker's pool goes back to the spares
 * when it finishes, for the next worker; freestanding builds keep one in each core's context. */
#ifndef ANVIL_POOL_CHUNK
#define ANVIL_POOL_CHUNK (256 * 1024)
#endif

#ifdef ANVIL_FREESTANDING
#define POOL_HERE() (&ANVIL_HERE()->pool)
#else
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
    if (!p) p = xzalloc(sizeof(Pool));
    my_pool = p;
    return p;
}

void pool_give_back(void) {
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
int threads_started = 0;

/* This thread's pool, the slow way; callers test for the sole pool first (POOL_HERE), as MSVC
 * would not inline even this much, and a call an object cost more than the read it saved. */
static Pool *pool_find(void) {
    if (!threads_started) return sole_pool ? sole_pool : (sole_pool = pool_claim());
    return my_pool ? my_pool : pool_claim();
}

#define POOL_HERE() (!threads_started && sole_pool ? sole_pool : pool_find())
#endif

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
        p->bump = xmalloc(ANVIL_POOL_CHUNK);
        p->end = p->bump + ANVIL_POOL_CHUNK;
    }
    void *block = p->bump;
    p->bump += size;
    return block;
}

static void pool_free(void *block, size_t n) {
    if (n > POOL_LARGEST) {
        xfree(block, n);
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
    if (old > POOL_LARGEST && new_size > POOL_LARGEST) return xrealloc(block, old, new_size);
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
            xfree(m->table, (size_t)(m->mask + 1) * sizeof(MapSlot));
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

AnvStr *str_from(const char *p, int64_t len) {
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

char *i64_digits(int64_t v, char *end);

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

char *i64_digits(int64_t v, char *end) {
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

/* A message built in a buffer of `cap` bytes with no C library, giving what snprintf gave: what
 * does not fit is cut at cap - 1 bytes, the room snprintf keeps for its terminating zero. */
typedef struct {
    char *buf;
    size_t cap, len;
} Msg;

static void msg_bytes(Msg *m, const char *p, size_t n) {
    size_t room = m->cap - 1 - m->len;
    if (n > room) n = room;
    memcpy(m->buf + m->len, p, n);
    m->len += n;
}

static void msg_text(Msg *m, const char *s) { msg_bytes(m, s, strlen(s)); }

static void msg_i64(Msg *m, int64_t v) {
    char digits[24];
    char *start = i64_digits(v, digits + sizeof digits);
    msg_bytes(m, start, (size_t)(digits + sizeof digits - start));
}

static void msg_str(Msg *m, const AnvStr *s) { msg_bytes(m, s->bytes, (size_t)s->len); }

AnvStr *anvil_str_from_bool(int64_t v) { return v ? str_from("true", 4) : str_from("false", 5); }

/* ---- panics, written in pieces: saying one allocates nothing ---- */

/* A panic's message on its way out. Pieces gather here and go to panic_write a buffer at a time,
 * so a message of many small pieces (escapes, numbers) costs few writes. */
typedef struct {
    char buf[256];
    size_t len;
} Pieces;

static void piece(Pieces *t, const char *p, size_t n) {
    if (n > sizeof t->buf - t->len) {
        panic_write(t->buf, t->len);
        t->len = 0;
        if (n > sizeof t->buf) {
            panic_write(p, n);
            return;
        }
    }
    memcpy(t->buf + t->len, p, n);
    t->len += n;
}

static void piece_text(Pieces *t, const char *s) { piece(t, s, strlen(s)); }

static void piece_i64(Pieces *t, int64_t v) {
    char digits[24];
    char *start = i64_digits(v, digits + sizeof digits);
    piece(t, start, (size_t)(digits + sizeof digits - start));
}

static void pieces_end(Pieces *t) {
    panic_write(t->buf, t->len);
    panic_finish();
}

void panic_bytes(const char *p, int64_t len) {
    panic_start();
    panic_write(p, (size_t)len);
    panic_finish();
}

void anvil_panic(const AnvStr *message) { panic_bytes(message->bytes, message->len); }

/* panic(message): the message and where, as the interpreter words it. */
void anvil_panic_at(const AnvStr *message, const AnvStr *site) {
    Pieces t;
    t.len = 0;
    panic_start();
    piece(&t, message->bytes, (size_t)message->len);
    piece(&t, " (", 2);
    piece(&t, site->bytes, (size_t)site->len);
    piece(&t, ")", 1);
    pieces_end(&t);
}

/* What a failed assert(a == b) says, worded as ir::failed_sides words it. */
static void piece_quoted(Pieces *t, const char *s, int64_t n) {
    piece(t, "\"", 1);
    int64_t run = 0;
    for (int64_t i = 0; i < n; i++) {
        const char *escape;
        switch (s[i]) {
        case '"': escape = "\\\""; break;
        case '\\': escape = "\\\\"; break;
        case '\n': escape = "\\n"; break;
        case '\r': escape = "\\r"; break;
        case '\t': escape = "\\t"; break;
        default: continue;
        }
        piece(t, s + run, (size_t)(i - run));
        piece(t, escape, 2);
        run = i + 1;
    }
    piece(t, s + run, (size_t)(n - run));
    piece(t, "\"", 1);
}

static void piece_part(Pieces *t, const AnvStr *s, int64_t same) {
    int64_t from = same > 40 ? same - 40 : 0;
    if (from > s->len) from = s->len;
    while (from > 0 && from < s->len && ((unsigned char)s->bytes[from] & 0xC0) == 0x80) from--;
    int64_t end = from + 200 < s->len ? from + 200 : s->len;
    while (end > from && end < s->len && ((unsigned char)s->bytes[end] & 0xC0) == 0x80) end--;
    if (from > 0) piece_text(t, "...");
    piece_quoted(t, s->bytes + from, end - from);
    if (end < s->len) piece_text(t, "...");
}

void anvil_panic_sides(const AnvStr *message, const AnvStr *left, const AnvStr *right, int64_t text) {
    Pieces t;
    t.len = 0;
    panic_start();
    piece(&t, message->bytes, (size_t)message->len);
    piece_text(&t, "\n  left:  ");
    if (!text) {
        piece(&t, left->bytes, (size_t)left->len);
        piece_text(&t, "\n  right: ");
        piece(&t, right->bytes, (size_t)right->len);
    } else if (left->len <= 300 && right->len <= 300) {
        piece_quoted(&t, left->bytes, left->len);
        piece_text(&t, "\n  right: ");
        piece_quoted(&t, right->bytes, right->len);
    } else {
        int64_t same = 0;
        while (same < left->len && same < right->len && left->bytes[same] == right->bytes[same]) same++;
        piece_part(&t, left, same);
        piece_text(&t, "\n  right: ");
        piece_part(&t, right, same);
        piece_text(&t, "\n  first difference at byte ");
        piece_i64(&t, same);
        piece_text(&t, ", of ");
        piece_i64(&t, left->len);
        piece_text(&t, " and ");
        piece_i64(&t, right->len);
        piece_text(&t, " bytes");
    }
    pieces_end(&t);
}

/* A hardware intrinsic's argument it cannot take (ir::HwCheck): the texts the compiler wrote
 * around the value, so every check shares this one function. */
void anvil_panic_value(const AnvStr *before, int64_t v, const AnvStr *after) {
    Pieces t;
    t.len = 0;
    panic_start();
    piece(&t, before->bytes, (size_t)before->len);
    piece_i64(&t, v);
    piece(&t, after->bytes, (size_t)after->len);
    pieces_end(&t);
}

/* Same text as ir::index_message. */
void anvil_panic_index(int64_t index, int64_t len, const AnvStr *site) {
    char buf[512];
    Msg m = {buf, sizeof buf, 0};
    msg_text(&m, "index ");
    msg_i64(&m, index);
    msg_text(&m, " out of bounds for length ");
    msg_i64(&m, len);
    msg_text(&m, " at ");
    msg_str(&m, site);
    panic_bytes(buf, (int64_t)m.len);
}

/* main's i64 result becomes the exit code; outside 0..=255 is a panic (same text as ir::main_exit_message). */
void anvil_check_exit(int64_t code) {
    if (code < 0 || code > 255) {
        char buf[128];
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "main returned ");
        msg_i64(&m, code);
        msg_text(&m, ", outside the exit code range 0..=255");
        panic_bytes(buf, (int64_t)m.len);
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

void retain_elements(AnvArr *a) {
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
 * compiled code calls it: n copies of v at once. A large array of zeros comes from xzalloc (calloc), whose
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
        a->data = xzalloc((size_t)bytes);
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
    Msg m = {buf, sizeof buf, 0};
    msg_text(&m, "slice ");
    msg_i64(&m, from);
    msg_text(&m, "..");
    msg_i64(&m, to);
    msg_text(&m, " ");
    msg_text(&m, what);
    if (len >= 0) {
        msg_text(&m, " ");
        msg_i64(&m, len);
    }
    msg_text(&m, " at ");
    msg_str(&m, site);
    panic_bytes(buf, (int64_t)m.len);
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
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "find from ");
        msg_i64(&m, at);
        msg_text(&m, " out of bounds for length ");
        msg_i64(&m, s->len);
        msg_text(&m, " at ");
        msg_str(&m, site);
        panic_bytes(buf, (int64_t)m.len);
    }
    return find_at(s, t, at);
}

void anvil_panic_word_at(int64_t at, int64_t len, const AnvStr *site) {
    char buf[512];
    Msg m = {buf, sizeof buf, 0};
    msg_text(&m, "word at ");
    msg_i64(&m, at);
    msg_text(&m, " out of bounds for length ");
    msg_i64(&m, len);
    msg_text(&m, " at ");
    msg_str(&m, site);
    panic_bytes(buf, (int64_t)m.len);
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
    return xzalloc((size_t)slots * sizeof(MapSlot));
}

/* Table with room for twice the elements. */
static void table_grow(AnvMap *m) {
    int64_t slots = (m->mask + 1) * 2;
    MapSlot *table = table_new(slots);
    for (int64_t i = 0; i <= m->mask; i++)
        if (m->table[i].where) table_put(table, slots - 1, m->table[i].hash, m->table[i].where);
    mem_note(0, -(m->mask + 1) * (int64_t)sizeof(MapSlot));
    xfree(m->table, (size_t)(m->mask + 1) * sizeof(MapSlot));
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
        xfree(pre, (size_t)(t * 2) * sizeof(Prefixed));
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
    xfree(place, (size_t)n * sizeof(uint32_t));
    xfree(order, (size_t)n * sizeof(int64_t));
    xfree(tail, (size_t)(t * 2) * sizeof(int64_t));
}

/* SplitMix64 from seed 0; mirrors ir::Random. A freestanding build keeps one sequence per core. */
#ifdef ANVIL_FREESTANDING
#define random_state (ANVIL_HERE()->random_state)
#else
static uint64_t random_state = 0;
#endif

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
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "random_below(");
        msg_i64(&m, n);
        msg_text(&m, ") needs a bound above 0 at ");
        msg_str(&m, site);
        panic_bytes(buf, (int64_t)m.len);
    }
    uint64_t m = (uint64_t)n;
    uint64_t reject = (0 - m) % m;
    for (;;) {
        uint64_t x = random_next();
        if (x >= reject) return (int64_t)(x % m);
    }
}

/* Floating point, here and below, is left out of a freestanding build of a program with no f64
 * (ANVIL_NO_FLOATS, which the build sets), so it compiles with -mgeneral-regs-only. */
#ifndef ANVIL_NO_FLOATS
double anvil_random_f64(void) { return (double)(random_next() >> 11) * (1.0 / 9007199254740992.0); }
#endif

/* Whether `s` is UTF-8 as Rust's from_utf8 accepts it: no overlong forms, no surrogates,
 * nothing above U+10FFFF. */
int utf8_valid(const unsigned char *s, int64_t len) {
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

/* ---- bytes (a bytes value is a str object whose bytes need not be UTF-8) ---- */

/* Same text as ir::byte_message. */
AnvStr *anvil_bytes_of(const AnvArr *xs, const AnvStr *site) {
    AnvStr *s = str_new(xs->len);
    for (int64_t i = 0; i < xs->len; i++) {
        int64_t v = *(const int64_t *)(xs->data + i * xs->ti->elem_size);
        if (v < 0 || v > 255) {
            anvil_release((AnvObj *)s);
            char buf[512];
            Msg m = {buf, sizeof buf, 0};
            msg_text(&m, "bytes_of got ");
            msg_i64(&m, v);
            msg_text(&m, ", which is not a byte (0..=255), at ");
            msg_str(&m, site);
            panic_bytes(buf, (int64_t)m.len);
        }
        s->bytes[i] = (char)v;
    }
    return s;
}

/* x.to_byte() outside 0..=255: same text as ir::to_byte_message. */
static void to_byte_panic(int64_t v, const AnvStr *site) {
    char buf[512];
    Msg m = {buf, sizeof buf, 0};
    msg_text(&m, "to_byte of ");
    msg_i64(&m, v);
    msg_text(&m, ", which is not a byte (0..=255), at ");
    msg_str(&m, site);
    panic_bytes(buf, (int64_t)m.len);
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
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "word_bytes of ");
        msg_i64(&m, n);
        msg_text(&m, " bytes out of bounds for ");
        msg_i64(&m, ws->len);
        msg_text(&m, " words at ");
        msg_str(&m, site);
        panic_bytes(buf, (int64_t)m.len);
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
    xfree(tmp, (size_t)size);
    return b;
}

/* The element kinds `sorted` takes. */
enum { SORT_I64 = 0, SORT_F64 = 1, SORT_STR = 2 };

static int sort_before(const char *x, const char *y, int64_t kind) {
    switch (kind) {
    case SORT_I64: return *(const int64_t *)x < *(const int64_t *)y;
#ifndef ANVIL_NO_FLOATS
    case SORT_F64: return *(const double *)x < *(const double *)y;
#endif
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
    size_t top_size = sizeof(int64_t) * (2 * 257 + 7 * 256);
    int64_t *top = xmalloc(top_size);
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
    xfree(top, top_size);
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
    xfree(signs, (size_t)zeros + 1);
}

/* `sorted` on numbers and text; takes the array's reference (see `taken`). */
AnvArr *anvil_arr_sorted(AnvArr *a, int64_t kind, const AnvStr *message) {
#ifndef ANVIL_NO_FLOATS
    if (kind == SORT_F64)
        for (int64_t i = 0; i < a->len; i++)
            if (isnan(*(const double *)(a->data + i * 8))) anvil_panic(message);
#else
    (void)message;
#endif
    AnvArr *b = taken(a);
    char *tmp = xmalloc((size_t)(b->len * 8 + 8));
    /* Numbers by their bits, which beats comparing from about a thousand on; text by comparison. */
    if (kind != SORT_STR && b->len >= 1024) radix_sort(b->data, tmp, b->len, kind);
    else merge_sort(b->data, tmp, b->len, kind);
    xfree(tmp, (size_t)(b->len * 8 + 8));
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
    xfree(tmp, (size_t)((b->len + 1) * size));
    return b;
}

/* The amount of a shift, which must be in 0..=63; same text as ir::shift_message. */
int64_t anvil_check_shift(int64_t n, const AnvStr *site) {
    if (n < 0 || n > 63) {
        char buf[512];
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "shift by ");
        msg_i64(&m, n);
        msg_text(&m, " at ");
        msg_str(&m, site);
        msg_text(&m, "; shifts take 0..=63");
        panic_bytes(buf, (int64_t)m.len);
    }
    return n;
}

/* base to the power of n, stopping at INT64_MIN or INT64_MAX; a negative n panics with the text of
   ir::pow_message. Mirrors ir::saturating_pow. */
int64_t anvil_saturating_pow(int64_t base, int64_t n, const AnvStr *site) {
    if (n < 0) {
        char buf[512];
        Msg m = {buf, sizeof buf, 0};
        msg_text(&m, "saturating_pow by ");
        msg_i64(&m, n);
        msg_text(&m, " at ");
        msg_str(&m, site);
        msg_text(&m, "; exponents take 0 or more");
        panic_bytes(buf, (int64_t)m.len);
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

/* ---- trim and parsing (ir::trim_text, parse_i64_text, parse_f64_text) ---- */

static int trimmed(char c) { return c == ' ' || c == '\t' || c == '\r' || c == '\n'; }

AnvStr *anvil_str_trim(const AnvStr *s) {
    int64_t a = 0, b = s->len;
    while (a < b && trimmed(s->bytes[a])) a++;
    while (b > a && trimmed(s->bytes[b - 1])) b--;
    return str_from(s->bytes + a, b - a);
}

/* Whether the last parse succeeded. */
#ifndef ANVIL_FREESTANDING
THREAD_LOCAL int64_t parse_ok = 0;
#endif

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

#ifndef ANVIL_NO_FLOATS
/* ---- floats as text, exactly and with no C library (docs/SPEC.md, "Text of values") ----
 * What the interpreter's ir::format_f64, ir::fixed_text and ir::parse_f64_text say, worked out
 * with whole numbers: a double is f * 2^e exactly, so every decision (which digits, which way a
 * tie goes, whether text reads back as the same double) is a comparison of integers. */

/* A whole number of up to BIG_LIMBS 32-bit limbs, least significant first, with no zero limbs at
 * the top. The largest needed is a parse's 10^1124 times 2^56 (3790 bits, 119 limbs). */
#define BIG_LIMBS 128
typedef struct {
    int n;
    uint32_t d[BIG_LIMBS];
} Big;

static void big_set(Big *b, uint64_t v) {
    b->n = 0;
    while (v) {
        b->d[b->n++] = (uint32_t)v;
        v >>= 32;
    }
}

static void big_copy(Big *to, const Big *from) {
    to->n = from->n;
    for (int i = 0; i < from->n; i++) to->d[i] = from->d[i];
}

static void big_mul_small(Big *b, uint32_t m) {
    uint64_t carry = 0;
    for (int i = 0; i < b->n; i++) {
        uint64_t t = (uint64_t)b->d[i] * m + carry;
        b->d[i] = (uint32_t)t;
        carry = t >> 32;
    }
    if (carry) b->d[b->n++] = (uint32_t)carry;
}

static void big_add_small(Big *b, uint32_t a) {
    uint64_t carry = a;
    for (int i = 0; i < b->n && carry; i++) {
        uint64_t t = (uint64_t)b->d[i] + carry;
        b->d[i] = (uint32_t)t;
        carry = t >> 32;
    }
    if (carry) b->d[b->n++] = (uint32_t)carry;
}

static void big_mul_pow10(Big *b, int k) {
    static const uint32_t small[9] = {1, 10, 100, 1000, 10000, 100000, 1000000, 10000000, 100000000};
    for (; k >= 9; k -= 9) big_mul_small(b, 1000000000u);
    if (k) big_mul_small(b, small[k]);
}

static void big_shl(Big *b, int s) {
    if (b->n == 0 || s == 0) return;
    int limbs = s / 32, bits = s % 32;
    if (bits) {
        uint32_t carry = 0;
        for (int i = 0; i < b->n; i++) {
            uint32_t v = b->d[i];
            b->d[i] = (v << bits) | carry;
            carry = v >> (32 - bits);
        }
        if (carry) b->d[b->n++] = carry;
    }
    if (limbs) {
        for (int i = b->n - 1; i >= 0; i--) b->d[i + limbs] = b->d[i];
        for (int i = 0; i < limbs; i++) b->d[i] = 0;
        b->n += limbs;
    }
}

static int big_bits(const Big *b) {
    if (b->n == 0) return 0;
    uint32_t top = b->d[b->n - 1];
    int bits = 0;
    while (top) {
        bits++;
        top >>= 1;
    }
    return (b->n - 1) * 32 + bits;
}

static int big_cmp(const Big *a, const Big *b) {
    if (a->n != b->n) return a->n < b->n ? -1 : 1;
    for (int i = a->n - 1; i >= 0; i--)
        if (a->d[i] != b->d[i]) return a->d[i] < b->d[i] ? -1 : 1;
    return 0;
}

/* a -= b, for a >= b. */
static void big_sub(Big *a, const Big *b) {
    int64_t borrow = 0;
    for (int i = 0; i < a->n; i++) {
        int64_t t = (int64_t)a->d[i] - (i < b->n ? (int64_t)b->d[i] : 0) - borrow;
        borrow = t < 0;
        a->d[i] = (uint32_t)(t + (borrow ? ((int64_t)1 << 32) : 0));
    }
    while (a->n > 0 && a->d[a->n - 1] == 0) a->n--;
}

/* Compares a + b with c. */
static int big_cmp_sum(const Big *a, const Big *b, const Big *c) {
    Big sum;
    int n = a->n > b->n ? a->n : b->n;
    uint64_t carry = 0;
    for (int i = 0; i < n; i++) {
        uint64_t t = (uint64_t)(i < a->n ? a->d[i] : 0) + (i < b->n ? b->d[i] : 0) + carry;
        sum.d[i] = (uint32_t)t;
        carry = t >> 32;
    }
    sum.n = n;
    if (carry) sum.d[sum.n++] = (uint32_t)carry;
    return big_cmp(&sum, c);
}

/* b / 10^9, leaving the remainder. */
static uint32_t big_div_billion(Big *b) {
    uint64_t rem = 0;
    for (int i = b->n - 1; i >= 0; i--) {
        uint64_t t = (rem << 32) | b->d[i];
        b->d[i] = (uint32_t)(t / 1000000000u);
        rem = t % 1000000000u;
    }
    while (b->n > 0 && b->d[b->n - 1] == 0) b->n--;
    return (uint32_t)rem;
}

static double f64_inf(void) {
    uint64_t bits = (uint64_t)0x7ff << 52;
    double d;
    memcpy(&d, &bits, sizeof d);
    return d;
}

/* A finite double's parts: |v| = f * 2^e, f below 2^53. */
static void f64_parts(double v, uint64_t *f, int *e) {
    uint64_t bits;
    memcpy(&bits, &v, sizeof bits);
    uint64_t mant = bits & (((uint64_t)1 << 52) - 1);
    int biased = (int)((bits >> 52) & 0x7ff);
    *f = biased ? mant | ((uint64_t)1 << 52) : mant;
    *e = biased ? biased - 1075 : -1074;
}

/* The shortest digits that read back as v (finite, above 0): for each count from 1, the digits
 * rounded to the nearest (ties to even, by the exact value), until they lie inside the interval of
 * decimals that read back as v. Its ends are halfway to the neighbouring doubles, in it when f is
 * even, as reading rounds a tie to the even one. The digits go to out; returns how many, and the
 * decimal exponent of the first in *exp10. Steele and White's scaling, with r/s the value and
 * mp/s, mm/s the half gaps above and below it. */
static int shortest_digits(double v, char *out, int *exp10) {
    uint64_t f;
    int e;
    f64_parts(v, &f, &e);
    int even = (f & 1) == 0;
    /* The double below is closer when v is a power of two above the smallest normal one. */
    int closer = f == ((uint64_t)1 << 52) && e > -1074;
    Big r, s, mp, mm;
    big_set(&r, f);
    big_set(&s, 1);
    big_set(&mp, 1);
    if (e >= 0) {
        big_shl(&r, e + (closer ? 2 : 1));
        big_shl(&s, closer ? 2 : 1);
        big_shl(&mp, e + (closer ? 1 : 0));
        big_set(&mm, 1);
        big_shl(&mm, e);
    } else {
        big_shl(&r, closer ? 2 : 1);
        big_shl(&s, (closer ? 2 : 1) - e);
        if (closer) big_shl(&mp, 1);
        big_set(&mm, 1);
    }
    /* 10^k <= v < 10^(k+1): an estimate from the binary exponent, then put right. */
    int top = e - 1;
    for (uint64_t x = f; x; x >>= 1) top++;
    int64_t t = (int64_t)top * 78913;
    int k = (int)(t >= 0 ? t >> 18 : -((-t + (1 << 18) - 1) >> 18));
    if (k >= 0) {
        big_mul_pow10(&s, k);
    } else {
        big_mul_pow10(&r, -k);
        big_mul_pow10(&mp, -k);
        big_mul_pow10(&mm, -k);
    }
    Big ten_s;
    big_copy(&ten_s, &s);
    big_mul_small(&ten_s, 10);
    if (big_cmp(&r, &ten_s) >= 0) {
        k++;
        big_copy(&s, &ten_s);
    } else if (big_cmp(&r, &s) < 0) {
        k--;
        big_mul_small(&r, 10);
        big_mul_small(&mp, 10);
        big_mul_small(&mm, 10);
    }
    int n = 0;
    for (;;) {
        if (n > 0) {
            big_mul_small(&r, 10);
            big_mul_small(&mp, 10);
            big_mul_small(&mm, 10);
        }
        int d = 0;
        while (big_cmp(&r, &s) >= 0) {
            big_sub(&r, &s);
            d++;
        }
        out[n++] = (char)('0' + d);
        /* Rounded to n digits: up when what is left is over half a digit, or half and d odd. */
        Big twice;
        big_copy(&twice, &r);
        big_shl(&twice, 1);
        int half = big_cmp(&twice, &s);
        int up = half > 0 || (half == 0 && (d & 1));
        int inside;
        if (up) {
            int c = big_cmp_sum(&r, &mp, &s); /* s - r against mp */
            inside = even ? c >= 0 : c > 0;
        } else {
            int c = big_cmp(&r, &mm);
            inside = even ? c <= 0 : c < 0;
        }
        if (inside || n == 17) {
            if (up) {
                int i = n - 1;
                while (i >= 0 && out[i] == '9') out[i--] = '0';
                if (i < 0) {
                    out[0] = '1';
                    k++;
                } else {
                    out[i]++;
                }
            }
            while (n > 1 && out[n - 1] == '0') n--;
            *exp10 = k;
            return n;
        }
    }
}

/* v as print writes it: Anvil's layout (ir::format_f64). out holds 32 bytes. */
int format_f64(double v, char *out) {
    if (isnan(v)) {
        memcpy(out, "nan", 3);
        return 3;
    }
    uint64_t bits;
    memcpy(&bits, &v, sizeof bits);
    int n = 0;
    if (bits >> 63) out[n++] = '-';
    if ((bits & ~((uint64_t)1 << 63)) == ((uint64_t)0x7ff << 52)) {
        memcpy(out + n, "inf", 3);
        return n + 3;
    }
    char digits[20];
    int nd, exp10;
    if ((bits & ~((uint64_t)1 << 63)) == 0) {
        digits[0] = '0';
        nd = 1;
        exp10 = 0;
    } else {
        nd = shortest_digits(v < 0 ? -v : v, digits, &exp10);
    }
    if (exp10 >= -5 && exp10 < 17) {
        if (exp10 < 0) {
            out[n++] = '0';
            out[n++] = '.';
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
        out[n++] = 'e';
        char buf[8];
        char *start = i64_digits(exp10, buf + sizeof buf);
        for (; start < buf + sizeof buf; start++) out[n++] = *start;
    }
    return n;
}

AnvStr *anvil_str_from_f64(double v) {
    char buf[32];
    return str_from(buf, format_f64(v, buf));
}

/* x.fixed(n): the decimal with n digits after the point nearest x, ties to even by the exact value
 * (ir::fixed_text); a value that rounds to zero keeps its sign, as -0.0 does. */
AnvStr *anvil_f64_fixed(double v, int64_t n, const AnvStr *message) {
    if (n < 0 || n > 17) anvil_panic(message);
    if (isnan(v)) return str_from("nan", 3);
    uint64_t bits;
    memcpy(&bits, &v, sizeof bits);
    int neg = (int)(bits >> 63);
    if ((bits & ~((uint64_t)1 << 63)) == ((uint64_t)0x7ff << 52)) return neg ? str_from("-inf", 4) : str_from("inf", 3);
    uint64_t f;
    int e;
    f64_parts(v, &f, &e);
    /* N = |v| * 10^n, rounded to a whole number. */
    Big N;
    big_set(&N, f);
    big_mul_pow10(&N, (int)n);
    if (e >= 0) {
        big_shl(&N, e);
    } else {
        int shift = -e;
        /* The bit below the point, and whether any below it is set. */
        int half = 0, sticky = 0;
        for (int i = 0; i < shift && i / 32 < N.n; i++) {
            int bit = (int)((N.d[i / 32] >> (i % 32)) & 1);
            if (i == shift - 1)
                half = bit;
            else
                sticky |= bit;
        }
        /* N >>= shift */
        int limbs = shift / 32, bits_ = shift % 32;
        if (limbs >= N.n) {
            N.n = 0;
        } else {
            for (int i = 0; i + limbs < N.n; i++) {
                uint64_t lo = N.d[i + limbs];
                uint64_t hi = i + limbs + 1 < N.n ? N.d[i + limbs + 1] : 0;
                N.d[i] = (uint32_t)(((hi << 32) | lo) >> bits_);
            }
            N.n -= limbs;
            while (N.n > 0 && N.d[N.n - 1] == 0) N.n--;
        }
        int odd = N.n > 0 && (N.d[0] & 1);
        if (half && (sticky || odd)) big_add_small(&N, 1);
    }
    /* N's digits, least significant first, nine at a time. */
    char rev[400];
    int len = 0;
    while (N.n > 0) {
        uint32_t part = big_div_billion(&N);
        for (int i = 0; i < 9; i++) {
            rev[len++] = (char)('0' + part % 10);
            part /= 10;
        }
    }
    while (len > 0 && rev[len - 1] == '0') len--;
    while (len <= n) rev[len++] = '0'; /* at least one digit before the point */
    char out[420];
    int m = 0;
    if (neg) out[m++] = '-';
    for (int i = len - 1; i >= 0; i--) {
        if (i == n - 1) out[m++] = '.';
        out[m++] = rev[i];
    }
    return str_from(out, m);
}

/* The double nearest M * 10^q (M has `nd` digits, at least one, the first not 0), or infinity
 * past the largest; exact. Clinger's fast path when M and 10^|q| are both exact doubles; else
 * the value is a fraction num/den of whole numbers and its bits are found by division. */
static double nearest_double(const char *digits, int nd, int q) {
    static const double tens[23] = {1e0,  1e1,  1e2,  1e3,  1e4,  1e5,  1e6,  1e7,  1e8,  1e9,  1e10, 1e11,
                                    1e12, 1e13, 1e14, 1e15, 1e16, 1e17, 1e18, 1e19, 1e20, 1e21, 1e22};
    if (nd + q > 310) return f64_inf();
    if (nd + q < -324) return 0.0;
    if (nd <= 15 && q >= -22 && q <= 22) {
        uint64_t w = 0;
        for (int i = 0; i < nd; i++) w = w * 10 + (uint64_t)(digits[i] - '0');
        double d = (double)w;
        return q >= 0 ? d * tens[q] : d / tens[-q];
    }
    Big num, den;
    big_set(&num, 0);
    for (int i = 0; i < nd; i++) {
        big_mul_small(&num, 10);
        big_add_small(&num, (uint32_t)(digits[i] - '0'));
    }
    big_set(&den, 1);
    if (q >= 0)
        big_mul_pow10(&num, q);
    else
        big_mul_pow10(&den, -q);
    /* 2^e2 <= num/den < 2^(e2+1) */
    int e2 = big_bits(&num) - big_bits(&den);
    {
        Big a, b;
        big_copy(&a, &num);
        big_copy(&b, &den);
        if (e2 >= 0)
            big_shl(&b, e2);
        else
            big_shl(&a, -e2);
        if (big_cmp(&a, &b) < 0) e2--;
    }
    if (e2 > 1023) return f64_inf();
    /* Bits kept: 53, fewer below the smallest normal double; then one more, to round by. The value
     * times 2^shift is below 2^(kept + 1). */
    int kept = e2 >= -1022 ? 53 : 53 - (-1022 - e2);
    if (kept < 0) return 0.0; /* below half the smallest double */
    int shift = kept - e2;    /* = kept + 1 - 1 - e2 */
    if (shift >= 0)
        big_shl(&num, shift);
    else
        big_shl(&den, -shift);
    /* Q = num / den, below 2^(kept + 1): one bit at a time. */
    uint64_t Q = 0;
    Big part;
    for (int i = kept; i >= 0; i--) {
        big_copy(&part, &den);
        big_shl(&part, i);
        if (big_cmp(&num, &part) >= 0) {
            big_sub(&num, &part);
            Q |= (uint64_t)1 << i;
        }
    }
    int round = (int)(Q & 1), sticky = num.n > 0;
    Q >>= 1;
    if (round && (sticky || (Q & 1))) Q++;
    /* Q * 2^(e2 - kept + 1): a subnormal's bits are Q itself (its exponent is -1074), and a
     * normal one's are its exponent above Q's top bit. */
    int ex = e2 - kept + 1;
    if (Q == 0) return 0.0;
    uint64_t bits;
    if (ex == -1074 && Q < ((uint64_t)1 << 52)) {
        bits = Q;
    } else {
        if (Q == ((uint64_t)1 << 53)) {
            Q >>= 1;
            ex++;
        }
        int unbiased = ex + 52;
        if (unbiased > 1023) return f64_inf();
        bits = ((uint64_t)(unbiased + 1023) << 52) | (Q & (((uint64_t)1 << 52) - 1));
    }
    double d;
    memcpy(&d, &bits, sizeof d);
    return d;
}

/* parse_f64 (ir::parse_f64_text): an optional `-`, digits, optionally `.` and digits, optionally
 * `e` or `E`, an optional sign and digits; the nearest double, which must be finite. */
double anvil_str_parse_f64(const AnvStr *s) {
    parse_ok = 0;
    const char *p = s->bytes;
    int64_t len = s->len, i = 0;
    int neg = len > 0 && p[0] == '-';
    i = neg;
    /* Significant digits, kept up to MAX_DIGITS, and a decimal exponent. Halfway between two
     * doubles has at most 768 significant digits, so past 800 only whether any is not 0 counts:
     * a 1 after the last kept one stands for them. */
    enum { MAX_DIGITS = 800 };
    char digits[MAX_DIGITS + 1];
    int nd = 0, sticky = 0;
    int64_t q = 0;
    int64_t start = i;
    for (; i < len && p[i] >= '0' && p[i] <= '9'; i++) {
        if (nd == 0 && p[i] == '0') continue;
        if (nd < MAX_DIGITS)
            digits[nd++] = p[i];
        else {
            q++;
            sticky |= p[i] != '0';
        }
    }
    if (i == start) return 0.0;
    if (i < len && p[i] == '.') {
        int64_t from = ++i;
        for (; i < len && p[i] >= '0' && p[i] <= '9'; i++) {
            if (nd == 0 && p[i] == '0') {
                q--;
                continue;
            }
            if (nd < MAX_DIGITS) {
                digits[nd++] = p[i];
                q--;
            } else {
                sticky |= p[i] != '0';
            }
        }
        if (i == from) return 0.0;
    }
    if (i < len && (p[i] == 'e' || p[i] == 'E')) {
        i++;
        int eneg = 0;
        if (i < len && (p[i] == '+' || p[i] == '-')) eneg = p[i++] == '-';
        int64_t from = i, x = 0;
        for (; i < len && p[i] >= '0' && p[i] <= '9'; i++)
            if (x < 100000000) x = x * 10 + (p[i] - '0');
        if (i == from) return 0.0;
        q += eneg ? -x : x;
    }
    if (i != len) return 0.0;
    double v = 0.0;
    if (nd > 0) {
        if (sticky) {
            digits[nd++] = '1';
            q--;
        }
        /* Far past either end, the answer is known without the digits. */
        if (q > 400)
            v = f64_inf();
        else if (q < -2000)
            v = 0.0;
        else
            v = nearest_double(digits, nd, (int)q);
    }
    if (v - v != 0.0) return 0.0; /* infinite */
    parse_ok = 1;
    return neg ? -v : v;
}
#endif /* ANVIL_NO_FLOATS */
