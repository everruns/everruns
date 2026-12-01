//! Optional remote conversion. Only deployment configuration selects the trusted
//! service; tenants cannot supply endpoints, credentials or cross-org job IDs.
//! Publication creates a new immutable view and is fenced by source and job leases.
use super::{
    content::{Content, EXTRACT_LIMIT},
    types::*,
    *,
};
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};
use std::time::Duration;

pub fn enabled() -> bool {
    std::env::var("DOCUMENT_CONVERTER_URL").is_ok()
}
pub fn eligible(path: &str, mime: &str) -> bool {
    matches!(
        path.rsplit('.')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
            .as_str(),
        "pdf"
            | "png"
            | "jpg"
            | "jpeg"
            | "tif"
            | "tiff"
            | "webp"
            | "docx"
            | "pptx"
            | "xlsx"
            | "xls"
            | "ods"
            | "html"
            | "htm"
            | "dclg"
    ) || matches!(mime, "application/pdf" | "text/html")
}
/// Store packed structured data and DocLang beside the immutable text view.
pub async fn store_representation(
    store: &Content,
    org: i64,
    version: Uuid,
    mut value: Value,
) -> Result<Value> {
    let identity = value
        .get("representation_id")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("repr_{}", version.simple()));
    value["representation_id"] = json!(identity);
    let xml = value
        .get("doclang")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("Missing DocLang export"))?;
    ensure!(xml.len() <= EXTRACT_LIMIT, "DocLang view exceeds limit");
    let xml_key = store.text("doclang", org, version, xml).await?;
    let bytes = serde_json::to_vec(&value)?;
    ensure!(
        bytes.len() <= EXTRACT_LIMIT,
        "Structured view exceeds limit"
    );
    let packed = std::str::from_utf8(&bytes)?;
    let key = store.text("structured", org, version, packed).await?;
    Ok(
        json!({"id":identity,"structured":{"key":key,"bytes":bytes.len()},"doclang":{"key":xml_key,"bytes":xml.len()}}),
    )
}
/// Resolve an explicitly named representation under the already-authorized file.
pub fn view<'a>(
    version: &'a FileVersion,
    query: &PageQuery,
) -> Result<(&'a str, u64, &'a str), CommandError> {
    if let Some(kind) = query.representation.as_deref() {
        if !matches!(kind, "structured" | "doclang") {
            return Err(CommandError::bad_request("Unknown document representation"));
        }
        let reference = &version.metadata["document"]["representation"][kind];
        let key = reference
            .get("key")
            .and_then(Value::as_str)
            .ok_or_else(|| CommandError::not_found("Document representation"))?;
        let size = reference
            .get("bytes")
            .and_then(Value::as_u64)
            .ok_or_else(|| CommandError::not_found("Document representation"))?;
        return Ok((
            key,
            size,
            if kind == "structured" {
                "application/json"
            } else {
                "application/xml; charset=utf-8"
            },
        ));
    }
    if query.extracted.unwrap_or(false) {
        Ok((
            version.text_key.as_deref().ok_or_else(|| {
                CommandError::bad_request("No text extraction; original retained")
            })?,
            version.text_bytes as u64,
            "text/plain; charset=utf-8",
        ))
    } else {
        Ok((
            &version.raw_key,
            version.size_bytes as u64,
            &version.mime_type,
        ))
    }
}

pub async fn structural_ranges(
    store: &Content,
    v: &FileVersion,
    text: &str,
) -> Result<Vec<(usize, usize, Value)>> {
    let reference = &v.metadata["document"]["representation"];
    let mut out = vec![];
    if let (Some(key), Some(size)) = (
        reference["structured"]["key"].as_str(),
        reference["structured"]["bytes"].as_u64(),
    ) {
        ensure!(
            size <= EXTRACT_LIMIT as u64,
            "Structured view exceeds budget"
        );
        let bytes = store.range(key, size, 0, size as usize).await?;
        let model: Value = serde_json::from_slice(&bytes)?;
        ensure!(
            model["markdown"].as_str() == Some(text),
            "Document projection mismatch"
        );
        if let Some(fragments) = model["fragments"].as_array() {
            for f in fragments {
                let start = f["byte_start"]
                    .as_u64()
                    .ok_or_else(|| anyhow!("Invalid fragment"))?
                    as usize;
                let len = f["byte_length"]
                    .as_u64()
                    .ok_or_else(|| anyhow!("Invalid fragment"))? as usize;
                let end = start
                    .checked_add(len)
                    .ok_or_else(|| anyhow!("Invalid fragment"))?;
                let passage = text
                    .get(start..end)
                    .ok_or_else(|| anyhow!("Invalid fragment boundary"))?;
                for (offset, length) in super::extraction::fragments(passage) {
                    out.push((start+offset,length,json!({"representation_id":reference["id"],"element_id":f["element_id"],"page":f["page"],"bbox":f["bbox"],"byte_start":start+offset,"byte_length":length})));
                }
            }
        }
    } else {
        out = super::extraction::fragments(text)
            .into_iter()
            .map(|(s, l)| {
                (
                    s,
                    l,
                    json!({"representation":"extracted_text","byte_start":s,"byte_length":l}),
                )
            })
            .collect();
    }
    Ok(out)
}
impl KnowledgeService {
    pub async fn convert_file(&self, c: &Collection, job: &Job) -> Result<bool> {
        ensure!(
            std::env::var("DOCUMENT_CONVERTER_PROFILE")
                .is_ok_and(|v| !v.trim().is_empty() && v.len() <= 256),
            "Conversion deployment profile required"
        );
        let file:Option<File>=sqlx::query_as("SELECT * FROM knowledge_files WHERE org_id=$1 AND collection_id=$2 AND id=$3 AND deleted_at IS NULL").bind(c.org_id).bind(c.id).bind(job.file_id).fetch_optional(self.db.tx_pool()).await?;
        let Some(file) = file else { return Ok(true) };
        let Some(input) = job.version_id.filter(|v| Some(*v) == file.current_version) else {
            return Ok(true);
        };
        let v = self.version(c.org_id, file.id, input).await?;
        ensure!(
            v.size_bytes <= EXTRACT_LIMIT as i64,
            "Conversion input exceeds limit"
        );
        let endpoint = reqwest::Url::parse(&std::env::var("DOCUMENT_CONVERTER_URL")?)?;
        ensure!(
            matches!(endpoint.scheme(), "http" | "https")
                && endpoint.username().is_empty()
                && endpoint.password().is_none()
                && endpoint.query().is_none()
                && endpoint.fragment().is_none(),
            "Invalid conversion endpoint"
        );
        let token = std::env::var("DOCUMENT_CONVERTER_TOKEN")?;
        ensure!(!token.is_empty(), "Conversion service credential required");
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;
        let store = Content::new(self.db.clone());
        let request = if job.cursor.is_empty() {
            use base64::Engine;
            let bytes = store
                .range(&v.raw_key, v.size_bytes as u64, 0, v.size_bytes as usize)
                .await?;
            client.post(format!("{}/v1/conversions",endpoint.as_str().trim_end_matches('/'))).json(&json!({"content_base64":base64::engine::general_purpose::STANDARD.encode(bytes),"file_name":file.path.rsplit('/').next().unwrap_or("document"),"content_type":v.mime_type,"mode":"auto","model":std::env::var("DOCUMENT_CONVERTER_MODEL").unwrap_or_else(|_|"500m".into())}))
        } else {
            ensure!(
                job.cursor.len() == 64 && job.cursor.bytes().all(|b| b.is_ascii_hexdigit()),
                "Invalid conversion job identity"
            );
            client.get(format!(
                "{}/v1/conversions/{}",
                endpoint.as_str().trim_end_matches('/'),
                job.cursor
            ))
        };
        let mut response = request
            .bearer_auth(token)
            .header("X-Everruns-Org", c.org_id.to_string())
            .send()
            .await?;
        ensure!(
            response.status().is_success(),
            "Conversion service unavailable"
        );
        let mut body = vec![];
        while let Some(part) = response.chunk().await? {
            ensure!(
                body.len().saturating_add(part.len()) <= EXTRACT_LIMIT,
                "Conversion response exceeds limit"
            );
            body.extend_from_slice(&part);
        }
        let response: Value = serde_json::from_slice(&body)?;
        let remote = response["id"]
            .as_str()
            .ok_or_else(|| anyhow!("Missing conversion identity"))?;
        ensure!(
            remote.len() == 64 && remote.bytes().all(|b| b.is_ascii_hexdigit()),
            "Invalid conversion identity"
        );
        ensure!(
            job.cursor.is_empty() || job.cursor == remote,
            "Conversion identity mismatch"
        );
        ensure!(
            self.heartbeat(job, remote).await?,
            "Conversion lease superseded"
        );
        match response["status"].as_str() {
            Some("pending" | "running") => return Ok(false),
            Some("ready") => {}
            _ => return Err(anyhow!("Document conversion failed")),
        }
        let mut result = response["result"].clone();
        result["representation_id"] = json!(remote);
        self.accept_conversion(c, job, &result).await
    }

    /// Publication is independently testable against the real persistence and
    /// lease protocol; the network adapter supplies only a completed artifact.
    pub(super) async fn accept_conversion(
        &self,
        c: &Collection,
        job: &Job,
        result: &Value,
    ) -> Result<bool> {
        let file:Option<File>=sqlx::query_as("SELECT * FROM knowledge_files WHERE org_id=$1 AND collection_id=$2 AND id=$3 AND deleted_at IS NULL").bind(c.org_id).bind(c.id).bind(job.file_id).fetch_optional(self.db.tx_pool()).await?;
        let Some(file) = file else { return Ok(true) };
        let Some(input) = job.version_id.filter(|v| Some(*v) == file.current_version) else {
            return Ok(true);
        };
        let v = self.version(c.org_id, file.id, input).await?;
        let store = Content::new(self.db.clone());
        ensure!(
            result["source_digest"].as_str() == Some(v.content_hash.as_str()),
            "Converted source mismatch"
        );
        let document: markkit::Document = serde_json::from_value(result["document"].clone())?;
        ensure!(
            document.ir_version == markkit::ir::IR_VERSION,
            "Unsupported document IR version"
        );
        let layout: Option<markkit::layout::PdfLayout> = result
            .get("layout")
            .filter(|v| !v.is_null())
            .map(|v| serde_json::from_value(v.clone()))
            .transpose()?;
        let projection = markkit::structured::projection_with_layout(&document, layout.as_ref());
        ensure!(
            projection.markdown.len() <= EXTRACT_LIMIT,
            "Converted text exceeds limit"
        );
        // Recompute offsets in the platform; never trust upstream byte ranges.
        let mut artifact = result.clone();
        artifact["doclang"] = json!(
            markkit::doclang::export(
                &document,
                &markkit::Limits::default().max_output_size(EXTRACT_LIMIT)
            )?
            .xml
        );
        artifact["markdown"] = json!(projection.markdown);
        artifact["fragments"] = json!(projection.fragments);
        let warnings: Vec<String> = result["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .take(100)
            .filter_map(|w| w.as_str().or_else(|| w["code"].as_str()))
            .filter(|code| {
                code.len() <= 64
                    && code
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit())
            })
            .map(str::to_owned)
            .collect();
        let status = if projection.markdown.trim().is_empty() {
            "partial"
        } else {
            "ready"
        };
        let version = Uuid::now_v7();
        let reference = store_representation(&store, c.org_id, version, artifact).await?;
        let text_key = store
            .text("text", c.org_id, version, &projection.markdown)
            .await?;
        let mut metadata = v.metadata.clone();
        metadata["extractor"] = json!(super::extraction::profile());
        metadata["document"]["representation"] = reference;
        metadata["document"]["source_version_id"] = json!(input);
        let mut tx = self.db.tx_pool().begin().await?;
        let revision:Option<i64>=sqlx::query_scalar("SELECT revision FROM knowledge_collections WHERE org_id=$1 AND id=$2 AND status='active' FOR UPDATE").bind(c.org_id).bind(c.id).fetch_optional(&mut *tx).await?;
        if revision != Some(c.revision) {
            return Ok(true);
        }
        let live:Option<Uuid>=sqlx::query_scalar("SELECT id FROM knowledge_jobs WHERE id=$1 AND lease_token=$2 AND status='running' AND lease_until>now() FOR UPDATE").bind(job.id).bind(job.lease_token).fetch_optional(&mut *tx).await?;
        ensure!(live.is_some(), "Conversion lease lost");
        let current:Option<Uuid>=sqlx::query_scalar("SELECT current_version FROM knowledge_files WHERE org_id=$1 AND id=$2 AND deleted_at IS NULL FOR UPDATE").bind(c.org_id).bind(file.id).fetch_optional(&mut *tx).await?.flatten();
        if current != Some(input) {
            return Ok(true);
        }
        sqlx::query("INSERT INTO knowledge_versions(id,org_id,file_id,content_hash,size_bytes,mime_type,raw_key,raw_parts,text_key,text_bytes,metadata,warnings,extraction_status,source_uri,source_revision) SELECT $1,org_id,file_id,content_hash,size_bytes,mime_type,raw_key,raw_parts,$3,$4,$5,$7,$8,source_uri,source_revision FROM knowledge_versions WHERE org_id=$6 AND id=$2").bind(version).bind(input).bind(text_key).bind(projection.markdown.len() as i32).bind(metadata).bind(c.org_id).bind(json!(warnings)).bind(status).execute(&mut *tx).await?;
        sqlx::query("UPDATE knowledge_files SET current_version=$3,updated_at=now() WHERE org_id=$1 AND id=$2").bind(c.org_id).bind(file.id).bind(version).execute(&mut *tx).await?;
        if c.indexing != "off" {
            sqlx::query("INSERT INTO knowledge_jobs(id,org_id,collection_id,file_id,version_id,kind,revision) VALUES($1,$2,$3,$4,$5,'index',$6) ON CONFLICT DO NOTHING").bind(Uuid::now_v7()).bind(c.org_id).bind(c.id).bind(file.id).bind(version).bind(c.revision).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(true)
    }
}

impl KnowledgeService {
    /// On-demand source-page proxy. The platform checks collection/file/version
    /// authority before borrowing its deployment-owned conversion credential.
    pub async fn document_page(
        &self,
        c: &Collection,
        path: &str,
        q: &PageQuery,
    ) -> Result<Vec<u8>, CommandError> {
        let file = self.file(c, path).await?;
        let version = self
            .version(
                c.org_id,
                file.id,
                q.version
                    .or(file.current_version)
                    .ok_or_else(|| CommandError::not_found("Knowledge version"))?,
            )
            .await?;
        let id = version.metadata["document"]["representation"]["id"]
            .as_str()
            .ok_or_else(|| CommandError::not_found("Document page"))?;
        if id.len() != 64 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(CommandError::not_found("Document page"));
        }
        let page = q
            .page
            .filter(|p| *p > 0 && *p <= 200)
            .ok_or_else(|| CommandError::bad_request("Invalid page"))?;
        let endpoint = std::env::var("DOCUMENT_CONVERTER_URL")
            .map_err(|_| CommandError::unavailable("Conversion service unavailable"))?;
        let token = std::env::var("DOCUMENT_CONVERTER_TOKEN")
            .map_err(|_| CommandError::unavailable("Conversion service unavailable"))?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|_| CommandError::unavailable("Conversion service unavailable"))?;
        let mut response = client
            .get(format!(
                "{}/v1/conversions/{id}/pages/{}",
                endpoint.trim_end_matches('/'),
                page - 1
            ))
            .bearer_auth(token)
            .header("X-Everruns-Org", c.org_id.to_string())
            .send()
            .await
            .map_err(|_| CommandError::unavailable("Document page unavailable"))?;
        if !response.status().is_success() {
            return Err(CommandError::not_found("Document page"));
        }
        let mut bytes = vec![];
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| CommandError::unavailable("Document page unavailable"))?
        {
            if bytes.len().saturating_add(chunk.len()) > 32 * 1024 * 1024 {
                return Err(CommandError::unavailable("Document page exceeds limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
            return Err(CommandError::unavailable("Invalid document page"));
        }
        Ok(bytes)
    }
}
