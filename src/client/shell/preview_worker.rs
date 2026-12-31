//! One loader per interested client, with at most one queued selection.
use super::preview::{self, Content, RemoteImage};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};

type Loaded = Result<Content, String>;
enum Source {
    Workspace(PathBuf, PathBuf),
    Remote(RemoteImage),
}
type Job = (Source, mpsc::Sender<Loaded>, Arc<AtomicBool>);

#[derive(Default)]
pub(super) struct PreviewWorker {
    cancelled: Arc<AtomicBool>,
    pending: Arc<Mutex<Option<Job>>>,
    wake: Option<mpsc::SyncSender<()>>,
    reply: Option<mpsc::Receiver<Loaded>>,
}

impl PreviewWorker {
    pub(super) fn loading(&self) -> bool {
        self.reply.is_some()
    }

    pub(super) fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        // Discard both queued work and any reply from a running decoder.
        self.reply = None;
        *self.pending.lock().expect("preview queue") = None;
    }

    pub(super) fn request_workspace(&mut self, root: PathBuf, relative: PathBuf) {
        self.request(Source::Workspace(root, relative));
    }

    pub(super) fn request_bytes(&mut self, image: RemoteImage) {
        self.request(Source::Remote(image));
    }

    fn request(&mut self, source: Source) {
        self.cancel();
        self.cancelled = Arc::default();
        let (tx, rx) = mpsc::channel();
        self.reply = Some(rx);
        *self.pending.lock().expect("preview queue") = Some((source, tx, self.cancelled.clone()));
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
                if let Some((source, reply, cancelled)) = job {
                    let result = match source {
                        Source::Workspace(root, relative) => {
                            preview::load_workspace_job(&root, &relative, &cancelled)
                        }
                        Source::Remote(RemoteImage::Encoded(base64)) => {
                            preview::decode_remote(&base64)
                        }
                        Source::Remote(RemoteImage::Gif(bytes)) => {
                            preview::decode_remote_gif(&bytes, &cancelled)
                        }
                        Source::Remote(RemoteImage::Bytes(bytes)) => {
                            preview::decode_remote_bytes(bytes)
                        }
                    };
                    let _ = reply.send(result);
                }
                if rx.recv().is_err() {
                    break;
                }
            }) {
            Ok(_) => self.wake = Some(tx),
            Err(error) => {
                if let Some((_, reply, _)) = self.pending.lock().expect("preview queue").take() {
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

impl Drop for PreviewWorker {
    fn drop(&mut self) {
        self.cancel();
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
        worker.request_workspace("/repo".into(), "first".into());
        let (_, first, cancelled) = worker.pending.lock().unwrap().take().unwrap();
        worker.request_workspace("/repo".into(), "second".into());
        worker.request_workspace("/repo".into(), "third".into());
        let (Source::Workspace(root, path), third, _) =
            worker.pending.lock().unwrap().take().unwrap()
        else {
            panic!("expected workspace")
        };
        assert_eq!(root, PathBuf::from("/repo"));
        assert_eq!(path, PathBuf::from("third"));
        assert!(cancelled.load(Ordering::Acquire));
        assert!(first.send(Err("obsolete".into())).is_err());
        assert!(worker.poll().is_none());
        third.send(Ok(Content::Text("current".into()))).unwrap();
        assert!(matches!(worker.poll(), Some(Ok(Content::Text(s))) if s == "current"));
        worker.request_bytes(RemoteImage::Encoded("fourth".into()));
        let (_, fourth, _) = worker.pending.lock().unwrap().take().unwrap();
        worker.cancel();
        assert!(fourth.send(Err("closed".into())).is_err());
        assert!(worker.poll().is_none());
    }
}
