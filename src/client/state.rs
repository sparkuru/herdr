use super::*;

#[cfg(unix)]
const MAX_RETIRED_DIRECT_GRAPHICS: usize = 64;

#[cfg(unix)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RetiredDirectGraphicsMatch {
    None,
    Exact,
    Saturated,
}

#[cfg(unix)]
pub(super) struct RetiredDirectGraphics {
    generation: u64,
    transfers: Vec<(u64, u32)>,
    saturated: bool,
}

#[cfg(unix)]
impl RetiredDirectGraphics {
    fn new(generation: u64) -> Self {
        Self {
            generation,
            transfers: Vec::new(),
            saturated: false,
        }
    }
}

/// State tracking for the thin client.
pub(super) struct ClientState {
    /// Stateful semantic-frame encoder used when the server sends FrameData.
    pub(super) blit_encoder: render_ansi::BlitEncoder,
    pub(super) image_files: image_files::FileTransport,
    pub(super) mouse_capture_active: bool,
    pub(super) endpoint_mouse_capture_requested: bool,
    pub(super) endpoint_sgr_pixels_requested: bool,
    /// Latest physical host theme observations, retained so an endpoint selected after the
    /// observation receives the same client-owned baseline.
    pub(super) host_theme_updates: Vec<crate::protocol::ClientHostThemeUpdate>,
    pub(super) direct_mouse_capture_preference: bool,
    pub(super) shell_mouse_capture_preference: bool,
    pub(super) direct_keyboard_protocol: crate::terminal_modes::DirectHostKeyboardState,
    pub(super) pane_keyboard_report_all: bool,
    pub(super) keyboard_report_all_active: bool,
    pub(super) reported_size: (u16, u16),
    pub(super) reported_cell_size: (u32, u32),
    pub(super) sound_config: crate::config::SoundConfig,
    pub(super) kitty_graphics_enabled: bool,
    pub(super) pixel_geometry_enabled: bool,
    pub(super) pixel_geometry_exact: bool,
    /// The host's answer to the SGR pixel mouse probe; None when unknown.
    pub(super) host_sgr_pixel_mouse: Option<bool>,
    #[cfg(unix)]
    pub(super) direct_graphics_response: Arc<Mutex<direct_graphics::ResponseMatcher>>,
    #[cfg(unix)]
    pub(super) retired_direct_graphics: HashMap<endpoint::ClientEndpointId, RetiredDirectGraphics>,
    #[cfg(unix)]
    pub(super) disabled_native_graphics: HashMap<endpoint::ClientEndpointId, u64>,
    pub(super) pending_native_cleanup: Vec<u8>,
    #[cfg(unix)]
    pub(super) pending_surface_graphics: HashMap<
        (endpoint::ClientEndpointId, u64, u64, u32),
        crate::protocol::SurfaceGraphicsAssetKey,
    >,
    pub(super) attach_escape: Option<AttachEscapeState>,
    #[cfg(unix)]
    pub(super) mouse_scroll_lines: usize,
    pub(super) remote_image_paste_key:
        Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
    pub(super) redraw_on_focus_gained: bool,
    pub(super) repaint_pending: bool,
    /// During a source-off-first handoff the currently blitted frame remains authoritative until
    /// an acknowledged target snapshot/surface pair commits.
    pub(super) presentation_frozen: bool,
    /// Latest explicit Local selection awaiting this client's replacement Local connection.
    pub(super) deferred_local_activation: Option<endpoint::EndpointActivationIntent>,
    pub(super) terminal_host: super::terminal_host::TerminalHostClient,
    pub(super) draw_host_cursor: bool,
    pub(super) animate_host_cursor: bool,
    pub(super) cursor_motion: cursor_motion::CursorMotion,
    pub(super) detached_process_children: Vec<std::process::Child>,
    pub(super) shell: Option<shell::ClientShellState>,
}

impl Drop for ClientState {
    fn drop(&mut self) {
        if self.attach_escape.is_some() {
            let _ = crate::terminal_modes::set_direct_host_keyboard_protocol(
                &mut io::stdout(),
                &mut self.direct_keyboard_protocol,
                0,
                0,
            );
        }
    }
}

impl ClientState {
    pub(super) fn pixel_mouse_available(&self) -> bool {
        self.pixel_geometry_exact && self.host_sgr_pixel_mouse == Some(true)
    }

    #[cfg(test)]
    pub(super) fn test_new() -> Self {
        Self {
            blit_encoder: render_ansi::BlitEncoder::new(),
            image_files: image_files::FileTransport::default(),
            mouse_capture_active: false,
            endpoint_mouse_capture_requested: false,
            endpoint_sgr_pixels_requested: false,
            host_theme_updates: Vec::new(),
            direct_mouse_capture_preference: false,
            shell_mouse_capture_preference: false,
            direct_keyboard_protocol: Default::default(),
            pane_keyboard_report_all: false,
            keyboard_report_all_active: false,
            reported_size: (100, 30),
            reported_cell_size: (0, 0),
            sound_config: Default::default(),
            kitty_graphics_enabled: false,
            pixel_geometry_enabled: false,
            pixel_geometry_exact: false,
            host_sgr_pixel_mouse: None,
            #[cfg(unix)]
            direct_graphics_response: Default::default(),
            #[cfg(unix)]
            retired_direct_graphics: HashMap::new(),
            #[cfg(unix)]
            disabled_native_graphics: Default::default(),
            pending_native_cleanup: Vec::new(),
            #[cfg(unix)]
            pending_surface_graphics: HashMap::new(),
            attach_escape: None,
            #[cfg(unix)]
            mouse_scroll_lines: 3,
            remote_image_paste_key: None,
            redraw_on_focus_gained: false,
            repaint_pending: false,
            presentation_frozen: false,
            deferred_local_activation: None,
            terminal_host: super::terminal_host::TerminalHostClient::new(true),
            draw_host_cursor: false,
            animate_host_cursor: false,
            cursor_motion: Default::default(),
            detached_process_children: Vec::new(),
            shell: Some(shell::ClientShellState::new(
                shell::ClientShellConfig::from_config(&crate::config::Config::default()),
            )),
        }
    }

    pub(super) fn request_repaint(&mut self) {
        self.cursor_motion.reset();
        self.repaint_pending = true;
    }

    pub(super) fn request_resize_repaint(&mut self, cols: u16, rows: u16) {
        if let Err(error) = self.request_resize_repaint_to(&mut io::stdout(), cols, rows) {
            tracing::warn!(%error, "failed to hide cursor during resize");
        }
    }

    fn request_resize_repaint_to(
        &mut self,
        writer: &mut impl io::Write,
        cols: u16,
        rows: u16,
    ) -> io::Result<()> {
        let target = self.cursor_motion.finish();
        self.request_repaint();
        if let Some((x, y)) = target {
            // Hide before moving: the terminal may already have shrunk, while
            // the server's replacement frame can arrive much later.
            writer.write_all(b"\x1b[?25l")?;
            if cols > 0 && rows > 0 {
                self.blit_encoder
                    .write_cursor_motion(writer, (x.min(cols - 1), y.min(rows - 1)))?;
            } else {
                writer.flush()?;
            }
        }
        Ok(())
    }

    pub(super) fn freeze_presentation(&mut self) {
        self.finish_cursor_motion();
        self.presentation_frozen = true;
    }

    pub(super) fn finish_cursor_motion(&mut self) {
        if let Err(error) = self.finish_cursor_motion_to(&mut io::stdout()) {
            tracing::warn!(%error, "failed to finish cursor motion");
            self.request_repaint();
        }
    }

    fn cursor_motion_owner(
        &self,
        cursor: Option<&crate::protocol::CursorState>,
    ) -> Option<cursor_motion::Owner> {
        if !self.animate_host_cursor || self.draw_host_cursor || self.presentation_frozen {
            return None;
        }
        self.shell
            .as_ref()?
            .cursor_motion_owner(cursor, self.cursor_motion.owner())
    }

    /// Stop motion as soon as the visible frame loses its foreground owner.
    pub(super) fn reconcile_cursor_motion(&mut self) {
        if self.cursor_motion.deadline().is_none() {
            return;
        }
        let owner = self.cursor_motion_owner(
            self.blit_encoder
                .retained_frame()
                .and_then(|frame| frame.cursor.as_ref()),
        );
        if let Err(error) = self.reconcile_cursor_motion_to(&mut io::stdout(), owner.as_ref()) {
            tracing::warn!(%error, "failed to finish interrupted cursor motion");
            self.request_repaint();
        }
    }

    pub(super) fn tick_cursor_motion(&mut self, now: std::time::Instant) {
        self.reconcile_cursor_motion();
        if let Err(error) = self.advance_cursor_motion_to(&mut io::stdout(), now) {
            tracing::warn!(%error, "failed to present cursor motion");
            self.request_repaint();
        }
    }

    fn finish_cursor_motion_to(&mut self, writer: &mut impl io::Write) -> io::Result<()> {
        if let Some(position) = self.cursor_motion.finish() {
            self.blit_encoder.write_cursor_motion(writer, position)?;
        }
        Ok(())
    }

    fn reconcile_cursor_motion_to(
        &mut self,
        writer: &mut impl io::Write,
        owner: Option<&cursor_motion::Owner>,
    ) -> io::Result<()> {
        if !self.cursor_motion.owns(owner) {
            self.finish_cursor_motion_to(writer)?;
        }
        Ok(())
    }

    fn advance_cursor_motion_to(
        &mut self,
        writer: &mut impl io::Write,
        now: std::time::Instant,
    ) -> io::Result<()> {
        if let Some(position) = self.cursor_motion.advance(now) {
            self.blit_encoder.write_cursor_motion(writer, position)?;
        }
        Ok(())
    }

    pub(super) fn record_host_theme_update(
        &mut self,
        update: &crate::protocol::ClientHostThemeUpdate,
    ) {
        use crate::protocol::ClientHostThemeUpdate;

        match update {
            ClientHostThemeUpdate::DefaultColor { kind, .. } => {
                self.host_theme_updates.retain(|current| {
                    !matches!(
                        current,
                        ClientHostThemeUpdate::DefaultColor {
                            kind: current_kind,
                            ..
                        } if current_kind == kind
                    )
                });
            }
            ClientHostThemeUpdate::PaletteColors(_) => self
                .host_theme_updates
                .retain(|current| !matches!(current, ClientHostThemeUpdate::PaletteColors(_))),
            ClientHostThemeUpdate::Appearance(_) => self
                .host_theme_updates
                .retain(|current| !matches!(current, ClientHostThemeUpdate::Appearance(_))),
        }
        self.host_theme_updates.push(update.clone());
    }

    /// Replay the retained physical-host baseline only after an endpoint owns the committed
    /// presentation. The endpoint transport preserves this order ahead of the resync control.
    pub(super) fn replay_host_theme(
        &self,
        endpoints: &mut endpoint::EndpointRegistry,
        endpoint_id: &endpoint::ClientEndpointId,
    ) {
        for update in &self.host_theme_updates {
            let _ = endpoints.send_to(
                endpoint_id,
                &crate::protocol::ClientMessage::ClientShellHostTheme {
                    update: update.clone(),
                },
            );
        }
    }

    pub(super) fn unfreeze_presentation(&mut self) {
        self.presentation_frozen = false;
        // A resize or metadata event may have happened while frozen. Force a full frame rather
        // than attempting to patch the old source frame.
        self.request_repaint();
    }

    /// Present a composed error/chrome frame while retaining the handoff input freeze. The pane
    /// cells are still the last coherent surface; only client chrome (including the error) moves.
    pub(super) fn present_frozen_chrome(
        &mut self,
        frame_data: impl Into<frame_output::ComposedFrame>,
    ) {
        let frozen = self.presentation_frozen;
        // Chrome can repaint the frozen source, but cannot retire its staged images.
        let deferred_cleanup = frozen.then(|| std::mem::take(&mut self.pending_native_cleanup));
        self.presentation_frozen = false;
        self.present_frame(frame_data);
        self.presentation_frozen = frozen;
        if let Some(cleanup) = deferred_cleanup {
            self.pending_native_cleanup = cleanup;
        }
    }

    #[cfg(unix)]
    pub(super) fn queue_native_image_cleanup(&mut self, image_id: u32) {
        crate::kitty_graphics::encode_delete_image(&mut self.pending_native_cleanup, image_id);
    }

    /// Retirement is lifecycle bookkeeping, not a presentation effect. The caller has
    /// already checked the endpoint generation, even for inactive/frozen owners.
    #[cfg(unix)]
    pub(super) fn receive_graphics_retirement(
        &mut self,
        endpoint_id: &endpoint::ClientEndpointId,
        generation: u64,
        transfer_id: u64,
        image_id: u32,
        owner_active: bool,
    ) {
        if transfer_id & crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT != 0 {
            self.disabled_native_graphics
                .insert(endpoint_id.clone(), generation);
        }
        self.record_retired_direct_graphics(endpoint_id.clone(), generation, transfer_id, image_id);
        let upload_pending = self
            .pending_surface_graphics
            .remove(&(endpoint_id.clone(), generation, transfer_id, image_id))
            .is_some();
        // Retirement cleanup is terminal-owned. A native retirement owns the
        // ID only while its exact upload is pending: collision rejection and a
        // late post-ACK retirement must not delete the currently visible bank.
        // API/non-native retirement retains its prior ownership behavior.
        let owns_image = self.queue_retired_graphics_cleanup(
            transfer_id,
            image_id,
            upload_pending,
            owner_active,
        );
        let frame = if owns_image && owner_active {
            let frozen = self.presentation_frozen;
            let size = self.reported_size;
            self.shell.as_mut().and_then(|shell| {
                shell.retire_direct_graphics_image(image_id);
                (!frozen).then(|| shell.compose(size.0, size.1)).flatten()
            })
        } else {
            None
        };
        // A retirement repaint is a normal synchronized frame. In particular,
        // do not extract its graphics into a graphics-only swap.
        if let Some(frame) = frame {
            self.present_frame(frame);
        }
        if let Ok(mut matcher) = self.direct_graphics_response.lock() {
            matcher.retire(transfer_id);
        }
    }

    /// Returns whether a retirement owns an image that may be removed from the terminal/cache.
    /// Native rejections can retire a proposed colliding ID without ever uploading it; only an
    /// exact still-pending native upload gives that retirement ownership of the image.
    #[cfg(unix)]
    pub(super) fn queue_retired_graphics_cleanup(
        &mut self,
        transfer_id: u64,
        image_id: u32,
        upload_pending: bool,
        owner_active: bool,
    ) -> bool {
        let native = transfer_id & crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT != 0;
        if native && !upload_pending {
            return false;
        }
        if native || !owner_active {
            self.queue_native_image_cleanup(image_id);
        }
        true
    }

    #[cfg(unix)]
    pub(super) fn flush_native_cleanup(
        &mut self,
        writer: &mut impl std::io::Write,
    ) -> io::Result<()> {
        if self.presentation_frozen || self.pending_native_cleanup.is_empty() {
            return Ok(());
        }
        writer.write_all(&self.pending_native_cleanup)?;
        writer.flush()?;
        self.pending_native_cleanup.clear();
        Ok(())
    }

    pub(super) fn present_graphics(&mut self, graphics: &[u8]) {
        if self.presentation_frozen || graphics.is_empty() || !self.kitty_graphics_enabled {
            return;
        }
        let mut stdout = io::stdout();
        let _ = write_encoded_frame_with_graphics(&mut stdout, &[], graphics);
        let _ = stdout.flush();
    }

    pub(super) fn present_surface_patch(
        &mut self,
        patch: shell::ClientComposedSurfacePatch,
    ) -> io::Result<bool> {
        let owner = self.cursor_motion_owner(patch.cursor.as_ref());
        self.present_surface_patch_to(&mut io::stdout(), patch, owner, std::time::Instant::now())
    }

    fn present_surface_patch_to(
        &mut self,
        writer: &mut impl io::Write,
        patch: shell::ClientComposedSurfacePatch,
        owner: Option<cursor_motion::Owner>,
        now: std::time::Instant,
    ) -> io::Result<bool> {
        if self.presentation_frozen
            || self.repaint_pending
            || (self.kitty_graphics_enabled && !self.pending_native_cleanup.is_empty())
        {
            crate::render_prof::event("client_surface_patch.fallback.repaint");
            return Ok(false);
        }
        let rows = if self.draw_host_cursor {
            let Some(rows) = self
                .blit_encoder
                .patch_rows_with_drawn_cursor(&patch.rows, patch.cursor.as_ref())
            else {
                crate::render_prof::event("client_surface_patch.fallback.drawn_cursor");
                return Ok(false);
            };
            rows
        } else {
            patch.rows
        };
        let motion_enabled = owner.is_some();
        let interrupted = self.cursor_motion.deadline().is_some();
        let displayed_cursor = self
            .cursor_motion
            .present(owner, patch.cursor.as_ref(), false, now);
        let encode_started = crate::render_prof::timer();
        let encoded = if motion_enabled || (interrupted && !self.draw_host_cursor) {
            self.blit_encoder
                .encode_patch_with_motion(&rows, displayed_cursor)
        } else {
            self.blit_encoder
                .encode_patch(&rows, displayed_cursor, self.draw_host_cursor)
        };
        let Some(encoded) = encoded else {
            self.cursor_motion.reset();
            crate::render_prof::event("client_surface_patch.fallback.encode");
            return Ok(false);
        };
        crate::render_prof::duration_since("client_surface_patch.encode", encode_started);
        let write_started = crate::render_prof::timer();
        let written = if encoded.bytes.is_empty() {
            Ok(())
        } else {
            writer
                .write_all(&encoded.bytes)
                .and_then(|()| writer.flush())
        };
        if let Err(error) = written {
            self.cursor_motion.reset();
            return Err(error);
        }
        crate::render_prof::duration_since("client_surface_patch.write", write_started);
        let committed = self.blit_encoder.commit_patch(&rows, patch.cursor, encoded);
        if !committed {
            self.cursor_motion.reset();
        }
        crate::render_prof::event(if committed {
            "client_surface_patch.success"
        } else {
            "client_surface_patch.fallback.commit"
        });
        Ok(committed)
    }

    #[cfg(unix)]
    fn retire_pending_endpoint_graphics(
        &mut self,
        endpoint_id: &endpoint::ClientEndpointId,
        generation: Option<u64>,
    ) {
        let retired = self
            .pending_surface_graphics
            .keys()
            .filter(|(owner, pending_generation, _, _)| {
                owner == endpoint_id
                    && generation.is_none_or(|generation| *pending_generation == generation)
            })
            .cloned()
            .collect::<Vec<_>>();
        let mut transfer_ids = Vec::with_capacity(retired.len());
        for key in retired {
            let (_, _, transfer_id, image_id) = &key;
            if transfer_id & crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT != 0 {
                self.queue_native_image_cleanup(*image_id);
            }
            transfer_ids.push(*transfer_id);
            self.pending_surface_graphics.remove(&key);
        }
        if let Ok(mut matcher) = self.direct_graphics_response.lock() {
            for transfer_id in transfer_ids {
                matcher.retire(transfer_id);
            }
        }
    }

    #[cfg(unix)]
    pub(super) fn record_retired_direct_graphics(
        &mut self,
        endpoint_id: endpoint::ClientEndpointId,
        generation: u64,
        transfer_id: u64,
        image_id: u32,
    ) {
        let retired = self
            .retired_direct_graphics
            .entry(endpoint_id)
            .or_insert_with(|| RetiredDirectGraphics::new(generation));
        if retired.generation != generation {
            *retired = RetiredDirectGraphics::new(generation);
        }
        if retired.saturated || retired.transfers.contains(&(transfer_id, image_id)) {
            return;
        }
        if retired.transfers.len() == MAX_RETIRED_DIRECT_GRAPHICS {
            // Never evict an older tombstone: a delayed file for an evicted tuple could otherwise
            // overwrite a visible image. Reject every unrecognized file until generation reset.
            retired.saturated = true;
            return;
        }
        retired.transfers.push((transfer_id, image_id));
    }

    #[cfg(unix)]
    pub(super) fn match_retired_direct_graphics(
        &mut self,
        endpoint_id: &endpoint::ClientEndpointId,
        generation: u64,
        transfer_id: u64,
        image_id: u32,
    ) -> RetiredDirectGraphicsMatch {
        let Some(retired) = self.retired_direct_graphics.get_mut(endpoint_id) else {
            return RetiredDirectGraphicsMatch::None;
        };
        if retired.generation != generation {
            return RetiredDirectGraphicsMatch::None;
        }
        if let Some(index) = retired
            .transfers
            .iter()
            .position(|transfer| *transfer == (transfer_id, image_id))
        {
            retired.transfers.swap_remove(index);
            if retired.transfers.is_empty() && !retired.saturated {
                self.retired_direct_graphics.remove(endpoint_id);
            }
            return RetiredDirectGraphicsMatch::Exact;
        }
        if retired.saturated {
            RetiredDirectGraphicsMatch::Saturated
        } else {
            RetiredDirectGraphicsMatch::None
        }
    }

    /// Forget graphics guards only for the connection generation which actually disconnected.
    /// A delayed disconnect from an older generation must not clear its replacement's guards.
    #[cfg(unix)]
    pub(super) fn retire_endpoint_graphics(
        &mut self,
        endpoint_id: &endpoint::ClientEndpointId,
        generation: u64,
    ) {
        self.retire_pending_endpoint_graphics(endpoint_id, Some(generation));
        if self.disabled_native_graphics.get(endpoint_id) == Some(&generation) {
            self.disabled_native_graphics.remove(endpoint_id);
        }
        if self
            .retired_direct_graphics
            .get(endpoint_id)
            .is_some_and(|retired| retired.generation == generation)
        {
            self.retired_direct_graphics.remove(endpoint_id);
        }
    }

    /// Reset bounded per-endpoint state when a replacement connection becomes authoritative.
    #[cfg(unix)]
    pub(super) fn start_endpoint_graphics_generation(
        &mut self,
        endpoint_id: &endpoint::ClientEndpointId,
        generation: u64,
    ) {
        self.retire_pending_endpoint_graphics(endpoint_id, None);
        if self.disabled_native_graphics.get(endpoint_id) != Some(&generation) {
            self.disabled_native_graphics.remove(endpoint_id);
        }
        if self
            .retired_direct_graphics
            .get(endpoint_id)
            .is_some_and(|retired| retired.generation != generation)
        {
            self.retired_direct_graphics.remove(endpoint_id);
        }
    }

    #[cfg(unix)]
    pub(super) fn forget_endpoint_graphics(&mut self, endpoint_id: &endpoint::ClientEndpointId) {
        self.retire_pending_endpoint_graphics(endpoint_id, None);
        self.disabled_native_graphics.remove(endpoint_id);
        self.retired_direct_graphics.remove(endpoint_id);
    }

    pub(super) fn present_frame(&mut self, frame_data: impl Into<frame_output::ComposedFrame>) {
        let _ = self.try_present_frame(frame_data);
    }

    fn write_composed_output(
        &mut self,
        writer: &mut impl io::Write,
        encoded: &[u8],
        mut graphics: crate::kitty_graphics::GraphicsOutput,
    ) -> io::Result<()> {
        if self.kitty_graphics_enabled {
            if !self.pending_native_cleanup.is_empty() {
                graphics.operations.insert(
                    0,
                    crate::kitty_graphics::GraphicsOperation::Bytes(
                        self.pending_native_cleanup.clone(),
                    ),
                );
            }
            frame_output::write_composed_frame(
                writer.by_ref(),
                encoded,
                &graphics,
                &mut self.image_files,
            )?;
        } else {
            writer.write_all(encoded)?;
        }
        writer.flush()?;
        if self.kitty_graphics_enabled {
            self.pending_native_cleanup.clear();
        }
        Ok(())
    }

    /// Presents and commits a frame only after all terminal output has been written successfully.
    /// Callers which acknowledge presentation-sensitive work use the return value rather than
    /// treating composition as presentation.
    pub(super) fn try_present_frame(
        &mut self,
        frame_data: impl Into<frame_output::ComposedFrame>,
    ) -> bool {
        self.try_present_frame_to(&mut io::stdout(), frame_data)
    }

    pub(super) fn try_present_frame_to(
        &mut self,
        writer: &mut impl io::Write,
        frame_data: impl Into<frame_output::ComposedFrame>,
    ) -> bool {
        let frame_data = frame_data.into();
        let owner = self.cursor_motion_owner(frame_data.frame.cursor.as_ref());
        self.try_present_frame_with_owner_to(writer, frame_data, owner, std::time::Instant::now())
    }

    fn try_present_frame_with_owner_to(
        &mut self,
        writer: &mut impl io::Write,
        frame_data: frame_output::ComposedFrame,
        owner: Option<cursor_motion::Owner>,
        now: std::time::Instant,
    ) -> bool {
        if self.presentation_frozen {
            return false;
        }
        let frame_output::ComposedFrame {
            frame: mut frame_data,
            graphics,
        } = frame_data;
        // With capture enabled, host OSC 8 can intercept Ctrl-click before plugins.
        // Keep semantic links internally and restore native links when capture is off.
        if self.shell_mouse_capture_preference {
            frame_data.hyperlinks.clear();
        }
        let mut frame_data = if self.draw_host_cursor {
            render_ansi::frame_with_drawn_cursor(frame_data)
        } else {
            frame_data
        };
        let redraw = self.repaint_pending
            || (self.kitty_graphics_enabled
                && (!graphics.is_empty() || !self.pending_native_cleanup.is_empty()))
            || self.blit_encoder.retained_frame().is_none_or(|previous| {
                previous.width != frame_data.width || previous.height != frame_data.height
            });
        let displayed_cursor =
            self.cursor_motion
                .present(owner, frame_data.cursor.as_ref(), redraw, now);
        let logical_cursor = std::mem::replace(&mut frame_data.cursor, displayed_cursor);
        let encoded = if self.draw_host_cursor {
            self.blit_encoder
                .encode_with_suppressed_visible_cursor(&frame_data, self.repaint_pending)
        } else {
            self.blit_encoder.encode(&frame_data, self.repaint_pending)
        };
        frame_data.cursor = logical_cursor;
        if let Err(error) = self.write_composed_output(writer, &encoded.bytes, graphics) {
            tracing::warn!(%error, "failed to present client frame");
            self.cursor_motion.reset();
            self.repaint_pending = true;
            return false;
        }
        self.blit_encoder.commit(frame_data, encoded);
        self.repaint_pending = false;
        true
    }
}

#[cfg(test)]
mod cursor_motion_tests {
    use super::*;
    use ratatui::{buffer::Buffer, layout::Rect};
    use std::time::{Duration, Instant};

    fn owner(pane: &str, bounds: Rect) -> cursor_motion::Owner {
        cursor_motion::Owner {
            endpoint: endpoint::ClientEndpointId::Local,
            boot_id: "boot".into(),
            generation: Some(1),
            pane_id: pane.into(),
            pane_index: 0,
            bounds,
        }
    }

    fn cursor(x: u16) -> crate::protocol::CursorState {
        crate::protocol::CursorState {
            x,
            y: 2,
            visible: true,
            shape: 5,
        }
    }

    fn frame(cursor: Option<crate::protocol::CursorState>) -> crate::protocol::FrameData {
        crate::protocol::FrameData::from_ratatui_buffer(
            &Buffer::empty(Rect::new(0, 0, 40, 6)),
            cursor,
        )
    }

    fn show_frame(
        state: &mut ClientState,
        output: &mut Vec<u8>,
        cursor: Option<crate::protocol::CursorState>,
        owner: Option<cursor_motion::Owner>,
        now: Instant,
    ) {
        assert!(state.try_present_frame_with_owner_to(output, frame(cursor).into(), owner, now));
    }

    fn show_patch(
        state: &mut ClientState,
        output: &mut Vec<u8>,
        cursor: Option<crate::protocol::CursorState>,
        owner: Option<cursor_motion::Owner>,
        now: Instant,
    ) {
        assert!(state
            .present_surface_patch_to(
                output,
                shell::ClientComposedSurfacePatch {
                    rows: Vec::new(),
                    cursor,
                },
                owner,
                now,
            )
            .unwrap());
    }

    fn assert_hidden_anchor(output: &[u8], position: &str) {
        let encoded = String::from_utf8_lossy(output);
        let after_position = encoded.rsplit_once(position).expect("cursor anchor").1;
        let before_hide = after_position
            .split_once("\x1b[?25l")
            .expect("hidden cursor")
            .0;
        assert!(!before_hide.contains("\x1b[?25h"));
    }

    #[test]
    fn real_composed_pane_selects_motion_and_focus_loss_revokes_it() {
        use crate::protocol::{
            ClientShellSnapshot, PaneSurfaceFrame, PaneSurfacePane, SurfaceRect,
        };

        let snapshot = ClientShellSnapshot {
            boot_id: "boot".into(),
            revision: 1,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: String::new(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: None,
            focused_tab_id: None,
            focused_pane_id: Some("pane".into()),
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: Vec::new(),
            tabs: Vec::new(),
            panes: Vec::new(),
            agents: Vec::new(),
            commands: Vec::new(),
        };
        let bounds = SurfaceRect {
            x: 0,
            y: 0,
            width: 40,
            height: 6,
        };
        let mut surface = PaneSurfaceFrame {
            boot_id: "boot".into(),
            projection_revision: 1,
            surface_revision: 1,
            frame: frame(Some(cursor(2))),
            panes: vec![PaneSurfacePane {
                pane_id: "pane".into(),
                content_revision: 1,
                rect: bounds,
                inner_rect: bounds,
                scrollbar_rect: None,
                scroll: None,
                focused: true,
                mouse_reporting: false,
                sgr_pixel_mouse: false,
                alternate_screen_active: false,
                pixel_width: 0,
                pixel_height: 0,
            }],
            splits: Vec::new(),
            popup: None,
            graphics: Default::default(),
        };
        let mut state = ClientState::test_new();
        state.animate_host_cursor = true;
        let first = {
            let shell = state.shell.as_mut().unwrap();
            shell.set_snapshot(Box::new(snapshot));
            shell.set_pane_surface(surface.clone());
            shell.compose(100, 30).unwrap()
        };
        let initial = first.frame.cursor.clone().expect("foreground cursor");
        let mut output = Vec::new();
        assert!(state.try_present_frame_to(&mut output, first));
        surface.surface_revision = 2;
        surface.frame.cursor = Some(cursor(14));
        let second = {
            let shell = state.shell.as_mut().unwrap();
            shell.set_pane_surface(surface);
            shell.compose(100, 30).unwrap()
        };
        let target = second.frame.cursor.clone().expect("foreground cursor");
        output.clear();
        assert!(state.try_present_frame_to(&mut output, second));
        let middle_x = initial.x + (target.x - initial.x) / 3;
        assert!(String::from_utf8_lossy(&output).contains(&format!(
            "\x1b[{};{}H",
            target.y + 1,
            middle_x + 1
        )));
        assert_eq!(
            state.blit_encoder.retained_frame().unwrap().cursor,
            Some(target.clone())
        );
        assert!(state.cursor_motion.deadline().is_some());

        state
            .shell
            .as_mut()
            .unwrap()
            .handle_raw_events(vec![crate::raw_input::RawInputEvent::OuterFocusLost]);
        assert!(state.cursor_motion_owner(Some(&target)).is_none());
        output.clear();
        state.reconcile_cursor_motion_to(&mut output, None).unwrap();
        assert_eq!(
            output,
            format!("\x1b[{};{}H", target.y + 1, target.x + 1).as_bytes()
        );
        assert_eq!(state.cursor_motion.deadline(), None);

        state
            .shell
            .as_mut()
            .unwrap()
            .handle_raw_events(vec![crate::raw_input::RawInputEvent::OuterFocusGained]);
        let patch_time = Instant::now();
        let apply_patch = |state: &mut ClientState,
                           output: &mut Vec<u8>,
                           base: u64,
                           cursor: Option<crate::protocol::CursorState>| {
            let expects_owner = cursor.is_some();
            let outcome = state.shell.as_mut().unwrap().apply_pane_surface_patch(
                crate::protocol::PaneSurfacePatch {
                    boot_id: "boot".into(),
                    projection_revision: 1,
                    base_surface_revision: base,
                    surface_revision: base + 1,
                    rows: Vec::new(),
                    panes: Vec::new(),
                    cursor,
                },
            );
            let shell::ClientPaneSurfacePatchOutcome::Applied(Some(patch)) = outcome else {
                panic!("expected a retained shell patch");
            };
            let owner = state.cursor_motion_owner(patch.cursor.as_ref());
            assert_eq!(owner.is_some(), expects_owner);
            assert!(state
                .present_surface_patch_to(output, patch, owner, patch_time)
                .unwrap());
        };
        output.clear();
        apply_patch(&mut state, &mut output, 2, Some(cursor(2)));
        output.clear();
        apply_patch(&mut state, &mut output, 3, Some(cursor(14)));
        assert_eq!(
            output,
            format!("\x1b[{};{}H", target.y + 1, middle_x + 1).as_bytes()
        );
        assert!(state.cursor_motion.deadline().is_some());
        output.clear();
        apply_patch(&mut state, &mut output, 4, None);
        assert_hidden_anchor(&output, &format!("\x1b[{};{}H", target.y + 1, target.x + 1));
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn full_frame_emits_intermediate_cursor_but_retains_logical_target() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        output.clear();
        show_frame(&mut state, &mut output, Some(cursor(14)), Some(owner), now);
        let bytes = String::from_utf8(output).unwrap();
        assert!(bytes.contains("\x1b[3;7H"));
        assert!(!bytes.contains("\x1b[3;15H"));
        #[cfg(not(windows))]
        assert!(bytes.ends_with("\x1b[3;7H\x1b[?25h"));
        assert_eq!(
            state.blit_encoder.retained_frame().unwrap().cursor,
            Some(cursor(14))
        );
        assert_eq!(
            state.cursor_motion.deadline(),
            Some(now + Duration::from_millis(20))
        );
    }

    #[test]
    fn missing_cursor_after_motion_parks_at_logical_target_for_frame_and_patch() {
        for patch in [false, true] {
            let now = Instant::now();
            let owner = owner("one", Rect::new(0, 0, 20, 6));
            let mut state = ClientState::test_new();
            let mut output = Vec::new();
            show_frame(
                &mut state,
                &mut output,
                Some(cursor(2)),
                Some(owner.clone()),
                now,
            );
            output.clear();
            show_patch(&mut state, &mut output, Some(cursor(14)), Some(owner), now);
            assert_eq!(output, b"\x1b[3;7H");

            output.clear();
            if patch {
                show_patch(&mut state, &mut output, None, None, now);
            } else {
                show_frame(&mut state, &mut output, None, None, now);
            }
            let encoded = String::from_utf8_lossy(&output);
            assert_hidden_anchor(&output, "\x1b[3;15H");
            assert!(!encoded.contains("\x1b[3;7H"));
            assert_eq!(state.cursor_motion.deadline(), None);
            assert_eq!(state.blit_encoder.retained_frame().unwrap().cursor, None);

            // The committed fallback must survive subsequent no-cursor frames.
            output.clear();
            show_frame(&mut state, &mut output, None, None, now);
            assert_hidden_anchor(&output, "\x1b[3;15H");
        }
    }

    #[test]
    fn explicit_hidden_cursor_position_remains_the_ime_anchor() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        show_patch(&mut state, &mut output, Some(cursor(14)), Some(owner), now);
        let mut hidden = cursor(4);
        hidden.visible = false;
        output.clear();
        show_patch(&mut state, &mut output, Some(hidden), None, now);
        assert_hidden_anchor(&output, "\x1b[3;5H");
        assert_eq!(state.cursor_motion.deadline(), None);
        output.clear();
        show_frame(&mut state, &mut output, None, None, now);
        assert_hidden_anchor(&output, "\x1b[3;15H");
    }

    #[test]
    fn resize_hides_and_clamps_cursor_while_waiting_for_a_new_frame() {
        let now = Instant::now();
        let pane_owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(pane_owner.clone()),
            now,
        );
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(14)),
            Some(pane_owner),
            now,
        );
        output.clear();

        state.request_resize_repaint_to(&mut output, 8, 2).unwrap();
        assert_eq!(output, b"\x1b[?25l\x1b[2;8H");
        assert!(state.repaint_pending);
        assert_eq!(state.cursor_motion.deadline(), None);
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(100))
            .unwrap();
        assert!(
            output.is_empty(),
            "the cursor remains hidden while the new frame is pending"
        );

        let resized = crate::protocol::FrameData::from_ratatui_buffer(
            &Buffer::empty(Rect::new(0, 0, 8, 2)),
            None,
        );
        assert!(state.try_present_frame_with_owner_to(&mut output, resized.into(), None, now));
        assert_hidden_anchor(&output, "\x1b[2;8H");
        assert_eq!(state.cursor_motion.deadline(), None);

        let resized_cursor = crate::protocol::CursorState {
            x: 3,
            y: 1,
            visible: true,
            shape: 5,
        };
        let visible = crate::protocol::FrameData::from_ratatui_buffer(
            &Buffer::empty(Rect::new(0, 0, 8, 2)),
            Some(resized_cursor),
        );
        output.clear();
        assert!(state.try_present_frame_with_owner_to(&mut output, visible.into(), None, now));
        let encoded = String::from_utf8_lossy(&output);
        assert!(encoded
            .rsplit_once("\x1b[2;4H")
            .unwrap()
            .1
            .contains("\x1b[?25h"));

        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        show_patch(&mut state, &mut output, Some(cursor(14)), Some(owner), now);
        output.clear();
        state.request_resize_repaint_to(&mut output, 0, 0).unwrap();
        assert_eq!(output, b"\x1b[?25l");
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn patch_motion_writes_visible_steps_and_exact_final_position() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        output.clear();
        show_patch(&mut state, &mut output, Some(cursor(14)), Some(owner), now);
        assert_eq!(output, b"\x1b[3;7H");
        assert_eq!(
            state.blit_encoder.retained_frame().unwrap().cursor,
            Some(cursor(14))
        );
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(20))
            .unwrap();
        assert_eq!(output, b"\x1b[3;11H");
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(40))
            .unwrap();
        assert_eq!(output, b"\x1b[3;15H");
        assert_eq!(state.cursor_motion.deadline(), None);
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(100))
            .unwrap();
        assert!(output.is_empty());
    }

    #[test]
    fn two_cell_diagonal_has_an_emitted_intermediate_step() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        let mut target = cursor(4);
        target.y = 4;
        output.clear();
        show_patch(&mut state, &mut output, Some(target), Some(owner), now);
        assert_eq!(output, b"\x1b[4;4H");
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(20))
            .unwrap();
        assert!(output.is_empty());
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(40))
            .unwrap();
        assert_eq!(output, b"\x1b[5;5H");
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn patch_with_cells_retains_logical_cursor_and_content() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        let mut cell = frame(None).cells[0].clone();
        cell.symbol = "A".into();
        output.clear();
        assert!(state
            .present_surface_patch_to(
                &mut output,
                shell::ClientComposedSurfacePatch {
                    rows: vec![crate::protocol::PaneSurfacePatchRow {
                        x: 0,
                        y: 0,
                        cells: vec![cell],
                    }],
                    cursor: Some(cursor(14)),
                },
                Some(owner),
                now,
            )
            .unwrap());
        let bytes = String::from_utf8_lossy(&output);
        assert!(bytes.contains('A'));
        assert!(bytes.contains("\x1b[3;7H"));
        let retained = state.blit_encoder.retained_frame().unwrap();
        assert_eq!(retained.cells[0].symbol, "A");
        assert_eq!(retained.cursor, Some(cursor(14)));
    }

    #[test]
    fn latest_target_replaces_motion_and_single_step_typing_is_immediate() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        output.clear();
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(14)),
            Some(owner.clone()),
            now,
        );
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(20))
            .unwrap();
        output.clear();
        let changed = now + Duration::from_millis(21);
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(5)),
            Some(owner.clone()),
            changed,
        );
        assert_eq!(output, b"\x1b[3;9H");
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, changed + Duration::from_millis(40))
            .unwrap();
        assert_eq!(output, b"\x1b[3;6H");
        assert_eq!(state.cursor_motion.deadline(), None);

        show_patch(
            &mut state,
            &mut output,
            Some(cursor(14)),
            Some(owner.clone()),
            changed,
        );
        output.clear();
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(15)),
            Some(owner),
            changed,
        );
        assert_eq!(output, b"\x1b[3;16H");
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn shape_change_cancels_motion_and_keeps_native_shape() {
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(14)),
            Some(owner.clone()),
            now,
        );
        let mut new_shape = cursor(14);
        new_shape.shape = 3;
        output.clear();
        show_patch(
            &mut state,
            &mut output,
            Some(new_shape.clone()),
            Some(owner),
            now,
        );
        assert_eq!(output, b"\x1b[3;15H\x1b[3 q");
        assert_eq!(
            state.blit_encoder.retained_frame().unwrap().cursor,
            Some(new_shape)
        );
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn endpoint_change_does_not_animate_between_identical_pane_ids() {
        let now = Instant::now();
        let local = owner("one", Rect::new(0, 0, 20, 6));
        let mut remote = local.clone();
        remote.endpoint = endpoint::ClientEndpointId::Ssh(
            endpoint::ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        );
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(&mut state, &mut output, Some(cursor(2)), Some(local), now);
        output.clear();
        show_patch(&mut state, &mut output, Some(cursor(14)), Some(remote), now);
        assert_eq!(output, b"\x1b[3;15H");
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn focus_loss_pane_change_hide_and_repaint_interrupt_motion() {
        let now = Instant::now();
        let first = owner("one", Rect::new(0, 0, 20, 6));
        let second = owner("two", Rect::new(20, 0, 20, 6));
        let mut state = ClientState::test_new();
        let mut output = Vec::new();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(2)),
            Some(first.clone()),
            now,
        );
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(14)),
            Some(first.clone()),
            now,
        );
        output.clear();
        state.reconcile_cursor_motion_to(&mut output, None).unwrap();
        assert_eq!(output, b"\x1b[3;15H");
        assert_eq!(state.cursor_motion.deadline(), None);

        output.clear();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(25)),
            Some(second.clone()),
            now,
        );
        assert!(String::from_utf8_lossy(&output).contains("\x1b[3;26H"));
        assert_eq!(state.cursor_motion.deadline(), None);
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(35)),
            Some(second.clone()),
            now,
        );
        output.clear();
        // A metadata-only patch after an overlay/focus interruption must still
        // move the physical cursor off its intermediate position.
        show_patch(&mut state, &mut output, Some(cursor(35)), None, now);
        assert_eq!(output, b"\x1b[3;36H");
        assert_eq!(state.cursor_motion.deadline(), None);
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(25)),
            Some(second.clone()),
            now,
        );
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(35)),
            Some(second.clone()),
            now,
        );
        output.clear();
        show_patch(&mut state, &mut output, None, None, now);
        assert!(String::from_utf8_lossy(&output).contains("\x1b[?25l"));
        assert_eq!(state.cursor_motion.deadline(), None);
        output.clear();
        state
            .advance_cursor_motion_to(&mut output, now + Duration::from_millis(50))
            .unwrap();
        assert!(output.is_empty());

        show_frame(
            &mut state,
            &mut output,
            Some(cursor(25)),
            Some(second.clone()),
            now,
        );
        show_patch(
            &mut state,
            &mut output,
            Some(cursor(35)),
            Some(second.clone()),
            now,
        );
        state.request_repaint();
        output.clear();
        show_frame(
            &mut state,
            &mut output,
            Some(cursor(35)),
            Some(second.clone()),
            now,
        );
        assert!(String::from_utf8_lossy(&output).contains("\x1b[3;36H"));
        assert_eq!(state.cursor_motion.deadline(), None);

        show_patch(
            &mut state,
            &mut output,
            Some(cursor(25)),
            Some(second.clone()),
            now,
        );
        let resized = crate::protocol::FrameData::from_ratatui_buffer(
            &Buffer::empty(Rect::new(0, 0, 39, 6)),
            Some(cursor(25)),
        );
        output.clear();
        assert!(state.try_present_frame_with_owner_to(
            &mut output,
            resized.into(),
            Some(second),
            now,
        ));
        assert!(String::from_utf8_lossy(&output).contains("\x1b[3;26H"));
        assert_eq!(state.cursor_motion.deadline(), None);
    }

    #[test]
    fn output_failure_does_not_commit_the_target_or_leave_a_timer() {
        struct Broken;
        impl io::Write for Broken {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                Err(io::Error::other("broken terminal"))
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        let now = Instant::now();
        let owner = owner("one", Rect::new(0, 0, 20, 6));
        let mut state = ClientState::test_new();
        show_frame(
            &mut state,
            &mut Vec::new(),
            Some(cursor(2)),
            Some(owner.clone()),
            now,
        );
        let result = state.present_surface_patch_to(
            &mut Broken,
            shell::ClientComposedSurfacePatch {
                rows: Vec::new(),
                cursor: Some(cursor(14)),
            },
            Some(owner),
            now,
        );
        assert!(result.is_err());
        assert_eq!(
            state.blit_encoder.retained_frame().unwrap().cursor,
            Some(cursor(2))
        );
        assert_eq!(state.cursor_motion.deadline(), None);
    }
}

#[cfg(all(test, unix))]
mod native_cleanup_tests {
    use super::*;

    #[test]
    fn retired_graphics_tombstones_survive_handoff_and_only_exact_files_consume_them() {
        let mut state = ClientState::test_new();
        let endpoint = endpoint::ClientEndpointId::Local;
        state.record_retired_direct_graphics(endpoint.clone(), 7, 11, 1234);
        state.record_retired_direct_graphics(endpoint.clone(), 7, 12, 5678);
        state.disabled_native_graphics.insert(endpoint.clone(), 7);

        // Switching away and back does not reset guards, and an unrelated queued file cannot
        // consume either of two sequential API retirement tombstones.
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, 13, 9999),
            RetiredDirectGraphicsMatch::None
        );
        assert_eq!(
            state
                .retired_direct_graphics
                .get(&endpoint)
                .unwrap()
                .transfers
                .len(),
            2
        );
        assert_eq!(state.disabled_native_graphics.get(&endpoint), Some(&7));
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, 11, 1234),
            RetiredDirectGraphicsMatch::Exact
        );
        assert!(state
            .retired_direct_graphics
            .get(&endpoint)
            .unwrap()
            .transfers
            .contains(&(12, 5678)));
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, 12, 5678),
            RetiredDirectGraphicsMatch::Exact
        );
        assert!(!state.retired_direct_graphics.contains_key(&endpoint));
    }

    #[test]
    fn replacement_generation_resets_bounded_graphics_guards() {
        let mut state = ClientState::test_new();
        let endpoint = endpoint::ClientEndpointId::Local;
        let native = crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT | 11;
        state.record_retired_direct_graphics(endpoint.clone(), 7, native, 1234);
        state.disabled_native_graphics.insert(endpoint.clone(), 7);

        state.start_endpoint_graphics_generation(&endpoint, 8);

        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, native, 1234),
            RetiredDirectGraphicsMatch::None
        );
        assert!(!state.disabled_native_graphics.contains_key(&endpoint));
    }

    #[test]
    fn retired_graphics_tombstone_overflow_fails_closed_until_generation_reset() {
        let mut state = ClientState::test_new();
        let endpoint = endpoint::ClientEndpointId::Local;
        for transfer_id in 0..=MAX_RETIRED_DIRECT_GRAPHICS as u64 {
            state.record_retired_direct_graphics(
                endpoint.clone(),
                7,
                transfer_id,
                transfer_id as u32,
            );
        }
        let retired = state.retired_direct_graphics.get(&endpoint).unwrap();
        assert_eq!(retired.transfers.len(), MAX_RETIRED_DIRECT_GRAPHICS);
        assert!(retired.saturated);
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, 1, 1),
            RetiredDirectGraphicsMatch::Exact
        );
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 7, 10_000, 10_000),
            RetiredDirectGraphicsMatch::Saturated
        );
        assert!(
            state
                .retired_direct_graphics
                .get(&endpoint)
                .unwrap()
                .saturated
        );

        state.start_endpoint_graphics_generation(&endpoint, 8);
        assert!(!state.retired_direct_graphics.contains_key(&endpoint));
        state.record_retired_direct_graphics(endpoint.clone(), 8, 1, 2);
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 8, 9, 9),
            RetiredDirectGraphicsMatch::None
        );
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 8, 1, 2),
            RetiredDirectGraphicsMatch::Exact
        );
    }

    #[test]
    fn pending_none_native_retirement_does_not_touch_cleanup_or_shell_cache() {
        let mut state = ClientState::test_new();
        state.pending_native_cleanup.extend_from_slice(b"existing");
        let transfer = crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT | 7;

        assert!(!state.queue_retired_graphics_cleanup(transfer, 1234, false, true));
        assert_eq!(state.pending_native_cleanup, b"existing");
        assert!(state
            .shell
            .as_mut()
            .expect("test shell")
            .take_pending_graphics_cleanup()
            .is_empty());
    }

    #[test]
    fn queued_cleanup_is_synchronized_and_respects_graphics_capability() {
        let mut state = ClientState::test_new();
        state.kitty_graphics_enabled = true;
        state.queue_native_image_cleanup(42);
        let encoded = b"\x1b[?2026htext\x1b[?2026l";
        let mut output = Vec::new();
        state
            .write_composed_output(&mut output, encoded, Default::default())
            .unwrap();
        let text = String::from_utf8(output).unwrap();
        assert!(text.find("\x1b[?2026h").unwrap() < text.find("a=d,d=I,i=42").unwrap());
        assert!(text.find("a=d,d=I,i=42").unwrap() < text.find("\x1b[?2026l").unwrap());
        assert!(state.pending_native_cleanup.is_empty());
        state.kitty_graphics_enabled = false;
        state.queue_native_image_cleanup(43);
        let mut output = Vec::new();
        state
            .write_composed_output(&mut output, encoded, Default::default())
            .unwrap();
        assert_eq!(output, encoded);
        assert!(!state.pending_native_cleanup.is_empty());
        state.kitty_graphics_enabled = true;
        let mut no_capacity = &mut [][..];
        assert!(state
            .write_composed_output(&mut no_capacity, encoded, Default::default())
            .is_err());
        assert!(!state.pending_native_cleanup.is_empty());
    }

    #[test]
    fn active_api_retirement_leaves_cleanup_to_composition() {
        let mut state = ClientState::test_new();
        assert!(state.queue_retired_graphics_cleanup(7, 1234, true, true));
        assert!(state.pending_native_cleanup.is_empty());
        assert!(state.queue_retired_graphics_cleanup(8, 5678, true, false));
        assert!(!state.pending_native_cleanup.is_empty());
    }

    #[test]
    fn unacknowledged_native_upload_cleanup_survives_frozen_disconnect() {
        let mut state = ClientState::test_new();
        let endpoint = endpoint::ClientEndpointId::Local;
        let key = crate::protocol::SurfaceGraphicsAssetKey {
            source: crate::protocol::SurfaceGraphicsSource::Terminal {
                target: crate::protocol::SurfaceGraphicsTarget::Pane {
                    pane_id: "p".into(),
                },
                image_id: 1,
            },
            image_width: 1,
            image_height: 1,
            format: crate::protocol::SurfaceGraphicsFormat::Rgba,
            data_len: 4,
            data_fingerprint: 1,
        };
        let transfer = crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT | 2;
        state
            .pending_surface_graphics
            .insert((endpoint.clone(), 9, transfer, 1234), key);
        state.presentation_frozen = true;
        state.retire_endpoint_graphics(&endpoint, 9);
        assert!(state.pending_surface_graphics.is_empty());
        let mut output = Vec::new();
        state.flush_native_cleanup(&mut output).unwrap();
        assert!(output.is_empty());
        assert!(!state.pending_native_cleanup.is_empty());
        state.unfreeze_presentation();
        state.flush_native_cleanup(&mut output).unwrap();
        assert!(String::from_utf8(output.clone())
            .unwrap()
            .contains("a=d,d=I,i=1234"));
        state.flush_native_cleanup(&mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap().matches("a=d,").count(),
            1
        );
    }

    #[test]
    fn unacknowledged_native_upload_retirement_survives_frozen_handoff() {
        let mut state = ClientState::test_new();
        let endpoint = endpoint::ClientEndpointId::Local;
        let key = crate::protocol::SurfaceGraphicsAssetKey {
            source: crate::protocol::SurfaceGraphicsSource::Terminal {
                target: crate::protocol::SurfaceGraphicsTarget::Pane {
                    pane_id: "p".into(),
                },
                image_id: 1,
            },
            image_width: 1,
            image_height: 1,
            format: crate::protocol::SurfaceGraphicsFormat::Rgba,
            data_len: 4,
            data_fingerprint: 1,
        };
        let transfer = crate::kitty_graphics::surface::NATIVE_TRANSFER_BIT | 2;
        state
            .pending_surface_graphics
            .insert((endpoint.clone(), 9, transfer, 1234), key);
        state.presentation_frozen = true;
        // The source connection is still live, but no longer owns the active shell.
        state.receive_graphics_retirement(&endpoint, 8, transfer, 1234, false);
        assert_eq!(state.pending_surface_graphics.len(), 1);
        assert!(state.pending_native_cleanup.is_empty());
        state.receive_graphics_retirement(&endpoint, 9, transfer, 1234, false);
        assert_eq!(
            state.match_retired_direct_graphics(&endpoint, 9, transfer, 1234),
            RetiredDirectGraphicsMatch::Exact
        );
        assert!(state
            .shell
            .as_mut()
            .unwrap()
            .take_pending_graphics_cleanup()
            .is_empty());
        assert!(state.pending_surface_graphics.is_empty());
        let mut output = Vec::new();
        state.flush_native_cleanup(&mut output).unwrap();
        assert!(output.is_empty());
        assert!(!state.pending_native_cleanup.is_empty());
        let cleanup = state.pending_native_cleanup.clone();
        let frame = crate::protocol::FrameData::from_ratatui_buffer(
            &ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 1, 1)),
            None,
        );
        state.kitty_graphics_enabled = true;
        assert!(!state.try_present_frame(frame.clone()));
        assert_eq!(state.pending_native_cleanup, cleanup);
        state.present_frozen_chrome(frame);
        assert!(state.presentation_frozen);
        assert_eq!(state.pending_native_cleanup, cleanup);
        state.unfreeze_presentation();
        state.flush_native_cleanup(&mut output).unwrap();
        assert!(String::from_utf8(output.clone())
            .unwrap()
            .contains("a=d,d=I,i=1234"));
        state.flush_native_cleanup(&mut output).unwrap();
        assert_eq!(
            String::from_utf8(output).unwrap().matches("a=d,").count(),
            1
        );
    }
}
