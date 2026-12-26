"""Writes docs/module-map.md: every source file with its size and what it says it is for.

    python tools/module_map.py
"""

import re
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
CRATES = {
    "net": "the only way to the network",
    "lang": "Chinese and English texts, Go's number formats",
    "secret": "passwords and keys, in the system's own store",
    "market": "quotes and bars: one file per source",
    "deriv": "option maths",
    "pine": "the Pine Script compiler and its runtime",
    "edgar": "the client of the Python SEC service",
    "core": "everything the app does without a screen",
    "ui": "widgets, theme, fonts and the chart canvas",
    "edgar-ui": "the company pages",
    "app": "the window",
    "signalbot": "alerts sent to Telegram and others",
    "exness": "Exness quotes and account",
    "trading": "exchange orders: connected to nothing, with known faults",
}


def summary(text: str) -> str:
    """The first sentence of the file's own description."""
    if text.lstrip().startswith('"""'):
        lines = text.split('"""')[1].strip().split("\n\n")[0].splitlines()
    else:
        lines = []
        for line in text.splitlines():
            if line.startswith("//!"):
                if not line[3:].strip():
                    break
                lines.append(line[3:])
            elif lines or not line.startswith(("#!", "//")):
                break
    said = " ".join(" ".join(lines).split())
    said = re.split(r"(?<=[^.][.])\s+(?=[A-Z`])", said)[0].rstrip(".")
    return said.replace("|", "\\|")


def table(files: list[str], base: str) -> list[str]:
    out = ["| File | Lines | What it is |", "|---|---:|---|"]
    tests = 0
    for f in files:
        text = (ROOT / f).read_text(encoding="utf8")
        if "test" in f.removeprefix(base):
            tests += text.count("\n")
            continue
        out.append(f"| `{f.removeprefix(base)}` | {text.count(chr(10))} | {summary(text)} |")
    if tests:
        out.append(f"| files of tests only | {tests} | |")
    return out


def main() -> None:
    done = subprocess.run(["git", "ls-files", "crates/*.rs", "python/*.py"], cwd=ROOT, capture_output=True, text=True, check=True)
    files = done.stdout.split()
    out = [
        "# Module map",
        "",
        "Every source file, what it says about itself, and its length. Written by `python tools/module_map.py`:",
        "do not edit it by hand. A blank means that the file does not say. Parts are in the order in which they",
        "build on each other.",
    ]
    for name, what in CRATES.items():
        base = f"crates/{name}/"
        out += ["", f"## {base[:-1]}: {what}", "", *table([f for f in files if f.startswith(base)], base)]
    out += ["", "## python: the SEC service", "", *table([f for f in files if f.startswith("python/")], "python/")]
    (ROOT / "docs/module-map.md").write_text("\n".join(out) + "\n", encoding="utf8", newline="\n")


if __name__ == "__main__":
    main()
