//! Image bytes: format sniffing, GIF metadata stripping, post references
//! and the example files. Client side only.
//!
//! The UI strips metadata from PNG, JPEG and WebP by re-encoding through a
//! canvas (which drops EXIF, XMP, ICC text and comments). A canvas would
//! flatten a GIF's animation, so GIFs keep their frames and lose their
//! comment and application extensions here ([`strip_gif`]), except the
//! looping extension (`NETSCAPE2.0`).

/// The MIME type `bytes` are, by their magic numbers, if supported.
pub fn sniff(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// Whether `bytes` look like HEIC/HEIF (an ISO-BMFF `ftyp` box with a HEIF
/// brand): the UI says it cannot take them unless the browser decodes them.
pub fn is_heic(bytes: &[u8]) -> bool {
    bytes.len() >= 12
        && &bytes[4..8] == b"ftyp"
        && matches!(
            &bytes[8..12],
            b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" | b"mif1" | b"msf1"
        )
}

/// A GIF without comment, plain-text and application extensions (keeping
/// the `NETSCAPE2.0`/`ANIMEXTS1.0` loop count). `None` if it does not parse.
pub fn strip_gif(bytes: &[u8]) -> Option<Vec<u8>> {
    if sniff(bytes) != Some("image/gif") || bytes.len() < 13 {
        return None;
    }
    let mut out = bytes[..13].to_vec();
    let mut p = 13;
    let table = |flags: u8| {
        if flags & 0x80 != 0 {
            3usize << ((flags & 7) + 1)
        } else {
            0
        }
    };
    let gct = table(bytes[10]);
    out.extend_from_slice(bytes.get(p..p + gct)?);
    p += gct;
    // The sub-blocks from `p` to their terminator, as a range.
    let sub_blocks = |mut p: usize| -> Option<usize> {
        loop {
            let n = *bytes.get(p)? as usize;
            p += 1 + n;
            if n == 0 {
                return Some(p);
            }
        }
    };
    loop {
        match *bytes.get(p)? {
            0x3b => {
                out.push(0x3b);
                return Some(out);
            }
            0x2c => {
                let desc = bytes.get(p..p + 10)?;
                let lct = table(desc[9]);
                let data_start = p + 10 + lct + 1; // LZW minimum code size
                bytes.get(data_start - 1)?;
                let end = sub_blocks(data_start)?;
                out.extend_from_slice(&bytes[p..end]);
                p = end;
            }
            0x21 => {
                let label = *bytes.get(p + 1)?;
                let end = sub_blocks(p + 2)?;
                let keep = match label {
                    0xf9 => true,
                    0xff => {
                        let id = bytes.get(p + 3..p + 14).unwrap_or_default();
                        id == b"NETSCAPE2.0" || id == b"ANIMEXTS1.0"
                    }
                    _ => false,
                };
                if keep {
                    out.extend_from_slice(&bytes[p..end]);
                }
                p = end;
            }
            _ => return None,
        }
    }
}

/// A reference to a file in a post's text: Markdown image syntax with the
/// `freetalk-file:` scheme, `![alt](freetalk-file:<id>)`, optionally with a
/// thumbnail's id: `![alt](freetalk-file:<id>?thumb=<id>)`. River's renderer
/// shows image syntax as text and never fetches anything; FreeTalk's renderer
/// takes these out of the text and shows the files it may.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FileRef {
    pub alt: String,
    pub file: crate::FileId,
    pub thumb: Option<crate::FileId>,
}

pub const SCHEME: &str = "freetalk-file:";

impl FileRef {
    pub fn to_markdown(&self) -> String {
        let alt: String = self
            .alt
            .chars()
            .map(|c| match c {
                '[' | ']' | '\n' | '\r' => ' ',
                c => c,
            })
            .collect();
        match &self.thumb {
            Some(t) => format!(
                "![{alt}]({SCHEME}{}?thumb={})",
                self.file.to_base58(),
                t.to_base58()
            ),
            None => format!("![{alt}]({SCHEME}{})", self.file.to_base58()),
        }
    }
}

/// The text with every well-formed file reference taken out (and the blank
/// lines it leaves trimmed), and the references in order. Malformed ones
/// stay in the text, where River's renderer shows them as text.
pub fn split_refs(text: &str) -> (String, Vec<FileRef>) {
    let mut refs = Vec::new();
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("![") {
        let (before, from) = rest.split_at(start);
        out.push_str(before);
        match parse_one(from) {
            Some((r, used)) => {
                refs.push(r);
                rest = &from[used..];
            }
            None => {
                out.push_str("![");
                rest = &from[2..];
            }
        }
    }
    out.push_str(rest);
    if refs.is_empty() {
        return (text.to_string(), refs);
    }
    let mut lines: Vec<&str> = Vec::new();
    for l in out.lines() {
        if l.trim().is_empty() && lines.last().is_none_or(|p: &&str| p.trim().is_empty()) {
            continue;
        }
        lines.push(l);
    }
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    (lines.join("\n"), refs)
}

fn parse_one(s: &str) -> Option<(FileRef, usize)> {
    let close = s.find("](")?;
    let alt = &s[2..close];
    if alt.contains('\n') || alt.contains('[') || alt.contains(']') {
        return None;
    }
    let target_start = close + 2;
    let end = s[target_start..].find(')')? + target_start;
    let target = s[target_start..end].strip_prefix(SCHEME)?;
    let (file, thumb) = match target.split_once("?thumb=") {
        Some((f, t)) => (f, Some(crate::Hash32::from_base58(t)?)),
        None => (target, None),
    };
    let file = crate::Hash32::from_base58(file)?;
    Some((
        FileRef {
            alt: alt.trim().to_string(),
            file,
            thumb,
        },
        end + 1,
    ))
}

/// The example files (`docs/freetalk-plaza-port.md`, "Phase 7 decisions"),
/// one per supported format, plus a two-chunk one for the partially
/// available example.
pub mod examples {
    pub const PNG: &[u8] = include_bytes!("../examples-data/sunset.png");
    pub const JPEG: &[u8] = include_bytes!("../examples-data/plasma.jpg");
    pub const WEBP: &[u8] = include_bytes!("../examples-data/dusk.webp");
    pub const GIF: &[u8] = include_bytes!("../examples-data/blink.gif");
    /// 80 KiB of grey noise: two chunks.
    pub const NOISE_PNG: &[u8] = include_bytes!("../examples-data/static.png");

    /// A valid PNG of exactly [`crate::MAX_FILE_BYTES`] bytes: stored
    /// (uncompressed) grey stripes, padded with a private ancillary chunk.
    pub fn max_size_png() -> Vec<u8> {
        let (w, h) = (1024u32, 4000u32);
        let mut raw = Vec::with_capacity(((w + 1) * h) as usize);
        for y in 0..h {
            raw.push(0); // filter: none
            raw.extend((0..w).map(|x| (((x / 32) + (y / 32)) % 2 * 160 + 48) as u8));
        }
        let mut z = vec![0x78, 0x01];
        let blocks: Vec<&[u8]> = raw.chunks(65535).collect();
        for (i, b) in blocks.iter().enumerate() {
            z.push((i + 1 == blocks.len()) as u8);
            z.extend_from_slice(&(b.len() as u16).to_le_bytes());
            z.extend_from_slice(&(!(b.len() as u16)).to_le_bytes());
            z.extend_from_slice(b);
        }
        z.extend_from_slice(&adler32(&raw).to_be_bytes());
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 0, 0, 0, 0]); // 8-bit greyscale
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        chunk(&mut png, b"IHDR", &ihdr);
        let used = png.len() + 12 + z.len() + 12 + 12;
        let pad = crate::MAX_FILE_BYTES as usize - used;
        chunk(&mut png, b"ftPd", &vec![0u8; pad]);
        chunk(&mut png, b"IDAT", &z);
        chunk(&mut png, b"IEND", &[]);
        debug_assert_eq!(png.len() as u64, crate::MAX_FILE_BYTES);
        png
    }

    fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        let start = out.len();
        out.extend_from_slice(kind);
        out.extend_from_slice(data);
        let crc = crc32(&out[start..]);
        out.extend_from_slice(&crc.to_be_bytes());
    }

    fn crc32(bytes: &[u8]) -> u32 {
        let mut c = 0xffff_ffffu32;
        for &b in bytes {
            c ^= b as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    0xedb8_8320 ^ (c >> 1)
                } else {
                    c >> 1
                };
            }
        }
        !c
    }

    fn adler32(bytes: &[u8]) -> u32 {
        let (mut a, mut b) = (1u32, 0u32);
        for &x in bytes {
            a = (a + x as u32) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    }
}
