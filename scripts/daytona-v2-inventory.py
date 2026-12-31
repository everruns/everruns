#!/usr/bin/env python3
"""Read-only inventory for a Daytona v0 -> v2 migration.

Run with a scoped project credential (e.g. via Doppler). Reports counts, never
credentials, sandbox names, raw responses, or customer workspace contents.
The API key covers only its Daytona project, not all Everruns connections.
"""
import collections
import json
import os
import sys
import urllib.error
import urllib.parse
import urllib.request


class NoRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args, **kwargs):
        return None


def inventory(key):
    opener = urllib.request.build_opener(NoRedirect())
    root = "https://api.daytona.com"

    def get(path, query=None):
        url = root + path
        if query:
            url += "?" + urllib.parse.urlencode(query)
        request = urllib.request.Request(url, headers={"Authorization": f"Bearer {key}"})
        with opener.open(request, timeout=20) as response:
            return json.load(response)

    def pages(path, field, extra):
        cursor = None
        seen = set()
        for _ in range(1000):
            query = {"limit": 200, **extra}
            if cursor is not None:
                query["cursor"] = cursor
            page = get(path, query)
            rows = page[field]
            if not isinstance(rows, list):
                raise ValueError("invalid inventory page")
            yield from rows
            cursor = page.get("next_cursor")
            if cursor is None:
                return
            if not isinstance(cursor, str) or not cursor or cursor in seen:
                raise ValueError("invalid inventory cursor")
            seen.add(cursor)
        raise ValueError("inventory page limit exceeded")

    summary = get("/migration/v0/summary")
    old = collections.Counter()
    for sandbox in pages("/migration/v0/sandboxes", "sandboxes", {}):
        old[sandbox["class"], sandbox["status"], bool(sandbox["importable"])] += 1
    volumes = collections.Counter()
    for volume in pages("/volumes/search", "volumes", {"imported": "true"}):
        source = volume.get("imported_from") or {}
        if source.get("platform") == "v0" and source.get("id"):
            volumes[volume["type"], volume["status"]] += 1
    return {
        "scope": "credential's default Daytona project only",
        "migration": {name: summary.get(name) for name in
                      ("from_v0", "api_keys", "images_to_convert", "images_converted", "sandboxes_imported")},
        "legacy_sandboxes": [
            {"class": kind, "status": state, "importable": eligible, "count": count}
            for (kind, state, eligible), count in sorted(old.items())
        ],
        "imported_volumes": [
            {"type": kind, "status": state, "count": count}
            for (kind, state), count in sorted(volumes.items())
        ],
        "note": "Volume metadata readiness does not establish checkpoint readability.",
    }


if __name__ == "__main__":
    key = os.environ.get("DAYTONA_API_KEY")
    if not key:
        sys.exit("DAYTONA_API_KEY is required")
    try:
        print(json.dumps(inventory(key), indent=2))
    except urllib.error.HTTPError as error:
        sys.exit(f"Daytona inventory failed: HTTP {error.code}")
    except (OSError, ValueError, KeyError, TypeError):
        sys.exit("Daytona inventory failed: unavailable or invalid response")
