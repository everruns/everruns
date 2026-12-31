//! What is left of the v1 worker's gRPC link: the custom worker listener's
//! server settings and TLS, and the proto form of a command error that the
//! data plane's lookups still speak.
//!
//! Decision (2026-12-10, data plane v1 retired): the trusted worker service
//! (`WorkerService`, its bearer token and the signed blob routes beside it)
//! is gone; every turn runs on a data plane, or in a customer's own worker
//! (`custom_workers`), which never shared the trusted listener.

use crate::domains::common::{CommandError, CommandErrorKind};
use everruns_contracts::error_causes::WithCauses as _;
use everruns_internal_protocol::proto::CommandError as ProtoCommandError;

/// Connection-level receive window. Since h2 0.4.16 a connection holds a
/// budget for small DATA frames (under 256 bytes) received but not yet read,
/// sized at half this window; when it runs out, h2 ends the whole connection
/// with GOAWAY `ENHANCE_YOUR_CALM`. Almost every worker call is a small unary
/// request, so 16 MB (an 8 MB budget) keeps a busy worker's burst of calls
/// from dropping the connection (500-agent load test, 2026-11-06).
pub(crate) const CONNECTION_WINDOW: u32 = 16 * 1024 * 1024;
/// Per-stream receive window, as on the public HTTP listener.
pub(crate) const STREAM_WINDOW: u32 = 2 * 1024 * 1024;
/// Streams one worker connection may keep open at once. Bounds what one
/// unread frame per open stream can cost (× 256 bytes = 1 MB).
pub(crate) const MAX_CONCURRENT_STREAMS: u32 = 4096;

/// A gRPC server builder with the worker listener's HTTP/2 settings.
pub fn grpc_server_builder() -> tonic::transport::Server {
    tonic::transport::Server::builder()
        .initial_connection_window_size(CONNECTION_WINDOW)
        .initial_stream_window_size(STREAM_WINDOW)
        .max_concurrent_streams(MAX_CONCURRENT_STREAMS)
}

/// Server TLS for the custom worker listener.
///
/// When `WORKER_GRPC_TLS_CERT` and `WORKER_GRPC_TLS_KEY` are set, TLS is
/// enabled; with `WORKER_GRPC_TLS_CA_CERT` too, client certificates are
/// required (mutual TLS). `None` when they are not set (plain HTTP/2).
pub fn grpc_server_tls_from_env_result() -> anyhow::Result<Option<tonic::transport::ServerTlsConfig>>
{
    use tonic::transport::{Certificate, Identity, ServerTlsConfig};

    let var = |name| std::env::var(name).ok().filter(|s: &String| !s.is_empty());
    let (Some(cert_path), Some(key_path)) =
        (var("WORKER_GRPC_TLS_CERT"), var("WORKER_GRPC_TLS_KEY"))
    else {
        return Ok(None);
    };
    let cert_pem = std::fs::read_to_string(&cert_path)
        .map_err(|e| anyhow::anyhow!("Failed to read WORKER_GRPC_TLS_CERT at {cert_path}: {e}"))?;
    let key_pem = std::fs::read_to_string(&key_path)
        .map_err(|e| anyhow::anyhow!("Failed to read WORKER_GRPC_TLS_KEY at {key_path}: {e}"))?;
    let mut tls = ServerTlsConfig::new().identity(Identity::from_pem(cert_pem, key_pem));
    if let Some(ca_path) = var("WORKER_GRPC_TLS_CA_CERT") {
        let ca_pem = std::fs::read_to_string(&ca_path).map_err(|e| {
            anyhow::anyhow!("Failed to read WORKER_GRPC_TLS_CA_CERT at {ca_path}: {e}")
        })?;
        tls = tls.client_ca_root(Certificate::from_pem(ca_pem));
        tracing::info!("gRPC mTLS enabled: server cert + client CA verification");
    } else {
        tracing::info!("gRPC TLS enabled: server cert only (no client verification)");
    }
    Ok(Some(tls))
}

/// The proto kind of a command error (`proto::command_error::Kind`).
fn command_error_kind(error: &CommandError) -> i32 {
    match &error.kind {
        CommandErrorKind::BadRequest(_) => 1,
        CommandErrorKind::Unprocessable(_) => 1,
        CommandErrorKind::Forbidden(_) => 2,
        CommandErrorKind::NotFound(message) if message.starts_with("Unknown command:") => 1,
        CommandErrorKind::NotFound(_) => 3,
        CommandErrorKind::Conflict(_) => 4,
        CommandErrorKind::RateLimited(_) => 1,
        CommandErrorKind::Unavailable(_) => 6,
        CommandErrorKind::Internal(_) => 5,
    }
}

/// A command error as the data plane's lookups receive it.
pub(crate) fn command_error_to_proto(error: CommandError) -> ProtoCommandError {
    let message = match &error.kind {
        CommandErrorKind::Internal(inner) => {
            // THREAT[TM-API-005]: command callers receive no internal diagnostics.
            tracing::error!(error = %inner.with_causes(), "command failed");
            "Internal server error".to_string()
        }
        _ => error.to_string(),
    };
    ProtoCommandError {
        kind: command_error_kind(&error),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Small frames under h2's 256-byte threshold cost `256 - len` each.
    const SMALL_FRAME_THRESHOLD: u32 = 256;

    #[test]
    fn open_streams_cannot_exhaust_the_small_frame_budget() {
        let budget = CONNECTION_WINDOW / 2;
        assert!(MAX_CONCURRENT_STREAMS * SMALL_FRAME_THRESHOLD <= budget / 4);
    }

    /// Serve an empty router on a single-threaded runtime of its own, so the
    /// test can stall the server the way a busy replica stalls.
    fn serve(builder: tonic::transport::Server) -> (String, tokio::runtime::Handle) {
        let std_listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        std_listener.set_nonblocking(true).expect("nonblocking");
        let address = format!("http://{}", std_listener.local_addr().expect("address"));
        let (handle_tx, handle_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("server runtime");
            handle_tx.send(runtime.handle().clone()).expect("handle");
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(std_listener).expect("listener");
                let mut builder = builder;
                let _ = builder
                    .add_routes(tonic::service::Routes::default())
                    .serve_with_incoming(tonic::transport::server::TcpIncoming::from(listener))
                    .await;
            });
        });
        (address, handle_rx.recv().expect("server handle"))
    }

    /// Every call of a burst gets the server's answer (here `UNIMPLEMENTED`,
    /// the empty router's), none a dropped connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_burst_of_small_calls_keeps_the_connection() {
        use everruns_internal_protocol::proto::ReleaseActorRequest;
        use everruns_internal_protocol::proto::custom_worker_service_client::CustomWorkerServiceClient as Client;

        let (address, server) = serve(grpc_server_builder());
        let channel = tonic::transport::Endpoint::from_shared(address)
            .expect("endpoint")
            .connect()
            .await
            .expect("connect");
        let client = Client::new(channel);
        let call = |mut client: Client<tonic::transport::Channel>| async move {
            match client.release_actor(ReleaseActorRequest::default()).await {
                Ok(_) => tonic::Code::Ok,
                Err(status) => status.code(),
            }
        };
        // One call first, so the client knows the server's settings.
        call(client.clone()).await;

        server.spawn(async { std::thread::sleep(std::time::Duration::from_millis(1500)) });
        let mut calls = tokio::task::JoinSet::new();
        for _ in 0..8_000 {
            calls.spawn(call(client.clone()));
        }
        let codes = calls.join_all().await;
        let failed: Vec<_> = codes
            .iter()
            .filter(|code| **code != tonic::Code::Unimplemented)
            .collect();
        assert!(
            failed.is_empty(),
            "{} of {} calls lost the connection: {:?}",
            failed.len(),
            codes.len(),
            failed.first()
        );
    }

    #[test]
    fn internal_errors_carry_no_diagnostics() {
        let error = command_error_to_proto(CommandError::internal(anyhow::anyhow!("db password")));
        assert_eq!(error.kind, 5);
        assert_eq!(error.message, "Internal server error");
        let error = command_error_to_proto(CommandError::forbidden("no"));
        assert_eq!(error.kind, 2);
    }
}
