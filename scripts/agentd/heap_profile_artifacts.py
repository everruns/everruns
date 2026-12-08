"""Private per-run jemalloc evidence for the opt-in soak diagnostic."""
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
import time


def sha256(path):
    with open(path, "rb") as source:
        return hashlib.file_digest(source, "sha256").hexdigest()


class ProfileRun:
    def __init__(self, parent, binary):
        parent = Path(parent).resolve()
        parent.mkdir(parents=True, exist_ok=True)
        self.directory = Path(tempfile.mkdtemp(prefix="run-", dir=parent))
        self.directory.chmod(0o700)
        self.binary = Path(binary).resolve(strict=True)
        self.binary_sha256 = sha256(self.binary)
        self.started_ns = time.time_ns()
        self.processes = {}
        os.environ["_RJEM_MALLOC_CONF"] = (
            "prof:true,prof_active:true,lg_prof_sample:20,lg_prof_interval:28,prof_final:true,"
            f"prof_prefix:{self.directory}/jeprof")

    def observe(self, pid, role):
        if pid:
            self.processes.setdefault(int(pid), set()).add(role)

    def finish(self):
        profiles = []
        for path in sorted(self.directory.glob("jeprof.*.heap")):
            match = re.fullmatch(r"jeprof\.(\d+)\..*\.heap", path.name)
            if (match and int(match[1]) in self.processes and path.stat().st_size > 0
                    and path.stat().st_mtime_ns >= self.started_ns):
                profiles.append({"file": path.name, "pid": int(match[1]),
                                 "bytes": path.stat().st_size, "sha256": sha256(path)})
        unchanged = self.binary.is_file() and sha256(self.binary) == self.binary_sha256
        manifest = {"ok": bool(profiles) and unchanged, "started_ns": self.started_ns,
            "binary": str(self.binary), "binary_sha256": self.binary_sha256,
            "binary_unchanged": unchanged, "lg_prof_sample": 20, "lg_prof_interval": 28,
            "processes": [{"pid": pid, "roles": sorted(roles)} for pid, roles in sorted(self.processes.items())],
            "profiles": profiles}
        (self.directory / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
        if not manifest["ok"]:
            raise RuntimeError("heap diagnostic requires a new nonempty profile from an observed node/executor PID "
                               "and its unchanged matching binary; see " + str(self.directory / "manifest.json"))
        return self.directory / "manifest.json"
