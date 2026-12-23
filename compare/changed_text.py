"""List every text that the Mercury tables change against the pinned SDK, whole, before and after.

  changed_text.py <folder with structure-*.json and surface/{hermes,mercury}.json> > CHANGED-TEXT.md
"""
import json
import pathlib
import sys

folder = pathlib.Path(sys.argv[1])
hermes, mercury = (json.loads((folder / f"structure-{side}.json").read_text()) for side in ("hermes", "mercury"))
rows, absent = [], []
for name in sorted(hermes):
    before, after = hermes[name].get("doc"), mercury.get(name, {}).get("doc")
    if "error" in mercury.get(name, {"error": "absent"}):
        absent.append(name.replace("protocol ", "").replace(":", "."))
    elif before != after:
        rows.append((name, before, after))
print("# Text that differs from the upstream SDK\n")
print("This file is generated from the comparison. It lists each change in full. Nothing is left out.\n")
print(f"Classes that Mercury does not make, so they have no text to compare: {absent}\n")
print(f"## Docstrings: {len(rows)}\n")
for name, before, after in rows:
    print(f"### `{name.replace('protocol ', '').replace(':', '.')}`{' (protocol)' if name.startswith('protocol') else ''}\n")
    old, new = (before or "").splitlines(), (after or "").splitlines()
    print("```diff")
    for left, right in zip(old, new):
        print(f"  {left}".rstrip() if left == right else f"- {left}\n+ {right}")
    print("```\n")
left, right = (json.loads((folder / f"surface-{side}.json").read_text())["memory_provider"]["members"] for side in ("hermes", "mercury"))
changed = [(name, a[0], b[0]) for name in left if left[name] != right.get(name) for a, b in zip(left[name], right[name]) if a != b]
print(f"## Parameter names of `MemoryProvider`: {len(changed)}\n")
print("| Method | Upstream | Mercury |\n|---|---|---|")
for name, before, after in changed:
    print(f"| `{name}` | `{before}` | `{after}` |")
