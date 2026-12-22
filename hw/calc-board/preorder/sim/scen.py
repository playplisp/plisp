from gen import run
H='0'
GOOD='(V(v3)>3.0 && time>0.35 && time<2.5) ? V(v3) : 0'   # firmware holds 0.35 s .. 2.5 s
cols='t vsys v3 run sysoff latch vbat icell bgate bplus rstrc'.split()
def at(rows,t):
    r=min(rows,key=lambda x:abs(x[0]-t)); return dict(zip(cols,r))
def rep(name,rows,ts):
    print('==',name)
    for t in ts:
        d=at(rows,t); print(f"  t={t:5.2f} VSYS={d['vsys']:5.2f} V3={d['v3']:4.2f} RUN={d['run']:4.2f} SYSOFF={d['sysoff']:5.2f} latch={d['latch']:4.2f} VBAT={d['vbat']:5.2f} Icell={-d['icell']*1e3:8.3f}mA Q4vgs={d['bgate']-d['vbat']:5.2f}")
CELL_OK='0 0 1m 3.7 100 3.7'; CELL_REV='0 0 1m -4.2 100 -4.2'; NO5='0 0 100 0'
KEY_TAP='0 0 0.1 0 0.101 1 0.4 1 0.401 0 100 0'
rep('S1 cell, tap C, firmware holds to 2.5 s',run('s1',CELL_OK,NO5,KEY_TAP,GOOD,4),[0.05,0.2,0.6,1.5,2.6,2.8,3.0,3.5])
rep('S2 cell, tap C, firmware never holds',run('s2',CELL_OK,NO5,KEY_TAP,'0',2),[0.05,0.2,0.45,0.6,0.8,1.0,1.5])
rep('S3 cell, C held 0.1-14 s, firmware never holds',run('s3',CELL_OK,NO5,'0 0 0.1 0 0.101 1 14 1 14.001 0 100 0','0',16),[1,5,7,8,9,10,11,12,13,14.2,15])
rep('S4 cell, 5 V 0.5-3 s, no key, no hold',run('s4',CELL_OK,'0 0 0.5 0 0.501 5 3 5 3.001 0 100 0','0 0 100 0','0',5),[0.3,0.7,2,3.05,3.2,3.5,4.5])
rep('S5 reversed cell, no 5 V, tap C',run('s5',CELL_REV,NO5,KEY_TAP,'0',2),[0.05,0.2,0.6,1.5])
rep('S6 reversed cell, 5 V from 0.2 s',run('s6',CELL_REV,'0 0 0.2 0 0.201 5 100 5','0 0 100 0','0',2),[0.1,0.2015,0.203,0.21,0.25,0.5,1.5])
rep('S7 no cell (open), 5 V from 0.2 s',run('s7','0 0 100 0','0 0 0.2 0 0.201 5 100 5','0 0 100 0','0',2,rcell=1e9),[0.1,0.3,1.0,1.5])
rep('S8 cell, 5 V from 0.2 s (charging)',run('s8',CELL_OK,'0 0 0.2 0 0.201 5 100 5','0 0 100 0','0',2),[0.1,0.3,1.0,1.5])
