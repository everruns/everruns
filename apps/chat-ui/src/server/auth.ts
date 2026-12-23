// THREAT[TM-AUTH-039]: browser-bound, one-use handoffs and host-only opaque sessions.
import { createHash, createPublicKey, verify } from "node:crypto";
import { cookies } from "next/headers";
import {
  settings,
  channelOf,
  hostOf,
  hostLabel,
  bootstrap,
  publicationLabel,
  runtimePath,
} from "./config";
import { viewerFromIdToken, type Viewer } from "../profile";
import { random, hash, save, read, remove, updateSession, admitLogin } from "./store";
const SESSION = "__Host-everruns_chat",
  BROWSER = "__Host-everruns_chat_flow",
  BROKER = "__Host-everruns_chat_broker";
const attrs = { httpOnly: true, secure: true, sameSite: "lax" as const, path: "/" };
type Flow = {
  channel: string;
  host: string;
  browser: string;
  verifier: string;
  nonce: string;
  selectedSession?: string;
  returnTo?: string;
};
type Session = {
  recoveryId?: string;
  channel: string;
  identity: string;
  refresh?: string;
  subject: string;
  expires: number;
};
/**
 * Display profile for this host's sealed session. The ID token was verified at
 * login and on refresh; only the name, email and https picture are returned.
 */
export async function viewerFor(request: Request): Promise<Viewer | null> {
  const token = (await cookies()).get(SESSION)?.value;
  if (!token) return null;
  const session = await read<Session>("session", token);
  if (!session || session.channel !== (await channelOf(request))) return null;
  return viewerFromIdToken(session.identity);
}

/** Non-credential namespace for local intent, renewed at each browser login. */
export async function recoveryScope(request: Request): Promise<string | null> {
  const token = (await cookies()).get(SESSION)?.value;
  if (!token) return null;
  const session = await read<Session>("session", token);
  return session?.channel === (await channelOf(request)) ? (session.recoveryId ?? null) : null;
}
async function discovery() {
  const cfg = settings();
  const response = await fetch(`${cfg.issuer}/.well-known/openid-configuration`, {
    signal: AbortSignal.timeout(10000),
    cache: "no-store",
    redirect: "error",
  });
  if (!response.ok) throw new Error("Identity unavailable");
  const metadata = await response.json();
  if (metadata.issuer !== cfg.issuer) throw new Error("Unexpected issuer");
  for (const name of ["authorization_endpoint", "token_endpoint", "jwks_uri"]) {
    if (new URL(metadata[name]).origin !== new URL(cfg.issuer).origin)
      throw new Error("Unexpected identity endpoint");
  }
  return metadata;
}
async function identity(token: string, nonce?: string) {
  const cfg = settings(),
    parts = token.split(".");
  if (parts.length !== 3 || token.length > 16384) throw new Error("Invalid identity");
  const header = JSON.parse(Buffer.from(parts[0], "base64url").toString());
  if (header.alg !== "RS256") throw new Error("Invalid algorithm");
  const metadata = await discovery();
  const response = await fetch(metadata.jwks_uri, {
    signal: AbortSignal.timeout(10000),
    redirect: "error",
  });
  if (!response.ok) throw new Error("Identity unavailable");
  const keys = await response.json();
  const jwk = keys.keys.find(
    (key: { kid: string; kty: string }) => key.kid === header.kid && key.kty === "RSA",
  );
  if (
    !jwk ||
    !verify(
      "RSA-SHA256",
      Buffer.from(`${parts[0]}.${parts[1]}`),
      createPublicKey({ key: jwk, format: "jwk" }),
      Buffer.from(parts[2], "base64url"),
    )
  )
    throw new Error("Invalid signature");
  const claims = JSON.parse(Buffer.from(parts[1], "base64url").toString());
  const now = Date.now() / 1000;
  if (
    claims.iss !== cfg.issuer ||
    claims.aud !== cfg.clientId ||
    typeof claims.sub !== "string" ||
    !claims.sub ||
    !Number.isFinite(claims.exp) ||
    claims.exp <= now ||
    claims.iat > now + 60 ||
    (nonce !== undefined && claims.nonce !== nonce)
  )
    throw new Error("Invalid claims");
  return claims as { sub: string; exp: number };
}
export async function tokenFor(request: Request): Promise<string | null> {
  const channel = await channelOf(request),
    jar = await cookies(),
    token = jar.get(SESSION)?.value;
  if (!token) return null;
  const session = await read<Session>("session", token);
  if (!session || session.channel !== channel) return null;
  let current = session;
  if (current.expires < Date.now() / 1000 + 60) {
    const refreshed = await updateSession<Session>(token, async (value) => {
      if (value.channel !== channel) return null;
      if (value.expires >= Date.now() / 1000 + 60) return value;
      if (!value.refresh) return null;
      const cfg = settings(),
        metadata = await discovery();
      const response = await fetch(metadata.token_endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "refresh_token",
          refresh_token: value.refresh,
          client_id: cfg.clientId,
          client_secret: cfg.clientSecret,
        }),
        signal: AbortSignal.timeout(10000),
        redirect: "error",
      });
      if (!response.ok) return null;
      const tokens = await response.json(),
        claims = await identity(tokens.id_token);
      if (claims.sub !== value.subject) return null;
      return {
        ...value,
        identity: tokens.id_token,
        refresh: tokens.refresh_token ?? value.refresh,
        expires: claims.exp,
      };
    });
    if (!refreshed) return null;
    current = refreshed;
  }
  // Exchange proves the provider binding and rechecks channel liveness/policy
  // on every request. A browser session never renews runtime authority itself.
  const response = await fetch(`${settings().upstream}${runtimePath(channel)}/runtime-auth`, {
    method: "POST",
    headers: { Authorization: `Bearer ${current.identity}` },
    cache: "no-store",
    signal: AbortSignal.timeout(10000),
  });
  if (!response.ok) return null;
  return (await response.json()).access_token;
}
/**
 * Continue sign-in on the chat's own host from a page, not a redirect.
 * Chromium applies the provider's `form-action` policy to every redirect after
 * its password form, and a provider allows only the registered callback on the
 * broker host, so a redirect from there to the chat's host is blocked.
 * `target` is built here from a checked host label and an encoded code.
 */
function continueTo(target: string): Response {
  return new Response(
    `<!doctype html><meta charset="utf-8"><title>Signing in</title><meta http-equiv="refresh" content="0;url=${target}"><p><a href="${target}">Continue to the chat</a></p>`,
    { headers: { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" } },
  );
}
export async function authenticate(request: Request, action: string): Promise<Response> {
  const cfg = settings(),
    jar = await cookies(),
    url = new URL(request.url);
  if (action === "start") {
    await admitLogin(request.headers.get("x-forwarded-for") ?? "direct");
    const label = hostLabel(hostOf(request), cfg.domain);
    if (!label) throw new Error("Unknown chat host");
    const channel = await channelOf(request);
    await bootstrap(channel);
    const browser = random();
    const selected = url.searchParams.get("session");
    const selectedSession =
      selected && selected.length <= 128 && /^session_[A-Za-z0-9_-]+$/.test(selected)
        ? selected
        : undefined;
    jar.set(BROWSER, browser, { ...attrs, maxAge: 600 });
    const flow = await save(
      "flow",
      {
        channel,
        host: label,
        browser: hash(browser),
        verifier: random(),
        nonce: random(),
        selectedSession,
        returnTo: /^\/(chats|rooms|memory)\/[a-z][a-z0-9-]{1,46}[a-z0-9]$/.test(
          url.searchParams.get("returnTo") ?? "",
        )
          ? url.searchParams.get("returnTo")!
          : undefined,
      } satisfies Flow,
      600,
    );
    return Response.redirect(`${cfg.broker}/auth/authorize?flow=${encodeURIComponent(flow)}`, 303);
  }
  if (hostOf(request) === `login.${cfg.domain}`) {
    if (action === "authorize") {
      await admitLogin(request.headers.get("x-forwarded-for") ?? "direct");
      const flowId = url.searchParams.get("flow") ?? "",
        flow = await read<Flow>("flow", flowId);
      if (!flow) throw new Error("Expired login");
      jar.set(BROKER, flowId, { ...attrs, maxAge: 600 });
      const metadata = await discovery();
      const target = new URL(metadata.authorization_endpoint);
      target.search = new URLSearchParams({
        client_id: cfg.clientId,
        redirect_uri: `${cfg.broker}/auth/callback`,
        response_type: "code",
        scope: "openid profile email offline_access",
        state: flowId,
        nonce: flow.nonce,
        code_challenge: createHash("sha256").update(flow.verifier).digest("base64url"),
        code_challenge_method: "S256",
      }).toString();
      return Response.redirect(target, 303);
    }
    if (action === "callback") {
      const state = url.searchParams.get("state") ?? "";
      if (!state || jar.get(BROKER)?.value !== state) throw new Error("Invalid login state");
      const flow = await read<Flow>("flow", state, true);
      if (!flow) throw new Error("Expired login");
      jar.set(BROKER, "", { ...attrs, maxAge: 0 });
      const metadata = await discovery();
      const response = await fetch(metadata.token_endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({
          grant_type: "authorization_code",
          code: url.searchParams.get("code") ?? "",
          redirect_uri: `${cfg.broker}/auth/callback`,
          client_id: cfg.clientId,
          client_secret: cfg.clientSecret,
          code_verifier: flow.verifier,
        }),
        redirect: "error",
        signal: AbortSignal.timeout(10000),
      });
      if (!response.ok) throw new Error("Sign-in failed");
      const tokens = await response.json(),
        claims = await identity(tokens.id_token, flow.nonce);
      const code = await save(
        "handoff",
        {
          ...flow,
          identity: tokens.id_token,
          refresh: tokens.refresh_token,
          subject: claims.sub,
          expires: claims.exp,
        },
        60,
      );
      if (!publicationLabel(flow.host)) throw new Error("Invalid login destination");
      return continueTo(
        `https://${flow.host}.${cfg.domain}/auth/complete?code=${encodeURIComponent(code)}`,
      );
    }
    throw new Error("Unknown login route");
  }
  const channel = await channelOf(request);
  if (action === "complete") {
    const code = url.searchParams.get("code") ?? "",
      pending = await read<Flow & Session>("handoff", code);
    const browser = jar.get(BROWSER)?.value;
    if (!pending || pending.channel !== channel || !browser || hash(browser) !== pending.browser)
      throw new Error("Invalid login destination");
    const consumed = await read<Flow & Session>("handoff", code, true);
    if (!consumed) throw new Error("Login already used");
    await bootstrap(channel);
    const admitted = await fetch(`${cfg.upstream}${runtimePath(channel)}/runtime-auth`, {
      method: "POST",
      headers: { Authorization: `Bearer ${consumed.identity}` },
      signal: AbortSignal.timeout(10000),
      cache: "no-store",
    });
    if (!admitted.ok) throw new Error("This identity cannot access this chat");
    const session = await save(
      "session",
      {
        channel,
        recoveryId: random(),
        identity: consumed.identity,
        refresh: consumed.refresh,
        subject: consumed.subject,
        expires: consumed.expires,
      } satisfies Session,
      30 * 86400,
    );
    jar.set(SESSION, session, { ...attrs, maxAge: 30 * 86400 });
    jar.set(BROWSER, "", { ...attrs, maxAge: 0 });
    const destination = consumed.selectedSession
      ? `?session=${encodeURIComponent(consumed.selectedSession)}`
      : "";
    return new Response(null, {
      status: 303,
      headers: {
        Location: `https://${hostOf(request)}${consumed.returnTo ?? "/"}${destination}`,
        // A different login must not inherit the previous user's offline copies.
        "Clear-Site-Data": '"storage", "cache"',
        "Cache-Control": "no-store",
      },
    });
  }
  throw new Error("Unknown login route");
}
export async function logout() {
  const jar = await cookies(),
    token = jar.get(SESSION)?.value;
  if (token) await remove("session", token);
  jar.set(SESSION, "", { ...attrs, maxAge: 0 });
}
