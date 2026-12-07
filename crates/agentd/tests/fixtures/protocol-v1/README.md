# Previous protocol fixture

These WAL and snapshot files were written by the release-profile binary built from
`everruns/everruns` `85f48181869628f4a90463a5e63a2619e74770f4` (protocol 1),
before the protocol 2 ratchet. A local `prove_store_outage.py` run created ten
simulated worker sessions, then restored the shard from its file store. `wal/`
is the original node's WAL before the store-only restore;
`snapshots/current.snap` is the restored snapshot. The workload used the
simulated model and no external credentials.

The compatibility tests open these bytes on every agentd PR. The capture is
from the pre-ratchet baseline, rather than the published release artifact;
mixed-binary CI must still exercise the published previous release. Replace
this fixture when support for protocol 1 ends.
