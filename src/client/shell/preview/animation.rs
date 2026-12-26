//! Full-canvas frames are prepared on the single preview worker. Presentation
//! only advances an index and reuses the image slot used by still previews.
use super::{validate_dimensions, Content};
use crate::kitty_graphics::surface::PreviewImage;
use gif::{ColorOutput, DecodeOptions, DisposalMethod, Repeat};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

const MAX_FRAMES: usize = 256;
const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;
const MIN_DELAY: Duration = Duration::from_millis(40);

pub(in crate::client::shell) struct Animation {
    frames: Vec<(PreviewImage, Duration)>,
    index: usize,
    repeats: Option<u16>,
    deadline: Option<Instant>,
    remaining: Option<Duration>,
}

impl std::fmt::Debug for Animation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Animation")
            .field("frames", &self.frames.len())
            .finish()
    }
}

impl Animation {
    pub(in crate::client::shell) fn image(&self) -> &PreviewImage {
        &self.frames[self.index].0
    }

    pub(in crate::client::shell) fn schedule(
        &mut self,
        now: Instant,
        visible: bool,
    ) -> Option<Instant> {
        if visible {
            if let Some(delay) = self.remaining.take() {
                self.deadline = Some(now + delay);
            }
        } else if let Some(deadline) = self.deadline.take() {
            self.remaining = Some(deadline.saturating_duration_since(now));
        }
        self.deadline
    }

    pub(in crate::client::shell) fn tick(&mut self, now: Instant) -> bool {
        if self.deadline.is_none_or(|deadline| deadline > now) {
            return false;
        }
        if self.index + 1 == self.frames.len() {
            if let Some(left) = &mut self.repeats {
                if *left == 0 {
                    self.deadline = None;
                    return false;
                }
                *left -= 1;
            }
            self.index = 0;
        } else {
            self.index += 1;
        }
        // Never burst through overdue frames after an expensive terminal write.
        self.deadline = Some(now + self.frames[self.index].1);
        true
    }
}

pub(super) fn decode(bytes: &[u8], cancelled: &AtomicBool) -> Result<Content, String> {
    if !(bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")) {
        return Err("Expected a GIF87a or GIF89a image".into());
    }
    let invalid = |e| format!("Cannot decode GIF: {e}");
    let mut options = DecodeOptions::new();
    options.set_color_output(ColorOutput::RGBA);
    options.check_frame_consistency(true);
    options.check_lzw_end_code(true);
    let mut reader = options.read_info(bytes).map_err(invalid)?;
    let (width, height) = (u32::from(reader.width()), u32::from(reader.height()));
    validate_dimensions(width, height)?;
    let stride = width as usize * 4;
    let size = stride * height as usize;
    let background = reader
        .bg_color()
        .and_then(|i| reader.global_palette()?.get(i * 3..i * 3 + 3))
        .map_or([0; 4], |rgb| [rgb[0], rgb[1], rgb[2], 255]);
    let mut canvas = vec![0; size];
    let mut frames = Vec::new();
    loop {
        if cancelled.load(Ordering::Relaxed) {
            return Err("GIF preview cancelled".into());
        }
        let Some(frame) = reader.read_next_frame().map_err(invalid)? else {
            break;
        };
        if frames.len() >= MAX_FRAMES || frames.len() >= MAX_FRAME_BYTES / size {
            return Err("GIF exceeds preview limit (256 frames or 64 MiB)".into());
        }
        let (x, y, w, h) = (
            usize::from(frame.left),
            usize::from(frame.top),
            usize::from(frame.width),
            usize::from(frame.height),
        );
        if w == 0
            || h == 0
            || x + w > width as usize
            || y + h > height as usize
            || frame.buffer.len() != w * h * 4
        {
            return Err("Invalid GIF frame bounds".into());
        }
        let clear = if frame.transparent.is_some() {
            [0; 4]
        } else {
            background
        };
        if frames.is_empty() && clear != [0; 4] {
            for pixel in canvas.chunks_exact_mut(4) {
                pixel.copy_from_slice(&clear);
            }
        }
        let previous = (frame.dispose == DisposalMethod::Previous).then(|| canvas.clone());
        for (row, src) in frame.buffer.chunks_exact(w * 4).enumerate() {
            let start = (y + row) * stride + x * 4;
            for (dst, pixel) in canvas[start..start + w * 4]
                .chunks_exact_mut(4)
                .zip(src.chunks_exact(4))
            {
                if pixel[3] != 0 {
                    dst.copy_from_slice(pixel);
                }
            }
        }
        let delay = Duration::from_millis(u64::from(frame.delay) * 10).max(MIN_DELAY);
        frames.push((PreviewImage::new(width, height, canvas.clone()), delay));
        if let Some(previous) = previous {
            canvas = previous;
        } else if frame.dispose == DisposalMethod::Background {
            for row in y..y + h {
                let start = row * stride + x * 4;
                for pixel in canvas[start..start + w * 4].chunks_exact_mut(4) {
                    pixel.copy_from_slice(&clear);
                }
            }
        }
    }
    let first = frames.first().ok_or("GIF contains no frames")?;
    if frames.len() == 1 {
        return Ok(Content::Image {
            width,
            height,
            rgba: first.0.rgba().2.to_vec(),
        });
    }
    let remaining = Some(first.1);
    let repeats = match reader.repeat() {
        Repeat::Infinite => None,
        Repeat::Finite(n) => Some(n),
    };
    Ok(Content::Animation(Animation {
        frames,
        index: 0,
        repeats,
        deadline: None,
        remaining,
    }))
}

#[cfg(test)]
pub(in crate::client::shell) mod tests {
    use super::*;
    use gif::{Encoder, Frame};

    pub(in crate::client::shell) fn sample(count: usize, repeat: Repeat) -> Vec<u8> {
        let mut bytes = vec![];
        {
            let mut encoder = Encoder::new(
                &mut bytes,
                2,
                1,
                &[0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255],
            )
            .unwrap();
            encoder.set_repeat(repeat).unwrap();
            for index in 0..count {
                let (left, color, dispose) = match index {
                    0 => (0, 1, DisposalMethod::Keep),
                    1 => (1, 2, DisposalMethod::Previous),
                    2 => (0, 3, DisposalMethod::Background),
                    _ => (1, 0, DisposalMethod::Keep),
                };
                encoder
                    .write_frame(&Frame {
                        left,
                        width: 1,
                        height: 1,
                        delay: if index == 0 { 0 } else { 9 },
                        transparent: Some(0),
                        dispose,
                        buffer: vec![color].into(),
                        ..Default::default()
                    })
                    .unwrap();
            }
        }
        bytes
    }

    #[test]
    fn file_preview_gif_disposal_delays_and_pause() {
        let Content::Animation(mut a) =
            decode(&sample(4, Repeat::Finite(1)), &AtomicBool::new(false)).unwrap()
        else {
            panic!("animation")
        };
        assert_eq!(a.image().rgba().2, [255, 0, 0, 255, 0, 0, 0, 0]);
        let now = Instant::now();
        let ms = Duration::from_millis;
        assert_eq!(a.schedule(now, true), Some(now + ms(40)));
        assert_eq!(a.schedule(now + ms(10), false), None);
        assert!(!a.tick(now + ms(500)));
        assert_eq!(a.schedule(now + ms(500), true), Some(now + ms(530)));
        assert!(!a.tick(now + ms(529)));
        assert!(a.tick(now + ms(530)));
        assert_eq!(a.image().rgba().2, [255, 0, 0, 255, 0, 255, 0, 255]);
        assert!(!a.tick(now + ms(619)));
        assert!(a.tick(now + ms(620)));
        assert_eq!(a.image().rgba().2, [0, 0, 255, 255, 0, 0, 0, 0]);
        assert!(a.tick(now + ms(710)));
        assert_eq!(a.image().rgba().2, [0; 8]);
        for t in [800, 840, 930, 1020] {
            assert!(a.tick(now + ms(t)));
        }
        assert!(!a.tick(now + ms(1110)));
        assert!(a.schedule(now + ms(2000), true).is_none());
    }

    #[test]
    fn file_preview_gif_static_infinite_corrupt_and_limits() {
        let flag = AtomicBool::new(false);
        let mut bytes = sample(1, Repeat::Infinite);
        for header in [b"GIF87a", b"GIF89a"] {
            bytes[..6].copy_from_slice(header);
            assert!(matches!(decode(&bytes, &flag), Ok(Content::Image { .. })));
        }
        assert!(decode(&bytes[..bytes.len() / 2], &flag).is_err());
        bytes[6..10].fill(255);
        assert!(decode(&bytes, &flag).is_err());
        assert!(decode(&sample(MAX_FRAMES + 1, Repeat::Infinite), &flag)
            .unwrap_err()
            .contains("limit"));
        let bytes = sample(2, Repeat::Infinite);
        assert!(decode(&bytes, &AtomicBool::new(true)).is_err());
        let Content::Animation(mut a) = decode(&bytes, &flag).unwrap() else {
            panic!("animation")
        };
        let now = Instant::now();
        assert!(a.schedule(now, true).is_some());
        for n in 1..10 {
            assert!(a.tick(now + Duration::from_secs(n)));
        }
    }
}
