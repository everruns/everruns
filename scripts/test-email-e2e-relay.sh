#!/usr/bin/env bash
# Exercise the live qualification transport without provider credentials/network.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
node --test scripts/test-email-e2e-relay.mjs
python3 -m unittest discover -s scripts -p test_email_e2e_relay.py -v
