//! Every file below a folder of the session's files.

use everruns_contracts::error::Result;
use everruns_contracts::runtime::session_file::FileInfo;
use everruns_contracts::runtime::session_files::SessionFileSystem;
use everruns_contracts::typed_id::SessionId;

/// Each file under `root` with its path relative to it, in one call where the
/// store can and folder by folder where it cannot.
pub(crate) async fn files_below(
    store: &dyn SessionFileSystem,
    session: SessionId,
    root: &str,
) -> Result<Vec<(String, FileInfo)>> {
    if let Some(tree) = store.list_tree(session, root).await? {
        return Ok(tree
            .into_iter()
            .filter(|file| !file.is_directory)
            .map(|file| (file.path.trim_start_matches('/').to_string(), file))
            .collect());
    }
    let mut files = Vec::new();
    let mut folders = vec![String::new()];
    while let Some(folder) = folders.pop() {
        for file in store
            .list_directory(session, &format!("{root}{folder}"))
            .await?
        {
            let path = format!("{folder}/{}", file.name);
            if file.is_directory {
                folders.push(path);
            } else {
                files.push((path.trim_start_matches('/').to_string(), file));
            }
        }
    }
    Ok(files)
}
