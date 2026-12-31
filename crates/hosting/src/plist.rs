//! Which program a bundle names in its Info.plist. That is a file of others, in one of
//! two ways to write it, and only this one entry of it matters here.
use super::Result;
use std::{io::Read, path::Path};

const KEY: &str = "CFBundleExecutable";
/// Such a file has a few kilobytes.
const MOST: u64 = 4 << 20;

/// None if there is no such file, or if it does not name one.
pub(crate) fn program(file: &Path) -> Result<Option<String>> {
    match std::fs::metadata(file) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        // Whoever opens a pipe waits for the other end.
        Ok(about) if !about.is_file() => return Err("the Info.plist is no file".into()),
        about => _ = about?,
    }
    let mut bytes = vec![];
    let file = std::fs::File::open(file)?;
    file.take(MOST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST {
        return Err("the Info.plist is too large".into());
    }
    named(&bytes)
}
fn named(bytes: &[u8]) -> Result<Option<String>> {
    if bytes.starts_with(b"bplist") {
        return binary(bytes).ok_or("the Info.plist is damaged".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the Info.plist cannot be read")?;
    xml(text).ok_or("the Info.plist is damaged".into())
}

/// Of the outermost entries. None if it makes no sense.
fn xml(mut rest: &str) -> Option<Option<String>> {
    let (mut depth, mut any, mut next) = (0usize, false, false);
    while let Some(at) = rest.find('<') {
        rest = &rest[at..];
        if let Some(note) = rest.strip_prefix("<!--") {
            rest = note.split_once("-->")?.1;
            continue;
        }
        let (tag, more) = rest[1..].split_once('>')?;
        rest = more;
        if tag.starts_with('?') {
            continue;
        }
        if tag.starts_with('!') {
            // Only the usual line, and nothing that defines words of its own.
            if tag.contains('[') {
                return None;
            }
            continue;
        }
        let empty = tag.ends_with('/');
        let name = tag.trim_end_matches('/').split_whitespace().next()?;
        match name {
            "/dict" | "/array" => depth = depth.checked_sub(1)?,
            "/plist" | "plist" => {}
            _ if next && name != "string" => return None,
            "dict" | "array" => {
                any = true;
                depth += usize::from(!empty);
            }
            _ if empty => {
                if next {
                    return Some(Some(String::new()));
                }
            }
            _ => {
                let (own, more) = rest.split_once(&format!("</{name}>"))?;
                rest = more;
                if next {
                    return Some(Some(words(own)?));
                }
                next = name == "key" && depth == 1 && words(own)? == KEY;
            }
        }
    }
    (any && depth == 0 && !next).then_some(None)
}
/// What is written between two tags.
fn words(mut own: &str) -> Option<String> {
    let mut all = String::new();
    while let Some(at) = own.find(['<', '&']) {
        all += &own[..at];
        own = &own[at..];
        if let Some(note) = own.strip_prefix("<!--") {
            own = note.split_once("-->")?.1;
        } else if let Some(plain) = own.strip_prefix("<![CDATA[") {
            let (plain, more) = plain.split_once("]]>")?;
            all += plain;
            own = more;
        } else {
            let (word, more) = own.strip_prefix('&')?.split_once(';')?;
            all.push(match word {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                _ => {
                    let number = word.strip_prefix('#')?;
                    let number = match number.strip_prefix('x') {
                        Some(hex) => u32::from_str_radix(hex, 16),
                        None => number.parse(),
                    };
                    char::from_u32(number.ok()?)?
                }
            });
            own = more;
        }
    }
    all += own;
    Some(all)
}

/// The same in the other way. Every place in there is looked at before it is used.
fn binary(all: &[u8]) -> Option<Option<String>> {
    let end = all.get(all.len().checked_sub(32)?..)?;
    let number = |bytes: &[u8]| {
        let sound = !bytes.is_empty() && bytes.len() <= 8;
        let number = bytes.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
        sound.then_some(usize::try_from(number).ok()?)
    };
    let (wide, own) = (usize::from(end[6]), usize::from(end[7]));
    let (count, top) = (number(&end[8..16])?, number(&end[16..24])?);
    let table = number(&end[24..])?;
    let part = |from: usize, long: usize| all.get(from..from.checked_add(long)?);
    // Its kind, how much is in it, and where that begins.
    let object = |n: usize| {
        let place = table.checked_add(n.checked_mul(wide)?)?;
        let at = number(part(place, wide).filter(|_| n < count)?)?;
        let mark = *all.get(at)?;
        let least = usize::from(mark & 15);
        if least < 15 || !matches!(mark >> 4, 5 | 6 | 13) {
            return Some((mark >> 4, least, at + 1));
        }
        // More than that is a number of its own.
        let size = *all.get(at + 1)?;
        let long = 1usize.checked_shl(u32::from(size & 15))?;
        let many = number(part(at + 2, long).filter(|_| size >> 4 == 1)?)?;
        Some((mark >> 4, many, at + 2 + long))
    };
    let text = |n: usize| match object(n)? {
        (5, long, at) => Some(String::from_utf8_lossy(part(at, long)?).into_owned()),
        (6, long, at) => {
            let pairs = part(at, long.checked_mul(2)?)?.as_chunks().0;
            let all = pairs.iter().map(|p| u16::from_be_bytes(*p));
            String::from_utf16(&all.collect::<Vec<_>>()).ok()
        }
        _ => None,
    };
    let (13, many, at) = object(top)? else {
        return None;
    };
    let long = many.checked_mul(own)?;
    let (keys, values) = (part(at, long)?, part(at.checked_add(long)?, long)?);
    if many == 0 || own == 0 {
        return Some(None);
    }
    for (key, value) in keys.chunks_exact(own).zip(values.chunks_exact(own)) {
        // A key is always text.
        if text(number(key)?)? == KEY {
            return text(number(value)?).map(Some);
        }
    }
    Some(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn told(text: &str) -> Result<Option<String>> {
        let head =
            r#"<?xml version="1.0"?><!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "x">"#;
        named(format!("{head}<plist version=\"1.0\">{text}</plist>").as_bytes())
    }
    #[test]
    fn only_the_entry_of_the_bundle_itself_counts() {
        let key = |key: &str, value: &str| format!("<key>{key}</key>\n<string>{value}</string>");
        let own = key(KEY, "Own &amp; &#x41;<!-- no --><![CDATA[<b>]]>");
        let other = key(KEY, "Other");
        for text in [
            format!("<dict>{own}</dict>"),
            format!("<dict><!-- {other} -->{own}</dict>"),
            format!("<dict><key>A</key><dict>{other}</dict>{own}</dict>"),
            format!(
                "<dict><key>A</key><array><dict>{other}</dict></array><key>B</key><true/>{own}</dict>"
            ),
        ] {
            assert_eq!(
                told(&text).unwrap().as_deref(),
                Some("Own & A<b>"),
                "{text}"
            );
        }
        for none in [
            "<dict/>",
            "<dict><key>A</key><dict><key>CFBundleExecutable</key><string>B</string></dict></dict>",
        ] {
            assert_eq!(told(none).unwrap(), None);
        }
        for wrong in [
            "",
            "<dict>",
            "</dict>",
            "<dict><key>CFBundleExecutable</key><true/></dict>",
            "<dict><key>CFBundleExecutable</key></dict>",
            "<dict><key>CFBundleExecutable</key><string>A</dict>",
            "<dict><key>CFBundleExecutable</key><string>&own;</string></dict>",
        ] {
            assert!(told(wrong).is_err(), "{wrong}");
        }
        assert!(named(b"\xff\xfe<\0").is_err());
    }
    /// These objects in a file as the system writes them. The first is the outermost.
    fn file(objects: &[Vec<u8>]) -> Vec<u8> {
        let mut all = b"bplist00".to_vec();
        let mut places = vec![];
        for own in objects {
            places.push(all.len() as u16);
            all.extend(own);
        }
        let table = all.len() as u64;
        places.iter().for_each(|p| all.extend(p.to_be_bytes()));
        all.extend([0, 0, 0, 0, 0, 0, 2, 1]);
        all.extend((objects.len() as u64).to_be_bytes());
        all.extend(0u64.to_be_bytes());
        all.extend(table.to_be_bytes());
        all
    }
    fn ascii(text: &str) -> Vec<u8> {
        let mut own = match text.len() {
            n if n < 15 => vec![0x50 | n as u8],
            n => vec![0x5f, 0x10, n as u8],
        };
        own.extend(text.bytes());
        own
    }
    fn wide(text: &str) -> Vec<u8> {
        let all = text.encode_utf16().collect::<Vec<_>>();
        let mut own = vec![0x60 | all.len() as u8];
        own.extend(all.iter().flat_map(|c| c.to_be_bytes()));
        own
    }
    #[test]
    fn the_same_is_found_in_a_binary_one() {
        let made = file(&[
            vec![0xd2, 1, 3, 2, 4],
            ascii("CFBundleName"),
            ascii("Other"),
            ascii(KEY),
            ascii("The Program"),
        ]);
        assert_eq!(named(&made).unwrap().as_deref(), Some("The Program"));
        let made = file(&[vec![0xd1, 1, 2], ascii(KEY), wide("Größe")]);
        assert_eq!(named(&made).unwrap().as_deref(), Some("Größe"));
        let made = file(&[vec![0xd1, 1, 2], ascii("CFBundleName"), ascii("Other")]);
        assert_eq!(named(&made).unwrap(), None);
        assert_eq!(named(&file(&[vec![0xd0]])).unwrap(), None);
        // A value that is no text, and a list in place of the entries.
        assert!(named(&file(&[vec![0xd1, 1, 2], ascii(KEY), vec![9]])).is_err());
        assert!(named(&file(&[vec![0xa0]])).is_err());
    }
    #[test]
    fn whatever_is_wrong_in_a_binary_one_is_only_an_error() {
        let made = file(&[vec![0xd1, 1, 2], ascii(KEY), ascii("The Program")]);
        for n in 0..made.len() {
            let _ = named(&made[..n]);
            for x in [0, 1, 0x0f, 0x5f, 0x7f, 0xdf, 0xff] {
                let mut bad = made.clone();
                bad[n] = x;
                let _ = named(&bad);
            }
        }
        assert!(named(b"bplist00").is_err());
    }
}
