"""Checks of the v2 parity verifier: each one runs (or reads) something and
returns evidence entries for its points."""

from engine import checks as K
from engine.checks import Check, Output  # noqa: F401  (checks import them from here)


def all_checks():
    from . import wiring
    return list(wiring.CHECKS)


def registry(cfg=None):
    return K.narrow(cfg, all_checks()) if cfg is not None else all_checks()


# Points no check covers yet, with what would cover them. The climb list
# offers "build the check" for each.
NOT_BUILT = {
    "S1": ("L1", "shape fixtures from the counted production shapes, compiled for v2"),
    "S2": ("L2", "the S1 fixtures through agentd's session check and one llmsim turn"),
    "D1": ("L2", "differential scenarios on both planes of a local stack, accepted.toml for intended changes"),
    "D2": ("L1", "inventory generator over the catalog, auth modes, channels, sources, overrides and routes"),
    "D3": ("L2", "import of the v2 Workflows run (scripts/e2e-v2-workflows.mjs)"),
    "M1": ("L2", "a moved session's Trace, Cost and files compared with its v1 record"),
    "M2": ("L2", "moves of seeded sessions at the goal's history sizes"),
}
