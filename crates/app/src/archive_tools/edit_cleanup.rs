use std::path::Path;
/// Arm the shared directory watcher on the extraction worker before the shell opens the document.
pub(crate) struct EditWatch {
    guard: Option<Box<dyn Send>>,
    pub(crate) events: flume::Receiver<()>,
    _wake: flume::Sender<()>,
    pub(crate) owner_seen: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl EditWatch {
    pub(crate) fn armed(&self) -> bool {
        self.guard.is_some()
    }

    pub(super) fn start(member: &Path, owner_names: Vec<String>) -> Self {
        use iris_core::fs::{Fs as _, RealFs, WatchEvent};
        use std::sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        };
        let (wake, events) = flume::bounded(1);
        let owner_seen = Arc::new(AtomicBool::new(false));
        let observed = Arc::clone(&owner_seen);
        let notify = wake.clone();
        let guard = member.parent().and_then(|dir| {
            RealFs
                .watch(
                    dir,
                    Box::new(move |event| {
                        if let WatchEvent::Changed(paths) = event
                            && paths.iter().filter_map(|p| p.file_name()).any(|name| {
                                owner_names
                                    .iter()
                                    .any(|s| name.eq_ignore_ascii_case(std::ffi::OsStr::new(s)))
                            })
                        {
                            observed.store(true, Ordering::Release);
                        }
                        let _ = notify.try_send(());
                    }),
                )
                .ok()
        });
        Self {
            guard,
            events,
            _wake: wake,
            owner_seen,
        }
    }
}
