//! AAF structured storage, little-endian properties and ordered strong references.
use brotools_engine::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

pub(super) type Container = cfb::CompoundFile<File>;
pub(super) type Id = [u8; 32];
#[derive(Clone)]
pub(super) struct Object {
    pub path: PathBuf,
    pub kind: u8,
    fields: BTreeMap<u16, Vec<u8>>,
}

fn text(bytes: &[u8]) -> Result<String> {
    if !bytes.len().is_multiple_of(2) {
        return Err("invalid UTF-16 length".into());
    }
    let words = bytes
        .as_chunks()
        .0
        .iter()
        .map(|b| u16::from_le_bytes(*b))
        .collect::<Vec<_>>();
    let s = String::from_utf16(&words)?;
    Ok(s.trim_end_matches('\0').to_owned())
}

fn member(bytes: &[u8]) -> Result<String> {
    let name = text(bytes)?;
    if name.is_empty()
        || name.contains(['/', '\\', ':', '\0'])
        || matches!(name.as_str(), "." | "..")
    {
        return Err("invalid AAF storage member".into());
    }
    Ok(name)
}

fn metadata(file: &mut Container, path: &Path) -> Result<Vec<u8>> {
    let mut stream = file.open_stream(path)?;
    if stream.len() > 16 * 1024 * 1024 {
        return Err("oversize AAF metadata stream".into());
    }
    let mut buf = Vec::new();
    stream.read_to_end(&mut buf)?;
    Ok(buf)
}

impl Object {
    /// The embedded stereo PCM profile carries only sample rate, length,
    /// audio rate, width, channel count, alignment and average byte rate.
    /// Reject layout, codec, locator and vendor overrides for paired slots.
    pub fn plain_stereo_pcm(&self) -> Result<bool> {
        Ok(self.kind == 0x48
            && self.fields.len() == 7
            && [0x3001, 0x3002, 0x3d03, 0x3d01, 0x3d07, 0x3d0a, 0x3d09]
                .into_iter()
                .all(|id| self.has(id))
            && self.number(0x3d07)? == 2)
    }

    /// Expand references only on a composition event. List order defines
    /// channel order and the ordinary reference must agree with its first ID.
    pub fn mono_group(&self) -> Result<Option<Vec<Self>>> {
        if !self.has(0x1104) {
            return Ok(None);
        }
        let (ids, tail) = self.field(0x1104)?.as_chunks::<4>();
        let mut seen = BTreeSet::new();
        if self.kind != 0x11
            || self.has(0x1103)
            || !(2..=8).contains(&ids.len())
            || !tail.is_empty()
            || ids.iter().any(|id| *id == [0; 4] || !seen.insert(*id))
            || (self.number(0x1102)? != 0 && self.field(0x1102)? != ids[0])
        {
            return Err("unsupported mono slot channel selection".into());
        }
        Ok(Some(
            ids.iter()
                .map(|id| {
                    let mut one = self.clone();
                    one.fields.remove(&0x1104);
                    one.fields.insert(0x1102, id.to_vec());
                    one
                })
                .collect(),
        ))
    }

    pub fn read(file: &mut Container, path: PathBuf) -> Result<Self> {
        let class = *file.entry(&path)?.clsid().as_bytes();
        let kind =
            if class[..6] == [13, 1, 1, 1, 1, 1] && class[7..] == [0, 6, 14, 43, 52, 2, 6, 1, 1] {
                class[6]
            } else {
                0
            };
        let data = metadata(file, &path.join("properties"))?;
        if data.len() < 4 || data[0] != b'L' {
            return Err("unsupported AAF byte order or incomplete header".into());
        }
        let count = usize::from(u16::from_le_bytes([data[2], data[3]]));
        let mut pos = 4 + count * 6;
        let table = data.get(4..pos).ok_or("truncated AAF property index")?;
        let mut fields = BTreeMap::new();
        for entry in table.as_chunks::<6>().0 {
            let id = u16::from_le_bytes([entry[0], entry[1]]);
            let length = usize::from(u16::from_le_bytes([entry[4], entry[5]]));
            let value = data
                .get(pos..pos + length)
                .ok_or("truncated AAF property")?;
            if fields.insert(id, value.to_vec()).is_some() {
                return Err("duplicate AAF property".into());
            }
            pos += length;
        }
        Ok(Self { path, kind, fields })
    }
    pub fn field(&self, id: u16) -> Result<&[u8]> {
        self.fields
            .get(&id)
            .map(Vec::as_slice)
            .ok_or_else(|| format!("{} missing AAF property {id:#06x}", self.path.display()).into())
    }
    pub fn has(&self, id: u16) -> bool {
        self.fields.contains_key(&id)
    }
    pub fn name(&self, id: u16) -> Result<String> {
        self.fields
            .get(&id)
            .map_or_else(|| Ok(String::new()), |v| text(v))
    }
    pub fn id(&self, field: u16) -> Result<Id> {
        Ok(self.field(field)?.try_into()?)
    }
    pub fn number(&self, id: u16) -> Result<u32> {
        Ok(u32::from_le_bytes(self.field(id)?.try_into()?))
    }
    pub fn frames(&self, id: u16) -> Result<u64> {
        Ok(
            u64::try_from(i64::from_le_bytes(self.field(id)?.try_into()?))
                .map_err(|_| "negative frame count or origin")?,
        )
    }
    pub fn rate(&self, id: u16) -> Result<u32> {
        let raw: [u8; 8] = self.field(id)?.try_into()?;
        let top = i32::from_le_bytes(raw[..4].try_into()?);
        let bottom = i32::from_le_bytes(raw[4..].try_into()?);
        if top <= 0 || bottom <= 0 || top % bottom != 0 {
            return Err("AAF audio requires integral sample rates".into());
        }
        Ok((top / bottom) as u32)
    }
    pub fn child(&self, file: &mut Container, id: u16) -> Result<Self> {
        Self::read(file, self.path.join(member(self.field(id)?)?))
    }
    pub fn essence_path(&self) -> Result<PathBuf> {
        let value = self
            .field(0x2702)?
            .strip_prefix(b"U")
            .ok_or("unsupported AAF essence stream encoding")?;
        Ok(self.path.join(member(value)?))
    }
    pub fn children(&self, file: &mut Container, id: u16) -> Result<Vec<PathBuf>> {
        let prefix = member(self.field(id)?)?;
        let index = metadata(file, &self.path.join(format!("{prefix} index")))?;
        let count = u32::from_le_bytes(
            index
                .get(..4)
                .ok_or("truncated reference index")?
                .try_into()?,
        ) as usize;
        let (header, stride) = match id {
            0x1901 | 0x1902 => {
                if index.get(14) != Some(&32) {
                    return Err("invalid mob set key size".into());
                }
                (15, 40)
            }
            _ => (12, 4),
        };
        if count > 250_000 || index.len() != header + count * stride {
            return Err("invalid AAF reference index size".into());
        }
        let mut paths = Vec::with_capacity(count);
        let mut seen = BTreeSet::new();
        for item in index[header..].chunks_exact(stride) {
            let key = u32::from_le_bytes(item[..4].try_into()?);
            if !seen.insert(key) {
                return Err("duplicate AAF storage reference".into());
            }
            paths.push(self.path.join(format!("{prefix}{{{key:x}}}")));
        }
        Ok(paths)
    }
    pub fn audio(&self) -> Result<bool> {
        let reference = self.field(0x0201)?;
        if reference.len() != 21 || reference[4] != 16 {
            return Err("invalid data definition reference".into());
        }
        Ok(matches!(
            &reference[5..],
            [2, 2, 3, 1, 0, 2, 0, 0, 6, 14, 43, 52, 4, 1, 1, 1]
                | [
                    0xe1, 0xeb, 0xe1, 0x78, 0xef, 0x6c, 0xd2, 0x11, 0x80, 0x7d, 0, 0x60, 8, 0x14,
                    0x3e, 0x6f
                ]
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn encoded(name: &str) -> Vec<u8> {
        name.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    #[test]
    fn member_is_one_storage_name() {
        for name in ["", ".", "..", "a/b", "C:bad", "sub\\item", "a\0b"] {
            assert!(member(&encoded(name)).is_err());
        }
        assert_eq!(member(&encoded("Chœur{1}")).unwrap(), "Chœur{1}");
        assert!(member(&[1]).is_err());
    }

    #[test]
    fn invalid_property_tables_are_rejected() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut file = cfb::create(dir.path().join("sample.aaf"))?;
        for data in [
            &b"L "[..],
            b"B \0\0",
            b"L \x01\0",
            b"L \x01\0\x01\0\x82\0\x01\0",
            b"L \x02\0\x01\0\x82\0\0\0\x01\0\x82\0\0\0",
        ] {
            file.create_stream("/properties")?.write_all(data)?;
            assert!(Object::read(&mut file, "/".into()).is_err());
        }
        Ok(())
    }

    #[test]
    fn references_follow_vector_order_and_reject_duplicate_keys() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut file = cfb::create(dir.path().join("index.aaf"))?;
        let obj = Object {
            path: "/".into(),
            kind: 0x0f,
            fields: BTreeMap::from([(0x1001, encoded("Parts"))]),
        };
        for last in [1u32, 12] {
            let data: Vec<u8> = [2u32, 13, 0, 12, last]
                .into_iter()
                .flat_map(u32::to_le_bytes)
                .collect();
            file.create_stream("/Parts index")?.write_all(&data)?;
            let entries = obj.children(&mut file, 0x1001);
            if last == 12 {
                assert!(entries.is_err())
            } else {
                assert_eq!(
                    entries?,
                    [PathBuf::from("/Parts{c}"), PathBuf::from("/Parts{1}")]
                );
            }
        }
        Ok(())
    }
}
