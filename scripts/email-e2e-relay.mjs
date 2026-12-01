// Temporary live-test transport only. No provider credentials or administrative
// routes cross this relay. The local Everruns handler verifies the original
// signature and commits intake before its HTTP response is returned to AgentMail.
export default {
  fetch(request, env) {
    return env.RELAY.get(env.RELAY.idFromName("qualification")).fetch(request);
  },
};

export class Relay {
  constructor(_state, env) {
    this.env = env;
    this.socket = null;
    this.pending = new Map();
    this.active = 0;
  }

  async fetch(request) {
    const path = new URL(request.url).pathname;
    if (path === "/connect") {
      if (request.headers.get("Authorization") !== `Bearer ${this.env.RELAY_TOKEN}`)
        return new Response(null, { status: 401 });
      if (request.headers.get("Upgrade")?.toLowerCase() !== "websocket")
        return new Response(null, { status: 400 });
      if (this.socket) return new Response(null, { status: 409 });
      const [client, socket] = Object.values(new WebSocketPair());
      socket.accept();
      this.socket = socket;
      socket.addEventListener("message", (event) => {
        if (typeof event.data !== "string" || event.data.length > 1024) return;
        try {
          const reply = JSON.parse(event.data);
          const resolve = this.pending.get(reply.id);
          if (resolve && Number.isInteger(reply.status) && reply.status >= 200 && reply.status <= 599)
            resolve(new Response(null, { status: reply.status }));
        } catch { /* Invalid replies never acknowledge delivery. */ }
      });
      const closed = () => {
        if (this.socket === socket) this.socket = null;
        for (const resolve of this.pending.values()) resolve(new Response(null, { status: 503 }));
      };
      socket.addEventListener("close", closed);
      socket.addEventListener("error", closed);
      return new Response(null, { status: 101, webSocket: client });
    }
    if (path !== this.env.WEBHOOK_PATH) return new Response(null, { status: 404 });
    if (request.method !== "POST") return new Response(null, { status: 405 });
    if (request.headers.get("X-Everruns-Test-Relay") !== this.env.RELAY_TOKEN)
      return new Response(null, { status: 401 });
    if (!this.socket || this.active >= 4) return new Response(null, { status: 503 });
    const headers = {};
    for (const name of ["svix-id", "svix-timestamp", "svix-signature"]) {
      const value = request.headers.get(name);
      if (!value || value.length > 4096) return new Response(null, { status: 401 });
      headers[name] = value;
    }
    this.active++;
    try { return await this.forward(request, headers); }
    finally { this.active--; }
  }

  async forward(request, headers) {
    const reader = request.body?.getReader();
    if (!reader) return new Response(null, { status: 400 });
    const chunks = [];
    let size = 0;
    let readTimer;
    const deadline = new Promise((_, reject) => {
      readTimer = setTimeout(() => reject(new Error("body timeout")), 5000);
    });
    try {
      while (true) {
        const { value, done } = await Promise.race([reader.read(), deadline]);
        if (done) break;
        size += value.length;
        if (size > 1048576) return new Response(null, { status: 413 });
        chunks.push(value);
      }
    } catch { return new Response(null, { status: 408 }); }
    finally {
      clearTimeout(readTimer);
      await reader.cancel().catch(() => {});
    }
    const bytes = new Uint8Array(size);
    let offset = 0;
    for (const chunk of chunks) { bytes.set(chunk, offset); offset += chunk.length; }
    let binary = "";
    for (let start = 0; start < bytes.length; start += 8192)
      binary += String.fromCharCode(...bytes.subarray(start, start + 8192));
    const id = crypto.randomUUID();
    let timer;
    try {
      return await new Promise((resolve) => {
        this.pending.set(id, resolve);
        timer = setTimeout(() => resolve(new Response(null, { status: 503 })), 15000);
        try { this.socket.send(JSON.stringify({ id, headers, body: btoa(binary) })); }
        catch { resolve(new Response(null, { status: 503 })); }
      });
    } finally {
      clearTimeout(timer);
      this.pending.delete(id);
    }
  }
}
