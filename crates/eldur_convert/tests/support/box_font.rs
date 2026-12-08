//! A tiny TrueType font made here, for the `@font-face` tests: no font file of
//! a licence the project may ship is small enough, and a box is all a test
//! needs. Like the CSS WG's Ahem, every printable ASCII character but the space
//! is a box filling the em (ascent 0.8 em, descent 0.2 em, advance 1 em), and
//! the space is as wide and draws nothing; nothing else is mapped. Its family
//! is `Eldur Box`, which a page names under a family of its own.
//!
//! Written from the OpenType specification (`head`, `hhea`, `maxp`, `OS/2`,
//! `hmtx`, `cmap` format 4, `loca`, `glyf`, `name`, `post`).
#![allow(dead_code)]

/// The family the file registers.
pub const FAMILY: &str = "Eldur Box";

const UNITS_PER_EM: i16 = 1000;
const ASCENT: i16 = 800;
const DESCENT: i16 = -200;

struct Out(Vec<u8>);

impl Out {
    fn u16(&mut self, v: u16) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn i16(&mut self, v: i16) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn bytes(&mut self, v: &[u8]) -> &mut Self {
        self.0.extend_from_slice(v);
        self
    }
}

fn table(build: impl FnOnce(&mut Out)) -> Vec<u8> {
    let mut out = Out(Vec::new());
    build(&mut out);
    out.0
}

fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut word = [0u8; 4];
        word[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(word))
    })
}

/// The box glyph's outline: one closed contour round the em.
fn box_glyph() -> Vec<u8> {
    table(|o| {
        o.i16(1).i16(0).i16(DESCENT).i16(UNITS_PER_EM).i16(ASCENT);
        o.u16(3); // last point of the contour
        o.u16(0); // no instructions
        o.bytes(&[1, 1, 1, 1]); // on the curve, x and y as words
        for dx in [0, 0, UNITS_PER_EM, 0] {
            o.i16(dx);
        }
        for dy in [DESCENT, ASCENT - DESCENT, 0, DESCENT - ASCENT] {
            o.i16(dy);
        }
    })
}

fn cmap() -> Vec<u8> {
    // Segments: the space to glyph 2, `!`..`~` to glyph 1 through the glyph id
    // array, and the closing 0xFFFF.
    let ranges: [(u16, u16); 3] = [(0x20, 0x20), (0x21, 0x7E), (0xFFFF, 0xFFFF)];
    let seg_count = ranges.len() as u16;
    let boxes = 0x7E - 0x21 + 1;
    let length = 16 + 8 * seg_count + 2 * boxes;
    table(|o| {
        o.u16(0).u16(1); // version, one encoding
        o.u16(3).u16(1).u32(12); // Windows, Unicode BMP
        o.u16(4).u16(length).u16(0);
        o.u16(seg_count * 2).u16(4).u16(1).u16(seg_count * 2 - 4);
        for (_, end) in ranges {
            o.u16(end);
        }
        o.u16(0);
        for (start, _) in ranges {
            o.u16(start);
        }
        o.u16(2u16.wrapping_sub(0x20)).u16(0).u16(1);
        // The middle segment's offset reaches from its own entry to the array.
        o.u16(0).u16(2 * (seg_count - 1)).u16(0);
        for _ in 0..boxes {
            o.u16(1);
        }
    })
}

fn name() -> Vec<u8> {
    let full = FAMILY.to_owned();
    let unique = format!("{FAMILY} Regular");
    let postscript = FAMILY.replace(' ', "") + "-Regular";
    let names: [(u16, &str); 5] = [
        (1, FAMILY),
        (2, "Regular"),
        (3, &unique),
        (4, &full),
        (6, &postscript),
    ];
    let encoded: Vec<Vec<u8>> = names
        .iter()
        .map(|(_, s)| s.encode_utf16().flat_map(u16::to_be_bytes).collect())
        .collect();
    table(|o| {
        let count = names.len() as u16;
        o.u16(0).u16(count).u16(6 + 12 * count);
        let mut offset = 0u16;
        for ((id, _), text) in names.iter().zip(&encoded) {
            o.u16(3).u16(1).u16(0x0409).u16(*id);
            o.u16(text.len() as u16).u16(offset);
            offset += text.len() as u16;
        }
        for text in &encoded {
            o.bytes(text);
        }
    })
}

fn os2() -> Vec<u8> {
    table(|o| {
        o.u16(4).i16(UNITS_PER_EM).u16(400).u16(5).u16(0);
        for v in [650, 600, 0, 75, 650, 600, 0, 350, 50, 300] {
            o.i16(v);
        }
        o.i16(0).bytes(&[0; 10]);
        o.u32(1).u32(0).u32(0).u32(0); // Basic Latin
        o.bytes(b"NONE").u16(0x0040).u16(0x20).u16(0x7E);
        o.i16(ASCENT).i16(DESCENT).i16(0);
        o.u16(ASCENT as u16).u16((-DESCENT) as u16);
        o.u32(1).u32(0); // Latin 1
        o.i16(ASCENT).i16(ASCENT).u16(0).u16(0x20).u16(0);
    })
}

/// The font file.
#[must_use]
pub fn ttf() -> Vec<u8> {
    let glyph = box_glyph();
    let glyph_words = (glyph.len() / 2) as u16;
    let head = table(|o| {
        o.u16(1).u16(0).u32(0x0001_0000).u32(0).u32(0x5F0F_3CF5);
        o.u16(0x000B).u16(UNITS_PER_EM as u16);
        o.u32(0).u32(0).u32(0).u32(0); // created, modified
        o.i16(0).i16(DESCENT).i16(UNITS_PER_EM).i16(ASCENT);
        o.u16(0).u16(8).i16(2).i16(0).i16(0);
    });
    let hhea = table(|o| {
        o.u32(0x0001_0000).i16(ASCENT).i16(DESCENT).i16(0);
        o.u16(UNITS_PER_EM as u16).i16(0).i16(0).i16(UNITS_PER_EM);
        o.i16(1).i16(0).i16(0);
        o.i16(0).i16(0).i16(0).i16(0).i16(0).u16(3);
    });
    let maxp = table(|o| {
        o.u32(0x0001_0000).u16(3).u16(4).u16(1);
        for v in [0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0] {
            o.u16(v);
        }
    });
    let hmtx = table(|o| {
        for _ in 0..3 {
            o.u16(UNITS_PER_EM as u16).i16(0);
        }
    });
    // .notdef and the space are empty; glyph 1 is the box.
    let loca = table(|o| {
        o.u16(0).u16(0).u16(glyph_words).u16(glyph_words);
    });
    let post = table(|o| {
        o.u32(0x0003_0000).u32(0).i16(-100).i16(50).u32(0);
        o.u32(0).u32(0).u32(0).u32(0);
    });
    let tables: [(&[u8; 4], Vec<u8>); 10] = [
        (b"OS/2", os2()),
        (b"cmap", cmap()),
        (b"glyf", glyph),
        (b"head", head),
        (b"hhea", hhea),
        (b"hmtx", hmtx),
        (b"loca", loca),
        (b"maxp", maxp),
        (b"name", name()),
        (b"post", post),
    ];
    let count = tables.len() as u16;
    let mut out = Out(Vec::new());
    out.u32(0x0001_0000)
        .u16(count)
        .u16(128)
        .u16(3)
        .u16(count * 16 - 128);
    let mut offset = 12 + 16 * u32::from(count);
    let mut head_at = 0;
    for (tag, data) in &tables {
        if *tag == b"head" {
            head_at = offset as usize;
        }
        out.bytes(*tag)
            .u32(checksum(data))
            .u32(offset)
            .u32(data.len() as u32);
        offset += (data.len() as u32).div_ceil(4) * 4;
    }
    for (_, data) in &tables {
        out.bytes(data);
        while !out.0.len().is_multiple_of(4) {
            out.0.push(0);
        }
    }
    let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out.0));
    out.0[head_at + 8..head_at + 12].copy_from_slice(&adjustment.to_be_bytes());
    out.0
}

/// The font as a WOFF 1.0 file, its tables stored uncompressed (which the
/// format allows when compressing would not make one smaller).
#[must_use]
pub fn woff() -> Vec<u8> {
    let ttf = ttf();
    let at = |i: usize| u32::from_be_bytes([ttf[i], ttf[i + 1], ttf[i + 2], ttf[i + 3]]);
    let count = u16::from_be_bytes([ttf[4], ttf[5]]);
    let n = usize::from(count);
    let mut out = Out(Vec::new());
    let mut offset = 44 + 20 * u32::from(count);
    let mut directory = Out(Vec::new());
    let mut data = Out(Vec::new());
    for i in 0..n {
        let record = 12 + 16 * i;
        let (start, length) = (at(record + 8) as usize, at(record + 12));
        directory
            .bytes(&ttf[record..record + 4])
            .u32(offset)
            .u32(length)
            .u32(length)
            .u32(at(record + 4));
        data.bytes(&ttf[start..start + length as usize]);
        while !data.0.len().is_multiple_of(4) {
            data.0.push(0);
        }
        offset = 44 + 20 * u32::from(count) + data.0.len() as u32;
    }
    out.bytes(b"wOFF")
        .u32(at(0))
        .u32(44 + 20 * u32::from(count) + data.0.len() as u32)
        .u16(count)
        .u16(0)
        .u32(ttf.len() as u32)
        .u16(1)
        .u16(0);
    for _ in 0..5 {
        out.u32(0);
    }
    out.bytes(&directory.0).bytes(&data.0);
    out.0
}
