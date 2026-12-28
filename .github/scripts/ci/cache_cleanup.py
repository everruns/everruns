#!/usr/bin/env python3
"""Delete only caches under merge refs belonging to currently closed PRs."""
import json
import os
import re
import subprocess


def api(endpoint, method='GET'):
    command = ['gh', 'api', '--method', method, endpoint]
    if method == 'GET':
        command += ['--paginate', '--slurp']
        return json.loads(subprocess.check_output(command, text=True))
    subprocess.run(command, check=True)


def cleanup(repository, request=api):
    pages = request(f'repos/{repository}/actions/caches?per_page=100')
    groups = {}
    for page in pages:
        for cache in page['actions_caches']:
            match = re.fullmatch(r'refs/pull/([1-9][0-9]*)/merge', cache['ref'])
            if match:
                groups.setdefault(int(match[1]), []).append(cache)
    deleted_bytes = deleted = 0
    for pr, caches in groups.items():
        # Re-read state immediately before each deletion: a PR can
        # reopen while the sweep runs.
        for cache in caches:
            pull = request(f'repos/{repository}/pulls/{pr}')[0]
            if (pull['state'] != 'closed' or pull['number'] != pr
                    or pull['base']['repo']['full_name'] != repository):
                break
            if type(cache['id']) is not int or cache['id'] <= 0:
                raise ValueError('Invalid cache identity')
            request(f'repos/{repository}/actions/caches/{cache["id"]}', 'DELETE')
            deleted += 1
            deleted_bytes += cache['size_in_bytes']
            print(f'Deleted closed PR #{pr} cache {cache["id"]}: {cache["size_in_bytes"]} bytes', flush=True)
    print(f'Deleted {deleted} caches / {deleted_bytes} bytes', flush=True)
    return deleted, deleted_bytes


def main():
    if (os.environ['GITHUB_EVENT_NAME'] not in ('push', 'workflow_dispatch')
            or os.environ['GITHUB_REF'] != 'refs/heads/main'):
        raise RuntimeError('Cleanup requires trusted main')
    cleanup(os.environ['GITHUB_REPOSITORY'])


if __name__ == '__main__':
    main()
