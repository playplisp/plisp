#!/usr/bin/env python3
"""Netlist-synced rev 3 pre-layout SPICE deck generator, physics verifier, and Seam S2 SimVerdict emitter (H-SIM-1).

Layer 1 (always runs, stdlib only):
  1. Parses hw/calc-board/calc-board.net directly (no stale hardcoded design values).
  2. Verifies component/pin parity across all 7 rev 3 analog/power/clock subsystems.
  3. Generates netlist-synced ngspice .cir decks for S1..S16.
  4. Runs closed-form + time-domain ODE physics verification and emits Seam S2 SimVerdict.json.

Layer 2 (--run-ngspice / auto-detect):
  Executes generated .cir decks with `ngspice -b` when ngspice is available and cross-checks
  waveform bounds.

Paired negative controls (--inject-fault <id>):
  Mutates the parsed netlist / device specs before evaluation so both `must_pass` and
  fault-injected `must_fail` checks execute end-to-end through the exact same pipeline.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
import shutil
import subprocess
import sys
import tempfile
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

HERE = Path(__file__).resolve().parent
DEFAULT_NETLIST = HERE.parent / "calc-board.net"
SCHEMA_VERSION = "calc-board.sim-verdict.v1"

FAULT_IDS = (
    "s9_undersized_fet_soa",
    "lcd_fast_turnon_uvp_trip",
    "crystal_excess_esr_stall",
    "buck_wrong_fb_divider",
    "adc_missing_c30_cap",
)


@dataclass
class Component:
    ref: str
    value: str
    footprint: str
    lcsc: str = ""
    mpn: str = ""
    dnp: bool = False
    pins: dict[str, str] = field(default_factory=dict)


@dataclass
class Netlist:
    path: Path
    sha256: str
    components: dict[str, Component]
    nets: dict[str, list[tuple[str, str]]]
    pin_nets: dict[tuple[str, str], str]
    meta: dict[str, Any] = field(default_factory=dict)


@dataclass
class FetSpec:
    name: str
    polarity: str  # "P" or "N"
    vto: float
    kp: float
    rds_on_nom: float
    i_dm: float
    v_ds_max: float
    t_j_max: float
    r_thja: float
    z_thja_270us: float
    c_iss: float


FET_CATALOG: dict[str, FetSpec] = {
    "AO3401A": FetSpec(
        name="AO3401A",
        polarity="P",
        vto=-0.9,
        kp=8.0,
        rds_on_nom=0.060,
        i_dm=30.0,
        v_ds_max=30.0,
        t_j_max=150.0,
        r_thja=125.0,
        z_thja_270us=1.50,
        c_iss=645e-12,
    ),
    "BSS138": FetSpec(
        name="BSS138",
        polarity="N",
        vto=1.2,
        kp=0.3,
        rds_on_nom=3.5,
        i_dm=0.88,
        v_ds_max=50.0,
        t_j_max=150.0,
        r_thja=350.0,
        z_thja_270us=6.0,
        c_iss=27e-12,
    ),
    "SI2302": FetSpec(
        name="SI2302",
        polarity="N",
        vto=0.8,
        kp=8.0,
        rds_on_nom=0.065,
        i_dm=10.0,
        v_ds_max=20.0,
        t_j_max=150.0,
        r_thja=125.0,
        z_thja_270us=2.0,
        c_iss=300e-12,
    ),
    "BSS84_UNDERSIZED": FetSpec(
        name="BSS84_UNDERSIZED",
        polarity="P",
        vto=-1.5,
        kp=0.15,
        rds_on_nom=8.0,
        i_dm=0.52,
        v_ds_max=50.0,
        t_j_max=150.0,
        r_thja=350.0,
        z_thja_270us=12.0,
        c_iss=45e-12,
    ),
}


def _parse_sexpr(text: str) -> list[Any]:
    """Parse a KiCad S-expression netlist cleanly without regex boundary issues."""
    tokens: list[tuple[str, str] | str] = []
    i = 0
    n = len(text)
    while i < n:
        c = text[i]
        if c in " \t\r\n":
            i += 1
        elif c in "()":
            tokens.append(c)
            i += 1
        elif c == '"':
            j = i + 1
            buf: list[str] = []
            while j < n:
                ch = text[j]
                if ch == "\\" and j + 1 < n:
                    buf.append(text[j + 1])
                    j += 2
                elif ch == '"':
                    break
                else:
                    buf.append(ch)
                    j += 1
            tokens.append(("str", "".join(buf)))
            i = j + 1
        else:
            j = i
            while j < n and text[j] not in " \t\r\n()":
                j += 1
            tokens.append(("sym", text[i:j]))
            i = j

    stack: list[list[Any]] = [[]]
    for tok in tokens:
        if tok == "(":
            lst: list[Any] = []
            stack[-1].append(lst)
            stack.append(lst)
        elif tok == ")":
            if len(stack) > 1:
                stack.pop()
        else:
            stack[-1].append(tok[1])
    return stack[0][0]


def _find_child(node: list[Any], tag: str) -> list[Any] | None:
    for item in node:
        if isinstance(item, list) and item and item[0] == tag:
            return item
    return None


def parse_netlist(path: Path = DEFAULT_NETLIST) -> Netlist:
    """Parse a KiCad .net S-expression file into components and nets."""
    raw = path.read_bytes()
    sha256 = hashlib.sha256(raw).hexdigest()
    tree = _parse_sexpr(raw.decode("utf-8"))

    components: dict[str, Component] = {}
    comps_node = _find_child(tree, "components")
    if comps_node is None:
        raise ValueError(f"{path}: missing (components ...) block")

    for entry in comps_node[1:]:
        if not (isinstance(entry, list) and entry and entry[0] == "comp"):
            continue
        ref_n = _find_child(entry, "ref")
        val_n = _find_child(entry, "value")
        fp_n = _find_child(entry, "footprint")
        if not ref_n or len(ref_n) < 2:
            continue
        ref = str(ref_n[1])
        value = str(val_n[1]) if val_n and len(val_n) > 1 else ""
        footprint = str(fp_n[1]) if fp_n and len(fp_n) > 1 else ""
        lcsc = ""
        mpn = ""
        dnp = False
        fields_n = _find_child(entry, "fields")
        if fields_n:
            for fld in fields_n[1:]:
                if not (isinstance(fld, list) and fld and fld[0] == "field"):
                    continue
                name_n = _find_child(fld, "name")
                fname = str(name_n[1]) if name_n and len(name_n) > 1 else ""
                fval = str(fld[2]) if len(fld) > 2 else ""
                if fname == "LCSC":
                    lcsc = fval
                elif fname == "MPN":
                    mpn = fval
                elif fname == "DNP" and fval.lower() in ("yes", "true", "1"):
                    dnp = True
        components[ref] = Component(ref=ref, value=value, footprint=footprint, lcsc=lcsc, mpn=mpn, dnp=dnp)

    nets: dict[str, list[tuple[str, str]]] = {}
    pin_nets: dict[tuple[str, str], str] = {}
    nets_node = _find_child(tree, "nets")
    if nets_node is None:
        raise ValueError(f"{path}: missing (nets ...) block")

    for entry in nets_node[1:]:
        if not (isinstance(entry, list) and entry and entry[0] == "net"):
            continue
        name_n = _find_child(entry, "name")
        if not name_n or len(name_n) < 2:
            continue
        net_name = str(name_n[1])
        nodes: list[tuple[str, str]] = []
        for sub in entry[1:]:
            if isinstance(sub, list) and sub and sub[0] == "node":
                r_n = _find_child(sub, "ref")
                p_n = _find_child(sub, "pin")
                if r_n and p_n and len(r_n) > 1 and len(p_n) > 1:
                    ref, pin = str(r_n[1]), str(p_n[1])
                    nodes.append((ref, pin))
                    pin_nets[(ref, pin)] = net_name
                    if ref in components:
                        components[ref].pins[pin] = net_name
        nets[net_name] = nodes

    return Netlist(path=path, sha256=sha256, components=components, nets=nets, pin_nets=pin_nets)


_SI_PREFIXES = {
    "p": 1e-12,
    "n": 1e-9,
    "u": 1e-6,
    "µ": 1e-6,
    "m": 1e-3,
    "k": 1e3,
    "K": 1e3,
    "M": 1e6,
    "Meg": 1e6,
    "G": 1e9,
}


def parse_si_value(text: str, unit_hint: str = "") -> float:
    """Parse engineering value strings like '453k 1%', '100nF', '0R 0805', '2.2uH ...'."""
    head = text.strip().split()[0]
    m = re.match(r"^([0-9]+(?:\.[0-9]+)?)\s*(Meg|[pnuµmkKMG])?(?:[RrFfHhΩ]|ohm)?$", head)
    if m:
        num = float(m.group(1))
        pfx = m.group(2)
        return num * (_SI_PREFIXES[pfx] if pfx else 1.0)
    # Handle European R/k notation like 4R7 or 0R05
    m_eur = re.match(r"^(\d+)([RrKkMm])(\d+)$", head)
    if m_eur:
        whole, sep, frac = m_eur.groups()
        val = float(f"{whole}.{frac}")
        mult = {"R": 1.0, "r": 1.0, "K": 1e3, "k": 1e3, "M": 1e6, "m": 1e-3}[sep]
        return val * mult
    raise ValueError(f"Cannot parse passive value {text!r} ({unit_hint})")


def fmt_spice(val: float) -> str:
    """Format a float cleanly for ngspice; strictly uses 'Meg' for 1e6 (never '1M')."""
    if val == 0:
        return "0"
    av = abs(val)
    for scale, sfx in ((1e9, "G"), (1e6, "Meg"), (1e3, "k"), (1.0, ""), (1e-3, "m"), (1e-6, "u"), (1e-9, "n"), (1e-12, "p")):
        if av >= scale * 0.999:
            scaled = val / scale
            if abs(scaled - round(scaled)) < 1e-6:
                return f"{int(round(scaled))}{sfx}"
            return f"{scaled:.4g}{sfx}"
    return f"{val:.4e}"


def comp_value(nl: Netlist, ref: str) -> float:
    if ref not in nl.components:
        raise KeyError(f"Missing component {ref} in netlist")
    c = nl.components[ref]
    if c.dnp:
        return 0.0
    val = parse_si_value(c.value, ref)
    if ref.startswith("R") and val == 0.0:
        return 0.03  # realistic 0402/0805 0R jumper resistance (~20-50 mOhm)
    return val


def net_caps(nl: Netlist, net: str, other: str = "GND") -> list[tuple[str, float, Component]]:
    """Return all non-DNP capacitors connected between `net` and `other`."""
    out: list[tuple[str, float, Component]] = []
    for ref, c in sorted(nl.components.items()):
        if not ref.startswith("C") or c.dnp:
            continue
        p1 = c.pins.get("1")
        p2 = c.pins.get("2")
        if {p1, p2} == {net, other}:
            out.append((ref, parse_si_value(c.value, ref), c))
    return out


def x5r_derate_factor(c: Component, v_bias: float) -> float:
    """Conservative Samsung/Murata MLCC DC-bias capacitance retention multiplier."""
    desc = c.value.upper()
    mpn = c.mpn.upper()
    if "15PF" in desc or "22PF" in desc or "CG" in mpn:
        return 1.00  # C0G / NP0 has negligible DC-bias drop
    if "CL05B104" in mpn or "100NF" in desc:
        return max(0.75, 1.0 - 0.035 * v_bias)  # 0402 16V X7R
    if "CL05A225MQ" in mpn:
        # 2.2 uF 6.3 V 0402 X5R loses ~55-68% at 3.0 V
        return max(0.30, 1.0 - 0.20 * v_bias)
    if "CL05A475MP" in mpn:
        # 4.7 uF 10 V 0402 X5R loses ~50% at 3.3 V
        return max(0.35, 1.0 - 0.15 * v_bias)
    if "CL05A105KA" in mpn:
        # 1 uF 25 V 0402 X5R
        return max(0.55, 1.0 - 0.07 * v_bias)
    if "CL21A226" in mpn:
        # 22 uF 25 V 0805 X5R
        return max(0.45, 1.0 - 0.11 * v_bias)
    if "CL21A106" in mpn or "CL21A475" in mpn:
        # 10 uF / 4.7 uF 25 V 0805 X5R
        return max(0.42, 1.0 - 0.10 * v_bias)
    return 0.70


def effective_rail_cap(nl: Netlist, net: str, v_bias: float, other: str = "GND") -> tuple[float, float, list[str]]:
    """Return (c_nominal_F, c_effective_F, ref_list) for capacitors between `net` and `other`."""
    caps = net_caps(nl, net, other)
    c_nom = sum(val for _, val, _ in caps)
    c_eff = sum(val * x5r_derate_factor(c, v_bias) for _, val, c in caps)
    return c_nom, c_eff, [ref for ref, _, _ in caps]


def inject_fault(nl: Netlist, fault_id: str) -> None:
    """Apply a concrete hardware fault directly to the parsed Netlist / metadata."""
    if fault_id not in FAULT_IDS:
        raise ValueError(f"Unknown fault_id {fault_id!r}; expected one of {FAULT_IDS}")
    nl.meta["injected_fault"] = fault_id
    if fault_id == "s9_undersized_fet_soa":
        nl.components["Q4"].value = "BSS84_UNDERSIZED"
        nl.components["Q4"].mpn = "BSS84_UNDERSIZED"
    elif fault_id == "lcd_fast_turnon_uvp_trip":
        nl.components["R51"].value = "100"
        nl.components["C42"].value = "1nF"
    elif fault_id == "crystal_excess_esr_stall":
        nl.meta["y1_esr_override"] = 500.0
        nl.meta["y2_esr_override"] = 300e3
    elif fault_id == "buck_wrong_fb_divider":
        nl.components["R15"].value = "100k 1%"
    elif fault_id == "adc_missing_c30_cap":
        c30 = nl.components["C30"]
        c30.dnp = True
        c30.value = "0pF DNP"


def verify_rev3_netlist_parity(nl: Netlist) -> list[str]:
    """Assert required rev 3 components and exact net connections exist in `calc-board.net`."""
    errs: list[str] = []
    required_pins: dict[str, dict[str, str]] = {
        "J1": {"A4": "VBUS_J", "A9": "VBUS_J", "B4": "VBUS_J", "B9": "VBUS_J"},
        "D32": {"1": "VBUS_J", "2": "GND"},
        "R132": {"1": "VBUS_J", "2": "VBUS"},
        "C40": {"1": "VBUS", "2": "GND"},
        "Q1": {"1": "VBUS_G", "2": "VBUS", "3": "VBUS_SW"},
        "Q2": {"1": "HOST_OFF_N", "2": "VBUS", "3": "VBUS_G"},
        "Q3": {"1": "HOST_HOLD", "2": "GND", "3": "HOST_OFF_N"},
        "D6": {"1": "V5IN", "2": "VBUS_SW"},
        "D7": {"1": "V5IN", "2": "CRADLE_5V"},
        "Q8": {"1": "HOST_N", "2": "USB_5V_EN", "3": "HOST_ACT"},
        "D13": {"1": "HOST_HOLD", "2": "HOST_ACT"},
        "U10": {"13": "V5IN", "10": "VSYS", "11": "VSYS", "2": "VBAT", "3": "VBAT", "15": "SYSOFF", "7": "PGOOD_N"},
        "Q4": {"1": "BAT_GATE", "2": "VBAT", "3": "BAT_PLUS"},
        "Q15": {"1": "BAT_SENSE", "2": "GND", "3": "BAT_GATE"},
        "Q16": {"1": "GND", "2": "BAT_REV", "3": "BAT_SENSE"},
        "R101": {"1": "VBAT", "2": "BAT_GATE"},
        "R102": {"1": "BAT_PLUS", "2": "BAT_REV"},
        "R103": {"1": "VSYS", "2": "BAT_SENSE"},
        "Q5": {"1": "PWR_LATCH", "2": "GND", "3": "SYSOFF"},
        "Q6": {"1": "PWR_KEY", "2": "VBAT", "3": "C_TAP"},
        "Q7": {"1": "PGOOD_N", "2": "VSYS", "3": "V5_ON"},
        "U11": {"2": "RST_RC", "3": "GND", "4": "RST_N", "5": "VBAT"},
        "D12": {"1": "RST_N", "2": "RUN"},
        "U14": {"1": "VSYS", "2": "GND", "3": "BUCK_SW", "4": "VSYS", "5": "BUCK_FB"},
        "L3": {"1": "BUCK_SW", "2": "BUCK_OUT"},
        "R15": {"1": "BUCK_OUT", "2": "BUCK_FB"},
        "R16": {"1": "BUCK_FB", "2": "GND"},
        "JP1": {"1": "BUCK_OUT", "2": "+3V3"},
        "R1": {"1": "+3V3", "2": "VREG_AVDD"},
        "U17": {"1": "GND", "2": "PANEL_UV_N", "3": "VBAT"},
        "U18": {"1": "PANEL_CLK", "3": "PANEL_ON_N", "5": "PANEL_ON", "6": "PANEL_CLR_N", "8": "VBAT"},
        "Q14": {"1": "PANEL_GATE", "2": "VBAT", "3": "PANEL_VIN"},
        "R51": {"1": "PANEL_ON_N", "2": "PANEL_GATE"},
        "C42": {"1": "VBAT", "2": "PANEL_GATE"},
        "U16": {"1": "PANEL_VIN", "2": "PANEL_5V", "4": "PANEL_5V", "5": "PANEL_LX", "6": "PANEL_VIN"},
        "L4": {"1": "PANEL_VIN", "2": "PANEL_LX"},
        "Y1": {"1": "XIN", "2": "GND", "3": "XTAL_OUT", "4": "GND"},
        "R2": {"1": "XOUT", "2": "XTAL_OUT"},
        "C18": {"1": "XIN", "2": "GND"},
        "C19": {"1": "XTAL_OUT", "2": "GND"},
        "Y2": {"1": "RTC_OSCI", "2": "RTC_OSCO"},
        "C33": {"1": "RTC_OSCI", "2": "GND"},
        "U5": {"1": "RTC_OSCI", "2": "RTC_OSCO", "8": "RTC_VDD"},
        "Q9": {"1": "VSENSE_G", "2": "VBAT", "3": "VSENSE_TOP"},
        "Q10": {"1": "+3V3", "2": "GND", "3": "VSENSE_G"},
        "R25": {"1": "VBAT", "2": "VSENSE_G"},
        "R26": {"1": "VSENSE_TOP", "2": "VBAT_SENSE"},
        "R27": {"1": "VBAT_SENSE", "2": "GND"},
    }
    for ref, want_pins in required_pins.items():
        if ref not in nl.components:
            errs.append(f"Missing component {ref}")
            continue
        comp = nl.components[ref]
        for pin, want_net in want_pins.items():
            got = comp.pins.get(pin)
            if got != want_net:
                errs.append(f"{ref}.{pin}: net={got!r}, expected {want_net!r}")

    # Verify non-DNP capacitors exist on key rails
    for ref, n1, n2 in (
        ("C3", "VREG_AVDD", "GND"),
        ("C106", "VREG_AVDD", "GND"),
        ("C27", "BUCK_OUT", "GND"),
        ("C28", "PWR_LATCH", "GND"),
        ("C29", "RST_RC", "GND"),
        ("C30", "VBAT_SENSE", "GND"),
        ("C36", "HOST_HOLD", "GND"),
        ("C43", "PANEL_VIN", "GND"),
        ("C44", "PANEL_5V", "GND"),
        ("C102", "VBAT", "GND"),
    ):
        c = nl.components.get(ref)
        if c is None:
            errs.append(f"Missing capacitor {ref}")
        elif c.dnp:
            errs.append(f"Critical capacitor {ref} is marked DNP")
        elif {c.pins.get("1"), c.pins.get("2")} != {n1, n2}:
            errs.append(f"{ref} pins={c.pins}, expected {{{n1}, {n2}}}")
    return errs


def _fet_spec(nl: Netlist, ref: str) -> FetSpec:
    val = nl.components[ref].value.strip()
    if val in FET_CATALOG:
        return FET_CATALOG[val]
    raise KeyError(f"Unsupported FET model {val!r} on {ref}")


def _fet_current(spec: FetSpec, vgs: float, vds: float) -> float:
    """Level-1 MOSFET channel current (magnitude from D->S for NFET, S->D for PFET)."""
    if spec.polarity == "P":
        vsg = -vgs
        vsd = -vds
        vtp = -spec.vto
        if vsg <= vtp or vsd <= 0.0:
            return 0.0
        vov = vsg - vtp
        if vsd < vov:
            return spec.kp * (vov * vsd - 0.5 * vsd * vsd) * (1.0 + 0.01 * vsd)
        return 0.5 * spec.kp * vov * vov * (1.0 + 0.01 * vsd)
    if vgs <= spec.vto or vds <= 0.0:
        return 0.0
    vov = vgs - spec.vto
    if vds < vov:
        return spec.kp * (vov * vds - 0.5 * vds * vds) * (1.0 + 0.01 * vds)
    return 0.5 * spec.kp * vov * vov * (1.0 + 0.01 * vds)


# ---------------------------------------------------------------------------
# Layer 1 Physics & ODE Models (all parameters extracted from Netlist `nl`)
# ---------------------------------------------------------------------------


def _buck_vout(nl: Netlist) -> float:
    r15 = comp_value(nl, "R15")
    r16 = comp_value(nl, "R16")
    return 0.600 * (1.0 + r15 / r16)


def _sim_power_latch_scenario(
    nl: Netlist,
    *,
    v_cell: float,
    t_end: float,
    v5_fn: Any,
    key_fn: Any,
    hold_fn: Any,
    cell_open: bool = False,
    derated: bool = True,
) -> dict[str, Any]:
    """Quasi-static rail + dynamic RC ODE solver for rev 3 power latch & 10 s reset (S1..S8, S10, S11)."""
    r_cell = 1e9 if cell_open else 0.10
    q1_spec = _fet_spec(nl, "Q1")
    q4_spec = _fet_spec(nl, "Q4")
    r7 = comp_value(nl, "R7")
    r8 = comp_value(nl, "R8")
    r17 = comp_value(nl, "R17")
    r18 = comp_value(nl, "R18")
    r19 = comp_value(nl, "R19")
    r21 = comp_value(nl, "R21")
    r22 = comp_value(nl, "R22")
    r23 = comp_value(nl, "R23")
    r24 = comp_value(nl, "R24")
    r101 = comp_value(nl, "R101")
    r102 = comp_value(nl, "R102")
    r103 = comp_value(nl, "R103")
    r132 = comp_value(nl, "R132")
    r11 = comp_value(nl, "R11")
    r12 = comp_value(nl, "R12")
    i_ilim = 1550.0 / r11  # BQ24075 ILIM
    i_chg_set = 890.0 / r12  # BQ24075 ISET (~250 mA)
    v_buck_target = _buck_vout(nl)

    _, c28_eff, _ = effective_rail_cap(nl, "PWR_LATCH", 3.0)
    c_latch = c28_eff if derated else comp_value(nl, "C28")
    _, c29_eff, _ = effective_rail_cap(nl, "RST_RC", 2.0)
    c_rst = c29_eff if derated else comp_value(nl, "C29")

    v_latch = 0.0
    v_rst = 0.0
    dt = 5e-4

    v3_max = 0.0
    v3_end = 0.0
    sysoff_min = 5.0
    icell_peak = 0.0
    icell_end = 0.0
    saw_v3_high = False
    t_v3_off_after_release = None
    t_run_low = None
    q4_vds_max = 0.0

    steps = int(t_end / dt) + 1
    for k in range(steps):
        t = k * dt
        v5 = v5_fn(t)
        key_down = key_fn(t)

        # VBUS -> Q1 -> D6 -> V5IN (with R132 jumper)
        v_bus = max(0.0, v5 - 0.01 * r132)
        v_vg = v_bus * (r8 / (r7 + r8))
        q1_on = (v_bus - v_vg) > (-q1_spec.vto)
        v_v5in = max(0.0, v_bus - 0.35 - 0.05) if (q1_on and v_bus > 0.5) else 0.0
        pgood_on = v_v5in > 4.35

        # Reverse-polarity detector (Q16, Q15, Q4)
        # When cell < -1.2 V, Q16 turns on -> BAT_SENSE < 0 -> Q15 off -> Q4 off
        if not cell_open and v_cell < -1.2:
            q16_on = True
            q15_on = False
            q4_on = False
            v_vbat = v_v5in - 0.25 if pgood_on else max(-0.3, v_cell * 0.07)
            v_bat_plus = v_cell
            i_cell = (v_cell - (v_v5in - 0.25 if pgood_on else 0.0)) / (r102 + r103)
        else:
            q16_on = False
            # R103 from VSYS or Q16 body diode turns Q15 on when positive cell or 5V
            q15_on = (not cell_open and v_cell > 1.8) or pgood_on
            q4_on = q15_on and ((v_cell if not cell_open else v_v5in) > (-q4_spec.vto))
            if cell_open:
                v_vbat = max(0.0, min(4.2, v_v5in - 0.25)) if pgood_on else 0.0
                v_bat_plus = v_vbat
                i_cell = 0.0
            else:
                v_bat_plus = v_cell
                if pgood_on:
                    v_vbat = max(v_cell, min(4.2, v_v5in - 0.25))
                    i_cell = min(i_chg_set, i_ilim) if v_cell < 4.18 else 0.0
                else:
                    v_vbat = v_cell - 0.003
                    i_cell = 0.0

        # SYSOFF (Q5 SI2302, Vth=0.8 V)
        q5_on = v_latch > 0.85
        v_sysoff = 0.05 if q5_on else v_vbat
        if pgood_on:
            v_vsys = max(0.0, v_v5in - 0.15)
        elif q5_on:
            v_vsys = max(0.0, v_vbat - 0.03)
        else:
            v_vsys = 0.0

        # Buck U14 (TLV62569 UVLO ~ 2.15 V rising / 2.05 V falling; dropout 100% duty)
        if v_vsys > 2.20:
            v3 = min(v_buck_target, v_vsys - 0.01)
        else:
            v3 = 0.0

        v_hold = hold_fn(t, v3)

        # C tap (Q6 AO3401A)
        v_pwr_key = 0.05 if key_down else v_vbat
        q6_on = (v_vbat - v_pwr_key) > 0.9 and v_vbat > 1.0
        v_ctap = v_vbat - 0.05 if q6_on else 0.0

        # Latch node charging/discharging
        i_hold = max(0.0, (v_hold - 0.28 - v_latch) / r18)
        i_c_tap = max(0.0, (v_ctap - 0.28 - v_latch) / r22)
        i_5v_on = max(0.0, (v_vsys - 0.28 - v_latch) / r23) if pgood_on else 0.0
        i_bleed = v_latch / r19
        v_latch = max(0.0, min(5.0, v_latch + ((i_hold + i_c_tap + i_5v_on - i_bleed) / c_latch) * dt))

        # 10 s reset RC (D11 fast-discharges when C released; BAT54WS 25C leakage ~100 nA vs gen.py IS=2 uA)
        if v_ctap > v_rst:
            i_rst = (v_ctap - v_rst) / r24 + 100e-9
        else:
            i_rst = -max(0.0, (v_rst - v_ctap - 0.25) / 50.0)
        v_rst = max(0.0, v_rst + (i_rst / c_rst) * dt)

        # U11 SN74LVC1G14 (typ V_T+ ~ 0.53 * VBAT per SCES218, active above 1.65 V) -> D12 -> RUN
        run_low = v_vbat > 1.65 and v_rst > 0.53 * v_vbat and v3 > 1.0
        if run_low and t_run_low is None:
            t_run_low = t

        v3_max = max(v3_max, v3)
        v3_end = v3
        sysoff_min = min(sysoff_min, v_sysoff)
        icell_peak = max(icell_peak, abs(i_cell))
        icell_end = i_cell
        q4_vds_max = max(q4_vds_max, abs(v_vbat - v_bat_plus))
        if v3 > 2.5:
            saw_v3_high = True
        elif saw_v3_high and v3 < 1.0 and t_v3_off_after_release is None:
            t_v3_off_after_release = t

    return {
        "v3_max_V": round(v3_max, 3),
        "v3_end_V": round(v3_end, 3),
        "sysoff_min_V": round(sysoff_min, 3),
        "icell_peak_mA": round(icell_peak * 1e3, 3),
        "icell_end_mA": round(icell_end * 1e3, 3),
        "q4_vds_max_V": round(q4_vds_max, 3),
        "t_v3_off_s": round(t_v3_off_after_release, 4) if t_v3_off_after_release is not None else None,
        "t_run_low_s": round(t_run_low, 3) if t_run_low is not None else None,
        "c_latch_eff_uF": round(c_latch * 1e6, 3),
        "c_rst_eff_uF": round(c_rst * 1e6, 3),
    }


def eval_s9_reversed_cell_hotplug(nl: Netlist, l_wire: float = 50e-9, r_cell: float = 0.10) -> dict[str, Any]:
    """Solve S9 reversed-cell (-4.2 V) hot-plug with 5 V present & Q4 AO3401A single-pulse SOA."""
    q4 = _fet_spec(nl, "Q4")
    q15 = _fet_spec(nl, "Q15")
    q16 = _fet_spec(nl, "Q16")
    r101 = comp_value(nl, "R101")
    r102 = comp_value(nl, "R102")
    r103 = comp_value(nl, "R103")
    r11 = comp_value(nl, "R11")
    i_in_max = 1550.0 / r11  # BQ24075 ILIM (~0.502 A)

    _, c_vbat_eff, _ = effective_rail_cap(nl, "VBAT", 4.2)
    _, c_vsys_eff, _ = effective_rail_cap(nl, "VSYS", 4.45)
    c_vbat = max(c_vbat_eff, 0.5e-6)
    c_vsys = max(c_vsys_eff, 1.0e-6)
    cq4 = q4.c_iss
    cq15 = 40e-12
    cq16 = 40e-12

    v_vsys = 4.45
    v_vbat = 4.20
    v_bgate = 0.0
    v_bsense = v_vsys
    v_brev = 0.0
    i_wire = 0.0
    v_cell = -4.2

    dt = 2e-8
    t_end = 1.2e-3
    t_rise = 1e-6
    steps = int(t_end / dt)

    i_max = 0.0
    p_max = 0.0
    e_q4 = 0.0
    t_at_imax = 0.0
    t_off = None
    v_vsys_min = v_vsys

    for k in range(steps):
        t = k * dt
        frac = min(1.0, t / t_rise)
        vsg = v_vbat - v_bgate
        vtp = -q4.vto
        if vsg <= vtp or i_wire <= 0.0:
            v_bp = v_vbat if vsg > vtp else v_cell
            i_sd = i_wire if vsg > vtp else 0.0
        else:
            vov = vsg - vtp
            i_sat = 0.5 * q4.kp * vov * vov
            if i_wire < i_sat:
                vsd = vov - math.sqrt(max(0.0, vov * vov - 2.0 * i_wire / q4.kp))
            else:
                vsd = min((i_wire / max(i_sat, 1e-9) - 1.0) / 0.01, v_vbat - v_cell)
            v_bp = v_vbat - vsd
            i_sd = i_wire

        r_sw = r_cell / max(frac, 1e-4)
        i_wire = max(0.0, i_wire + ((v_bp - v_cell - i_wire * r_sw) / l_wire) * dt)
        vsd = max(0.0, v_vbat - v_bp)

        p_inst = i_sd * vsd
        e_q4 += p_inst * dt
        if i_sd > i_max:
            i_max = i_sd
            t_at_imax = t
        if p_inst > p_max:
            p_max = p_inst
        if t > 10e-6 and i_sd < 0.01 and t_off is None:
            t_off = t

        i_16 = _fet_current(q16, -v_brev, v_bsense - v_brev)
        i_15 = _fet_current(q15, v_bsense, v_bgate)

        i_in = min(i_in_max, max(0.0, (4.55 - v_vsys) / 0.25))
        i_batfet = (v_vsys - v_vbat) / 0.08
        i_sys_load = max(0.0, v_vsys) / 2000.0 + (0.03 * 3.3 / max(2.5, v_vsys) if v_vsys > 2.5 else 0.0)

        dv_vsys = (i_in - i_batfet - i_sys_load) / c_vsys
        dv_gb = ((v_vbat - v_bgate) / r101 - i_15) / cq4
        dv_vbat = (i_batfet - i_sd - (v_vbat - v_bgate) / r101) / c_vbat
        dv_bsense = ((v_vsys - v_bsense) / r103 - i_16) / cq15
        dv_brev = ((v_bp - v_brev) / r102 + i_16) / cq16

        v_vsys += dv_vsys * dt
        v_vbat += dv_vbat * dt
        v_bgate = v_vbat + (v_bgate - v_vbat) + dv_gb * dt
        v_bsense += dv_bsense * dt
        v_brev += dv_brev * dt
        v_vsys_min = min(v_vsys_min, v_vsys)

    # Single-pulse thermal rise Z_thJA(t): ~sqrt(t) scaling matched to AO3401A SOA Fig. 10/11
    t_eff = max(t_off or t_end, 1e-6)
    p_avg = e_q4 / t_eff
    z_th_027ms = q4.z_thja_270us
    z_th_teff = z_th_027ms * math.sqrt(t_eff / 270e-6)
    z_th_1us = z_th_027ms * math.sqrt(1e-6 / 270e-6)
    # Two-component thermal estimate: fast 1 us spike + bulk pulse energy
    delta_tj_rev3 = p_max * z_th_1us + p_avg * z_th_teff
    # Also evaluate 12-02 gen.py 6 mJ / 0.27 ms envelope scaled by Q4 thermal impedance
    p_avg_1202 = 6.0e-3 / 0.27e-3
    delta_tj_1202_avg = p_avg_1202 * z_th_027ms
    t_j_peak_50c = 50.0 + max(delta_tj_rev3, delta_tj_1202_avg)

    passed = (
        i_max <= q4.i_dm
        and t_j_peak_50c <= q4.t_j_max
        and (t_off is not None and t_off < 2.0e-3)
        and q4_vds_limit_ok(q4, 8.6)
    )
    warnings = []
    if i_max > 0.7 * q4.i_dm and i_max <= q4.i_dm:
        warnings.append(
            f"S9 Q4 I_peak={i_max:.2f} A with L_wire={l_wire*1e9:.0f} nH uses >70% of I_DM={q4.i_dm:.1f} A (L->0 spikes higher)"
        )

    return {
        "id": "S9",
        "name": "Reversed cell (-4.2 V) hot-plug while 5 V present (Q4 SOA)",
        "passed": passed,
        "metrics": {
            "q4_part": q4.name,
            "i_peak_A": round(i_max, 2),
            "i_dm_limit_A": q4.i_dm,
            "t_at_i_peak_us": round(t_at_imax * 1e6, 2),
            "p_peak_W": round(p_max, 1),
            "e_pulse_mJ": round(e_q4 * 1e3, 2),
            "t_off_ms": round(t_off * 1e3, 3) if t_off else None,
            "z_thja_270us_C_per_W": z_th_027ms,
            "delta_tj_rev3_C": round(delta_tj_rev3, 1),
            "delta_tj_6mJ_avg_C": round(delta_tj_1202_avg, 1),
            "t_j_peak_at_50C_amb_C": round(t_j_peak_50c, 1),
            "t_j_max_C": q4.t_j_max,
            "vsys_min_transient_V": round(v_vsys_min, 2),
        },
        "bounds": {
            "i_peak_A_max": q4.i_dm,
            "t_j_peak_C_max": q4.t_j_max,
            "t_off_ms_max": 2.0,
        },
        "warnings": warnings,
    }


def q4_vds_limit_ok(q4: FetSpec, v_ds: float) -> bool:
    return v_ds <= q4.v_ds_max


def eval_s12_vbus_handover(nl: Netlist) -> dict[str, Any]:
    """S12: VBUS front-end, host-cut holdoff (Q1-Q3, Q8, D13, C36, R36), and Cradle OR-ing."""
    q1 = _fet_spec(nl, "Q1")
    q3 = _fet_spec(nl, "Q3")
    r7 = comp_value(nl, "R7")
    r8 = comp_value(nl, "R8")
    r9 = comp_value(nl, "R9")
    r32 = comp_value(nl, "R32")
    r36 = comp_value(nl, "R36")
    r41 = comp_value(nl, "R41")
    r42 = comp_value(nl, "R42")
    c40_nom, c40_eff, _ = effective_rail_cap(nl, "VBUS", 5.0)
    c36_nom, c36_eff, _ = effective_rail_cap(nl, "HOST_HOLD", 3.0)

    # Sink mode V_G divider
    v_bus_sink = 5.0
    v_g_sink = v_bus_sink * (r8 / (r7 + r8))
    v_gs_q1_sink = v_g_sink - v_bus_sink
    v_v5in_sink = v_bus_sink - 0.06 - 0.35

    # Host release transient: HOST_HOLD starts ~ 3.0 V (3.3 V - Vf(D13)), decays via R36 * C36_eff
    v_hold_0 = 3.0
    tau_hold_eff = r36 * c36_eff
    # Q3 max Vth ~ 1.5 V (min 0.8 V, typ 1.2 V)
    t_hold_min_s = tau_hold_eff * math.log(v_hold_0 / 1.5)
    t_hold_typ_s = (r36 * c36_nom) * math.log(v_hold_0 / q3.vto)

    # VBUS bleed while Q2 & Q3 are ON: R8 || R9 || (R32 + ~95k)
    r_vbus_bleed = 1.0 / (1.0 / r8 + 1.0 / r9 + 1.0 / (r32 + 95e3))
    tau_vbus = r_vbus_bleed * c40_nom
    v_vbus_at_q3_release = 4.95 * math.exp(-t_hold_min_s / tau_vbus)
    v_v5in_at_release = max(0.0, v_vbus_at_q3_release - 0.35)

    # Cradle detect divider
    v_cradle_det = 5.0 * (r42 / (r41 + r42))

    passed = (
        abs(v_gs_q1_sink) > abs(q1.vto) + 0.5
        and v_v5in_sink > 4.40
        and v_v5in_at_release < 4.35
        and 2.5 <= v_cradle_det <= 3.3
    )
    return {
        "id": "S12",
        "name": "VBUS host handover holdoff & cradle OR-ing",
        "passed": passed,
        "metrics": {
            "v_gs_q1_sink_V": round(v_gs_q1_sink, 2),
            "v_v5in_sink_V": round(v_v5in_sink, 2),
            "tau_hold_nom_ms": round(r36 * c36_nom * 1e3, 1),
            "tau_hold_derated_ms": round(tau_hold_eff * 1e3, 1),
            "t_q3_hold_worst_ms": round(t_hold_min_s * 1e3, 1),
            "t_q3_hold_typ_ms": round(t_hold_typ_s * 1e3, 1),
            "tau_vbus_bleed_ms": round(tau_vbus * 1e3, 1),
            "v_vbus_at_q3_release_V": round(v_vbus_at_q3_release, 2),
            "v_v5in_at_q3_release_V": round(v_v5in_at_release, 2),
            "v_cradle_det_at_5V": round(v_cradle_det, 2),
        },
        "bounds": {
            "v_v5in_at_q3_release_V_max": 4.35,
            "v_v5in_sink_V_min": 4.40,
            "v_cradle_det_range_V": [2.5, 3.3],
        },
        "warnings": [],
    }


def _run_lcd_softstart_ode(
    nl: Netlist,
    *,
    v_cell: float,
    r_cell: float,
    derated: bool = True,
) -> dict[str, float]:
    q14 = _fet_spec(nl, "Q14")
    q4 = _fet_spec(nl, "Q4")
    r51 = comp_value(nl, "R51")
    c42 = comp_value(nl, "C42")
    c42_eff = c42 * x5r_derate_factor(nl.components["C42"], v_cell * 0.5) if derated else c42

    c_vbat_nom, c_vbat_eff, _ = effective_rail_cap(nl, "VBAT", v_cell)
    c_vsys_nom, c_vsys_eff, _ = effective_rail_cap(nl, "VSYS", v_cell)
    c_vin_nom, c_vin_eff, _ = effective_rail_cap(nl, "PANEL_VIN", v_cell)
    c_p5_nom, c_p5_eff, _ = effective_rail_cap(nl, "PANEL_5V", 5.0)

    c_vbat = c_vbat_eff if derated else c_vbat_nom
    c_vsys = c_vsys_eff if derated else c_vsys_nom
    c_vin = c_vin_eff if derated else c_vin_nom
    c_p5 = c_p5_eff if derated else c_p5_nom

    r_src = r_cell + q4.rds_on_nom
    r_batfet = 0.08
    r52 = comp_value(nl, "R52")

    v_vbat = v_cell
    v_vsys = v_cell
    v_gate = v_cell
    v_vin = 0.0
    v_p5 = 0.0

    dt = 5e-8
    t_end = 12e-3
    vmin = v_cell
    imax = 0.0
    t_below_308 = 0.0

    for _ in range(int(t_end / dt)):
        i_q14 = _fet_current(q14, v_gate - v_vbat, v_vin - v_vbat)
        if i_q14 > imax:
            imax = i_q14
        i_pass = max(0.0, (v_vin - v_p5 - 0.55) / 0.5)
        if v_vin > 1.8 and v_p5 < 5.0:
            i_bi = min(0.35, 0.35 * (5.0 - v_p5) / 0.5) if v_p5 > 4.5 else 0.35
            i_bo = i_bi * (v_vin / max(v_p5, 2.5)) * 0.85
        else:
            i_bi = 0.0
            i_bo = 0.0

        i_r51 = v_gate / r51
        i_cell = (v_cell - v_vbat) / r_src
        i_from_vsys = (v_vsys - v_vbat) / r_batfet

        dv_vbat = (i_cell + i_from_vsys - i_q14 - i_r51) / c_vbat
        dv_vsys = (-i_from_vsys) / c_vsys
        dv_vin = (i_q14 - i_pass - i_bi - v_vin / r52) / c_vin
        dv_p5 = (i_pass + i_bo - 10e-6) / c_p5

        v_vbat += dv_vbat * dt
        v_vsys += dv_vsys * dt
        v_sg_new = (v_vbat - v_gate) + (i_r51 / max(c42_eff, 1e-12)) * dt
        v_gate = v_vbat - v_sg_new
        v_vin += dv_vin * dt
        v_p5 += dv_p5 * dt

        if v_vbat < vmin:
            vmin = v_vbat
        if v_vbat < 3.08:
            t_below_308 += dt

    return {
        "v_min_V": round(vmin, 4),
        "droop_mV": round((v_cell - vmin) * 1e3, 1),
        "i_peak_mA": round(imax * 1e3, 1),
        "t_below_308_us": round(t_below_308 * 1e6, 1),
        "v_p5_end_V": round(v_p5, 2),
    }


def eval_s13_lcd_softstart(nl: Netlist) -> dict[str, Any]:
    """S13: Sharp LCD soft-start (Q11-Q14, R51/C42) charging ~21 uF vs U17 3.08 V UVP."""
    r51 = comp_value(nl, "R51")
    c42 = comp_value(nl, "C42")
    c_vin_nom, _, _ = effective_rail_cap(nl, "PANEL_VIN", 3.3)
    c_p5_nom, _, _ = effective_rail_cap(nl, "PANEL_5V", 5.0)
    c_rail_total_nom = c_vin_nom + c_p5_nom

    c33_typ = _run_lcd_softstart_ode(nl, v_cell=3.30, r_cell=0.15, derated=True)
    c32_nom_esr = _run_lcd_softstart_ode(nl, v_cell=3.20, r_cell=0.10, derated=True)
    c32_high_esr = _run_lcd_softstart_ode(nl, v_cell=3.20, r_cell=0.25, derated=True)

    passed = c33_typ["v_min_V"] > 3.08 and c32_nom_esr["v_min_V"] > 3.08
    warnings: list[str] = []
    if passed and c32_high_esr["v_min_V"] < 3.08:
        warnings.append(
            f"At 3.20 V low cell with high aged ESR (0.25 ohm), VBAT dips to {c32_high_esr['v_min_V']:.3f} V "
            f"(< 3.08 V for {c32_high_esr['t_below_308_us']:.0f} us); increasing R51 from 10k to 47k eliminates this corner."
        )

    return {
        "id": "S13",
        "name": "Sharp LCD soft-start inrush vs U17 3.08 V UVP",
        "passed": passed,
        "metrics": {
            "tau_softstart_ms": round(r51 * c42 * 1e3, 3),
            "c_rail_nominal_uF": round(c_rail_total_nom * 1e6, 2),
            "at_3v3_015ohm": c33_typ,
            "at_3v2_010ohm": c32_nom_esr,
            "at_3v2_025ohm_corner": c32_high_esr,
        },
        "bounds": {
            "uvp_threshold_V": 3.08,
            "v_min_3v3_min_V": 3.08,
            "v_min_3v2_010ohm_min_V": 3.08,
        },
        "warnings": warnings,
    }


def _pierce_port_impedance(
    f0: float,
    c1_total: float,
    c2_ext: float,
    c2_pin: float,
    r_d: float,
    c0: float,
    gm: float,
    ro: float,
    rf: float,
) -> complex:
    """Exact 3-node AC port impedance across crystal pins (XIN, XTAL_OUT)."""
    s = 1j * 2.0 * math.pi * f0
    mat = [[0j] * 3 for _ in range(3)]

    def add_y(i: int | None, j: int | None, y: complex) -> None:
        if i is not None:
            mat[i][i] += y
        if j is not None:
            mat[j][j] += y
        if i is not None and j is not None:
            mat[i][j] -= y
            mat[j][i] -= y

    add_y(0, None, s * c1_total)
    add_y(1, None, s * c2_pin + 1.0 / ro)
    add_y(2, None, s * c2_ext)
    add_y(0, 1, 1.0 / rf)
    add_y(1, 2, 1.0 / r_d if r_d > 0 else 1e9)
    mat[1][0] += gm
    add_y(0, 2, s * c0)

    rhs = [1.0 + 0j, 0j, -1.0 + 0j]
    aug = [row[:] + [rhs[r]] for r, row in enumerate(mat)]
    for col in range(3):
        piv = max(range(col, 3), key=lambda r: abs(aug[r][col]))
        aug[col], aug[piv] = aug[piv], aug[col]
        for r in range(col + 1, 3):
            fac = aug[r][col] / aug[col][col]
            for c in range(col, 4):
                aug[r][c] -= fac * aug[col][c]
    v = [0j] * 3
    for r in range(2, -1, -1):
        v[r] = (aug[r][3] - sum(aug[r][c] * v[c] for c in range(r + 1, 3))) / aug[r][r]
    return v[0] - v[2]


def eval_s14_crystals(nl: Netlist) -> dict[str, Any]:
    """S14: Y1 (12 MHz ABM8-272-T3) and Y2 (32.768 kHz Q13FC13500004) oscillator margin & drive."""
    c18 = comp_value(nl, "C18")
    c19 = comp_value(nl, "C19")
    r2 = comp_value(nl, "R2")
    y1_esr = float(nl.meta.get("y1_esr_override", 50.0))
    y1_c0 = 2.5e-12
    y1_cl_spec = 10e-12
    y1_c_stray = 3.5e-12  # RP2350 pin + short trace
    y1_c1 = c18 + y1_c_stray
    y1_c2 = c19 + y1_c_stray
    y1_cl_eff = (y1_c1 * y1_c2) / (y1_c1 + y1_c2)
    z_y1_nom = _pierce_port_impedance(12e6, y1_c1, c19 + 2e-12, 3.0e-12, r2, y1_c0, 0.010, 2000.0, 1e6)
    z_y1_wc = _pierce_port_impedance(12e6, y1_c1, c19 + 2e-12, 3.0e-12, r2, y1_c0, 0.004, 1500.0, 1e6)
    y1_rneg_nom = -z_y1_nom.real
    y1_rneg_wc = -z_y1_wc.real
    y1_ratio_nom = y1_rneg_nom / y1_esr
    y1_ratio_wc = y1_rneg_wc / y1_esr
    y1_i_pk = 2 * math.pi * 12e6 * (y1_cl_eff + y1_c0) * 0.9  # 1.8 Vpp swing
    y1_p_drive_uw = 0.5 * (y1_i_pk**2) * y1_esr * 1e6

    # Y2 32.768 kHz on BM8563EMA (C33=22pF on OSCI, internal ~22pF on OSCO + ~2.5pF stray)
    c33 = comp_value(nl, "C33")
    y2_esr = float(nl.meta.get("y2_esr_override", 70e3))
    y2_c0 = 1.0e-12
    y2_cl_spec = 12.5e-12
    y2_c1 = c33 + 2.5e-12
    y2_c2 = 22.0e-12 + 2.5e-12  # BM8563 internal OSCO cap + stray
    y2_cl_eff = (y2_c1 * y2_c2) / (y2_c1 + y2_c2)
    z_y2 = _pierce_port_impedance(32768.0, y2_c1, 22e-12 + 2.5e-12, 2.0e-12, 0.0, y2_c0, 15e-6, 5e6, 20e6)
    y2_rneg = -z_y2.real
    y2_ratio = y2_rneg / y2_esr
    y2_i_pk = 2 * math.pi * 32768.0 * (y2_cl_eff + y2_c0) * 0.6
    y2_p_drive_uw = 0.5 * (y2_i_pk**2) * y2_esr * 1e6

    passed = (
        y1_ratio_nom >= 5.0
        and y1_ratio_wc >= 3.0
        and y1_p_drive_uw < 200.0
        and abs(y1_cl_eff - y1_cl_spec) / y1_cl_spec <= 0.15
        and y2_ratio >= 5.0
        and y2_p_drive_uw < 1.0
        and abs(y2_cl_eff - y2_cl_spec) / y2_cl_spec <= 0.15
    )
    warnings = [
        "Y2 (32.768 kHz) has C33=22 pF on OSCI only; relies on BM8563EMA internal OSCO cap (~22 pF typ) — verify frequency at TP17 CLKOUT on first article."
    ]
    return {
        "id": "S14",
        "name": "Y1 (12 MHz) & Y2 (32.768 kHz) Pierce oscillator margin & drive",
        "passed": passed,
        "metrics": {
            "y1_cl_spec_pF": 10.0,
            "y1_cl_eff_pF": round(y1_cl_eff * 1e12, 2),
            "y1_esr_ohm": y1_esr,
            "y1_neg_r_nom_ohm": round(y1_rneg_nom, 1),
            "y1_neg_r_wc_ohm": round(y1_rneg_wc, 1),
            "y1_gain_margin_nom": round(y1_ratio_nom, 2),
            "y1_gain_margin_wc": round(y1_ratio_wc, 2),
            "y1_drive_power_uW": round(y1_p_drive_uw, 2),
            "y2_cl_spec_pF": 12.5,
            "y2_cl_eff_pF": round(y2_cl_eff * 1e12, 2),
            "y2_esr_ohm": y2_esr,
            "y2_neg_r_kohm": round(y2_rneg * 1e-3, 1),
            "y2_gain_margin": round(y2_ratio, 2),
            "y2_drive_power_uW": round(y2_p_drive_uw, 3),
        },
        "bounds": {
            "y1_gain_margin_nom_min": 5.0,
            "y1_gain_margin_wc_min": 3.0,
            "y1_drive_power_uW_max": 200.0,
            "y2_gain_margin_min": 5.0,
            "y2_drive_power_uW_max": 1.0,
        },
        "warnings": warnings,
    }


def eval_s15_vbat_sense_adc(nl: Netlist) -> dict[str, Any]:
    """S15: VBAT_SENSE (Q9/Q10, R26/R27=1M/1M, C30=100nF) RP2350 ADC sampling error."""
    r26 = comp_value(nl, "R26")
    r27 = comp_value(nl, "R27")
    c30_nom = comp_value(nl, "C30")  # 0.0 if DNP/missing
    c_stray = 5e-12
    c_node = (c30_nom * (x5r_derate_factor(nl.components["C30"], 2.1) if c30_nom > 0 else 1.0)) + c_stray
    v_ref = _buck_vout(nl)
    lsb_v = v_ref / 4096.0

    v_bat = 4.20
    gain = r27 / (r26 + r27)
    v_sense = v_bat * gain
    r_th = (r26 * r27) / (r26 + r27)

    c_sample = 5e-12
    t_acq = 200e-9
    # Single-sample charge sharing + recovery during t_acq
    dv_share = v_sense * (c_sample / (c_node + c_sample))
    # If c30 is missing, during 200 ns window C_sample only charges partially through R_th
    tau_acq = r_th * c_sample
    acq_incomplete_err = (v_sense * math.exp(-t_acq / tau_acq)) if c30_nom <= 0 else 0.0
    single_err_v = max(dv_share, acq_incomplete_err)
    single_err_lsb = single_err_v / lsb_v

    # 10 Hz periodic polling DC droop
    f_poll = 10.0
    dv_10hz = f_poll * c_sample * v_sense * r_th
    err_10hz_lsb = dv_10hz / lsb_v
    f_max_half_lsb = (0.5 * lsb_v) / (c_sample * v_sense * r_th)
    tau_recharge_ms = r_th * c_node * 1e3
    t_settle_ms = 9.0 * tau_recharge_ms  # 0.5 LSB of 12-bit

    passed = single_err_lsb <= 0.5 and err_10hz_lsb <= 0.5 and abs(gain - 0.5) < 0.02
    return {
        "id": "S15",
        "name": "VBAT_SENSE 1M/1M/100nF RP2350 SAR ADC charge-sharing & recharge",
        "passed": passed,
        "metrics": {
            "divider_gain": round(gain, 4),
            "r_thevenin_kohm": round(r_th * 1e-3, 1),
            "c_node_nF": round(c_node * 1e9, 4),
            "lsb_mV": round(lsb_v * 1e3, 3),
            "single_sample_droop_mV": round(single_err_v * 1e3, 3),
            "single_sample_error_LSB": round(single_err_lsb, 3),
            "periodic_10Hz_droop_mV": round(dv_10hz * 1e3, 4),
            "periodic_10Hz_error_LSB": round(err_10hz_lsb, 4),
            "max_sample_rate_0p5_LSB_Hz": round(f_max_half_lsb, 1),
            "tau_recharge_ms": round(tau_recharge_ms, 2),
            "boot_settle_9tau_ms": round(t_settle_ms, 1),
        },
        "bounds": {
            "single_sample_error_LSB_max": 0.5,
            "periodic_10Hz_error_LSB_max": 0.5,
        },
        "warnings": [
            f"FW constraint: wait >= {t_settle_ms:.0f} ms after +3V3 power-up before sampling VBAT_SENSE, keep rate <= {f_max_half_lsb:.0f} Hz, and keep GPIO41 IE=0 (Erratum E9)."
        ],
    }


def eval_s16_buck_and_avdd_psrr(nl: Netlist) -> dict[str, Any]:
    """S16: U14 TLV62569 3.3 V buck LC/ripple/PM + RP2350B VREG_AVDD 1-3 MHz PSRR."""
    v_out = _buck_vout(nl)
    l3 = comp_value(nl, "L3")
    c27_nom = comp_value(nl, "C27")
    c27_eff = c27_nom * x5r_derate_factor(nl.components["C27"], v_out)
    c3v3_nom, c3v3_eff, _ = effective_rail_cap(nl, "+3V3", v_out)
    c_total_nom = c27_nom + c3v3_nom
    c_total_eff = c27_eff + c3v3_eff

    f_sw = 1.5e6
    f_lc_c27 = 1.0 / (2 * math.pi * math.sqrt(l3 * c27_nom))
    f_lc_eff = 1.0 / (2 * math.pi * math.sqrt(l3 * c_total_eff))
    d_5v = min(1.0, v_out / 5.0)
    di_l_5v = v_out * (1.0 - d_5v) / (l3 * f_sw)
    dv_ripple_pp = di_l_5v / (8.0 * f_sw * c_total_eff) + di_l_5v * 0.008

    # Outer voltage loop PM estimate at f_c ~ 100 kHz with Type-II internal zero ~ 15 kHz
    f_c = 100e3
    f_z = 15e3
    f_esr = 1.0 / (2 * math.pi * 0.008 * c_total_eff)
    # Current-mode buck has ~90 deg plant roll-off near f_c + compensator boost - double-sample delay
    phase_margin_deg = (
        90.0
        + math.degrees(math.atan(f_c / f_z))
        - 90.0
        + math.degrees(math.atan(f_c / f_esr))
        - (f_c / f_sw) * 180.0
    )

    # VREG_AVDD RC filter (R1 + C3 || C106 with 0402 ESR/ESL)
    r1 = comp_value(nl, "R1")
    c3_nom = comp_value(nl, "C3")
    c106_nom = comp_value(nl, "C106")
    c3_eff = c3_nom * x5r_derate_factor(nl.components["C3"], v_out)
    c106_eff = c106_nom * x5r_derate_factor(nl.components["C106"], v_out)

    def avdd_db(freq: float) -> float:
        s = 1j * 2 * math.pi * freq
        z3 = 0.015 + s * 0.5e-9 + 1.0 / (s * c3_eff)
        z106 = 0.030 + s * 0.45e-9 + 1.0 / (s * c106_eff)
        z_par = (z3 * z106) / (z3 + z106)
        return 20.0 * math.log10(abs(z_par / (r1 + z_par)))

    atten_1m = avdd_db(1.0e6)
    atten_1p5m = avdd_db(1.5e6)
    atten_3m = avdd_db(3.0e6)

    passed = (
        3.15 <= v_out <= 3.45
        and f_sw / f_lc_eff >= 10.0
        and phase_margin_deg >= 45.0
        and dv_ripple_pp * 1e3 <= 30.0
        and atten_1m <= -40.0
        and atten_1p5m <= -40.0
        and atten_3m <= -40.0
    )
    return {
        "id": "S16",
        "name": "U14 TLV62569 3.3 V buck & RP2350B VREG_AVDD 1-3 MHz PSRR",
        "passed": passed,
        "metrics": {
            "v_out_nom_V": round(v_out, 3),
            "c_total_nom_uF": round(c_total_nom * 1e6, 2),
            "c_total_derated_uF": round(c_total_eff * 1e6, 2),
            "f_lc_c27_nom_kHz": round(f_lc_c27 * 1e-3, 2),
            "f_lc_derated_kHz": round(f_lc_eff * 1e-3, 2),
            "delta_i_L_5V_App": round(di_l_5v, 3),
            "pwm_ripple_mVpp": round(dv_ripple_pp * 1e3, 2),
            "phase_margin_est_deg": round(phase_margin_deg, 1),
            "avdd_atten_1MHz_dB": round(atten_1m, 2),
            "avdd_atten_1p5MHz_dB": round(atten_1p5m, 2),
            "avdd_atten_3MHz_dB": round(atten_3m, 2),
        },
        "bounds": {
            "v_out_range_V": [3.15, 3.45],
            "phase_margin_deg_min": 45.0,
            "pwm_ripple_mVpp_max": 30.0,
            "avdd_atten_1_3MHz_dB_max": -40.0,
        },
        "warnings": [],
    }


def evaluate_all_scenarios(nl: Netlist) -> dict[str, dict[str, Any]]:
    """Evaluate S1..S16 using parsed rev 3 netlist components and return scenario results."""
    results: dict[str, dict[str, Any]] = {}

    # S1..S8, S10, S11 (rev 3 updated power latch & 10s reset)
    tap_01_04 = lambda t: 0.1 <= t <= 0.4
    hold_035_25 = lambda t, v3: v3 if (0.35 < t < 2.5 and v3 > 2.8) else 0.0
    no_hold = lambda t, v3: 0.0
    no_5v = lambda t: 0.0

    s1 = _sim_power_latch_scenario(nl, v_cell=3.7, t_end=4.0, v5_fn=no_5v, key_fn=tap_01_04, hold_fn=hold_035_25)
    results["S1"] = {
        "id": "S1",
        "name": "3.7 V cell, tap C, firmware holds 0.35-2.5 s",
        "passed": 3.15 <= s1["v3_max_V"] <= 3.45 and s1["v3_end_V"] < 0.2 and s1["t_v3_off_s"] is not None and 2.5 < s1["t_v3_off_s"] < 3.0,
        "metrics": s1,
        "bounds": {"v3_max_range_V": [3.15, 3.45], "t_v3_off_range_s": [2.5, 3.0]},
        "warnings": [f"C28 (6.3 V 0402 X5R) derates to {s1['c_latch_eff_uF']} uF at 3 V; latch holds ~{round((s1['t_v3_off_s'] or 0)-2.5, 3)} s after hold drops (vs 0.30 s nominal)."],
    }

    s2 = _sim_power_latch_scenario(nl, v_cell=3.7, t_end=2.0, v5_fn=no_5v, key_fn=tap_01_04, hold_fn=no_hold)
    results["S2"] = {
        "id": "S2",
        "name": "3.7 V cell, tap C, firmware never holds",
        "passed": 3.15 <= s2["v3_max_V"] <= 3.45 and s2["v3_end_V"] < 0.2 and s2["t_v3_off_s"] is not None and 0.4 < s2["t_v3_off_s"] < 0.85,
        "metrics": s2,
        "bounds": {"v3_max_range_V": [3.15, 3.45], "t_v3_off_range_s": [0.4, 0.85]},
        "warnings": [],
    }

    s3 = _sim_power_latch_scenario(nl, v_cell=3.7, t_end=16.0, v5_fn=no_5v, key_fn=lambda t: 0.1 <= t <= 14.0, hold_fn=no_hold)
    reset_dt = (s3["t_run_low_s"] - 0.1) if s3["t_run_low_s"] is not None else None
    results["S3"] = {
        "id": "S3",
        "name": "3.7 V cell, C held 14 s (10 s reset)",
        "passed": reset_dt is not None and 6.0 <= reset_dt <= 14.0 and s3["v3_end_V"] < 0.2,
        "metrics": {**s3, "reset_delay_s": round(reset_dt, 2) if reset_dt is not None else None},
        "bounds": {"reset_delay_range_s": [6.0, 14.0]},
        "warnings": [f"C29 (22 uF 25 V X5R) derates to {s3['c_rst_eff_uF']} uF at 2 V -> reset at {reset_dt:.2f} s (12-02 gen.py got 9.8 s due to IS=2 uA D11 diode leakage vs ~100 nA at 25 C)."] if reset_dt else [],
    }

    s4 = _sim_power_latch_scenario(nl, v_cell=3.7, t_end=5.0, v5_fn=lambda t: 5.0 if 0.5 <= t <= 3.0 else 0.0, key_fn=lambda t: False, hold_fn=no_hold)
    results["S4"] = {
        "id": "S4",
        "name": "3.7 V cell, 5 V 0.5-3.0 s, no key, no hold",
        "passed": 3.15 <= s4["v3_max_V"] <= 3.45 and s4["v3_end_V"] < 0.2 and s4["t_v3_off_s"] is not None and 3.0 < s4["t_v3_off_s"] < 3.6,
        "metrics": s4,
        "bounds": {"v3_max_range_V": [3.15, 3.45], "t_v3_off_range_s": [3.0, 3.6]},
        "warnings": [],
    }

    s5 = _sim_power_latch_scenario(nl, v_cell=-4.2, t_end=2.0, v5_fn=no_5v, key_fn=tap_01_04, hold_fn=no_hold)
    results["S5"] = {
        "id": "S5",
        "name": "Reversed cell (-4.2 V), no 5 V, tap C",
        "passed": s5["v3_max_V"] < 0.1 and s5["icell_peak_mA"] < 0.1,
        "metrics": s5,
        "bounds": {"v3_max_V": 0.1, "icell_peak_mA_max": 0.1},
        "warnings": [],
    }

    s6 = _sim_power_latch_scenario(nl, v_cell=-4.2, t_end=2.0, v5_fn=lambda t: 5.0 if t >= 0.2 else 0.0, key_fn=lambda t: False, hold_fn=no_hold)
    results["S6"] = {
        "id": "S6",
        "name": "Reversed cell (-4.2 V), then 5 V arrives",
        "passed": 3.15 <= s6["v3_end_V"] <= 3.45 and s6["q4_vds_max_V"] <= _fet_spec(nl, "Q4").v_ds_max and s6["icell_peak_mA"] < 1.0,
        "metrics": s6,
        "bounds": {"v3_end_range_V": [3.15, 3.45], "q4_vds_max_V": _fet_spec(nl, "Q4").v_ds_max},
        "warnings": [],
    }

    s7 = _sim_power_latch_scenario(nl, v_cell=0.0, t_end=2.0, v5_fn=lambda t: 5.0 if t >= 0.2 else 0.0, key_fn=lambda t: False, hold_fn=no_hold, cell_open=True)
    results["S7"] = {
        "id": "S7",
        "name": "No cell (open), 5 V from 0.2 s",
        "passed": 3.15 <= s7["v3_end_V"] <= 3.45 and s7["sysoff_min_V"] < 0.5,
        "metrics": s7,
        "bounds": {"v3_end_range_V": [3.15, 3.45]},
        "warnings": [],
    }

    s8 = _sim_power_latch_scenario(nl, v_cell=3.7, t_end=2.0, v5_fn=lambda t: 5.0 if t >= 0.2 else 0.0, key_fn=lambda t: False, hold_fn=no_hold)
    results["S8"] = {
        "id": "S8",
        "name": "Good cell (3.7 V), 5 V from 0.2 s (charging)",
        "passed": 3.15 <= s8["v3_end_V"] <= 3.45 and 200.0 <= s8["icell_peak_mA"] <= 300.0,
        "metrics": s8,
        "bounds": {"v3_end_range_V": [3.15, 3.45], "charge_current_mA": [200.0, 300.0]},
        "warnings": [],
    }

    results["S9"] = eval_s9_reversed_cell_hotplug(nl)

    s10 = _sim_power_latch_scenario(nl, v_cell=3.0, t_end=3.0, v5_fn=no_5v, key_fn=tap_01_04, hold_fn=hold_035_25)
    results["S10"] = {
        "id": "S10",
        "name": "3.0 V low cell, tap C, firmware holds",
        "passed": 2.85 <= s10["v3_max_V"] <= 3.45 and s10["sysoff_min_V"] < 0.5 and s10["v3_end_V"] < 0.2,
        "metrics": s10,
        "bounds": {"v3_max_range_V": [2.85, 3.45]},
        "warnings": [],
    }

    s11 = _sim_power_latch_scenario(nl, v_cell=3.0, t_end=15.0, v5_fn=no_5v, key_fn=lambda t: 0.1 <= t <= 14.0, hold_fn=no_hold)
    reset11_dt = (s11["t_run_low_s"] - 0.1) if s11["t_run_low_s"] is not None else None
    results["S11"] = {
        "id": "S11",
        "name": "3.0 V low cell, C held 14 s (10 s reset)",
        "passed": reset11_dt is not None and 5.5 <= reset11_dt <= 14.0,
        "metrics": {**s11, "reset_delay_s": round(reset11_dt, 2) if reset11_dt is not None else None},
        "bounds": {"reset_delay_range_s": [5.5, 14.0]},
        "warnings": [],
    }

    results["S12"] = eval_s12_vbus_handover(nl)
    results["S13"] = eval_s13_lcd_softstart(nl)
    results["S14"] = eval_s14_crystals(nl)
    results["S15"] = eval_s15_vbat_sense_adc(nl)
    results["S16"] = eval_s16_buck_and_avdd_psrr(nl)
    return results


# ---------------------------------------------------------------------------
# Layer 1B / Layer 2: Netlist-Synced ngspice .cir Deck Generator & Runner
# ---------------------------------------------------------------------------


def _rev3_power_base_deck(nl: Netlist, *, cell_pwl: str, v5_pwl: str, key_pwl: str, hold_expr: str, tend: float, r_cell: float = 0.1, hotplug_sw: bool = False) -> str:
    """Emit a netlist-synced ngspice deck for the rev 3 power + VBUS + buck blocks."""
    vsys_nom, _, _ = effective_rail_cap(nl, "VSYS", 4.5)
    vbat_nom, _, _ = effective_rail_cap(nl, "VBAT", 3.7)
    r7 = fmt_spice(comp_value(nl, "R7"))
    r8 = fmt_spice(comp_value(nl, "R8"))
    r9 = fmt_spice(comp_value(nl, "R9"))
    r11 = comp_value(nl, "R11")
    r12 = comp_value(nl, "R12")
    i_chg = 890.0 / r12
    i_lim = 1550.0 / r11
    r14 = fmt_spice(comp_value(nl, "R14"))
    r15 = fmt_spice(comp_value(nl, "R15"))
    r16 = fmt_spice(comp_value(nl, "R16"))
    r17 = fmt_spice(comp_value(nl, "R17"))
    r18 = fmt_spice(comp_value(nl, "R18"))
    r19 = fmt_spice(comp_value(nl, "R19"))
    r20 = fmt_spice(comp_value(nl, "R20"))
    r21 = fmt_spice(comp_value(nl, "R21"))
    r22 = fmt_spice(comp_value(nl, "R22"))
    r23 = fmt_spice(comp_value(nl, "R23"))
    r24 = fmt_spice(comp_value(nl, "R24"))
    r36 = fmt_spice(comp_value(nl, "R36"))
    r101 = fmt_spice(comp_value(nl, "R101"))
    r102 = fmt_spice(comp_value(nl, "R102"))
    r103 = fmt_spice(comp_value(nl, "R103"))
    r132 = fmt_spice(comp_value(nl, "R132"))
    c23 = fmt_spice(comp_value(nl, "C23"))
    c27 = fmt_spice(comp_value(nl, "C27"))
    c28 = fmt_spice(comp_value(nl, "C28"))
    c29 = fmt_spice(comp_value(nl, "C29"))
    c36 = fmt_spice(comp_value(nl, "C36"))
    c40 = fmt_spice(comp_value(nl, "C40"))
    q4 = _fet_spec(nl, "Q4")
    v_buck = _buck_vout(nl)

    if hotplug_sw:
        cell_conn = (
            f"Vcell cellp 0 DC {cell_pwl}\n"
            f"Vplug plugctl 0 PWL(0 0 0.499999 0 0.500001 1 100 1)\n"
            f"Splug cellp cell_sw plugctl 0 SWPLUG\n"
            f".model SWPLUG sw (vt=0.5 vh=0.05 ron={r_cell} roff=1e9)\n"
            f"Rcell cell_sw bat_plus 0.001"
        )
    else:
        cell_conn = f"Vcell cellp 0 PWL({cell_pwl})\nRcell cellp bat_plus {r_cell}"

    return f"""* calc board rev 3 netlist-synced SPICE deck (calc-board.net sha256:{nl.sha256[:12]})
.model PFET pmos (level=1 vto=-0.9 kp=8 lambda=0.01 cbd=200p cbs=200p)
.model Q4FET pmos (level=1 vto={q4.vto} kp={q4.kp} lambda=0.01 cbd=200p cbs=200p)
.model NFET_BSS nmos (level=1 vto=1.2 kp=0.3 cbd=20p cbs=20p)
.model NFET_2302 nmos (level=1 vto=0.8 kp=8 cbd=100p cbs=100p)
.model BAT54 d (is=2u n=1.05 rs=0.9 cjo=10p bv=30)
.model B5819 d (is=30u n=1.1 rs=0.05 cjo=100p bv=40)
.model SW sw (vt=0.5 vh=0.05 ron=0.05 roff=1e9)
.model SWPG sw (vt=4.35 vh=0.02 ron=50 roff=1e9)

* Cell & reversed-cell switch (Q4, Q15, Q16, R101-R103)
{cell_conn}
M4 bat_plus bat_gate vbat vbat Q4FET
M15 bat_gate bat_sense 0 0 NFET_BSS
M16 bat_sense 0 bat_rev bat_rev NFET_BSS
R101 vbat bat_gate {r101}
Cq4 bat_gate vbat {fmt_spice(q4.c_iss)}
Cq15 bat_sense 0 40p
Cq16 0 bat_rev 40p
R102 bat_plus bat_rev {r102}
R103 vsys bat_sense {r103}
Cvbat vbat 0 {fmt_spice(vbat_nom)}

* Rev 3 VBUS front-end & host cut (J1 -> R132 -> VBUS -> Q1 -> D6 -> V5IN)
V5 vbus_j 0 PWL({v5_pwl})
R132 vbus_j vbus {r132}
C40 vbus 0 {c40}
M1 vbus_sw vbus_g vbus vbus PFET
R7 vbus vbus_g {r7}
R8 vbus_g 0 {r8}
M2 vbus_g host_off_n vbus vbus PFET
R9 vbus host_off_n {r9}
M3 host_off_n host_hold 0 0 NFET_BSS
R36 host_hold 0 {r36}
C36 host_hold 0 {c36}
D6 vbus_sw v5in B5819
C23 v5in 0 {c23}

* BQ24075 abstracted with ILIM={i_lim:.3f}A and ISET={i_chg:.3f}A
Bin 0 vsys I={{ V(v5in)>4.35 ? min({i_lim:.4f}, max(0, (V(v5in)-V(vsys))/0.2)) : 0 }}
Bbat vsys vbat I={{ V(sysoff)<0.8 ? (V(vsys)-V(vbat))/0.05 : 0 }}
Bchg 0 vbat I={{ (V(v5in)>4.35 && V(sysoff)<0.8) ? {i_chg:.4f}*max(0,min(1,(4.2-V(vbat))/0.05)) : 0 }}
R14 vsys pgood_n {r14}
Spg pgood_n 0 v5in 0 SWPG

* Power latch & 10 s reset
R20 vbat sysoff {r20}
M5 sysoff latch 0 0 NFET_2302
C28 latch 0 {c28}
R19 latch 0 {r19}
Bhold pwr_hold 0 V={{ {hold_expr} }}
R18 pwr_hold hold_a {r18}
D2 hold_a latch BAT54
R17 vbat pwr_key {r17}
Vkey keyctl 0 PWL({key_pwl})
Skey pwr_key 0 keyctl 0 SW
M6 c_tap pwr_key vbat vbat PFET
R21 c_tap 0 {r21}
R22 c_tap latch_c {r22}
D9 latch_c latch BAT54
M7 v5_on pgood_n vsys vsys PFET
R23 v5_on latch_5v {r23}
D10 latch_5v latch BAT54
R24 c_tap rst_rc {r24}
C29 rst_rc 0 {c29}
D11 rst_rc c_tap BAT54
Bu11 rst_n0 0 V={{ V(vbat)>1.65 ? (V(rst_rc) > 0.55*V(vbat) ? 0 : V(vbat)) : 0 }}
Ru11 rst_n0 rst_n 50
D12 run rst_n BAT54
Rrun v3 run 50k

* U14 TLV62569 3.3 V buck (R15={r15}, R16={r16} -> {v_buck:.3f} V)
Bbuck v3 0 V={{ V(vsys)>2.20 ? min({v_buck:.4f}, V(vsys)-0.01) : 0 }}
Rv3 v3 0 110
C27 v3 0 {c27}
Cvsys vsys 0 {fmt_spice(vsys_nom)}
Rsys vsys 0 2k

.tran {fmt_spice(1e-6 if hotplug_sw else 1e-3)} {tend} uic
.control
set wr_singlescale
run
wrdata out.txt v(vsys) v(v3) v(run) v(sysoff) v(latch) v(vbat) i(vcell) v(bat_gate) v(bat_plus) v(rst_rc)
quit
.endc
.end
"""


def generate_cir_decks(nl: Netlist) -> dict[str, str]:
    """Generate netlist-synced ngspice .cir decks for all 16 scenarios (S1..S16)."""
    cell_ok = "0 0 1m 3.7 100 3.7"
    cell_low = "0 0 1m 3.0 100 3.0"
    cell_rev = "0 0 1m -4.2 100 -4.2"
    no5 = "0 0 100 0"
    tap = "0 0 0.1 0 0.101 1 0.4 1 0.401 0 100 0"
    hold_good = "(V(v3)>2.8 && time>0.35 && time<2.5) ? V(v3) : 0"

    decks: dict[str, str] = {
        "S1": _rev3_power_base_deck(nl, cell_pwl=cell_ok, v5_pwl=no5, key_pwl=tap, hold_expr=hold_good, tend=4.0),
        "S2": _rev3_power_base_deck(nl, cell_pwl=cell_ok, v5_pwl=no5, key_pwl=tap, hold_expr="0", tend=2.0),
        "S3": _rev3_power_base_deck(nl, cell_pwl=cell_ok, v5_pwl=no5, key_pwl="0 0 0.1 0 0.101 1 14 1 14.001 0 100 0", hold_expr="0", tend=16.0),
        "S4": _rev3_power_base_deck(nl, cell_pwl=cell_ok, v5_pwl="0 0 0.5 0 0.501 5 3 5 3.001 0 100 0", key_pwl=no5, hold_expr="0", tend=5.0),
        "S5": _rev3_power_base_deck(nl, cell_pwl=cell_rev, v5_pwl=no5, key_pwl=tap, hold_expr="0", tend=2.0),
        "S6": _rev3_power_base_deck(nl, cell_pwl=cell_rev, v5_pwl="0 0 0.2 0 0.201 5 100 5", key_pwl=no5, hold_expr="0", tend=2.0),
        "S7": _rev3_power_base_deck(nl, cell_pwl="0 0 100 0", v5_pwl="0 0 0.2 0 0.201 5 100 5", key_pwl=no5, hold_expr="0", tend=2.0, r_cell=1e9),
        "S8": _rev3_power_base_deck(nl, cell_pwl=cell_ok, v5_pwl="0 0 0.2 0 0.201 5 100 5", key_pwl=no5, hold_expr="0", tend=2.0),
        "S9": _rev3_power_base_deck(nl, cell_pwl="-4.2", v5_pwl="0 0 0.1 0 0.101 5 100 5", key_pwl=no5, hold_expr="0", tend=0.505, r_cell=0.1, hotplug_sw=True),
        "S10": _rev3_power_base_deck(nl, cell_pwl=cell_low, v5_pwl=no5, key_pwl=tap, hold_expr=hold_good, tend=3.0),
        "S11": _rev3_power_base_deck(nl, cell_pwl=cell_low, v5_pwl=no5, key_pwl="0 0 0.1 0 0.101 1 14 1 14.001 0 100 0", hold_expr="0", tend=15.0),
    }

    # S12: VBUS host handover deck
    decks["S12"] = f"""* S12: rev 3 VBUS host handover & cradle OR-ing
.model PFET pmos (level=1 vto=-0.9 kp=8 lambda=0.01)
.model NFET_BSS nmos (level=1 vto=1.2 kp=0.3)
.model B5819 d (is=30u n=1.1 rs=0.05 cjo=100p bv=40)
.model BAT54 d (is=2u n=1.05 rs=0.9 cjo=10p bv=30)
Ven usb_5v_en 0 PULSE(3.3 0 0.2 1u 1u 10 20)
Vhostn host_n 0 PULSE(0 3.3 0.2 1u 1u 10 20)
Vh5 host_5v 0 DC 4.95
Bu8 host_5v vbus I={{ V(host_n)<1.5 ? (V(host_5v)-V(vbus))/0.085 : 0 }}
C40 vbus 0 {fmt_spice(comp_value(nl, "C40"))}
M8 host_act host_n usb_5v_en usb_5v_en PFET
R35 host_act 0 {fmt_spice(comp_value(nl, "R35"))}
D13 host_act host_hold BAT54
R36 host_hold 0 {fmt_spice(comp_value(nl, "R36"))}
C36 host_hold 0 {fmt_spice(comp_value(nl, "C36"))}
M3 host_off_n host_hold 0 0 NFET_BSS
R9 vbus host_off_n {fmt_spice(comp_value(nl, "R9"))}
M2 vbus_g host_off_n vbus vbus PFET
R7 vbus vbus_g {fmt_spice(comp_value(nl, "R7"))}
R8 vbus_g 0 {fmt_spice(comp_value(nl, "R8"))}
M1 vbus_sw vbus_g vbus vbus PFET
D6 vbus_sw v5in B5819
Vcradle cradle_5v 0 DC 0
D7 cradle_5v v5in B5819
R41 cradle_5v cradle_det {fmt_spice(comp_value(nl, "R41"))}
R42 cradle_det 0 {fmt_spice(comp_value(nl, "R42"))}
C23 v5in 0 {fmt_spice(comp_value(nl, "C23"))}
Rload v5in 0 100k
.tran 1m 1.0 uic
.control
set wr_singlescale
run
wrdata s12.txt v(vbus) v(host_hold) v(vbus_g) v(v5in) v(cradle_det)
quit
.endc
.end
"""

    # S13: Sharp LCD soft-start deck
    r51 = fmt_spice(comp_value(nl, "R51"))
    c42 = fmt_spice(comp_value(nl, "C42"))
    c_vin = fmt_spice(comp_value(nl, "C43"))
    c_p5 = fmt_spice(comp_value(nl, "C44") + comp_value(nl, "C45") + comp_value(nl, "C46"))
    decks["S13"] = f"""* S13: Sharp LCD Q14 soft-start (R51={r51}, C42={c42}) vs U17 3.08 V UVP
.model PFET pmos (level=1 vto=-0.9 kp=8 lambda=0.01)
Vcell bat_plus 0 DC 3.3
Rcell bat_plus vbat 0.22
Cvbat vbat 0 {fmt_spice(effective_rail_cap(nl, "VBAT", 3.3)[0])}
Vpon_n panel_on_n 0 PWL(0 3.3 1m 3.3 1.001m 0 15m 0)
R51 panel_on_n panel_gate {r51}
C42 vbat panel_gate {c42}
M14 panel_vin panel_gate vbat vbat PFET
C43 panel_vin 0 {c_vin}
R52 panel_vin 0 {fmt_spice(comp_value(nl, "R52"))}
Bpass panel_vin panel_5v I={{ max(0, (V(panel_vin)-V(panel_5v)-0.55)/0.5) }}
Bboost panel_vin 0 I={{ (V(panel_vin)>1.8 && V(panel_5v)<5.0) ? min(0.35, 0.35*(5.0-V(panel_5v))/0.5) : 0 }}
Bout 0 panel_5v I={{ (V(panel_vin)>1.8 && V(panel_5v)<5.0) ? 0.85*min(0.35, 0.35*(5.0-V(panel_5v))/0.5)*V(panel_vin)/max(2.5, V(panel_5v)) : 0 }}
Cp5 panel_5v 0 {c_p5}
Rload panel_5v 0 500k
.tran 10u 15m uic
.control
set wr_singlescale
run
wrdata s13.txt v(vbat) v(panel_gate) v(panel_vin) v(panel_5v)
quit
.endc
.end
"""

    # S14: Crystal AC negative-resistance deck
    decks["S14"] = f"""* S14: Y1 (12 MHz) Pierce oscillator small-signal negative resistance
C18 xin 0 {fmt_spice(comp_value(nl, "C18") + 3.5e-12)}
C19 xtal_out 0 {fmt_spice(comp_value(nl, "C19") + 2.0e-12)}
R2 xout xtal_out {fmt_spice(comp_value(nl, "R2"))}
Cpin2 xout 0 3p
Rout xout 0 2k
Rf xin xout 1Meg
G1 xout 0 xin 0 0.010
C0 xin xtal_out 2.5p
Itest xin xtal_out AC 1
.ac dec 20 1Meg 30Meg
.control
run
print real(v(xtal_out)-v(xin))
quit
.endc
.end
"""

    # S15: VBAT_SENSE ADC sampling deck
    c30_val = comp_value(nl, "C30")
    c30_line = f"C30 vbat_sense 0 {fmt_spice(c30_val)}" if c30_val > 0 else "* C30 omitted (DNP)"
    decks["S15"] = f"""* S15: VBAT_SENSE RC divider & RP2350 SAR ADC sampling charge sharing
.model SWADC sw (vt=0.5 vh=0.05 ron=1k roff=1e9)
Vtop vsense_top 0 DC 4.2
R26 vsense_top vbat_sense {fmt_spice(comp_value(nl, "R26"))}
R27 vbat_sense 0 {fmt_spice(comp_value(nl, "R27"))}
{c30_line}
Cstray vbat_sense 0 5p
Vsample clk 0 PULSE(0 1 1m 1n 1n 200n 100m)
Sadc vbat_sense adc_cap clk 0 SWADC
Csamp adc_cap 0 5p
.ic v(vbat_sense)=2.1 v(adc_cap)=0
.tran 20n 1.005m uic
.control
set wr_singlescale
run
wrdata s15.txt v(vbat_sense) v(adc_cap)
quit
.endc
.end
"""

    # S16: U14 Buck + VREG_AVDD AC PSRR deck
    r1 = fmt_spice(comp_value(nl, "R1"))
    c3 = fmt_spice(comp_value(nl, "C3"))
    c106 = fmt_spice(comp_value(nl, "C106"))
    decks["S16"] = f"""* S16: RP2350B VREG_AVDD RC filter AC attenuation (1-3 MHz)
V3v3 v3 0 AC 1
R1 v3 vreg_avdd {r1}
Resr3 vreg_avdd n3 0.015
Lesl3 n3 n3b 0.5n
C3 n3b 0 {c3}
Resr106 vreg_avdd n106 0.030
Lesl106 n106 n106b 0.45n
C106 n106b 0 {c106}
.ac dec 50 1k 20Meg
.control
run
print db(v(vreg_avdd))
quit
.endc
.end
"""
    return decks


def _parse_wrdata(path: Path) -> list[list[float]]:
    """Parse ngspice `set wr_singlescale` output rows."""
    rows: list[list[float]] = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        s = line.strip()
        if not s or s.startswith(("t ", "Index", "*")):
            continue
        try:
            rows.append([float(tok) for tok in s.split()])
        except ValueError:
            continue
    return rows


def verify_ngspice_waveform(sid: str, nl: Netlist, workdir: Path, stdout: str) -> tuple[bool, dict[str, Any]]:
    """Check ngspice transient/AC outputs against scenario pass/fail bounds."""
    v_buck = _buck_vout(nl)
    if sid in {f"S{i}" for i in range(1, 12)}:
        out_file = workdir / "out.txt"
        if not out_file.is_file():
            return False, {"error": "missing out.txt"}
        rows = _parse_wrdata(out_file)
        if not rows:
            return False, {"error": "empty out.txt"}
        # cols: t, vsys, v3, run, sysoff, latch, vbat, icell, bat_gate, bat_plus, rst_rc
        v3_max = max(r[2] for r in rows)
        v3_end = rows[-1][2]
        if sid in ("S1", "S2", "S4", "S10"):
            ok = 2.85 <= v3_max <= 3.45 and v3_end < 0.5
        elif sid in ("S3", "S11"):
            run_low = [r[0] for r in rows if r[0] > 0.5 and r[3] < 0.5]
            ok = bool(run_low) and 5.5 <= (run_low[0] - 0.1) <= 14.0
        elif sid == "S5":
            ok = v3_max < 0.1 and max(abs(r[7]) for r in rows) < 1e-4
        elif sid in ("S6", "S7", "S8"):
            ok = 3.15 <= v3_end <= 3.45 and abs(v3_end - v_buck) < 0.25
        elif sid == "S9":
            q4 = _fet_spec(nl, "Q4")
            ipk = max(abs(r[7]) for r in rows if r[0] >= 0.499)
            ok = ipk <= q4.i_dm
            return ok, {"i_peak_A": round(ipk, 3), "v3_max_V": round(v3_max, 3)}
        else:
            ok = True
        return ok, {"v3_max_V": round(v3_max, 3), "v3_end_V": round(v3_end, 3)}

    if sid == "S12":
        rows = _parse_wrdata(workdir / "s12.txt") if (workdir / "s12.txt").is_file() else []
        if not rows:
            return False, {"error": "missing s12.txt"}
        v5in_after = max(r[4] for r in rows if r[0] > 0.205)
        return v5in_after < 4.35, {"v5in_max_after_release_V": round(v5in_after, 3)}

    if sid == "S13":
        rows = _parse_wrdata(workdir / "s13.txt") if (workdir / "s13.txt").is_file() else []
        if not rows:
            return False, {"error": "missing s13.txt"}
        vmin = min(r[1] for r in rows)
        return vmin > 3.08, {"vbat_min_V": round(vmin, 4)}

    if sid == "S15":
        rows = _parse_wrdata(workdir / "s15.txt") if (workdir / "s15.txt").is_file() else []
        if not rows:
            return False, {"error": "missing s15.txt"}
        vs_pre = rows[0][1]
        vs_min = min(r[1] for r in rows)
        err_lsb = abs(vs_pre - vs_min) / (v_buck / 4096.0)
        return err_lsb <= 0.5, {"adc_droop_LSB": round(err_lsb, 3)}

    if sid in ("S14", "S16"):
        # Parse printed AC table values from ngspice stdout
        vals = [float(m.group(1)) for m in re.finditer(r"^\s*\d+\s+[\d.eE+-]+\s+([-+]?\d+(?:\.\d+)?(?:[eE][-+]?\d+)?)", stdout, re.M)]
        if not vals:
            return False, {"error": f"no AC output rows parsed for {sid}"}
        if sid == "S14":
            rneg_max = max(-v for v in vals)
            return rneg_max >= 250.0, {"max_neg_r_ohm": round(rneg_max, 1)}
        atten_min = min(vals)
        return atten_min <= -40.0, {"min_atten_dB": round(atten_min, 2)}

    return False, {"error": f"unknown scenario {sid}"}


def run_ngspice_decks(decks: dict[str, str], workdir: Path, nl: Netlist | None = None) -> dict[str, Any]:
    """Execute generated .cir decks via `ngspice -b` when available and verify waveform bounds."""
    exe = shutil.which("ngspice")
    if not exe:
        return {"ran": False, "reason": "ngspice binary not found on PATH", "results": {}}
    out: dict[str, Any] = {"ran": True, "binary": exe, "results": {}}
    for sid, src in sorted(decks.items()):
        sub = workdir / sid
        sub.mkdir(parents=True, exist_ok=True)
        cir = sub / f"{sid.lower()}.cir"
        cir.write_text(src, encoding="utf-8")
        proc = subprocess.run([exe, "-b", str(cir)], cwd=sub, capture_output=True, text=True, timeout=60)
        wf_ok = proc.returncode == 0
        wf_metrics: dict[str, Any] = {}
        if wf_ok and nl is not None:
            wf_ok, wf_metrics = verify_ngspice_waveform(sid, nl, sub, proc.stdout)
        out["results"][sid] = {
            "returncode": proc.returncode,
            "passed": wf_ok,
            "metrics": wf_metrics,
            "stderr_tail": proc.stderr.strip().splitlines()[-5:],
        }
    return out


# ---------------------------------------------------------------------------
# Verdict Assembly & CLI
# ---------------------------------------------------------------------------


def build_verdict(
    nl: Netlist,
    *,
    run_ngspice: bool | None = None,
    require_ngspice: bool = False,
    emit_cir_dir: Path | None = None,
) -> dict[str, Any]:
    """Run parity checks, physics verification, deck generation, and emit Seam S2 SimVerdict."""
    parity_errors = verify_rev3_netlist_parity(nl)
    missing_part = any(e.startswith("Missing ") for e in parity_errors)
    decks = {} if missing_part else generate_cir_decks(nl)
    if emit_cir_dir is not None and decks:
        emit_cir_dir.mkdir(parents=True, exist_ok=True)
        for sid, src in decks.items():
            (emit_cir_dir / f"{sid.lower()}.cir").write_text(src, encoding="utf-8")

    scenarios = {} if missing_part else evaluate_all_scenarios(nl)
    ngspice_exe = shutil.which("ngspice")
    ngspice_report: dict[str, Any] = {"ran": False, "available": bool(ngspice_exe)}
    should_run = bool(ngspice_exe) if run_ngspice is None else run_ngspice

    if (should_run or require_ngspice) and decks:
        if not ngspice_exe:
            if require_ngspice:
                raise RuntimeError("ngspice is required (--require-ngspice) but not installed")
        else:
            with tempfile.TemporaryDirectory() as tmp:
                ngspice_report = run_ngspice_decks(decks, Path(tmp), nl=nl)
                ngspice_report["available"] = True
    elif require_ngspice and not ngspice_exe:
        raise RuntimeError("ngspice is required (--require-ngspice) but not installed")

    failed = [sid for sid, res in scenarios.items() if not res["passed"]]
    if ngspice_report.get("ran"):
        for sid, ng in ngspice_report.get("results", {}).items():
            if not ng.get("passed", False) and sid not in failed:
                failed.append(sid)

    warnings = [w for res in scenarios.values() for w in res.get("warnings", [])]
    overall_passed = (len(parity_errors) == 0) and (len(failed) == 0) and (len(scenarios) == 16)
    engine_name = "ngspice" if ngspice_report.get("ran") else "analytic+netlist-parity"
    blocks_rollup = [
        {
            "block_id": sid,
            "name": res.get("name", sid),
            "status": "pass" if res.get("passed") else "fail",
            "metrics": res.get("metrics", {}),
            "warnings": res.get("warnings", []),
        }
        for sid, res in scenarios.items()
    ]

    return {
        "format": 1,
        "schema": SCHEMA_VERSION,
        "seam": "S2",
        "engine": engine_name,
        "verdict": "pass" if overall_passed else "fail",
        "board_revision": "rev3",
        "netlist_path": str(nl.path),
        "netlist_sha256": nl.sha256,
        "component_count": len(nl.components),
        "net_count": len(nl.nets),
        "injected_fault": nl.meta.get("injected_fault"),
        "ngspice_available": bool(ngspice_exe),
        "ngspice": ngspice_report,
        "parity_ok": len(parity_errors) == 0,
        "parity_errors": parity_errors,
        "overall_passed": overall_passed,
        "failed_scenarios": failed,
        "warnings": warnings,
        "blocks": blocks_rollup,
        "scenarios": scenarios,
    }


def verify_fixture(fixture_path: Path) -> tuple[bool, dict[str, Any]]:
    """Execute rev3_decks.py against a paired must-pass / must-fail fixture specification."""
    spec = json.loads(fixture_path.read_text(encoding="utf-8"))
    repo_root = HERE.parents[2]
    net_path = repo_root / spec.get("netlist", "hw/calc-board/calc-board.net")
    nl = parse_netlist(net_path)
    fault_id = spec.get("inject_fault")
    if fault_id:
        inject_fault(nl, fault_id)
    verdict = build_verdict(nl)
    expect_pass = bool(spec["expect_pass"])
    ok = verdict["overall_passed"] == expect_pass
    for sid in spec.get("expect_fail_scenarios", []):
        if sid not in verdict["failed_scenarios"]:
            ok = False
    return ok, verdict


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(description="Calc board rev 3 pre-layout SPICE deck & physics verifier (Seam S2).")
    ap.add_argument("--netlist", type=Path, default=DEFAULT_NETLIST, help="Path to KiCad .net file")
    ap.add_argument("--out", type=Path, help="Write SimVerdict.json to path (or '-' for stdout)")
    ap.add_argument("--emit-cir", type=Path, help="Directory to write generated S1..S16 .cir decks")
    ap.add_argument("--inject-fault", choices=FAULT_IDS, help="Inject a negative-control fault")
    ap.add_argument("--list-faults", action="store_true", help="Print supported negative-control fault IDs and exit")
    ap.add_argument("--run-ngspice", action="store_true", default=None, help="Run generated .cir decks with ngspice if present (default: auto-detect)")
    ap.add_argument("--no-ngspice", action="store_false", dest="run_ngspice", help="Skip ngspice execution even if installed")
    ap.add_argument("--require-ngspice", action="store_true", help="Fail if ngspice binary is missing")
    ap.add_argument("--fixture", type=Path, help="Validate a paired control fixture JSON")
    ap.add_argument("--check", action="store_true", help="Exit 1 if SimVerdict overall_passed is false")
    args = ap.parse_args(argv)

    if args.list_faults:
        for fid in FAULT_IDS:
            print(fid)
        return 0

    if args.fixture:
        ok, verdict = verify_fixture(args.fixture)
        if args.out:
            payload = json.dumps(verdict, indent=2) + "\n"
            if str(args.out) == "-":
                sys.stdout.write(payload)
            else:
                args.out.write_text(payload, encoding="utf-8")
        print(f"fixture {args.fixture.name}: {'OK' if ok else 'FAIL'} (overall_passed={verdict['overall_passed']}, failed={verdict['failed_scenarios']})")
        return 0 if ok else 1

    nl = parse_netlist(args.netlist)
    if args.inject_fault:
        inject_fault(nl, args.inject_fault)

    verdict = build_verdict(
        nl,
        run_ngspice=args.run_ngspice,
        require_ngspice=args.require_ngspice,
        emit_cir_dir=args.emit_cir,
    )

    payload = json.dumps(verdict, indent=2) + "\n"
    if args.out:
        if str(args.out) == "-":
            sys.stdout.write(payload)
        else:
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(payload, encoding="utf-8")
    else:
        print(
            f"rev3_decks: passed={verdict['overall_passed']} "
            f"({len(verdict['scenarios'])} scenarios, {len(verdict['failed_scenarios'])} failed, "
            f"{len(verdict['warnings'])} warnings, ngspice={verdict['ngspice_available']})"
        )
        for sid, res in verdict["scenarios"].items():
            mark = "OK  " if res["passed"] else "FAIL"
            print(f"  {mark} {sid:4s} {res['name']}")

    if args.check and not verdict["overall_passed"]:
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
