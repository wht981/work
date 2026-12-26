"""Offline dashboard proofs. Never access the developer's Git, cache or network."""
from copy import deepcopy
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

from dashboard.board import changes, compose
from dashboard.common import utc
from dashboard.local import inventory
from dashboard.report import parse_report, assess
from dashboard.snapshot import cache, collect
from dashboard.sources import ci, issues, pulls, review

BASE, HEAD, OTHER = ("a"*40, "b"*40, "c"*40)
BRANCH = "feature/942-demo"
NOW = 1767225600


def records(checks):
    # Mirror the producer's insertion order without importing the other branch.
    return [" ".join([step["name"], step["status"]] +
                     [f"{k}={v}" for k, v in step.items() if k not in ("name", "status", "paths")])
            for step in checks]


def sample():
    steps = ["merge-1", "architecture", "install", "contract", "build", "cross-module", "regression"]
    checks = [dict(name=name, status="passed") for name in steps]
    checks[0].update(branch=BRANCH, left=BASE, right=HEAD, result="d"*40, paths=[])
    checks[1].update(commit="d"*40, exitCode=0)
    for step in checks[2:]:
        step.update(exitCode=0, tree=HEAD)
    return dict(schemaVersion=1, generatedAt="2026-01-01T00:00:00Z", baseSha=BASE, pending=[],
                combinationSha="d"*40, treeSha=HEAD, trustedTree=HEAD,
                candidates=[dict(branch=BRANCH, sha=HEAD, pr=17, source="pr")],
                excluded=[], status="passed", checks=checks, evidence=records(checks))


def pair(reverse=False):
    data = sample()
    data["candidates"].append(dict(branch="fix/943-next", sha=OTHER, source="local", pr=None))
    middle, last = "e"*40, "d"*40
    if reverse:
        data["candidates"].reverse()
        middle, last = "1"*40, "2"*40
    data["combinationSha"] = last
    data["checks"][1]["commit"] = last
    data["checks"][:1] = [
        dict(name=f"merge-{i}", status="passed", branch=item["branch"], left=left,
             right=item["sha"], result=result, paths=[])
        for i, (item, left, result) in enumerate(zip(data["candidates"], (BASE, middle), (middle, last)), 1)]
    data["evidence"] = records(data["checks"])
    return data


class Reports(unittest.TestCase):
    def result(self, *, base=BASE, head=HEAD, now=NOW, trust=True, **changes):
        report = parse_report(json.dumps(dict(sample(), **changes)).encode())
        return assess(report, base, {}, {BRANCH: dict(sha=head, number=17)}, now, 24, trust)["status"]

    def test_trust_order_versions_and_evidence(self):
        self.assertEqual(self.result(), "passed")
        for change in [dict(head=OTHER), dict(base=OTHER), dict(now=NOW+86401),
                       dict(now=NOW-1), dict(trust=False), dict(checks=[]),
                       dict(evidence=[]), dict(evidence=["  "]), dict(checks=[dict(name="x", status="failed")])]:
            self.assertNotEqual(self.result(**change), "passed")
        for change in [dict(schemaVersion=True), dict(candidates=sample()["candidates"]*2),
                       dict(baseSha="a"*7), dict(generatedAt="yesterday")]:
            with self.assertRaises(ValueError):
                self.result(**change)

    def test_source_identity_pending_and_full_suite(self):
        local = dict(branch=BRANCH, sha=HEAD, source="local", pr=None)
        report = parse_report(json.dumps(dict(sample(), candidates=[local])).encode())
        self.assertEqual(assess(report, BASE, {BRANCH: dict(sha=HEAD)}, {}, NOW, 24, True)["status"], "passed")
        self.assertEqual(self.result(candidates=[dict(local, source="pr", pr=16)]), "stale")
        self.assertEqual(self.result(candidates=[dict(local, source="draft")]), "unknown")
        self.assertEqual(self.result(pending=["unresolved"]), "incomplete")
        self.assertEqual(self.result(toolDigest=BASE, treeSha=HEAD, trustedTree=HEAD), "passed")
        self.assertEqual(self.result(toolDigest=BASE, treeSha=HEAD, trustedTree=OTHER), "incomplete")
        self.assertEqual(self.result(checks=sample()["checks"][:-1]), "incomplete")
        with self.assertRaises(ValueError):
            self.result(checksum="wrong")
        with self.assertRaises(ValueError):
            parse_report(b'{"schemaVersion":1,"schemaVersion":1}')

    def test_no_raw_evidence_commands_or_paths(self):
        data = dict(sample(), evidence=["private-long-log"], checks=[dict(name="/private/path", status="failed")],
                    excluded=[dict(branch=BRANCH, reason="token=private")], extra="private")
        self.assertNotIn("private", json.dumps(parse_report(json.dumps(data).encode())))

    def test_merge_steps_bound_to_ordered_candidates_before_projection(self):
        second = "fix/943-next"
        data = pair()

        def verify(payload):
            # The mismatch predates serialization. Both checksum and live tips are valid.
            raw = (json.dumps(payload, ensure_ascii=False, indent=2) + "\n").encode()
            signed = dict(payload, checksum=hashlib.sha256(raw).hexdigest())
            report = parse_report(json.dumps(signed).encode())
            result = assess(report, BASE, {second: dict(sha=OTHER)},
                            {BRANCH: dict(number=17, sha=HEAD)}, NOW, 24, True)
            self.assertEqual(set(result["checks"][0]), {"name", "status"})
            return result["status"]

        self.assertEqual(verify(data), "passed")
        for field in ("candidates", "checks"):
            with self.subTest(reversed=field):
                bad = deepcopy(data)
                bad[field][:2] = reversed(bad[field][:2])
                self.assertEqual(verify(bad), "incomplete")
        for i in (0, 1):
            for key in ("branch", "right", "name"):
                with self.subTest(index=i, field=key):
                    bad = deepcopy(data)
                    step = bad["checks"][i]
                    step[key] = bad["checks"][1-i][key]
                    self.assertEqual(verify(bad), "incomplete")
                if key != "name":
                    with self.subTest(index=i, missing=key):
                        bad = deepcopy(data)
                        step = bad["checks"][i]
                        del step[key]
                        self.assertEqual(verify(bad), "incomplete")
        data["checks"][1]["status"] = "failed"
        self.assertEqual(verify(data), "incomplete")
        data["status"] = "failed"
        self.assertEqual(verify(data), "failed")

    def test_equal_tree_does_not_bind_different_merge_orders(self):
        def verify(data):
            # Reissue every evidence line and checksum after the mutation.
            data["evidence"] = records(data["checks"])
            raw = (json.dumps(data, ensure_ascii=False, indent=2) + "\n").encode()
            signed = dict(data, checksum=hashlib.sha256(raw).hexdigest())
            report = parse_report(json.dumps(signed).encode())
            return assess(report, BASE, {"fix/943-next": dict(sha=OTHER)},
                          {BRANCH: dict(number=17, sha=HEAD)}, NOW, 24, True)["status"]

        ab, ba = pair(), pair(reverse=True)
        self.assertEqual(ab["treeSha"], ba["treeSha"])
        self.assertNotEqual(ab["combinationSha"], ba["combinationSha"])
        self.assertEqual(verify(ab), "passed")
        self.assertEqual(verify(ba), "passed")
        mixed = deepcopy(ab)
        mixed["candidates"] = ba["candidates"]
        mixed["checks"][:2] = ba["checks"][:2]
        self.assertEqual(verify(mixed), "incomplete")
        fake = pair()
        fake["combinationSha"] = fake["checks"][2]["commit"] = BASE
        self.assertEqual(verify(fake), "incomplete")
        for field in ("left", "result"):
            for i in (0, 1):
                for bad in (None, BASE if i or field == "result" else HEAD, "short", "0"*40):
                    with self.subTest(field=field, index=i, value=bad):
                        data = pair()
                        if bad is None:
                            del data["checks"][i][field]
                        else:
                            data["checks"][i][field] = bad
                        self.assertEqual(verify(data), "incomplete")
        legacy = pair()
        for step in legacy["checks"][:2]:
            del step["result"]
        self.assertEqual(verify(legacy), "incomplete")

    def test_evidence_matches_each_step_and_identity(self):
        lines = sample()["evidence"]
        for i, line in enumerate(lines):
            for token in line.split():
                with self.subTest(index=i, token=token):
                    bad = lines.copy()
                    bad[i] = line.replace(token, "-", 1)
                    self.assertEqual(self.result(evidence=bad), "incomplete")
        for bad in (lines[::-1], ["-"]*len(lines), [lines[0].replace(HEAD, OTHER), *lines[1:]],
                    [lines[0]+" paths=[]", *lines[1:]], [*lines[:-1], lines[-2]]):
            with self.subTest(first=bad[0][:20]):
                self.assertEqual(self.result(evidence=bad), "incomplete")

    def test_merge_base_combination_and_build_agree(self):
        for index, key, wrong in [(0, "left", OTHER), (0, "paths", ["conflict"]), (1, "commit", OTHER),
                                  (1, "exitCode", 1), (-1, "tree", OTHER), (-1, "exitCode", False)]:
            for missing in (False, True):
                with self.subTest(index=index, field=key, missing=missing):
                    checks = sample()["checks"]
                    if missing:
                        del checks[index][key]
                    else:
                        checks[index][key] = wrong
                    self.assertEqual(self.result(checks=checks), "incomplete")
        checks = sample()["checks"]
        checks[0], checks[1] = checks[1], checks[0]
        self.assertEqual(self.result(checks=checks), "incomplete")
        for field in ("treeSha", "trustedTree", "pending", "combinationSha"):
            with self.subTest(missing=field):
                data = sample()
                del data[field]
                self.assertFalse(parse_report(json.dumps(data).encode())["checksComplete"])


def options(**kwargs):
    return SimpleNamespace(**dict(dict(online=True, delta=False, hours=24, behind=5,
                                       idle_days=3, queue_days=2, report=None, trust_report=None), **kwargs))


def local_data():
    row = dict(issue=942, sha=HEAD, tree="clean", task="ready", recordValid=True, committed="ready",
               ahead=1, behind=0, tracking=None, integration="open", overlaps=[], updated=utc(NOW))
    return dict(main=dict(sha=BASE), work={BRANCH: row})


def pr_data():
    return dict(rows={BRANCH: dict(number=17, sha=HEAD, base=BASE, draft=True, ci="passed", link="Refs",
                                   review="unknown", issue=942)}, main=BASE)


def issue_data():
    return {"942": dict(title="title", status="in-review", state="open", blockedBy=[])}


class Board(unittest.TestCase):
    def setUp(self):
        self.data = dict(git=local_data(), issues=issue_data(), prs=pr_data(), relay={})
        self.row = self.data["git"]["work"][BRANCH]
        self.pr = self.data["prs"]["rows"][BRANCH]

    def view(self, **kwargs):
        return compose(self.data, set(self.data), NOW, options(**kwargs))

    def test_dirty_drift_stale_review_and_separate_acceptance(self):
        item = self.view()["branches"][BRANCH]
        self.assertTrue(item["candidate"])
        self.assertEqual(item["acceptance"], "未知")
        self.pr.update(sha=OTHER, review="stale")
        self.row.update(tree="dirty", behind=5)
        self.data["issues"]["942"]["status"] = "acceptance"
        item = self.view()["branches"][BRANCH]
        self.assertFalse(item["candidate"])
        self.assertEqual(item["acceptance"], "待本人验收")
        for reason in ("工作树", "落后", "PR 不同"):
            self.assertIn(reason, str(item["signals"]))
        self.assertIn("pr/17", self.view()["actions"])
        self.assertNotIn("落后", str(self.view(behind=6)["branches"][BRANCH]["signals"]))

    def test_passed_ci_failed_combo_and_unknown_trust(self):
        report = dict(sample(), status="failed", checks=[dict(name="test", status="failed")])
        self.data["report"] = parse_report(json.dumps(report).encode())
        digest = self.data["report"]["digest"]
        self.assertEqual(self.view(trust_report=OTHER)["rehearsal"]["status"], "unknown")
        board = self.view(trust_report=digest)
        self.assertEqual(board["rehearsal"]["status"], "failed")
        self.assertEqual(board["branches"][BRANCH]["pr"]["ci"], "passed")
        self.data["prs"]["main"] = OTHER
        self.assertFalse(self.view()["branches"][BRANCH]["candidate"])

    def test_dependents_and_reverification_attribution(self):
        self.data["issues"]["942"].update(status="needs-decision", blockedBy=[7])
        event = dict(sha=HEAD, target=BRANCH, source="fix/7-demo", action="fixed", level="block", rev=2)
        self.data["relay"]["7-942-x"] = event
        view = self.view()
        self.assertIn("#7 原提出方复验", view["actions"]["relay/7-942-x"])
        self.assertIn("本人决定", view["actions"]["issue/942"])
        self.assertIn("#7", view["actions"]["issue/942"])
        event.update(action="pass", sha=OTHER)
        self.assertIn("旧版本", self.view()["actions"]["relay/7-942-x"])
        event.update(sha=HEAD)
        self.assertNotIn("relay/7-942-x", self.view()["actions"])
        self.assertFalse(self.view()["branches"][BRANCH]["candidate"])

    def test_thresholds_and_tombstones(self):
        self.row.update(updated=utc(NOW - 2*86400))
        old = self.view()
        self.assertIn("积压", str(old))
        self.assertNotIn("积压", str(self.view(queue_days=3)))
        self.row.update(task="active", committed="active")
        self.assertIn("无新提交", str(self.view(idle_days=2)))
        self.row.update(tree="dirty")
        self.assertIn("工作树有改动", str(self.view(idle_days=2)))
        self.assertNotIn("无新提交", str(self.view(idle_days=3)))
        self.data["git"]["work"].clear()
        self.data["prs"]["rows"].clear()
        self.assertEqual(changes(old, self.view()), {"branches": {BRANCH: None}})


class Reading(unittest.TestCase):
    def test_ci_and_independent_review_are_head_specific(self):
        check = dict(name="work-git-policy", workflowName="Work Git policy", conclusion="SUCCESS", status="COMPLETED")
        self.assertEqual(ci([check]), "passed")
        self.assertEqual(ci([dict(check, workflowName="other")]), "unknown")
        self.assertEqual(ci([check, dict(state="FAILURE")]), "failed")
        self.assertEqual(ci([dict(check, name="different")]), "unknown")
        self.assertEqual(ci([]), "unknown")
        self.assertEqual(ci([dict(status="IN_PROGRESS")]), "pending")
        body = (f"Review-Head: {HEAD}\nReview-By: reviewer\nReview-Result: pass\n"
                "Review-Evidence: exercised synthetic cases only")
        self.assertEqual(review(body, HEAD, dict(owner="other")), "pass")
        self.assertEqual(review(body, HEAD, dict(owner="reviewer")), "invalid")
        self.assertEqual(review(body, OTHER, dict(owner="other")), "stale")
        self.assertEqual(review(body, HEAD, {}), "unknown")

    def test_offline_cache_failure_recovery_and_delta(self):
        with patch("dashboard.snapshot.inventory", return_value=local_data()), \
                patch("dashboard.snapshot.sources.relay", return_value={}), \
                patch("dashboard.snapshot.sources.pulls", return_value=pr_data()) as pulls, \
                patch("dashboard.snapshot.sources.issues", return_value=issue_data()) as issues:
            state = {}
            first = collect(state, options(delta=True))
            self.assertTrue(first["initial"])
            self.assertEqual(collect(state, options(delta=True))["changes"], {})
            calls = pulls.call_count
            offline = collect(state, options(online=False))
            self.assertEqual(pulls.call_count, calls)
            self.assertEqual(offline["sources"]["prs"]["state"], "stale")
            self.assertFalse(offline["branches"][BRANCH]["candidate"])
            issues.side_effect = OSError("private")
            result = collect(state, options())
            self.assertEqual(result["sources"]["issues"]["asOf"], first["sources"]["issues"]["asOf"])
            self.assertEqual(result["sources"]["prs"]["state"], "current")
            self.assertNotIn("private", str(result))
            issues.side_effect = None
            self.assertEqual(collect(state, options())["sources"]["issues"]["state"], "current")

    def test_snapshot_atomicity_and_tampering(self):
        with tempfile.TemporaryDirectory() as tmp, patch("dashboard.snapshot.git", return_value=b"/repo"):
            with cache(tmp) as state:
                state["x"] = "retained"
            with self.assertRaises(RuntimeError):
                with cache(tmp) as state:
                    state.clear()
                    raise RuntimeError
            with cache(tmp) as state:
                self.assertEqual(state, {"x": "retained"})
            path = next(Path(tmp).glob("*.json"))
            self.assertEqual(path.stat().st_mode & 0o777, 0o600)
            path.write_bytes(path.read_bytes().replace(b"retained", b"tampered"))
            with self.assertRaises(ValueError):
                with cache(tmp):
                    self.fail()

    def test_bad_report_does_not_replace_last_valid_snapshot(self):
        with tempfile.TemporaryDirectory() as tmp, patch("dashboard.snapshot.inventory", return_value=local_data()), \
                patch("dashboard.snapshot.sources.relay", return_value={}), \
                patch("dashboard.snapshot.sources.pulls", return_value=pr_data()), \
                patch("dashboard.snapshot.sources.issues", return_value=issue_data()), \
                patch("dashboard.snapshot.time.time", return_value=NOW):
            path = Path(tmp) / "report.json"
            raw = json.dumps(sample()).encode()
            path.write_bytes(raw)
            state = {}
            digest = parse_report(raw)["digest"]
            args = options(report=path, trust_report=digest)
            self.assertEqual(collect(state, args)["rehearsal"]["status"], "passed")
            for bad in (b"{", raw + b" "):
                path.write_bytes(bad)
                result = collect(state, args)
                self.assertEqual(result["sources"]["report"]["state"], "stale")
                self.assertEqual(result["rehearsal"]["digest"], digest)
                self.assertEqual(result["rehearsal"]["status"], "unknown")

    def test_fixed_read_only_queries_and_projection(self):
        row = dict(headRefName=BRANCH, headRefOid=HEAD, baseRefOid=BASE, number=17, body="Refs #942\nprivate",
                   updatedAt=utc(NOW), isDraft=True, isCrossRepository=False, statusCheckRollup=[])
        with patch("dashboard.sources.run", side_effect=[json.dumps([row]).encode(),
                                                         json.dumps(dict(object=dict(sha=BASE))).encode()]) as call, \
                patch("dashboard.sources.blobs", return_value=[]):
            self.assertNotIn("private", str(pulls()))
            self.assertEqual(call.call_args_list[0].args[:4], ("gh", "pr", "list", "--repo"))
            self.assertIn("GET", call.call_args_list[1].args)
        item = dict(number=942, title="token=private", labels=[dict(name="status:blocked")],
                    issue_dependencies_summary=dict(blocked_by=1), state="open", updated_at=utc(NOW))
        dep = dict(number=7, state="open", repository_url="https://api.github.com/repos/wht981/work")
        with patch("dashboard.sources.api", side_effect=[[item], [dep]]):
            result = issues()
            self.assertNotIn("private", str(result))
            self.assertEqual(result["942"]["blockedBy"], [7])


class Repository(unittest.TestCase):
    def git(self, *args):
        return subprocess.check_output(["git", *args], stderr=subprocess.PIPE).decode().strip()

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.addCleanup(os.chdir, os.getcwd())
        os.chdir(tmp.name)
        env = patch.dict(os.environ, dict(PATH=os.environ["PATH"], HOME=tmp.name, GIT_CONFIG_NOSYSTEM="1",
                                          GIT_CONFIG_GLOBAL=os.devnull), clear=True)
        env.start()
        self.addCleanup(env.stop)
        self.git("init", "-b", "main")
        self.git("config", "user.name", "test")
        self.git("config", "user.email", "test@example.invalid")
        self.git("commit", "--allow-empty", "-m", "initial")
        self.base = self.git("rev-parse", "HEAD")
        self.git("checkout", "-b", BRANCH)
        self.task(BRANCH, 942)
        Path("demo").write_text("ok")
        self.git("add", ".")
        self.git("commit", "-m", "demo")

    def task(self, name, number):
        record = Path("engineering/tasks/" + name + ".json")
        record.parent.mkdir(parents=True, exist_ok=True)
        record.write_text(json.dumps(dict(owner="dev", scope=["demo"], branch=name, issue=number,
                                          base=self.base, goal="demo", acceptance="review", depends=[],
                                          status="ready", risks="private-risk", next="review", evidence="private")))

    def test_squash_retained_and_later_work(self):
        self.git("checkout", "main")
        self.git("merge", "--squash", BRANCH)
        self.git("commit", "-m", "squash (#17)")
        self.git("checkout", BRANCH)
        index = Path(".git/index").stat().st_mtime_ns
        board = inventory()
        self.assertEqual(Path(".git/index").stat().st_mtime_ns, index)
        self.assertEqual(board["archived"][BRANCH]["retained"], "squash")
        self.assertEqual(board["archived"][BRANCH]["pr"], 17)
        self.assertNotIn(BRANCH, board["work"])
        self.assertNotIn("private", str(board))
        Path("demo").write_text("more")
        self.assertEqual(inventory()["work"][BRANCH]["tree"], "dirty")
        self.git("commit", "-am", "later")
        self.assertEqual(inventory()["work"][BRANCH]["integration"], "uncertain")

    def test_unmounted_overlap_and_uncommitted(self):
        other = "fix/943-next"
        self.git("checkout", "-b", other, "main")
        self.task(other, 943)
        result = inventory()["work"]
        self.assertEqual(result[BRANCH]["tree"], "absent")
        self.assertEqual(result[other]["committed"], "unknown")
        self.assertEqual(result[other]["tree"], "dirty")
        self.assertEqual(result[BRANCH]["overlaps"], [other])
        self.assertEqual(result[other]["overlaps"], [BRANCH])
        path = Path("engineering/tasks/" + other + ".json")
        path.unlink()
        path.symlink_to("missing")
        self.assertFalse(inventory()["work"][other]["recordValid"])
