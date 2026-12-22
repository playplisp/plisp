from gen import run
cols='t vsys v3 run sysoff latch vbat icell bgate bplus rstrc'.split()
def first(rows,cond,after=0):
    for r in rows:
        d=dict(zip(cols,r))
        if d['t']>after and cond(d): return d['t']
def peak(rows,a,b): 
    sel=[(abs(r[7]),r[0]) for r in rows if a<=r[0]<=b]; return max(sel)
s3=[list(map(float,l.split())) for l in open('s3.txt')]
print('S3 RUN pulled low at', first(s3,lambda d:d['run']<0.5,0.5),'s (C pressed at 0.1 s)')
s2=[list(map(float,l.split())) for l in open('s2.txt')]
print('S2 3.3 V gone at', first(s2,lambda d:d['v3']<1,0.3),'s (C released at 0.4 s)')
s6=[list(map(float,l.split())) for l in open('s6.txt')]
print('S6 peak cell current when 5 V arrives with a reversed cell: %.1f mA at %.4f s'%(1e3*peak(s6,0.19,0.5)[0],peak(s6,0.19,0.5)[1]))
r=run('s9','0 0 0.5 0 0.500001 -4.2 100 -4.2','0 0 0.1 0 0.101 5 100 5','0 0 100 0','0',1.5)
print('S9 reversed cell plugged in with 5 V on: peak cell current %.1f mA at %.4f s; steady %.3f mA'%(1e3*peak(r,0.49,1.5)[0],peak(r,0.49,1.5)[1],-1e3*r[-1][7]))
low='0 0 1m 3.0 100 3.0'
r=run('s10',low,'0 0 100 0','0 0 0.1 0 0.101 1 0.4 1 0.401 0 100 0','(V(v3)>2.8 && time>0.35 && time<2.5) ? V(v3) : 0',3)
d=dict(zip(cols,min(r,key=lambda x:abs(x[0]-1.5))))
print('S10 3.0 V cell, tap, firmware holds: at 1.5 s V3=%.2f SYSOFF=%.2f latch=%.2f'%(d['v3'],d['sysoff'],d['latch']))
r=run('s11',low,'0 0 100 0','0 0 0.1 0 0.101 1 14 1 14.001 0 100 0','0',15)
print('S11 3.0 V cell, C held: RUN low at', first(r,lambda d:d['run']<0.5,0.5))
