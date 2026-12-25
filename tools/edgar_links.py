"""Does every linked filing state its figure? Asks the running service and SEC's own
companyfacts file for these filers. Run from the repository root:
    python/.venv/Scripts/python.exe tools/edgar_links.py [TICKER ...]
"""
import collections, gzip, json, os, subprocess, sys, time, urllib.request
CIK=dict(AAPL=320193,MSFT=789019,NVDA=1045810,GE=40545,TSM=1046179,SAP=1000184,JPM=19617,KO=21344,WMT=104169,PLTR=1321655,O=726728,XOM=34088,BAC=70858,MET=1099219,SONY=313838,ORCL=1341439,PLD=1045609,BABA=1577552)
CIK['BRK-B']=1067983
# Tickers named on the command line, else all.
if sys.argv[1:]: CIK={t:CIK[t] for t in sys.argv[1:]}
p=subprocess.Popen([r'python\.venv\Scripts\python.exe','-m','rustbar_edgar','serve'],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True,encoding='utf8')
n=0
def ask(method,**params):
    global n; n+=1
    p.stdin.write(json.dumps(dict(id=n,method=method,params=params))+'\n'); p.stdin.flush()
    while True:
        line=p.stdout.readline()
        if not line: raise SystemExit('service ended')
        a=json.loads(line)
        if a.get('id')==n and ('result' in a or 'error' in a): return a
ok=bad=nosrc=blank=0; why=collections.Counter(); shown=[]
for t,cik in CIK.items():
    e=ask('financials',company=t,statement='balance',period='annual',limit=40)['result']; got=int(e['entity']['cik']); print(t,cik,got,e['entity']['name'],'years',len(e['rows'])) if got!=cik else None; cik=got
    filed=collections.defaultdict(lambda: collections.defaultdict(set)); by={}
    for number in dict.fromkeys((CIK[t],cik)):
        req=urllib.request.Request(f'https://data.sec.gov/api/xbrl/companyfacts/CIK{number:010d}.json',headers={'User-Agent':'RustBar Desktop','Accept-Encoding':'gzip'})
        raw=urllib.request.urlopen(req,timeout=60).read(); raw=gzip.decompress(raw) if raw[:2]==b'\x1f\x8b' else raw; time.sleep(.3)
        for tax,cs in json.loads(raw)['facts'].items():
            for c,v in cs.items():
                for fs in v['units'].values():
                    for f in fs: filed[f['accn']][f'{tax}:{c}'].add(f['val']); by.setdefault(f['accn'],set()).add(number)
    for st in ('income','balance','cash_flow'):
        for per in ('annual','quarterly'):
            a=ask('financials',company=t,statement=st,period=per,limit=40)
            if 'error' in a: print(t,st,per,a['error'].get('kind')); continue
            d=a['result']; cols=d['columns']
            for r in d['rows']:
                for c,v in zip(cols,r['values']):
                    if c['key'] in('period','period_start','period_end'): continue
                    cell=r['cells'][c['key']]; fl=r['flags'].get(c['key'],[])
                    if v is None: blank+=1; why[cell['why']]+=1; continue
                    if not cell['src']: nosrc+=1; continue
                    if 'derived' in fl or 'split_adjusted' in fl: continue
                    s=d['sources'][cell['src'][0]]; con=cell.get('concept') or c['concept']
                    if int(s['url'].split('/data/')[1].split('/')[0]) not in by.get(s['accession'],()): badurl=globals().get('badurl',0)+1
                    if any(abs(x-v)<=abs(x)*.005 for x in filed[s['accession']][con]): ok+=1
                    else:
                        bad+=1; shown.append((t,st,per,r['key'],c['key'],v,s['accession'],con))
print('links under a wrong number',globals().get('badurl',0)); print('stated by the linked filing',ok,'| not',bad,'| no source',nosrc,'| blanks',blank,dict(why)); print(*shown[:12],sep='\n')
p.stdin.close(); p.wait(10)
