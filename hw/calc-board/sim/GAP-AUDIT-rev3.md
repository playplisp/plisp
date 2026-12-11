# Calc Board Rev 3 Pre-Layout SPICE Gap Audit (`PLI-208`)

**Target netlist:** [`hw/calc-board/calc-board.net`](../calc-board.net) (`284` components, `161` nets, SKiDL 3.0.0)  
**Baseline compared:** `2026-12-02` power-block simulation [`gen.py`](gen.py), [`scen.py`](scen.py), [`scen2.py`](scen2.py), and [`RESULTS.md`](RESULTS.md) (`S1–S11`)  
**Scope:** Pre-layout electrical, transient thermal, oscillator, ADC, and power-integrity verification of all `rev 3` blocks (`S1–S16`), plus identification of modeling gaps in the `12-02` deck and quantitative margins from [`rev3_decks.py`](rev3_decks.py).

---

## Executive Summary of Findings

| Area | `12-02` (`gen.py`) Assumption | True `rev 3` Netlist (`calc-board.net`) | Physics / Design Verdict |
|---|---|---|---|
| **1. VBUS / Host Cut / Cradle** | Omitted (`V5` fed `D6` directly; no `Q1–Q3`, `Q8`, `D13`, `C36`, `C40`, `D32`, `R132`, `D7`) | Full chain `J1 -> D32 -> R132 -> VBUS (C40) -> Q1 -> VBUS_SW -> D6 -> V5IN`, gated by `Q2/Q3` + `Q8/D13/C36/R36`; `CRADLE_5V -> D7 -> V5IN` | **PASS (with handover note):** `Q1` holds off `>= 257 ms` worst-case (`431 ms` typ) while `VBUS` (`4.7 uF`) bleeds to `1.57 V` (`V5IN = 1.22 V < 4.35 V`) when `U8` opens. Firmware must disable dual-role (`HOST_N` high) before dropping `USB_5V_EN` so `C38` (`100 uF`) cannot keep `VBUS` held up. |
| **2. `VSYS` & `VBAT` Capacitance + X5R Derating** | `VSYS = 30 uF` ideal; `VBAT = 4.7 uF` ideal; `C28 = 2.2 uF`, `C29 = 22 uF` ideal | `VSYS = 34.8 uF` nom (`C24, C37, C48` `10 uF` + `C26` `4.7 uF` + `C49` `100 nF`); `VBAT = 4.9 uF` nom (`C25` `4.7 uF` + `C41, C102` `100 nF`, plus `C42` `100 nF` to `PANEL_GATE`) + `21.1 uF` Sharp rail | **PASS with derating findings:** At `5 V`, `VSYS` X5R derates to `~17.5 uF` effective; at `3.7 V`, `VBAT` derates to `~3.0 uF`. `C28` (`2.2 uF 6.3 V 0402 X5R`) derates to `0.88 uF` at `3 V` (`0.111 s` latch holdoff vs `0.30 s` nominal). `C29` (`22 uF 25 V 0805 X5R`) derates to `17.16 uF` (`12.70 s` 10 s reset @25 °C `100 nA` `D11` leakage, inside `6–14 s`). |
| **3. `S9` Reversed-Cell Hot-Plug (`Q4` `AO3401A`)** | `Vcell` pre-biased `0 V` through `0.1 Ω` (dragged `VBAT` to `~2.30 V` before plug!), `1 ms` `.tran` print step, unlimited `Bin`: `10 A / 0.27 ms / ~6 mJ` | Real open-before-plug (`VBAT = +4.2–4.45 V`) + `BQ24075` `ILIM = 502 mA` (`R11 = 3.09k`) + `50 nH` JST GH lead inductance | **PASS (tight `I_DM` margin):** With `50 nH` JST lead inductance, `I_pk = 22.17 A < I_DM (30 A)`, `E = 3.44 mJ`, `t_off = 1.075 ms`, `ΔT_J = 24.4 °C` (and `12-02` `6 mJ / 0.27 ms` avg gives `ΔT_J = 33.3 °C`, `T_J = 83.3 °C < 150 °C` at `50 °C` ambient). Zero-inductance ideal short (`L=0`) spikes above `30 A`. `VSYS`/`VBAT` momentarily collapses to `1.19 V` (safe). |
| **4. Sharp LCD Soft-Start (`Q11–Q14`, `R51/C42`)** | Omitted | `R51 = 10 kΩ` (`PANEL_ON_N -> PANEL_GATE`) + `C42 = 100 nF` (`VBAT -> PANEL_GATE`) (`1.0 ms` RC; note `R49` is `PANEL_SET` pulldown), switching `21.1 uF` (`C43–C46` + `U16` `TPS61222`) against `U17` (`TPS3839G33DBZR`, `3.08 V` typ) | **MARGINAL AT `3.2 V` LOW CELL:** `I_pk(Q14) ≈ 534–571 mA`. At `3.30 V` cell (`R_cell = 0.15 Ω`), `VBAT_min = 3.184 V > 3.08 V`. At `3.20 V` + `0.10 Ω` cell, `VBAT_min = 3.111 V > 3.08 V`, **but at `3.20 V` + `0.25 Ω` aged/cold cell, `VBAT` droops `159 mV` to `3.041 V` (`< 3.08 V` for `62.8 us`)**, risking a `U17` reset trip (`R51 = 47 kΩ` eliminates this). |
| **5. Crystals `Y1` (`12 MHz`) & `Y2` (`32.768 kHz`)** | Omitted | `Y1` (`ABM8-272-T3`, `CL=10 pF`, `ESR<=50 Ω`) + `C18/C19=15 pF` + `R2=1 kΩ`; `Y2` (`Q13FC13500004`, `CL=12.5 pF`, `ESR<=70 kΩ`) + `C33=22 pF` on `OSCI` only | **PASS (with `Y2` bring-up check):** `Y1` `CL_eff = 9.25 pF`, `|-R| = 1481.8 Ω` nom (`|-R|/ESR = 29.64 >= 5`, `11.37` wc), `P_D = 15.89 uW << 200 uW`. `Y2` relies on `BM8563EMA` internal `OSCO` cap (`~22 pF` typ -> `CL_eff = 12.25 pF`, `|-R| = 454.9 kΩ`, `|-R|/ESR = 6.50`, `P_D = 0.094 uW << 1 uW`); no external `OSCO` pad exists if internal cap differs. |
| **6. `VBAT_SENSE` Isolated Divider (`Q9/Q10`, `R26/R27`, `C30`)** | Omitted | `Q9` (`AO3401A`) + `Q10` (`BSS138`) + `R26/R27 = 1 MΩ/1 MΩ` (`R_th = 500 kΩ`) + `C30 = 100 nF` (`X7R`) into `RP2350B` `GPIO41/ADC1` | **PASS (with firmware rate/settling contract):** Single-sample droop (`C_sample = 5 pF`, `C30_eff = 92.66 nF`) = `0.113 mV` (`0.14 LSB < 0.5 LSB`). Without `C30`, error > `1.0 V` (`> 1200 LSB`). **FW limits:** `tau = 46.3 ms` (`>= 417 ms` settle after `+3V3` boot); `f_sample <= 77.1 Hz` for `<= 0.5 LSB` DC droop; keep digital `IE=0` (Erratum E9). |
| **7. `U14` 3.3 V Buck & `VREG_AVDD` PSRR** | Ideal `3.3 V` behavioral source (`V(vsys)>2.5`) | `U14` (`TLV62569DBVR`, `f_sw=1.5 MHz`) + `L3` (`2.2 uH`) + `R15/R16 = 453k/100k` + `C27` (`22 uF`) + `+3V3` (`16.3 uF`); `R1=33 Ω + C3=4.7 uF + C106=100 nF` on `VREG_AVDD` | **PASS:** `V_out,nom = 0.600 * (1 + 453/100) = 3.318 V` (`+0.55%` of `3.30 V`). Derated `C_eff = 24.43 uF`, `f_LC = 21.71 kHz`, `ΔI_L = 0.338 A_pp` (@5V), `PM ≈ 76.5°`. `VREG_AVDD` achieves **`-54.29 dB` (`1 MHz`), `-58.01 dB` (`1.5 MHz`), `-64.61 dB` (`3 MHz`)** attenuation even with `C3` X5R derating and 0402 ESL. |

---

## 1. Detailed Gap Audit: `12-02` `sim/gen.py` vs `rev 3` `calc-board.net`

### 1.1 Omitted VBUS Front-End, Host-Cut Switch, and Cradle OR-ing (`S12`)

`gen.py` lines 25–28 modeled the 5 V input as an ideal voltage source `V5` wired straight into Schottky diode `D6` (`B5819W`) to `V5IN`. In `rev 3` [`calc-board.net`](../calc-board.net), `V5IN` is fed through two OR-ed paths and a host-isolation switch:

1. **USB-C input & surge protection:**
   `J1` (`HC-TYPE-C-16P-CB0.8`, pins `A4/A9/B4/B9` = `VBUS_J`) → `D32` (`SMF24A`, TVS, `V_RWM = 24 V`, `V_BR = 26.7–29.5 V`, `V_C = 38.9 V @ 5.1 A`) → `R132` (`0R 0805`, `0805W8F0000T5E`, ferrite placeholder) → `VBUS` (`C40` = `4.7 uF 25 V` `CL21A475KAQNNNE`, `R32` = `887 kΩ` to `U6.4` `VBUS_DET`).
   - *Note on `D32` clamping:* `SMF24A` clamps at `38.9 V`, above `Q1/Q2` (`AO3401A`) `30 V` `V_DS` rating; it shunts fast ESD/inductive transients while allowing a faulty `20 V` USB-PD charger without burning `D32` (`calc_board.py` lines 153–155).
2. **Host-cut P-FET gate (`Q1`, `Q2`, `Q3`, `R7`, `R8`, `R9`) + `D6`:**
   - `Q1` (`AO3401A`, `S=VBUS`, `D=VBUS_SW`, `G=VBUS_G`) feeds `D6` (`B5819W`, `VBUS_SW` → `V5IN`).
   - Divider `R7 = 100 kΩ` (`VBUS`–`VBUS_G`) and `R8 = 100 kΩ` (`VBUS_G`–`GND`) biases `VBUS_G = 0.5 * VBUS` in sink mode (`V_GS(Q1) = -2.5 V` at `5 V`, `R_DS(on) ≈ 65–85 mΩ`, `42 mV` drop at `0.5 A`; `-10 V` at `20 V`, within `±12 V` max).
   - `Q3` (`BSS138`, `G=HOST_HOLD`, `S=GND`, `D=HOST_OFF_N`) pulls `HOST_OFF_N` low against `R9 = 100 kΩ` (`VBUS`–`HOST_OFF_N`), turning ON `Q2` (`AO3401A`, `S=VBUS`, `D=VBUS_G`, `G=HOST_OFF_N`), which shorts `VBUS_G` to `VBUS` and forces `Q1` OFF (`V_GS = 0`).
3. **Host boost & hold-off timer (`U7`, `L2`, `U8`, `Q8`, `D13`, `C36`, `R35`, `R36`):**
   - `U7` (`TPS61023DRLR`) boosts `VSYS` through `L2` (`1 uH`) to `HOST_5V = 0.595 * (1 + 732k/100k) = 4.95 V` (`C38 = 100 uF 6.3 V`, `C39 = 100 nF`) when `USB_5V_EN` (`R37 = 8.2 kΩ` pulldown for RP2350 E9) is high.
   - `U8` (`TPS2552DRVR`, `R40 = 45.3 kΩ 1%` → `I_LIM ≈ 575 mA`) gates `HOST_5V` onto `VBUS` while `HOST_N` (`U6.9`, `R34 = 100 kΩ` pullup to `+3V3`) is low.
   - `Q8` (`AO3401A`, `S=USB_5V_EN`, `G=HOST_N`, `D=HOST_ACT`) asserts `HOST_ACT = 3.3 V` only when **both** `USB_5V_EN = HIGH` and `HOST_N = LOW`, charging `C36 = 1 uF` (`25 V 0402 X5R`) via `D13` (`BAT54WS`) to `HOST_HOLD ≈ 3.0 V` (`R36 = 470 kΩ` → `τ_hold = 470 ms` nominal, `~350 ms` derated).
   - **Handover check (`S12`):** When `Q3` is ON (`HOST_HOLD > V_th(Q3)`), both `Q2` and `Q3` are closed, placing `R8 (100 kΩ)` and `R9 (100 kΩ)` in parallel across `VBUS` to `GND` (`R_bleed ≈ 47.5 kΩ` with `R32`). Discharging `C40` (`4.7 uF` nom) takes `τ_vbus = 223.6 ms` nominal, while `HOST_HOLD` (`τ_hold = 470 ms` nom, `371.3 ms` derated) keeps `Q3` above `V_th,max = 1.5 V` for `257.4 ms` worst-case (`430.7 ms` typ at `1.2 V`). At `Q3` worst-case release (`257.4 ms`), `VBUS` has bled to `1.57 V` (`V5IN = 1.22 V << 4.35 V`), preventing self-charging.
   - **Firmware timing hazard:** If `USB_5V_EN` drops while `HOST_N` remains low (`U8` closed), `C38` (`100 uF` on `HOST_5V`) remains connected to `VBUS` (`τ_vbus` jumps from `224 ms` to `~5.0 s`), and `TPS61023`'s body diode holds `HOST_5V ≈ VSYS - 0.6 V`. Firmware must clear dual-role / release `HOST_N` before or with `USB_5V_EN` and before power cut (`calc_board.py` lines 432–435).
4. **Cradle / Dock 5 V OR-ing (`J11`, `J12`, `U15`, `D7`, `R41`, `R42`):**
   - `CRADLE_5V` feeds `V5IN` through `D7` (`B5819W`), clamped by `U15` (`USBLC6-2SC6`), and produces `CRADLE_DET = CRADLE_5V * 150k / (100k + 150k) = 3.00 V` at `5.0 V` (`U1.1` GPIO04 & `U13.2` `FSUSB42MUX` `SEL`). `D6`/`D7` prevent back-feeding between USB-C and cradle pads.

### 1.2 Stale Rail Capacitances & X5R DC-Bias Derating

`gen.py` used static nominal lumped capacitors. In `rev 3` `calc-board.net`, ceramic MLCCs exhibit substantial DC-bias derating under operating voltage:

| Node | `gen.py` Value | `rev 3` Netlist Components | Nominal Sum | Effective (DC-biased) | Impact on Circuit Timing / Ripple |
|---|---|---|---|---|---|
| `VSYS` | `30 uF` | `C24, C37, C48` (`10 uF 25 V 0805 X5R`), `C26` (`4.7 uF 25 V 0805 X5R`), `C49` (`100 nF 16 V 0402 X7R`) | `34.8 uF` | `~15.7–18.1 uF` (@5 V), `~19–22 uF` (@3.7 V) | Nearly 2× less bulk energy storage at 5 V than `gen.py`'s `30 uF`. |
| `VBAT` | `4.7 uF` | `C25` (`4.7 uF 25 V 0805 X5R`), `C41, C102` (`100 nF 16 V 0402 X7R`), plus `C42` (`100 nF` to `PANEL_GATE`) | `4.9 uF` (`5.0 uF` w/ `C42`) | `~3.0 uF` (@3.7 V) | Lower local buffering during `S9` and `S13` Sharp LCD turn-on. |
| `PWR_LATCH` (`C28`) | `2.2 uF` | `C28` (`CL05A225MQ5NSNC`, **`2.2 uF 6.3 V 0402 X5R ±20%`**) | `2.2 uF` | `0.88 uF` (@3.0 V) | **Finding:** `calc_board.py` line 334 notes *"2.2 uF is what must be left at 3 V"*, but `C28` is a `6.3 V 0402 X5R` part losing `~60%` at `3 V`. Hold-off drops from `240 ms` to **`0.111 s`** (`~111 ms` in `S1`, still rides a `< 10 ms` MCU reset, tight if firmware delays `PWR_HOLD` init). |
| `RST_RC` (`C29`) | `22 uF` | `C29` (`CL21A226MAQNNNE`, `22 uF 25 V 0805 X5R ±20%`) | `22 uF` | `17.16 uF` (@2.0 V) | **Finding:** `12-02` `gen.py` got `9.8 s` (`S3`) / `8.9 s` (`S11`) partly because `.model BAT54 d (is=2u)` injected `2 uA` reverse leakage across `D11` (matching `R24 = 1 MΩ`'s `3.7 uA`). With realistic `25 °C` `BAT54WS` leakage (`~100 nA`) and `SN74LVC1G14` `V_T+ ≈ 0.53 * VBAT`, X5R-derated `C29` (`17.16 uF`) trips at `12.70 s` (`S3`) / `12.64 s` (`S11`), vs `~16.6 s` at full `22 uF`, near the `14 s` upper bound. |
| `BUCK_OUT` + `+3V3` | Ideal `3.3 V` | `C27` (`22 uF 25 V 0805 X5R`), `C17` (`10 uF 25 V 0805 X5R`), `C1` (`4.7 uF 10 V 0402 X5R`), `16×100 nF` (`X7R`) | `38.3 uF` (`22 uF` buck out) | `~23.5–25.3 uF` (@3.32 V) | `C27` alone (`~14 uF` eff) satisfies `TLV62569` `10 uF` effective minimum. |

### 1.3 `S9` Reversed-Cell (`-4.2 V`) Hot-Plug While 5 V Present — `Q4` (`AO3401A`) SOA

**Critical modeling defect found in `12-02` `gen.py` + `scen2.py`:**
1. `gen.py` wired `Vcell` in series with a fixed `Rcell = 0.1 Ω` (no open-before-plug switch) and `scen2.py` held `Vcell = 0 V` from `t = 0` to `0.5 s` while `5 V` was on. That placed a `0 V / 0.1 Ω` dead short across `Q4` before `t = 0.5 s`, dragging `VBAT` down to **`2.30 V`** (`~7.9 A` steady pre-fault current!) before the `-4.2 V` step.
2. `gen.py` used `.tran 1m` (`1 ms` print grid), missing the sub-microsecond capacitive spike, and gave `Bin` unlimited current (`I_in > 10 A`), whereas `U10` (`BQ24075RGTR`) limits input current via `R11 = 3.09 kΩ 1%` (`I_LIM = 1550 / 3090 = 502 mA`).

**True `rev 3` physical transient (`Splug` open prior to `0.5 s`, `VBAT = +4.20–4.45 V`):**
- **Phase A (`0–5 us` capacitive dump):** `C25+C41+C102` (`~3.0 uF` eff) and `VSYS` (`~17 uF` eff) discharge across `Q4` (`V_SD ≈ 7–8.4 V`) into the `-4.2 V` cell.
  - With realistic `30 mm` JST GH lead + PCB trace inductance (`L_wire = 50 nH`, `R_cell = 0.10 Ω`): **`I_pk = 22.17 A`** at `0.50 us` (**under `AO3401A` `I_DM = 30 A`**, `26.1%` margin), `P_pk = 162.7 W`.
  - With an idealized zero-inductance short (`L_wire = 0`): `I_pk` spikes above `I_DM = 30 A` for `< 0.5 us` under idealized `level=1` SPICE saturation without `R_s/R_d` velocity saturation.
- **Phase B (`5 us – 1.08 ms` gate turn-off):** `Q16` pulls `BAT_SENSE` negative in `~10 us`, turning `Q15` off; `R101 = 470 kΩ` charges `Q4` `C_iss = 645 pF` (`τ = 303 us`), pinching off `Q4` by `1.075 ms` with total `E_pulse = 3.44 mJ` (and `VSYS` momentarily collapsing to `1.19 V`, harmlessly resetting `U14`/`U1`).
- **Single-Pulse Transient Thermal Rise (`ΔT_J`):**
  From `AO3401A` (`SOT-23`, `T_J,max = 150 °C`, `R_θJA = 125 °C/W`, single-pulse SOA Fig. 10/11): `Z_θJA(0.27 ms) = 1.5 °C/W` (scaling as `sqrt(t)` in 1D silicon diffusion).
  - For the `12-02` `10 A / 0.27 ms / 6 mJ` average pulse (`P_avg = 22.2 W`): `ΔT_J(avg) = 22.2 × 1.5 = 33.3 °C` (`T_J = 83.3 °C` at `50 °C` ambient, `< 150 °C` limit; even at `P_peak ≈ 44 W`, `ΔT_J = 66.0 °C` → `116.0 °C < 150 °C`).
  - For true `rev 3` (`L_wire = 50 nH`, `P_pk = 162.7 W` spike + `3.44 mJ` over `1.075 ms`): `ΔT_J = 24.4 °C` (`T_J = 74.4 °C` at `50 °C` ambient, `< 150 °C`).

### 1.4 Sharp LCD Soft-Start (`Q11–Q14`, `R51/C42`) vs `U17` `3.08 V` Reset Threshold (`S13`)

- **Netlist refdes correction:** The `1 ms` soft-start RC on `Q14` (`AO3401A`, `PANEL_GATE`) is **`R51` (`10 kΩ`, `PANEL_ON_N -> PANEL_GATE`) and `C42` (`100 nF`, `VBAT -> PANEL_GATE`)**, NOT `R49` (`100 kΩ` pulldown on `PANEL_SET`).
- **Switched load capacitance:** `C43` (`10 uF` on `PANEL_VIN`) + via `U16` (`TPS61222DCKR`) shutdown pass-through (`L4` `4.7 uH`, `0.29 Ω` DCR) `C44` (`10 uF`) + `C45` (`100 nF`) + `C46` (`1 uF`) on `PANEL_5V` = **`21.1 uF` nominal** (`~14.5 uF` X5R-derated). Once `PANEL_VIN > 1.8 V`, `U16` boosts `PANEL_5V` to `5.0 V`, drawing up to `~350 mA` input current.
- **ODE transient droop on `VBAT` (with `Q4` `R_on = 60 mΩ` + `R_cell`):**
  - `V_cell = 3.30 V` (`R_cell = 0.15 Ω`): `I_pk = 571.1 mA`, droop `116.2 mV` → `V_min = 3.184 V` (`+104 mV` above `3.08 V` typ, `+34 mV` above `3.15 V` max).
  - **`V_cell = 3.20 V` low cell:**
    - Fresh low-ESR cell (`R_cell = 0.10 Ω`): `I_pk = 570.2 mA`, droop `89.0 mV` → `V_min = 3.111 V` (`+31 mV` above `3.08 V`).
    - **Aged/cold cell corner (`R_cell = 0.25 Ω`):** `I_pk = 534.0 mA`, droop **`159.1 mV` → `V_min = 3.041 V` (`< 3.08 V` for `62.8 us`)**, exceeding `TPS3839` glitch immunity (`~20–50 us` at `40 mV` overdrive) and potentially tripping `U17` (`PANEL_CLR_N`) off immediately!
    - **Mitigation note (non-breaking):** Increasing `R51` from `10 kΩ` (`1 ms`) to `47 kΩ` (`4.7 ms`, still `< 10 ms` `PANEL_DISP` RC `R53/C47`) keeps `V_min > 3.08 V` even at `3.20 V / 0.25 Ω`.

### 1.5 Pierce Oscillators `Y1` (`12 MHz`) and `Y2` (`32.768 kHz`) (`S14`)

- **`Y1` (`12 MHz ABM8-272-T3`, `C_L = 10 pF`, `ESR <= 50 Ω`, `C_0 ≈ 2.5 pF`, `P_D,max = 200 uW`):**
  - External passives: `C18 = 15 pF` (`XIN`), `C19 = 15 pF` (`XTAL_OUT`), `R2 = 1 kΩ` (`XOUT`–`XTAL_OUT`).
  - With RP2350B pin + short trace stray (`C_stray ≈ 3.5–5.0 pF` per pin): `C_L,eff = ((15 + C_stray)/2) = 9.25–10.0 pF` (`-7.5%` to `0%` vs `10 pF` spec, pulling `< +25 ppm`, negligible vs USB `±2500 ppm`).
  - `R2 = 1 kΩ` forms an `8.6 MHz` RC damper with `C19` between `XOUT` and `XTAL_OUT` (not directly in series with `Y1`), holding `P_D = 15.89 uW` (`<< 200 uW` max, `92%` margin) while small-signal nodal analysis at `RP2350` `gm = 10 mS` (`4 mS` wc) yields `|-R| = 1481.8 Ω` (`568.6 Ω` wc; `|-R|/ESR = 29.64` nom, `11.37` wc).
- **`Y2` (`32.768 kHz Q13FC13500004`, `C_L = 12.5 pF`, `ESR <= 70 kΩ`, `C_0 ≈ 1.0 pF`, `P_D,max = 1.0 uW`):**
  - `C33 = 22 pF` is placed on `RTC_OSCI` (`U5.1`); `RTC_OSCO` (`U5.2`) has no external pad, relying on `BM8563EMA`'s integrated internal `OSCO` capacitor (`~20–25 pF` per PCF8563/BM8563 datasheet).
  - With `C_OSCO,int = 22 pF` + `2.5 pF` stray: `C_L,eff = (24.5 × 24.5) / 49 = 12.25 pF` (`-2%` vs `12.5 pF`). With `gm ≈ 15 uS`: `|-R| = 454.9 kΩ` (`|-R|/ESR = 6.50 >= 5`), `P_D = 0.094 uW << 1.0 uW`.
  - **Risk flag:** Because `C_L,eff < min(C_OSCI, C_OSCO)`, if `BM8563EMA` silicon has lower internal `OSCO` capacitance (`e.g. 15 pF` → `C_L,eff = 10.3 pF`, `~+45 ppm` fast), `C33` alone cannot compensate below `C_OSCO`. Confirm via `TP17 CLKOUT` trim check on first article (`calc_board.py` line 408).

### 1.6 `VBAT_SENSE` Isolated Divider (`Q9/Q10`, `R26/R27 = 1 MΩ/1 MΩ`, `C30 = 100 nF`) (`S15`)

- `Q9` (`AO3401A`) + `Q10` (`BSS138`) isolates `GPIO41/ADC1` (`U1.52`) when `+3V3` is off and turns ON (`R_DS(on)(Q9) ≈ 70 mΩ`) when `+3V3` is `3.32 V`.
- `R26 = 1 MΩ`, `R27 = 1 MΩ` (`R_th = 500 kΩ`, gain `0.500`, `V_sense = 2.10 V` at `VBAT = 4.2 V`).
- Against `RP2350B` 12-bit SAR ADC (`C_sample ≈ 5 pF`, `1 LSB = 0.810 mV` at `V_REF = 3.318 V`, `C30_eff = 92.66 nF` X7R-derated):
  - **Single-sample charge sharing:** `ΔV = V_sense * C_sample / (C30_eff + C_sample) = 0.113 mV` (`0.14 LSB <= 0.5 LSB`). Without `C30`, `R_th * C_sample = 2.5 us >> 200 ns` acquisition time and charge sharing produces `> 1.0 V` (`> 1200 LSB`) error.
  - **Firmware constraints:**
    1. **Settling time:** `τ = 500 kΩ × 92.66 nF = 46.33 ms`; reaching `0.5 LSB` (`0.012%`) after `+3V3` rises requires **`9 τ = 417 ms`** (`50 ms / 450 ms` nominal).
    2. **Max sample rate:** Continuous sampling steals `f_s * C_sample * V_sense`; keeping DC droop `<= 0.5 LSB` (`0.405 mV`) requires **`f_s <= 77.1 Hz`** (`0.0648 LSB` at `10 Hz`).
    3. **Erratum E9:** Because `VBAT_SENSE = 1.5–2.1 V` sits inside the A2 E9 latch plateau, firmware must disable the GPIO41 digital input buffer (`IE=0`) before sampling.

### 1.7 `U14` 3.3 V Buck (`TLV62569DBVR`) & `RP2350B` `VREG_AVDD` PSRR (`S16`)

- **`U14` (`TLV62569DBVR`, `f_sw = 1.5 MHz`, `V_FB = 0.600 V`):**
  - Output target: `V_out = 0.600 * (1 + 453k / 100k) = 3.318 V` (`+0.55%` vs `3.300 V`; 1% resistor + 1.5% `V_FB` worst-case window `3.21–3.43 V`, well inside RP2350 `3.0–3.6 V` USB/IOVDD range). Note `calc_board.py` line 320 rounds `3.318 V` to `3.32 V`.
  - LC filter (`L3 = 2.2 uH`, `DCR = 85 mΩ`, `C_eff = 24.43 uF` X5R-derated): `f_LC = 21.71 kHz` (`22.88 kHz` `C27` nom, `17.34 kHz` `38.3 uF` total nom), `ΔI_L = 0.338 A_pp` at `5 V`, PWM ripple `3.86 mV_pp`, DCS-Control outer-loop phase margin `76.5°`.
- **`RP2350B` `VREG_AVDD` (`R1 = 33 Ω`, `C3 = 4.7 uF`, `C106 = 100 nF`):**
  - Corner `f_c = 1.01 kHz` nominal (`2.02 kHz` with `C3` X5R-derated to `~2.3 uF`).
  - Including 0402 parasitics (`ESR ≈ 15–30 mΩ`, `ESL ≈ 0.45–0.50 nH`), `|H(jω)|` reaches **`-54.29 dB` at `1.0 MHz`, `-58.01 dB` at `1.5 MHz` (U14 `f_sw`), and `-64.61 dB` at `3.0 MHz`** (where `C106` extends bypass past `C3`'s `4.7 MHz` self-resonance).

---

## 2. Paired Negative Controls & CI Verification (`H-SIM-1` / Seam `S2`)

[`rev3_decks.py`](rev3_decks.py) implements two layers:
- **Layer 1 (Always-run):** Parses [`calc-board.net`](../calc-board.net) directly, verifies netlist parity across all 7 subsystems, generates netlist-synced `ngspice` `.cir` decks (`S1–S16`), solves closed-form & ODE physics, and emits Seam `S2` `SimVerdict.json`.
- **Layer 2 (`--run-ngspice`):** Invokes `ngspice -b` on the generated `.cir` decks whenever `ngspice` is installed on `PATH`.

Five paired negative controls (`--inject-fault <id>`, verified in [`test_rev3_decks.py`](test_rev3_decks.py) and [`docs/evals/calc-board-spice-sim.json`](../../../docs/evals/calc-board-spice-sim.json)) prove the harness rejects real electrical defects without false passes:
1. `s9_undersized_fet_soa` — replaces `Q4` with undersized PFET (`BSS84_UNDERSIZED`, `I_DM = 0.52 A`, `R_θJA = 350 °C/W`) → fails `S9` `I_DM` and `ΔT_J > 150 °C` (and `S13`).
2. `lcd_fast_turnon_uvp_trip` — bypasses Sharp soft-start (`R51 = 100 Ω`, `C42 = 1 nF`) → fails `S13` (`VBAT` crashes `< 2.65 V << 3.08 V`).
3. `crystal_excess_esr_stall` — injects `Y1` `ESR = 500 Ω` / `Y2` `ESR = 300 kΩ` → fails `S14` (`|-R|/ESR < 3`).
4. `buck_wrong_fb_divider` — sets `R15 = 100 kΩ` (`V_out = 1.20 V`) → fails `S16` (`V_out` outside `[3.15, 3.45] V`).
5. `adc_missing_c30_cap` — removes `C30` (`VBAT_SENSE` node cap drops to `5 pF` stray) → fails `S15` (`> 1000 LSB` charge-sharing error).
