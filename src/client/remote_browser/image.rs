//! One image selection owns the browser's single-flight query lane.
use super::*;
use crate::client::shell::preview::RemoteImage;
use crate::protocol::files::{IMAGE_CHUNK_SIZE, IMAGE_TOTAL_LIMIT};
use base64::{engine::general_purpose::STANDARD, Engine};

#[derive(Default)]
pub(in crate::client) struct Loading {
    pub(super) path: String,
    total: Option<u64>,
    modified: Option<std::time::Duration>,
    bytes: Vec<u8>,
}

impl Loading {
    pub(in crate::client) fn new(path: String) -> Self {
        Self {
            path,
            ..Default::default()
        }
    }
    pub(in crate::client) fn offset(&self) -> u64 {
        self.bytes.len() as u64
    }
    pub(in crate::client) fn complete(&self) -> bool {
        self.total == Some(self.offset())
    }
    pub(in crate::client) fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
    pub(in crate::client) fn append(
        &mut self,
        path: &str,
        offset: u64,
        received: u64,
        total: u64,
        modified: Option<std::time::Duration>,
        base64: String,
    ) -> Result<(), &'static str> {
        const INVALID: &str = "Invalid remote image chunk";
        if total > IMAGE_TOTAL_LIMIT as u64 {
            return Err("Remote image exceeds the 10 MiB preview limit");
        }
        if self
            .total
            .is_some_and(|size| size != total || self.modified != modified)
        {
            return Err("Image changed, reopen it");
        }
        if self.path != path
            || received != offset
            || offset != self.bytes.len() as u64
            || offset >= total
        {
            return Err(INVALID);
        }
        let expected = (total - offset).min(IMAGE_CHUNK_SIZE as u64) as usize;
        if base64.len() != expected.div_ceil(3) * 4 {
            return Err(INVALID);
        }
        let chunk = STANDARD.decode(base64).map_err(|_| INVALID)?;
        if chunk.len() != expected {
            return Err(INVALID);
        }
        if self.total.is_none() {
            self.total = Some(total);
            self.modified = modified;
            self.bytes.reserve_exact(total as usize);
        }
        self.bytes.extend_from_slice(&chunk);
        Ok(())
    }
}

fn query(path: String, offset: u64) -> Query {
    if crate::client::shell::preview::gif_path(&path) {
        Query::GifChunk { path, offset }
    } else {
        Query::ImageChunk { path, offset }
    }
}

impl RemoteBrowser {
    pub(super) fn start_remote_image(&mut self, path: String) {
        let gif = crate::client::shell::preview::gif_path(&path);
        if gif && !self.gif {
            self.replace(None);
            self.error("Remote GIF preview unavailable".into());
            return;
        }
        let query = if gif || self.image_chunks {
            query(path.clone(), 0)
        } else {
            Query::Image { path: path.clone() }
        };
        self.replace(Some(query));
        self.image_status = Some((clean(&path), "Loading remote image…".into()));
        self.loading_image = Some(Loading::new(path));
    }

    pub(super) fn receive_image_chunk(
        &mut self,
        path: String,
        offset: u64,
        received: u64,
        total: u64,
        modified: Option<std::time::Duration>,
        base64: String,
    ) -> Result<(), &'static str> {
        let load = self
            .loading_image
            .as_mut()
            .ok_or("Invalid remote image chunk")?;
        load.append(&path, offset, received, total, modified, base64)?;
        let next = load.bytes.len() as u64;
        if next == total {
            let bytes = std::mem::take(&mut load.bytes);
            self.loading_image = None;
            self.image_status = None;
            let image = if crate::client::shell::preview::gif_path(&path) {
                RemoteImage::Gif(bytes)
            } else {
                RemoteImage::Bytes(bytes)
            };
            self.remote_image = Some((clean(&path), image));
        } else {
            let status = format!(
                "Loading image… {}% ({next}/{total} bytes)",
                next * 100 / total
            );
            self.image_status = Some((clean(&path), status.clone()));
            self.message = Some(status);
            self.pending = Some(query(path, next));
            self.reading = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_workspace_image_chunks_gif_requires_its_own_capability() {
        let mut browser = RemoteBrowser {
            files: true,
            image_chunks: true,
            images: true,
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            ..Default::default()
        };
        browser.start_remote_image("clip.GIF".into());
        assert!(browser.loading_image.is_none());
        assert!(browser.message.as_deref().unwrap().contains("unavailable"));
        browser.gif = true;
        browser.image_chunks = false;
        browser.start_remote_image("clip.GIF".into());
        let query = browser.next_query().unwrap();
        assert!(matches!(query, Query::GifChunk { offset: 0, .. }));
        browser.receive(
            query,
            Ok(Data::ImageChunk {
                base64: STANDARD.encode(b"GIF87a"),
                total: 6,
                offset: 0,
                modified: None,
            }),
        );
        assert!(matches!(
            browser.remote_image,
            Some((_, RemoteImage::Gif(_)))
        ));
    }

    #[test]
    fn remote_workspace_image_chunks_assemble_in_order_and_clear_on_replacement() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            image_chunks: true,
            ..Default::default()
        };
        let total = IMAGE_CHUNK_SIZE as u64 + 1;
        let first = Data::ImageChunk {
            modified: None,
            base64: STANDARD.encode(vec![12; IMAGE_CHUNK_SIZE]),
            offset: 0,
            total,
        };
        b.start_remote_image("a.png".into());
        assert!(b.image_status.is_some());
        let query = b.next_query().unwrap();
        b.receive(query, Ok(first.clone()));
        let next = b.next_query().unwrap();
        b.receive(
            next,
            Ok(Data::ImageChunk {
                modified: Some(std::time::Duration::from_secs(3)),
                base64: STANDARD.encode([42]),
                total,
                offset: total - 1,
            }),
        );
        assert!(b.loading_image.is_none() && b.remote_image.is_none());
        assert!(b.message.as_ref().unwrap().contains("changed"));
        b.start_remote_image("a.png".into());
        let query = b.next_query().unwrap();
        b.receive(query, Ok(first));
        assert!(b.reading && b.image_status.as_ref().unwrap().1.contains('%'));
        let query = b.next_query().unwrap();
        assert_eq!(
            query,
            Query::ImageChunk {
                path: "a.png".into(),
                offset: total - 1
            }
        );
        b.receive(
            query,
            Ok(Data::ImageChunk {
                modified: None,
                base64: STANDARD.encode([42]),
                total,
                offset: total - 1,
            }),
        );
        let Some((_, RemoteImage::Bytes(bytes))) = b.remote_image.take() else {
            panic!("expected bytes")
        };
        assert_eq!(bytes.len(), total as usize);
        assert_eq!(bytes.last(), Some(&42));
        assert!(!b.reading && b.loading_image.is_none());
        b.start_remote_image("a.png".into());
        b.replace(None);
        assert!(b.loading_image.is_none() && b.image_status.is_none());
    }

    #[test]
    fn remote_workspace_image_chunks_reject_oversize_and_inconsistent_replies() {
        let mut b = RemoteBrowser {
            size: Some(ClientSurfaceSize { cols: 30, rows: 12 }),
            files: true,
            image_chunks: true,
            ..Default::default()
        };
        for (offset, total, base64) in [
            (0, IMAGE_TOTAL_LIMIT as u64 + 1, ""),
            (1, 1, "AA=="),
            (0, 2, "AA=="),
            (0, 1, "!!!!"),
        ] {
            b.start_remote_image("a.png".into());
            let query = b.next_query().unwrap();
            b.receive(
                query,
                Ok(Data::ImageChunk {
                    modified: None,
                    base64: base64.into(),
                    total,
                    offset,
                }),
            );
            assert!(b.remote_image.is_none() && b.loading_image.is_none() && !b.reading);
            assert!(b.image_status.is_some());
        }
    }
}
