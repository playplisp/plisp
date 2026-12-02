# Calc board power block: ngspice results (2026-12-02)

Circuit: hw/calc-board/calc_board.py (power latch, reversed-cell switch Q4/Q15/Q16, 10 s reset U11/D12).
Model: level-1 MOSFETs (AO3401A Vth -0.9 V, BSS138 1.2 V, SI2302 0.8 V) with a 650 pF Q4 gate; BAT54/B5819 diodes;
BQ24075 abstracted (OUT from IN above 4.35 V, battery FET on while SYSOFF < 0.8 V, 250 mA charge, PGOOD);
the 3.3 V buck as an ideal source with a 2.5 V cut-off; RP2350 RUN pull-up assumed 50k. Run: `python3 scen.py; python3 scen2.py`.

| # | Case | Result |
|---|---|---|
| S1 | 3.7 V cell, tap C, firmware holds 0.35-2.5 s | on at tap; stays on; off 0.3 s after the hold drops |
| S2 | tap C, firmware never holds | on while C is down, 3.3 V gone 0.29 s after release: bad firmware cannot keep it on, USB still can |
| S3 | C held 14 s, no hold | stays on while held; RUN pulled low at 9.8 s (the 6-14 s target); off after release |
| S4 | 5 V for 2.5 s, no key | on with 5 V; off 0.5 s after 5 V goes |
| S5 | reversed cell, no 5 V, tap C | nothing turns on; 4 uA from the cell |
| S6 | reversed cell, then 5 V | runs from 5 V; Q4 stays off (VDS 9 V, limit 30 V); 3 mA peak, 8 uA steady |
| S7 | no cell, 5 V | runs; Q4 gate at ground as designed |
| S8 | good cell, 5 V | runs; Q4 on, charging path open |
| S9 | reversed cell plugged in while 5 V is on | Q4 is on at that moment: 10 A peak for 0.27 ms, about 6 mJ in Q4, then off |
| S10/S11 | 3.0 V cell | tap and hold work; the reset fires at 8.9 s |

Open: S9's peak is with an ideal 5 V source and a 0.1 ohm cell, so it is an upper bound; the pack's short-circuit
protection (typ. trips in 100-300 us) may open first, which is harmless. Not modelled: ESD, the charger's own
start-up sequence and battery detection, temperature.
