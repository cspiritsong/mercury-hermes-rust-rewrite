"""Judge structure.py, checks6.py and copying.py: `judge2.py <dir> <coverage.json>`. Run with any Python.

Every difference is printed and counted. A protocol that the generator does not make (no generated
record refers to it) is listed, not compared.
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
    elif type(left) is list and type(right) is list and len(left) == len(right):
        for index, (one, other) in enumerate(zip(left, right)):
            yield from differences(one, other, f"{path}[{index}]")
    elif left != right:
        yield path, left, right


def docs_only(rows):
    """How many of the differing entries differ in a docstring and in nothing else. Information only."""
    return sum(1 for _, found in rows if all(path.endswith(".doc") for path, _, _ in found))


def table(label, left, right):
    total = 0
    rows = []
    for name in sorted(set(left) | set(right)):
        found = list(differences(left.get(name, "<absent>"), right.get(name, "<absent>")))
        if found:
            rows.append((name, found))
            total += len(found)
    print(f"== {label}: {len(left)} entries compared, {len(rows)} differ, {total} differences "
          f"(in a docstring only: {docs_only(rows)})")
    for name, found in rows:
        print(f"  {name}: {len(found)}")
        for path, nous, rust in found:
            print(f"      {path}\n        nous: {json.dumps(nous)[:220]}\n        rust: {json.dumps(rust)[:220]}")
    return len(rows)


failed = 0
nous = load("structure-hermes.json")
rust = load("structure-mercury.json")
placeholders = {f"protocol {name}" for name in coverage["generated_support"]["protocol placeholders"]}
placeholders = {name.rsplit(".", 1)[0] + ":" + name.rsplit(".", 1)[1] for name in placeholders}
absent = sorted(name for name in nous if name.startswith("protocol ") and name not in placeholders)
for name in absent:
    print(f"not a placeholder (no generated record refers to it): {name}")
    nous.pop(name)
    rust.pop(name, None)
missing = sorted(placeholders - set(nous))
print(f"protocol placeholders compared: {len(placeholders) - len(missing)} of {len(placeholders)}; missing: {missing}")
failed += bool(missing)
failed += table("structure (annotations, protocol members, hand-written methods)", nous, rust)

checks = load("checks-hermes.json")
other = load("checks-mercury.json")
for title in sorted(checks):
    cases = checks[title]
    accepted = sum(1 for row in cases.values() if "ok" in row)
    print(f"-- {title}: {len(cases)} cases, Nous accepts {accepted} and refuses {len(cases) - accepted}")
    failed += table(f"check code of {title}", cases, other.get(title, {}))

failed += table("copy, deepcopy, pickle", load("copy-hermes.json"), load("copy-mercury.json"))
failed += table("pickles that cross between Nous and Rust", load("cross-hermes.json"), load("cross-mercury.json"))


def operations(name):
    rows = load(name)
    return sum(len(row) for row in rows.values()), sum(1 for row in rows.values() if "not built" in row)


count, not_built = operations("copy-mercury.json")
print(f"copy and pickle operations in Rust: {count}, instances not built: {not_built}")
for label, row in load("copy-mercury.json").items():
    if "not built" in row:
        print(f"  not built: {label}: {row['not built']}: {row['message'][:160]}")
blobs, other_blobs = load("blobs-hermes.json"), load("blobs-mercury.json")
same = total = 0
unequal = set()
for label, row in blobs.items():
    for protocol, blob in row.items():
        total += 1
        if other_blobs.get(label, {}).get(protocol) == blob:
            same += 1
        else:
            unequal.add(label)
print(f"pickle bytes equal to Nous: {same} of {total} (information only; unequal: {len(unequal)} labels)")
for label in sorted(unequal)[:12]:
    print(f"  {label}")
print(f"tables with a difference: {failed}")
sys.exit(0 if failed == 0 else 1)
