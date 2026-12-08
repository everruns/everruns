//! The sandbox mount end to end, without a kernel: `fsdmount`'s logic over
//! its real HTTP client, against the file service (`fsd.rs`) in front of a
//! three-node shard and the object store (session files redesign,
//! 2026-12-07). The FUSE adapter itself is checked on a live sandbox.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

mod support;

use std::sync::Arc;
use std::time::Duration;

use everruns_agentd::fsd::{Fsd, mint};
use everruns_agentd::gateway::Gateway;
use fsdmount::remote::Http;
use fsdmount::{Fs, ROOT};
use serde_json::{Value, json};
use support::Fleet;

const KEY: &[u8] = b"fsd-mount-test-key";

async fn serve(fleet: &Fleet) -> String {
    let fsd = Fsd::with_key(Gateway::new(fleet.topology()), fleet.store(), KEY.to_vec());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, fsd.router().into_make_service())
            .await
            .unwrap();
    });
    format!("http://{addr}")
}

/// A mount over the real client. Its blocking client must be made and
/// dropped off the runtime, so tests hand it to [`blocking`] closures and
/// finish with [`unmount`].
async fn mount(base: &str, token: &str) -> Arc<Fs<Http>> {
    let (base, token) = (base.to_owned(), token.to_owned());
    blocking(move || Arc::new(Fs::new(Http::new(&base, &token).unwrap()))).await
}

async fn unmount(fs: Arc<Fs<Http>>) {
    blocking(move || drop(fs)).await
}

/// Run blocking mount calls off the runtime, as the FUSE threads do.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

async fn read(fleet: &Fleet, session: &str, path: &str) -> Option<String> {
    let response = fleet
        .http
        .get(format!("{}/v1/sessions/{session}/fs{path}", fleet.base()))
        .send()
        .await
        .unwrap();
    if !response.status().is_success() {
        return None;
    }
    let body: Value = response.json().await.unwrap();
    let file = if body["content"].is_null() {
        &body["data"]
    } else {
        &body
    };
    file["content"].as_str().map(str::to_owned)
}

fn names(fs: &Fs<Http>, ino: u64) -> Vec<String> {
    fs.readdir(ino)
        .unwrap()
        .into_iter()
        .map(|n| n.path)
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mounted_folder_reads_and_writes_session_files() {
    let fleet = Fleet::start().await;
    let base = serve(&fleet).await;
    let session = fleet.create_in("slow", 0).await;
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/notes/plan.md"),
            json!({ "content": "step one" }),
        )
        .await;
    let sid = session.parse().unwrap();
    let token = mint(KEY, sid, "sbx-test", Duration::from_secs(600));
    let fs = mount(&base, &token).await;

    // What a file tool wrote shows in the folder.
    let f = fs.clone();
    let (root, plan) = blocking(move || {
        let notes = f.lookup(ROOT, "notes").unwrap();
        let ino = f.lookup(notes.ino, "plan.md").unwrap().ino;
        let fh = f.open(ino, false).unwrap();
        let body = f.read(fh, 0, 4096).unwrap();
        f.release(fh).unwrap();
        (names(&f, ROOT), String::from_utf8(body).unwrap())
    })
    .await;
    assert_eq!(root, ["/notes"]);
    assert_eq!(plan, "step one");

    // What the shell writes reaches the session: a small file inline, a
    // large one through the object store, an edit in place.
    let big = "x".repeat(100 * 1024);
    let f = fs.clone();
    let b = big.clone();
    blocking(move || {
        let (_, fh) = f.create(ROOT, "small.txt").unwrap();
        f.write(fh, 0, b"hello").unwrap();
        f.release(fh).unwrap();
        let out = f.mkdir(ROOT, "outputs").unwrap();
        let (_, fh) = f.create(out.ino, "big.log").unwrap();
        for (i, chunk) in b.as_bytes().chunks(4096).enumerate() {
            f.write(fh, (i * 4096) as u64, chunk).unwrap();
        }
        f.release(fh).unwrap();
        let notes = f.lookup(ROOT, "notes").unwrap();
        let ino = f.lookup(notes.ino, "plan.md").unwrap().ino;
        let fh = f.open(ino, false).unwrap();
        f.write(fh, 8, b", two").unwrap();
        f.release(fh).unwrap();
    })
    .await;
    assert_eq!(read(&fleet, &session, "/small.txt").await.unwrap(), "hello");
    assert_eq!(
        read(&fleet, &session, "/outputs/big.log").await.unwrap(),
        big
    );
    assert_eq!(
        read(&fleet, &session, "/notes/plan.md").await.unwrap(),
        "step one, two"
    );

    // Rename and delete.
    let f = fs.clone();
    blocking(move || {
        f.rename(ROOT, "small.txt", ROOT, "renamed.txt").unwrap();
        let notes = f.lookup(ROOT, "notes").unwrap();
        f.unlink(notes.ino, "plan.md").unwrap();
        assert_eq!(
            f.rename(ROOT, "outputs", ROOT, "moved").unwrap_err(),
            libc::EXDEV
        );
    })
    .await;
    assert!(read(&fleet, &session, "/small.txt").await.is_none());
    assert_eq!(
        read(&fleet, &session, "/renamed.txt").await.unwrap(),
        "hello"
    );
    assert!(read(&fleet, &session, "/notes/plan.md").await.is_none());

    // A second mount (another sandbox of the session) sees it all, the big
    // file read back from the store.
    let other = mount(&base, &mint(KEY, sid, "sbx-two", Duration::from_secs(600))).await;
    let b = big.clone();
    blocking(move || {
        let out = other.lookup(ROOT, "outputs").unwrap();
        let node = other.lookup(out.ino, "big.log").unwrap();
        assert_eq!(node.size, b.len() as u64);
        let fh = other.open(node.ino, false).unwrap();
        assert_eq!(other.read(fh, 0, u32::MAX).unwrap(), b.as_bytes());
        other.release(fh).unwrap();
    })
    .await;
    unmount(fs).await;
    fleet.check();
}

#[tokio::test(flavor = "multi_thread")]
async fn tokens_reach_one_session_only() {
    let fleet = Fleet::start().await;
    let base = serve(&fleet).await;
    let mine = fleet.create_in("slow", 0).await;
    let theirs = fleet.create_in("slow", 0).await;
    fleet
        .post(
            &format!("/v1/sessions/{theirs}/fs/secret.txt"),
            json!({ "content": "not yours" }),
        )
        .await;
    let ttl = Duration::from_secs(600);

    // My token lists my (empty) session, never theirs.
    let fs = mount(&base, &mint(KEY, mine.parse().unwrap(), "sbx", ttl)).await;
    blocking(move || {
        assert!(fs.readdir(ROOT).unwrap().is_empty());
        assert_eq!(fs.lookup(ROOT, "secret.txt").unwrap_err(), libc::ENOENT);
    })
    .await;

    // A token signed with another key, an expired one, a mangled one and
    // none at all are refused, and the mount reports EACCES.
    let tid = theirs.parse().unwrap();
    for token in [
        mint(b"some-other-key", tid, "sbx", ttl),
        mint(KEY, tid, "sbx", Duration::ZERO),
        format!("{}x", mint(KEY, tid, "sbx", ttl)),
        String::new(),
    ] {
        let fs = mount(&base, &token).await;
        let errno = blocking(move || fs.readdir(ROOT).unwrap_err()).await;
        assert_eq!(errno, libc::EACCES, "token {token:?}");
    }
    let raw = fleet
        .http
        .get(format!("{base}/v1/fsd/tree"))
        .send()
        .await
        .unwrap();
    assert_eq!(raw.status().as_u16(), 401);
    fleet.check();
}
