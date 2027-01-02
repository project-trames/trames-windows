/* SPDX-License-Identifier: GPL-3.0-or-later */
#define _GNU_SOURCE
#include <errno.h>
#include <sqlite3.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#define CHECK(x)                                                                                   \
    do {                                                                                           \
        if (!(x)) {                                                                                \
            fprintf(stderr, "failed line %d: %s errno=%d\n", __LINE__, #x, errno);                 \
            exit(2);                                                                               \
        }                                                                                          \
    } while (0)
#ifdef _WIN32
#include <direct.h>
#include <windows.h>
typedef HANDLE File;
#define mkdir1(x) _mkdir(x)
#define chdir _chdir
#define rmdir _rmdir
static double now(void) {
    LARGE_INTEGER a, b;
    QueryPerformanceCounter(&a);
    QueryPerformanceFrequency(&b);
    return (double)a.QuadPart / b.QuadPart;
}
static File file(const char *p, int create) {
    File h = CreateFileA(p, GENERIC_READ | GENERIC_WRITE, 7, NULL,
                         create ? CREATE_NEW : OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, NULL);
    CHECK(h != INVALID_HANDLE_VALUE);
    return h;
}
static void io(File h, int writeop, void *buf, int n, int offset) {
    OVERLAPPED o = {0};
    o.Offset = offset;
    DWORD got = 0;
    CHECK((writeop ? WriteFile(h, buf, n, &got, &o) : ReadFile(h, buf, n, &got, &o)) &&
          got == (DWORD)n);
}
#define flush(h) CHECK(FlushFileBuffers(h))
#define done(h) CHECK(CloseHandle(h))
#else
#include <dirent.h>
#include <fcntl.h>
#include <pthread.h>
#include <sys/mman.h>
#include <time.h>
#include <unistd.h>
typedef int File;
#define mkdir1(x) mkdir(x, 0700)
static double now(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec + t.tv_nsec * 1.e-9;
}
static File file(const char *p, int create) {
    int f = open(p, O_RDWR | (create ? O_CREAT | O_EXCL : 0), 0600);
    CHECK(f >= 0);
    return f;
}
static void io(File f, int w, void *buf, int n, int off) {
    CHECK((w ? pwrite(f, buf, n, off) : pread(f, buf, n, off)) == n);
}
#define flush(h) CHECK(fsync(h) == 0)
#define done(h) CHECK(close(h) == 0)
#endif
#define M (1024 * 1024)
#define SIZE (16 * M)
#define N 256
static unsigned char buf[SIZE], out[M];
static double times[8192], start, one;
static int cmp(const void *a, const void *b) {
    double d = *(double *)a - *(double *)b;
    return (d > 0) - (d < 0);
}
static void report(const char *name, int n, int bytes, double secs, double *v) {
    if (v)
        qsort(v, n, sizeof(double), cmp);
    printf("%s,%d,%d,%.9f,%.3f,%.3f,%.3f,%.3f\n", name, n, bytes, secs, n / secs,
           (double)bytes * n / M / secs, v ? v[(n - 1) / 2] * 1e6 : 0,
           v ? v[(95 * n - 1) / 100] * 1e6 : 0);
    fflush(stdout);
}
#define RUN(label, num, bytes, ...)                                                                \
    do {                                                                                           \
        int reps = (num);                                                                          \
        start = now();                                                                             \
        for (int i = 0; i < reps; i++) {                                                           \
            one = now();                                                                           \
            __VA_ARGS__;                                                                           \
            times[i] = now() - one;                                                                \
        }                                                                                          \
        report(label, reps, bytes, now() - start, times);                                          \
    } while (0)
static void bulk(void) {
    File h = file("bulk", 1);
    char name[64];
    for (int b = 4096; b <= M; b *= 16) {
        snprintf(name, 64, "write_%d", b);
        RUN(name, SIZE / b, b, io(h, 1, buf + i * b, b, i * b));
        snprintf(name, 64, "sync_%d", b);
        RUN(name, 1, 0, flush(h));
        snprintf(name, 64, "read_%d", b);
        RUN(name, SIZE / b, b, io(h, 0, out, b, i * b); CHECK(out[0] == buf[i * b]));
    }
    RUN("hot_read", 4096, 4096, io(h, 0, out, 4096, (i % 32) * 4096));
    RUN("random_read", 2048, 4096, int a = ((i * 1753) % 4096) * 4096; io(h, 0, out, 4096, a);
        CHECK(out[0] == buf[a]));
    RUN("random_write", 1024, 4096, int a = ((i * 1753) % 4096) * 4096; io(h, 1, buf + a, 4096, a));
    flush(h);
    RUN("sync_clean", 50, 0, flush(h));
    RUN("write_sync", 64, 4096, io(h, 1, buf + i * 4096, 4096, i * 4096); flush(h));
    RUN(
        "batch32_sync", 16, 32 * 4096, for (int j = 0; j < 32; j++) {
            int a = (i * 32 + j) * 4096;
            io(h, 1, buf + a, 4096, a);
        } flush(h));
    done(h);
    h = file("bulk", 0);
    for (int j = 0; j < SIZE; j += M) {
        io(h, 0, out, M, j);
        CHECK(!memcmp(out, buf + j, M));
    }
#ifdef _WIN32
    HANDLE mapping = CreateFileMappingA(h, NULL, PAGE_READONLY, 0, 0, NULL);
    CHECK(mapping);
    unsigned char *p = MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, SIZE);
    CHECK(p);
#else
    unsigned char *p = mmap(NULL, SIZE, PROT_READ, MAP_SHARED, h, 0);
    CHECK(p != MAP_FAILED);
#endif
    for (int j = 0; j < 2; j++) {
        RUN(j ? "mmap_repeat" : "mmap_first", 4096, 0, CHECK(p[i * 4096] == buf[i * 4096]));
    }
#ifdef _WIN32
    CHECK(UnmapViewOfFile(p));
    done(mapping);
#else
    CHECK(!munmap(p, SIZE));
#endif
    done(h);
    CHECK(!remove("bulk"));
}
static int enumerate(void) {
    int n = 0;
#ifdef _WIN32
    WIN32_FIND_DATAA d;
    HANDLE h = FindFirstFileA("f*", &d);
    CHECK(h != INVALID_HANDLE_VALUE);
    do {
        n++;
    } while (FindNextFileA(h, &d));
    FindClose(h);
#else
    DIR *d = opendir(".");
    CHECK(d);
    struct dirent *e;
    while ((e = readdir(d)))
        if (e->d_name[0] == 'f')
            n++;
    closedir(d);
#endif
    return n;
}
static void meta(void) {
    char a[N][24], b[N][24];
    for (int i = 0; i < N; i++) {
        sprintf(a[i], "f%d", i);
        sprintf(b[i], "g%d", i);
    }
    RUN("create_close", N, 0, File h = file(a[i], 1); done(h));
    RUN("stat_hit", N * 8, 0, struct stat st; CHECK(!stat(a[i % N], &st)));
    RUN("stat_miss", N * 4, 0, struct stat st; CHECK(stat(b[i % N], &st) < 0 && errno == ENOENT));
    RUN("open_close", N * 4, 0, File h = file(a[i % N], 0); done(h));
    RUN("list256", 32, 0, CHECK(enumerate() == N));
    RUN("rename", N, 0, CHECK(!rename(a[i], b[i])));
    RUN("unlink", N, 0, CHECK(!remove(b[i])));
    RUN("mkdir_rmdir", 64, 0, CHECK(!mkdir1(a[i])); CHECK(!rmdir(a[i])));
    RUN("small_lifecycle", 128, 4096, File h = file(a[i], 1); io(h, 1, buf, 4096, 0); done(h);
        CHECK(!rename(a[i], b[i])); CHECK(!remove(b[i])));
}
typedef struct {
    File h;
    int base;
} Job;
#ifdef _WIN32
static DWORD WINAPI worker(void *ptr)
#else
static void *worker(void *ptr)
#endif
{
    Job *j = ptr;
    for (int i = 0; i < 256; i++)
        io(j->h, 1, buf + 4096 * i, 4096, j->base + i * 4096);
    return 0;
}
static void parallel(int k, int shared) {
    Job job[8];
    char names[8][24], label[32];
    for (int i = 0; i < k; i++) {
        sprintf(names[i], "t%d", i);
        job[i].h = (shared && i) ? job[0].h : file(names[i], 1);
        job[i].base = shared ? i * M : 0;
    }
    double t = now();
#ifdef _WIN32
    HANDLE th[8];
    for (int i = 0; i < k; i++) {
        th[i] = CreateThread(NULL, 0, worker, job + i, 0, NULL);
        CHECK(th[i]);
    }
    CHECK(WaitForMultipleObjects(k, th, TRUE, INFINITE) == WAIT_OBJECT_0);
    for (int i = 0; i < k; i++) {
        done(th[i]);
    }
#else
    pthread_t th[8];
    for (int i = 0; i < k; i++)
        CHECK(!pthread_create(th + i, NULL, worker, job + i));
    for (int i = 0; i < k; i++)
        CHECK(!pthread_join(th[i], NULL));
#endif
    sprintf(label, "%s_%d", shared ? "shared" : "private", k);
    report(label, k * 256, 4096, now() - t, NULL);
    for (int i = 0; i < k; i++) {
        io(job[i].h, 0, out, M, job[i].base);
        CHECK(!memcmp(buf, out, M));
    }
    for (int i = 0; i < (shared ? 1 : k); i++) {
        done(job[i].h);
        CHECK(!remove(names[i]));
    }
}
static sqlite3 *db;
static int verify(void *x, int n, char **v, char **cols) {
    (void)n;
    (void)cols;
    CHECK(v[0] && !strcmp(v[0], x));
    return 0;
}
static void sql(const char *q, char *expected) {
    if (sqlite3_exec(db, q, expected ? verify : NULL, expected, NULL) != SQLITE_OK) {
        fprintf(stderr, "sqlite: %s\n", sqlite3_errmsg(db));
        exit(3);
    }
}
static void database(void) {
    CHECK(sqlite3_open("bench.db", &db) == SQLITE_OK);
    sql("PRAGMA page_size=4096;PRAGMA journal_mode=WAL", "wal");
    sql("PRAGMA synchronous=FULL;PRAGMA wal_autocheckpoint=0;CREATE TABLE t(id INTEGER PRIMARY "
        "KEY,b BLOB,u INT)",
        NULL);
    sql("PRAGMA synchronous", "2");
    RUN("sql_tx", 64, 0, sql("INSERT INTO t VALUES(NULL,randomblob(512),0)", NULL));
    RUN("sql_tx32", 8, 0, sql("BEGIN", NULL);
        for (int j = 0; j < 32; j++) sql("INSERT INTO t VALUES(NULL,randomblob(512),0)", NULL);
        sql("COMMIT", NULL));
    sql("PRAGMA wal_checkpoint(TRUNCATE)", NULL);
    sqlite3_stmt *st;
    CHECK(!sqlite3_prepare_v2(db, "INSERT INTO t VALUES(400,?,0)", -1, &st, NULL));
    CHECK(!sqlite3_bind_blob(st, 1, buf, 6074541, SQLITE_STATIC));
    RUN("sql_blob_insert", 1, 6074541, CHECK(sqlite3_step(st) == SQLITE_DONE));
    sqlite3_finalize(st);
    RUN("sql_checkpoint", 1, 0, sql("PRAGMA wal_checkpoint(TRUNCATE)", NULL));
    RUN("sql_blob_update", 1, 0, sql("UPDATE t SET u=1 WHERE id=400", NULL));
    RUN("sql_blob_checkpoint", 1, 0, sql("PRAGMA wal_checkpoint(TRUNCATE)", NULL));
    sql("CREATE TABLE usage(id INTEGER PRIMARY KEY,u INT); INSERT INTO usage VALUES(400,0)", NULL);
    RUN("sql_split_update", 16, 0, sql("UPDATE usage SET u=u+1 WHERE id=400", NULL));
    CHECK(!sqlite3_close(db));
    CHECK(!sqlite3_open("bench.db", &db));
    CHECK(!sqlite3_prepare_v2(db, "SELECT b FROM t WHERE id=400", -1, &st, NULL));
    RUN("sql_blob_read", 1, 6074541, CHECK(sqlite3_step(st) == SQLITE_ROW);
        CHECK(sqlite3_column_bytes(st, 0) == 6074541));
    CHECK(!memcmp(sqlite3_column_blob(st, 0), buf, 6074541));
    sqlite3_finalize(st);
    sql("SELECT count(*) FROM t", "321");
    sql("SELECT u FROM usage", "16");
    sql("PRAGMA quick_check", "ok");
    CHECK(!sqlite3_close(db));
    CHECK(!remove("bench.db"));
}
static void sweep(void) {
    File h = file("sweep", 1);
    for (int i = 0; i < 16; i++)
        io(h, 1, buf + i * M, M, i * M);
    flush(h);
    char label[64];
    const int pages[] = {16, 128, 240, 256, 272, 384, 512, 1024, 4096};
    for (unsigned j = 0; j < sizeof(pages) / sizeof(*pages); j++) {
        int k = pages[j];
        for (int i = 0; i < k; i++)
            io(h, 0, out, 4096, i * 4096);
        sprintf(label, "cycle_%dKiB", k * 4);
        RUN(label, 4096, 4096, int pos = (i % k) * 4096; io(h, 0, out, 4096, pos);
            CHECK(out[0] == buf[pos]));
    }
    for (int b = 512; b <= 262144; b *= 2) {
        sprintf(label, "stride_%d", b);
        RUN(label, 4 * M / b, b, int pos = 8 * M + i * b; io(h, 0, out, b, pos);
            CHECK(out[0] == buf[pos]));
    }
    RUN("wal_frame", 512, 4120, io(h, 1, buf, 24, i * 4120);
        io(h, 1, buf + 24, 4096, i * 4120 + 24));
    flush(h);
    RUN("wal_flat", 512, 4120, io(h, 1, buf, 4120, i * 4120));
    flush(h);
    RUN("append_1M", 128, M, io(h, 1, buf, M, SIZE + i * M));
    RUN("append_flush", 1, 0, flush(h));
    done(h);
    h = file("sweep", 0);
    RUN("scan_128M", 128, M, io(h, 0, out, M, SIZE + i * M); CHECK(out[0] == buf[0]));
    RUN("rescan_128M", 128, M, io(h, 0, out, M, SIZE + i * M); CHECK(out[0] == buf[0]));
    done(h);
    CHECK(!remove("sweep"));
}
// Same total footprint as a 2 MiB file, split over two independent caches.
static void edge(void) {
    File f[2] = {file("a", 1), file("b", 1)};
    for (int j = 0; j < 2; j++) {
        io(f[j], 1, buf, M, 0);
        io(f[j], 1, buf, M, M);
        flush(f[j]);
    }
    char name[48];
    for (int k = 255; k <= 257; k++) {
        for (int i = 0; i < k; i++)
            io(f[0], 0, out, 4096, i * 4096);
        sprintf(name, "edge_%d", k);
        RUN(name, k * 8, 4096, int a = i % k * 4096; io(f[0], 0, out, 4096, a);
            CHECK(out[0] == buf[a % M]));
    }
    for (int j = 1; j <= 2; j++) {
        for (int i = 0; i < 512; i++)
            io(f[i % j], 0, out, 4096, (i / j) * 4096);
        sprintf(name, "two_mib_%d_files", j);
        RUN(name, 4096, 4096, int a = ((i % 512) / j) * 4096; io(f[i % j], 0, out, 4096, a);
            CHECK(out[0] == buf[a % M]));
    }
    done(f[0]);
    done(f[1]);
    CHECK(!remove("a"));
    CHECK(!remove("b"));
}
int main(int argc, char **argv) {
    CHECK(argc == 2 || (argc == 3 && (!strcmp(argv[2], "sweep") || !strcmp(argv[2], "edge"))));
    CHECK(!mkdir1(argv[1]));
    CHECK(!chdir(argv[1]));
    fprintf(stderr, "sqlite %s\n", sqlite3_libversion());
    uint32_t x = 17;
    for (int i = 0; i < SIZE; i++) {
        x = x * 1664525u + 1013904223u;
        buf[i] = x >> 24;
    }
    puts("test,ops,bytes,seconds,iops,mib_s,p50_us,p95_us");
    if (argc == 3) {
        if (!strcmp(argv[2], "edge"))
            edge();
        else
            sweep();
    } else {
        bulk();
        meta();
        for (int k = 1; k <= 8; k *= 2) {
            parallel(k, 0);
            parallel(k, 1);
        }
        database();
    }
    CHECK(!chdir(".."));
    CHECK(!rmdir(argv[1]));
    fprintf(stderr, "verified\n");
    return 0;
}
