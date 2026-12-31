use super::*;

#[cfg(unix)]
pub(crate) struct ClientGraphicsCheckpoint(
    crate::kitty_graphics::surface::ClientState,
    Option<crate::kitty_graphics::HostGraphicsCache>,
);

impl ClientShellState {
    #[cfg(all(test, unix))]
    pub(crate) fn graphics_scope(&self) -> &str {
        self.graphics.scope()
    }

    #[cfg(unix)]
    pub(crate) fn accepts_direct_graphics_asset(
        &self,
        key: &crate::protocol::SurfaceGraphicsAssetKey,
        image_id: u32,
    ) -> bool {
        self.graphics.accepts_direct_asset(key, image_id)
    }

    #[cfg(unix)]
    pub(crate) fn direct_graphics_checkpoint(&self) -> ClientGraphicsCheckpoint {
        ClientGraphicsCheckpoint(self.graphics.clone(), self.preview_cache.clone())
    }

    #[cfg(unix)]
    pub(crate) fn restore_direct_graphics_checkpoint(
        &mut self,
        checkpoint: ClientGraphicsCheckpoint,
    ) {
        self.graphics = checkpoint.0;
        self.preview_cache = checkpoint.1;
    }

    #[cfg(unix)]
    pub(crate) fn trust_direct_graphics_asset(
        &mut self,
        key: &crate::protocol::SurfaceGraphicsAssetKey,
        image_id: u32,
    ) -> bool {
        self.graphics.trust_direct_asset(key, image_id)
    }

    #[cfg(unix)]
    pub(crate) fn retire_direct_graphics_image(&mut self, image_id: u32) {
        self.graphics.retire_direct_image(image_id);
    }

    pub(crate) fn take_pending_graphics_cleanup(&mut self) -> Vec<u8> {
        let mut bytes = self.graphics.take_pending_cleanup();
        if self.file_preview.is_none() && self.editor_image_area().is_none() {
            if let Some(mut cache) = self.preview_cache.take() {
                bytes.extend(cache.clear_bytes());
            }
        }
        bytes
    }

    pub(crate) fn set_graphics_cell_size(&mut self, width_px: u32, height_px: u32, measured: bool) {
        // The compositor clamps dimensions for ordinary panes. Never treat
        // these clamps or the fallback 8x16 estimate as preview measurements.
        self.preview_pixels_measured = measured && width_px > 0 && height_px > 0;
        self.graphics_cell_size = crate::kitty_graphics::HostCellSize {
            width_px: width_px.max(1),
            height_px: height_px.max(1),
        };
    }

    pub(super) fn compose_graphics(
        &mut self,
        layout: ClientShellLayout,
        occlusion: &crate::kitty_graphics::surface::Occlusion,
    ) -> crate::kitty_graphics::GraphicsOutput {
        let visibility = if self.endpoint_error.is_some() {
            crate::kitty_graphics::surface::Visibility::Hidden
        } else if self.hits.popup.is_some() {
            crate::kitty_graphics::surface::Visibility::Popup
        } else {
            crate::kitty_graphics::surface::Visibility::Main
        };
        let popup_origin = self
            .hits
            .popup
            .as_ref()
            .map(|popup| (popup.inner_rect.x, popup.inner_rect.y));
        let mut output = self.graphics.encode_output(
            visibility,
            (layout.pane_surface.x, layout.pane_surface.y),
            popup_origin,
            self.graphics_cell_size,
            occlusion,
        );
        let mut cache = self.preview_cache.take();
        let editor_image = self.editor_image_area().and_then(|(id, area)| {
            self.panel_files_preview_by_id(&self.active_endpoint_id, id)?
                .image()
                .map(|image| (image, area))
        });
        if let Some((image, area)) = self
            .file_preview
            .as_ref()
            .filter(|_| self.preview_graphics().is_ok() && self.endpoint_error.is_none())
            .and_then(file_preview::FilePreview::image)
            .map(|image| (image, layout.pane_surface))
            .or(editor_image)
        {
            output.extend(image.encode(
                cache.get_or_insert_default(),
                area,
                self.graphics_cell_size,
                occlusion,
            ));
            self.preview_cache = cache;
        } else if let Some(mut cache) = cache {
            output.push_bytes(cache.clear_bytes());
        }
        output
    }
}
