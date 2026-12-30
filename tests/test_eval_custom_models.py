"""The suite `evaltest` of T-009: the gates, lineage, and states of the custom models over synthetic results, and over the committed ones."""

from __future__ import annotations

import copy
import json
import sys
import unittest
from pathlib import Path
from typing import Any, Callable

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts"))
import eval_custom_models as judge  # noqa: E402

Json = dict[str, Any]
CONFIG, LIMITS = judge.read(judge.EVAL), judge.read(judge.LIMITS)
CANDIDATES = judge.read(judge.CANDIDATES)
ENTRIES = {str(entry["name"]): entry for entry in judge.read(judge.MANIFEST)["entries"]}
TRAINED = {"2": "trained", "3": "trained"}
# The candidates that ARCHITECTURE.md names for a base, teacher, or dataset of the custom models.
NAMED = ["Qwen3-VL-2B-Instruct", "Qwen2-0.5B", "CAD-Recode", "cadrille", "ConCAD", "arXiv 2410.03417", "ADSKAILab/Zero-To-CAD", "OpenRealCAD", "TRELLIS v1", "MDT-dist", "TripoSR"]


def limit(name: str) -> float:
    return judge.limit(LIMITS, name)


COUNT = int(limit("split_objects_min"))


def solids(error: float, closed: int = COUNT) -> list[Json]:
    return [{"object": f"held-{at}", "output": True, "surface_error": error, "closed_before_repair": at < closed, "closed_after_repair": True} for at in range(COUNT)]


def parts(overlap: float, failures: int = 0) -> list[Json]:
    return [{"object": f"held-{at}", "shape": f"shape-{at}", "kind": "photograph", "output": True, "compiled_first": at >= failures, "compiled_retried": True, "overlap": overlap} for at in range(COUNT)]


def lineage(phase: str, tier: str) -> Json:
    return {
        "base": "base", "teachers": ["teacher"], "datasets": ["set"], "parent": f"{phase}-parent" if tier == "mobile" else "none", "distillation": "run-1", "reinforcement": "run-2" if phase == "3" else "none",
        "eval": judge.digest(judge.EVAL), "limits": judge.digest(judge.LIMITS), "files": {"set": ["pack.bin"], "base": ["base.bin"], "teacher": ["teacher.bin"]},
    }


def result(phase: str, tier: str) -> Json:
    """A checkpoint that passes every gate."""
    gain = {"desktop": 2, "mobile": 1, "parent": 1}[tier]
    split: Json
    if phase == "2":
        # Each further tier halves the error that is left.
        split = {"objects": solids(limit("field_error_max") / 2**gain), "phase1": solids(limit("field_error_max") * 2)}
    else:
        floor = limit("cad_iou_min")
        split = {"objects": parts(floor + 0.05 * gain), "phase1": parts(floor / 2, 5), "before_reinforcement": parts(floor / 2, 5)}
    return {
        "digest": f"{phase}-{tier}", "name": f"{phase}-{tier}", "phase": phase, "kind": "dino", "tier": tier, "format": "P2SW", "bytes": int(limit("mobile_weight_max")) - 1, "peak": int(limit("inflight_cap")),
        "tensors": [{"name": "layer", "precision": "int4-32" if tier == "mobile" else "fp16", "multiplied": True}, {"name": "bias", "precision": "fp16", "multiplied": False}],
        "encoder": {"declared": 1000, "counted": 1000}, "configuration": CONFIG["configuration"], "splits": {name: copy.deepcopy(split) for name in CONFIG["phases"][phase]["splits"]}, "held_out_digest": "held-out", "lineage": lineage(phase, tier),
        "training": {
            "objects": ["taught-1", "taught-2"], "photographs": 100, "log": {"base": "base", "teachers": ["teacher"], "datasets": ["set"], "opened": ["pack.bin", "base.bin", "teacher.bin"]},
            "distillation": {"weights_before": "a", "weights_after": "b", "loss_before": 1.0, "loss_after": 1.0 - limit("train_gain_min") - 0.01},
            "reinforcement": {"weights_before": "b", "weights_after": "c", "reward_before": 0.5, "reward_after": 0.5 + limit("reward_gain_min") + 0.01, "reward_of_valid": 0.8, "reward_of_invalid": 0.0},
        },
    }


def family(phase: str) -> list[Json]:
    return [result(phase, tier) for tier in ("parent", "mobile", "desktop")]


def objects(own: Json) -> list[tuple[str, list[Json]]]:
    return [(name, split["objects"]) for name, split in own["splits"].items()]


class EvalTest(unittest.TestCase):
    def status(self, results: list[Json], digest: str, states: dict[str, str] = TRAINED) -> tuple[str, list[str]]:
        return judge.judged(results, CONFIG, LIMITS, states)[digest]

    def misses(self, phase: str, tier: str, change: Callable[[Json], object], reason: str, states: dict[str, str] = TRAINED) -> None:
        """A change of a passing checkpoint keeps it from promotion for this reason, and leaves the Phase 1 route active."""
        results = family(phase)
        own = next(one for one in results if one["tier"] == tier)
        change(own)
        status, missed = self.status(results, own["digest"], states)
        self.assertEqual(status, "not promoted")
        self.assertTrue(any(reason in one for one in missed), missed)
        statuses = judge.judged([own], CONFIG, LIMITS, states)
        self.assertEqual(judge.active(phase, [own], statuses, "desktop"), "phase1")

    def promotes(self, phase: str) -> None:
        results = family(phase)
        for tier in ("mobile", "desktop"):
            self.assertEqual(self.status(results, f"{phase}-{tier}"), ("promoted", []))
        statuses = judge.judged(results, CONFIG, LIMITS, TRAINED)
        self.assertEqual(judge.active(phase, results, statuses, "desktop"), f"{phase}-desktop")
        self.assertEqual(judge.active(phase, results, statuses, "mobile"), f"{phase}-mobile")

    def test_phase2_gate_logic(self) -> None:
        self.promotes("2")
        change: Callable[[Json], object]

        def every(**values: object) -> Callable[[Json], object]:
            return lambda own: [one.update(values) for _, held in objects(own) for one in held]

        self.misses("2", "mobile", every(surface_error=limit("field_error_max") * 1.01), "field_error_max")
        # One more open output than the rate allows, which a repair closes.
        allowed = int((1 - limit("field_closed_min")) * COUNT)
        change = lambda own: [one.update(closed_before_repair=False) for _, held in objects(own) for one in held[: allowed + 1]]
        self.misses("2", "mobile", change, "field_closed_min")
        change = lambda own: [split.update(phase1=solids(split["objects"][0]["surface_error"])) for split in own["splits"].values()]
        self.misses("2", "mobile", change, "against the Phase 1 route")
        self.misses("2", "mobile", lambda own: own["training"]["objects"].append("held-3"), "shared with training")
        self.misses("2", "mobile", lambda own: [held.pop() for _, held in objects(own)], "split_objects_min")
        self.misses("2", "mobile", lambda own: None, "split-unfilled", {"2": "split-unfilled", "3": "trained"})

    def test_phase3_gate_logic(self) -> None:
        self.promotes("3")
        # Baselines without a failure are no obstacle for a candidate without one.
        results = family("3")
        for own in results:
            for split in own["splits"].values():
                split["phase1"], split["before_reinforcement"] = parts(0.4), parts(0.4)
        self.assertEqual(self.status(results, "3-mobile")[0], "promoted")
        allowed = int(limit("cad_invalid_max") * COUNT)
        for name in CONFIG["phases"]["3"]["splits"]:

            def on(change: Callable[[Json], object], name: str = name) -> Callable[[Json], object]:
                return lambda own: change(own["splits"][name])

            self.misses("3", "mobile", on(lambda split: split.update(objects=parts(0.99, allowed + 1))), f"{name}: cad_invalid_max")
            # The first decodes fail and only their retries compile, so neither the rate nor the overlap counts them.
            self.misses("3", "mobile", on(lambda split: split.update(objects=parts(limit("cad_iou_min") + 0.01, allowed))), f"{name}: cad_iou_min")
            self.misses("3", "mobile", on(lambda split: split.update(objects=parts(limit("cad_iou_min") - 0.01))), f"{name}: cad_iou_min")
            self.misses("3", "mobile", on(lambda split: split.update(phase1=parts(0.99))), f"{name}: overlap against the Phase 1 route")
            self.misses("3", "mobile", on(lambda split: split.update(before_reinforcement=parts(0.99))), f"{name}: overlap against the checkpoint before")
            fewer = lambda split: split.update(objects=parts(0.99, 2), before_reinforcement=parts(0.4, 1))
            self.misses("3", "mobile", on(fewer), f"{name}: compilation against the checkpoint before")
            self.misses("3", "mobile", on(lambda split: split["objects"][0].update(kind="render")), f"{name}: an entry is no photograph")
        self.misses("3", "mobile", lambda own: own["training"].update(photographs=0), "no real photograph")
        self.misses("3", "mobile", lambda own: own["training"]["objects"].append("held-0"), "shared with training")
        self.misses("3", "mobile", lambda own: own["training"]["objects"].append("shape-0"), "shared with training")

    def test_scoring(self) -> None:
        # An object without an output has an error of D and is open, whoever made it.
        lost = solids(0.0)
        lost[0] = {"object": "held-0", "output": False}
        self.assertEqual(judge.scored(solids(0.0) + lost[:1])["surface_error"], 1 / (COUNT + 1))
        found = judge.scored(list(reversed(lost)))
        self.assertEqual((found["surface_error"], found["closed"]), (1 / COUNT, 1 - 1 / COUNT))
        # A failed compilation shares nothing, whatever partial solid it left.
        found = judge.scored(parts(0.8, COUNT // 2))
        self.assertAlmostEqual(found["overlap"], 0.4)
        self.assertEqual(found["compilation"], 0.5)
        with self.assertRaises(judge.Rejected):
            judge.scored([])

    def test_size_gate(self) -> None:
        self.misses("2", "mobile", lambda own: own.update(bytes=int(limit("mobile_weight_max"))), "mobile_weight_max")

    def test_format_gate(self) -> None:
        self.misses("2", "mobile", lambda own: own.update(format="GGUF"), "format")
        for precision in ("fp16", "int8", "fp32"):
            self.misses("3", "mobile", lambda own, precision=precision: own["tensors"][0].update(precision=precision), "format: layer")
        self.misses("3", "mobile", lambda own: own["tensors"][1].update(precision="fp64"), "format: bias")

    def test_peak_gate(self) -> None:
        self.misses("2", "mobile", lambda own: own.update(peak=int(limit("inflight_cap")) + 1), "inflight_cap")
        self.misses("2", "mobile", lambda own: own.update(peak=None), "inflight_cap")

    def test_loss_gate(self) -> None:
        results = family("3")
        floor, most = limit("cad_iou_min"), limit("mobile_loss_max")
        for share, wanted in ((most * 0.9, "promoted"), (most * 1.1, "not promoted")):
            results[0]["splits"]["multi-view"]["objects"] = parts((floor + 0.05) / (1 - share))
            self.assertEqual(self.status(results, "3-mobile")[0], wanted, share)
        self.misses("3", "mobile", lambda own: own.update(configuration={}), "another configuration")
        alone = [result("3", "mobile")]
        self.assertIn("mobile_loss_max: there is no FP16 parent", self.status(alone, "3-mobile")[1])

    def test_mixed_result_fails(self) -> None:
        # A tie in compilation counts only where the mobile tier has no failure.
        self.promotes("3")
        for name in CONFIG["phases"]["3"]["splits"]:
            results = family("3")
            results[2]["splits"][name]["objects"] = parts(limit("cad_iou_min") + 0.05)
            self.assertIn(f"{name}: overlap against the mobile tier", self.status(results, "3-desktop")[1])
            results = family("3")
            for own in results:
                own["splits"][name]["objects"] = parts(limit("cad_iou_min") + 0.2 + (0.05 if own["tier"] == "desktop" else 0.0), 3)
            self.assertIn(f"{name}: compilation against the mobile tier", self.status(results, "3-desktop")[1])

    def test_encoder_gate(self) -> None:
        most = int(limit("encoder_params_max"))
        for tier in ("mobile", "desktop"):
            self.misses("2", tier, lambda own: own.update(encoder={"declared": most, "counted": most}), "encoder_params_max")
            self.misses("3", tier, lambda own: own.update(encoder={"declared": 999, "counted": 1000}), "declared parameters")

    def test_lineage_manifest(self) -> None:
        digests = judge.digest(judge.EVAL), judge.digest(judge.LIMITS)

        def faults(own: Json, entry: Json | None = None) -> list[str]:
            return judge.lineage_faults(own, entry, *digests)

        for phase in ("2", "3"):
            for tier in ("mobile", "desktop"):
                self.assertEqual(faults(result(phase, tier)), [])
        baseline = result("3", "desktop")
        baseline["kind"], baseline["lineage"]["reinforcement"] = "baseline", "none"
        self.assertEqual(faults(baseline), [])
        self.assertEqual(self.status([baseline], baseline["digest"]), ("baseline", []))
        for key, reason in (("base", "no base"), ("teachers", "no teacher"), ("datasets", "no dataset"), ("parent", "no FP16 parent"), ("distillation", "no distillation"), ("reinforcement", "no reinforcement"), ("eval", "eval.json"), ("limits", "limits.json")):
            own = result("3", "mobile")
            own["lineage"][key] = ""
            self.assertTrue(any(reason in fault for fault in faults(own)), key)
        own = result("3", "mobile")
        own["training"]["log"]["opened"].append("other.bin")
        self.assertIn("no listed item holds other.bin, which the run opened", faults(own))
        entry = {"base": "base", "teachers": ["teacher"], "datasets": ["set"]}
        self.assertEqual(faults(result("3", "mobile"), entry), [])
        for key in entry:
            self.assertTrue(faults(result("3", "mobile"), {**entry, key: ["other"]}), key)
            own = result("3", "mobile")
            own["training"]["log"][key] = ["other"]
            self.assertTrue(faults(own), key)

    def test_candidates_submitted(self) -> None:
        self.assertEqual(judge.candidate_faults(CANDIDATES, ENTRIES, NAMED), [])
        fewer = copy.deepcopy(CANDIDATES)
        del fewer["phases"]["3"]["teacher"][1:]
        self.assertIn("phase 3 has fewer than two candidates for its teacher", judge.candidate_faults(fewer, ENTRIES, NAMED))
        self.assertTrue(judge.candidate_faults(CANDIDATES, {}, NAMED))
        unnamed = copy.deepcopy(CANDIDATES)
        for roles in unnamed["phases"].values():
            for role in judge.ROLES:
                for one in roles[role]:
                    one.pop("named", None)
        self.assertIn("OpenRealCAD is no candidate", judge.candidate_faults(unnamed, ENTRIES, NAMED))

    def test_phase_states(self) -> None:
        cleared = {"clearance": {"territory": {"verdict": "cleared"}, "commercial": {"verdict": "cleared"}}}
        research = {"clearance": {"territory": {"verdict": "cleared"}, "commercial": {"verdict": "excluded", "term": "NonCommercial"}}}
        roles = {"base": [{"name": "base"}], "teacher": [{"name": "teacher"}], "dataset": [{"name": "set"}]}
        candidates, full = {"phases": {"2": roles}}, {"sparse-view": COUNT}
        state = lambda entries, published: judge.phase_state("2", candidates, entries, published, LIMITS)
        entries = {"base": cleared, "teacher": cleared, "set": research}
        self.assertEqual(state(entries, full)[0], "trained")
        self.assertEqual(state(entries, {"sparse-view": COUNT - 1})[0], "split-unfilled")
        # A teacher whose territory is clean still needs commercial terms, and a dataset does not.
        found = state({**entries, "teacher": research}, full)
        self.assertEqual((found[0], found[1]["teacher"]), ("role-uncleared", {"teacher": "NonCommercial"}))
        published = {"2": full}
        for entries, count in ((entries, COUNT), (entries, COUNT - 1), ({**entries, "teacher": research}, COUNT)):
            own = {"sparse-view": count}
            name, rejected = state(entries, own)
            for declared in ("trained", "split-unfilled", "role-uncleared"):
                report = {"phases": {"2": {"state": declared, "rejected": rejected}}, "checkpoints": {}, "active": {"2": {"desktop": "phase1", "mobile": "phase1"}}}
                faults = judge.report_faults(report, candidates, entries, {"2": own}, LIMITS)
                self.assertEqual(faults == [], declared == name, (declared, name, faults))
        del published
        # The committed splits and records.
        for phase, told in CONFIG["phases"].items():
            counts = {name: len(set(split["objects"])) for name, split in told["splits"].items()}
            self.assertEqual(judge.phase_state(phase, CANDIDATES, ENTRIES, counts, LIMITS)[0], "trained")

    def test_report_reproduced(self) -> None:
        self.assertTrue(judge.REPORT.is_file(), "reports/custom_models.json is written once the models are evaluated")
        report = json.loads(judge.REPORT.read_text(encoding="utf-8"))
        self.assertEqual(report["inputs"]["eval"], judge.digest(judge.EVAL))
        self.assertEqual(report["inputs"]["limits"], judge.digest(judge.LIMITS))


if __name__ == "__main__":
    unittest.main()
