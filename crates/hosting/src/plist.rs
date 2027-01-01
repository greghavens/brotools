//! Which program a bundle names in its Info.plist. That is a file of others, in one of
//! two ways to write it, and only this one entry of it matters here. And the numbers by which
//! the preset of an Audio Unit, which is such a file too, says what it is for.
use super::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    io::Read,
    path::Path,
};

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

/// The whole numbers that the outermost entries have by these names, each once. None also if
/// anything else in the file makes no sense.
pub(crate) fn numbers(bytes: &[u8], names: [&str; 3]) -> Option<[i128; 3]> {
    let all = match bytes.starts_with(b"bplist") {
        true => Binary::new(bytes)?.entries()?,
        false => Text(std::str::from_utf8(bytes).ok()?).entries()?,
    };
    let [a, b, c] = names.map(|n| all.get(n).copied().flatten());
    Some([a?, b?, c?])
}
/// The outermost entries, with those of them that are whole numbers.
type Entries = BTreeMap<String, Option<i128>>;
/// So many lists can be in each other.
const DEEP: usize = 64;

const SPACE: [char; 4] = [' ', '\t', '\n', '\r'];
/// Whether this has nothing but these attributes, each at most once and in this order.
fn has_only(mut own: &str, names: &[&str]) -> Option<()> {
    for name in names {
        let Some(rest) = own.trim_start_matches(SPACE).strip_prefix(name) else {
            continue;
        };
        own.strip_prefix(SPACE)?;
        let rest = rest.trim_start_matches(SPACE).strip_prefix('=')?;
        let rest = rest.trim_start_matches(SPACE);
        let mark = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
        let (value, more) = rest[1..].split_once(mark)?;
        if value.contains(['<', '&']) {
            return None;
        }
        own = more;
    }
    own.trim_matches(SPACE).is_empty().then_some(())
}
struct Text<'a>(&'a str);
impl<'a> Text<'a> {
    /// Goes on behind space and notes.
    fn skip(&mut self) -> Option<()> {
        loop {
            self.0 = self.0.trim_start_matches(SPACE);
            let Some(note) = self.0.strip_prefix("<!--") else {
                return Some(());
            };
            self.0 = note.split_once("-->")?.1;
        }
    }
    /// All of the next one but space at its end, and whether it is empty. With anything else
    /// in it, it is none that anybody knows.
    fn tag(&mut self) -> Option<(&'a str, bool)> {
        self.skip()?;
        let (tag, more) = self.0.strip_prefix('<')?.split_once('>')?;
        self.0 = more;
        let own = tag.strip_suffix('/');
        Some((own.unwrap_or(tag).trim_end_matches(SPACE), own.is_some()))
    }
    fn entries(mut self) -> Option<Entries> {
        self.0 = self.0.trim_start_matches('\u{feff}');
        if let Some(own) = self.0.strip_prefix("<?xml") {
            let (own, more) = own.split_once("?>")?;
            has_only(own, &["version", "encoding", "standalone"])?;
            self.0 = more;
        }
        self.skip()?;
        if let Some(own) = self.0.strip_prefix("<!DOCTYPE") {
            let (own, more) = own.split_once('>')?;
            self.0 = more;
            let after = |own: &'a str| Some(own.strip_prefix(SPACE)?.trim_start_matches(SPACE));
            let own = after(after(own)?.strip_prefix("plist")?)?;
            let (mut own, names) = match own.strip_prefix("PUBLIC") {
                Some(own) => (own, 2),
                None => (own.strip_prefix("SYSTEM")?, 1),
            };
            for _ in 0..names {
                let next = after(own)?;
                let quote = next.chars().next().filter(|c| matches!(c, '"' | '\''))?;
                own = next[1..].split_once(quote)?.1;
            }
            if !own.trim_matches(SPACE).is_empty() {
                return None;
            }
        }
        let (tag, false) = self.tag()? else {
            return None;
        };
        has_only(tag.strip_prefix("plist")?, &["version"])?;
        let all = match self.tag()? {
            ("dict", false) => self.dict(0)?,
            _ => return None,
        };
        let ends = self.tag()? == ("/plist", false);
        self.skip()?;
        (ends && self.0.is_empty()).then_some(all)
    }
    fn dict(&mut self, deep: usize) -> Option<Entries> {
        let mut all = Entries::new();
        loop {
            let key = match self.tag()? {
                ("/dict", false) => return Some(all),
                ("key", false) => self.words("key")?,
                _ => return None,
            };
            let tag = self.tag()?;
            if all.insert(key, self.value(tag, deep)?).is_some() {
                return None;
            }
        }
    }
    fn words(&mut self, name: &str) -> Option<String> {
        let (own, more) = self.0.split_once(&format!("</{name}"))?;
        self.0 = more.trim_start_matches(SPACE).strip_prefix('>')?;
        words(own)
    }
    fn value(&mut self, (name, empty): (&str, bool), deep: usize) -> Option<Option<i128>> {
        if deep >= DEEP {
            return None;
        }
        match (name, empty) {
            ("dict" | "array" | "string" | "data" | "true" | "false", true) => return Some(None),
            (_, true) => return None,
            ("dict", _) => return self.dict(deep + 1).map(|_| None),
            ("array", _) => loop {
                match self.tag()? {
                    ("/array", false) => return Some(None),
                    tag => self.value(tag, deep + 1)?,
                };
            },
            _ => {}
        }
        let own = self.words(name)?;
        let own = own.trim();
        let date = || {
            let like = own.bytes().zip(*b"0000-00-00T00:00:00Z");
            let fits = |(a, b): (u8, u8)| a == b || b == b'0' && a.is_ascii_digit();
            own.len() == 20 && like.into_iter().all(fits)
        };
        let data = |b: u8| b.is_ascii_alphanumeric() || b"+/=\t\n\r ".contains(&b);
        let fits = match name {
            "integer" => return own.parse().ok().map(Some),
            "string" => true,
            "real" => own.parse::<f64>().is_ok(),
            "true" | "false" => own.is_empty(),
            "data" => own.bytes().all(data),
            "date" => date(),
            _ => false,
        };
        fits.then_some(None)
    }
}

/// The same in the other way. Every place in there is looked at before it is used.
struct Binary<'a> {
    all: &'a [u8],
    /// How many bytes a place has, and the number of an object.
    wide: usize,
    own: usize,
    count: usize,
    top: usize,
    table: usize,
}
fn number(bytes: &[u8]) -> Option<usize> {
    let sound = !bytes.is_empty() && bytes.len() <= 8;
    let number = bytes.iter().fold(0u64, |n, b| n << 8 | u64::from(*b));
    usize::try_from(number).ok().filter(|_| sound)
}
impl<'a> Binary<'a> {
    fn new(all: &'a [u8]) -> Option<Self> {
        let end = all.get(all.len().checked_sub(32)?..)?;
        Some(Self {
            all,
            wide: end[6].into(),
            own: end[7].into(),
            count: number(&end[8..16])?,
            top: number(&end[16..24])?,
            table: number(&end[24..])?,
        })
    }
    fn part(&self, from: usize, long: usize) -> Option<&'a [u8]> {
        self.all.get(from..from.checked_add(long)?)
    }
    /// Its kind, how much is in it, and where that begins.
    fn object(&self, n: usize) -> Option<(u8, usize, usize)> {
        let place = self.table.checked_add(n.checked_mul(self.wide)?)?;
        let at = number(self.part(place, self.wide).filter(|_| n < self.count)?)?;
        let mark = *self.all.get(at)?;
        let least = usize::from(mark & 15);
        if least < 15 || !matches!(mark >> 4, 4..=6 | 10..=13) {
            return Some((mark >> 4, least, at + 1));
        }
        // More than that is a number of its own.
        let size = *self.all.get(at + 1)?;
        let long = 1usize.checked_shl(u32::from(size & 15))?;
        let many = number(self.part(at + 2, long).filter(|_| size >> 4 == 1)?)?;
        Some((mark >> 4, many, at + 2 + long))
    }
    fn text(&self, n: usize) -> Option<String> {
        match self.object(n)? {
            (5, long, at) => Some(String::from_utf8_lossy(self.part(at, long)?).into_owned()),
            (6, long, at) => {
                let pairs = self.part(at, long.checked_mul(2)?)?.as_chunks().0;
                let all = pairs.iter().map(|p| u16::from_be_bytes(*p));
                String::from_utf16(&all.collect::<Vec<_>>()).ok()
            }
            _ => None,
        }
    }
    /// The objects that so many numbers from there on name.
    fn names(&self, at: usize, many: usize) -> Option<Vec<usize>> {
        if many == 0 {
            return Some(vec![]);
        }
        let all = self.part(at, many.checked_mul(self.own)?)?;
        all.chunks_exact(self.own.max(1)).map(number).collect()
    }
    /// The names and the values of entries.
    fn pairs(&self, n: usize) -> Option<Vec<(usize, usize)>> {
        let (13, many, at) = self.object(n)? else {
            return None;
        };
        let keys = self.names(at, many)?;
        let values = self.names(at.checked_add(many.checked_mul(self.own)?)?, many)?;
        Some(keys.into_iter().zip(values).collect())
    }
    /// Looks at this and at all that is in it, unless that is `done` already.
    fn check(&self, n: usize, deep: usize, done: &mut BTreeSet<usize>) -> Option<()> {
        if done.contains(&n) {
            return Some(());
        }
        if deep >= DEEP {
            return None;
        }
        match self.object(n)? {
            (0, 0 | 8 | 9, _) => {}
            (1, size @ 0..=4, at) | (2, size @ 2..=3, at) | (3, size @ 3, at) => {
                self.part(at, 1 << size)?;
            }
            (4, long, at) => _ = self.part(at, long)?,
            (5 | 6, ..) => _ = self.text(n)?,
            (8, long, at) => _ = self.part(at, long + 1)?,
            (10..=12, many, at) => {
                for own in self.names(at, many)? {
                    self.check(own, deep + 1, done)?;
                }
            }
            (13, ..) => {
                let mut keys = BTreeSet::new();
                for (key, value) in self.pairs(n)? {
                    if !keys.insert(self.text(key)?) {
                        return None;
                    }
                    self.check(value, deep + 1, done)?;
                }
            }
            _ => return None,
        }
        done.insert(n);
        Some(())
    }
    fn entries(&self) -> Option<Entries> {
        self.check(self.top, 0, &mut BTreeSet::new())?;
        let whole = |n: usize| {
            let (1, size, at) = self.object(n)? else {
                return None;
            };
            let bytes = self.part(at, 1 << size)?;
            let own = bytes.iter().fold(0u128, |n, b| n << 8 | u128::from(*b));
            // Only the longer ones have a sign.
            Some(match size {
                3 => i128::from((own as u64).cast_signed()),
                _ => own.cast_signed(),
            })
        };
        let all = self.pairs(self.top)?.into_iter();
        all.map(|(key, value)| Some((self.text(key)?, whole(value))))
            .collect()
    }
}
fn binary(all: &[u8]) -> Option<Option<String>> {
    let own = Binary::new(all)?;
    for (key, value) in own.pairs(own.top)? {
        // A key is always text.
        if own.text(key)? == KEY {
            return own.text(value).map(Some);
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
