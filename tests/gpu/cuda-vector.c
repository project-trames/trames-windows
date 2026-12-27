// SPDX-License-Identifier: GPL-3.0-or-later
// Build on amd64 Linux with cc -O2 cuda-vector.c -ldl -o cuda-vector.
// No SDK headers, CUDA stubs or link-time CUDA library are needed.
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>

#define LOAD(name, ...)                                                       \
    int (*name)(__VA_ARGS__) = dlsym(library, #name);                        \
    if (!name) { fprintf(stderr, "%s\n", dlerror()); return 2; }
#define CHECK(name, ...)                                                      \
    do {                                                                     \
        int status = name(__VA_ARGS__);                                      \
        printf("%s=%d\n", #name, status);                                    \
        if (status) { failed = 1; goto cleanup; }                            \
    } while (0)
#define RELEASE(name, arg)                                                    \
    do {                                                                     \
        int status = name(arg);                                              \
        printf("%s=%d\n", #name, status);                                    \
        failed |= status != 0;                                               \
    } while (0)

// Use a nonintegral number of blocks and inputs that change on every launch.
enum { N = 65539, BLOCK = 128, ROUNDS = 3, LONG_RUN = 1025 };
static uint32_t a[N], b[N], c[N];
static const char ptx[] =
    ".version 7.0\n.target sm_75\n.address_size 64\n"
    ".visible .entry add3(.param .u64 A, .param .u64 B, .param .u64 C, .param .u32 N) {\n"
    " .reg .pred %p; .reg .b32 %r<9>; .reg .b64 %rd<8>;\n"
    " ld.param.u64 %rd1,[A]; ld.param.u64 %rd2,[B];\n"
    " ld.param.u64 %rd3,[C]; ld.param.u32 %r1,[N];\n"
    " mov.u32 %r2,%tid.x; mov.u32 %r6,%ctaid.x; mov.u32 %r7,%ntid.x;\n"
    " mad.lo.u32 %r2,%r6,%r7,%r2; setp.ge.u32 %p,%r2,%r1; @%p bra DONE;\n"
    " mul.wide.u32 %rd4,%r2,4; add.u64 %rd5,%rd1,%rd4;\n"
    " add.u64 %rd6,%rd2,%rd4; add.u64 %rd7,%rd3,%rd4;\n"
    " ld.global.u32 %r3,[%rd5]; ld.global.u32 %r4,[%rd6];\n"
    " add.u32 %r5,%r3,%r4; st.global.u32 [%rd7],%r5;\n"
    "DONE: ret;\n}\n";

int main(void) {
    setbuf(stdout, NULL);
    void *library = dlopen("libcuda.so.1", RTLD_NOW | RTLD_LOCAL);
    if (!library) { fprintf(stderr, "%s\n", dlerror()); return 2; }
    LOAD(cuDriverGetVersion, int *)
    LOAD(cuInit, unsigned)
    LOAD(cuDeviceGetCount, int *)
    LOAD(cuDeviceGet, int *, int)
    LOAD(cuDeviceGetName, char *, int, int)
    LOAD(cuDeviceGetLuid, char *, unsigned *, int)
    LOAD(cuDevicePrimaryCtxRetain, void **, int)
    LOAD(cuDevicePrimaryCtxRelease_v2, int)
    LOAD(cuCtxSetCurrent, void *)
    LOAD(cuCtxSynchronize, void)
    LOAD(cuMemAlloc_v2, uint64_t *, size_t)
    LOAD(cuMemFree_v2, uint64_t)
    LOAD(cuMemcpyHtoD_v2, uint64_t, const void *, size_t)
    LOAD(cuMemcpyDtoH_v2, void *, uint64_t, size_t)
    LOAD(cuModuleLoadData, void **, const void *)
    LOAD(cuModuleGetFunction, void **, void *, const char *)
    LOAD(cuModuleUnload, void *)
    LOAD(cuLaunchKernel, void *, unsigned, unsigned, unsigned, unsigned,
         unsigned, unsigned, unsigned, void *, void **, void **)

    int failed = 0, version = -1, count = -1, device = -1;
    unsigned node = 0, n = N;
    char name[256] = {0}, luid[8] = {0};
    void *context = NULL, *module = NULL, *kernel = NULL;
    uint64_t gpu[3] = {0};
    void *params[] = { &gpu[0], &gpu[1], &gpu[2], &n };
    CHECK(cuDriverGetVersion, &version);
    CHECK(cuInit, 0);
    CHECK(cuDeviceGetCount, &count);
    printf("driver_api=%d devices=%d\n", version, count);
    if (count < 1) { failed = 1; goto cleanup; }
    CHECK(cuDeviceGet, &device, 0);
    CHECK(cuDeviceGetName, name, sizeof(name), device);
    CHECK(cuDeviceGetLuid, luid, &node, device);
    printf("device_name=%s node_mask=%u luid=", name, node);
    for (unsigned i = 0; i < 8; ++i) printf("%02x", (unsigned char)luid[i]);
    puts("");
    CHECK(cuDevicePrimaryCtxRetain, &context, device);
    CHECK(cuCtxSetCurrent, context);
    for (unsigned i = 0; i < 3; ++i) CHECK(cuMemAlloc_v2, &gpu[i], sizeof(a));
    CHECK(cuModuleLoadData, &module, ptx);
    CHECK(cuModuleGetFunction, &kernel, module, "add3");
    for (unsigned round = 0; round < ROUNDS; ++round) {
        unsigned launches = round == ROUNDS - 1 ? LONG_RUN : 1;
        for (unsigned i = 0; i < N; ++i) {
            a[i] = i * 2654435761u ^ (round * 257u);
            b[i] = (i ^ 0xdeadbeefu) + round * 373u;
            c[i] = ~(a[i] + launches * b[i]);
        }
        CHECK(cuMemcpyHtoD_v2, gpu[0], a, sizeof(a));
        CHECK(cuMemcpyHtoD_v2, gpu[1], b, sizeof(b));
        CHECK(cuMemcpyHtoD_v2, gpu[2], c, sizeof(c));
        // Cross a complete 1024-slot wrap on one stream. Every launch
        // after the first consumes the previous launch's result in place.
        for (unsigned step = 0; step < launches; ++step) {
            params[0] = &gpu[step == 0 ? 0 : 2];
            int status = cuLaunchKernel(kernel, (N + BLOCK - 1) / BLOCK, 1, 1,
                                        BLOCK, 1, 1, 0, NULL, params, NULL);
            if (status) {
                fprintf(stderr, "cuLaunchKernel round %u step %u error %d\n",
                        round, step, status);
                failed = 1;
                goto cleanup;
            }
        }
        printf("cuLaunchKernel=0 count=%u\n", launches);
        CHECK(cuCtxSynchronize);
        CHECK(cuMemcpyDtoH_v2, c, gpu[2], sizeof(c));
        for (unsigned i = 0; i < N; ++i) {
            uint32_t expected = a[i] + launches * b[i];
            if (c[i] != expected) {
                fprintf(stderr, "round %u index %u got %u expected %u\n",
                        round, i, c[i], expected);
                failed = 1;
                goto cleanup;
            }
        }
    }
cleanup:
    if (module) RELEASE(cuModuleUnload, module);
    for (unsigned i = 0; i < 3; ++i)
        if (gpu[i]) RELEASE(cuMemFree_v2, gpu[i]);
    if (context) RELEASE(cuDevicePrimaryCtxRelease_v2, device);
    dlclose(library);
    if (!failed) printf("vector_add=PASS elements=%u rounds=%u launches=%u\n",
                        N, ROUNDS, ROUNDS - 1 + LONG_RUN);
    return failed;
}
