//! Reads the texts stored inside a picture that are worth showing.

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

#[derive(Default, Debug, PartialEq)]
pub struct Texts {
    pub title: Option<String>,
    pub description: Option<String>,
    pub date: Option<String>,
}

/// Programs store these in different places; the first one found wins.
/// Photo organisers commonly put the title in the IPTC headline and the
/// description in the IPTC caption, so those come first.
pub fn read(exif: Option<&[u8]>, xmp: Option<&[u8]>, iptc: Option<&[u8]>) -> Texts {
    let xmp = xmp.map(String::from_utf8_lossy);
    let iptc = iptc.and_then(iptc_records);
    let iptc = |field| iptc.and_then(|b| iptc_field(b, field));
    let exif = |tag| exif.and_then(|b| exif_text(b, tag));
    let xmp = |tag| xmp.as_deref().and_then(|x| xmp_text(x, tag));
    let first = |found: [Option<String>; 4]| found.into_iter().flatten().find_map(|s| clean(&s));
    Texts {
        title: first([iptc(105), xmp("dc:title"), exif(0x9c9b), iptc(5)]),
        description: first([iptc(120), xmp("dc:description"), exif(0x010e), exif(0x9c9c)]),
        date: exif(0x9003).and_then(|d| nice_date(&d)),
    }
}

impl Texts {
    /// From what the system's own movie software found.
    pub fn from_movie(title: Option<String>, description: Option<String>, date: Option<String>) -> Self {
        let clean = |s: Option<String>| s.and_then(|s| clean(&s));
        // A camera whose clock isn't set, or a program that leaves the date out, gives a
        // time around when counting starts: 1601, 1904 or 1970.
        let date = date.filter(|d| !["1601-", "1903-12-31", "1904-1-1", "1904-01-01", "1970-1-1", "1970-01-01"].iter().any(|n| d.starts_with(n)));
        Self { title: clean(title), description: clean(description), date: date.and_then(|d| nice_date(&d)) }
    }
}

/// "1951:06:09 12:00:00" or "1951-06-09T12:00:00Z" to "June 9, 1951".
fn nice_date(s: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "January", "February", "March", "April", "May", "June", "July", "August", "September",
        "October", "November", "December",
    ];
    let mut parts = s.split([':', ' ', '-', 'T']).map(|n| n.trim().parse::<usize>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let month = MONTHS.get(month.checked_sub(1)?)?;
    (year > 0 && (1..=31).contains(&day)).then(|| format!("{month} {day}, {year}"))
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
    let find = |ifd: usize, tag: u16| -> Option<usize> {
        (0..u16_at(ifd)? as usize)
            .map(|n| ifd + 2 + n * 12)
            .take_while(|&e| u16_at(e).is_some())
            .find(|&e| u16_at(e) == Some(tag))
    };
    let main = u32_at(4)?;
    // Camera details, such as the date, are in a second table linked from the first.
    let e = find(main, tag).or_else(|| find(u32_at(find(main, 0x8769)? + 8)?, tag))?;
    let len = u32_at(e + 4)?;
    let at = if len <= 4 { e + 8 } else { u32_at(e + 8)? };
    let data = b.get(at..at.checked_add(len)?)?;
    Some(if (0x9c9b..=0x9c9f).contains(&tag) {
        // The Windows "XP" tags are always UTF-16 little endian.
        let units: Vec<u16> =
            data.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        decode_text(data.split(|&c| c == 0).next().unwrap_or(data))
    })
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
    fn iptc_title_and_description() {
        let t = read(None, None, Some(&iptc(105, b"A farm, 1951")));
        assert_eq!((t.title.as_deref(), t.description), (Some("A farm, 1951"), None));
        let t = read(None, None, Some(&iptc(120, b"A farm\r\n\r\n Second  line ")));
        assert_eq!((t.title, t.description.as_deref()), (None, Some("A farm\nSecond line")));
        let t = read(None, None, Some(&iptc(120, b"Caf\xe9 \x93x\x94")));
        assert_eq!(t.description.unwrap(), "Café “x”");
        assert_eq!(read(None, None, Some(&iptc(120, b"SI Exif"))), Texts::default());
    }

    #[test]
    fn exif_xp_title() {
        let text: Vec<u8> = "Picnic\0".encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut b = b"II*\0\x08\0\0\0\x01\0\x9b\x9c\x01\0".to_vec();
        b.extend((text.len() as u32).to_le_bytes());
        b.extend(22u32.to_le_bytes());
        b.extend(&text);
        assert_eq!(read(Some(&b), None, None).title.unwrap(), "Picnic");
    }

    #[test]
    fn exif_date_in_second_table() {
        let mut b = b"II*\0\x08\0\0\0\x01\0\x69\x87\x04\0\x01\0\0\0\x16\0\0\0".to_vec();
        b.extend(b"\x01\0\x03\x90\x02\0\x14\0\0\0\x24\0\0\0");
        b.extend(b"1951:06:09 12:00:00\0");
        assert_eq!(read(Some(&b), None, None).date.unwrap(), "June 9, 1951");
        assert_eq!(nice_date("0000:00:00 00:00:00"), None);
    }

    #[test]
    fn movie_texts() {
        let text = |s: &str| Some(s.to_owned());
        let t = Texts::from_movie(text(" A farm "), text("Untitled"), text("1951-06-09T12:00:00-0700"));
        assert_eq!(t, Texts { title: text("A farm"), description: None, date: text("June 9, 1951") });
        assert_eq!(Texts::from_movie(None, None, text("1904-01-01T00:00:00Z")).date, None);
    }

    #[test]
    fn xmp_unescapes() {
        let x = b"<dc:title><rdf:Alt><rdf:li xml:lang=\"x-default\">Tom &amp; Ann &#39;08 & co</rdf:li></rdf:Alt></dc:title>";
        assert_eq!(read(None, Some(x), None).title.unwrap(), "Tom & Ann '08 & co");
    }

    #[test]
    fn truncated_input_never_panics() {
        let b = iptc(120, b"hello");
        for n in 0..b.len() {
            read(Some(&b[..n]), Some(&b[..n]), Some(&b[..n]));
        }
        let e = b"II*\0\x08\0\0\0\xff\xff\x9b\x9c\x01\0\xff\xff\xff\xff\xff\xff\xff\xff";
        for n in 0..=e.len() {
            read(Some(&e[..n]), None, None);
        }
    }
}
