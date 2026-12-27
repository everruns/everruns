#!/usr/bin/env python3
"""Resolve immutable real binary baselines; fail closed on an unpinned ratchet."""
import argparse
from pathlib import Path
import re

ROOT = Path(__file__).resolve().parents[2]
# These source revisions wrote the old protocols. The published v0.53.1 has
# no agentd binary; rebuilding these exact sources is the prior-writer proof.
BASELINES = {
    # Atomic protocol-four family, squash-merged in PR #6002.
    4: "b057e82e27cd150e6f380dde51c6d320436cc777",
    1: "85f48181869628f4a90463a5e63a2619e74770f4",
    3: 'c77fb4a716ecd480e50fc66619101bda70df0260',
    # Protocol five, the last main before schedule trigger marks (PR #6210).
    5: "ef4e20c8174092ef2ac7d9101ee5af331e05942b",
}


def version(root):
    src = Path(root) / "crates/agentd/src"
    # Historical baselines predate the subsystem directories.
    protocol = src / "cluster/protocol.rs"
    source = (protocol if protocol.exists() else src / "protocol.rs").read_text()
    match = re.search(r'pub const MAX_PROTOCOL_VERSION: u32 = (\d+);', source)
    if not match:
        raise RuntimeError("source does not advertise a concrete protocol maximum")
    return int(match[1])


def resolve(baseline, override, root=ROOT):
    old, new = (1, 2) if baseline == "historical" else (version(root) - 1, version(root))
    revision = override if baseline != "historical" and override else BASELINES.get(old, "")
    if not re.fullmatch(r'[0-9a-f]{40}', revision):
        raise RuntimeError(f"protocol {old}->{new} requires a full pinned prior-source SHA (previous_ref / AGENTD_PREVIOUS_PROTOCOL_REF)")
    return revision, old, new


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--baseline", choices=("historical", "previous"))
    parser.add_argument("--override-ref", default="")
    parser.add_argument("--verify", type=Path)
    parser.add_argument("--expected-version", type=int)
    args = parser.parse_args()
    if args.verify:
        actual = version(args.verify)
        if actual != args.expected_version:
            raise SystemExit(f"pinned previous source advertises {actual}, expected {args.expected_version}")
    elif args.baseline:
        revision, old, new = resolve(args.baseline, args.override_ref)
        print(f"revision={revision}\nfrom={old}\nto={new}")
    else:
        parser.error("choose --baseline or --verify")
