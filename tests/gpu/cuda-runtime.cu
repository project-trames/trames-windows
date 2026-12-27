// SPDX-License-Identifier: GPL-3.0-or-later
// Native Linux CUDA Runtime acceptance. No Trames or WSL APIs.
#include <cuda.h>
#include <cuda_runtime.h>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <atomic>
#include <cstdint>
#include <sys/mman.h>
#include <thread>
#include <vector>

#define CUDA(call) do { cudaError_t error = (call); if (error != cudaSuccess) { \
    std::fprintf(stderr, "%s:%d: %s: %s (%d) %s\n", __FILE__, __LINE__, #call, \
                 cudaGetErrorName(error), int(error), cudaGetErrorString(error)); \
    std::exit(1); } } while (0)

using Word = std::uint32_t;
constexpr unsigned count = 262147;
constexpr size_t bytes = count * sizeof(Word);
constexpr unsigned threads = 256;
constexpr unsigned blocks = (count + threads - 1) / threads;
constexpr unsigned iterations = 17;

__host__ __device__ static Word next_value(Word x, unsigned i) {
    return (x * 1664525u + 1013904223u) ^ (i + 1u);
}

__global__ static void update(Word *data) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < count) data[i] = next_value(data[i], i);
}

static void initialize(Word *data) {
    for (unsigned i = 0; i < count; i++) data[i] = i ^ 0xabcdef01u;
}

static void verify(const Word *data, unsigned rounds) {
    for (unsigned i = 0; i < count; i++) {
        Word expected = i ^ 0xabcdef01u;
        for (unsigned j = 0; j < rounds; j++) expected = next_value(expected, i);
        if (data[i] != expected) {
            std::fprintf(stderr, "element %u: got %08x expected %08x\n", i, data[i], expected);
            std::exit(2);
        }
    }
}

static void launch(Word *device, cudaStream_t stream) {
    update<<<blocks, threads, 0, stream>>>(device);
    CUDA(cudaGetLastError());
}

// Transfer in one stream, dispatch in another, return through the first.
// Cross-stream dependencies are CUDA events, including the final readback.
static void streams(bool pool, bool pinned) {
    cudaStream_t a, b;
    cudaEvent_t uploaded, computed;
    CUDA(cudaStreamCreateWithFlags(&a, cudaStreamNonBlocking));
    CUDA(cudaStreamCreateWithFlags(&b, cudaStreamNonBlocking));
    CUDA(cudaEventCreate(&uploaded));
    CUDA(cudaEventCreate(&computed));
    Word *host = nullptr, *device = nullptr;
    if (pinned) CUDA(cudaMallocHost(&host, bytes));
    else host = new Word[count];
    initialize(host);
    if (pool) CUDA(cudaMallocAsync(&device, bytes, a));
    else CUDA(cudaMalloc(&device, bytes));
    CUDA(cudaMemcpyAsync(device, host, bytes, cudaMemcpyHostToDevice, a));
    CUDA(cudaEventRecord(uploaded, a));
    CUDA(cudaStreamWaitEvent(b, uploaded));
    for (unsigned i = 0; i < iterations; i++) launch(device, b);
    CUDA(cudaEventRecord(computed, b));
    CUDA(cudaStreamWaitEvent(a, computed));
    CUDA(cudaMemcpyAsync(host, device, bytes, cudaMemcpyDeviceToHost, a));
    if (pool) CUDA(cudaFreeAsync(device, a));
    CUDA(cudaStreamSynchronize(a));
    CUDA(cudaEventQuery(computed));
    float elapsed = 0;
    CUDA(cudaEventElapsedTime(&elapsed, uploaded, computed));
    if (!(elapsed >= 0)) std::exit(2);
    verify(host, iterations);
    if (!pool) CUDA(cudaFree(device));
    if (pinned) CUDA(cudaFreeHost(host));
    else delete[] host;
    CUDA(cudaEventDestroy(computed));
    CUDA(cudaEventDestroy(uploaded));
    CUDA(cudaStreamDestroy(b));
    CUDA(cudaStreamDestroy(a));
}

static void mapped(bool registered) {
    Word *host = nullptr, *device = nullptr;
    if (registered) {
        if (posix_memalign(reinterpret_cast<void **>(&host), 4096, bytes)) std::exit(3);
        initialize(host);
        CUDA(cudaHostRegister(host, bytes, cudaHostRegisterMapped));
    } else {
        CUDA(cudaHostAlloc(&host, bytes, cudaHostAllocMapped));
        initialize(host);
    }
    CUDA(cudaHostGetDevicePointer(&device, host, 0));
    launch(device, nullptr);
    CUDA(cudaDeviceSynchronize());
    verify(host, 1);
    if (registered) {
        CUDA(cudaHostUnregister(host));
        std::free(host);
    } else CUDA(cudaFreeHost(host));
}

__global__ static void edit_bytes(unsigned char *data, unsigned n) {
    unsigned i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) data[i] ^= static_cast<unsigned char>(i + 27);
}

// Touch complete anonymous hardware extents and both partial edge pages
// before registration. Reuse, shrink and grow across the previous bounds.
static void register_windows() {
    constexpr unsigned length = 8 * 1024 * 1024 + 13;
    constexpr unsigned capacity = length + 4 * 4096;
    constexpr unsigned offset = 4096 + 233;
    struct Window { unsigned start, size; };
    constexpr Window windows[] = {
        {offset, length}, {offset, length}, {offset + 4096, length - 8192},
        {233, length + 8192}, {offset, length}
    };
    auto *base = static_cast<unsigned char *>(mmap(nullptr, capacity,
        PROT_READ | PROT_WRITE, MAP_ANONYMOUS | MAP_PRIVATE, -1, 0));
    if (base == MAP_FAILED) { std::perror("mmap"); std::exit(3); }
    unsigned round = 0;
    for (Window w : windows) {
        unsigned char *p = base + w.start, *device = nullptr;
        std::memset(base, 0xa5, capacity);
        for (unsigned i = 0; i < w.size; ++i) p[i] = static_cast<unsigned char>(i + round);
        CUDA(cudaHostRegister(p, w.size, cudaHostRegisterMapped));
        CUDA(cudaHostGetDevicePointer(&device, p, 0));
        edit_bytes<<<(w.size + threads - 1) / threads, threads>>>(device, w.size);
        CUDA(cudaGetLastError());
        CUDA(cudaDeviceSynchronize());
        CUDA(cudaHostUnregister(p));
        for (unsigned at = 0; at < capacity; ++at) {
            unsigned i = at - w.start;
            unsigned char expected = i < w.size ?
                static_cast<unsigned char>((i + round) ^ (i + 27)) : 0xa5;
            if (base[at] != expected) {
                std::fprintf(stderr, "registration round %u byte %u: %02x expected %02x\n",
                             round, at, base[at], expected);
                std::exit(2);
            }
        }
        ++round;
    }
    if (munmap(base, capacity)) { std::perror("munmap"); std::exit(3); }
}

static void concurrent() {
    // All callers use device 0's primary context. Destroying one stream
    // must leave the other callers' events, allocations and launches live.
    std::thread workers[3];
    for (auto &worker : workers) {
        worker = std::thread([] {
            CUDA(cudaSetDevice(0));
            streams(false, true);
        });
    }
    for (auto &worker : workers) worker.join();
}

static void managed() {
    Word *data = nullptr;
    CUDA(cudaMallocManaged(&data, bytes));
    initialize(data);
    launch(data, nullptr);
    CUDA(cudaDeviceSynchronize());
    verify(data, 1);
    CUDA(cudaFree(data));
}

static void driver(CUresult status, const char *call) {
    if (status == CUDA_SUCCESS) return;
    const char *name = nullptr, *message = nullptr;
    cuGetErrorName(status, &name);
    cuGetErrorString(status, &message);
    std::fprintf(stderr, "%s: %s (%d) %s\n", call, name ? name : "unknown",
                 int(status), message ? message : "");
    std::exit(1);
}
#define DRIVER(call) driver((call), #call)

// Alias one physical allocation at two VAs. Drop the allocation handle
// and the original mapping before reading every word via the second VA.
static void virtual_memory() {
    CUdevice dev;
    DRIVER(cuCtxGetDevice(&dev));
    CUmemAllocationProp prop{};
    prop.type = CU_MEM_ALLOCATION_TYPE_PINNED;
    prop.location = {CU_MEM_LOCATION_TYPE_DEVICE, dev};
    size_t n = 0;
    DRIVER(cuMemGetAllocationGranularity(&n, &prop, CU_MEM_ALLOC_GRANULARITY_MINIMUM));
    CUdeviceptr address;
    DRIVER(cuMemAddressReserve(&address, n * 2, 0, 0, 0));
    CUmemGenericAllocationHandle handle;
    DRIVER(cuMemCreate(&handle, n, &prop, 0));
    DRIVER(cuMemMap(address, n, 0, handle, 0));
    CUmemAccessDesc access{};
    access.location = prop.location;
    access.flags = CU_MEM_ACCESS_FLAGS_PROT_READWRITE;
    DRIVER(cuMemSetAccess(address, n, &access, 1));
    DRIVER(cuMemsetD32(address, 0xabcde123u, n / sizeof(Word)));
    DRIVER(cuCtxSynchronize());
    DRIVER(cuMemMap(address + n, n, 0, handle, 0));
    DRIVER(cuMemRelease(handle));
    DRIVER(cuMemSetAccess(address + n, n, &access, 1));
    DRIVER(cuMemUnmap(address, n));
    std::vector<Word> result(n / sizeof(Word));
    DRIVER(cuMemcpyDtoH(result.data(), address + n, n));
    for (Word value : result) {
        if (value != 0xabcde123u) {
            std::fprintf(stderr, "VMM alias: got %08x expected abcde123\n", value);
            std::exit(2);
        }
    }
    DRIVER(cuMemUnmap(address + n, n));
    DRIVER(cuMemAddressFree(address, n * 2));
    std::printf("vmm_bytes=%zu\n", n);
}

static void graph() {
    Word *host = new Word[count], *device = nullptr;
    initialize(host);
    CUDA(cudaMalloc(&device, bytes));
    CUDA(cudaMemcpy(device, host, bytes, cudaMemcpyHostToDevice));
    cudaStream_t stream;
    cudaGraph_t graph;
    cudaGraphExec_t exec;
    CUDA(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
    CUDA(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal));
    launch(device, stream);
    launch(device, stream);
    CUDA(cudaStreamEndCapture(stream, &graph));
    CUDA(cudaGraphInstantiate(&exec, graph, nullptr, nullptr, 0));
    for (unsigned i = 0; i < iterations; i++) CUDA(cudaGraphLaunch(exec, stream));
    CUDA(cudaStreamSynchronize(stream));
    CUDA(cudaMemcpy(host, device, bytes, cudaMemcpyDeviceToHost));
    verify(host, 2 * iterations);
    CUDA(cudaGraphExecDestroy(exec));
    CUDA(cudaGraphDestroy(graph));
    CUDA(cudaStreamDestroy(stream));
    CUDA(cudaFree(device));
    delete[] host;
}

static void CUDART_CB increment(void *counter) {
    static_cast<std::atomic<unsigned> *>(counter)->fetch_add(1);
}

static void callback() {
    std::atomic<unsigned> calls{0};
    cudaStream_t stream;
    CUDA(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking));
    for (unsigned i = 0; i < iterations; i++)
        CUDA(cudaLaunchHostFunc(stream, increment, &calls));
    CUDA(cudaStreamSynchronize(stream));
    if (calls != iterations) std::exit(2);
    CUDA(cudaStreamDestroy(stream));
}

int main(int argc, char **argv) {
    if (argc != 2) return 64;
    std::setvbuf(stdout, nullptr, _IONBF, 0);
    cudaDeviceProp props{};
    CUDA(cudaGetDeviceProperties(&props, 0));
    std::printf("mode=%s device=%s cc=%d.%d runtime=%d\n",
                argv[1], props.name, props.major, props.minor, CUDART_VERSION);
    CUDA(cudaSetDevice(0));
    if (!std::strcmp(argv[1], "streams")) streams(false, false);
    else if (!std::strcmp(argv[1], "pinned")) streams(false, true);
    else if (!std::strcmp(argv[1], "pool")) streams(true, false);
    else if (!std::strcmp(argv[1], "mapped")) mapped(false);
    else if (!std::strcmp(argv[1], "register")) {
        mapped(true);
        register_windows();
    } else if (!std::strcmp(argv[1], "threads")) concurrent();
    else if (!std::strcmp(argv[1], "managed")) managed();
    else if (!std::strcmp(argv[1], "vmm")) virtual_memory();
    else if (!std::strcmp(argv[1], "graph")) graph();
    else if (!std::strcmp(argv[1], "callback")) callback();
    else if (!std::strcmp(argv[1], "reset")) {
        streams(false, false);
        CUDA(cudaDeviceReset());
        CUDA(cudaSetDevice(0));
        streams(false, false);
    } else return 64;
    CUDA(cudaDeviceReset());
    std::printf("cuda_runtime=PASS mode=%s\n", argv[1]);
    return 0;
}
