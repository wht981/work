"""Offline, disposable repositories only."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

from rehearsal import engine
from rehearsal.repository import environment


class Rehearsal(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.repo = self.root / "repo"
        self.state = self.root / "state"
        self.repo.mkdir()
        work = patch.object(engine.plan, "work", return_value=None)
        work.start()
        self.addCleanup(work.stop)
        old = Path.cwd()
        os.chdir(self.repo)
        self.addCleanup(os.chdir, old)
        # A Git alias in a linked worktree exports repository selectors.
        # Start from an allowlist before the first Git subprocess, even init.
        env = patch.dict(os.environ, environment(self.root), clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.git("init", "-q", "-b", "main")
        self.git("config", "user.email", "test@example.invalid")
        self.git("config", "user.name", "Test")
        Path("message").write_text("base\n")
        self.base = self.commit()
        self.a, self.b = "test/1-left", "test/2-right"
        self.candidate(self.a, "left")
        self.candidate(self.b, "right")

    def git(self, *args):
        return subprocess.check_output(["git", *args], text=True).strip()

    def commit(self):
        self.git("add", ".")
        self.git("commit", "-qm", "test")
        return self.git("rev-parse", "HEAD")

    def candidate(self, branch, path, value="yes"):
        self.git("switch", "-qc", branch, "main")
        Path(path).write_text(value)
        task = Path(f"engineering/tasks/{branch}.json")
        task.parent.mkdir(exist_ok=True, parents=True)
        task.write_text(json.dumps(dict(
            branch=branch, issue=int(branch.split("/")[1].split("-")[0]),
            base=self.base, depends=[self.base], owner="fixture", scope=[path],
            status="ready", goal="demo", acceptance="test", evidence="fixture",
            risks="offline", next="review")))
        return self.commit()

    def run_plan(self, *branches, **options):
        return engine.run(self.state, list(branches), **options)

    def test_conflict(self):
        c = "test/3-conflict"
        self.candidate(c, "left", "no")
        report = self.run_plan(self.a, c)
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["checks"][-1]["paths"], ["left"])
        self.assertNotIn("preview", report)

    def test_static_untrusted_dedup_and_order(self):
        Path("dirty").write_text("not selected")
        refs = self.git("show-ref")
        with patch.object(engine.validation, "run_command", side_effect=AssertionError):
            result = self.run_plan(self.b, self.a, self.b, after=[self.b + "=" + self.a])
        self.assertEqual([x["branch"] for x in result["candidates"]], [self.a, self.b])
        self.assertEqual(result["status"], "incomplete")
        self.assertEqual(result["checks"][2]["status"], "passed")
        self.assertEqual(result["checks"][-1]["reason"], "tree-not-trusted")
        with self.assertRaises(ValueError):
            engine.rebuild(self.state, self.root / "preview")
        with patch.object(engine.validation, "compose", side_effect=AssertionError):
            self.assertTrue(self.run_plan(self.b, self.a, after=[self.b + "=" + self.a])["reused"])
        updated = self.run_plan(self.a, self.b, force=True)
        self.assertEqual(updated["combinationSha"], result["combinationSha"])
        self.assertEqual(refs, self.git("show-ref"))
        self.assertEqual(Path("dirty").read_text(), "not selected")
        self.assertFalse(list(self.state.glob("git-*")))

    def test_frozen_replay_after_updates(self):
        first = self.run_plan(self.a, self.b)
        Path("right").write_text("new")
        self.commit()
        self.assertEqual(engine.check(self.state)["status"], "stale")
        replay = engine.rebuild(self.state)
        self.assertEqual(replay["combinationSha"], first["combinationSha"])
        changed = self.run_plan(self.a, self.b)
        self.assertEqual([c["reused"] for c in changed["individual"]], [True, False])
        self.assertNotEqual(first["treeSha"], changed["treeSha"])
        self.git("switch", "-q", "main")
        Path("new").write_text("base")
        self.commit()
        self.assertEqual(engine.check(self.state)["status"], "stale")
        changed = self.run_plan(self.a, self.b)
        self.assertFalse(any(c["reused"] for c in changed["individual"]))

    def test_interruption_and_tamper(self):
        with patch.object(engine.validation, "inspect", side_effect=KeyboardInterrupt):
            with self.assertRaises(KeyboardInterrupt):
                self.run_plan(self.a)
        self.assertFalse(list(self.state.glob("git-*")))
        interrupted = engine.check(self.state)
        self.assertEqual(interrupted["checks"][-1]["name"], "interrupted")
        self.assertEqual(engine.rebuild(self.state)["treeSha"], interrupted["treeSha"])
        self.assertNotIn("reused", self.run_plan(self.a))
        report = self.state / "report.json"
        report.write_text(json.dumps(dict(interrupted, status="passed")))
        with self.assertRaises(ValueError):
            engine.rebuild(self.state, self.root / "pair")

    def test_missing_cycle_and_unsafe_paths(self):
        report = self.run_plan(self.a, "fix/5-unavailable")
        self.assertTrue(report["pending"])
        self.assertEqual(report["status"], "incomplete")
        cycle = self.run_plan(self.a, self.b, after=[self.a + "=" + self.b, self.b + "=" + self.a])
        self.assertEqual(cycle["status"], "incomplete")
        self.assertTrue(cycle["pending"])
        with self.assertRaises(ValueError):
            engine.run(self.repo / "state", [self.a])
        with self.assertRaises(ValueError):
            self.run_plan("-c")
        self.git("switch", "-qc", "test/5-unclaimed")
        self.assertIn("missing ready", self.run_plan("test/5-unclaimed")["pending"][0])

    def test_symlink_and_wrong_trust(self):
        Path("link").symlink_to("message")
        self.commit()
        tree = self.run_plan(self.b)["treeSha"]
        for token in ("0" * 40, tree):
            self.run_plan(self.b)
            with self.assertRaises(ValueError):
                self.run_plan(self.b, trusted=token)
            self.assertEqual(engine.check(self.state)["status"], "incomplete")
        self.assertFalse(list(self.state.glob("suite-*")))

    def test_real_offline_suite_singles_green_pair_red_and_preview(self):
        # Real fixed npm entry points, no dependencies, network or GUI.
        self.git("switch", "-q", "main")
        scripts = {k: "python3 -I probe.py " + k for k in
                   ("test:contract", "build", "test:records", "test")}
        Path("package.json").write_text(json.dumps(dict(name="fixture", version="1.0.0", scripts=scripts)))
        Path("package-lock.json").write_text(json.dumps(dict(
            name="fixture", version="1.0.0", lockfileVersion=3, packages={})))
        Path("probe.py").write_text(
            'import os, sys, pathlib\n'
            'assert "TEST_PRIVATE" not in os.environ and os.environ["WORK_QUIET"]=="1"\n'
            'assert not pathlib.Path("not-committed").exists()\n'
            'if sys.argv[1]=="test:records":\n'
            '    assert not (pathlib.Path("left").exists() and pathlib.Path("right").exists())\n')
        self.commit()
        Path("not-committed").write_text("private")
        with patch.dict(os.environ, {"TEST_PRIVATE": "private"}):
            for branch in (self.a, self.b):
                tree = self.run_plan(branch)["treeSha"]
                result = self.run_plan(branch, trusted=tree)
                self.assertEqual(result["status"], "passed", result)
                self.assertTrue(result["preview"])
                pair = self.root / branch.split("/")[1]
                engine.rebuild(self.state, pair)
                self.assertTrue((pair / "combined" / ("left" if branch == self.a else "right")).exists())
                self.assertFalse((pair / "main/left").exists())
                self.assertFalse((pair / "main/right").exists())
                with self.assertRaises(ValueError):
                    engine.rebuild(self.state, pair)
            tree = self.run_plan(self.a, self.b)["treeSha"]
            result = self.run_plan(self.a, self.b, trusted=tree)
        self.assertEqual(result["status"], "failed")
        self.assertEqual(result["checks"][-1]["name"], "cross-module")
        self.assertNotIn("preview", result)
        self.assertNotIn("private", json.dumps(result))
        self.assertFalse(list(self.state.glob("suite-*")))

    def test_pr_gates_do_not_infer_permission(self):
        sha = self.git("rev-parse", self.a)
        body = (f"Review-Head: {sha}\nReview-By: independent\nReview-Result: pass\n"
                f"Review-Evidence: fixture only, nothing else\nWork-Relay: #1 {sha} clear")
        ci = dict(name="work-git-policy", conclusion="SUCCESS", workflowName="Work Git policy")
        pr = dict(headRefName=self.a, headRefOid=sha, isDraft=True, baseRefName="main",
                  statusCheckRollup=[ci, ci], mergeStateStatus="CLEAN", body=body,
                  isCrossRepository=False)
        other = dict(pr, headRefName=self.b, headRefOid=self.git("rev-parse", self.b))
        with patch.object(engine.plan, "live", return_value=(self.base, {1: pr, 2: other})):
            report = self.run_plan(prs=[1])
            self.assertEqual(report["excluded"][0]["pr"], 2)
            self.assertEqual(len(report["eligibility"]), 2)
            gates = report["eligibility"][0]["gates"]
            self.assertEqual(gates["reviewRecord"], "format-only")
            self.assertEqual(gates["draft"], "blocked")
            self.assertEqual(gates["ci"], "SUCCESS")
            for gate in ("relay", "independentReview", "authorization", "ciProvider"):
                self.assertEqual(gates[gate], "unknown")
            self.assertEqual(report["eligibility"][1]["gates"]["reviewRecord"], "invalid")
            pr["headRefOid"] = other["headRefOid"]
            self.assertEqual(engine.check(self.state)["status"], "stale")
            pr["isCrossRepository"] = True
            self.assertTrue(self.run_plan(prs=[1])["pending"])
        with patch.object(engine.plan, "live", side_effect=OSError):
            self.assertTrue(self.run_plan(prs=[1])["pending"])

    def test_partial_evidence_and_drift_during_run(self):
        with patch.object(engine.validation, "suite", return_value=None):
            self.assertEqual(self.run_plan(self.a)["status"], "incomplete")
        with patch.object(engine, "fresh", return_value=False):
            report = self.run_plan(self.a)
        self.assertEqual(report["status"], "stale")
        self.assertNotIn("preview", report)

    def passed_pair(self):
        tree = self.run_plan(self.a, self.b)["treeSha"]
        with patch.object(engine.validation, "run_command", return_value=0):
            good = self.run_plan(self.a, self.b, trusted=tree)
        self.assertEqual(good["status"], "passed")
        return good

    def test_equal_trees_do_not_authorize_another_order(self):
        good = self.passed_pair()
        reverse = engine.run(self.root / "reverse", [self.b, self.a])
        self.assertEqual(good["treeSha"], reverse["treeSha"])
        self.assertNotEqual(good["combinationSha"], reverse["combinationSha"])
        first, second, arch = good["checks"][:3]
        self.assertEqual(first["left"], self.base)
        self.assertEqual(first["result"], second["left"])
        self.assertEqual(second["result"], good["combinationSha"])
        self.assertEqual(arch["commit"], second["result"])
        self.assertEqual(engine.rebuild(self.state)["combinationSha"], good["combinationSha"])

        mixed = deepcopy(good)
        for key in ("selectors", "candidates", "individual", "dependencies"):
            mixed[key] = reverse[key]
        for key in ("checks", "evidence"):
            mixed[key][:2] = reverse[key][:2]
        self.assertFalse(engine.store.valid_pass(mixed))
        self.assertEqual(engine.store.save(self.state, mixed)["status"], "incomplete")
        with self.assertRaises(ValueError):
            engine.rebuild(self.state, self.root / "mixed")

        # Even internally consistent but false intermediate or final commits
        # must fail a fresh Git replay, including when reusing cached tests.
        for index in (0, 1):
            with self.subTest(index=index):
                bad = deepcopy(good)
                wrong = reverse["checks"][index]["result"]
                bad["checks"][index]["result"] = wrong
                if index == 0:
                    bad["checks"][1]["left"] = wrong
                else:
                    bad["combinationSha"] = bad["checks"][2]["commit"] = wrong
                bad["evidence"] = [engine.validation.evidence_for(c) for c in bad["checks"]]
                self.assertTrue(engine.store.valid_pass(bad))
                for operation in (lambda: engine.check(self.state),
                                  lambda: self.run_plan(self.a, self.b)):
                    engine.store.save(self.state, bad)
                    result = operation()
                    self.assertEqual(result["status"], "incomplete")
                    self.assertNotIn("preview", result)
                for target in (None, self.root / "wrong"):
                    engine.store.save(self.state, bad)
                    with self.assertRaisesRegex(ValueError, "合并链"):
                        engine.rebuild(self.state, target)
                self.assertFalse((self.root / "wrong").exists())

    def test_canonical_evidence_and_legacy_results(self):
        good = self.passed_pair()
        s = good["checks"][0]
        self.assertEqual(good["evidence"][0],
                         f'merge-1 passed branch={self.a} left={self.base} right={s["right"]} result={s["result"]}')
        self.assertEqual(good["evidence"][2], f'architecture passed commit={good["combinationSha"]} exitCode=0')
        self.assertEqual(good["evidence"][-1], f'regression passed exitCode=0 tree={good["treeSha"]}')
        self.assertTrue(engine.store.valid_pass(json.loads(json.dumps(good, sort_keys=True))))
        for idx, step in enumerate(good["checks"]):
            fields = ("branch", "left", "right", "result") if idx < 2 else (
                ("commit", "exitCode") if idx == 2 else ("exitCode", "tree"))
            for key in fields:
                bad = deepcopy(good)
                bad["evidence"][idx] = bad["evidence"][idx].replace(
                    f"{key}={step[key]}", f"{key}=wrong")
                self.assertFalse(engine.store.valid_pass(bad), (idx, key))
        for evidence in (good["evidence"][::-1], ["-"] * len(good["checks"])):
            self.assertFalse(engine.store.valid_pass(dict(good, evidence=evidence)))
        for index, key in ((1, "left"), (0, "result"), (1, "result")):
            bad = deepcopy(good)
            bad["checks"][index][key] = self.base
            bad["evidence"][index] = engine.validation.evidence_for(bad["checks"][index])
            self.assertFalse(engine.store.valid_pass(bad))

        legacy = deepcopy(good)
        for i in (0, 1):
            legacy["checks"][i].pop("result")
            legacy["evidence"][i] = legacy["evidence"][i].split(" result=")[0]
        checksum = hashlib.sha256(engine.store.serial(legacy)).hexdigest()
        (self.state / "report.json").write_bytes(engine.store.serial(dict(legacy, checksum=checksum)))
        result = engine.check(self.state)
        self.assertEqual(result["status"], "incomplete")
        self.assertNotIn("preview", result)
        self.assertNotIn("result", result["checks"][0])
        with self.assertRaises(ValueError):
            engine.rebuild(self.state, self.root / "legacy")
        self.assertIn("result", self.run_plan(self.a, self.b)["checks"][0])

    def test_merge_evidence_bound_to_each_candidate_and_position(self):
        good = self.passed_pair()
        self.assertEqual(engine.check(self.state)["status"], "passed")
        self.assertTrue(engine.store.valid_pass(good))
        pair = self.root / "denied"
        mutations = {
            "candidate order": lambda r: r["candidates"].reverse(),
            "step order": lambda r: r["checks"].__setitem__(slice(2), r["checks"][1::-1]),
            "duplicate step": lambda r: r["checks"][1].update(name="merge-1"),
            "wrong right": lambda r: r["checks"][0].update(right=r["candidates"][1]["sha"]),
            "wrong branch": lambda r: r["checks"][0].update(branch=self.b),
            "missing branch": lambda r: r["checks"][1].pop("branch"),
            "missing right": lambda r: r["checks"][0].pop("right"),
            "missing candidate sha": lambda r: r["candidates"][0].pop("sha"),
            "missing source": lambda r: r["candidates"][0].pop("source"),
            "wrong pr": lambda r: r["candidates"][1].update(pr=42),
            "missing step": lambda r: r["checks"].pop(1),
            "boolean exit code": lambda r: r["checks"][-1].update(exitCode=False),
            "missing exit code": lambda r: r["checks"][2].pop("exitCode"),
            "wrong architecture": lambda r: r["checks"][2].update(commit=self.base),
            "wrong base": lambda r: r["checks"][0].update(left=r["treeSha"]),
            "wrong build": lambda r: r["checks"][-1].update(tree=self.base),
            "failure": lambda r: r["checks"][1].update(status="failed"),
            "missing evidence": lambda r: r["evidence"].pop(),
        }
        for label, mutate in mutations.items():
            with self.subTest(label=label):
                bad = json.loads(json.dumps(good))
                mutate(bad)
                self.assertFalse(engine.store.valid_pass(bad))
                # Simulate both a producer bug and an older file with a valid checksum.
                engine.store.save(self.state, bad)
                checked = engine.check(self.state)
                self.assertIn(checked["status"], ("incomplete", "stale"))
                self.assertNotIn("preview", checked)
                raw = engine.store.serial(bad)
                checksum = hashlib.sha256(raw).hexdigest()
                (self.state / "report.json").write_bytes(engine.store.serial(dict(bad, checksum=checksum)))
                with self.assertRaises(ValueError):
                    engine.check(self.state)
                with self.assertRaises(ValueError):
                    engine.rebuild(self.state, pair)
                self.assertFalse(pair.exists())

    def test_v1_example(self):
        raw = (Path(__file__).parent / "rehearsal/example-v1.json").read_text(encoding="utf-8")
        item = json.loads(raw)
        self.assertEqual(item["schemaVersion"], 1)
        self.assertRegex(item["generatedAt"], "Z$")
        self.assertRegex(item["baseSha"], "^[0-9a-f]{40}$")
        self.assertTrue(item["evidence"] and all(isinstance(x, str) for x in item["evidence"]))
        self.assertEqual(item["status"], "incomplete")
        self.assertEqual(item["candidates"][0]["source"], "pr")
        self.assertEqual(item["checks"][0]["result"], item["combinationSha"])
        self.assertEqual(item["evidence"], [engine.validation.evidence_for(c) for c in item["checks"]])
        self.assertTrue(all({"status", "name"} <= set(x) for x in item["checks"]))


class InheritedGit(unittest.TestCase):
    def test_outer_alias_environment_and_cleanup(self):
        # Use invalid paths here. A regression must not point Git at a real repo.
        cwd = Path.cwd()
        with tempfile.TemporaryDirectory() as tmp:
            poison = {key: str(Path(tmp) / "missing" / key) for key in (
                "GIT_DIR", "GIT_COMMON_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE",
                "GIT_OBJECT_DIRECTORY", "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                "GIT_EXEC_PATH", "GIT_CONFIG", "GIT_TEMPLATE_DIR", "GIT_PREFIX")}
            poison.update(GIT_CONFIG_COUNT="1", GIT_CONFIG_KEY_0="core.bare",
                          GIT_CONFIG_VALUE_0="true", WORK_REHEARSAL_CACHE=tmp)
            with patch.dict(os.environ, poison):
                outer = dict(os.environ)
                case = Rehearsal()
                try:
                    case.setUp()
                    self.assertFalse(poison.keys() & os.environ.keys())
                    self.assertEqual(Path(case.git("rev-parse", "--show-toplevel")), case.repo)
                    self.assertEqual(Path(os.environ["HOME"]), case.root)
                    self.assertEqual(case.git("status", "--porcelain"), "")
                finally:
                    case.doCleanups()
                self.assertEqual(dict(os.environ), outer)
                self.assertEqual(Path.cwd(), cwd)
                self.assertFalse(case.root.exists())
                self.assertFalse(list(Path(tmp).iterdir()))
