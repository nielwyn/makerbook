import csv, io, sys, zipfile, statistics as st
rows=[]
with zipfile.ZipFile(sys.argv[1]) as z:
    for n in z.namelist():
        for r in csv.reader(io.TextIOWrapper(z.open(n), encoding="utf-8")):
            if r and r[0].isdigit():
                t=int(r[0]); t=t//1000 if t>=10**14 else t
                rows.append((t,float(r[1]),float(r[2]),float(r[3]),float(r[4])))
rows.sort(); idx={r[0]:i for i,r in enumerate(rows)}
sig=[r for r in csv.DictReader(open(sys.argv[2]),delimiter="\t") if r["side"]=="Buy"]
for sc in ("ema_1m","ema_5m","ema_15m"):
    exp, rest = [], []
    for s in sig:
        if s["scenario"]!=sc: continue
        i=idx.get(int(s["ts_ms"])+1)
        if i is None or i+60>=len(rows): continue
        lim=float(s["close"])-0.01
        fwd=(rows[i+60][4]/lim-1)*1e4
        (exp if rows[i][1]<=lim else rest).append(fwd)
    tot=len(exp)+len(rest)
    print(f"{sc}: buy signals {tot}; sim-expired (next open<=bid) {len(exp)} ({len(exp)/tot:.0%}) mean 60m fwd from limit {st.mean(exp):.2f} bps (se {st.stdev(exp)/len(exp)**.5:.2f}); rested {len(rest)} mean {st.mean(rest):.2f} bps (se {st.stdev(rest)/len(rest)**.5:.2f})")
