"""Lists OpenBar's on-screen texts that RustBar's code never uses, by Go file.

    python tools/ui_texts.py <OpenBar/work>

A text missing here is a hint at a missing control, not proof: some are worded
anew, or belong to trading on real accounts, which is not connected.
"""
import collections, pathlib, re, sys

go = pathlib.Path(sys.argv[1])
here = pathlib.Path(__file__).resolve().parent.parent / "crates"
rust = "\n".join(p.read_text("utf8") for p in here.rglob("*.rs") if "lang" not in p.parts)
han = re.compile(r'"((?:[^"\\\n]|\\.)*[\u4e00-\u9fff](?:[^"\\\n]|\\.)*)"')
missing, total = collections.defaultdict(list), collections.Counter()
for f in sorted(go.glob("*.go")):
    if f.name.endswith("_test.go"):
        continue
    code = re.sub(r"(?m)^\s*//.*$", "", f.read_text("utf8"))
    for s in dict.fromkeys(han.findall(code)):
        total[f.name] += 1
        if s not in rust:
            missing[f.name].append(s)
print(sum(total.values()), "texts,", sum(map(len, missing.values())), "not used")
for name, texts in sorted(missing.items(), key=lambda x: -len(x[1])):
    print(f"{name} {len(texts)}/{total[name]}: " + " | ".join(t[:26] for t in texts[:14]))
