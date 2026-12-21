"""本地合成输入。每个事件有稳定标识，外部来源使用虚构的账户范围内别名。"""


def event(key, kind, project="work", **data):
    return dict(id=key, kind=kind, project=project, **data)


OPEN = [
    event("work", "project", name="前端"),
    event("other", "project", project="other", name="前端"),
    event("otherC", "version", project="other", artifact="composer", revision="C",
          source="import", run=None, previous=None),
    event("vA", "version", artifact="composer", revision="A",
          source="local", run=None, previous=None),
    event("old", "ask", version="vA", reason="回车是否会误发？"),
    event("reject", "judge", question="old", version="vA", prior=None,
          verdict="退回", reason="本人试用时选词触发了发送"),
    event("investigate", "delegate", who="调查员", scope="沙盒内排查回车误发",
          criterion="交还候选版本和输入法测试结果"),
    event("runB", "run", delegation="investigate", external="sim/session-3/run-1", at="09:01"),
    event("vB", "version", artifact="composer", revision="B",
          source="sandbox", run="runB", previous="vA"),
    event("lostB", "lost", run="runB", at="09:04", reason="已受理后断线，执行结果待核对"),
    event("vC", "version", artifact="composer", revision="C",
          source="import", run=None, previous="vB"),
    event("enter", "ask", version="vC", reason="选词结束后，回车应该发送还是换行？"),
    event("fast", "report", version="vC", question="enter", source="keyboard",
          finding="回车发送", basis="短消息试用中，连续发送少按一次组合键"),
    event("safe", "report", version="vC", question="enter", source="editor",
          finding="回车换行", basis="长文试用中，分段时容易误发半句"),
]
ACCEPT = event("accept", "judge", question="enter", version="vC", prior=None,
               verdict="接受", reason="本人试用认可回车换行")
LATE = event("testB", "test", version="vB", run="runB", source="runner",
             finding="通过", basis="输入法组合期间不误发")
CORRECT = event("correct", "judge", question="enter", version="vC", prior="accept",
                verdict="重议", reason="本人纠正，刚才只试过长文，短消息还需比较")
REVOKE = event("remove", "revoke", source="editor")
