"""Build an isolated offline demo from only the approved two-file fixture."""
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path
from bench_codex import Client, FILES, ROOT

binary = Path(sys.argv[1]).resolve()
output = Path(sys.argv[2])
with tempfile.TemporaryDirectory(prefix="veylith-demo-") as local:
    client = Client(binary, local)
    try:
        assert client.call("status")["data"]["status"] == "unindexed"
        published = client.call("index_project", files=FILES)
        assert published["coverage"]["processed"] == 2
        health = client.call("status", view="health")
        assert client.call("status", view="doctor")["data"]["graph_valid"]
        history = client.call("status", view="history")["data"]["revisions"]
        assert len(history) == 1 and history[0]["id"] == published["revision"]
        assert health["data"]["files"] == 2 and health["data"]["scope"] == "files"
        print(json.dumps(health["data"]))
        print("Revision",published["revision"])
    finally:
        client.close()
    env = dict(os.environ, LOCALAPPDATA=local)
    inventory = [sys.executable, str(ROOT / "scripts/workspaces.py"), "--json"]
    rows = json.loads(subprocess.check_output(inventory, env=env))
    assert len(rows) == 1 and rows[0]["workspace_id"] == published["workspace_id"]
    updated = json.loads(subprocess.check_output(inventory+["--id",rows[0]["workspace_id"][:12],
                                                "--pin","--label","Demo"],env=env))
    assert updated[0]["pinned"] and updated[0]["label"] == "Demo"
    html = subprocess.check_output([binary, "--root", ROOT, "--dashboard"], env=env)
    assert published["revision"].encode() in html
    output.parent.mkdir(parents=True,exist_ok=True)
    output.write_bytes(html)
