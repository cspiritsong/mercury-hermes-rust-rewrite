"""Judge the two sides of `compare.py`. Run with any Python: `python3 judge.py <dir> <coverage.json>`.

Exit 0 only when coverage is complete and there is no difference outside the known list.
Every difference is printed. Nothing is filtered out of the counts.
"""
import json
import pathlib
import sys

directory = pathlib.Path(sys.argv[1])
coverage = json.loads(pathlib.Path(sys.argv[2]).read_text())


def load(name):
    return json.loads((directory / name).read_text())


def differences(left, right, path=""):
    if type(left) is dict and type(right) is dict:
        for name in sorted(set(left) | set(right)):
            yield from differences(left.get(name, "<absent>"), right.get(name, "<absent>"), f"{path}.{name}")
    elif left != right:
        yield path, left, right


def coverage_report():
    listing = load("list.json")
    generated = set(coverage["generated_records"]) | set(coverage["generated_typed_dicts"])
    generated |= set(coverage["generated_support"].get("enums", []))
    skipped = {entry["class"]: entry["reason"] for entry in coverage["not_generated"]}
    found = {name.replace(":", "."): entry["category"] for name, entry in listing["record_like"].items()}
    unaccounted = sorted(set(found) - generated - set(skipped))
    invented = sorted((generated | set(skipped)) - set(found))
    counts = {}
    for name, category in found.items():
        state = "generated" if name in generated else "listed" if name in skipped else "UNACCOUNTED"
        counts.setdefault(category, {}).setdefault(state, 0)
        counts[category][state] += 1
    print("== coverage, counted from the imported Nous modules")
    print(f"modules imported: {len(listing['modules'])}")
    print(f"record-like classes found by import: {len(found)}")
    print(json.dumps(counts, sort_keys=True))
    for name, reason in sorted(skipped.items()):
        print(f"not generated: {name}: {reason}")
    print(f"unaccounted: {unaccounted}")
    print(f"in the report but not found by import: {invented}")
    return not unaccounted and not invented, set(skipped)


def docs_only(rows):
    """How many of the differing entries differ in a docstring and in nothing else. Information only."""
    return sum(1 for _, found in rows if all(path.endswith(".doc") for path, _, _ in found))


def table(label, left_name, right_name, skipped):
    left, right = load(left_name), load(right_name)
    compared = different = 0
    rows = []
    for name in sorted(left):
        if name.replace(":", ".") in skipped:
            continue
        compared += 1
        found = list(differences(left[name], right.get(name, {})))
        if found:
            different += 1
            rows.append((name, found))
    print(f"== {label}: {compared} classes compared, {different} differ (in a docstring only: {docs_only(rows)})")
    total = sum(len(found) for _, found in rows)
    print(f"differences: {total}")
    for name, found in rows:
        print(f"  {name}: {len(found)}")
        for path, nous, rust in found:
            print(f"      {path}\n        nous: {json.dumps(nous)}\n        rust: {json.dumps(rust)}")
    return compared, rows


def case_count(name, skipped):
    return sum(len(rows) for cls, rows in load(name).items() if cls.replace(":", ".") not in skipped)


complete, skipped = coverage_report()
refused = sorted(
    name for name, rows in load("construct-hermes.json").items()
    if name.replace(":", ".") not in skipped and "ok" not in rows.get("full", {})
)
print(f"generated classes whose full sample Nous itself refuses (weaker coverage): {refused}")
_, meta = table("declarations", "meta-hermes.json", "meta-mercury.json", skipped)
_, built = table("construction as shipped", "construct-hermes.json", "construct-mercury.json", skipped)
print(f"construction cases on generated classes: {case_count('construct-hermes.json', skipped)}")
_, neutral = table("construction with unported __post_init__ switched off on both sides",
                   "neutral-hermes.json", "neutral-mercury.json", skipped)

unconstructible = sorted(
    name for name, rows in load("construct-mercury.json").items()
    if name.replace(":", ".") not in skipped and not any("ok" in row for row in rows.values() if isinstance(row, dict))
)
print(f"== generated classes with no accepted case in Rust: {len(unconstructible)}")
nous_side = load("construct-hermes.json")
for name in unconstructible:
    accepted = sum(1 for row in nous_side[name].values() if isinstance(row, dict) and "ok" in row)
    print(f"  {name} (accepted cases in Nous: {accepted})")
summary = {
    "coverage_complete": complete,
    "declaration_classes_that_differ": [name for name, _ in meta],
    "construction_classes_that_differ": [name for name, _ in built],
    "neutral_classes_that_differ": [name for name, _ in neutral],
    "no_accepted_case": unconstructible,
}
(directory / "summary.json").write_text(json.dumps(summary, indent=1, sort_keys=True) + "\n")
sys.exit(0 if complete and not meta and not built and not neutral else 1)
