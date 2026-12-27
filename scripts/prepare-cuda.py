#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Stage this PC's Windows CUDA components into an existing stopped Dev environment."""
import argparse
import csv
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
from xml.etree import ElementTree

LIB = "/usr/lib/wsl/lib"
DRIVERS = "/usr/lib/wsl/drivers"
RUNTIME_TESTS = ("streams", "pinned", "pool", "graph", "mapped", "register", "managed",
                 "callback", "reset", "threads", "vmm")
BASIC_FIELDS = "name,driver_version,memory.total"
TELEMETRY = ("memory.used,memory.free,temperature.gpu,utilization.gpu,utilization.memory,"
             "fan.speed,power.draw,power.limit,pstate,clocks.sm,clocks.mem,compute_mode,"
             "index,pci.bus_id,pci.device_id,pci.sub_device_id,vbios_version,compute_cap,"
             "display_active,persistence_mode,memory.reserved,clocks.current.graphics,"
             "clocks.max.sm,clocks.max.memory,power.default_limit,power.min_limit,"
             "power.max_limit,pcie.link.gen.current,pcie.link.width.current")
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


def check_query(output, fields):
    rows = list(csv.reader(output.splitlines(), skipinitialspace=True))
    if not rows:
        raise ValueError("No NVIDIA adapters returned")
    keys = fields.split(",")
    for row in rows:
        if len(row) != len(keys):
            raise ValueError(f"Expected {len(keys)} NVML fields, got {len(row)}")
        for key, value in zip(keys, row):
            if not value or value.startswith("[") or value in ("N/A", "ERR!"):
                raise ValueError(f"Unavailable NVML field {key} ({value})")
            if key.startswith(("memory.", "power.", "clocks.", "temperature.", "utilization.", "fan.")):
                if not re.fullmatch(r"-?[0-9]+(?:[.][0-9]+)?(?: (?:MiB|W|MHz|%))?", value):
                    raise ValueError(f"Invalid NVML reading {key} ({value})")


def check_report(output, samples):
    """Check the full NVML report, including repeated rows omitted from CSV."""
    report = ElementTree.fromstring(output)
    devices = report.findall("gpu")
    if (report.tag != "nvidia_smi_log" or not devices
            or report.findtext("attached_gpus") != str(len(devices))):
        raise ValueError("Incomplete NVIDIA device report")
    # Unsupported hardware features may be N/A. A Linux transport error can
    # appear as a field value even when nvidia-smi exits successfully.
    problem = re.compile(r"GPU access blocked|Unknown Error|Insufficient Permissions|ERR!", re.I)
    for field in report.iter():
        text = (field.text or "").strip()
        # The device-level accounting mode is readable. The Windows PID
        # list is intentionally outside this grant, even in a full report.
        if field.tag == "accounted_processes" and text == "GPU access blocked by the operating system":
            continue
        if problem.search(text):
            raise ValueError(f"NVML reported {text} for {field.tag}")
    if problem.search(samples):
        raise ValueError("NVML could not read the utilization or clock history")
    if "Number of Samples" not in samples:
        raise ValueError("No NVML utilization or clock history")
    clocks = []
    for device in devices:
        rows = device.findall("supported_clocks/supported_mem_clock")
        if not rows:
            raise ValueError("No supported memory clocks")
        for row in rows:
            memory = row.findtext("value", "")
            graphics = [clock.text for clock in row.findall("supported_graphics_clock")]
            if not graphics or not all(re.fullmatch(r"[0-9]+ MHz", value or "")
                                       for value in [memory, *graphics]):
                raise ValueError("Incomplete supported clock table")
            clocks.append((device.get("id"), memory, graphics))
    print(f"nvml_xml=PASS devices={len(devices)} memory_clocks={len(clocks)} "
          f"graphics_clocks={sum(len(row[2]) for row in clocks)}")
    return clocks


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--environment", required=True)
    parser.add_argument("--nvml", action="store_true", help="Also stage NVML and test basic GPU queries")
    parser.add_argument("--probe", type=Path, help="Also install and run the amd64 Linux cuda-vector ELF")
    parser.add_argument("--telemetry", action="store_true",
                        help="Check NVML readings, full XML, supported clocks and sample history")
    parser.add_argument("--runtime-probe", type=Path,
                        help="Install and run the Linux cuda-runtime ELF for CUDA Runtime tests")
    parser.add_argument("--pytorch", metavar="GUEST_PYTHON",
                        help="Run the PyTorch probe with this absolute Linux Python path")
    parser.add_argument("--kernel", choices=("hosted", "guest", "both"), default="both")
    args = parser.parse_args()
    if args.pytorch is not None and not args.pytorch.startswith("/"):
        parser.error("--pytorch needs an absolute path in the Linux environment")
    local = Path(os.environ["LOCALAPPDATA"])
    app = local / "Programs/Trames/dev"
    if (app / "trames-channel").read_text().strip() != "dev":
        raise SystemExit("Install the Dev channel first")
    env = dict(os.environ)
    for key in ("TRAMES_HOME", "TRAMES_SESSION_DXG", "TRAMES_DXG_TRACE", "TRAMES_DXG_EXPERIMENTAL"):
        env.pop(key, None)

    def cli(*argv):
        try:
            return subprocess.check_output([app / "trames.exe", "env", *argv], env=env,
                                           timeout=300).decode("utf-8")
        except subprocess.CalledProcessError as exc:
            print(exc.output.decode("utf-8", errors="replace"), end="", flush=True)
            raise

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
        return cli("run", name, *(["--cuda"] if dxg else []), "--kernel", kernel, *opts, "--",
                   "/bin/sh", "-ec", command)

    nvml = args.nvml or args.telemetry
    files = driver_files(nvml)
    probes = {}
    for binary, label in [(args.probe, "cuda-vector"), (args.runtime_probe, "cuda-runtime")]:
        if binary is None:
            continue
        with binary.open("rb") as src:
            header = src.read(20)
        if header[:6] != b"\x7fELF\x02\x01" or header[18:] != b"\x3e\x00":
            raise SystemExit(f"{label} requires an amd64 Linux ELF")
        probe = f"/opt/{label}-{digest(binary)[:12]}"
        probes[label] = probe
        files[probe] = binary.resolve()
    if args.pytorch:
        python = shlex.quote(args.pytorch)
        shell(f"test -x {python} && test -f {python}")
        source = Path(__file__).resolve().parents[1] / "tests/gpu/cuda-pytorch.py"
        script = f"/opt/cuda-pytorch.py-{digest(source)[:12]}"
        files[script] = source
    # Paths in the inventory are fixed or validated driver directory names.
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
            executable = dest in probes.values() or dest == f"{LIB}/nvidia-smi"
            cli("put", name, src, dest, *(["--executable"] if executable else []))
    verify = shell(f'sha256sum {" ".join(files)}')
    if {dest: sha for sha, dest in (line.split() for line in verify.splitlines())} != sums:
        raise SystemExit("The staged files differ from the selected Windows files")
    shell(f'for f in {" ".join(links)}; do '
          'if test ! -L "$f"; then ln -s libcuda.so.1 "$f"; fi; done')
    print(f"Verified {len(files)} files in {name}")
    reference_clocks = None
    for kernel in (("hosted", "guest") if args.kernel == "both" else (args.kernel,)):
        if nvml:
            print(f"Checking NVML on {kernel}", flush=True)
            fields = BASIC_FIELDS + ("," + TELEMETRY if args.telemetry else "")
            output = shell(f"exec nvidia-smi --query-gpu={fields} --format=csv,noheader",
                           kernel, True)
            print(output, end="")
            check_query(output, fields)
            if args.telemetry:
                clocks = check_report(shell("exec nvidia-smi -q -x", kernel, True),
                                      shell("exec nvidia-smi -q -d UTILIZATION,CLOCK", kernel, True))
                if reference_clocks is not None and clocks != reference_clocks:
                    raise ValueError("Hosted and Guest supported clock tables differ")
                reference_clocks = clocks
        for label, probe in probes.items():
            print(f"Running {probe} on {kernel}", flush=True)
            modes = RUNTIME_TESTS if label == "cuda-runtime" else ("",)
            for mode in modes:
                expected = (f"cuda_runtime=PASS mode={mode}" if mode else
                            "vector_add=PASS elements=65539 rounds=3 launches=1027")
                output = shell(f"exec {probe} {mode}", kernel, True)
                print(output, end="", flush=True)
                if expected not in output.splitlines():
                    raise SystemExit(f"Missing {expected} on {kernel}")
        if args.pytorch:
            print(f"Running {script} on {kernel}", flush=True)
            output = shell(f"exec {python} -u {script}", kernel, True)
            print(output, end="", flush=True)
            if "pytorch_cuda=PASS" not in output.splitlines():
                raise SystemExit(f"PyTorch check failed on {kernel}")


if __name__ == "__main__":
    main()
