//! The installations Lumen runs itself (GOG and Epic): one background job per game, followed by the
//! interface through `install_progress`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::steam::Progress;

#[derive(Default)]
struct Job {
    progress: Progress,
    cancel: Arc<AtomicBool>,
    finished: bool,
}

fn jobs() -> std::sync::MutexGuard<'static, HashMap<String, Job>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Job>>> = OnceLock::new();
    JOBS.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// What a running job uses to report and to learn that it was cancelled.
pub struct Handle {
    id: String,
    cancel: Arc<AtomicBool>,
}

impl Handle {
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    pub fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    pub fn update(&self, change: impl FnOnce(&mut Progress)) {
        // A newer job of the same game owns the entry after a cancel.
        if let Some(job) = jobs().get_mut(&self.id).filter(|j| Arc::ptr_eq(&j.cancel, &self.cancel)) {
            change(&mut job.progress);
        }
    }
}

/// Runs `work` in the background; does nothing if that game is already being installed.
pub fn start(id: &str, work: impl FnOnce(&Handle) -> Result<(), String> + Send + 'static) {
    let handle = Handle { id: id.to_string(), cancel: Arc::default() };
    {
        let mut all = jobs();
        if all.get(id).is_some_and(|j| !j.finished && !j.cancel.load(Ordering::SeqCst)) {
            return;
        }
        all.insert(handle.id.clone(), Job { cancel: handle.cancel.clone(), ..Default::default() });
    }
    std::thread::spawn(move || {
        let result = work(&handle);
        if let Some(job) = jobs().get_mut(&handle.id).filter(|j| Arc::ptr_eq(&j.cancel, &handle.cancel)) {
            job.finished = true;
            job.progress.installing = false;
            match result {
                Ok(()) => job.progress.installed = true,
                Err(e) => job.progress.error = e,
            }
        }
    });
}

pub fn cancel(id: &str) {
    if let Some(job) = jobs().get(id) {
        job.cancel.store(true, Ordering::SeqCst);
    }
}

pub fn progress(id: &str) -> Option<Progress> {
    jobs().get(id).filter(|j| !j.cancel.load(Ordering::SeqCst)).map(|j| j.progress.clone())
}

/// A title as a folder name.
pub fn folder_name(name: &str) -> String {
    let clean: String = name.chars().filter(|c| !c.is_control() && !r#"<>:"/\|?*'"#.contains(*c)).collect();
    let clean = clean.trim().trim_end_matches('.').trim();
    if clean.is_empty() { "Game".into() } else { clean.to_string() }
}
