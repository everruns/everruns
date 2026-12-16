"""What the v2 parity verifier adds to the generic engine: its checks, the
points not built yet, and the import of a production `check-orgs` run (P1).

Kept in this folder on purpose (owner, 2026-11-24): each verifier owns its
copy of what is specific to it.
"""

import os

import checks as K
from engine.hooks import Hooks


class ParityVerifier(Hooks):
    dirty_paths = ("crates", "verifiers/v2-parity")
    default_levels = ("L1",)   # code: free, minutes

    def checks(self):
        return K.all_checks()

    def not_built(self):
        return K.NOT_BUILT

    def add_args(self, ap):
        ap.add_argument("--import-check-orgs", metavar="FILE",
                        help="score the output of `everruns-server dataplane check-orgs <org>...` run against "
                             "the production plane (P1, L4); stdout and stderr in one file")
        ap.add_argument("--commit", help="everruns commit the checked control plane ran (default: unknown, "
                        "so freshness treats the evidence as old code)")

    def command(self, cfg, a, env):
        if not a.import_check_orgs:
            return None
        from checks import production
        with open(a.import_check_orgs) as f:
            out = production.import_output(f.read(), os.path.basename(a.import_check_orgs))
        run = env["make_run"](cfg, [out], ["L4"], f"import: check-orgs {os.path.basename(a.import_check_orgs)}",
                              env["started"], commit=a.commit or "",
                              extra={"imported": os.path.basename(a.import_check_orgs)})
        return run


VERIFIER = ParityVerifier()
