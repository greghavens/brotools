//! Optional human-readable tags. The recording remains the authority for all metadata.
use super::*;
const MAX: usize = 1 << 20;
const FIELDS: &[(&str, &str, &str)] = &[
    ("TITLE", "TIT2", "Title"),
    ("ARTIST", "TPE1", "Artist"),
    ("ALBUM", "TALB", "Album"),
    ("ALBUMARTIST", "TPE2", "Album artist"),
    ("TRACKNUMBER", "TRCK", "Track"),
    ("GENRE", "TCON", "Genre"),
    ("DATE", "TDRC", "Date"),
    ("COMPOSER", "TCOM", "Composer"),
    ("DISCNUMBER", "TPOS", "Disc"),
    ("ISRC", "TSRC", "ISRC"),
    ("BPM", "TBPM", "BPM"),
    ("COPYRIGHT", "TCOP", "Copyright"),
    ("PUBLISHER", "TPUB", "Publisher"),
    ("CONDUCTOR", "TPE3", "Conductor"),
    ("REMIXER", "TPE4", "Remixer"),
    ("LYRICIST", "TEXT", "Lyricist"),
    ("LANGUAGE", "TLAN", "Language"),
    ("ENCODEDBY", "TENC", "Encoded by"),
];
fn add(tags: &mut Vec<String>, name: &str, value: &str) {
    if tags.len() >= 32 || value.len() > 1024 {
        return;
    }
    let value = value.trim_matches('\0').trim();
    if value.is_empty() || value.chars().any(char::is_control) {
        return;
    }
    let line = format!("{name} · {value}");
    if !tags.contains(&line) {
        tags.push(line);
    }
}
fn bytes<'a>(data: &mut &'a [u8], count: usize) -> Option<&'a [u8]> {
    let (first, rest) = data.split_at_checked(count)?;
    *data = rest;
    Some(first)
}
fn comments(mut data: &[u8], tags: &mut Vec<String>) -> Option<()> {
    fn length(data: &mut &[u8]) -> Option<usize> {
        Some(u32::from_le_bytes(bytes(data, 4)?.try_into().ok()?) as usize)
    }
    let vendor = length(&mut data)?;
    bytes(&mut data, vendor)?;
    for _ in 0..length(&mut data)?.min(1024) {
        let size = length(&mut data)?;
        let raw = bytes(&mut data, size)?;
        let Some((key, value)) = std::str::from_utf8(raw)
            .ok()
            .and_then(|s| s.split_once('='))
        else {
            continue;
        };
        if let Some((_, _, name)) = FIELDS.iter().find(|f| key.eq_ignore_ascii_case(f.0)) {
            add(tags, name, value);
        } else {
            for (key_name, label) in [
                ("DESCRIPTION", "Description"),
                ("COMMENT", "Comment"),
                ("LICENSE", "License"),
                ("PERFORMER", "Performer"),
                ("LOCATION", "Location"),
                ("ORGANIZATION", "Organization"),
            ] {
                if key.eq_ignore_ascii_case(key_name) {
                    add(tags, label, value);
                    break;
                }
            }
        }
    }
    Some(())
}
fn sync(raw: &[u8]) -> Option<usize> {
    raw.iter()
        .try_fold(0, |n, &b| (b < 128).then_some((n << 7) + usize::from(b)))
}
fn text(raw: &[u8]) -> Option<String> {
    let (&encoding, raw) = raw.split_first()?;
    if raw.len() > 4096 {
        return None;
    }
    match encoding {
        0 => Some(raw.iter().map(|&n| char::from(n)).collect()),
        3 => Some(std::str::from_utf8(raw).ok()?.to_owned()),
        1 | 2 => {
            let (little, body) = match (encoding, raw) {
                (2, _) => (false, raw),
                (1, [0xfe, 0xff, body @ ..]) => (false, body),
                (1, [0xff, 0xfe, body @ ..]) => (true, body),
                _ => return None,
            };
            if !body.len().is_multiple_of(2) {
                return None;
            }
            let words = body.chunks_exact(2).map(|b| {
                if little {
                    u16::from_le_bytes([b[0], b[1]])
                } else {
                    u16::from_be_bytes([b[0], b[1]])
                }
            });
            String::from_utf16(&words.collect::<Vec<_>>()).ok()
        }
        _ => None,
    }
}
fn unstuff(data: &[u8]) -> Vec<u8> {
    let mut clean = Vec::with_capacity(data.len());
    let mut ff = false;
    for &b in data {
        if !(ff && b == 0) {
            clean.push(b);
        }
        ff = b == 0xff;
    }
    clean
}

fn id3(data: &[u8], version: u8, flags: u8, tags: &mut Vec<String>) -> Option<()> {
    // v2.3 sizes describe the original frames. v2.4 counts stored bytes
    // for each frame, so first isolate it and only then undo stuffing.
    let stuffed = flags & 0x80 != 0;
    let clean;
    let mut data = if version == 3 && stuffed {
        clean = unstuff(data);
        &clean[..]
    } else {
        data
    };
    if flags & 0x40 != 0 {
        let raw = bytes(&mut data, 4)?;
        match version {
            3 => {
                let n = u32::from_be_bytes(raw.try_into().ok()?) as usize;
                if !matches!(n, 6 | 10) {
                    return None;
                }
                let ext = bytes(&mut data, n)?;
                if (ext[0] & 0x80 != 0) != (n == 10) {
                    return None;
                }
            }
            4 => {
                let n = sync(raw)?;
                if n < 6 || bytes(&mut data, n - 4)?[0] != 1 {
                    return None;
                }
            }
            _ => return None,
        }
    }

    for _ in 0..1024 {
        let header = bytes(&mut data, 10)?;
        if header[0] == 0 {
            break;
        }
        let size = match version {
            3 => u32::from_be_bytes(header[4..8].try_into().ok()?) as usize,
            4 => sync(&header[4..8])?,
            _ => return None,
        };
        let body = bytes(&mut data, size)?;
        let format = header[9];
        if format != 0 && (version != 4 || format & !3 != 0) {
            continue;
        }
        let clean;
        let mut body = if version == 4 && (stuffed || format & 2 != 0) {
            clean = unstuff(body);
            &clean[..]
        } else {
            body
        };
        if format & 1 != 0 && bytes(&mut body, 4).and_then(sync) != Some(body.len()) {
            continue;
        }
        let code = std::str::from_utf8(&header[..4]).ok()?;
        let code = if code == "TYER" { "TDRC" } else { code };
        if code == "TXXX" {
            if let Some(field) = text(body)
                && let Some((label, value)) = field.split_once('\0')
                && !label.trim().is_empty()
                && label.len() <= 128
                && !label.chars().any(char::is_control)
            {
                let value = if body.first() == Some(&1) {
                    if value.starts_with('\u{fffe}') {
                        continue;
                    }
                    value.trim_start_matches('\u{feff}')
                } else {
                    value
                };
                add(tags, &format!("Custom ({})", label.trim()), value);
            }
        } else if let Some((_, _, name)) = FIELDS.iter().find(|f| f.1 == code)
            && let Some(value) = text(body)
        {
            add(tags, name, &value);
        }
    }
    Some(())
}
pub(super) fn read(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut tags = Vec::new();
    let mut header = [0; 10];
    file.read_exact(&mut header).ok()?;
    if &header[..3] == b"ID3"
        && matches!(header[3], 3 | 4)
        && let Some(size) = sync(&header[6..]).filter(|&n| n <= MAX)
    {
        let mut data = vec![0; size];
        file.read_exact(&mut data).ok()?;
        id3(&data, header[3], header[5], &mut tags);
    }
    skip_tag(&mut file).ok()?;
    let mut head = [0; 4];
    if file.read_exact(&mut head).is_ok() && &head == b"fLaC" {
        for _ in 0..128 {
            if file.read_exact(&mut head).is_err() {
                break;
            }
            let size = u32::from_be_bytes([0, head[1], head[2], head[3]]);
            if head[0] & 127 == 4 {
                if size as usize <= MAX {
                    let mut data = vec![0; size as usize];
                    if file.read_exact(&mut data).is_ok() {
                        comments(&data, &mut tags);
                    }
                }
                break;
            }
            file.seek(SeekFrom::Current(i64::from(size))).ok()?;
            if head[0] & 128 != 0 {
                break;
            }
        }
    }
    Some(tags.join("\n"))
}
#[cfg(test)]
#[test]
fn text_tags_ignore_short_and_unknown_fields() {
    let mut tags = vec![];
    let data = b"TPE1\0\0\0\x05\0\0\x03BandTIT2\0\0\0\x05\0\0\x01\xff\xfeA\0";
    for version in [3, 4] {
        for end in 0..=data.len() {
            id3(&data[..end], version, 0, &mut tags);
        }
    }
    assert_eq!(tags, ["Artist · Band", "Title · A"]);
    for version in [3, 4] {
        let mut found = Vec::new();
        id3(
            b"TPOS\0\0\0\x04\0\0\x031/2TBPM\0\0\0\x04\0\0\x03120TSRC\0\0\0\x0d\0\0\x03ZZAAA9900001",
            version,
            0,
            &mut found,
        );
        assert_eq!(found, ["Disc · 1/2", "BPM · 120", "ISRC · ZZAAA9900001"]);
    }
    for version in [3, 4] {
        let mut custom = Vec::new();
        for body in [
            &b"\x03Scene\0Caf\xc3\xa9"[..],
            b"\x01\xff\xfeX\0\0\0\xff\xfeY\0",
            b"\x02\0X\0\0\0Y",
            b"\0Scene\0Caf\xe9",
            b"\x03No delimiter",
            b"\x03\0Blank",
            b"\x03Bad\nname\0Value",
            b"\x03Key\0A\0B",
            b"\x01\xff\xfeZ\0\0\0\xfe\xff\0Y",
        ] {
            let mut frame = b"TXXX\0\0\0\0\0\0".to_vec();
            frame[7] = body.len() as u8;
            frame.extend(body);
            id3(&frame, version, 0, &mut custom);
        }
        assert_eq!(custom, ["Custom (Scene) · Café", "Custom (X) · Y"]);
    }
    let mut metadata = vec![0u8; 4];
    let entries = [
        "discnumber=2",
        "Performer=Ana",
        "PERFORMER=Ana",
        "LOCATION=Room A",
        "COMMENT=bad\nline",
    ];
    metadata.extend((entries.len() as u32).to_le_bytes());
    for line in entries {
        metadata.extend((line.len() as u32).to_le_bytes());
        metadata.extend(line.as_bytes());
    }
    let mut found = Vec::new();
    comments(&metadata, &mut found).unwrap();
    assert_eq!(found, ["Disc · 2", "Performer · Ana", "Location · Room A"]);
    for i in 0..40 {
        add(&mut found, "Performer", &format!("Guest {i}"));
    }
    assert_eq!(found.len(), 32);
    assert_eq!(found.last().unwrap(), "Performer · Guest 28");
    let next = b"TPE1\0\0\0\x05\0\0\x03Band";
    for invalid in [
        &b"TIT2\0\0\0\x04\0\x01\xff\0\0\0"[..],
        b"TIT2\0\0\0\x01\0\x01\0",
    ] {
        let mut found = vec![];
        id3(&[invalid, next].concat(), 4, 0, &mut found);
        assert_eq!(found, ["Artist · Band"]);
    }
    for (version, flags, ext, frame) in [
        (
            3,
            0xc0,
            &b"\0\0\0\x06\0\0\0\0\0\0"[..],
            &b"TIT2\0\0\0\x03\0\0\0\xff\0\xe1"[..],
        ),
        (
            4,
            0x40,
            b"\0\0\0\x06\x01\0",
            b"TIT2\0\0\0\x08\0\x03\0\0\0\x03\0\xff\0\xe1",
        ),
        (4, 0x80, b"", b"TIT2\0\0\0\x04\0\0\0\xff\0\xe1"),
    ] {
        let payload = [ext, frame, next].concat();
        let file = tempfile::NamedTempFile::new().unwrap();
        let data = [
            &b"ID3"[..],
            &[version, 0, flags, 0, 0, 0, payload.len() as u8],
            &payload,
        ]
        .concat();
        std::fs::write(file.path(), &data).unwrap();
        assert_eq!(read(file.path()).unwrap(), "Title · ÿá\nArtist · Band");
        assert_eq!(std::fs::read(file.path()).unwrap(), data);
        for end in 0..payload.len() {
            id3(&payload[..end], version, flags, &mut vec![]);
        }
    }
    assert!(sync(&[0xff; 4]).is_none());
    assert!(comments(&[0xff; 4], &mut tags).is_none());
}
