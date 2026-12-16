// Moved from api/command_http/tests.rs: needs the generated document.
#[test]
fn generated_operations_reach_the_openapi_document() {
    use utoipa::OpenApi;
    let doc = everruns_server::openapi::ApiDoc::openapi();
    let item = doc
        .paths
        .paths
        .get("/v1/platform/skills/{id}/delete")
        .expect("destroy_skill is generated from #[command]");
    let op = item.post.as_ref().expect("POST");
    assert_eq!(op.operation_id.as_deref(), Some("destroy_skill"));
    let list = doc
        .paths
        .paths
        .get("/v1/platform/skills")
        .expect("list path");
    let params: Vec<_> = list
        .get
        .as_ref()
        .and_then(|op| op.parameters.as_ref())
        .into_iter()
        .flatten()
        .filter_map(|p| match p {
            utoipa::openapi::RefOr::T(p) => Some(p.name.clone()),
            _ => None,
        })
        .collect();
    assert!(params.contains(&"search".to_string()), "{params:?}");
    assert!(
        params.contains(&"include_archived".to_string()),
        "{params:?}"
    );
}
