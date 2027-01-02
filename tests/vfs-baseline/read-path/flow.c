/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Reuse the baseline's identical host/Guest positioned I/O, clock and CSV. */
#define main baseline_main
#include "vfs.c"
#undef main

static void counters(const char *phase, const char *side) {
#ifndef _WIN32
    char line[160];
    FILE *f = fopen("/proc/vmstat", "r");
    if (!f)
        return;
    while (fgets(line, sizeof(line), f))
        if (!strncmp(line, "trames_", 7))
            fprintf(stderr, "%s %s %s", phase, side, line + 7);
    fclose(f);
#else
    (void)phase;
    (void)side;
#endif
}
#define SAMPLE(label, n, size, ...)                                                                \
    do {                                                                                           \
        counters(label, "start");                                                                  \
        RUN(label, n, size, __VA_ARGS__);                                                          \
        counters(label, "end");                                                                    \
    } while (0)
static void fill(File f, int size) {
    for (int j = 0; j < size; j += M)
        io(f, 1, buf + (j % SIZE), M, j);
    flush(f);
}
static void fetch(File f, int at, int size) {
    io(f, 0, out, size, at);
    CHECK(out[0] == buf[at % SIZE] && out[size - 1] == buf[(at + size - 1) % SIZE]);
}
static void discard_file(File f, const char *name) {
    done(f);
    CHECK(!remove(name));
}
static void simple(int passes) {
    const int pages[] = {256, 257, 512, 1536, 4096};
    char name[48];
    for (unsigned j = 0; j < sizeof(pages) / sizeof(*pages); j++) {
        File f = file("seq", 1);
        int n = pages[j];
        fill(f, ((n + 255) / 256) * M);
        for (int pass = 0; pass < passes; pass++) {
            sprintf(name, "scan_%d_%d", n, pass + 1);
            SAMPLE(name, n, 4096, fetch(f, i * 4096, 4096));
        }
        discard_file(f, "seq");
    }
    int positions[4096];
    for (int j = 0; j < 4096; j++)
        positions[j] = j;
    uint32_t seed = 173;
    for (int j = 4095; j > 0; --j) {
        seed = seed * 1664525u + 1013904223u;
        int k = seed % (j + 1), x = positions[j];
        positions[j] = positions[k];
        positions[k] = x;
    }
    File f = file("random", 1);
    fill(f, SIZE);
    SAMPLE("permutation", 4096, 4096, fetch(f, positions[i] * 4096, 4096));
    discard_file(f, "random");
    f = file("reverse", 1);
    fill(f, SIZE);
    SAMPLE("reverse", 4096, 4096, fetch(f, SIZE - (i + 1) * 4096, 4096));
    discard_file(f, "reverse");
    f = file("part", 1);
    fill(f, 4 * M);
    SAMPLE("subpage", 8192, 512, fetch(f, i * 512, 512));
    discard_file(f, "part");
    f = file("unaligned", 1);
    fill(f, SIZE);
    SAMPLE("wal_stride", SIZE / 4120 - 1, 4096, fetch(f, 56 + i * 4120, 4096));
    discard_file(f, "unaligned");
    for (int k = 0; k < 2; k++) {
        f = file("interleave", 1);
        fill(f, SIZE);
        File g = k ? file("interleave", 0) : f;
        const char *what = k ? "two_opens" : "one_open";
        SAMPLE(what, 4096, 4096, fetch(i % 2 ? g : f, (i / 2) * 4096 + (i % 2) * 8 * M, 4096));
        if (k)
            done(g);
        discard_file(f, "interleave");
    }
}
static void mixed(void) {
    File f = file("mixed", 1);
    fill(f, 129 * M);
    for (int j = 0; j < 128; j++)
        fetch(f, j * 4096, 4096);
    SAMPLE("hot_before", 4096, 4096, fetch(f, (i % 128) * 4096, 4096));
    counters("background", "start");
    for (int j = 0; j < 128; j++) {
        io(f, 0, out, M, (j + 1) * M);
        CHECK(!memcmp(out, buf + ((j + 1) * M) % SIZE, M));
        fetch(f, (j % 128) * 4096, 4096);
    }
    counters("background", "end");
    SAMPLE("hot_after", 128, 4096, fetch(f, i * 4096, 4096));
    discard_file(f, "mixed");
}
int main(int argc, char **argv) {
    CHECK(argc == 2 || (argc == 3 && !strcmp(argv[2], "third")));
    CHECK(!mkdir1(argv[1]) && !chdir(argv[1]));
    uint32_t seed = 17;
    for (int j = 0; j < SIZE; j++) {
        seed = seed * 1664525u + 1013904223u;
        buf[j] = seed >> 24;
    }
    puts("test,ops,bytes,seconds,iops,mib_s,p50_us,p95_us");
    simple(argc == 3 ? 3 : 2);
    mixed();
    CHECK(!chdir("..") && !rmdir(argv[1]));
    fprintf(stderr, "verified\n");
}
