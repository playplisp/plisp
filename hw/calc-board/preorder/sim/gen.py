import sys,subprocess,re
BASE=r'''
* calc board power latch, reversed-cell switch, 10 s reset (calc_board.py on main)
.model PFET pmos (level=1 vto=-0.9 kp=8 lambda=0.01 cbd=200p cbs=200p)
.model NFET_BSS nmos (level=1 vto=1.2 kp=0.3 cbd=20p cbs=20p)
.model NFET_2302 nmos (level=1 vto=0.8 kp=8 cbd=100p cbs=100p)
.model BAT54 d (is=2u n=1.05 rs=0.9 cjo=10p bv=30)
.model B5819 d (is=30u n=1.1 rs=0.05 cjo=100p bv=40)
.model SW sw (vt=0.5 vh=0.05 ron=0.05 roff=1e9)
* cell through the plug
Vcell cellp 0 PWL({CELL})
Rcell cellp bat_plus {RCELL}
* reversed-cell switch Q4 (P: g s d), Q15, Q16
M4 bat_plus bat_gate vbat vbat PFET
M15 bat_gate bat_sense 0 0 NFET_BSS
M16 bat_sense 0 bat_rev bat_rev NFET_BSS
R101 vbat bat_gate 470k
Cq4 bat_gate vbat 650p
Cq15 bat_sense 0 40p
Cq16 0 bat_rev 40p
R102 bat_plus bat_rev 100k
R103 vsys bat_sense 1Meg
C25 vbat 0 4.7u
* 5 V in: source and diode to V5IN; charger power path (BQ24075 abstract)
V5 v5src 0 PWL({V5})
D6 v5src v5in B5819
R5load v5in 0 100k
C23 v5in 0 4.7u
* OUT from IN when IN > 4.35 V (ideal-ish path, 0.2 ohm)
Bin 0 vsys I={{ V(v5in)>4.35 ? (V(v5in)-V(vsys))/0.2 : 0 }}
* battery FET VBAT<->VSYS on while SYSOFF low (abs max 1 A model)
Bbat vsys vbat I={{ V(sysoff)<0.8 ? (V(vsys)-V(vbat))/0.05 : 0 }}
* charge current 250 mA into VBAT while 5 V present, SYSOFF low, VBAT < 4.2
Bchg 0 vbat I={{ (V(v5in)>4.35 && V(sysoff)<0.8) ? 0.25*max(0,min(1,(4.2-V(vbat))/0.05)) : 0 }}
* PGOOD_N open drain low with input
R14 vsys pgood_n 100k
Spg pgood_n 0 v5in 4.35 SWPG
.model SWPG sw (vt=4.35 vh=0.02 ron=50 roff=1e9)
* SYSOFF
R20 vbat sysoff 1Meg
M5 sysoff latch 0 0 NFET_2302
* latch node
C28 latch 0 2.2u
R19 latch 0 100k
* chip hold (R18, D2)
Bhold pwr_hold 0 V={{ {HOLD} }}
R18 pwr_hold hold_a 1k
D2 hold_a latch BAT54
* C key: PWR_KEY pulled up to VBAT, switch to ground
R17 vbat pwr_key 100k
Vkey keyctl 0 PWL({KEY})
Skey pwr_key 0 keyctl 0 SW
M6 c_tap pwr_key vbat vbat PFET
R21 c_tap 0 10k
R22 c_tap latch_c 1k
D9 latch_c latch BAT54
* 5 V path Q7
M7 v5_on pgood_n vsys vsys PFET
R23 v5_on latch_5v 1k
D10 latch_5v latch BAT54
* 10 s reset: R24, C29, D11, U11 (Schmitt inverter on VBAT), D12 to RUN
R24 c_tap rst_rc 1Meg
C29 rst_rc 0 22u
D11 rst_rc c_tap BAT54
Bu11 rst_n0 0 V={{ V(vbat)>1.65 ? (V(rst_rc) > 0.55*V(vbat) ? 0 : V(vbat)) : 0 }}
Ru11 rst_n0 rst_n 50
D12 run rst_n BAT54
* RUN: assumed internal pull-up 50k to 3.3 V
Rrun v3 run 50k
* loads: buck to 3.3 V (UVLO 2.5 V), chip 30 mA, rails' caps
Bbuck v3 0 V={{ V(vsys)>2.5 ? min(3.3, V(vsys)-0.05) : 0 }}
Rv3 v3 0 110
C24 vsys 0 30u
Rsys vsys 0 2k
.tran 1m {TEND} uic
.control
set wr_singlescale
run
wrdata out.txt v(vsys) v(v3) v(run) v(sysoff) v(latch) v(vbat) i(vcell) v(bat_gate) v(bat_plus) v(rst_rc)
quit
.endc
.end
'''
def run(name,cell,v5,key,hold,tend=4,rcell=0.1):
    net=BASE.format(CELL=cell,V5=v5,KEY=key,HOLD=hold,TEND=tend,RCELL=rcell)
    open(f'{name}.cir','w').write(net)
    r=subprocess.run(['ngspice','-b',f'{name}.cir'],capture_output=True,text=True)
    rows=[list(map(float,l.split())) for l in open('out.txt') if l.strip() and not l.startswith(' t')]
    import os; os.rename('out.txt',f'{name}.txt')
    return rows
