"""Repeatable MCP comparison for the two approved files only. No project scripts run."""
import argparse
import hashlib
from contextlib import contextmanager
import atexit
import json
import os
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
FILES = ["tests/fixtures/small/profile.html", "tests/fixtures/small/profile.js"]


class Client:
    def __init__(self, binary, local, root=ROOT):
        self.seq = 0
        self.process = subprocess.Popen(
            [str(binary), "--root", str(root)], env=dict(os.environ, LOCALAPPDATA=str(local)),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, cwd=root)
        self.rpc("initialize", {"protocolVersion": "2025-11-25", "capabilities": {},
                 "clientInfo": {"name": "codex-benchmark", "version": "1"}})
        self.process.stdin.write(b'{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
        self.process.stdin.flush()

    def rpc(self, method, params):
        self.seq += 1
        req = json.dumps(dict(jsonrpc="2.0", method=method, params=params, id=self.seq))
        self.process.stdin.write((req + "\n").encode())
        self.process.stdin.flush()
        while True:
            line = self.process.stdout.readline()
            if not line:
                raise RuntimeError("Unexpected MCP exit")
            reply = json.loads(line)
            if reply.get("id") == self.seq:
                break
        if "error" in reply or reply["result"].get("isError"):
            raise RuntimeError(str(reply.get("error") or reply["result"].get("structuredContent", {}).get("data")))
        return reply["result"]

    def call(self, name, **args):
        return self.rpc("tools/call", {"name": name, "arguments": args})["structuredContent"]

    def close(self):
        self.process.stdin.close()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait()
            raise



class CodexHost(Client):
    """Measure the Codex app-server transport without submitting a model turn."""
    def __init__(self, binary, local, root=ROOT):
        self.seq = 0
        home = Path(local) / "codex"
        home.mkdir()
        # The host sees only its ephemeral profile. The MCP root remains the real
        # approved directory, with the cache outside it and an explicit file list.
        config = ("[mcp_servers.veylith]\n" +
                  f"command={json.dumps(str(binary))}\nargs={json.dumps(['--root',str(root)])}\n" +
                  f"cwd={json.dumps(str(root))}\nenv={{LOCALAPPDATA={json.dumps(str(local))}}}\n")
        (home / "config.toml").write_text(config, encoding="utf-8")
        self.process = subprocess.Popen(["codex", "app-server"], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, cwd=local, stderr=subprocess.DEVNULL,
            env=dict(os.environ, CODEX_HOME=str(home), LOCALAPPDATA=str(local)))
        try:
            self.rpc("initialize", {"clientInfo":{"name":"veylith_bench","version":"1"},
                                     "capabilities":{"experimentalApi":True}})
            self.process.stdin.write(b'{"method":"initialized"}\n')
            self.process.stdin.flush()
            result = self.rpc("thread/start", {"cwd":str(local),"ephemeral":True,
                                                "sandbox":"read-only","experimentalRawEvents":False})
            self.thread = result["thread"]["id"]
        except BaseException:
            self.close()
            raise

    def call(self, name, **args):
        result = self.rpc("mcpServer/tool/call", {"threadId":self.thread,
                        "server":"veylith", "tool":name, "arguments":args})
        if not result.get("structuredContent"):
            raise RuntimeError("Missing structured MCP tool response")
        return result["structuredContent"]


def distribution(values):
    return {"median_ms": round(statistics.median(values), 4),
            "p95_ms": round(sorted(values)[(95 * len(values) - 1) // 100], 4),
            "n": len(values)}


def cleanup_profile(temp):
    temp.cleanup()
    # On Windows newly closed directories may briefly remain locked. Only
    # retry empty children of this test profile, never another application's files.
    for name in ("codex", "Veylith", ""):
        try:
            (Path(temp.name) / name).rmdir()
        except OSError:
            pass


@contextmanager
def private_cache(host):
    # Windows can keep the app-server's log directory open briefly after EOF.
    temp = tempfile.TemporaryDirectory(prefix="veylith-codex-", ignore_cleanup_errors=host)
    try:
        yield temp.name
    finally:
        if host:
            # The CLI can briefly keep its own local state directory open.
            # Defer scoped cleanup until all app servers have shut down.
            atexit.register(cleanup_profile, temp)
        else:
            temp.cleanup()


def measure(binary, rounds=40, runs=5, *, accumulated=None, host=False, edits=False):
    if rounds < 2 or runs < 1:
        raise ValueError("Use at least two rounds and one run")
    samples, tokens, memory = accumulated if accumulated is not None else ({}, {}, [])
    try:
        import psutil
    except ImportError:
        psutil = None

    def timed(label, tool, **args):
        before = time.perf_counter_ns()
        result = client.call(tool, **args)
        samples.setdefault(label, []).append((time.perf_counter_ns() - before) / 1e6)
        tokens.setdefault(label, []).append(result["estimated_tokens"])
        return result

    workload = {"function": "onSave", "selector": "#save", "chunk": "*",
                "literal": "addEventListener", "regex": r"addEventListener\s*\("}
    for _ in range(runs):
        with private_cache(host) as temp:
            root = ROOT
            if edits:
                root = Path(temp) / "fixture"
                for name in FILES:
                    target = root / name
                    target.parent.mkdir(parents=True, exist_ok=True)
                    target.write_bytes((ROOT / name).read_bytes())
            client = (CodexHost if host else Client)(binary, temp, root)
            try:
                info = client.call("status")["data"]
                assert info["status"] == "unindexed"
                version = info["server_version"]
                modern = tuple(map(int, version.split(".")[:2])) >= (0, 3)
                cold = timed("index_cold", "index_project", files=FILES)
                assert cold["coverage"]["processed"] == 2 and not cold["coverage"]["failed"]
                revision = cold["revision"]
                if edits:
                    for i in range(rounds):
                        for file, key, count in zip(FILES, ("edit_html", "edit_js"), (1, 2)):
                            with (root / file).open("ab") as handle:
                                handle.write((f"\n<!-- edit {i} -->" if count == 1 else f"\n/* edit {i} */").encode())
                            updated = timed(key, "index_project", files=FILES)
                            assert updated["revision"] != revision
                            assert updated["coverage"]["processed"] == 2 and not updated["coverage"]["failed"]
                            assert updated["data"]["recalculated"] == count
                            if modern:
                                assert updated["data"]["reused_modules"] == (2 - count)
                            revision = updated["revision"]
                    continue
                button = client.call("search", kind="element", query="Simpan")["data"]["matches"][0]
                context = dict(node_id=button["node_id"], revision=revision, intent="event_flow", event="click")
                for i in range(rounds):
                    warm = timed("index_unchanged", "index_project", files=FILES)
                    assert warm["revision"] == revision and warm["data"]["recalculated"] == 0
                    for kind, query in workload.items():
                        result = timed(kind if i else "first_"+kind, "search", kind=kind, query=query)
                        data = result["data"]
                        expected = FILES[0] if kind == "selector" else FILES[1]
                        valid = (data["total"] == 1 and data["matches"][0]["file"] == expected
                                 and result["revision"] == revision)
                        assert valid, kind
                    full = timed("context", "get_context", **context)
                    paths = full["data"]["paths"]
                    assert paths[1]["label"] == "onSave" and paths[2]["label"] == "showConfirmation"
                if modern:
                    for _ in range(rounds):
                        small = timed("compact", "get_context", **context, compact=True)
                        assert [p["edge"]["evidence_id"] for p in small["data"]["paths"]] == [
                            p["edge"]["evidence_id"] for p in paths]
                        for kind, query in (("auto", "onSave"), ("semantic", "simpan")):
                            hits = timed(kind, "search", kind=kind, query=query)["data"]["matches"]
                            assert hits and hits[0]["label"] in ("onSave", "Simpan")
                if psutil:
                    proc = psutil.Process(client.process.pid)
                    if host:
                        children = [child for child in proc.children(recursive=True)
                                    if child.name().lower() == binary.name.lower()]
                        proc = children[0] if len(children) == 1 else None
                    if proc:
                        usage = proc.memory_info()
                        memory.append(getattr(usage, "peak_wset", usage.rss))
            finally:
                client.close()
    total = (len(samples["edit_html"]) * 2 if edits else len(samples["index_unchanged"]) * len(workload))
    checks = "edit_checks" if edits else "search_checks"
    return {"transport":"codex-app-server" if host else "mcp-stdio", "version": version, "binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
            "files": {file: hashlib.sha256((ROOT / file).read_bytes()).hexdigest() for file in FILES},
            "latency": {k: distribution(v) for k, v in samples.items()},
            "estimated_tokens": {k: statistics.median(v) for k, v in tokens.items()},
            "memory_mib": round(statistics.median(memory) / 2**20, 2) if memory else None,
            "memory_metric": ("peak working set" if os.name == "nt" else "end RSS") if memory else None,
            checks: {"passed": total, "total": total}}


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--edits", action="store_true", help="Test incremental HTML and JS updates on a private copy")
    parser.add_argument("--codex", action="store_true", help="Route through an isolated Codex app server")
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--before-binary", type=Path, help="Alternate A/B and B/A using a new private cache every run")
    parser.add_argument("--max-regression", type=float)
    parser.add_argument("--rounds", type=int, default=40)
    parser.add_argument("--runs", type=int, default=5)
    args = parser.parse_args()
    if args.before_binary:
        if not args.baseline or args.baseline.resolve()==args.output.resolve() or args.runs < 2:
            parser.error("Paired mode needs separate baseline and output paths and at least two runs")
        collected = [({}, {}, []), ({}, {}, [])]
        results = [None, None]
        binaries = [args.before_binary.resolve(), args.binary.resolve()]
        for i in range(args.runs):
            for k in ((0,1) if i%2 == 0 else (1,0)):
                results[k] = measure(binaries[k], args.rounds, 1, accumulated=collected[k], host=args.codex, edits=args.edits)
        old, result = results
        for report in results:
            report["method"] = {"order":"alternating AB/BA", "runs":args.runs,"rounds":args.rounds}
        args.baseline.write_text(json.dumps(old, indent=2) + "\n")
    else:
        result = measure(args.binary.resolve(), args.rounds, args.runs, host=args.codex, edits=args.edits)
    if args.baseline:
        old = json.loads(args.baseline.read_text())
        if ("edit_checks" in old) != args.edits:
            raise SystemExit("Workload mismatch")
        if old.get("transport", "mcp-stdio") != result["transport"]:
            raise SystemExit("Transport mismatch")
        if old["files"] != result["files"]:
            raise SystemExit("Corpus mismatch")
        result["change_percent"] = {k: round(100 * (result["latency"][k]["median_ms"] /
            v["median_ms"] - 1), 2) for k, v in old["latency"].items() if k in result["latency"]}
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))
    if args.max_regression is not None:
        if not args.baseline or max(result["change_percent"].values()) > args.max_regression:
            raise SystemExit("Median regression threshold exceeded or baseline missing")
