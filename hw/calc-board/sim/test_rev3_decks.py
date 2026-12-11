#!/usr/bin/env python3
"""Unit & negative-control verification suite for rev3_decks.py (H-SIM-1 / Seam S2)."""

from __future__ import annotations

import json
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[2]
sys.path.insert(0, str(HERE))

import rev3_decks  # noqa: E402


class Rev3DecksTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls) -> None:
        cls.nl = rev3_decks.parse_netlist()
        cls.verdict = rev3_decks.build_verdict(cls.nl, run_ngspice=False)

    def test_netlist_counts_and_parity(self) -> None:
        self.assertEqual(len(self.nl.components), 284)
        self.assertEqual(len(self.nl.nets), 161)
        self.assertTrue(self.verdict["parity_ok"], self.verdict["parity_errors"])
        self.assertEqual(self.verdict["schema"], "calc-board.sim-verdict.v1")
        self.assertEqual(self.verdict["seam"], "S2")

    def test_must_pass_all_16_scenarios(self) -> None:
        self.assertTrue(self.verdict["overall_passed"], self.verdict["failed_scenarios"])
        self.assertEqual(len(self.verdict["scenarios"]), 16)
        self.assertEqual(self.verdict["failed_scenarios"], [])
        for idx in range(1, 17):
            sid = f"S{idx}"
            self.assertIn(sid, self.verdict["scenarios"])
            self.assertTrue(self.verdict["scenarios"][sid]["passed"], sid)

    def test_paired_eval_fixtures_pass_and_fail(self) -> None:
        fix_dir = REPO / "docs" / "evals" / "fixtures" / "calc-board-spice-sim"
        pass_fix = fix_dir / "pass-rev3-golden.json"
        ok, verdict = rev3_decks.verify_fixture(pass_fix)
        self.assertTrue(ok)
        self.assertTrue(verdict["overall_passed"])

        fail_fixtures = sorted(fix_dir.glob("fail-*.json"))
        self.assertEqual(len(fail_fixtures), 5)
        for fpath in fail_fixtures:
            ok, f_verdict = rev3_decks.verify_fixture(fpath)
            self.assertTrue(ok, f"{fpath.name} failed expectation: {f_verdict['failed_scenarios']}")
            self.assertFalse(f_verdict["overall_passed"], f"{fpath.name} unexpectedly passed!")

    def test_all_five_injected_faults_must_fail_via_cli(self) -> None:
        expected_targets = {
            "s9_undersized_fet_soa": "S9",
            "lcd_fast_turnon_uvp_trip": "S13",
            "crystal_excess_esr_stall": "S14",
            "buck_wrong_fb_divider": "S16",
            "adc_missing_c30_cap": "S15",
        }
        with tempfile.TemporaryDirectory() as tmp:
            for fid, target_sid in expected_targets.items():
                out_json = Path(tmp) / f"{fid}.json"
                proc = subprocess.run(
                    [
                        sys.executable,
                        str(HERE / "rev3_decks.py"),
                        "--inject-fault",
                        fid,
                        "--no-ngspice",
                        "--out",
                        str(out_json),
                        "--check",
                    ],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(proc.returncode, 1, f"Fault {fid} did not exit 1")
                data = json.loads(out_json.read_text(encoding="utf-8"))
                self.assertFalse(data["overall_passed"])
                self.assertIn(target_sid, data["failed_scenarios"], f"{fid} missed {target_sid}")

    def test_netlist_drift_detected_from_modified_net_file(self) -> None:
        raw = (REPO / "hw" / "calc-board" / "calc-board.net").read_text(encoding="utf-8")
        # Mutate R15 from 453k 1% to 100k 1% in a temp netlist outside hw/
        mutated = raw.replace('(ref "R15")\n      (value "453k 1%")', '(ref "R15")\n      (value "100k 1%")')
        self.assertNotEqual(raw, mutated)
        with tempfile.TemporaryDirectory() as tmp:
            net_copy = Path(tmp) / "drifted.net"
            net_copy.write_text(mutated, encoding="utf-8")
            nl_drift = rev3_decks.parse_netlist(net_copy)
            v_drift = rev3_decks.build_verdict(nl_drift, run_ngspice=False)
            self.assertFalse(v_drift["overall_passed"])
            self.assertIn("S16", v_drift["failed_scenarios"])
            self.assertAlmostEqual(v_drift["scenarios"]["S16"]["metrics"]["v_out_nom_V"], 1.2, places=2)

            # Also verify missing critical netlist part fails parity_ok
            broken = raw.replace('(ref "R132")', '(ref "R999")')
            net_broken = Path(tmp) / "broken.net"
            net_broken.write_text(broken, encoding="utf-8")
            v_broken = rev3_decks.build_verdict(rev3_decks.parse_netlist(net_broken), run_ngspice=False)
            self.assertFalse(v_broken["parity_ok"])
            self.assertFalse(v_broken["overall_passed"])

    def test_cir_deck_generation_and_no_1m_milliohm_trap(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            cir_dir = Path(tmp) / "cir"
            rev3_decks.build_verdict(self.nl, run_ngspice=False, emit_cir_dir=cir_dir)
            cirs = sorted(cir_dir.glob("*.cir"))
            self.assertEqual(len(cirs), 16)
            for p in cirs:
                txt = p.read_text(encoding="utf-8")
                self.assertIn(".end", txt)
                for bad in (" 1M\n", " 1M ", " 4.7M\n", " 4.7M "):
                    self.assertNotIn(bad, txt, f"{p.name} has SPICE milliohm trap {bad!r}")
            s1_txt = (cir_dir / "s1.cir").read_text(encoding="utf-8")
            self.assertIn("R101 vbat bat_gate 470k", s1_txt)
            self.assertIn("R24 c_tap rst_rc 1Meg", s1_txt)
            s15_txt = (cir_dir / "s15.cir").read_text(encoding="utf-8")
            self.assertIn("C30 vbat_sense 0 100n", s15_txt)

    def test_ngspice_waveform_verifier_and_missing_binary_handling(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            wdir = Path(tmp)
            # Synthetic S13 pass vs fail waveform
            (wdir / "s13.txt").write_text("0.001 3.30 3.30 0.0 0.0\n0.002 3.16 1.2 2.9 4.8\n", encoding="utf-8")
            ok, metrics = rev3_decks.verify_ngspice_waveform("S13", self.nl, wdir, "")
            self.assertTrue(ok)
            self.assertEqual(metrics["vbat_min_V"], 3.16)

            (wdir / "s13.txt").write_text("0.001 3.30 3.30 0.0 0.0\n0.002 2.85 0.1 2.9 4.8\n", encoding="utf-8")
            ok_bad, _ = rev3_decks.verify_ngspice_waveform("S13", self.nl, wdir, "")
            self.assertFalse(ok_bad)

            # Synthetic S16 AC table
            ok_ac, m_ac = rev3_decks.verify_ngspice_waveform("S16", self.nl, wdir, " 0 1.500000e+06 -58.01\n")
            self.assertTrue(ok_ac)
            self.assertAlmostEqual(m_ac["min_atten_dB"], -58.01, places=2)

        if not shutil.which("ngspice"):
            with self.assertRaises(RuntimeError):
                rev3_decks.build_verdict(self.nl, require_ngspice=True)


if __name__ == "__main__":
    unittest.main()
