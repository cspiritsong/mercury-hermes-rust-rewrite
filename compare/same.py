"""Compare two JSON observations. It prints every difference and filters nothing.

  same.py <hermes.json> <mercury.json> [required top-level key ...]

Exit 1 when a value differs. Named keys limit the exit code, not the output.
"""
import json
import pathlib
import sys


def differences(left, right, path=""):
    if type(left) is dict and type(right) is dict:
        for key in sorted(set(left) | set(right)):
            yield from differences(left.get(key, "<absent>"), right.get(key, "<absent>"), f"{path}/{key}")
    elif type(left) is list and type(right) is list and len(left) == len(right):
        for index, pair in enumerate(zip(left, right)):
            yield from differences(*pair, f"{path}[{index}]")
    elif left != right:
        yield path, left, right


def size(value):
    if isinstance(value, dict):
        return sum(size(item) for item in value.values())
    if isinstance(value, list):
        return sum(size(item) for item in value)
    return 1


hermes, mercury = (json.loads(pathlib.Path(name).read_text()) for name in sys.argv[1:3])
required = sys.argv[3:]
failed = False
for key in sorted(set(hermes) | set(mercury)):
    rows = list(differences(hermes.get(key, "<absent>"), mercury.get(key, "<absent>"), key))
    print(f"== {key}: {size(hermes.get(key))} values compared, {len(rows)} differ")
    for path, left, right in rows:
        print(f"  {path}\n      hermes   {json.dumps(left)[:400]}\n      mercury  {json.dumps(right)[:400]}")
    failed = failed or bool(rows and (not required or key in required))
sys.exit(1 if failed else 0)
