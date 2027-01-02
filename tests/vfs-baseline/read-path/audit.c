/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Guest/Hosted Linux file semantics with a learned sequential stream. */
#define main baseline_main
#include "vfs.c"
#undef main
#ifndef _WIN32
static void expect_page(int fd, int page) {
    uint8_t block[4096];
    io(fd, 0, block, sizeof block, page * 4096);
    CHECK(!memcmp(block, buf + page * 4096, sizeof block));
}
static void prime(int f, int at) {
    for (int i = 0; i < 4; i++)
        expect_page(f, at + i);
}
static void *scan_pages(void *p) {
    int *job = p;
    for (int j = 0; j < 2; j++)
        for (int i = 0; i < 512; i++)
            expect_page(job[0], (job[1] + i) % 512);
    return NULL;
}
int main(int argc, char **argv) {
    CHECK(argc == 2 && !mkdir1(argv[1]) && !chdir(argv[1]));
    uint32_t seed = 17;
    for (int i = 0; i < SIZE; i++) {
        seed = seed * 1664525u + 1013904223u;
        buf[i] = seed >> 24;
    }
    int f = file("file", 1);
    for (int j = 0; j < 8; j++)
        io(f, 1, buf + M * j, M, M * j);
    flush(f);
    int alias = dup(f);
    CHECK(alias >= 0);
    int g = file("file", 0);
    CHECK(lseek(f, 23, SEEK_SET) == 23);
    for (int j = 0; j < 5; j++)
        expect_page(j % 2 ? alias : f, j);
    CHECK(lseek(alias, 0, SEEK_CUR) == 23 && lseek(g, 0, SEEK_CUR) == 0);
    CHECK(read(alias, out, 512) == 512 && !memcmp(buf + 23, out, 512));
    CHECK(lseek(f, 0, SEEK_CUR) == 535);
    // Invalidate a prefetched neighbour with a write which crosses a page.
    prime(f, 32);
    int at = 36 * 4096 + 113;
    memset(buf + at, 0xaa, 4096);
    io(g, 1, buf + at, 4096, at);
    expect_page(alias, 36);
    expect_page(alias, 37);
    prime(f, 64);
    at = 68 * 4096;
    uint8_t *page = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, g, at);
    CHECK(page != MAP_FAILED);
    CHECK(!memcmp(page, buf + at, 4096));
    memset(page + 400, 0xfe, 777);
    memset(buf + at + 400, 0xfe, 777);
    expect_page(f, 68);
    CHECK(!msync(page, 4096, MS_SYNC));
    CHECK(!munmap(page, 4096));
    flush(g);
    prime(f, 128);
    at = 132 * 4096 + 79;
    CHECK(!ftruncate(g, at));
    CHECK(pread(alias, out, 4096, at - 79) == 79 && !memcmp(buf + at - 79, out, 79));
    CHECK(pread(alias, out, 4096, at) == 0);
    CHECK(!ftruncate(g, 8 * M));
    memset(buf + at, 0, 8 * M - at);
    expect_page(f, 132);
    expect_page(g, 133);
    // Replace a name during an open stream. Old descriptors keep their data.
    prime(f, 82);
    int fresh = file("new", 1);
    io(fresh, 1, buf + 8 * M, M, 0);
    flush(fresh);
    CHECK(!rename("new", "file"));
    int reopened = file("file", 0);
    io(reopened, 0, out, M, 0);
    CHECK(!memcmp(out, buf + 8 * M, M));
    CHECK(!remove("file"));
    int other = file("file", 1);
    io(other, 1, buf + 9 * M, M, 0);
    io(reopened, 0, out, M, 0);
    CHECK(!memcmp(out, buf + 8 * M, M));
    io(other, 0, out, M, 0);
    CHECK(!memcmp(out, buf + 9 * M, M));
    expect_page(alias, 86);
    pthread_t threads[8];
    int jobs[8][2];
    for (int j = 0; j < 8; j++) {
        jobs[j][0] = j % 2 ? g : alias;
        jobs[j][1] = j * 61;
        CHECK(!pthread_create(&threads[j], NULL, scan_pages, jobs[j]));
    }
    for (int j = 0; j < 8; j++)
        CHECK(!pthread_join(threads[j], NULL));
    CHECK(lseek(alias, 0, SEEK_CUR) == 535 && lseek(g, 0, SEEK_CUR) == 0);
    for (int j = 0; j < 8; j++) {
        io(f, 0, out, M, M * j);
        CHECK(!memcmp(out, buf + M * j, M));
    }
    done(reopened);
    done(other);
    done(fresh);
    done(alias);
    done(f);
    done(g);
    CHECK(!remove("file") && !chdir("..") && !rmdir(argv[1]));
    puts("test,ops,bytes,seconds,iops,mib_s,p50_us,p95_us");
    fprintf(stderr, "verified\n");
}
#else
int main(void) { return 77; }
#endif
