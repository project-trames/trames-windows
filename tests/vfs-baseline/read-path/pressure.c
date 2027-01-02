/* SPDX-License-Identifier: GPL-3.0-or-later */
/* Run in a disposable Dev boot with only this process joining the test groups. */
#define main baseline_main
#include "vfs.c"
#undef main
#ifndef _WIN32
#define CG "/sys/fs/cgroup/"
#define CGROOT CG "trames-io-probe"
#define GROUP_A CGROOT "/reader"
#define GROUP_B CGROOT "/other"
static int changed, parent, child_a, child_b;
static void put(const char *path, const char *text) {
    int fd = open(path, O_WRONLY);
    CHECK(fd >= 0);
    ssize_t n = write(fd, text, strlen(text));
    if (n < 0)
        fprintf(stderr, "writing %s to %s failed with %d\n", text, path, errno);
    CHECK(n == (ssize_t)strlen(text));
    CHECK(!close(fd));
}
static void cleanup(void) {
    if (parent)
        put(CG "cgroup.procs", "0");
    if (child_a)
        CHECK(!rmdir(GROUP_A));
    if (child_b)
        CHECK(!rmdir(GROUP_B));
    if (parent)
        CHECK(!rmdir(CGROOT));
    if (changed)
        put(CG "cgroup.subtree_control", "-memory");
}
static long long field(const char *path, const char *name) {
    char line[256], key[80];
    long long value;
    FILE *fp = fopen(path, "r");
    CHECK(fp);
    while (fgets(line, sizeof(line), fp)) {
        if ((!name && sscanf(line, "%lld", &value) == 1) ||
            (name && sscanf(line, "%79s %lld", key, &value) == 2 && !strcmp(key, name))) {
            fclose(fp);
            return value;
        }
    }
    fclose(fp);
    fprintf(stderr, "field %s missing from %s\n", name ? name : "value", path);
    exit(2);
}
static long long snapshot(const char *phase) {
    long long a = field(GROUP_A "/memory.stat", "file");
    long long b = field(GROUP_B "/memory.stat", "file");
    long long cg = field(CGROOT "/memory.current", NULL);
    long long oom = field(CGROOT "/memory.events", "oom");
    fprintf(stderr, "%s file_A=%lld file_B=%lld group_current=%lld oom=%lld\n", phase, a, b, cg,
            oom);
    CHECK(!oom && cg >= a + b);
    return a;
}
static void scan(File f, const char *what) {
    RUN(what, 1536, 4096, io(f, 0, out, 4096, 4096 * i); CHECK(!memcmp(out, buf + 4096 * i, 4096)));
    snapshot(what);
}
int main(int argc, char **argv) {
    CHECK(argc == 2 && !mkdir1(argv[1]) && !chdir(argv[1]));
    uint32_t seed = 17;
    for (int i = 0; i < 6 * M; i++) {
        seed = seed * 1664525u + 1013904223u;
        buf[i] = seed >> 24;
    }
    File f = file("data", 1);
    for (int i = 0; i < 6; i++)
        io(f, 1, buf + i * M, M, i * M);
    flush(f);
    memset(out, 0, 4096);
    char list[128] = {0};
    FILE *fp = fopen(CG "cgroup.subtree_control", "r");
    CHECK(fp);
    (void)fgets(list, sizeof(list), fp);
    fclose(fp);
    CHECK(!atexit(cleanup));
    if (!strstr(list, "memory")) {
        put(CG "cgroup.subtree_control", "+memory");
        changed = 1;
    }
    CHECK(!mkdir1(CGROOT));
    parent = 1;
    put(CGROOT "/cgroup.subtree_control", "+memory");
    CHECK(!mkdir1(GROUP_A));
    child_a = 1;
    CHECK(!mkdir1(GROUP_B));
    child_b = 1;
    put(GROUP_A "/cgroup.procs", "0");
    puts("test,ops,bytes,seconds,iops,mib_s,p50_us,p95_us");
    scan(f, "unrestricted_1");
    scan(f, "unrestricted_2");
    scan(f, "unrestricted_3");
    long long before = snapshot("before_second_owner");
    CHECK(before >= M);
    put(GROUP_B "/cgroup.procs", "0");
    io(f, 0, out, 4096, 6 * M - 4096);
    CHECK(!memcmp(out, buf + 6 * M - 4096, 4096));
    CHECK(snapshot("other_reader") == before);
    CHECK(field(GROUP_B "/memory.stat", "file") == 0);
    put(GROUP_A "/memory.reclaim", "524288");
    CHECK(snapshot("after_reclaim") <= before - M / 2);
    put(GROUP_A "/cgroup.procs", "0");
    put(CGROOT "/memory.high", "2097152");
    put(CGROOT "/memory.max", "3145728");
    scan(f, "limited_1");
    scan(f, "limited_2");
    CHECK(field(CGROOT "/memory.current", NULL) <= 3 * M);
    put(CGROOT "/memory.max", "max");
    put(CGROOT "/memory.high", "max");
    scan(f, "restored_1");
    scan(f, "restored_2");
    scan(f, "restored_3");
    done(f);
    CHECK(!remove("data"));
    snapshot("after_unlink");
    CHECK(!chdir("..") && !rmdir(argv[1]));
    cleanup();
    parent = child_a = child_b = changed = 0;
    fprintf(stderr, "verified\n");
}
#else
int main(void) { return 77; }
#endif
