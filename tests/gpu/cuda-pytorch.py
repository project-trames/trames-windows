#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Run inside an amd64 Linux environment with CUDA-enabled PyTorch and cuDNN."""
import torch
import torch.nn.functional as F


def check(name, actual, expected, **tolerance):
    if not actual.is_cuda:
        raise ValueError(f"{name} produced a non-CUDA tensor")
    torch.testing.assert_close(actual.cpu(), expected, **tolerance)
    print(f"{name}=PASS shape={tuple(actual.shape)} dtype={actual.dtype}", flush=True)


def main():
    if not torch.cuda.is_available():
        raise RuntimeError("CUDA unavailable")
    torch.set_num_threads(2)
    print(f"torch={torch.__version__} cuda={torch.version.cuda} "
          f"device={torch.cuda.get_device_name(0)} cuDNN={torch.backends.cudnn.version()}",
          flush=True)
    # Small integer inputs keep the tensor products and gradients exact.
    a = (torch.arange(257 * 128).reshape(257, 128) % 7 - 3).float()
    b = (torch.arange(128 * 193).reshape(128, 193) % 5 - 2).float()
    pinned = a.pin_memory()
    if not pinned.is_pinned():
        raise RuntimeError("Expected pinned host storage")
    stream = torch.cuda.Stream()
    ready = torch.cuda.Event()
    with torch.cuda.stream(stream):
        x = pinned.cuda(non_blocking=True).requires_grad_()
        y = b.cuda().requires_grad_()
        z = x @ y
        z.sum().backward()
        ready.record()
    torch.cuda.current_stream().wait_event(ready)
    exact = dict(atol=0, rtol=0)
    check("matmul", z.detach(), a @ b, **exact)
    check("grad_input", x.grad, b.sum(1).expand_as(a), **exact)
    check("grad_weight", y.grad, a.sum(0).view(-1, 1).expand_as(b), **exact)
    check("matmul_fp16", x.detach().half() @ y.detach().half(), (a @ b).half(), **exact)
    if torch.cuda.is_bf16_supported():
        check("matmul_bf16", x.detach().bfloat16() @ y.detach().bfloat16(),
              (a @ b).bfloat16(), **exact)

    # Record on a non-default stream, mutate the input after capture and
    # check each replay against a fresh CPU calculation.
    graph = torch.cuda.CUDAGraph()
    stream.wait_stream(torch.cuda.current_stream())
    with torch.cuda.stream(stream):
        data = x.detach().clone()
        weight = y.detach()
        for _ in range(3):
            result = data @ weight
        with torch.cuda.graph(graph, stream=stream):
            result = data @ weight
        for step in range(1, 4):
            data.add_(1)
            graph.replay()
            check(f"graph_replay_{step}", result, (a + step) @ b, **exact)

    image = a[:256].reshape(2, 16, 32, 32)
    weights = b[:, :18].reshape(16, 16, 3, 3)
    if not torch.backends.cudnn.is_available():
        raise RuntimeError("Expected cuDNN")
    check("conv2d", F.conv2d(image.cuda(), weights.cuda()), F.conv2d(image, weights),
          atol=1e-3, rtol=1e-4)
    check("fft", torch.fft.rfft(a.cuda()), torch.fft.rfft(a), atol=1e-4, rtol=1e-4)

    q = image.reshape(2, 4, 64, 64) / 4
    check("attention", F.scaled_dot_product_attention(*([q.half().cuda()] * 3)).float(),
          F.scaled_dot_product_attention(q, q, q), atol=1e-3, rtol=1e-3)
    torch.cuda.synchronize()
    print("pytorch_cuda=PASS")


if __name__ == "__main__":
    main()
