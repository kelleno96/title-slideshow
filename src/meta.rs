//! Finds the text Windows shows as a picture's "Title".
//!
//! Different programs store it in different places. In priority order:
//! XMP `dc:title`, IPTC caption (what Picasa and many scanners write, and what
//! Windows shows as Title), EXIF `XPTitle`, EXIF `ImageDescription`,
//! XMP `dc:description`, IPTC object name.

/// Text that cameras and phones write by themselves; never worth projecting.
const JUNK: &[&str] = &[
    "si exif",
    "screenshot",
    "olympus digital camera",
    "sony dsc",
    "dcim",
    "default",
    "untitled",
];

pub fn title(exif: Option<&[u8]>, xmp: Option<&[u8]>, iptc: Option<&[u8]>) -> Option<String> {
    let xmp = xmp.map(String::from_utf8_lossy);
    let xmp = xmp.as_deref();
    let iptc = iptc.and_then(iptc_records);
    [
        xmp.and_then(|x| xmp_text(x, "dc:title")),
        iptc.and_then(|b| iptc_field(b, 120)),
        exif.and_then(|e| exif_text(e, 0x9c9b)),
        exif.and_then(|e| exif_text(e, 0x010e)),
        xmp.and_then(|x| xmp_text(x, "dc:description")),
        iptc.and_then(|b| iptc_field(b, 5)),
    ]
    .into_iter()
    .flatten()
    .find_map(|s| clean(&s))
}

/// Normalise line endings and whitespace; `None` if nothing useful is left.
fn clean(s: &str) -> Option<String> {
    let s = s.replace("\r\n", "\n").replace('\r', "\n").replace('\0', "");
    let mut lines: Vec<String> = Vec::new();
    for line in s.lines() {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if !line.is_empty() {
            lines.push(line);
        }
    }
    let s = lines.join("\n");
    (!s.is_empty() && !JUNK.contains(&s.to_lowercase().as_str())).then_some(s)
}

/// UTF-8 if valid, otherwise Windows-1252 as written by older programs.
fn decode_text(b: &[u8]) -> String {
    const C1: [char; 32] = [
        '€', ' ', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', ' ', 'Ž', ' ', ' ', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', ' ', 'ž', 'Ÿ',
    ];
    match std::str::from_utf8(b) {
        Ok(s) => s.to_owned(),
        Err(_) => b
            .iter()
            .map(|&c| match c {
                0x80..=0x9f => C1[(c - 0x80) as usize],
                _ => c as char,
            })
            .collect(),
    }
}

/// Unwrap the Photoshop "8BIM" container around the IPTC records, if present.
fn iptc_records(b: &[u8]) -> Option<&[u8]> {
    if b.first() == Some(&0x1c) {
        return Some(b);
    }
    let mut i = b.windows(4).position(|w| w == b"8BIM")?;
    while b.get(i..i + 4)? == b"8BIM" {
        let id = u16::from_be_bytes(b.get(i + 4..i + 6)?.try_into().ok()?);
        let name = *b.get(i + 6)? as usize + 1;
        i += 6 + name + name % 2;
        let len = u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?) as usize;
        i += 4;
        if id == 0x0404 {
            return Some(&b[i..b.len().min(i.saturating_add(len))]);
        }
        i = i.checked_add(len + len % 2)?;
    }
    None
}

fn iptc_field(b: &[u8], field: u8) -> Option<String> {
    let mut i = 0;
    while b.get(i) == Some(&0x1c) {
        let head = b.get(i + 1..i + 5)?;
        let len = u16::from_be_bytes([head[2], head[3]]) as usize;
        if len & 0x8000 != 0 {
            return None; // extended-size record; never used for text
        }
        let data = b.get(i + 5..i + 5 + len)?;
        if head[0] == 2 && head[1] == field {
            return Some(decode_text(data));
        }
        i += 5 + len;
    }
    None
}

fn exif_text(b: &[u8], tag: u16) -> Option<String> {
    let b = b.strip_prefix(b"Exif\0\0").unwrap_or(b);
    let le = b.get(..2)? == b"II";
    let u16_at = |o: usize| -> Option<u16> {
        let a = b.get(o..o.checked_add(2)?)?.try_into().ok()?;
        Some(if le { u16::from_le_bytes(a) } else { u16::from_be_bytes(a) })
    };
    let u32_at = |o: usize| -> Option<usize> {
        let a = b.get(o..o.checked_add(4)?)?.try_into().ok()?;
        Some(if le { u32::from_le_bytes(a) } else { u32::from_be_bytes(a) } as usize)
    };
    let ifd = u32_at(4)?;
    for n in 0..u16_at(ifd)? as usize {
        let e = ifd + 2 + n * 12;
        if u16_at(e)? != tag {
            continue;
        }
        let len = u32_at(e + 4)?;
        let at = if len <= 4 { e + 8 } else { u32_at(e + 8)? };
        let data = b.get(at..at.checked_add(len)?)?;
        return Some(if tag >= 0x9c9b {
            // The Windows "XP" tags are always UTF-16 little endian.
            let units: Vec<u16> =
                data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            String::from_utf16_lossy(&units)
        } else {
            decode_text(data.split(|&c| c == 0).next().unwrap_or(data))
        });
    }
    None
}

fn xmp_text(x: &str, tag: &str) -> Option<String> {
    let start = x.find(&format!("<{tag}"))?;
    let body = &x[start..];
    let body = &body[..body.find(&format!("</{tag}>"))?];
    // Text sits in the first <rdf:li>, or directly in the tag.
    let body = match body.find("<rdf:li") {
        Some(li) => &body[li..body.find("</rdf:li>").filter(|&e| e > li)?],
        None => body,
    };
    let text = &body[body.find('>')? + 1..];
    (!text.contains('<')).then(|| unescape(text))
}

fn unescape(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').and_then(|end| {
            let c = match &rest[1..end] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix('x') {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((c, end + 1))
        });
        let (c, used) = decoded.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[used..];
    }
    out + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iptc(field: u8, text: &[u8]) -> Vec<u8> {
        let mut rec = vec![0x1c, 2, 0, 0, 2, 0, 4, 0x1c, 2, field];
        rec.extend((text.len() as u16).to_be_bytes());
        rec.extend(text);
        let mut b = b"Photoshop 3.0\08BIM\x04\x25\0\0\0\0\0\x01x\08BIM\x04\x04\0\0".to_vec();
        b.extend((rec.len() as u32).to_be_bytes());
        b.extend(rec);
        b
    }

    #[test]
    fn iptc_caption() {
        let b = iptc(120, b"A farm, 1951\r\n\r\n Second  line ");
        assert_eq!(title(None, None, Some(&b)).unwrap(), "A farm, 1951\nSecond line");
        let b = iptc(120, b"Caf\xe9 \x93x\x94");
        assert_eq!(title(None, None, Some(&b)).unwrap(), "Café “x”");
    }

    #[test]
    fn exif_xp_title_and_junk() {
        let text: Vec<u8> = "Picnic\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut b = b"II*\0\x08\0\0\0\x01\0\x9b\x9c\x01\0".to_vec();
        b.extend((text.len() as u32).to_le_bytes());
        b.extend(22u32.to_le_bytes());
        b.extend(&text);
        assert_eq!(title(Some(&b), None, None).unwrap(), "Picnic");
        assert_eq!(title(None, None, Some(&iptc(120, b"SI Exif"))), None);
    }

    #[test]
    fn xmp_wins_and_unescapes() {
        let x = b"<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Tom &amp; Ann &#39;08 & co</rdf:li></rdf:Alt></dc:title>";
        let i = iptc(120, b"other");
        assert_eq!(title(None, Some(x), Some(&i)).unwrap(), "Tom & Ann '08 & co");
    }

    #[test]
    fn truncated_input_never_panics() {
        let b = iptc(120, b"hello");
        for n in 0..b.len() {
            title(Some(&b[..n]), Some(&b[..n]), Some(&b[..n]));
        }
        let e = b"II*\0\x08\0\0\0\xff\xff\x9b\x9c\x01\0\xff\xff\xff\xff\xff\xff\xff\xff";
        for n in 0..=e.len() {
            title(Some(&e[..n]), None, None);
        }
    }
}
