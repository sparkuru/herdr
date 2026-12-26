//! No replacement characters or newline normalization on the storage path.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub(crate) enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Le,
    Be,
    LeBom,
    BeBom,
}

pub(super) fn safe(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\r' | '\n' | '\t'))
}

impl Encoding {
    pub(super) const ALL: [Self; 6] = [
        Self::Utf8,
        Self::Utf8Bom,
        Self::LeBom,
        Self::BeBom,
        Self::Le,
        Self::Be,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Utf8 => "UTF-8",
            Self::Utf8Bom => "UTF-8 BOM",
            Self::Le => "UTF-16LE",
            Self::Be => "UTF-16BE",
            Self::LeBom => "UTF-16LE BOM",
            Self::BeBom => "UTF-16BE BOM",
        }
    }

    fn prefix(self) -> &'static [u8] {
        match self {
            Self::Utf8Bom => b"\xef\xbb\xbf",
            Self::LeBom => b"\xff\xfe",
            Self::BeBom => b"\xfe\xff",
            _ => &[],
        }
    }

    pub(super) fn detect(bytes: &[u8]) -> Self {
        [Self::Utf8Bom, Self::LeBom, Self::BeBom]
            .into_iter()
            .find(|e| bytes.starts_with(e.prefix()))
            .unwrap_or_default()
    }

    pub(super) fn decode(self, bytes: &[u8]) -> Result<String, &'static str> {
        let data = bytes
            .strip_prefix(self.prefix())
            .ok_or("Missing byte order mark")?;
        let text = if matches!(self, Self::Utf8 | Self::Utf8Bom) {
            std::str::from_utf8(data)
                .map_err(|_| "Invalid UTF-8")?
                .to_owned()
        } else {
            let (pairs, tail) = data.as_chunks::<2>();
            if !tail.is_empty() {
                return Err("Incomplete UTF-16");
            }
            let units = pairs.iter().map(|&pair| match self {
                Self::Le | Self::LeBom => u16::from_le_bytes(pair),
                _ => u16::from_be_bytes(pair),
            });
            char::decode_utf16(units)
                .collect::<Result<String, _>>()
                .map_err(|_| "Unpaired UTF-16 surrogate")?
        };
        if !safe(&text) {
            return Err("Binary or control data");
        }
        Ok(text)
    }

    pub(super) fn encode(self, text: &str) -> Vec<u8> {
        let mut out = self.prefix().to_vec();
        match self {
            Self::Utf8 | Self::Utf8Bom => out.extend_from_slice(text.as_bytes()),
            Self::Le | Self::LeBom => out.extend(text.encode_utf16().flat_map(u16::to_le_bytes)),
            Self::Be | Self::BeBom => out.extend(text.encode_utf16().flat_map(u16::to_be_bytes)),
        }
        out
    }
}
