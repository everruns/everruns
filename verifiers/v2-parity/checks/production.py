"""P1: what `everruns-server dataplane check-orgs` says the production plane would
refuse, read from its output (stdout and stderr together).

The command asks agentd, per v1 session of each named org, everything a
create runs, without placing the session (`POST
/v1/namespaces/{org}/sessions?dry_run=true`). It prints one line per org and one line
per refused session; it never moves or creates anything.
"""

import re

from . import Output

ORG = re.compile(r"^(\S+): (\d+) v1 sessions checked, (\d+) would be refused$")
REFUSED = re.compile(r"^(\S+) would be refused: (.*)$")


def parse(text):
    """{orgs: {org: (checked, refused)}, refusals: [(session, reason)]}."""
    orgs, refusals = {}, []
    for line in text.splitlines():
        line = line.strip()
        m = ORG.match(line)
        if m:
            orgs[m.group(1)] = (int(m.group(2)), int(m.group(3)))
            continue
        m = REFUSED.match(line)
        if m:
            refusals.append((m.group(1), m.group(2)))
    return {"orgs": orgs, "refusals": refusals}


def import_output(text, source):
    data = parse(text)
    if not data["orgs"]:
        raise ValueError("no `<org>: N v1 sessions checked, M would be refused` line in the output")
    checked = sum(c for c, _ in data["orgs"].values())
    refused = sum(r for _, r in data["orgs"].values())
    reasons = {}
    for _, why in data["refusals"]:
        reasons[why] = reasons.get(why, 0) + 1
    top = sorted(reasons.items(), key=lambda kv: -kv[1])[:5]
    out = Output()
    out.add("P1", "L4", refused,
            note=f"{len(data['orgs'])} orgs, {checked} v1 sessions checked, {refused} would be refused"
                 + ("; " + "; ".join(f"{n}x {why}" for why, n in top) if top else ""),
            evidence=source)
    out.metrics["prod_orgs_checked"] = len(data["orgs"])
    out.metrics["prod_sessions_checked"] = checked
    out.metrics["prod_sessions_refused"] = refused
    return out
