"""Check the brownout toy's closed form against ngspice: cell V0 -> Rtot -> VSYS, constant-power load P (B source)."""
import subprocess, tempfile, math, json
def spice(V0, R, P):
    net=f"""* toy check
V0 a 0 {V0}
R1 a s {R}
B1 s 0 I={{ {P}/max(V(s),0.5) }}
.nodeset v(s)={V0}
.op
.control
op
print v(s)
quit
.endc
.end"""
    d=tempfile.mkdtemp(); open(d+'/a.cir','w').write(net)
    o=subprocess.run(['ngspice','-b','a.cir'],cwd=d,capture_output=True,text=True).stdout
    return float(o.split('v(s) =')[1].split()[0])
def closed(V0,R,P): return (V0+math.sqrt(V0*V0-4*R*P))/2
rows=[]
for V0,R,P in [(4.1,0.3,1.0),(3.7,0.3,2.0),(3.5,0.45,3.0),(3.4,0.45,4.5),(3.7,0.6,3.0),(3.9,0.25,5.5)]:
    a,b=spice(V0,R,P),closed(V0,R,P); rows.append((V0,R,P,round(a,4),round(b,4),round(abs(a-b)*1000,2)))
    print(rows[-1])
json.dump(rows,open('toy_check.json','w'))
print('max diff mV',max(r[5] for r in rows))
