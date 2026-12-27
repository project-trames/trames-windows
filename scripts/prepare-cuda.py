#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage this PC's Windows CUDA components into an existing stopped Dev environment."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import subprocess

LIB = "/usr/lib/wsl/lib"
DRIVERS = "/usr/lib/wsl/drivers"
COMPONENTS = (
    "libcuda.so.1.1", "libnvdxgdmal.so.1", "libnvvamanager.so.1", "nvcubins.bin",
    "libnvidia-ptxjitcompiler.so.1", "libnvidia-nvvm.so.4",
    "libnvidia-nvvm70.so.4", "libnvidia-gpucomp.so",
)
DISCOVER = r"""
$ErrorActionPreference = 'Stop'
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)
$signed = Get-CimInstance Win32_PnPSignedDriver -Filter "DeviceClass='DISPLAY'"
$paths = @(Get-CimInstance Win32_VideoController | ForEach-Object {
    $gpu = $_
    if ($gpu.ConfigManagerErrorCode -eq 0 -and $gpu.PNPDeviceID -like 'PCI\VEN_10DE*' -and
        ($signed | Where-Object { $_.DeviceID -eq $gpu.PNPDeviceID -and
             $_.IsSigned -and $_.DriverVersion -eq $gpu.DriverVersion })) {
        $gpu.InstalledDisplayDrivers.Split(',') | ForEach-Object {
            if ([IO.Path]::IsPathRooted($_)) { Split-Path -Parent $_ }
        }
    }
} | Sort-Object -Unique)
ConvertTo-Json -Compress -InputObject $paths
"""


def digest(path):
    value = hashlib.sha256()
    with path.open("rb") as src:
        for chunk in iter(lambda: src.read(1024 * 1024), b""):
            value.update(chunk)
    return value.hexdigest()


def driver_files(nvml):
    windows = Path(os.environ["SystemRoot"]) / "System32"
    repository = (windows / "DriverStore/FileRepository").resolve(strict=True)
    paths = json.loads(subprocess.check_output(
        ["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", DISCOVER],
        timeout=60))
    candidates = set()
    for value in paths:
        root = Path(value).resolve(strict=True)
        if (root.parent == repository and re.fullmatch(r"nv[\w.-]+\.inf_amd64_[0-9a-f]+",
                                                       root.name, re.ASCII | re.I)
                and (root / "libcuda.so.1.1").is_file()):
            candidates.add(root)
    if len(candidates) != 1:
        raise SystemExit(f"Expected one active signed NVIDIA driver directory, found {candidates}")
    root, = candidates
    files = {
        f"{LIB}/libdxcore.so": Path(os.environ["ProgramFiles"]) / "WSL/lib/libdxcore.so",
        f"{LIB}/libcuda.so.1": windows / "lxss/lib/libcuda.so.1",
    }
    files.update({f"{DRIVERS}/{root.name}/{name}": root / name for name in COMPONENTS})
    if nvml:
        files.update({
            f"{LIB}/libnvidia-ml.so.1": windows / "lxss/lib/libnvidia-ml.so.1",
            f"{LIB}/nvidia-smi": windows / "lxss/lib/nvidia-smi",
            f"{DRIVERS}/{root.name}/libnvidia-ml.so.1": root / "libnvidia-ml.so.1",
        })
    for file in files.values():
        if not file.is_file():
            raise SystemExit(f"Missing Windows driver component {file}")
    print(f"Using {root}")
    return files


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--nvml", action="store_true", help="Also stage NVML and test basic GPU queries")
    parser.add_argument("--probe", type=Path, help="Also install and run the amd64 Linux cuda-vector ELF")
    parser.add_argument("--kernel", choices=("hosted", "guest", "both"), default="both")
    args = parser.parse_args()
    local = Path(os.environ["LOCALAPPDATA"])
    app = local / "Programs/Trames/dev"
    if (app / "trames-channel").read_text().strip() != "dev":
        raise SystemExit("Install the Dev channel first")
    env = dict(os.environ)
    for key in ("TRAMES_HOME", "TRAMES_SESSION_DXG", "TRAMES_DXG_TRACE", "TRAMES_DXG_EXPERIMENTAL"):
        env.pop(key, None)

    def cli(*argv, dxg=False):
        settings = dict(env, TRAMES_DXG_EXPERIMENTAL="1") if dxg else env
        return subprocess.check_output([app / "trames.exe", "env", *argv], env=settings,
                                       timeout=300).decode("utf-8")

    listing = json.loads(cli("list"))
    if listing["channel"] != "dev" or not Path(listing["registry"]).samefile(local / "TramesDev"):
        raise SystemExit("Expected the installed Dev registry")
    name = args.environment
    row = next((r for r in listing["environments"]
                if r["config"]["environment"]["name"] == name), None)
    if row is None or row["running"]:
        raise SystemExit("Choose an existing stopped amd64 Linux environment in Dev")

    def shell(command, kernel="hosted", dxg=False):
        opts = ("--no-pty",) if kernel == "hosted" else (
            "--offline", "--cpus", "4", "--memory-mib", "4096")
        return cli("run", name, "--kernel", kernel, *opts, "--",
                   "/bin/sh", "-ec", command, dxg=dxg)

    files = driver_files(args.nvml)
    probe = None
    if args.probe:
        with args.probe.open("rb") as src:
            header = src.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or header[18:] != b"\x3e\x00":
            raise SystemExit("--probe requires an amd64 Linux ELF")
        probe = "/opt/cuda-vector-" + digest(args.probe)[:12]
        files[probe] = args.probe.resolve()
    # Paths used in shell commands are fixed or validated driver directory names.
    # Preflight every existing destination before changing the guest.
    sums = {dest: digest(src) for dest, src in files.items()}
    links = [f"{LIB}/libcuda.so", f"{LIB}/libcuda.so.1.1"]
    inventory = shell(
        'test "$(uname -m)" = x86_64; command -v sha256sum >/dev/null; '
        f'for f in {" ".join(links)}; do '
        'if test -e "$f" || test -L "$f"; then test "$(readlink "$f")" = libcuda.so.1; fi; done; '
        f'for f in {" ".join(files)}; do test ! -L "$f"; '
        'if test -e "$f"; then test -f "$f"; sha256sum "$f"; fi; done')
    existing = {}
    for line in inventory.splitlines():
        sha, dest = line.split()
        if sums.get(dest) != sha:
            raise SystemExit(f"Refusing to replace different guest file {dest}")
        existing[dest] = sha
    shell('mkdir -p ' + ' '.join(sorted({p.rsplit("/", 1)[0] for p in files})))
    for dest, src in files.items():
        if dest not in existing:
            executable = dest == probe or dest == f"{LIB}/nvidia-smi"
            cli("put", name, src, dest, *(["--executable"] if executable else []))
    verify = shell(f'sha256sum {" ".join(files)}')
    if {dest: sha for sha, dest in (line.split() for line in verify.splitlines())} != sums:
        raise SystemExit("The staged files differ from the selected Windows files")
    shell(f'for f in {" ".join(links)}; do '
          'if test ! -L "$f"; then ln -s libcuda.so.1 "$f"; fi; done')
    print(f"Verified {len(files)} files in {name}")
    for kernel in (("hosted", "guest") if args.kernel == "both" else (args.kernel,)):
        if args.nvml:
            print(f"Checking NVML on {kernel}", flush=True)
            print(shell(f"export LD_LIBRARY_PATH={LIB}; exec {LIB}/nvidia-smi "
                        "--query-gpu=name,driver_version,memory.total --format=csv,noheader",
                        kernel, True), end="")
        if probe:
            print(f"Running {probe} on {kernel}", flush=True)
            try:
                output = shell(f"export LD_LIBRARY_PATH={LIB}; exec {probe}", kernel, True)
            except subprocess.CalledProcessError as exc:
                print(exc.output.decode("utf-8", errors="replace"))
                raise
            print(output, end="")
            if "vector_add=PASS" not in output:
                raise SystemExit(f"Missing result on {kernel}")


if __name__ == "__main__":
    main()
