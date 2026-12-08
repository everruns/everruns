use super::*;
use everruns_contracts::runtime::session_file::InitialFile;
use everruns_contracts::typed_id::SessionId;
use everruns_core::{ContentPart, message::FileContentPart};

use crate::storage::CreateFileRow;

fn seeds(seen: &Stub) -> Vec<Value> {
    seen.lock()
        .commands
        .iter()
        .filter(|(_, command, body)| command == "fs" && body["op"] == "seed")
        .map(|(_, _, body)| body.clone())
        .collect()
}

#[tokio::test]
async fn small_uploads_share_a_seed_and_foreign_uploads_are_rejected() {
    let (cp, seen, _) = control_plane().await;
    let plane = for_org(&cp, ORG).await.unwrap();
    let session = SessionId::new();
    let mut parts = vec![ContentPart::text("see attachments")];
    for index in 0..10 {
        let row = cp
            .db
            .create_file(
                ORG,
                CreateFileRow {
                    org_id: ORG,
                    filename: Some(format!("{index}.txt")),
                    content_type: "text/plain".into(),
                    size_bytes: 5,
                    data: b"hello".to_vec(),
                    metadata: json!({}),
                },
            )
            .await
            .unwrap();
        parts.push(ContentPart::File(FileContentPart::new(row.id)));
    }
    super::super::attachments::stage(
        &cp.db,
        plane.as_ref(),
        &org_public(ORG),
        ORG,
        session,
        &parts,
    )
    .await
    .unwrap();
    let batches = seeds(&seen);
    assert_eq!(batches.len(), 1, "ten small uploads need one shard command");
    let files = batches[0]["files"].as_array().unwrap();
    assert_eq!(files.len(), 10);
    assert!(
        files
            .iter()
            .all(|f| f["is_readonly"] == true && f["content"] == "aGVsbG8=")
    );
    assert!(
        seen.lock()
            .commands
            .iter()
            .all(|(id, _, _)| id == &session.to_string())
    );

    seen.lock().commands.clear();
    let error = super::super::attachments::stage(
        &cp.db,
        plane.as_ref(),
        &org_public(ORG),
        1,
        session,
        &parts,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("not found"), "{error}");
    assert!(
        seeds(&seen).is_empty(),
        "another org's bytes never reach the shard"
    );
}

#[tokio::test]
async fn file_seeds_bound_bytes_and_empty_files_and_propagate_refusals() {
    let (cp, seen, _) = control_plane().await;
    let plane = for_org(&cp, ORG).await.unwrap();
    let org = org_public(ORG);
    let file = |index: usize, size| InitialFile {
        path: format!("/{index}.txt"),
        content: "x".repeat(size),
        encoding: "text".into(),
        is_readonly: true,
    };
    let mut seeder = moves::FileSeeder::for_session(plane.as_ref(), &org, SessionId::new());
    for index in 0..3 {
        seeder.push(file(index, 1 << 19)).await.unwrap();
    }
    // Oversized files travel alone; batching does not narrow the file API's limit.
    seeder.push(file(3, (1 << 20) + 1)).await.unwrap();
    for index in 4..133 {
        seeder.push(file(index, 0)).await.unwrap();
    }
    seeder.finish().await.unwrap();
    let batches = seeds(&seen);
    let lengths: Vec<_> = batches
        .iter()
        .map(|b| b["files"].as_array().unwrap().len())
        .collect();
    assert_eq!(lengths, [2, 1, 1, 128, 1]);
    for batch in &batches {
        let files = batch["files"].as_array().unwrap();
        let bytes: usize = files
            .iter()
            .map(|f| f["content"].as_str().unwrap().len())
            .sum();
        assert!(files.len() <= 128);
        assert!(bytes <= 1 << 20 || files.len() == 1);
    }
    seen.lock().commands.clear();
    moves::FileSeeder::for_session(plane.as_ref(), &org, SessionId::new())
        .finish()
        .await
        .unwrap();
    assert!(seeds(&seen).is_empty());
    seen.lock().file_seed_refused = true;
    let mut seeder = moves::FileSeeder::for_session(plane.as_ref(), &org, SessionId::new());
    seeder.push(file(0, 1)).await.unwrap();
    let error = seeder.finish().await.unwrap_err();
    assert!(
        error.to_string().contains("workspace quota exceeded"),
        "{error}"
    );
}
