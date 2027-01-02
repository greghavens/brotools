//! Developer harness for the interchange validators. Not part of the product.
use std::path::Path;

fn main() -> brotools_engine::Result<()> {
    let mut args = std::env::args().skip(1).collect::<Vec<_>>();
    let mut flag = |name: &str| {
        let found = args.first().is_some_and(|a| a == name);
        if found {
            args.remove(0);
        }
        found
    };
    let takes = flag("--takes");
    let strict = flag("--require-hashes");
    let rate = if flag("--aaf-rate") {
        if takes || strict || args.is_empty() {
            return Err("expected --aaf-rate HZ SOURCE [AUDIO] NEW_FOLDER".into());
        }
        Some(args.remove(0).parse::<u32>()?)
    } else {
        None
    };
    if args.iter().any(|a| a.starts_with("--")) {
        return Err("options go first".into());
    }
    let (source, audio, dest) = match args.as_slice() {
        [source, dest] => (
            source,
            Path::new(source)
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
            dest,
        ),
        [source, audio, dest] => (source, Path::new(audio), dest),
        _ => return Err("[--takes] [--require-hashes] SOURCE [AUDIO] NEW_FOLDER".into()),
    };
    if let Some(hz) = rate {
        println!(
            "{}",
            brotools_session_import::convert_aaf_at(Path::new(source), audio, Path::new(dest), hz)?
                .display()
        );
        return Ok(());
    }
    let convert = if strict {
        brotools_session_import::convert_verified
    } else {
        brotools_session_import::convert_with_options
    };
    println!(
        "{}",
        convert(Path::new(source), audio, Path::new(dest), takes)?.display()
    );
    Ok(())
}
