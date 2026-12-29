"""Measure actual stdio MCP operations on isolated synthetic JS. No JS is run."""
import argparse
from copy import copy
import hashlib
import json
import math
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time


def corpus(root, count, functions, chain):
    digest = hashlib.sha256()
    for i in range(count):
        data = "".join(f"function render{i}_{j}(){{return '{'x'*980}'}}" for j in range(functions))
        data += f"function click{i}(){{return render{i}_0()}}"
        if chain and i + 1 < count:
            data += f';import("./app{i+1}.js")'
        data = data.encode("ascii")
        digest.update(data)
        (root / f"app{i}.js").write_bytes(data)
    return digest.hexdigest()


def measure(binary, args):
    with tempfile.TemporaryDirectory(prefix="veylith-bench-") as folder:
        root = Path(folder) / "synthetic"
        root.mkdir()
        digest = corpus(root, args.files, args.functions, args.chain)
        size = sum(p.stat().st_size for p in root.iterdir())
        with subprocess.Popen([binary, "--root", str(root)], stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, text=True, encoding="utf-8",
                              env=dict(os.environ, LOCALAPPDATA=folder)) as proc:
            seq = 0

            def call(name, **params):
                nonlocal seq
                seq += 1
                init = name == "initialize"
                message = json.dumps(dict(jsonrpc="2.0", id=seq,
                    method=name if init else "tools/call",
                    params=params if init else dict(name=name, arguments=params)))
                start = time.perf_counter_ns()
                proc.stdin.write(message + "\n")
                proc.stdin.flush()
                response = proc.stdout.readline()
                ms = (time.perf_counter_ns() - start) / 1e6
                r = json.loads(response)
                if r.get("id") != seq or "error" in r or r["result"].get("isError"):
                    raise RuntimeError(r)
                if init:
                    proc.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
                    proc.stdin.flush()
                    return
                return r["result"]["structuredContent"]["data"], ms

            try:
                call("initialize", protocolVersion="2025-11-25", capabilities={},
                     clientInfo=dict(name="codex-benchmark", version="1"))
                assert call("status")[0]["status"] == "unindexed"
                indexed, cold = call("index_project")
                assert indexed["processed"] == args.files and not indexed["failed"]
                samples = {"symbol": [], "text": []}
                if args.native:
                    samples.update(literal=[], regex=[])
                for n in range(args.samples + 3):
                    for kind, times in samples.items():
                        suffix = f"{n % args.files}_{n % args.functions}"
                        query = {"symbol": "render", "text": "nder", "literal": "function render",
                                 "regex": r"function\s+render"}[kind] + suffix
                        if kind in ("literal", "regex"):
                            query += "(" if kind == "literal" else r"\("
                        found, elapsed = call("search", kind=kind, query=query, limit=1)
                        expected = sum(str(j).startswith(str(n % args.functions))
                                       for j in range(args.functions)) if kind == "text" else 1
                        assert found["total"] == expected, (kind, query, found)
                        if n >= 3:
                            times.append(elapsed)
                with (root / "app0.js").open("a") as f:
                    f.write("/*edited*/")
                updated, edit = call("index_project")
                assert updated["recalculated"] == 1 and not updated["failed"]
                checks = {}
                if args.verify_chunks:
                    checks = {k: updated[k] for k in ("chunks", "chunk_links")}
                    assert checks["chunks"] == args.files
                    assert checks["chunk_links"] == (args.files-1 if args.chain else 0)
                    chunks, _ = call("search", kind="chunk", query="*", limit=1)
                    assert chunks["total"] == args.files
                    if args.chain:
                        status, _ = call("status")
                        assert status["status"] == "ready"
                disk = sum(p.stat().st_size for p in Path(folder).rglob("*.redb"))
                return dict(sha256=digest, bytes=size, index_ms=cold, edit_ms=edit,
                            disk_bytes=disk, queries_ms=samples, **checks)
            finally:
                proc.stdin.close()
                if proc.wait(timeout=20):
                    raise RuntimeError("server failed")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("binary", type=Path)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--baseline", type=Path, help="Interleave paired runs with a saved pre-change binary")
    p.add_argument("--files", type=int, default=64)
    p.add_argument("--functions", type=int, default=128)
    p.add_argument("--samples", type=int, default=30)
    p.add_argument("--runs", type=int, default=5)
    p.add_argument("--native", action="store_true")
    p.add_argument("--chain", action="store_true")
    p.add_argument("--verify-chunks", action="store_true")
    args = p.parse_args()
    binary = args.binary.resolve()
    if min(args.files, args.functions, args.samples, args.runs) < 1:
        p.error("counts must be positive")
    if args.baseline and args.native:
        p.error("measure the new native modes separately")
    before, runs = [], []
    old_args = copy(args)
    old_args.verify_chunks = False
    for i in range(args.runs):
        if args.baseline and i % 2 == 0:
            before.append(measure(args.baseline.resolve(), old_args))
        runs.append(measure(binary, args))
        if args.baseline and i % 2:
            before.append(measure(args.baseline.resolve(), old_args))
        print(f"Completed {i+1}/{args.runs}", flush=True)
    assert len({r["sha256"] for r in runs + before}) == 1
    report = summarize(binary, args, runs)
    if args.baseline:
        report["before"] = summarize(args.baseline, args, before)
        print("Baseline", json.dumps(report["before"]["summary"], indent=2))
    args.output.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(report["summary"], indent=2))


def summarize(binary, args, runs):
    summary = {k: statistics.median(r[k] for r in runs) for k in ("index_ms", "edit_ms", "disk_bytes")}
    for kind in runs[0]["queries_ms"]:
        values = sorted(t for r in runs for t in r["queries_ms"][kind])
        summary[kind + "_median_ms"] = statistics.median(values)
        summary[kind + "_p95_ms"] = values[math.ceil(len(values) * .95) - 1]
    return dict(binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                  files=args.files, functions=args.functions, chain=args.chain, summary=summary, runs=runs)


if __name__ == "__main__":
    main()
