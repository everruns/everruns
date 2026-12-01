import assert from "node:assert/strict";
import { test } from "node:test";
import { Relay } from "./email-e2e-relay.mjs";

const env = { RELAY_TOKEN: "fixture-token", WEBHOOK_PATH: "/webhook/fixture" };
const headers = {
  "X-Everruns-Test-Relay": env.RELAY_TOKEN,
  "svix-id": "provider-event",
  "svix-timestamp": "1796160000",
  "svix-signature": "v1,provider-signature",
};
function request(body = "{}", changes = {}) {
  return new Request("https://relay.example" + env.WEBHOOK_PATH, {
    method: "POST", body, headers, ...changes,
  });
}

test("no admin route, unsigned delivery or unauthenticated relay connection", async () => {
  const relay = new Relay(null, env);
  assert.equal((await relay.fetch(new Request("https://relay.example/v1/platform/agents"))).status, 404);
  assert.equal((await relay.fetch(new Request("https://relay.example/connect"))).status, 401);
  assert.equal((await relay.fetch(request("{}", { headers: {} }))).status, 401);
  relay.socket = { send() { throw new Error("must not forward"); } };
  assert.equal((await relay.fetch(request("{}", { headers: { "X-Everruns-Test-Relay": env.RELAY_TOKEN } }))).status, 401);
});

test("exact signed bytes and handler status survive transport; no early acknowledgement", async () => {
  const relay = new Relay(null, env);
  const body = '{ "text": "café\\n日本語", "spaced": true }\n';
  let received;
  relay.socket = { send(raw) { received = JSON.parse(raw); } };
  let completed = false;
  const result = relay.fetch(request(body)).then((response) => { completed = true; return response; });
  while (!received) await new Promise((resolve) => setImmediate(resolve));
  assert.equal(completed, false);
  assert.equal(Buffer.from(received.body, "base64").toString(), body);
  assert.deepEqual(received.headers, Object.fromEntries(Object.entries(headers).filter(([name]) => name.startsWith("svix-"))));
  relay.pending.get(received.id)(new Response(null, { status: 202 }));
  assert.equal((await result).status, 202);
  assert.equal(relay.active, 0);
  assert.equal(relay.pending.size, 0);

  relay.socket = { send(raw) { relay.pending.get(JSON.parse(raw).id)(new Response(null, { status: 401 })); } };
  assert.equal((await relay.fetch(request(body))).status, 401);
});

test("unavailable receiver and oversized bodies fail closed", async () => {
  const relay = new Relay(null, env);
  assert.equal((await relay.fetch(request())).status, 503);
  relay.socket = { send() { throw new Error("must not forward oversized body"); } };
  assert.equal((await relay.fetch(request("x".repeat(1048577)))).status, 413);
  assert.equal(relay.active, 0);
  relay.active = 4;
  assert.equal((await relay.fetch(request())).status, 503);
});
