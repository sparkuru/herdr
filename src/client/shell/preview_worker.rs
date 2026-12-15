//! One loader per interested client, with at most one queued selection.
use super::preview::{self, Content};
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};

type Loaded = Result<Content, String>;
type Job = (PathBuf, Option<PathBuf>, mpsc::Sender<Loaded>);

#[derive(Default)]
pub(super) struct PreviewWorker {
    pending: Arc<Mutex<Option<Job>>>,
    wake: Option<mpsc::SyncSender<()>>,
    reply: Option<mpsc::Receiver<Loaded>>,
}

impl PreviewWorker {
    pub(super) fn request(&mut self, path: Option<PathBuf>) {
        self.enqueue(path, None);
    }

    pub(super) fn request_workspace(&mut self, root: PathBuf, relative: PathBuf) {
        self.enqueue(Some(relative), Some(root));
    }

    fn enqueue(&mut self, path: Option<PathBuf>, root: Option<PathBuf>) {
        // Dropping the previous receiver invalidates even an already decoded
        // result. Closing also removes any job that hasn't started yet.
        self.reply = None;
        let job = path.map(|path| {
            let (tx, rx) = mpsc::channel();
            self.reply = Some(rx);
            (path, root, tx)
        });
        *self.pending.lock().expect("preview queue") = job;
        if self.reply.is_none() {
            return;
        }
        if let Some(wake) = &self.wake {
            match wake.try_send(()) {
                Ok(()) | Err(mpsc::TrySendError::Full(())) => return,
                Err(mpsc::TrySendError::Disconnected(())) => {}
            }
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let pending = self.pending.clone();
        match std::thread::Builder::new()
            .name("file-preview".into())
            .spawn(move || loop {
                let job = pending.lock().expect("preview queue").take();
                if let Some((path, root, reply)) = job {
                    let result = match root {
                        Some(root) => preview::load_workspace(&root, &path),
                        None => preview::load(&path),
                    };
                    let _ = reply.send(result);
                }
                if rx.recv().is_err() {
                    break;
                }
            }) {
            Ok(_) => self.wake = Some(tx),
            Err(error) => {
                if let Some((_, _, reply)) = self.pending.lock().expect("preview queue").take() {
                    let _ = reply.send(Err(error.to_string()));
                }
            }
        }
    }

    pub(super) fn poll(&mut self) -> Option<Loaded> {
        let result = match self.reply.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return None,
            Err(mpsc::TryRecvError::Disconnected) => Err("File preview worker stopped".into()),
        };
        self.reply = None;
        Some(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaced_or_closed_preview_discards_late_results() {
        let mut worker = PreviewWorker::default();
        let (wake, _rx) = mpsc::sync_channel(1);
        worker.wake = Some(wake);
        worker.request(Some("first".into()));
        let (_, _, first) = worker.pending.lock().unwrap().take().unwrap();
        worker.request(Some("second".into()));
        worker.request(Some("third".into()));
        let (path, _, third) = worker.pending.lock().unwrap().take().unwrap();
        assert_eq!(path, PathBuf::from("third"));
        assert!(first.send(Err("obsolete".into())).is_err());
        assert!(worker.poll().is_none());
        third.send(Ok(Content::Text("current".into()))).unwrap();
        assert!(matches!(worker.poll(), Some(Ok(Content::Text(s))) if s == "current"));
        worker.request(Some("fourth".into()));
        let (_, _, fourth) = worker.pending.lock().unwrap().take().unwrap();
        worker.request(None);
        assert!(fourth.send(Err("closed".into())).is_err());
        assert!(worker.poll().is_none());
    }
}
