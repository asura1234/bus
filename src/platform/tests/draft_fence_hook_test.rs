//! Control the publication deadline independently of the parent-directory sync.
use crate::platform::fs::AtomicWriteStage;
use std::{
    io,
    path::{Path, PathBuf},
    sync::{mpsc, Mutex},
    time::Duration,
};

pub(crate) const STALL_WATCHDOG: Duration = Duration::from_secs(60);

struct Pause {
    directory: PathBuf,
    reached_parent_sync: mpsc::Sender<()>,
    resume_parent_sync: mpsc::Receiver<()>,
    expire_wait: mpsc::Receiver<()>,
}

pub(crate) struct StalledFence {
    pub parent_sync_started: mpsc::Receiver<()>,
    pub resume_parent_sync: mpsc::Sender<()>,
    pub expire_wait: mpsc::Sender<()>,
}

static PAUSES: Mutex<Vec<Pause>> = Mutex::new(Vec::new());

pub(crate) fn stall(directory: PathBuf) -> StalledFence {
    let (reached_parent_sync, parent_sync_started) = mpsc::channel();
    let (resume_parent_sync, resume) = mpsc::channel();
    let (expire_wait, expire) = mpsc::channel();
    PAUSES.lock().unwrap().push(Pause {
        directory,
        reached_parent_sync,
        resume_parent_sync: resume,
        expire_wait: expire,
    });
    StalledFence {
        parent_sync_started,
        resume_parent_sync,
        expire_wait,
    }
}

pub(super) fn take(
    directory: &Path,
) -> Option<(
    mpsc::Receiver<()>,
    impl FnMut(AtomicWriteStage) -> io::Result<()>,
)> {
    let pause = {
        let mut pauses = PAUSES.lock().unwrap();
        let index = pauses
            .iter()
            .position(|pause| pause.directory == directory)?;
        pauses.swap_remove(index)
    };
    Some((pause.expire_wait, move |stage| {
        if stage == AtomicWriteStage::ParentSync {
            pause
                .reached_parent_sync
                .send(())
                .map_err(io::Error::other)?;
            pause
                .resume_parent_sync
                .recv_timeout(STALL_WATCHDOG)
                .map_err(io::Error::other)?;
        }
        Ok(())
    }))
}
