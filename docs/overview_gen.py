import sys
out=[]
W,H=1000,930
F='font-family="Helvetica, Arial, sans-serif"'
out.append(f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {W} {H}" width="{W}" height="{H}" {F}>')
out.append('''<defs>
<marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="#334155"/></marker>
<marker id="g" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="9" markerHeight="9" orient="auto-start-reverse"><path d="M0,0 L10,5 L0,10 z" fill="#64748b"/></marker>
</defs>''')
out.append(f'<rect x="0" y="0" width="{W}" height="{H}" fill="#ffffff"/>')
def box(x,y,w,h,title,sub=(),fill="#ffffff",stroke="#334155"):
    out.append(f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="12" fill="{fill}" stroke="{stroke}" stroke-width="2"/>')
    n=1+len(sub); lh=24; top=y+h/2-(n-1)*lh/2
    out.append(f'<text x="{x+w/2}" y="{top+8}" text-anchor="middle" font-size="22" font-weight="bold" fill="#0f172a">{title}</text>')
    for i,s in enumerate(sub):
        out.append(f'<text x="{x+w/2}" y="{top+8+(i+1)*lh}" text-anchor="middle" font-size="18" fill="#334155">{s}</text>')
def line(d,dash=False,both=False,col="#334155"):
    m="g" if dash else "a"
    extra=' stroke-dasharray="8 6"' if dash else ''
    start=f' marker-start="url(#{m})"' if both else ''
    out.append(f'<path d="{d}" fill="none" stroke="{col}" stroke-width="2.5"{extra}{start} marker-end="url(#{m})"/>')
def label(x,y,t,anchor="start",col="#1e293b"):
    out.append(f'<text x="{x}" y="{y}" text-anchor="{anchor}" font-size="18" fill="{col}">{t}</text>')

# groups
out.append('<rect x="30" y="115" width="940" height="650" rx="18" fill="#f8fafc" stroke="#94a3b8" stroke-width="2" stroke-dasharray="10 7"/>')
label(320,145,"docker compose",col="#64748b")
out.append('<rect x="50" y="480" width="900" height="265" rx="16" fill="#fff7ed" stroke="#ea580c" stroke-width="2"/>')
out.append('<text x="70" y="512" font-size="22" font-weight="bold" fill="#9a3412">Engine · Rust</text>')

# nodes
box(60,20,240,60,"You (browser)",fill="#e0f2fe",stroke="#0369a1")
box(60,165,240,90,"Web UI",["SvelteKit · :3000"])
box(420,155,280,110,"API · Go",["login, strategies, orders,","backtests, credentials"],fill="#e0f2fe",stroke="#0369a1")
box(760,165,180,80,"Grafana",["dashboard + alerts"])
box(760,300,180,60,"Prometheus")
box(60,300,270,110,"PostgreSQL",["orders · fills · positions","candles · backtests"])
xs=[75,298,521,744]; bw=190
box(xs[0],540,bw,90,"Market data",["book · candles"])
box(xs[1],540,bw,90,"Strategies",["DCA · EMA×RSI"])
box(xs[2],540,bw,90,"Risk checks",["+ kill switch"])
box(xs[3],530,bw,110,"Executor",["paper (default)","live (opt-in)"])
box(xs[1],662,bw,60,"Backtester")
box(60,810,300,90,"Binance public data",["prices (read-only)"],fill="#f1f5f9")
box(620,810,320,90,"Binance TESTNET",["orders (fake money)"],fill="#fef9c3",stroke="#a16207")

# edges
line("M180,80 L180,163")
line("M300,210 L418,210"); label(360,198,"HTTP",anchor="middle"); label(360,236,"+ WebSocket",anchor="middle")
line("M450,267 L450,355 L332,355"); label(460,340,"only writer")
line("M590,267 L590,478",both=True); label(602,410,"gRPC"); label(602,434,"commands + events")
for i in range(3):
    line(f"M{xs[i]+bw},585 L{xs[i+1]-2},585")
line("M850,298 L850,247")
line("M760,330 L730,330 L730,215 L702,215",dash=True,col="#64748b"); label(738,282,"metrics",col="#475569")
line("M850,360 L850,478",dash=True,col="#64748b"); label(860,430,"metrics",col="#475569")
line(f"M{xs[0]+bw/2},808 L{xs[0]+bw/2},632")
line(f"M{xs[3]+bw/2},642 L{xs[3]+bw/2},808"); label(xs[3]+bw/2+12,796,"live only")
out.append('</svg>')
open(sys.argv[1],"w").write("\n".join(out)+"\n")
