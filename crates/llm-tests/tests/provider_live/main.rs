#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]
//! Live provider tests: each one calls a real vendor API and needs its key.
//!
//! Decision: these never skip. A missing key fails the test, so a run that
//! reports green actually reached every vendor; nothing here is `#[ignore]`d
//! or returns early. They live in this unpublished crate, which only the
//! nightly `Live Provider Matrix` job tests (with Doppler secrets), instead of
//! next to the drivers, whose suite runs keyless on every PR.
//!
//! ```text
//! doppler run -- cargo test -p everruns-llm-tests --test provider_live -- --nocapture
//! ```

use std::sync::LazyLock;

mod anthropic_message_threads;
mod anthropic_native_async;
mod anthropic_parallel_tool_calls;
mod decision_discovery;
mod discovery;
mod ergo;
mod gemini_stateless;
// Paused 2026-10-31: the Fireworks account is suspended (spending limit), so
// every call returns 412. Restore `fireworks_chat.rs` from git history and
// re-add its `mod` once billing is restored.
mod meta_model_api;
mod openai_astra_compaction;
mod openai_cache_growth;
mod openai_completions_max_tokens;
mod openai_hosted_tools;
mod openai_images;
mod openai_native_async;
mod openai_parallel_tool_calls;
mod openrouter_chat;
mod openrouter_discovery;

/// Runs one live test on the runtime every test in this binary shares.
///
/// Drivers share one process-wide HTTP client, and a pooled connection is
/// driven by the runtime that opened it. `#[tokio::test]` gives each test its
/// own runtime, so a test that finished took down connections other tests were
/// still reading from: about 1 run in 100 lost a response that way ("error
/// decoding response body", or an Anthropic thread replayed after the retry).
/// A real host has one runtime, so the tests use one too. Write live tests as
/// `#[test] fn name() { crate::live(async move { ... }) }`.
pub(crate) fn live<F: Future>(test: F) -> F::Output {
    static RUNTIME: LazyLock<tokio::runtime::Runtime> =
        LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
    RUNTIME.block_on(test)
}

/// A connection task started by one test must keep running after that test.
#[test]
fn tasks_outlive_the_test_that_started_them() {
    let (request, requested) = tokio::sync::oneshot::channel::<()>();
    let (respond, response) = tokio::sync::oneshot::channel::<()>();
    live(async move {
        tokio::spawn(async move {
            requested.await.unwrap();
            respond.send(()).unwrap();
        });
    });
    request.send(()).expect("the task must still be running");
    live(response).unwrap();
}

/// Attempts a live call gets when it dies in transport: the live matrix's
/// budget (three attempts).
pub(crate) const TRANSPORT_ATTEMPTS: u32 = 3;

/// Whether a failed attempt died in transport rather than in the behavior under
/// test. Nightlies lost runs to OpenAI dropping the stream mid-body ("error
/// decoding response body": native async on 2026-10-31, hosted web search on
/// 2026-11-02); the matrix already retries that class
/// (`llm_test_matrix::is_transient_transport_error`). Kept narrow: a provider
/// or contract error still fails on the first attempt.
pub(crate) fn is_transient_transport(message: &str) -> bool {
    let message = message.to_ascii_lowercase();
    [
        "transport error",
        "error decoding response body",
        // reqwest: the request produced no HTTP response (connect/TLS failure).
        "error sending request",
        "connection reset",
        "connection closed",
        "unexpected eof",
        "incomplete message",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}
