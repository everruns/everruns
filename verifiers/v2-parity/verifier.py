"""What the v2 parity verifier adds to the generic engine: its checks and the
points not built yet. The import of a production `check-orgs` run (P1) was
retired with the v1 move on 2026-12-25.

Kept in this folder on purpose (owner, 2026-11-24): each verifier owns its
copy of what is specific to it.
"""

import checks as K
from engine.hooks import Hooks


class ParityVerifier(Hooks):
    dirty_paths = ("crates", "verifiers/v2-parity")
    default_levels = ("L1",)   # code: free, minutes

    def checks(self):
        return K.all_checks()

    def not_built(self):
        return K.NOT_BUILT


VERIFIER = ParityVerifier()
