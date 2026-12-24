---
title: Framework crates need Rust 1.96
description: Bashkit 0.21.1 moves the embedded shell and Python to Wasmtime 49.0.6, which fixes six Wasmtime advisories and raises the minimum Rust to 1.96.
date: 2026-11-19
supersededBy: 2026-11-27-framework-rust-1-100
kind: breaking
significance: minor
products: [framework, platform]
release: "0.54.0"
surfaces: [code, operations]
links:
  docs: [/framework/deployment/]
  prs: [everruns/everruns#5520]
---

> The experimental Serve crates have since been retired. See the [current deployment guide](/framework/deployment/).

The published Everruns crates now build with Rust 1.96.0 or later. Rust 1.94 and
1.95 stop compiling once you take the next release.

The change comes from Bashkit 0.21.1, which Everruns now uses for the shell and
embedded Python. It moves from Wasmtime 48.0.8 to 49.0.6, fixing RustSec
advisories RUSTSEC-2026-0566 through RUSTSEC-2026-0571. Wasmtime 49 needs Rust
1.96, so the crates' `rust-version` follows it.

If your application embeds the Framework, as in the
[serve tutorial](https://github.com/everruns/everruns/blob/73ba620812d4585051951b1c1c78ba0c6aaf4e2f/docs/framework/serve-tutorial.md), update the toolchain and refresh
the lockfile:

```sh
rustup update 1.96.0
cargo update -p bashkit
```

Pin `1.96.0` in `rust-toolchain.toml` if you build with a fixed toolchain.
Self-hosted Platform images already build with Rust 1.96 and need no change.
