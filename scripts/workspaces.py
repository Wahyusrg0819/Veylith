"""Private, local Veylith cache inventory. No source enumeration or database writes."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import re
from tempfile import NamedTemporaryFile


def regular(path):
    return not path.is_symlink() and not (hasattr(path, "is_junction") and path.is_junction())


def inventory(base):
    root = base / "Veylith" / "indexes"
    if not root.is_dir():
        return []
    if not regular(root) or not regular(root.parent):
        raise RuntimeError("Unexpected cache link")
    rows = []
    for directory in root.iterdir():
        if not re.fullmatch("[a-f0-9]{64}", directory.name) or not regular(directory) or not directory.is_dir():
            continue
        dbs = [p for p in directory.iterdir() if re.fullmatch(r"v\d+\.redb", p.name)
               and regular(p) and p.is_file()]
        if not dbs:
            continue
        sizes = [p.stat() for p in dbs]
        modified = max(s.st_mtime for s in sizes)
        rows.append({"workspace_id": directory.name, "bytes": sum(s.st_size for s in sizes),
                     "cache_modified_utc": datetime.fromtimestamp(modified, timezone.utc).isoformat(),
                     "databases": len(dbs)})
    return rows


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--id", help="Unique workspace ID prefix, at least 8 characters")
    p.add_argument("--label", help="Set a private display name, empty string clears it")
    p.add_argument("--pin", action=argparse.BooleanOptionalAction, default=None)
    p.add_argument("--json", action="store_true")
    args = p.parse_args()
    base = Path(os.environ["LOCALAPPDATA"])
    if not base.is_absolute():
        p.error("LOCALAPPDATA must be an absolute path")
    records = inventory(base)
    labels = base / "Veylith" / "workspace-labels.json"
    if not regular(labels):
        p.error("Unexpected catalog link")
    info = json.loads(labels.read_text(encoding="utf-8")) if labels.exists() else {}
    if args.id is not None:
        if not re.fullmatch("[a-f0-9]{8,64}", args.id):
            p.error("Invalid workspace ID prefix")
        records = [r for r in records if r["workspace_id"].startswith(args.id)]
        if len(records) != 1:
            p.error("ID must identify exactly one existing workspace")
    if args.label is not None or args.pin is not None:
        if not args.id:
            p.error("Select one workspace using --id")
        item = info.setdefault(records[0]["workspace_id"], {})
        if args.label is not None:
            if len(args.label)>80 or any(not c.isprintable() for c in args.label):
                p.error("Label must be printable and at most 80 characters")
            item["label"] = args.label.strip()
        if args.pin is not None:
            item["pinned"] = args.pin
        with NamedTemporaryFile("w", dir=labels.parent, delete=False, encoding="utf-8") as f:
            json.dump(info, f, ensure_ascii=False)
        os.replace(f.name, labels)
    for r in records:
        entry = info.get(r["workspace_id"], {})
        r.update(label=entry.get("label",""), pinned=entry.get("pinned",False))
    records.sort(key=lambda r:(r["pinned"],r["cache_modified_utc"]),reverse=True)
    if args.json:
        print(json.dumps(records))
    else:
        print("  Workspace       Cache MiB    Last write (UTC)    Label")
        for r in records:
            print(f'{("*" if r["pinned"] else " ")} {r["workspace_id"][:12]} {r["bytes"]/2**20:11.2f}    '
                  f'{r["cache_modified_utc"][:16]}    {r["label"]}')
        print(f'{len(records)} workspace(s), {sum(r["bytes"] for r in records)/2**20:.2f} MiB total')


if __name__ == "__main__":
    main()
