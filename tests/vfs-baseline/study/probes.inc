/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Single-threaded test. Record only call metadata and write after verification. */
static struct {
    void *p;
    char kind;
} opened[32];
static struct {
    const char *name;
    char kind, op;
    sqlite3_int64 offset;
    int bytes, code;
    double seconds;
} events[65536];
static size_t used;
double probe_now(void) { return now(); }
void probe_open(void *p, int flags) {
    for (int i = 0; i < 32; ++i) {
        if (opened[i].p && opened[i].p != p)
            continue;
        opened[i].p = p;
        opened[i].kind = flags & SQLITE_OPEN_MAIN_DB ? 'D' : flags & SQLITE_OPEN_WAL ? 'L' : 'J';
        return;
    }
    CHECK(0);
}
void probe_io(void *p, char op, sqlite3_int64 at, int n, int code, double elapsed) {
    if (!phase)
        return;
    for (int i = 0; i < 32; ++i) {
        if (opened[i].p != p)
            continue;
        CHECK(used < sizeof(events) / sizeof(*events));
        events[used++] = (typeof(events[0])){phase, opened[i].kind, op, at, n, code, elapsed};
        return;
    }
    CHECK(0);
}
/* The extra read only warms the existing OS cache. The original xRead still
 * runs, fills its own buffer and determines the result. No content is saved.
 * The three measured phases use a single stable input file apiece. */
static int ahead;
void probe_ahead(sqlite3_file *file, sqlite3_int64 at, int n) {
    static unsigned char discard[65536];
    static const char *stream;
    static sqlite3_int64 prev, limit, end;
    static int streak;
    if (!ahead || !phase || n != 4096)
        return;
    if (stream != phase) {
        stream = phase;
        prev = at;
        limit = end = 0;
        streak = 0;
        return;
    }
    sqlite3_int64 delta = at - prev;
    prev = at;
    if (delta < 4096 || delta >= 8192) {
        streak = 0;
        end = 0;
        return;
    }
    if (++streak < 2 || at + n <= end)
        return;
    if (!limit)
        CHECK(file->pMethods->xFileSize(file, &limit) == SQLITE_OK);
    sqlite3_int64 base = (at + 4095) & ~(sqlite3_int64)4095;
    if (base >= limit)
        return;
    int len = limit - base < 65536 ? (int)(limit - base) : 65536;
    double start_read = now();
    int rc = file->pMethods->xRead(file, discard, len, base);
    probe_io(file, 'A', base, len, rc, now() - start_read);
    CHECK(rc == SQLITE_OK);
    end = base + len;
}
static void dump_events(void) {
    for (size_t i = 0; i < used; ++i) {
        typeof(events[0]) e = events[i];
        printf("io,%s,%c,%c,%lld,%d,%d,%.3f\n", e.name, e.kind, e.op, (long long)e.offset, e.bytes,
               e.code, e.seconds * 1e6);
    }
}
static void order_tests(void) {
    const int steps[] = {1, 256, 2, 1};
    const char *names[] = {"ascending", "descending", "step2", "ascending_again"};
    for (int j = 0; j < 4; ++j) {
        File h = file(names[j], 1);
        io(h, 1, buf, M, 0);
        io(h, 1, buf + M, 4096, M);
        flush(h);
        for (int i = 0; i < 257; ++i)
            io(h, 0, out, 4096, i * 4096);
        /* Same 257 pages, 16 passes, first read always at offset 0. */
        RUN(names[j], 257 * 16, 4096, int at = (i * steps[j] % 257) * 4096; io(h, 0, out, 4096, at);
            CHECK(out[0] == buf[at]));
        done(h);
        CHECK(!remove(names[j]));
    }
}
