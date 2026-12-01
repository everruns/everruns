use super::*;

#[test]
fn metadata_and_binary_are_not_lost() {
    let text = "---\ntype: Custom\ncustom:\n  domain: finance\nverified: []\n---\n# Meaning\n";
    let result = extraction::extract(text.as_bytes(), "note.md", "text/markdown");
    assert_eq!(result.text.as_deref(), Some(text));
    assert_eq!(
        result.metadata["frontmatter"]["custom"]["domain"],
        "finance"
    );
    assert_eq!(
        extraction::extract(b"%PDF\0\x80", "x.pdf", "application/pdf").status,
        "failed"
    );
}

#[test]
fn html_uses_markkit_and_retains_extraction_metadata() {
    let extracted=extraction::extract(b"<html><head><title>A page</title></head><body><h1>Guide</h1><p>Useful text</p></body></html>","page.html","text/html");
    assert_eq!(extracted.status, "ready");
    assert!(extracted.text.unwrap().contains("Useful text"));
    assert!(extracted.metadata.get("extraction").is_some());
}

#[test]
fn binary_docx_uses_markkit_for_a_searchable_text_view() {
    let doc = include_bytes!("../../../../testdata/knowledge/minimal.docx");
    let extracted = extraction::extract(
        doc,
        "policy.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    );
    assert_eq!(extracted.status, "ready");
    assert!(
        extracted
            .text
            .unwrap()
            .contains("Refund policy from a binary Word document")
    );
}

#[test]
fn malformed_ole2_with_impossible_fat_count_is_rejected_without_a_text_view() {
    let mut bytes = vec![0u8; 512];
    bytes[..8].copy_from_slice(&[0xd0, 0xcf, 0x11, 0xe0, 0xa1, 0xb1, 0x1a, 0xe1]);
    bytes[26..28].copy_from_slice(&3u16.to_le_bytes());
    bytes[28..30].copy_from_slice(&0xfffeu16.to_le_bytes());
    bytes[30..32].copy_from_slice(&9u16.to_le_bytes());
    bytes[32..34].copy_from_slice(&6u16.to_le_bytes());
    bytes[44..48].copy_from_slice(&u32::MAX.to_le_bytes());
    let extracted = extraction::extract(&bytes, "malformed.xls", "application/vnd.ms-excel");
    assert_eq!(extracted.status, "failed");
    assert!(extracted.text.is_none());
    assert_eq!(extracted.warnings, vec!["document_extraction_failed"]);
}

#[test]
fn docx_nonfatal_warnings_remain_stable_codes() {
    use std::io::{Cursor, Write};
    let mut archive = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let options = zip::write::SimpleFileOptions::default();
    archive.start_file("[Content_Types].xml", options).unwrap();
    archive.write_all(br#"<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>"#).unwrap();
    archive.start_file("word/document.xml", options).unwrap();
    archive.write_all(br#"<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Visible policy</w:t></w:r><w:r><w:rPr><w:vanish/></w:rPr><w:t>Hidden fixture text</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
    let bytes = archive.finish().unwrap().into_inner();
    let extracted = extraction::extract(
        &bytes,
        "policy.docx",
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    );
    assert_eq!(extracted.status, "ready");
    let text = extracted.text.unwrap();
    assert!(text.contains("Visible policy"));
    assert!(!text.contains("Hidden fixture text"));
    assert_eq!(extracted.warnings, vec!["hidden_content_skipped"]);
}

#[tokio::test]
async fn extractor_upgrade_versions_the_view_and_preserves_original_history() {
    let s = fixture();
    let c = create(&s, IndexMode::Off).await;
    let bytes = b"<html><body><p>Original policy</p></body></html>";
    let first = write(&s, &c, "/policy.html", bytes).await;
    let first_version = Uuid::parse_str(first["version_id"].as_str().unwrap()).unwrap();
    sqlx::query("UPDATE knowledge_versions SET metadata=jsonb_set(metadata,'{extractor}',to_jsonb($2::text)) WHERE id=$1")
        .bind(first_version).bind("markkit-0.1.1/knowledge-v1")
        .execute(s.db.pool()).await.unwrap();
    let next = write(&s, &c, "/policy.html", bytes).await;
    assert_eq!(next["changed"], true);
    assert_ne!(next["version_id"], first["version_id"]);
    let (old, original) = s
        .read_bytes(
            &c,
            "/policy.html",
            &PageQuery {
                version: Some(first_version),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    let (current, current_original) = s
        .read_bytes(&c, "/policy.html", &PageQuery::default())
        .await
        .unwrap();
    assert_eq!(original, bytes);
    assert_eq!(current_original, bytes);
    assert_eq!(old.content_hash, current.content_hash);
    assert_eq!(old.metadata["extractor"], "markkit-0.1.1/knowledge-v1");
    assert_eq!(current.metadata["extractor"], extraction::PROFILE);
    let unchanged = write(&s, &c, "/policy.html", bytes).await;
    assert_eq!(unchanged["changed"], false);
    assert_eq!(unchanged["version_id"], next["version_id"]);
}

#[test]
fn doclang_retains_a_native_structured_representation() {
    let source=br#"<doclang version="0.9"><heading>Invoice</heading><text><location value="10"/><location value="20"/><location value="100"/><location value="40"/>Total EUR 42</text></doclang>"#;
    let result = extraction::extract(source, "invoice.dclg", "application/xml");
    assert_eq!(result.status, "ready");
    assert!(result.text.unwrap().contains("Total EUR 42"));
    let representation = result.representation.unwrap();
    assert_eq!(representation["document"]["ir_version"], 3);
    assert_eq!(representation["fragments"][1]["page"], 1);
    assert_eq!(representation["fragments"][1]["bbox"][0], 10.0 / 512.0);
}

#[tokio::test]
async fn structured_views_are_immutable_and_index_hits_name_elements() {
    let service = fixture();
    let c = create(&service, IndexMode::Lexical).await;
    let xml = br#"<doclang><heading>Billing</heading><text>Invoice total EUR 42</text></doclang>"#;
    let first = write(&service, &c, "/invoice.dclg", xml).await;
    let version = Uuid::parse_str(first["version_id"].as_str().unwrap()).unwrap();
    super::drain(&service).await;
    let file = service.file(&c, "/invoice.dclg").await.unwrap();
    let v = service.version(c.org_id, file.id, version).await.unwrap();
    let query = PageQuery {
        representation: Some("structured".into()),
        version: Some(version),
        ..Default::default()
    };
    let (_, bytes) = service
        .read_bytes(&c, "/invoice.dclg", &query)
        .await
        .unwrap();
    let doc: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(doc["document"]["ir_version"], 3);
    let text = doc["markdown"].as_str().unwrap();
    let ranges = super::super::conversion::structural_ranges(
        &content::Content::new(service.db.clone()),
        &v,
        text,
    )
    .await
    .unwrap();
    let hits = service
        .search(
            c.org_id,
            KnowledgeQuery {
                query: "Invoice".into(),
                collections: vec![c.public_id()],
                limit: 5,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.results.len(), 1);
    assert_eq!(hits.results[0].version_id, version.to_string());
    assert!(hits.results[0].location["element_id"].as_str().is_some());
    assert_eq!(ranges.len(), 2);
    assert!(ranges[1].2["element_id"].as_str().is_some());
    assert_eq!(
        ranges[1].2["representation_id"],
        v.metadata["document"]["representation"]["id"]
    );
    let next = write(
        &service,
        &c,
        "/invoice.dclg",
        b"<doclang><text>Invoice total EUR 99</text></doclang>",
    )
    .await;
    assert_ne!(first["version_id"], next["version_id"]);
    let (_, old) = service
        .read_bytes(&c, "/invoice.dclg", &query)
        .await
        .unwrap();
    assert_eq!(old, bytes);
}

#[tokio::test]
async fn converted_views_publish_once_and_stale_sources_cannot_replace_them() {
    let service = fixture();
    let c = create(&service, IndexMode::Off).await;
    let first = write(
        &service,
        &c,
        "/report.dclg",
        b"<doclang><text>Source report</text></doclang>",
    )
    .await;
    let input = Uuid::parse_str(first["version_id"].as_str().unwrap()).unwrap();
    let file = service.file(&c, "/report.dclg").await.unwrap();
    let v = service.version(c.org_id, file.id, input).await.unwrap();
    let id = Uuid::new_v4();
    let lease = Uuid::new_v4();
    let job:Job=sqlx::query_as("INSERT INTO knowledge_jobs(id,org_id,collection_id,file_id,version_id,kind,revision,status,lease_token,lease_until) VALUES($1,$2,$3,$4,$5,'convert',$6,'running',$7,now()+interval '5 minutes') RETURNING *").bind(id).bind(c.org_id).bind(c.id).bind(file.id).bind(input).bind(c.revision).bind(lease).fetch_one(service.db.pool()).await.unwrap();
    let document = markkit::doclang::parse(
        "<doclang><text>Converted report total 42</text></doclang>",
        &markkit::Limits::default(),
    )
    .unwrap();
    let result = json!({"document":document,"representation_id":"a".repeat(64),"source_digest":v.content_hash,"warnings":[],"fragments":[{"byte_start":999999999}],"markdown":"untrusted offsets"});
    let mut stale = job.clone();
    stale.lease_token = Some(Uuid::new_v4());
    assert!(
        service
            .accept_conversion(&c, &stale, &result)
            .await
            .is_err()
    );
    assert_eq!(
        service
            .file(&c, "/report.dclg")
            .await
            .unwrap()
            .current_version,
        Some(input)
    );
    assert!(service.accept_conversion(&c, &job, &result).await.unwrap());
    let published = service
        .file(&c, "/report.dclg")
        .await
        .unwrap()
        .current_version
        .unwrap();
    assert_ne!(published, input);
    let (_, text) = service
        .read_bytes(
            &c,
            "/report.dclg",
            &PageQuery {
                extracted: Some(true),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert!(std::str::from_utf8(&text).unwrap().contains("total 42"));
    assert!(service.accept_conversion(&c, &job, &result).await.unwrap());
    assert_eq!(
        service
            .file(&c, "/report.dclg")
            .await
            .unwrap()
            .current_version,
        Some(published)
    );
    let (old, original) = service
        .read_bytes(
            &c,
            "/report.dclg",
            &PageQuery {
                version: Some(input),
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(old.id, input);
    assert_eq!(original, b"<doclang><text>Source report</text></doclang>");
}

#[tokio::test]
async fn pre_migration_postings_keep_their_byte_citations() {
    let service = fixture();
    let c = create(&service, IndexMode::Lexical).await;
    let text = b"Legacy needle in a retained file";
    write(&service, &c, "/legacy.txt", text).await;
    super::drain(&service).await;
    sqlx::query("UPDATE knowledge_fragments SET location='{}'::jsonb WHERE collection_id=$1")
        .bind(c.id)
        .execute(service.db.pool())
        .await
        .unwrap();
    let hits = service
        .search(
            c.org_id,
            KnowledgeQuery {
                query: "needle".into(),
                collections: vec![c.public_id()],
                limit: 5,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(hits.results.len(), 1);
    assert_eq!(hits.results[0].location["byte_start"], 0);
    assert_eq!(hits.results[0].location["byte_length"], text.len());
}
