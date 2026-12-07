# everruns-egress-proxy

> Tenant HTTP(S) and SOCKS5 egress proxy for Everruns deployments.

`everruns-egress-proxy` routes tenant-initiated outbound HTTP(S) and sandbox
SOCKS5 traffic through a dedicated egress boundary. It verifies short-lived
signed tokens and sandbox credentials minted by `everruns-core`, enforces the
SSRF address floor and port policy, applies per-organization rate/byte/concurrency
caps, and reports usage and abuse signals back to the control plane.

Part of the [Everruns](https://everruns.com) ecosystem, the durable agentic
harness engine for building unstoppable agents. It pairs with `everruns-core`
for token verification and deploys alongside `everruns-server` and
`everruns-worker`.

## Usage

```bash
EVERRUNS_EGRESS_PROXY_SECRET="$(openssl rand -hex 32)" \
  everruns-egress-proxy
```

## What It Provides

- Authenticated HTTP(S) forward proxy (`EGRESS_PROXY_ADDR`, default `0.0.0.0:4750`)
- Authenticated SOCKS5 proxy for sandbox providers (`EGRESS_PROXY_SOCKS_ADDR`)
- Health probe listener (`EGRESS_PROXY_HEALTH_ADDR`, default `0.0.0.0:4751`)
- Re-verified SSRF floor on resolved connect addresses and blocked SMTP ports
- Pluggable per-org limit sources (`limits::LimitsSource`) and usage sinks (`usage::UsageSink`)

## Documentation

- [Tenant egress proxy environment variables](https://everruns.com/docs/sre/environment-variables/#tenant-egress-proxy)
- [Everruns documentation](https://everruns.com/docs)

## License

Licensed under the [MIT License](https://github.com/everruns/everruns/blob/main/LICENSE).
