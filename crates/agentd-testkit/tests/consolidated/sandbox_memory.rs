//! What sandbox pushes cost an executor in memory when many sessions start
//! their sandboxes at once.
//!
//! Decision: a check in CI, measured, not estimated. On 2026-12-07 both
//! live executors (1 GiB, 64 slots) were OOM-killed 19 times; the sandbox
//! sync read changed files 16 at a time per session, several copies each,
//! with no bound across sessions. Pushes now hold file bytes under one
//! executor-wide budget (`PUSH_BYTES_IN_FLIGHT`, 64 MiB), one file at a time
//! per session, and nothing is read back. Here 64 sessions each push an
//! 8 MiB session file into a fresh sandbox at the same moment (512 MiB of
//! files), and a counting allocator measures the peak the pushes add over
//! the heap before them. Measured 2026-12-07: 145 MiB with the budget, 440
//! MiB with it removed (the check fails then).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use everruns_agentd_testkit::local_sandbox;
use serde_json::json;
use support::Fleet;

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = unsafe { System.alloc(layout) };
        if !ptr.is_null() {
            let now = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(now, Ordering::Relaxed);
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

const SESSIONS: usize = 64;
const FILE: usize = 8 * 1024 * 1024;
const MIB: usize = 1024 * 1024;

#[tokio::test(flavor = "multi_thread")]
async fn sixty_four_sandboxes_starting_at_once_keep_the_heap_flat() {
    let mut fleet = Fleet::start().await;
    fleet.executor_with(1, SESSIONS);
    let mut sessions = Vec::new();
    for _ in 0..SESSIONS {
        let mut definition = everruns_agentd_testkit::definition("sandbox").unwrap();
        // Each provider call takes 1.5 s, so all 64 pushes overlap: each holds its file through the provider call.
        definition["capabilities"] = json!([local_sandbox::capability(1_500, 0)]);
        let created = fleet
            .post("/v1/sessions", json!({ "agent": definition }))
            .await;
        let session = created["id"].as_str().unwrap().to_owned();
        fleet
            .post(
                &format!("/v1/sessions/{session}/fs/big.txt"),
                json!({ "content": "x".repeat(FILE) }),
            )
            .await;
        sessions.push(session);
    }

    let base = LIVE.load(Ordering::Relaxed);
    PEAK.store(base, Ordering::Relaxed);
    for session in &sessions {
        fleet.say(session, "sh wc -c /workspace/big.txt").await;
    }
    for session in &sessions {
        fleet.turns(session, 1).await;
    }
    let added = PEAK.load(Ordering::Relaxed).saturating_sub(base);
    println!(
        "{SESSIONS} pushes of {} MiB: peak heap added {} MiB",
        FILE / MIB,
        added / MIB
    );

    for session in &sessions {
        let sandbox = local_sandbox::sandboxes_of(session).pop().unwrap();
        let pushed = std::fs::metadata(local_sandbox::workspace(&sandbox).join("big.txt")).unwrap();
        assert_eq!(pushed.len() as usize, FILE, "{session} got its file");
    }
    // The budget is 64 MiB of file bytes; a push holds about two copies of
    // the file it writes (stored text, decoded bytes). Without the budget
    // this run added 440 MiB.
    assert!(
        added < 300 * MIB,
        "pushes added {} MiB of heap",
        added / MIB
    );
}
