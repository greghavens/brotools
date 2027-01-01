//! Optional human-readable tags. The recording remains the authority for all metadata.
use super::*;
const MAX: usize = 1 << 20;
const FIELDS: [(&str, &str, &str); 8] = [
    ("TITLE", "TIT2", "Title"),
    ("ARTIST", "TPE1", "Artist"),
    ("ALBUM", "TALB", "Album"),
    ("ALBUMARTIST", "TPE2", "Album artist"),
    ("TRACKNUMBER", "TRCK", "Track"),
    ("GENRE", "TCON", "Genre"),
    ("DATE", "TDRC", "Date"),
    ("COMPOSER", "TCOM", "Composer"),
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
fn id3(mut data: &[u8], version: u8, tags: &mut Vec<String>) -> Option<()> {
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
        if header[9] != 0 {
            continue;
        }
        let code = std::str::from_utf8(&header[..4]).ok()?;
        let code = if code == "TYER" { "TDRC" } else { code };
        if let Some((_, _, name)) = FIELDS.iter().find(|f| f.1 == code)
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
        && header[5] & 0xc0 == 0
        && let Some(size) = sync(&header[6..]).filter(|&n| n <= MAX)
    {
        let mut data = vec![0; size];
        file.read_exact(&mut data).ok()?;
        id3(&data, header[3], &mut tags);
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
            id3(&data[..end], version, &mut tags);
        }
    }
    assert_eq!(tags, ["Artist · Band", "Title · A"]);
    assert!(sync(&[0xff; 4]).is_none());
    assert!(comments(&[0xff; 4], &mut tags).is_none());
}
