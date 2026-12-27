//! Operator CLI for data planes (data plane v2 step 7): register a data
//! plane, put an org on one, suspend or resume it, and the restore steps
//! (config diff, epoch bump). Needs the database, so only operators run it.
//!
//! Decision: a subcommand of the server binary (`everruns-server dataplane`,
//! SaaS `everruns-saas-server dataplane`), not a binary of its own. As its
//! own binary it was linked from the same library with other features, which
//! compiled the whole server a second time in every image build.
//!
//! Run with: cargo run -p everruns-server -- dataplane --help

use std::io::Read as _;
use std::sync::Arc;

use crate::domains::data_plane::{self, ControlPlane, Link};
use crate::storage::{Database, EncryptionService, StorageBackend};
use anyhow::{Context, Result};
use everruns_contracts::dataplane::OrgState;

const HELP: &str = r#"
everruns-server dataplane - operate data planes (v2)

USAGE:
    everruns-server dataplane register <data_plane_id> <gateway_url> [<admin_url>]
    everruns-server dataplane link-credentials <data_plane_id>       (JSON on stdin)
    everruns-server dataplane enable <org_public_id> <data_plane_id>
    everruns-server dataplane suspend <org_public_id> [<reason>]
    everruns-server dataplane resume <org_public_id>
    everruns-server dataplane secret <org_public_id> <secret_id>     (value on stdin)
    everruns-server dataplane status <org_public_id>
    everruns-server dataplane warehouse <org_public_id> on|off
    everruns-server dataplane diff <org_public_id>
    everruns-server dataplane bump-epoch
    everruns-server dataplane rejoin <data_plane_id>
    everruns-server dataplane rename <data_plane_id> <new_data_plane_id>
    everruns-server dataplane follow-agents <org_public_id>...
    everruns-server dataplane move-inline-prompts [--dry-run] [--batch N] [--pause-ms N] [--after <event_id>]
    everruns-server dataplane repack-prompt-parts [--dry-run | --delete-originals] [--pause-ms N] [--after <session_id>]
    everruns-server dataplane revoke-org-signing-key <kid>

`enable` switches an org to a data plane: its new sessions run there. After a
database restore, run `diff` for every v2 org (the namespace's
`POST /v1/namespaces/{ns}/config/unknown`) and resolve what it lists.

`rejoin` is for a data plane started over empty (new disks, new store
prefix): every org on it is enabled again and sent a full snapshot, since
the control plane cannot tell that the data plane lost what it had. A data
plane restored from its store keeps its orgs and needs no rejoin.

`rename` renames a data plane without stopping it: its orgs and session
summaries move to the new id, which org tokens name from then on; the old
row is kept. Start the fleet accepting both ids first
(`AGENTD_DATA_PLANE=<old>,<new>`), rename, switch the fleet to
`<new>,<old>` so it reports the new id, run `rename` again for what it
reported meanwhile, then drop the old id.

`move-inline-prompts` moves the prompts of model-call events stored before
prompts were kept apart (the `events` table) to the sessions' request
store, in object storage when STORAGE_BLOB_BACKEND is set, and leaves each
event its reference. An event is rewritten only when its prompt reads back
exactly; others stay as they are and are counted as kept. It goes in event
id order, `--batch` events at a time (default 50) with `--pause-ms` between
batches (default 200) to spare the database, and prints the last event id
it reached: run it again with `--after` that id to continue, or without to
start over (moved events are skipped). `--dry-run` counts and changes
nothing.

`repack-prompt-parts` joins the parts of stored prompts that have an object
each in object storage (written before a call's parts shared one) into
objects of up to 8 MB, one session after another, and points their rows
there once the new object reads back. `--dry-run` counts and changes
nothing. The old objects stay; `--delete-originals` also deletes those whose
part reads back from its new object, whether this run moved it or an earlier
one. It prints the last session it reached for `--after`.

`warehouse on` exports every event of the org's sessions as hourly gzipped
NDJSON files under `warehouse/<org>/date=.../hour=.../` in the control
plane's object storage (STORAGE_BLOB_BACKEND=s3).

`revoke-org-signing-key` is for a compromised control-plane signing key.
It removes the key from JWKS and invalidates org tokens signed by it as
gateway caches refresh. The control plane creates a replacement on demand.
Upgrade the control plane, edge and gateways before using this operation.

ENVIRONMENT:
    DATABASE_URL              PostgreSQL connection string (required)
    SECRETS_ENCRYPTION_KEY    The server's secrets key (stores org data keys)
    EVERRUNS_DP_KEY           The data plane's wrapping key (base64, 32 bytes)
    EVERRUNS_DP_TOKEN         The link's bearer token
    STORAGE_BLOB_BACKEND      `s3` for the warehouse export (with the S3 settings)
"#;

/// The org an operator names: the public id people see (console, API), or
/// the link's id derived from the internal one (`org_{internal:032x}`).
/// Organizations created by sign-up have random public ids, so the link's
/// form alone would leave the CLI unable to name them.
async fn org(db: &StorageBackend, arg: Option<&String>) -> Result<i64> {
    let public = arg.context("an org public id is required")?;
    if let Some(row) = db.get_organization_by_public_id(public).await? {
        return Ok(row.org_id);
    }
    data_plane::org_internal(public).with_context(|| format!("{public} is not an org id"))
}

/// Run one operator command; `args` are what follows `dataplane`.
pub async fn run(args: Vec<String>) -> Result<()> {
    let Some(command) = args.first().map(String::as_str) else {
        eprintln!("{HELP}");
        std::process::exit(2);
    };
    if matches!(command, "-h" | "--help" | "help") {
        println!("{HELP}");
        return Ok(());
    }
    let database_url = std::env::var("DATABASE_URL").context("DATABASE_URL is not set")?;
    let pool = sqlx::PgPool::connect(&database_url)
        .await
        .context("could not connect to the database")?;
    let database = Database::new(pool);
    // Revocation only needs the database, including during a storage or link outage.
    if command == "revoke-org-signing-key" {
        let [_, kid] = args.as_slice() else {
            anyhow::bail!("revoke-org-signing-key requires exactly one key id");
        };
        anyhow::ensure!(
            database.dp_revoke_signing_key(kid).await?,
            "unknown signing key {kid}"
        );
        println!("revoked org signing key {kid}");
        return Ok(());
    }
    let db = Arc::new(
        StorageBackend::from_database(database)
            .with_blob_store(crate::storage::blob_store::blob_store_from_env()?),
    );
    let encryption = EncryptionService::from_env().ok().map(Arc::new);
    let cp = ControlPlane::new(db.clone(), encryption, Link::from_env()?);
    match command {
        "link-credentials" => {
            let id = args.get(1).context("a data plane id is required")?;
            let mut input = Vec::new();
            std::io::stdin()
                .take(16 * 1024 + 1)
                .read_to_end(&mut input)?;
            anyhow::ensure!(input.len() <= 16 * 1024, "credential input exceeds 16 KiB");
            let input: data_plane::credentials::CredentialInput = serde_json::from_slice(&input)
                .map_err(|_| anyhow::anyhow!("expected JSON with dp_key and token on stdin"))?;
            data_plane::credentials::configure(&cp, id, input).await?;
            println!("link credentials configured for {id}");
        }
        "register" => {
            let id = args.get(1).context("a data plane id is required")?;
            let url = args.get(2).context("the gateway URL is required")?;
            let admin = args.get(3).unwrap_or(url);
            db.dp_upsert_data_plane(id, url.trim_end_matches('/'), admin.trim_end_matches('/'))
                .await?;
            println!("data plane {id} at {url}");
        }
        "enable" => {
            let org_id = org(&db, args.get(1)).await?;
            let plane = args.get(2).context("a data plane id is required")?;
            let row = data_plane::enable_org(&cp, org_id, plane).await?;
            println!(
                "{} runs on {} (config version {})",
                data_plane::org_public(org_id),
                row.data_plane_id,
                row.version
            );
        }
        "suspend" | "resume" => {
            let org_id = org(&db, args.get(1)).await?;
            let state = if command == "suspend" {
                OrgState::Suspended
            } else {
                OrgState::Active
            };
            data_plane::set_org_state(&cp, org_id, state, args.get(2).cloned()).await?;
            println!("{command}ed {}", data_plane::org_public(org_id));
        }
        "secret" => {
            let org_id = org(&db, args.get(1)).await?;
            let secret_id = args.get(2).context("a secret id is required")?;
            let mut value = Vec::new();
            std::io::stdin().read_to_end(&mut value)?;
            let revision = data_plane::put_secret(&cp, org_id, secret_id, &value).await?;
            println!("secret {secret_id} revision {revision}");
        }
        "status" => {
            let org_id = org(&db, args.get(1)).await?;
            match db.dp_org(org_id).await? {
                None => println!(
                    "{} runs on the platform's workers (v1)",
                    data_plane::org_public(org_id)
                ),
                Some(row) => println!(
                    "{}\n  data plane: {}\n  enabled: {}\n  state: {}\n  config: version {} (delivered {} in epoch {})\n  attempts: {}",
                    data_plane::org_public(org_id),
                    row.data_plane_id,
                    row.enabled,
                    row.state,
                    row.version,
                    row.delivered_version,
                    row.delivered_epoch,
                    row.attempts,
                ),
            }
        }
        "warehouse" => {
            let org_id = org(&db, args.get(1)).await?;
            let on = match args.get(2).map(String::as_str) {
                Some("on") => true,
                Some("off") => false,
                _ => anyhow::bail!("warehouse <org> on|off"),
            };
            data_plane::warehouse::set(&db, org_id, on).await?;
            println!(
                "warehouse export {} for {}",
                if on { "on" } else { "off" },
                data_plane::org_public(org_id)
            );
        }
        "diff" => {
            let org_id = org(&db, args.get(1)).await?;
            let diff = data_plane::config_diff(&cp, org_id).await?;
            println!("{}", serde_json::to_string_pretty(&diff)?);
        }
        "bump-epoch" => {
            let epoch = db.dp_bump_epoch().await?;
            println!("control plane epoch {epoch}: every v2 org gets a full snapshot");
        }
        "rejoin" => {
            let plane = args.get(1).context("a data plane id is required")?;
            anyhow::ensure!(
                db.dp_data_plane(plane).await?.is_some(),
                "data plane {plane} is not registered"
            );
            let orgs = db.dp_rejoin(plane).await?;
            println!("{plane}: {orgs} orgs enabled again, each gets a full snapshot");
        }
        "rename" => {
            let from = args.get(1).context("the data plane id is required")?;
            let to = args.get(2).context("the new data plane id is required")?;
            data_plane::credentials::prepare_rename(&cp, from, to).await?;
            let (orgs, summaries) = db.dp_rename_data_plane(from, to).await?;
            println!("{from} is now {to}: {orgs} orgs, {summaries} session summaries moved");
        }
        "follow-agents" => {
            // Sessions older than "sessions follow their agent's setup"
            // (`follow.rs`) catch up with their agent's harness and sandbox.
            anyhow::ensure!(args.len() > 1, "name the orgs");
            for name in &args[1..] {
                let org_id = org(&db, Some(name)).await?;
                let followed = data_plane::follow::follow_org(&cp, org_id).await?;
                println!(
                    "{}: {} sessions moved to their agent's harness, {} run something new",
                    data_plane::org_public(org_id),
                    followed.moved,
                    followed.redefined
                );
                for (session, why) in &followed.kept_sandbox {
                    println!("  {session} keeps its sandbox: {why:?}");
                }
            }
        }
        "move-inline-prompts" => {
            let flag = |name: &str| args.iter().position(|a| a == name).map(|i| args.get(i + 1));
            let number = |name: &str, default: u64| -> Result<u64> {
                match flag(name) {
                    None => Ok(default),
                    Some(value) => value
                        .with_context(|| format!("{name} needs a value"))?
                        .parse()
                        .with_context(|| format!("{name} must be a number")),
                }
            };
            let dry_run = args.iter().any(|a| a == "--dry-run");
            let batch = i64::try_from(number("--batch", 50)?.clamp(1, 1_000))?;
            let pause = std::time::Duration::from_millis(number("--pause-ms", 200)?);
            let mut cursor = match flag("--after") {
                None => None,
                Some(value) => Some(
                    value
                        .context("--after needs an event id")?
                        .parse::<uuid::Uuid>()
                        .context("--after must be an event id (uuid)")?,
                ),
            };
            if db.blob_store().is_none() {
                eprintln!("no object storage configured: parts are kept in PostgreSQL");
            }
            let mut total = crate::storage::PromptMoveBatch::default();
            let mut batches = 0u64;
            loop {
                let done = db.move_inline_prompts(cursor, batch, dry_run).await?;
                total.moved += done.moved;
                total.kept += done.kept;
                total.bytes_before += done.bytes_before;
                total.bytes_after += done.bytes_after;
                let Some(next) = done.cursor else { break };
                cursor = Some(next);
                batches += 1;
                if batches.is_multiple_of(20) {
                    println!(
                        "... {} moved, {} kept, {} MiB -> {} MiB, at {next}",
                        total.moved,
                        total.kept,
                        total.bytes_before >> 20,
                        total.bytes_after >> 20
                    );
                }
                tokio::time::sleep(pause).await;
            }
            println!(
                "{}{} events moved, {} kept inline, {} MiB -> {} MiB{}",
                if dry_run { "dry run: " } else { "" },
                total.moved,
                total.kept,
                total.bytes_before >> 20,
                total.bytes_after >> 20,
                cursor.map_or(String::new(), |c| format!(", last event {c}")),
            );
        }
        "repack-prompt-parts" => {
            let value = |name: &str| args.iter().position(|a| a == name).map(|i| args.get(i + 1));
            let dry_run = args.iter().any(|a| a == "--dry-run");
            let delete = args.iter().any(|a| a == "--delete-originals");
            anyhow::ensure!(
                !(dry_run && delete),
                "--dry-run and --delete-originals exclude each other"
            );
            let pause = std::time::Duration::from_millis(match value("--pause-ms") {
                None => 0,
                Some(ms) => ms
                    .context("--pause-ms needs a value")?
                    .parse()
                    .context("--pause-ms must be a number")?,
            });
            let mut cursor = match value("--after") {
                None => None,
                Some(id) => Some(
                    id.context("--after needs a session id")?
                        .parse::<everruns_contracts::typed_id::SessionId>()
                        .context("--after must be a session id")?
                        .uuid(),
                ),
            };
            let mut total = crate::storage::PromptRepack::default();
            let mut sessions = 0u64;
            loop {
                let done = db.repack_llm_request_parts(cursor, dry_run, delete).await?;
                let Some(next) = done.cursor else { break };
                cursor = Some(next);
                sessions += 1;
                total.parts += done.parts;
                total.bytes += done.bytes;
                total.written += done.written;
                total.kept += done.kept;
                total.deleted += done.deleted;
                if sessions.is_multiple_of(100) {
                    let at = everruns_contracts::typed_id::SessionId::from_uuid(next);
                    println!("... {sessions} sessions, {} parts, at {at}", total.parts);
                }
                tokio::time::sleep(pause).await;
            }
            println!(
                "{}{sessions} sessions: {} parts ({} MiB) into {} objects, {} left alone, {} old objects deleted",
                if dry_run { "dry run: " } else { "" },
                total.parts,
                total.bytes >> 20,
                total.written,
                total.kept,
                total.deleted,
            );
        }
        other => {
            eprintln!("unknown command {other}\n{HELP}");
            std::process::exit(2);
        }
    }
    Ok(())
}
