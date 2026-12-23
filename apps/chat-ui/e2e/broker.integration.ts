// Real HTTPS browser and PostgreSQL broker. IdP/execution are explicit protocol
// fixtures; server domain tests qualify consumer execution authorization.
import assert from "node:assert/strict";
import { createServer as httpServer, request as proxyRequest } from "node:http";
import { createServer as httpsServer } from "node:https";
import { generateKeyPairSync, sign, randomUUID, createHash } from "node:crypto";
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { execFileSync, spawn } from "node:child_process";
import { Pool } from "pg";
import { chromium } from "@playwright/test";
async function main() {
  // Exercise the shipped build: the HTTPS fixture deliberately does not proxy
  // Next's development-only HMR websocket, which can hold hydration open.
  assert.ok(existsSync(".next/BUILD_ID"), "Run pnpm build before the HTTPS broker test");
  const serverRoot = join(".next", "standalone", "apps", "chat-ui");
  cpSync(".next/static", join(serverRoot, ".next", "static"), { recursive: true });
  const database = process.env.TEST_CHAT_DATABASE_URL;
  assert.ok(database, "TEST_CHAT_DATABASE_URL must name a disposable local database");
  const pool = new Pool({ connectionString: database }),
    schema = `chat_broker_${randomUUID().replaceAll("-", "")}`;
  const temporary = mkdtempSync(join(tmpdir(), "everruns-chat-broker-")),
    cert = join(temporary, "cert.pem"),
    key = join(temporary, "key.pem");
  execFileSync(
    "openssl",
    [
      "req",
      "-x509",
      "-newkey",
      "rsa:2048",
      "-nodes",
      "-keyout",
      key,
      "-out",
      cert,
      "-days",
      "1",
      "-subj",
      "/CN=localhost",
      "-addext",
      "subjectAltName=DNS:localhost,DNS:*.localhost",
    ],
    { stdio: "ignore" },
  );
  const url = new URL(database);
  url.searchParams.set("options", `-c search_path=${schema}`);
  const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 }),
    jwk = { ...publicKey.export({ format: "jwk" }), kid: "fixture", alg: "RS256", use: "sig" };
  const codes = new Map<string, { nonce: string; challenge: string }>(),
    tls = { key: readFileSync(key), cert: readFileSync(cert) },
    issuer = "https://localhost:9151";
  const json = (response: import("node:http").ServerResponse, value: unknown) => {
    response.setHeader("Content-Type", "application/json");
    response.end(JSON.stringify(value));
  };
  const provider = httpsServer(tls, async (request, response) => {
    const u = new URL(request.url!, issuer);
    if (u.pathname === "/.well-known/openid-configuration")
      return json(response, {
        issuer,
        authorization_endpoint: `${issuer}/authorize`,
        token_endpoint: `${issuer}/token`,
        jwks_uri: `${issuer}/jwks`,
      });
    if (u.pathname === "/jwks") return json(response, { keys: [jwk] });
    if (u.pathname === "/authorize") {
      assert.equal(u.searchParams.get("redirect_uri"), "https://login.localhost/auth/callback");
      assert.equal(u.searchParams.get("code_challenge_method"), "S256");
      const code = randomUUID();
      codes.set(code, {
        nonce: u.searchParams.get("nonce")!,
        challenge: u.searchParams.get("code_challenge")!,
      });
      const callback = `https://login.localhost/auth/callback?code=${code}&state=${u.searchParams.get("state")}`;
      // A password form, as real providers have. Chromium applies its
      // form-action policy to every redirect that follows the submit, and a
      // provider allows only the registered callback, never a chat's own host.
      response.writeHead(200, {
        "Content-Type": "text/html",
        "Content-Security-Policy": "form-action 'self' https://login.localhost",
      });
      response.end(
        `<form method="post" action="/login?next=${encodeURIComponent(callback)}"></form><script>document.forms[0].submit()</script>`,
      );
      return;
    }
    if (u.pathname === "/login" && request.method === "POST") {
      response.writeHead(303, { Location: u.searchParams.get("next")! });
      response.end();
      return;
    }
    if (u.pathname === "/token") {
      let body = "";
      for await (const part of request) body += part;
      const params = new URLSearchParams(body),
        code = params.get("code")!,
        pending = codes.get(code);
      codes.delete(code);
      if (
        !pending ||
        createHash("sha256").update(params.get("code_verifier")!).digest("base64url") !==
          pending.challenge
      ) {
        response.writeHead(400);
        response.end();
        return;
      }
      const header = Buffer.from(JSON.stringify({ alg: "RS256", kid: jwk.kid })).toString(
          "base64url",
        ),
        payload = Buffer.from(
          JSON.stringify({
            iss: issuer,
            aud: "broker-test",
            sub: "alice",
            name: "Ada Lovelace",
            email: "ada@example.com",
            email_verified: true,
            picture: "https://cdn.example/ada.png",
            nonce: pending.nonce,
            iat: Math.floor(Date.now() / 1000),
            exp: Math.floor(Date.now() / 1000) + 3600,
          }),
        ).toString("base64url");
      return json(response, {
        id_token: `${header}.${payload}.${sign("RSA-SHA256", Buffer.from(`${header}.${payload}`), privateKey).toString("base64url")}`,
        refresh_token: "provider-fixture-refresh",
      });
    }
    response.writeHead(404);
    response.end();
  });
  let admissions = 0;
  const api = httpServer((request, response) => {
    const path = new URL(request.url!, "http://execution.test").pathname;
    const hostLabel = /^[abcdefghijkmnpqrstuvwxyz23456789]{10}$/;
    if (path.startsWith("/v1/work-chat/hosts/")) {
      const label = path.split("/").pop() ?? "";
      if (!hostLabel.test(label)) {
        response.writeHead(404);
        response.end();
        return;
      }
      return json(response, {
        channel_id:
          label === "k3m9pq2r7x"
            ? "appchan_01933b5a000070008000000000000001"
            : "appchan_01933b5a000070008000000000000002",
        name: "Broker integration",
        interface_mode: "multi_chat",
        features: { threads: false, files: false },
      });
    }
    if (path.endsWith("/chat/config"))
      return json(response, {
        name: "Broker integration",
        interface_mode: "multi_chat",
        features: { threads: false, files: false },
      });
    if (path.includes("/chat/shared/")) {
      assert.equal(
        request.headers["x-forwarded-for"],
        "127.0.0.1",
        "public read uses the ingress peer chain",
      );
      assert.equal(
        request.headers.authorization,
        undefined,
        "public read forwards no consumer credential",
      );
      return json(response, { title: "Public report", data: [], before: null });
    }
    if (path.endsWith("/runtime-auth")) {
      admissions++;
      return json(response, { access_token: "execution-fixture-token" });
    }
    if (path.endsWith("/mcp-apps/event_broker_test/view")) {
      assert.equal(request.headers.authorization, "Bearer execution-fixture-token");
      return json(response, {
        html: `<!doctype html><html><body><p>Sandbox document</p><script>
        let cookieReadable=true;try{document.cookie}catch{cookieReadable=false}
        parent.postMessage({type:'sandbox-evidence',origin:self.origin,cookieReadable},'*');
        </script></body></html>`,
        policy: { connect_domains: [], resource_domains: [], frame_domains: [] },
        interactive_views: "on",
        can_call_tools: true,
      });
    }
    if (path.endsWith("/sessions")) return json(response, { data: [] });
    if (path.endsWith("/sessions/session_broker_test"))
      return json(response, {
        id: "session_broker_test",
        title: "Broker integration",
        status: "idle",
      });
    if (path.endsWith("/work")) return json(response, { data: [] });
    if (path.endsWith("/sse")) {
      response.setHeader("Content-Type", "text/event-stream");
      response.end();
      return;
    }
    response.writeHead(404);
    response.end();
  });
  const edge = httpsServer(tls, (request, response) => {
    const upstream = proxyRequest(
      {
        hostname: "127.0.0.1",
        port: 9150,
        path: request.url,
        method: request.method,
        headers: {
          ...request.headers,
          "x-forwarded-host": request.headers.host,
          "x-forwarded-proto": "https",
          "x-forwarded-for": "127.0.0.1",
        },
      },
      (res) => {
        response.writeHead(res.statusCode!, res.headers);
        res.pipe(response);
      },
    );
    upstream.on("error", () => {
      response.writeHead(503);
      response.end();
    });
    request.pipe(upstream);
  });
  let next: ReturnType<typeof spawn> | undefined,
    browser: Awaited<ReturnType<typeof chromium.launch>> | undefined;
  try {
    await pool.query(`CREATE SCHEMA ${schema}`);
    await pool.query(
      `CREATE TABLE ${schema}.hosted_chat_credentials(token_hash TEXT PRIMARY KEY,kind TEXT NOT NULL,payload TEXT NOT NULL,expires_at TIMESTAMPTZ NOT NULL)`,
    );
    await Promise.all([
      new Promise<void>((r) => provider.listen(9151, "127.0.0.1", r)),
      new Promise<void>((r) => api.listen(9152, "127.0.0.1", r)),
      // The runner can use port 443 on another interface. *.localhost
      // resolves to IPv6 loopback first, where this fixture alone listens.
      new Promise<void>((r) => edge.listen(443, "::1", r)),
    ]);
    next = spawn("node", [join(serverRoot, "server.js")], {
      stdio: "inherit",
      env: {
        ...process.env,
        PORT: "9150",
        HOSTNAME: "127.0.0.1",
        NODE_EXTRA_CA_CERTS: cert,
        CHAT_DOMAIN: "localhost",
        CHAT_LOGIN_LIMIT_PER_10_MINUTES: "6",
        CHAT_API_URL: "http://127.0.0.1:9152",
        CHAT_OIDC_ISSUER: issuer,
        CHAT_OIDC_CLIENT_ID: "broker-test",
        CHAT_OIDC_CLIENT_SECRET: "fixture-client",
        CHAT_SESSION_KEY: "12".repeat(32),
        CHAT_DATABASE_URL: url.toString(),
      },
    });
    const deadline = Date.now() + 60000;
    while (true) {
      try {
        if ((await fetch("http://127.0.0.1:9150/health")).ok) break;
      } catch {}
      assert.ok(Date.now() < deadline, "host readiness");
      await new Promise((r) => setTimeout(r, 250));
    }
    browser = await chromium.launch({ headless: true });
    const context = await browser.newContext({ ignoreHTTPSErrors: true }),
      page = await context.newPage(),
      host = "k3m9pq2r7x.localhost",
      origin = `https://${host}`;

    page.on("console", (entry) => {
      if (entry.type() === "error") console.error("Browser console:", entry.text());
    });
    page.on("pageerror", (error) => console.error("Browser error:", error.message));
    page.on("requestfailed", (request) =>
      console.error(
        "Browser request failed:",
        new URL(request.url()).pathname,
        request.failure()?.errorText,
      ),
    );
    assert.equal(
      (
        await context.request.get(
          `${origin}/api/chat/shared/01933b5a-0000-7000-8000-000000000001`,
          {
            headers: { "x-forwarded-for": "203.0.113.9" },
          },
        )
      ).status(),
      200,
      "signed-out shared transcript uses the public proxy path",
    );
    let handoff = "";
    page.on("response", (res) => {
      if (res.status() >= 400)
        console.error("Browser HTTP:", res.status(), new URL(res.url()).pathname);
    });
    page.on("request", (req) => {
      if (req.url().includes("/auth/complete?")) handoff = req.url();
    });
    await page.goto(`${origin}/auth/start?session=session_broker_test`, { timeout: 120000 });
    await page
      .waitForURL(`${origin}/?session=session_broker_test`, { timeout: 60000 })
      .catch(async (error) => {
        console.log("FAILED PAGE", await page.locator("body").innerText());
        throw error;
      });
    await page
      .waitForFunction(() => document.body.textContent?.includes("New chat"), undefined, {
        timeout: 120000,
      })
      .catch(async (error) => {
        console.log("FAILED PAGE", await page.locator("body").innerText());
        throw error;
      });
    const cookies = await context.cookies(),
      session = cookies.find((cookie) => cookie.name === "__Host-everruns_chat");
    assert.ok(session);
    assert.equal(session.domain, host);
    assert.equal(session.secure, true);
    assert.equal(session.httpOnly, true);
    assert.equal(session.sameSite, "Lax");
    assert.ok(!cookies.some((cookie) => cookie.value.includes("provider-fixture")));
    const rows = await pool.query(`SELECT kind,payload FROM ${schema}.hosted_chat_credentials`);
    assert.equal(rows.rows.filter((row) => row.kind === "session").length, 1);
    assert.ok(rows.rows.every((row) => !row.payload.includes("provider-fixture")));
    assert.equal((await context.request.get(`${origin}/api/sessions`)).status(), 200);
    const recovery = await (await context.request.get(`${origin}/api/chat/recovery`)).json();
    assert.match(recovery.scope, /^[A-Za-z0-9_-]{43}$/);
    assert.notEqual(recovery.scope, session.value, "recovery namespace is not a credential");
    assert.deepEqual(
      await (await context.request.get(`${origin}/api/chat/recovery`)).json(),
      recovery,
    );
    assert.deepEqual(await (await context.request.get(`${origin}/api/chat/profile`)).json(), {
      name: "Ada Lovelace",
      email: "ada@example.com",
      picture: "https://cdn.example/ada.png",
    });

    const sandboxPath = `${origin}/api/sessions/session_broker_test/mcp-apps/event_broker_test/view?document=1`;
    const sandboxResponse = await context.request.get(sandboxPath);
    assert.equal(sandboxResponse.status(), 200);
    assert.match(sandboxResponse.headers()["content-type"], /text\/html/);
    assert.match(sandboxResponse.headers()["content-security-policy"], /sandbox allow-scripts/);
    assert.equal(sandboxResponse.headers()["x-frame-options"], "SAMEORIGIN");
    await page.evaluate((src) => {
      const frame = document.createElement("iframe");
      frame.title = "Actual widget sandbox";
      frame.sandbox.add("allow-scripts");
      frame.src = src;
      document.body.append(frame);
    }, sandboxPath);
    await page
      .frameLocator('iframe[title="Actual widget sandbox"]')
      .getByText("Sandbox document")
      .waitFor();
    const sandboxFrame = page.frame({ url: sandboxPath });
    assert.ok(sandboxFrame);
    assert.equal(await sandboxFrame.evaluate(() => self.origin), "null");
    assert.equal(
      await sandboxFrame.evaluate(() => {
        try {
          document.cookie;
          return true;
        } catch {
          return false;
        }
      }),
      false,
    );
    // The URL is also opaque on direct navigation, without an iframe sandbox.
    const direct = await context.newPage();
    await direct.goto(sandboxPath);
    assert.equal(await direct.evaluate(() => self.origin), "null");
    await direct.close();

    assert.ok(handoff);
    assert.equal((await context.request.get(handoff)).status(), 400, "handoff replay");
    const sibling = "n4w8st6y2v.localhost";
    assert.equal(
      (
        await context.request.post(`${origin}/api/sessions`, {
          headers: { Origin: `https://${sibling}` },
          data: {},
        })
      ).status(),
      403,
      "sibling CSRF",
    );
    await context.addCookies([{ ...session, domain: sibling }]);
    assert.equal(
      (await context.request.get(`https://${sibling}/api/sessions`)).status(),
      401,
      "copied cookie is channel bound",
    );
    assert.equal(
      (
        await context.request.post(`${origin}/auth/logout`, { headers: { Origin: origin } })
      ).status(),
      204,
    );
    assert.equal(
      (await pool.query(`SELECT 1 FROM ${schema}.hosted_chat_credentials WHERE kind='session'`))
        .rowCount,
      0,
    );
    assert.equal((await context.request.get(`${origin}/api/sessions`)).status(), 401);
    assert.equal((await context.request.get(`${origin}/api/chat/recovery`)).status(), 401);
    assert.equal((await context.request.get(`${origin}/api/chat/profile`)).status(), 401);
    assert.ok(admissions >= 2);
    let limited = 0;
    for (let attempt = 0; attempt < 6; attempt++) {
      limited = (await context.request.get(`${origin}/auth/start`, { maxRedirects: 0 })).status();
    }
    assert.equal(limited, 429, "pre-auth login admission is rate limited");
    console.log(
      "PASS: HTTPS OIDC/PKCE broker, durable one-use handoff, encrypted host session, sibling isolation, revocation",
    );
  } finally {
    await browser?.close();
    next?.kill("SIGTERM");
    for (const server of [edge, provider, api]) {
      server.closeAllConnections();
      server.close();
    }
    await pool.query(`DROP SCHEMA IF EXISTS ${schema} CASCADE`);
    await pool.end();
    rmSync(temporary, { recursive: true, force: true });
  }
}
main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
