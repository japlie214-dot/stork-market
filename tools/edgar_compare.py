"""Holds the EDGAR service's annual figures against tools/edgar_oracle.py's.

    python tools/edgar_compare.py scratch/oracle/annual.json

A figure passes when it equals the value of any of the oracle's candidate tags
for that period end; the oracle does not guess which tag a filer meant.
"""
import json, os, subprocess, sys

root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
key = json.load(open(sys.argv[1], encoding="utf8"))
WANT = {"income": ["revenue", "net_income", "eps_diluted"], "cash_flow": ["operating_cash_flow"],
        "balance": ["total_assets", "total_liabilities", "stockholders_equity"]}
env = dict(os.environ, EDGAR_IDENTITY="RustBar Desktop", RUSTBAR_EDGAR_DIR=os.path.join(root, "scratch", "edgar"), PYTHONUTF8="1", PYTHONFAULTHANDLER="1")
p = subprocess.Popen([os.path.join(root, "python", ".venv", "Scripts", "python.exe"), "-m", "rustbar_edgar", "serve"],
                     cwd=os.path.join(root, "python"), env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                     stderr=open(os.path.join(root, "scratch", "service.log"), "w", encoding="utf8"), text=True, encoding="utf8")
asks = [(t, s) for t in key for s in WANT]
for i, (t, s) in enumerate(asks):
    p.stdin.write(json.dumps({"id": i, "method": "financials", "params": {"company": t, "statement": s, "period": "annual"}}) + "\n")
p.stdin.flush()
left, same, bad = len(asks), 0, []
while left:
    line = p.stdout.readline()
    if not line:
        sys.exit(f"the service ended with {p.wait():#x}; {left} answers missing, see scratch/service.log")
    m = json.loads(line)
    if "ok" not in m:
        continue
    left -= 1
    t, s = asks[m["id"]]
    if not m["ok"]:
        bad.append(f"{t} {s}: {m['error']['kind']}: {m['error']['message'][:120]}")
        continue
    d = m["result"]
    d = d if "rows" in d else next(iter(d["datasets"].values()))
    cols = [c["key"] for c in d["columns"]]
    rows = {r["values"][cols.index("period_end")]: r for r in d["rows"]}
    for name in WANT[s]:
        for end, tags in key[t]["figures"][name].items():
            wants = {v[0] for v in tags.values()}
            row = rows.get(end)
            got = row["values"][cols.index(name)] if row and name in cols else None
            if got is not None and any(abs(got - w) <= max(1e-9, abs(w) * 1e-9) for w in wants):
                same += 1
            else:
                bad.append(f"{t} {name} {end}: got {got}, SEC {sorted(wants)} {row['flags'].get(name, '') if row and row.get('flags') else ''}")
    for c in d.get("checks", []):
        if c["ok"] is False:
            bad.append(f"{t} {s} check failed: {c['name']} {c.get('row')} off by {c.get('difference')}")
p.stdin.close()
print(f"{same} figures equal, {len(bad)} to explain")
print("\n".join(bad))
