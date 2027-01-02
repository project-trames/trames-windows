/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Repeat the original WAL + FULL scenario with a fresh database each time. */
#define main baseline_main
#include "vfs.c"
#undef main
int main(int argc, char **argv) {
    CHECK(argc == 3);
    char *end = NULL;
    long runs = strtol(argv[2], &end, 10);
    CHECK(runs >= 1 && runs <= 1000 && !*end);
    CHECK(!mkdir1(argv[1]) && !chdir(argv[1]));
    fprintf(stderr, "sqlite %s, %ld databases\n", sqlite3_libversion(), runs);
    uint32_t seed = 17;
    for (int i = 0; i < SIZE; i++) {
        seed = seed * 1664525u + 1013904223u;
        buf[i] = seed >> 24;
    }
    puts("test,ops,bytes,seconds,iops,mib_s,p50_us,p95_us");
    for (long i = 0; i < runs; i++) {
        database();
        fflush(stdout);
    }
    CHECK(!chdir("..") && !rmdir(argv[1]));
    fprintf(stderr, "verified\n");
}
