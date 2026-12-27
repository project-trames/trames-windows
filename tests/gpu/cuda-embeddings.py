#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Exercise a locally staged TEI 1.9.4 Qwen3 model in both Windows Dev kernels."""
import argparse
from email.parser import BytesParser
import json
import math
import os
from pathlib import Path
import subprocess

# Keep the request ASCII so the byte count does not depend on the guest locale.
RUN = r"""
set -eu
cd /opt/tei-cuda
export PATH=/usr/lib/wsl/lib:$PWD:$PATH
export LD_LIBRARY_PATH=/usr/lib/wsl/lib:$PWD/lib
export HF_HUB_OFFLINE=1 TOKENIZATION_WORKERS=2 RAYON_NUM_THREADS=2 TOKIO_WORKER_THREADS=2
export NO_COLOR=1
if { exec 3<>/dev/tcp/127.0.0.1/17891; } 2>/dev/null; then
  echo "Loopback port 17891 is already in use" >&2
  exit 23
fi
./entrypoint.sh --hostname 127.0.0.1 --port 17891 \
    --model-id "$PWD/model" --served-model-name Qwen/Qwen3-Embedding-0.6B \
    --dtype float16 --pooling last-token --max-batch-tokens 32768 \
    --max-concurrent-requests 64 --max-batch-requests 32 --max-client-batch-size 32 >&2 &
pid=$!
stop() {
  if kill -0 "$pid" 2>/dev/null; then kill -TERM "$pid" || :; fi
  wait "$pid" || :
}
trap stop EXIT
for i in {1..160}; do
  if ! kill -0 "$pid" 2>/dev/null; then wait "$pid"; exit 24; fi
  if { exec 3<>/dev/tcp/127.0.0.1/17891; } 2>/dev/null; then
    data='{"inputs":["Trames GPU baseline","Trames GPU baseline","A completely different sentence","\u4eca\u5929\u7684\u5929\u6c14\u9002\u5408\u6563\u6b65\u3002","\u9002\u5408\u51fa\u53bb\u6563\u6b65\u7684\u597d\u5929\u6c14\u3002"],"normalize":true}'
    printf 'POST /embed HTTP/1.1\r\nHost: 127.0.0.1:17891\r\nContent-Type: application/json\r\nContent-Length: %d\r\nConnection: close\r\n\r\n%s' "${#data}" "$data" >&3
    cat <&3
    exit 0
  fi
  sleep 1
done
exit 25
"""


def check(vectors):
    if len(vectors) != 5 or any(len(row) != 1024 for row in vectors):
        raise ValueError("Expected five 1024-dimensional vectors")
    for row in vectors:
        norm = math.sqrt(sum(x * x for x in row))
        if not math.isclose(norm, 1, abs_tol=1e-5):
            raise ValueError("Invalid normalized embedding")
    if vectors[0] != vectors[1] or vectors[0] == vectors[2]:
        raise ValueError("Duplicate or distinct input check failed")
    return vectors


def response(raw, log):
    status, _, message = raw.partition(b"\r\n")
    header, _, body = message.partition(b"\r\n\r\n")
    fields = BytesParser().parsebytes(header, headersonly=True)
    if (status != b"HTTP/1.1 200 OK" or fields.get("x-compute-type") != "gpu+optimized"
            or b"FlashQwen3 model on Cuda(" not in log):
        raise ValueError("Missing CUDA backend or successful GPU HTTP response")
    if int(fields.get("content-length", "-1")) != len(body):
        raise ValueError("Invalid response length")
    return check(json.loads(body))


def compare(current, reference):
    cosine, error = 1.0, 0.0
    for a, b in zip(current, reference):
        dot = sum(x * y for x, y in zip(a, b))
        cosine = min(cosine, dot / (math.hypot(*a) * math.hypot(*b)))
        error = max(error, max(abs(x - y) for x, y in zip(a, b)))
    print(f"min_cosine={cosine:.12g} max_abs_diff={error:.8g} exact={current == reference}")
    if cosine < 0.999 or error > 0.002:
        raise ValueError("Embedding mismatch")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--reference", type=Path, help="Saved /embed JSON array for this batch")
    args = parser.parse_args()
    app = Path(os.environ["LOCALAPPDATA"]) / "Programs/Trames/dev"
    if (app / "trames-channel").read_text().strip() != "dev":
        raise SystemExit("Expected the installed Dev channel")
    env = dict(os.environ)
    for key in ("TRAMES_HOME", "TRAMES_SESSION_DXG", "TRAMES_DXG_TRACE", "TRAMES_DXG_EXPERIMENTAL"):
        env.pop(key, None)
    cli = [app / "trames.exe", "env"]
    info = json.loads(subprocess.check_output([*cli, "list"], env=env, timeout=30))
    if info["channel"] != "dev" or not any(
        row["config"]["environment"]["name"] == args.environment and not row["running"]
        for row in info["environments"]
    ):
        raise SystemExit("Choose a stopped Dev environment")
    reference = check(json.loads(args.reference.read_bytes())) if args.reference else None
    env["TRAMES_DXG_EXPERIMENTAL"] = "1"
    for kernel, opts in [
        ("hosted", ["--no-pty"]),
        ("guest", ["--offline", "--cpus", "4", "--memory-mib", "4096"]),
    ]:
        proc = subprocess.run([
            *cli, "run", args.environment, "--kernel", kernel, *opts, "--",
            "/usr/bin/timeout", "-k", "6", "250", "/bin/bash", "-c", RUN,
        ], env=env, capture_output=True, timeout=280)
        try:
            proc.check_returncode()
            vectors = response(proc.stdout, proc.stderr)
        except (ValueError, subprocess.CalledProcessError):
            print(proc.stderr[-1800:].decode("utf-8", errors="replace"))
            raise
        print(f"{kernel} FlashQwen3 CUDA 5x1024", flush=True)
        if reference is None:
            reference = vectors
        else:
            compare(vectors, reference)


if __name__ == "__main__":
    main()
