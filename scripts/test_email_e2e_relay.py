"""Boundary regressions for the temporary qualification relay, no network."""
import base64
import os
import unittest
import urllib.error
from unittest.mock import MagicMock, patch

from email_e2e_relay import WebhookRelay


class RelayBoundaryTest(unittest.TestCase):
    def relay(self):
        with patch.dict(os.environ, {"CLOUDFLARE_ACCOUNT_ID": "a" * 32,
                                     "CLOUDFLARE_API_TOKEN": "private-cloud-token"}):
            return WebhookRelay("http://localhost:27300/api", "00000000-0000-4000-8000-000000000001")

    def test_refuses_external_forwarding_target(self):
        with self.assertRaises(ValueError):
            WebhookRelay("https://app.everruns.com/api", "00000000-0000-4000-8000-000000000001")

    def test_preserves_raw_bytes_and_forwards_only_signature_headers(self):
        relay = self.relay()
        body = b'{ "event_id": "real-event", "message": {"message_id": "real-mail"} }\n'
        envelope = {"body": base64.b64encode(body).decode(), "headers": {
            "svix-id": "id", "svix-timestamp": "timestamp", "svix-signature": "signature",
            "Authorization": "must-not-cross-boundary",
        }}
        response = MagicMock()
        response.__enter__.return_value.status = 202
        with patch("urllib.request.urlopen", return_value=response) as opened:
            self.assertEqual(relay.forward(envelope), 202)
        req = opened.call_args.args[0]
        self.assertEqual(req.data, body)
        self.assertEqual(req.full_url, relay.target)
        self.assertNotIn("Authorization", req.headers)
        self.assertEqual(relay.deliveries["real-mail"]["event_id"], "real-event")
        self.assertNotIn("body", relay.deliveries["real-mail"])

    def test_failed_intake_never_becomes_delivery_evidence(self):
        relay = self.relay()
        envelope = {"body": base64.b64encode(b"{}").decode(), "headers": {
            "svix-id": "id", "svix-timestamp": "timestamp", "svix-signature": "signature",
        }}
        error = urllib.error.HTTPError(relay.target, 401, "rejected", {}, None)
        with patch("urllib.request.urlopen", side_effect=error):
            self.assertEqual(relay.forward(envelope), 401)
        self.assertEqual(relay.deliveries, {})


if __name__ == "__main__":
    unittest.main()
