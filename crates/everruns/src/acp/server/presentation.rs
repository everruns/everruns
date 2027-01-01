//! Project host events for the negotiated client. A weak host reference keeps
//! the pre-tool file observer from retaining a closed session.
use super::super::paths as activity;
use super::*;
use everruns_core::EventData;
use std::sync::{Mutex as StdMutex, OnceLock, Weak};
#[derive(PartialEq)]
enum Snapshot {
    Text(String),
    Missing,
}
#[derive(Clone, Copy, Default)]
pub(in crate::acp) struct Features {
    pub notices: bool,
    pub compaction: bool,
    pub plans: bool,
    pub cursors: bool,
    #[cfg(feature = "acp-v2")]
    pub rewind: bool,
    pub children: bool,
    pub editor: bool,
}

#[derive(Default)]
pub(in crate::acp) struct Presentation {
    pub features: Features,
    pub worktree: OnceLock<Weak<dyn AcpSession>>,

    pub live_children: AtomicBool,
    snapshots: StdMutex<HashMap<String, Vec<(PathBuf, Snapshot)>>>,
    compaction: StdMutex<Option<String>>,
}

impl Presentation {
    pub fn attach(features: Features, extras: &mut Extras) -> Arc<Self> {
        let view = Arc::new(Self {
            features,
            ..Default::default()
        });
        if features.editor && extras.tool_observer.is_none() {
            let weak = Arc::downgrade(&view);
            extras.tool_observer = Some(Arc::new(move |_, call| {
                let Some(view) = weak.upgrade() else { return };
                let Some(root) = view
                    .worktree
                    .get()
                    .and_then(Weak::upgrade)
                    .and_then(|host| host.workspace_root())
                else {
                    return;
                };

                if let Some(paths) = activity::edited_paths(&call.name, &call.arguments, &root) {
                    let snapshots = paths
                        .into_iter()
                        .take(32)
                        .filter_map(|path| Some((path.clone(), snapshot(&root, &path)?)))
                        .collect();
                    view.snapshots
                        .lock()
                        .unwrap()
                        .insert(call.id.clone(), snapshots);
                }
            }));
        }
        view
    }
    fn diffs(&self, id: &str) -> Vec<wire::ToolCallContent> {
        let Some(files) = self.snapshots.lock().unwrap().remove(id) else {
            return vec![];
        };
        let Some(root) = self.root() else {
            return vec![];
        };
        let mut remaining = 2 * 1024 * 1024;
        files
            .into_iter()
            .filter_map(|(path, before)| {
                let after = snapshot(&root, &path)?;
                if before == after {
                    return None;
                }
                let old = match before {
                    Snapshot::Text(t) => Some(t),
                    Snapshot::Missing => None,
                };
                let new = match after {
                    Snapshot::Text(t) => t,
                    Snapshot::Missing => String::new(),
                };
                remaining =
                    usize::checked_sub(remaining, old.as_ref().map_or(0, String::len) + new.len())?;
                Some(wire::Diff::new(path, new).old_text(old).into())
            })
            .collect()
    }

    pub fn enrich(&self, update: &mut SessionUpdate) {
        match update {
            SessionUpdate::ToolCall(call) => {
                let Some(root) = self.root() else {
                    return;
                };
                let Some(args) = &call.raw_input else { return };
                let name = call.name.as_deref().unwrap_or_default();
                let paths = activity::edited_paths(name, args, &root).unwrap_or_else(|| {
                    if matches!(
                        name,
                        "read_file" | "grep" | "grep_files" | "list_directory" | "search_files"
                    ) {
                        args["path"]
                            .as_str()
                            .map(|p| activity::resolve(&root, p))
                            .into_iter()
                            .collect()
                    } else {
                        vec![]
                    }
                });
                let line = args["start_line"]
                    .as_u64()
                    .or_else(|| args["line"].as_u64())
                    .or_else(|| {
                        if name == "read_file" {
                            args["offset"].as_u64()?.checked_add(1)
                        } else {
                            None
                        }
                    })
                    .and_then(|n| u32::try_from(n).ok())
                    .filter(|n| *n > 0);
                call.locations = paths
                    .into_iter()
                    .filter(|p| {
                        p.starts_with(&root)
                            && !p.components().any(|c| c == std::path::Component::ParentDir)
                    })
                    .map(|p| wire::ToolCallLocation::new(p).line(line))
                    .collect();
            }
            SessionUpdate::ToolCallUpdate(call)
                if call.fields.status == Some(protocol::ToolCallStatus::Completed) =>
            {
                if let Some(hits) = call
                    .fields
                    .raw_output
                    .as_ref()
                    .and_then(|r| r["matches"].as_array())
                    && let Some(root) = self.root()
                {
                    let locations = hits
                        .iter()
                        .filter_map(|hit| {
                            let path = activity::resolve(&root, hit["path"].as_str()?);
                            let line = u32::try_from(hit["line"].as_u64()?).ok()?;
                            (path.starts_with(&root)
                                && !path
                                    .components()
                                    .any(|c| c == std::path::Component::ParentDir))
                            .then(|| wire::ToolCallLocation::new(path).line(line))
                        })
                        .collect::<Vec<_>>();
                    if !locations.is_empty() {
                        call.fields.locations = Some(locations);
                    }
                }
                let diffs = self.diffs(&call.tool_call_id.to_string());
                if !diffs.is_empty() {
                    call.fields
                        .content
                        .get_or_insert_default()
                        .splice(..0, diffs);
                }
            }
            SessionUpdate::ToolCallUpdate(call)
                if call.fields.status == Some(protocol::ToolCallStatus::Failed) =>
            {
                self.snapshots
                    .lock()
                    .unwrap()
                    .remove(&call.tool_call_id.to_string());
            }
            _ => {}
        }
    }

    pub fn finish_turn(&self) -> Option<SessionUpdate> {
        self.snapshots.lock().unwrap().clear();
        let id = self.compaction.lock().unwrap().take()?;
        Some(SessionUpdate::CompactionUpdate(
            wire::CompactionUpdate::new(id, wire::CompactionStatus::Cancelled),
        ))
    }

    fn root(&self) -> Option<PathBuf> {
        self.worktree.get()?.upgrade()?.workspace_root()
    }
    pub fn activity(&self, event: &everruns_core::Event) -> Option<SessionUpdate> {
        if !self.features.compaction {
            return None;
        }
        let mut current = self.compaction.lock().unwrap();
        let update = match &event.data {
            EventData::ContextCompacting(_) => wire::CompactionUpdate::new(
                current.get_or_insert_with(|| event.id.to_string()).clone(),
                wire::CompactionStatus::InProgress,
            ),
            EventData::ContextCompactionFailed(data) => wire::CompactionUpdate::new(
                current.take().unwrap_or_else(|| event.id.to_string()),
                wire::CompactionStatus::Failed,
            )
            .error(data.error.clone()),
            EventData::ContextCompactionSkipped(_) => {
                wire::CompactionUpdate::new(current.take()?, wire::CompactionStatus::Cancelled)
            }
            EventData::ContextCompacted(data) => wire::CompactionUpdate::new(
                current.take().unwrap_or_else(|| event.id.to_string()),
                wire::CompactionStatus::Completed,
            )
            .summary(vec![protocol::text_block(format!(
                "Context compacted from {} to {} messages.",
                data.messages_before, data.messages_after
            ))]),
            _ => return None,
        };
        Some(SessionUpdate::CompactionUpdate(update))
    }
}

// Never treat permission errors, symlinks or oversized files as empty files.
fn snapshot(root: &std::path::Path, path: &std::path::Path) -> Option<Snapshot> {
    use std::io::Read;
    let relative = path.strip_prefix(root).ok()?;
    let mut current = root.to_owned();
    for part in relative.components() {
        if !matches!(part, std::path::Component::Normal(_)) {
            return None;
        }
        current.push(part);
        match current.symlink_metadata() {
            Ok(m) if m.is_symlink() => return None,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Snapshot::Missing),
            Err(_) => return None,
            _ => {}
        }
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > 1048576 {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .ok()?
        .take(1048577)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= 1048576 && !text.contains('\0')).then_some(Snapshot::Text(text))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn snapshots_reject_binary_oversize_and_parent_traversal() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let path = root.join("file");
        assert!(matches!(snapshot(root, &path), Some(Snapshot::Missing)));
        std::fs::write(&path, "a\0b").unwrap();
        assert!(snapshot(root, &path).is_none());
        std::fs::write(&path, vec![b'x'; 1048577]).unwrap();
        assert!(snapshot(root, &path).is_none());
        assert!(snapshot(root, &root.join("../other")).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(root, root.join("link")).unwrap();
            assert!(snapshot(root, &root.join("link/missing")).is_none());
        }
    }
}
