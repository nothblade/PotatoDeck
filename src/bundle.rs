//! A theme in one file (`*.potatotheme`), to give to somebody else: the settings and every picture they name.
//!
//! The file: `MAGIC`, the settings' length (u32) and text, the number of pictures (u32), and of each picture
//! its name's length (u32), name, size (u64) and bytes. All numbers little endian. In the text a picture's
//! path is `#n`, its place in the file, counted from 0.
//!
//! Such a file may come from anybody. Nothing in it decides where a file is written, or makes the deck open a
//! path of its own: pictures go to a folder of ours under cleaned names, and only `#n` is taken as a path.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};

pub const EXTENSION: &str = "potatotheme";
const MAGIC: &[u8] = b"PotatoDeck theme 1\n";
/// The most that is taken from a file.
const TEXT_MOST: u64 = 1 << 20;
const PICTURES_MOST: u32 = 300;
const BYTES_MOST: u64 = 1 << 30;

/// Stands for a picture that is not in the file: its place stays, so that what follows keeps its settings.
const MISSING: &str = "not in the theme file.png";

/// The settings with every picture's path replaced by what `new` makes of it.
fn with_paths(text: &str, mut new: impl FnMut(&str) -> String) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        match line.split_once('=') {
            Some((key, list)) if holds_paths(key) => {
                let entries: Vec<String> = list
                    .split('|')
                    .map(|entry| {
                        let (path, rest) = entry.find('*').map_or((entry, ""), |at| entry.split_at(at));
                        if path.trim().is_empty() { entry.to_string() } else { format!("{}{rest}", new(path.trim())) }
                    })
                    .collect();
                out += &format!("{key}={}\n", entries.join("|"));
            }
            _ => out += &format!("{line}\n"),
        }
    }
    out
}

fn holds_paths(key: &str) -> bool {
    matches!(key, "image" | "images" | "layers" | "knob_picture") || key.strip_prefix("panel").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Without the sizes of the windows and the colours used last, which are not part of a theme.
fn of_theme(text: &str) -> String {
    text.lines().filter(|line| !["width=", "settings_size=", "colours_used="].iter().any(|key| line.starts_with(key))).map(|line| format!("{line}\n")).collect()
}

/// Writes the settings `text` and their pictures into one file. The answer: how many pictures could not be
/// read and are not in it.
pub fn write(to: &Path, text: &str) -> Result<usize> {
    let mut paths: Vec<String> = Vec::new();
    let mut numbers: HashMap<String, Option<usize>> = HashMap::new();
    let text = with_paths(&of_theme(text), |path| {
        let n = *numbers.entry(path.to_string()).or_insert_with(|| {
            File::open(path).ok().filter(|f| f.metadata().is_ok_and(|m| m.is_file()))?;
            paths.push(path.to_string());
            Some(paths.len() - 1)
        });
        n.map_or_else(|| "#".to_string(), |n| format!("#{n}"))
    });
    let fresh = to.with_extension("tmp-theme");
    let written = (|| {
        let mut file = std::io::BufWriter::new(File::create(&fresh)?);
        file.write_all(MAGIC)?;
        file.write_all(&(text.len() as u32).to_le_bytes())?;
        file.write_all(text.as_bytes())?;
        file.write_all(&(paths.len() as u32).to_le_bytes())?;
        for path in &paths {
            let bytes = std::fs::read(path)?;
            let name = crate::layers::name_of(path);
            file.write_all(&(name.len() as u32).to_le_bytes())?;
            file.write_all(name.as_bytes())?;
            file.write_all(&(bytes.len() as u64).to_le_bytes())?;
            file.write_all(&bytes)?;
        }
        file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&fresh, to)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&fresh);
    }
    written.map(|()| numbers.values().filter(|n| n.is_none()).count())
}

/// Reads such a file, puts its pictures into a folder of their own in `folder`, and gives the settings with
/// their paths there.
pub fn read(from: &Path, folder: &Path) -> Result<String> {
    let bad = || Error::new(ErrorKind::InvalidData, "This is not a whole PotatoDeck theme file.");
    let mut file = std::io::BufReader::new(File::open(from)?);
    // Every size is held against what is really left in the file before room is made for it.
    let mut left = file.get_ref().metadata()?.len().min(BYTES_MOST);
    let mut take = |n: u64, most: u64| -> Result<Vec<u8>> {
        if n > most || n > left {
            return Err(bad());
        }
        left -= n;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(n as usize).map_err(|_| Error::from(ErrorKind::OutOfMemory))?;
        bytes.resize(n as usize, 0);
        file.read_exact(&mut bytes)?;
        Ok(bytes)
    };
    fn number(bytes: Vec<u8>) -> u64 {
        bytes.iter().rev().fold(0, |n, b| n << 8 | *b as u64)
    }
    if take(MAGIC.len() as u64, 64)? != MAGIC {
        return Err(bad());
    }
    let len = number(take(4, 4)?);
    let text = String::from_utf8(take(len, TEXT_MOST)?).map_err(|_| bad())?;
    let count = number(take(4, 4)?);
    if count > PICTURES_MOST as u64 {
        return Err(bad());
    }
    let mut pictures: Vec<(String, Vec<u8>)> = Vec::new();
    for _ in 0..count {
        let len = number(take(4, 4)?);
        let name = clean(&String::from_utf8_lossy(&take(len, 4096)?), true);
        let size = number(take(8, 8)?);
        let bytes = take(size, BYTES_MOST)?;
        let mut own = name.clone();
        let mut n = 2;
        while pictures.iter().any(|(other, _)| other.eq_ignore_ascii_case(&own)) {
            own = format!("{n} {name}");
            n += 1;
        }
        pictures.push((own, bytes));
    }
    let place = if pictures.is_empty() { folder.to_path_buf() } else { unpack(folder, &clean(&from.file_stem().unwrap_or_default().to_string_lossy(), false), &pictures)? };
    Ok(with_paths(&of_theme(&text), |path| {
        let name = path.strip_prefix('#').and_then(|n| n.parse::<usize>().ok()).and_then(|n| pictures.get(n)).map_or(MISSING, |(name, _)| name);
        place.join(name).to_string_lossy().into_owned()
    }))
}

/// The folder that holds these pictures: one made before when it has the very same, else a new one.
fn unpack(folder: &Path, name: &str, pictures: &[(String, Vec<u8>)]) -> Result<PathBuf> {
    for n in 1..1000 {
        let place = folder.join(if n == 1 { name.to_string() } else { format!("{name} {n}") });
        if place.exists() {
            let same = |(name, bytes): &(String, Vec<u8>)| {
                let path = place.join(name);
                std::fs::metadata(&path).is_ok_and(|m| m.len() == bytes.len() as u64) && std::fs::read(&path).is_ok_and(|b| b == *bytes)
            };
            if pictures.iter().all(same) {
                return Ok(place);
            }
            continue;
        }
        std::fs::create_dir_all(&place)?;
        for (name, bytes) in pictures {
            if let Err(error) = std::fs::write(place.join(name), bytes) {
                // Only what was made here just now.
                let _ = std::fs::remove_dir_all(&place);
                return Err(error);
            }
        }
        return Ok(place);
    }
    Err(Error::other("Too many themes of this name."))
}

/// A plain file name: no folders, no characters with a meaning in paths or in the settings file, none of the
/// names Windows keeps for devices. A picture also ends like one.
fn clean(name: &str, picture: bool) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or("");
    let name: String = name.chars().map(|c| if c.is_control() || "<>:\"|?*=#".contains(c) { '_' } else { c }).collect();
    let (stem, kind) = match name.rsplit_once('.') {
        Some((stem, kind)) if picture && crate::pictures::ENDINGS.iter().any(|k| kind.eq_ignore_ascii_case(k)) => (stem, format!(".{kind}")),
        _ if picture => (name.as_str(), ".png".to_string()),
        _ => (name.as_str(), String::new()),
    };
    let stem: String = stem.trim().chars().take(80).collect();
    let stem = stem.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let first = stem.split('.').next().unwrap_or("").trim().to_ascii_uppercase();
    let device = matches!(first.as_str(), "" | "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || (first.chars().count() == 4 && (first.starts_with("COM") || first.starts_with("LPT")));
    // Never a space at the end: Windows leaves it out of a folder's name.
    format!("{}{stem}{kind}", if stem.is_empty() { "theme" } else if device { "theme " } else { "" })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let at = std::env::temp_dir().join(format!("potatodeck-test-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&at);
        std::fs::create_dir_all(&at).unwrap();
        at
    }

    #[test]
    fn a_shared_theme_brings_its_pictures() {
        let at = folder("share");
        let (a, b) = (at.join("a").join("x.gif"), at.join("b").join("x.gif"));
        for (path, bytes) in [(&a, "one"), (&b, "two")] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, bytes).unwrap();
        }
        let (a, b) = (a.display(), b.display());
        let text = format!("width=900\nimage={a}\nimages={a}|C:\\gone\\y.png\nimage_fits=1|2\npanel_marks=FFFFFF\npanel17={b}*0*0*100|{a}*5*0*100\npanel17_opacity=70\nlayers={b}*1.0*2.0*30.00*100*1*20*-1*100*35*255*1*1*100*4311200*0*0*0*-45*1*crop:0.25000,0.00000,1.00000,0.50000\npanel25={a}*0*0*100*20*-1*100*100*0*-1*0*6*80*255*0*0*0*90*0*1\nknob_picture=\n");
        let file = at.join("صديق theme.potatotheme");
        assert_eq!(write(&file, &text).unwrap(), 1);
        let got = read(&file, &at.join("out")).unwrap();
        let line = |key: &str| got.lines().find_map(|l| l.strip_prefix(key)).unwrap().to_string();
        assert!(!got.contains("width=") && !got.contains("gone"));
        assert_eq!(std::fs::read_to_string(line("image=")).unwrap(), "one");
        let panel = line("panel17=");
        let entries: Vec<&str> = panel.split('|').collect();
        assert_eq!(std::fs::read_to_string(entries[0].strip_suffix("*0*0*100").unwrap()).unwrap(), "two");
        assert_eq!(std::fs::read_to_string(entries[1].strip_suffix("*5*0*100").unwrap()).unwrap(), "one");
        assert_eq!((line("images=").split('|').count(), line("panel17_opacity="), line("panel_marks=")), (2, "70".into(), "FFFFFF".into()));
        // All that is done to a picture comes along: the colours removed, the filter, the crop, how it is turned.
        assert!(line("layers=").ends_with("x.gif*1.0*2.0*30.00*100*1*20*-1*100*35*255*1*1*100*4311200*0*0*0*-45*1*crop:0.25000,0.00000,1.00000,0.50000"));
        assert!(line("panel25=").ends_with("x.gif*0*0*100*20*-1*100*100*0*-1*0*6*80*255*0*0*0*90*0*1"));
        // Opened again: the same folder.
        assert_eq!(read(&file, &at.join("out")).unwrap(), got);
        assert_eq!(std::fs::read_dir(at.join("out")).unwrap().count(), 1);
        // A file cut short is refused, wherever it ends, and leaves nothing behind.
        let whole = std::fs::read(&file).unwrap();
        for end in 0..whole.len() {
            std::fs::write(at.join("cut.potatotheme"), &whole[..end]).unwrap();
            assert!(read(&at.join("cut.potatotheme"), &at.join("none")).is_err());
        }
        assert!(!at.join("none").exists());
        std::fs::remove_dir_all(&at).unwrap();
    }

    #[test]
    fn a_strangers_theme_names_no_path_of_its_own() {
        let at = folder("strange");
        let mut file = MAGIC.to_vec();
        let text = "image=\\\\server\\share\\x.png\nimages=#0|#7|C:\\Windows\\x.png\n";
        file.extend((text.len() as u32).to_le_bytes());
        file.extend(text.as_bytes());
        file.extend(1u32.to_le_bytes());
        let name = "..\\..\\evil.exe";
        file.extend((name.len() as u32).to_le_bytes());
        file.extend(name.as_bytes());
        file.extend(1u64.to_le_bytes());
        file.push(1);
        let from = at.join("..potatotheme");
        std::fs::write(&from, file).unwrap();
        let got = read(&from, &at.join("out")).unwrap();
        let out = at.join("out");
        for path in got.lines().flat_map(|l| l.split_once('=').unwrap().1.split('|')) {
            assert!(Path::new(path).starts_with(&out) && !path.contains(".."), "{path}");
        }
        assert!(got.contains("evil.exe.png"));
        for (name, want) in [("NUL.gif", "theme NUL.gif"), ("a|b*c.png", "a_b_c.png"), ("", "theme.png"), ("C:\\x\\com1.jpg", "theme com1.jpg"), (" . ", "theme.png")] {
            assert_eq!(clean(name, true), want);
        }
        std::fs::remove_dir_all(&at).unwrap();
    }
}
