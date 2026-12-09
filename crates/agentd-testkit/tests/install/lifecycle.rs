//! Local ownership survives live duplicate starts, stop, Drop and restart.
use super::*;

#[tokio::test(flavor = "multi_thread")]
async fn a_standalone_data_directory_refuses_a_second_live_owner_before_startup() {
    use std::os::unix::fs::MetadataExt;
    let data = tempfile::tempdir().unwrap();
    let host = Arc::new(everruns_agentd::StandardHost::new());
    let mut served = start(config(data.path(), true, Auth::open()), host.clone())
        .await
        .unwrap();
    let preserved: Vec<_> = ["dp.key", "fleet.token", "internal.addr", "topology.json"]
        .into_iter()
        .map(|name| (name, std::fs::read(data.path().join(name)).unwrap()))
        .collect();
    let inode = std::fs::metadata(data.path().join("serve.lock"))
        .unwrap()
        .ino();
    match start(config(data.path(), true, Auth::open()), host.clone()).await {
        Err(error) => assert!(error.to_string().contains("already in use"), "{error}"),
        Ok(mut duplicate) => {
            duplicate.shutdown().await;
            panic!("two installations opened the same WAL");
        }
    }
    for (name, bytes) in preserved {
        assert_eq!(
            std::fs::read(data.path().join(name)).unwrap(),
            bytes,
            "a refused opener changed {name}"
        );
    }
    served.shutdown().await;
    let mut reopened = start(config(data.path(), true, Auth::open()), host)
        .await
        .unwrap();
    assert_eq!(
        std::fs::metadata(data.path().join("serve.lock"))
            .unwrap()
            .ino(),
        inode,
        "the data lease keeps the same lock inode across shutdown and restart"
    );
    assert_eq!(
        Client::new(&reopened, None)
            .call(reqwest::Method::GET, "/v1/controller", None)
            .await
            .0,
        200
    );
    reopened.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn standalone_stop_and_drop_join_the_saved_listener_before_reopening() {
    use reqwest::Method;
    for explicit_stop in [false, true] {
        let data = tempfile::tempdir().unwrap();
        let host = Arc::new(everruns_agentd::StandardHost::new());
        let served = start(config(data.path(), true, Auth::open()), host.clone())
            .await
            .unwrap();
        let client = Client::new(&served, None);
        // Retain a keepalive client across shutdown: accepted connections
        // must close along with the listener, not retain the old Node.
        assert_eq!(
            client.call(Method::GET, "/v1/controller", None).await.0,
            200
        );
        let internal = std::fs::read_to_string(data.path().join("internal.addr")).unwrap();
        if explicit_stop {
            served.stop();
        }
        drop(served);
        let listener = tokio::net::TcpListener::bind(internal.trim())
            .await
            .expect("Drop joins the old listener before it returns");
        drop(listener);
        let mut reopened = start(config(data.path(), true, Auth::open()), host)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(data.path().join("internal.addr")).unwrap(),
            internal
        );
        assert_eq!(
            Client::new(&reopened, None)
                .call(Method::GET, "/v1/controller", None)
                .await
                .0,
            200
        );
        reopened.shutdown().await;
    }
}
