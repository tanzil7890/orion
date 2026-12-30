"""One signed worker per sample. No build tools in the resource counters."""
import json
import os
import signal
import statistics
import subprocess as sp
from time import perf_counter_ns

from build import require

STAGES = ("create", "seed", "first_read", "snapshot", "restore", "refresh", "first_wasm")


def decode(line):
    try:
        data = json.loads(line)
    except (ValueError, UnicodeError):
        raise SystemExit("Missing benchmark timings") from None
    require(isinstance(data, list) and len(data) == 2 and
            all(isinstance(row, list) and len(row) == size and
                all(type(ns) is int and 0 < ns < 30_000_000_000 for ns in row)
                for row, size in zip(data, (len(STAGES), 100))),
            "Invalid or incomplete benchmark timings")
    return data


def deadline(signum, frame):
    raise TimeoutError("Flash benchmark worker exceeded 30 seconds")


def sample(host, cwd, env):
    start = perf_counter_ns()
    with sp.Popen([host, "sample"], cwd=cwd, env=env, stdin=sp.PIPE, stdout=sp.PIPE,
                  stderr=sp.PIPE) as worker:
        previous = signal.signal(signal.SIGALRM, deadline)
        signal.alarm(30)
        try:
            stages, warm = decode(worker.stdout.readline(4096))
            # The worker is blocked immediately before drop(vm). Include the
            # release, teardown, process exit and wait, even on a busy host.
            release = perf_counter_ns()
            worker.stdin.write(b"\x01")
            worker.stdin.close()
            _, status, usage = os.wait4(worker.pid, 0)
            end = perf_counter_ns()
            worker.returncode = os.waitstatus_to_exitcode(status)
            require(worker.returncode == 0 and worker.stderr.read(1) == b"" and
                    worker.stdout.read(1024).startswith(b"PASS Flash boot,"),
                    "Flash benchmark worker failed")
        finally:
            signal.alarm(0)
            signal.signal(signal.SIGALRM, previous)
            if worker.returncode is None:
                worker.kill()
    wall = end - start
    cpu = (usage.ru_utime + usage.ru_stime) * 1e9
    return dict(zip(STAGES, stages), terminate=end-release, process=wall,
                cpu_ns=round(cpu), cpu_percent=100*cpu/wall, peak_rss_bytes=usage.ru_maxrss), warm


def summary(values):
    ordered = sorted(values)
    n = len(ordered)
    return (n, ordered[0], statistics.fmean(ordered), statistics.median(ordered),
            ordered[(95*n-1)//100], ordered[(99*n-1)//100], ordered[-1])


def benchmark(host, count, worker_context):
    rows = []
    calls = []
    for _ in range(count):
        with worker_context() as (cwd, env):
            row, warm = sample(host, cwd, env)
        rows.append(row)
        calls.extend(warm)
    print("stage (ns unless labeled) n min mean median p95 p99 max")
    for key in (*rows[0], "warm_wasm"):
        values = calls if key == "warm_wasm" else [row[key] for row in rows]
        n, *stats = summary(values)
        print(key, n, *(f"{v:.2f}" for v in stats))
    print(f"PASS {count} signed VM lifetimes, {len(calls)} warm Wasm results, zero failures")
