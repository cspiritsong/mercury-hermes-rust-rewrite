#!/usr/bin/env python3
"""Fail unless this interpreter ships the pinned Python packages and pydantic works.

The package scripts and a test of mercury-python-host run it in the embedded interpreter:
mercury-python-host run scripts/check-runtime-packages.py
"""

import sys
from importlib.metadata import PackageNotFoundError, version
from pathlib import Path


def pinned():
    """Each package name and version that the pin file holds, from the wheel file names."""
    lines = Path(__file__).with_name("python-runtime-packages.lock").read_text(encoding="utf-8")
    wheels = (line.split()[2].rsplit("/", 1)[1] for line in lines.splitlines() if line.strip() and line[0] != "#")
    return dict(wheel.split("-")[:2] for wheel in wheels)


def main():
    for name, expected in pinned().items():
        try:
            found = version(name)
        except PackageNotFoundError:
            found = None
        if found != expected:
            raise SystemExit(
                f"{sys.prefix}: {name} is {found}, and the pin is {expected}. "
                "Run scripts/python-runtime.sh (or .ps1) again.")

    import pydantic

    if not Path(pydantic.__file__).resolve().is_relative_to(Path(sys.prefix).resolve()):
        raise SystemExit(f"pydantic comes from {pydantic.__file__}, not from the runtime")

    class Sample(pydantic.BaseModel):
        count: int

    if Sample(count="7").count != 7:
        raise SystemExit("pydantic did not convert a number")
    try:
        Sample(count="seven")
    except pydantic.ValidationError:
        print(f"Verified pydantic {pydantic.VERSION} and {len(pinned())} pinned packages in {sys.prefix}")
    else:
        raise SystemExit("pydantic accepted a value that is not a number")


if __name__ == "__main__":
    main()
