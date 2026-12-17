// Each pair of columns and four scanlines becomes one terminal cell. Keep
// the dot anchored while the arch rises and expands by one dot on each side.
const ARCHES: [[u16; 8]; 3] = [
    [
        0b0000000000,
        0b0001111000,
        0b0011001100,
        0b0000001100,
        0b0000011100,
        0b0000110000,
        0b0000000000,
        0b0000110000,
    ],
    [
        0b0000110000,
        0b0001111000,
        0b0011001100,
        0b0000001110,
        0b0000111100,
        0b0000110000,
        0b0000000000,
        0b0000110000,
    ],
    [
        0b0001111000,
        0b0011111100,
        0b0110000110,
        0b0000001110,
        0b0000111100,
        0b0000110000,
        0b0000000000,
        0b0000110000,
    ],
];

pub(super) fn glyph(frame: u64, row: usize, col: usize) -> char {
    if row >= 2 || col >= 5 {
        return ' ';
    }
    // Quantize a 36-tick cosine cycle at 25% and 75% of the rise.
    let arch = match frame % 36 {
        0..=5 | 31..=35 => &ARCHES[0],
        12..=24 => &ARCHES[2],
        _ => &ARCHES[1],
    };
    cell(arch, row, col)
}

// Trace the short descending stroke before the longer rising stroke.
pub(super) fn check(progress: usize, row: usize, col: usize) -> char {
    const CHECK: [u16; 8] = [
        0b0000000000,
        0b0000000011,
        0b0000000111,
        0b0000001110,
        // Leave room for the italic bearing to reset at the line break.
        0b1100111000,
        0b1111110000,
        0b0111100000,
        0b0011000000,
    ];
    if col >= progress {
        return ' ';
    }
    cell(&CHECK, row, col)
}

fn cell(arch: &[u16; 8], row: usize, col: usize) -> char {
    let mut dots = 0;
    for (dy, (left, right)) in [(1, 8), (2, 16), (4, 32), (64, 128)]
        .into_iter()
        .enumerate()
    {
        let bits = arch[row * 4 + dy] >> (8 - col * 2);
        if bits & 2 != 0 {
            dots |= left;
        }
        if bits & 1 != 0 {
            dots |= right;
        }
    }
    if dots == 0 {
        return ' ';
    }
    char::from_u32(0x2800 + dots).unwrap_or(' ')
}
