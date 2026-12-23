"""Synthetic manifests, no reading or executing the active design branches."""
import copy
import unittest

from api_domains import BASE, BRANCHES, DOMAINS, ROOT, parse, validate
from guard import check_branch, check_path, fixed_branch
from lifecycle import schema


def declaration(d, peer):
    n, modules, names = DOMAINS[d]
    obj = {"kind": "object", "fields": {"id": "id"}}
    exports = {k: copy.deepcopy(obj) for k in names}
    exports[d + "Read"] = {"kind": "action", "fields": {"id": "id"},
                           "effect": "read", "permission": "read"}
    exports[d + "Changed"] = {"kind": "event", "fields": {"revision": "integer"}}
    return dict(domain=d, issue=n, modules=list(modules), baseline=BASE,
                exports=exports, imports={peer: {DOMAINS[peer][2][0]: obj}}, requires=[])


class ApiDesign(unittest.TestCase):
    def setUp(self):
        self.chat = declaration("chat", "execution")
        self.execution = declaration("execution", "chat")
        self.docs = {"chat": self.chat, "execution": self.execution}

    def test_partial_and_complete(self):
        self.assertEqual(validate({"chat": self.chat}), ["chat → execution.Run"])
        with self.assertRaisesRegex(SystemExit, "全域"):
            validate(self.docs, True)
        full = {d: declaration(d, "chat" if d != "chat" else "execution") for d in DOMAINS}
        self.assertEqual(validate(full, True), [])
        self.assertEqual(sorted(x for _, ms, _ in DOMAINS.values() for x in ms), list(range(1, 16)))

    def test_hard_cycles_only(self):
        self.chat["requires"] = ["execution"]
        self.assertEqual(validate(self.docs), [])
        self.execution["requires"] = ["chat"]
        with self.assertRaisesRegex(SystemExit, "硬依赖环"):
            validate(self.docs)

    def test_collisions_drift_and_malformed(self):
        for field, bad in [("baseline", "0"*40), ("issue", 42), ("domain", "events"),
                           ("modules", [4]), ("imports", {}), ("requires", ["project"])]:
            with self.subTest(field=field), self.assertRaises(SystemExit):
                validate({"chat": dict(self.chat, **{field: bad})})
        for name in ("Run", "executionChanged", "EXECUTIONREAD", "chat"):
            with self.subTest(name=name), self.assertRaises(SystemExit):
                doc = copy.deepcopy(self.docs)
                doc["chat"]["exports"][name] = self.chat["exports"]["Chat"]
                validate(doc)
        with self.assertRaisesRegex(SystemExit, "重复键"):
            parse(b'{"a": {"x": 1,"x": 2}}', "test")

    def test_cross_domain_mismatches(self):
        refs = self.chat["imports"]["execution"]
        for name, spec in (("Run", {"fields":{"id":"string"}}),
                           ("Run", {"states":{"unknown":"done"}}),
                           ("executionChanged", {"kind":"event","fields":{"missing":"id"}}),
                           ("missing", {"fields":{"id":"id"}}),
                           ("executionRead", {"kind":"action","fields":{"id":"id"},
                                              "effect":"dispatch","permission":"execute"})):
            refs[name] = dict({"kind":"object"}, **spec)
            with self.subTest(name=name), self.assertRaises(SystemExit):
                validate(self.docs)
            refs.clear()

    def test_permission_and_optional_addition(self):
        self.execution["exports"]["Run"]["fields"]["extra"] = "id?"
        self.assertEqual(validate(self.docs), [])
        self.chat["exports"]["chatRead"]["effect"] = "dispatch"
        with self.assertRaisesRegex(SystemExit, "权限"):
            validate(self.docs)

    def test_ownership(self):
        for branch, domain in BRANCHES.items():
            check_branch(branch)
            check_path(branch, ROOT + domain + "/contract.json")
            with self.assertRaises(SystemExit):
                check_path(branch, "contracts/API.md")
            with self.assertRaises(SystemExit):
                fixed_branch(f"research/{DOMAINS[domain][0]}-wrong")
        with self.assertRaises(SystemExit):
            check_path("research/999-other", ROOT + "chat/README.md")
        with self.assertRaises(SystemExit):
            schema(dict(branch="research/999-other", issue=999, status="active", owner="other",
                        goal="x", acceptance="x", depends=[], base=BASE, scope=["design/api/"]),
                   "research/999-other")
