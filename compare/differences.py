"""Print every difference between Mercury and Hermes, with `TestHost` as the third column.

  differences.py <main|edge|packing> <folder> [--expect N]

Nothing is filtered or renamed. Exit 1 when the number of differences is not the expected one
(default 0). A result text that is JSON is compared as text first, then shown.
"""
import json
import pathlib
import sys


def load(folder, part, host):
    return json.loads((folder / f"{part}-{host}.json").read_text())


def leaves(value, path=""):
    """Named paths down to a value. A list counts as one value, except a list of calls."""
    if isinstance(value, dict) and value:
        for key in value:
            yield from leaves(value[key], f"{path}/{key}")
    elif isinstance(value, list) and any(isinstance(item, dict) and "tool" in item for item in value):
        for index, item in enumerate(value):
            yield from leaves(item, f"{path}[{index}]")
    else:
        yield path, value


def main():
    part, folder = sys.argv[1], pathlib.Path(sys.argv[2])
    expected = int(sys.argv[sys.argv.index("--expect") + 1]) if "--expect" in sys.argv else 0
    hermes, testhost, mercury = (dict(leaves(load(folder, part, host))) for host in ("hermes", "testhost", "mercury"))
    paths = list(dict.fromkeys([*hermes, *mercury]))
    absent = "<absent>"
    rows = [path for path in paths if hermes.get(path, absent) != mercury.get(path, absent)]
    print(f"== {part}: {len(paths)} values compared, {len(rows)} differ between Mercury and Hermes")
    for path in rows:
        print(f"  {path}")
        for name, side in (("hermes", hermes), ("mercury", mercury), ("testhost", testhost)):
            text = json.dumps(side.get(path, absent), ensure_ascii=False)
            print(f"      {name:9}{text if len(text) <= 420 else text[:200] + ' ... ' + text[-60:] + f' ({len(text)} characters)'}")
    same = sum(1 for path in paths if testhost.get(path, absent) == mercury.get(path, absent))
    print(f"   {same} of {len(paths)} values are equal between Mercury and TestHost")
    sys.exit(0 if len(rows) == expected else 1)


main()
