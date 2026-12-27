//! Track only sequence boundaries at the start of the retained PTY window.
//! A newline is legal inside a control string. Searching for a line break or
//! starting a fresh parser at an arbitrary byte can expose a partial command.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Boundary {
    #[default]
    Text,
    Escape,
    Intermediate,
    Csi,
    Osc,
    String,
}

impl Boundary {
    pub(super) fn observe(&mut self, bytes: &[u8]) {
        // Plain output is common on the online ACK path.
        if *self == Self::Text && !bytes.contains(&0x1b) {
            return;
        }
        for &byte in bytes {
            self.advance(byte);
        }
    }

    pub(super) fn advance(&mut self, byte: u8) {
        use Boundary::*;
        *self = match (*self, byte) {
            (_, 0x18 | 0x1a) => Text,
            (_, 0x1b) => Escape,
            (Escape, b']') => Osc,
            (Escape, b'P' | b'X' | b'^' | b'_') => String,
            (Escape, b'[') => Csi,
            (Escape, 0x20..=0x2f) => Intermediate,
            (Escape | Intermediate, 0x30..=0x7e) | (Csi, 0x40..=0x7e) | (Osc, 7) => Text,
            (state, _) => state,
        };
    }

    // Preserve byte offsets even if a control string spans the entire window
    // and ends after the new owner has begun reading. NUL is ignored in ground
    // state. Skip any leading continuation bytes of a split UTF-8 character.
    pub(super) fn mask(&mut self, bytes: &mut [u8]) -> bool {
        for byte in bytes {
            if *self == Self::Text && !matches!(*byte, 0x80..=0xbf) {
                return true;
            }
            self.advance(*byte);
            *byte = 0;
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::Boundary;

    #[test]
    fn pty_supervisor_split_controls_never_expose_their_suffix() {
        let fragments: &[(&[u8], &[u8], &[u8])] = &[
            (b"\x1b[3", b"1", b"m"),
            (b"\x1b]", b"52;c;data\n", b"\x07"),
            (b"\x1bP", b"1;2qabc\x1b", b"\\"),
            (b"\x1b_G", b"i=1;data", b"\x1b\\"),
            (b"\xf0\x9f", b"\x90", b"\x88"),
        ];
        for &(discarded, first, last) in fragments {
            let mut boundary = Boundary::default();
            boundary.observe(discarded);
            let mut wrapped = first.to_vec();
            assert!(!boundary.mask(&mut wrapped));
            assert!(wrapped.iter().all(|&byte| byte == 0));
            let mut suffix = last.to_vec();
            suffix.extend_from_slice(b"safe\x1b[0m");
            assert!(boundary.mask(&mut suffix));
            assert!(suffix[..last.len()].iter().all(|&byte| byte == 0));
            assert_eq!(&suffix[last.len()..], b"safe\x1b[0m");
        }
    }
}
