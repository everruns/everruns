//! A session's workspace list leaves shard memory when the session goes
//! idle (session files redesign, 2026-12-07; `files.rs`): the leader
//! stores it in the object store, every replica drops it, and the next
//! read or write loads it back. Only after the shard runs protocol 3.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

use crate::support;

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::Fleet;

#[test]
fn raft_cannot_claim_another_nodes_unstarted_port() {
    let api = tokio::net::TcpSocket::new_v4().unwrap();
    api.set_reuseaddr(true).unwrap();
    api.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let addr = api.local_addr().unwrap();
    assert!(matches!(
        support::reserve_raft(addr),
        Err(error) if error.kind() == std::io::ErrorKind::AddrInUse
    ));
}

/// Every replica of shard 0's view of `session`.
async fn replicas(fleet: &Fleet, session: &str) -> Vec<Value> {
    let mut out = Vec::new();
    for (_, addr) in fleet.addrs(0) {
        let Ok(response) = fleet
            .http
            .get(format!("http://{addr}/shard/sessions/{session}"))
            .send()
            .await
        else {
            continue;
        };
        if let Ok(body) = response.json::<Value>().await
            && body["found"] == "here"
        {
            out.push(body["value"].clone());
        }
    }
    out
}

async fn all_unloaded(fleet: &Fleet, session: &str, version: u64) -> bool {
    let views = replicas(fleet, session).await;
    views.len() == 3
        && views.iter().all(|v| {
            v["files_unloaded"] == true && v["files_resident"] == 0 && v["files_version"] == version
        })
}

/// A single read per replica, retaining only fields relevant to the unload
/// predicate. The full session view can contain configuration and must not
/// appear in CI failure logs.
async fn unload_observation(fleet: &Fleet, session: &str, version: u64) -> (bool, Vec<String>) {
    let mut matched = 0;
    let mut observations = Vec::new();
    for (node, addr) in fleet.addrs(0) {
        let response = match fleet
            .http
            .get(format!("http://{addr}/shard/sessions/{session}"))
            .send()
            .await
        {
            Ok(response) => response,
            Err(error) => {
                observations.push(format!(
                    "replica {node}: request failed (timeout={}, connect={})",
                    error.is_timeout(),
                    error.is_connect()
                ));
                continue;
            }
        };
        let status = response.status();
        let body = match response.json::<Value>().await {
            Ok(body) => body,
            Err(_) => {
                observations.push(format!("replica {node}: HTTP {status}, invalid JSON"));
                continue;
            }
        };
        if body["found"] != "here" {
            observations.push(format!("replica {node}: HTTP {status}, found != here"));
            continue;
        }
        let view = &body["value"];
        let resident = &view["files_resident"];
        let unloaded = &view["files_unloaded"];
        let observed_version = &view["files_version"];
        observations.push(format!(
            "replica {node}: HTTP {status}, version={observed_version}, resident={resident}, unloaded={unloaded}"
        ));
        if view["files_unloaded"] == true
            && view["files_resident"] == 0
            && view["files_version"] == version
        {
            matched += 1;
        }
    }
    (matched == 3 && observations.len() == 3, observations)
}

async fn read(fleet: &Fleet, session: &str, path: &str) -> String {
    let body = fleet.get(&format!("/v1/sessions/{session}/fs{path}")).await;
    let file = if body["content"].is_null() {
        &body["data"]
    } else {
        &body
    };
    file["content"].as_str().unwrap_or_default().to_owned()
}

async fn finalize(fleet: &Fleet, version: u32) {
    let leader = fleet.leader(0).await;
    let addr = fleet
        .addrs(0)
        .into_iter()
        .find(|(id, _)| *id == leader)
        .unwrap()
        .1;
    let finalized = fleet
        .http
        .post(format!("http://{addr}/shard/protocol/finalize"))
        .json(&json!({ "version": version }))
        .send()
        .await
        .unwrap();
    assert!(
        finalized.status().is_success(),
        "{}",
        finalized.text().await.unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_workspace_list_leaves_memory_and_comes_back_on_use() {
    let mut fleet = Fleet::start_isolated_with_token("workspace-lists-token").await;
    for node in 1..=3 {
        fleet.restart_with(0, node, |cfg| {
            cfg.unload_idle = Some(Duration::from_secs(1))
        });
        fleet.leader(0).await;
    }
    let session = fleet.create_in("slow", 0).await;
    let big = "b".repeat(40 * 1024);
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/notes/a.md"),
            json!({ "content": "alpha" }),
        )
        .await;
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/data/big.txt"),
            json!({ "content": big }),
        )
        .await;
    let version = replicas(&fleet, &session)
        .await
        .iter()
        .filter_map(|v| v["files_version"].as_u64())
        .max()
        .unwrap();
    assert!(version >= 2);

    // Protocol 2: an older member could still be in the shard, so the list
    // stays in memory however long the session idles.
    tokio::time::sleep(Duration::from_secs(4)).await;
    for view in replicas(&fleet, &session).await {
        assert_eq!(view["files_unloaded"], false, "{view}");
        assert!(view["files_resident"].as_u64().unwrap() >= 4, "{view}");
    }

    finalize(&fleet, 2).await;
    finalize(&fleet, 3).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let (unloaded, observations) = unload_observation(&fleet, &session, version).await;
        if unloaded {
            break;
        }
        fleet.check();
        assert!(
            Instant::now() < deadline,
            "timed out: every replica unloads the idle list; {}",
            observations.join("; ")
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    // A read loads it back, with the stored blob behind the big file.
    assert_eq!(read(&fleet, &session, "/notes/a.md").await, "alpha");
    assert_eq!(read(&fleet, &session, "/data/big.txt").await, big);

    // A write commits on every replica, each loading the list first.
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/notes/b.md"),
            json!({ "content": "beta" }),
        )
        .await;
    let views = replicas(&fleet, &session).await;
    let after = version + 1;
    fleet
        .until("every replica applies the write", || async {
            let views = replicas(&fleet, &session).await;
            views.len() == 3 && views.iter().all(|v| v["files_version"] == after)
        })
        .await;
    drop(views);
    assert_eq!(read(&fleet, &session, "/notes/b.md").await, "beta");
    let listing = fleet
        .get(&format!("/v1/sessions/{session}/fs?recursive=true"))
        .await;
    let text = listing.to_string();
    for path in ["/notes/a.md", "/notes/b.md", "/data/big.txt"] {
        assert!(text.contains(path), "{path} listed: {text}");
    }

    // Unloaded again, then through a snapshot and a restart: a replica
    // that comes back from its snapshot holds only the header and still
    // serves the files.
    fleet
        .until("the new version unloads too", || {
            all_unloaded(&fleet, &session, after)
        })
        .await;
    for (_, addr) in fleet.addrs(0) {
        fleet
            .http
            .post(format!("http://{addr}/shard/snapshot"))
            .send()
            .await
            .unwrap();
    }
    fleet.kill_node(0, 1);
    fleet.start_node(0, 1);
    fleet.leader(0).await;
    fleet
        .until("the restarted replica rejoins unloaded", || {
            all_unloaded(&fleet, &session, after)
        })
        .await;
    assert_eq!(read(&fleet, &session, "/notes/a.md").await, "alpha");
    assert_eq!(read(&fleet, &session, "/data/big.txt").await, big);
    fleet
        .post(
            &format!("/v1/sessions/{session}/fs/notes/c.md"),
            json!({ "content": "gamma" }),
        )
        .await;
    fleet
        .until(
            "every replica, the restarted one too, applies it",
            || async {
                let views = replicas(&fleet, &session).await;
                views.len() == 3 && views.iter().all(|v| v["files_version"] == after + 1)
            },
        )
        .await;
    assert_eq!(read(&fleet, &session, "/notes/c.md").await, "gamma");
    fleet.check();
}
