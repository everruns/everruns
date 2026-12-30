use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;

use super::*;
use crate::host::in_memory::InMemorySessionFileStore;

/// One PNG chunk with a correct checksum.
fn png_chunk(kind: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut crc = crc32fast::Hasher::new();
    crc.update(kind);
    crc.update(data);
    let mut chunk = (data.len() as u32).to_be_bytes().to_vec();
    chunk.extend_from_slice(kind);
    chunk.extend_from_slice(data);
    chunk.extend_from_slice(&crc.finalize().to_be_bytes());
    chunk
}

fn png_of(chunks: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    for (kind, data) in chunks {
        png.extend(png_chunk(kind, data));
    }
    png
}

/// A complete 1x1 PNG.
fn valid_png() -> Vec<u8> {
    png_of(&[
        (b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 0, 0, 0, 0]),
        (b"tEXt", b"Comment\0ok"),
        // zlib, one stored block: filter byte 0, one black pixel.
        (
            b"IDAT",
            &[0x78, 0x01, 1, 2, 0, 0xFD, 0xFF, 0, 0, 0, 2, 0, 1],
        ),
        (b"IEND", b""),
    ])
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[tokio::test]
async fn a_staged_pdf_is_a_read_only_file_the_resolver_reads_back() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let session = SessionId::new();

    let part = stage_attachment(
        store.as_ref(),
        session,
        "Q3 report.pdf",
        "application/pdf",
        b"%PDF-1.7 body",
    )
    .await
    .unwrap();

    let ContentPart::File(file) = part else {
        panic!("expected a file part, got {part:?}")
    };
    let path = attachment_path(&file.file_id.to_string(), Some("Q3 report.pdf"), "file");
    let stored = store.read_file(session, &path).await.unwrap().unwrap();
    assert!(stored.is_readonly);

    let resolved = SessionAttachmentFiles::new(store, session)
        .resolve_files(&[file.file_id.uuid()])
        .await
        .unwrap();
    let resolved = &resolved[&file.file_id.uuid()];
    assert_eq!(resolved.media_type, "application/pdf");
    assert_eq!(resolved.filename.as_deref(), Some("Q3_report.pdf"));
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&resolved.base64)
            .unwrap(),
        b"%PDF-1.7 body"
    );
}

#[tokio::test]
async fn a_staged_image_resolves_as_an_image() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let session = SessionId::new();
    let png = valid_png();

    let part = stage_attachment(store.as_ref(), session, "chart.png", "image/png", &png)
        .await
        .unwrap();

    let ContentPart::ImageFile(image) = part else {
        panic!("expected an image part, got {part:?}")
    };
    let resolved = SessionAttachmentFiles::new(store, session)
        .resolve_image(image.image_id.uuid())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.media_type, "image/png");
}

/// Prod, 2026-12-07: a moved session read its screenshot back as text, the
/// model refused `text/plain` as an image, and every later turn failed.
#[tokio::test]
async fn an_image_read_back_as_text_is_never_sent_as_text() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let session = SessionId::new();
    let png = valid_png();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&png);
    let seed = |id: ImageId, content: String| {
        let store = store.clone();
        async move {
            store
                .seed_initial_file(
                    session,
                    &InitialFile {
                        path: attachment_path(&id.to_string(), Some("image.png"), "image"),
                        content,
                        encoding: "text".into(),
                        is_readonly: true,
                    },
                )
                .await
                .unwrap();
        }
    };
    let resolver = SessionAttachmentFiles::new(store.clone(), session);

    // Base64 of an image stored as text: decoded, sent as the image.
    let mislabelled = ImageId::new();
    seed(mislabelled, encoded).await;
    let resolved = resolver
        .resolve_image(mislabelled.uuid())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resolved.media_type, "image/png");
    assert_eq!(
        base64::engine::general_purpose::STANDARD
            .decode(&resolved.base64)
            .unwrap(),
        png
    );

    // Text that is no image: not found, never an image part typed text/plain.
    let text = ImageId::new();
    seed(text, "not an image".into()).await;
    assert!(resolver.resolve_image(text.uuid()).await.unwrap().is_none());
}

/// Prod, 2026-12-23 (EVE-1379): the provider refused a corrupt PNG, and since
/// history resends every image, each later turn of that chat failed too.
#[tokio::test]
async fn a_corrupt_png_is_not_sent_to_the_model() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let session = SessionId::new();
    let good = valid_png();
    let mut bad_checksum = good.clone();
    let idat = good.windows(4).position(|w| w == b"IDAT").unwrap();
    bad_checksum[idat + 6] ^= 0xFF;
    let truncated = good[..good.len() - 12].to_vec();
    let header_only = b"\x89PNG\r\n\x1a\n rest".to_vec();
    // `length + 4` wraps to zero where `usize` is 32 bits.
    let mut huge_length = good.clone();
    huge_length[8..12].copy_from_slice(&(u32::MAX - 3).to_be_bytes());

    for png in [bad_checksum, truncated, header_only, huge_length] {
        let part = stage_attachment(store.as_ref(), session, "bad.png", "image/png", &png)
            .await
            .unwrap();
        let ContentPart::ImageFile(image) = part else {
            panic!("expected an image part, got {part:?}")
        };
        let resolved = SessionAttachmentFiles::new(store.clone(), session)
            .resolve_image(image.image_id.uuid())
            .await
            .unwrap();
        assert!(resolved.is_none(), "{png:?}");
    }
}

/// Decoders skip a damaged optional chunk and ignore bytes after the end, so
/// such an image still reaches the model.
#[test]
fn a_png_decoders_accept_is_not_refused() {
    let good = valid_png();
    let mut bad_comment = good.clone();
    let text = good.windows(4).position(|w| w == b"tEXt").unwrap();
    bad_comment[text + 5] ^= 0xFF;
    let mut trailing = good.clone();
    trailing.extend_from_slice(b"extra");

    assert!(png_is_intact(&good));
    assert!(png_is_intact(&bad_comment));
    assert!(png_is_intact(&trailing));
}

#[tokio::test]
async fn a_zip_unpacks_next_to_itself_and_a_broken_one_is_refused() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let session = SessionId::new();
    let bytes = zip_of(&[("data/report.csv", b"a,b\n1,2\n")]);

    let part = stage_attachment(store.as_ref(), session, "data.zip", ZIP_MEDIA_TYPE, &bytes)
        .await
        .unwrap();

    let ContentPart::File(file) = part else {
        panic!("expected a file part")
    };
    let dir = unpacked_dir(&attachment_path(
        &file.file_id.to_string(),
        Some("data.zip"),
        "file",
    ));
    let unpacked = store
        .read_file(session, &format!("{dir}/data/report.csv"))
        .await
        .unwrap()
        .unwrap();
    assert!(unpacked.is_readonly);

    let error = stage_attachment(
        store.as_ref(),
        session,
        "bad.zip",
        ZIP_MEDIA_TYPE,
        b"PK\x03\x04 not really",
    )
    .await
    .unwrap_err();
    assert!(error.starts_with("the zip cannot be unpacked"), "{error}");
}

#[tokio::test]
async fn an_unknown_id_resolves_to_nothing() {
    let store: Arc<dyn SessionFileSystem> = Arc::new(InMemorySessionFileStore::new());
    let resolver = SessionAttachmentFiles::new(store, SessionId::new());

    assert!(
        resolver
            .resolve_image(ImageId::new().uuid())
            .await
            .unwrap()
            .is_none()
    );
    assert!(
        resolver
            .resolve_files(&[FileId::new().uuid()])
            .await
            .unwrap()
            .is_empty()
    );
}
