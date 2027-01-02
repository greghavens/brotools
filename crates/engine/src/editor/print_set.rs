//! The whole directory is the commit unit. Both directory trees have
//! permanent names before exchange, so no destructor can retire a backup.
use super::*;
use std::fs;

/// A candidate platform. The filesystem still has to accept a directory
/// exchange, with no fallback to sequential renames.
pub const PRINT_SET_EXCHANGE: bool = cfg!(any(target_os = "linux", target_os = "macos"));

pub struct PrintPatch<'a> {
    pub path: PathBuf,
    pub known: String,
    pub at: u64,
    pub parts: Vec<(&'a Path, &'a str, std::ops::Range<u64>)>,
}

const CHANGED: &str = "AudioSuite print set changed or is shared";

fn check(folder: &Path, entries: &[(PathBuf, String)]) -> Result<()> {
    let info = folder.symlink_metadata()?;
    if !info.is_dir() || info.permissions().readonly() || folder.canonicalize()? != folder {
        return Err(CHANGED.into());
    }
    let mut expected = entries
        .iter()
        .map(|(name, _)| name.as_os_str())
        .collect::<BTreeSet<_>>();
    for child in fs::read_dir(folder)? {
        if !expected.remove(child?.file_name().as_os_str()) {
            return Err(CHANGED.into());
        }
    }
    if !expected.is_empty() {
        return Err(CHANGED.into());
    }
    for (name, digest) in entries {
        let path = folder.join(name);
        let info = path.symlink_metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if info.nlink() != 1 {
                return Err(CHANGED.into());
            }
        }
        if !info.is_file()
            || info.permissions().readonly()
            || assets::file_sha256(&path)? != *digest
        {
            return Err(CHANGED.into());
        }
    }
    Ok(())
}

fn sync(folder: &Path) -> Result<()> {
    fs::File::open(folder)?.sync_all()?;
    Ok(())
}

/// Only an entire freshly printed set may move. The caller verifies project
/// ownership, format and reference counts before requesting the exchange.
/// The callback publishes the new session, or declines it without committing.
pub fn replace_print_set(
    patches: &[PrintPatch<'_>],
    place: impl FnOnce(&[(PathBuf, String)]) -> Result<()>,
) -> Result<()> {
    if !PRINT_SET_EXCHANGE || patches.len() < 2 {
        return Err("Atomic print folder exchange unavailable".into());
    }
    let folder = parent(&patches[0].path);
    let label = folder
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|n| n.starts_with("AudioSuite-"))
        .ok_or(CHANGED)?;
    let mut names = BTreeSet::new();
    let mut original = Vec::new();
    for p in patches {
        let name = p.path.file_name().ok_or(CHANGED)?;
        if parent(&p.path) != folder
            || !names.insert(name)
            || p.path.extension().is_none_or(|e| e != "wav")
        {
            return Err(CHANGED.into());
        }
        original.push((PathBuf::from(name), p.known.clone()));
    }
    let _lock = turn(folder)?;
    let _files = names
        .iter()
        .map(|n| turn(&folder.join(n)))
        .collect::<Result<Vec<_>>>()?;
    check(folder, &original)?;
    let mut identities = original.clone();
    identities.sort();
    let digest = assets::sha256(&serde_json::to_vec(&identities)?);
    let backup = folder.with_file_name(format!("{label}-backup-{digest}"));
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&backup)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(&backup);
    created.map_err(|e| format!("Cannot create {} ({e})", backup.display()))?;
    let mut staged = Vec::new();
    let install = (|| -> Result<()> {
        for (p, (name, _)) in patches.iter().zip(&original) {
            let mut temp = tempfile::NamedTempFile::new_in(&backup)?;
            let hash = patch_wav(&mut temp, &p.path, &p.known, p.at, &p.parts)?;
            temp.as_file()
                .set_permissions(p.path.metadata()?.permissions())?;
            temp.as_file().sync_all()?;
            temp.persist_noclobber(backup.join(name))?;
            staged.push((name.clone(), hash));
        }
        check(&backup, &staged)?;
        check(folder, &original)?;
        sync(&backup)?;
        sync(folder)?;
        sync(parent(folder))?;
        trade(folder, &backup)
            .map_err(|e| format!("Cannot exchange print folders atomically ({e})"))?;
        Ok(())
    })();
    let cleanup = |reason: Box<dyn std::error::Error>| -> Result<()> {
        // Never remove a folder recursively or delete an unverified entry.
        let clean = (|| -> Result<()> {
            check(&backup, &staged)?;
            for (name, _) in &staged {
                fs::remove_file(backup.join(name))?;
            }
            fs::remove_dir(&backup)?;
            Ok(())
        })();
        match clean {
            Ok(()) => Err(reason),
            Err(e) => {
                Err(format!("{reason}. Check {} before retrying ({e})", backup.display()).into())
            }
        }
    };
    if let Err(e) = install {
        return cleanup(e);
    }
    let publish = (|| -> Result<()> {
        sync(parent(folder))?;
        check(&backup, &original)?;
        check(folder, &staged)?;
        let updates = staged
            .iter()
            .map(|(name, hash)| (backup.join(name), hash.clone()))
            .collect::<Vec<_>>();
        place(&updates)
    })();
    if let Err(e) = publish {
        let restore = (|| -> Result<()> {
            check(&backup, &original)?;
            check(folder, &staged)?;
            trade(folder, &backup)?;
            sync(parent(folder))?;
            check(folder, &original)
        })();
        if let Err(why) = restore {
            return Err(format!(
                "{e}. Cannot verify rollback ({why}). No cleanup attempted. Check {} and {}",
                folder.display(),
                backup.display()
            )
            .into());
        }
        return cleanup(e);
    }
    Ok(())
}

#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
mod tests {
    use super::*;
    #[test]
    fn all_prints_move_together_or_none_do() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let folder = dir.path().canonicalize()?.join("AudioSuite-Test");
        fs::create_dir(&folder)?;
        let input = dir.path().join("new.wav");
        fs::write(&input, b"abc")?;
        let hash = assets::sha256(b"abc");
        let mut patches = Vec::new();
        for name in ["one.wav", "two.wav", "three.wav"] {
            let path = folder.join(name);
            fs::write(&path, b"12345")?;
            patches.push(PrintPatch {
                path,
                known: assets::sha256(b"12345"),
                at: 1,
                parts: vec![(&input, &hash, 0..3)],
            });
        }
        let unchanged = || -> Result<()> {
            for p in &patches {
                assert_eq!(fs::read(&p.path)?, b"12345");
            }
            assert_eq!(fs::read_dir(dir.path())?.count(), 2);
            Ok(())
        };
        let extra = folder.join("foreign");
        fs::write(&extra, b"keep")?;
        assert!(replace_print_set(&patches, |_| panic!()).is_err());
        assert_eq!(fs::read(&extra)?, b"keep");
        fs::remove_file(&extra)?;
        unchanged()?;
        let extra = dir.path().join("outside");
        fs::hard_link(&patches[1].path, &extra)?;
        assert!(replace_print_set(&patches, |_| panic!()).is_err());
        fs::remove_file(&extra)?;
        fs::rename(&patches[1].path, &extra)?;
        std::os::unix::fs::symlink(&extra, &patches[1].path)?;
        assert!(replace_print_set(&patches, |_| panic!()).is_err());
        fs::remove_file(&patches[1].path)?;
        fs::rename(&extra, &patches[1].path)?;
        unchanged()?;
        let mut backup = None;
        let err = replace_print_set(&patches, |updates| {
            for (p, (old, _)) in patches.iter().zip(updates) {
                assert_eq!(fs::read(old)?, b"12345");
                assert_eq!(fs::read(&p.path)?, b"1abc5");
            }
            backup = updates[0].0.parent().map(Path::to_owned);
            Err("declined".into())
        })
        .unwrap_err();
        assert_eq!(err.to_string(), "declined");
        unchanged()?;
        let backup = backup.unwrap();
        fs::create_dir(&backup)?;
        assert!(replace_print_set(&patches, |_| panic!()).is_err());
        fs::remove_dir(&backup)?;
        unchanged()?;
        patches[2].at = 4;
        assert!(replace_print_set(&patches, |_| panic!()).is_err());
        assert_eq!(fs::read_dir(dir.path())?.count(), 2);
        for p in &patches {
            assert_eq!(fs::read(&p.path)?, b"12345");
        }
        // If something else appears after publication, do not move or
        // retire it. The complete old set still has its predictable name.
        patches[2].at = 1;
        let error = replace_print_set(&patches, |_| {
            fs::write(folder.join("external"), b"other")?;
            Err("placement declined".into())
        })
        .unwrap_err();
        assert!(error.to_string().contains("Cannot verify rollback"));
        assert_eq!(fs::read(folder.join("external"))?, b"other");
        for p in &patches {
            assert_eq!(fs::read(&p.path)?, b"1abc5");
            assert_eq!(
                fs::read(backup.join(p.path.file_name().unwrap()))?,
                b"12345"
            );
        }
        Ok(())
    }
}
