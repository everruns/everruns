# voice (serve, experimental)

A [serve](../../../crates/serve) app people can call from the browser. The
`voice` feature gives every top-level agent a voice channel at
`/v1/channels/{agent}/voice`: the agent stays the same one typed messages
reach, and `[voice]` in `serve.toml` sets how calls sound.

```sh
OPENAI_API_KEY=… cargo run -p serve-example-voice   # dev server on :3000
OPENAI_API_KEY=… cargo run -p serve-example-voice -- eval   # 1 passed
```

Open <http://127.0.0.1:3000/v1/channels/concierge/voice> and select
**Start call**. Ask "Do you have a room on Friday?". The greeting plays when
the call connects, the agent checks `rooms`, and its answer is spoken
sentence by sentence while it streams. Talk over it to interrupt.

Calls run in delegated mode: OpenAI's `gpt-realtime-2` only listens and
speaks, and the agent, on its own model and tools, writes every answer. The
key stays on the server; the browser exchanges its WebRTC offer through
`POST /v1/channels/concierge/voice/calls` and audio flows straight to OpenAI.

`OPENAI_API_KEY` is required: it carries both the agent's model
(`openai/gpt-6.2-sol`) and the realtime speech.

Uncomment `mode = "cascaded"` in `serve.toml` to run the same agent in
cascaded mode: `gpt-transcribe` listens, `gpt-realtime-2.1-mini` speaks, and the
test page streams microphone audio to serve over a WebSocket
(`/v1/channels/concierge/voice/ws`) instead of WebRTC. That transport also
works where WebRTC to OpenAI cannot reach, such as a network that blocks UDP.

## Call it from your own page

```js
const pc = new RTCPeerConnection();
const mic = await navigator.mediaDevices.getUserMedia({ audio: true });
pc.addTrack(mic.getTracks()[0]);
const audio = new Audio();
audio.autoplay = true;
pc.ontrack = (event) => (audio.srcObject = event.streams[0]);
pc.createDataChannel("oai-events");

const offer = await pc.createOffer();
await pc.setLocalDescription(offer);
const response = await fetch("/v1/channels/concierge/voice/calls", {
  method: "POST",
  headers: { "Content-Type": "application/json" },
  body: JSON.stringify({ sdp: offer.sdp }),
});
const { session_id, call_id, answer_sdp } = await response.json();
await pc.setRemoteDescription({ type: "answer", sdp: answer_sdp });
// Later: POST /v1/channels/concierge/voice/calls/{call_id}/end
```

The call's session is an ordinary session: follow its transcript at
`/v1/sessions/{session_id}/sse`, type into it at `/v1/sessions/{session_id}/messages`,
or pass `session_id` to the next call to keep talking where the chat left off.
Each utterance is a user message with `metadata.source = "voice"`.

| File | Is |
|---|---|
| `serve.toml` | `[voice]`: voice, greeting, speaking style |
| `agent/instructions.md` | the always-on prompt, written for speech |
| `src/agent.rs` | `#[agent] fn concierge()` |
| `src/tools/rooms.rs` | `#[tool] async fn rooms(night)` |
| `evals/rooms.rs` | `#[eval] async fn checks_rooms_before_answering(t)` |
