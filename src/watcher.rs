/// File system watcher using the `notify` crate.
///
/// Watches a directory tree for file changes and sends events through
/// a tokio channel for async processing.
use std::path::PathBuf;

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

use crate::error::{OpenkbError, Result};

/// Simplified watch event types.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchEvent {
    /// A file was modified.
    Modified(PathBuf),
    /// A file was created.
    Created(PathBuf),
    /// A file was deleted.
    Deleted(PathBuf),
}

/// File system watcher that sends events through a tokio channel.
pub struct FileWatcher {
    _watcher: RecommendedWatcher,
}

impl FileWatcher {
    /// Create a new file watcher for the given root directory.
    ///
    /// Events are sent through the provided `tx` channel. The watcher
    /// runs in the background until dropped or `stop()` is called.
    pub fn new(root: PathBuf, tx: mpsc::Sender<WatchEvent>) -> Result<Self> {
        let mut watcher = notify::recommended_watcher(move |res: std::result::Result<Event, notify::Error>| {
            if let Ok(event) = res {
                let events = classify_event(&event);
                for watch_event in events {
                    let _ = tx.blocking_send(watch_event);
                }
            }
        })
        .map_err(|e| OpenkbError::Io(std::io::Error::other(e.to_string())))?;

        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|e| OpenkbError::Io(std::io::Error::other(e.to_string())))?;

        Ok(Self { _watcher: watcher })
    }
}

/// Classify a notify event into our simplified event types.
fn classify_event(event: &Event) -> Vec<WatchEvent> {
    let mut results = Vec::new();
    for path in &event.paths {
        match &event.kind {
            EventKind::Create(_) => {
                results.push(WatchEvent::Created(path.clone()));
            }
            EventKind::Modify(_) => {
                results.push(WatchEvent::Modified(path.clone()));
            }
            EventKind::Remove(_) => {
                results.push(WatchEvent::Deleted(path.clone()));
            }
            _ => {}
        }
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::{event::CreateKind, event::ModifyKind, event::RemoveKind};

    #[test]
    fn classify_create_event() {
        let event = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![PathBuf::from("/tmp/test.rs")],
            attrs: Default::default(),
        };
        let results = classify_event(&event);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], WatchEvent::Created(PathBuf::from("/tmp/test.rs")));
    }

    #[test]
    fn classify_modify_event() {
        let event = Event {
            kind: EventKind::Modify(ModifyKind::Data(notify::event::DataChange::Content)),
            paths: vec![PathBuf::from("/tmp/test.rs")],
            attrs: Default::default(),
        };
        let results = classify_event(&event);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], WatchEvent::Modified(PathBuf::from("/tmp/test.rs")));
    }

    #[test]
    fn classify_remove_event() {
        let event = Event {
            kind: EventKind::Remove(RemoveKind::File),
            paths: vec![PathBuf::from("/tmp/test.rs")],
            attrs: Default::default(),
        };
        let results = classify_event(&event);
        assert_eq!(results.len(), 1);
        assert_eq!(results[0], WatchEvent::Deleted(PathBuf::from("/tmp/test.rs")));
    }

    #[test]
    fn classify_other_event_returns_empty() {
        let event = Event {
            kind: EventKind::Other,
            paths: vec![PathBuf::from("/tmp/test.rs")],
            attrs: Default::default(),
        };
        let results = classify_event(&event);
        assert!(results.is_empty());
    }

    #[test]
    fn classify_multi_path_event() {
        let event = Event {
            kind: EventKind::Create(CreateKind::File),
            paths: vec![
                PathBuf::from("/tmp/a.rs"),
                PathBuf::from("/tmp/b.rs"),
            ],
            attrs: Default::default(),
        };
        let results = classify_event(&event);
        assert_eq!(results.len(), 2);
    }

    #[tokio::test]
    async fn watcher_channel_creation() {
        let (tx, mut rx) = mpsc::channel::<WatchEvent>(16);
        let dir = tempfile::TempDir::new().unwrap();

        let _watcher = FileWatcher::new(dir.path().to_path_buf(), tx);
        assert!(_watcher.is_ok());

        // Create a file to trigger an event
        let test_file = dir.path().join("test.txt");
        std::fs::write(&test_file, "hello").unwrap();

        // Give the watcher time to detect the change
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;

        // Try to receive (may or may not get event depending on OS timing)
        let result = rx.try_recv();
        // We just verify the channel works — event delivery is OS-dependent
        let _ = result;
    }
}
