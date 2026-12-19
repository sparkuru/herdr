//! One image selection owns the browser's single-flight query lane.
use super::*;
use crate::client::shell::preview::RemoteImage;
use crate::protocol::files::{IMAGE_CHUNK_SIZE, IMAGE_TOTAL_LIMIT};
use base64::{engine::general_purpose::STANDARD, Engine};

pub(super) struct Loading {
    pub(super) path: String,
    total: Option<u64>,
    modified: Option<std::time::Duration>,
    bytes: Vec<u8>,
}

impl RemoteBrowser {
    pub(super) fn start_remote_image(&mut self, path: String) {
        let query = if self.image_chunks {
            Query::ImageChunk {
                path: path.clone(),
                offset: 0,
            }
        } else {
            Query::Image { path: path.clone() }
        };
        self.replace(Some(query));
        self.image_status = Some((clean(&path), "Loading remote image…".into()));
        self.loading_image = Some(Loading {
            path,
            total: None,
            modified: None,
            bytes: Vec::new(),
        });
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
        const INVALID: &str = "Invalid remote image chunk";
        let load = self.loading_image.as_mut().ok_or(INVALID)?;
        if total > IMAGE_TOTAL_LIMIT as u64 {
            return Err("Remote image exceeds the 10 MiB preview limit");
        }
        if load
            .total
            .is_some_and(|size| size != total || load.modified != modified)
        {
            return Err("Image changed, reopen it");
        }
        if load.path != path
            || received != offset
            || offset != load.bytes.len() as u64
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
        if load.total.is_none() {
            load.total = Some(total);
            load.modified = modified;
            load.bytes.reserve_exact(total as usize);
        }
        load.bytes.extend_from_slice(&chunk);
        let next = load.bytes.len() as u64;
        if next == total {
            let bytes = std::mem::take(&mut load.bytes);
            self.loading_image = None;
            self.image_status = None;
            self.remote_image = Some((clean(&path), RemoteImage::Bytes(bytes)));
        } else {
            let status = format!(
                "Loading image… {}% ({next}/{total} bytes)",
                next * 100 / total
            );
            self.image_status = Some((clean(&path), status.clone()));
            self.message = Some(status);
            self.pending = Some(Query::ImageChunk { path, offset: next });
            self.reading = true;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
