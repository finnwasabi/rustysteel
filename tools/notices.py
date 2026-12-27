"""Collects the licences of the crates that end up in the programs into THIRD_PARTY_CRATES.md.

    cargo metadata --format-version 1 --filter-platform x86_64-pc-windows-msvc --locked > meta.json
    python tools/notices.py meta.json THIRD_PARTY_CRATES.md
"""

import json
import sys
from pathlib import Path

meta = json.load(open(sys.argv[1], encoding="utf-8"))
packages = {p["id"]: p for p in meta["packages"]}
nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}

# What is needed to run, not what is only needed for tests or for building.
seen, wait = set(), list(meta["workspace_members"])
while wait:
    i = wait.pop()
    if i in seen:
        continue
    seen.add(i)
    for d in nodes[i]["deps"]:
        if any(k["kind"] is None for k in d["dep_kinds"]):
            wait.append(d["pkg"])

texts, none = {}, []
for i in sorted(seen - set(meta["workspace_members"]), key=lambda i: packages[i]["name"]):
    p = packages[i]
    name = f"{p['name']} {p['version']} ({p['license'] or 'see its licence file'})"
    files = [f for f in sorted(Path(p["manifest_path"]).parent.iterdir()) if f.is_file() and f.name.upper().startswith(("LICEN", "COPYING", "NOTICE", "UNLICENSE"))]
    # The short one of a choice is enough: MIT where it is offered.
    mit = [f for f in files if "MIT" in f.name.upper()]
    if p["license"] and "MIT" in p["license"] and " AND " not in p["license"] and mit:
        files = mit
    if not files:
        none.append((name, p["repository"] or ""))
    for f in files:
        texts.setdefault("\n".join(l.rstrip() for l in f.read_text(encoding="utf-8", errors="replace").strip().splitlines()), []).append(name)

out = ["# Licences of the crates in RustySteel\n", "Made by `tools/notices.py`. Do not edit it by hand.\n"]
for text, names in sorted(texts.items(), key=lambda t: t[1][0]):
    out.append("## " + ", ".join(sorted(set(names))) + "\n\n```text\n" + text.replace("```", "'''") + "\n```\n")
if none:
    out.append("## Crates without a licence file\n\nThey name their licence in their manifest.\n\n" + "\n".join(f"- {n} {r}" for n, r in none) + "\n")
Path(sys.argv[2]).write_text("\n".join(out), encoding="utf-8", newline="\n")
print(len(seen), "crates,", len(texts), "texts,", len(none), "without a file")
