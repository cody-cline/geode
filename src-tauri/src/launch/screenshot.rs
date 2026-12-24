//! Opening a screenshot that somebody clicked in the chat of a sandboxed game.
//!
//! The game fills its folder and can put anything there under the name of a
//! picture, and what is opened outside is opened as the person playing. So the
//! file itself never is. Geode reads it, makes a picture of it, and writes that
//! picture anew where no game can reach it: nothing comes out of this that was
//! not a colour going in.

use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufWriter, Cursor, Read};
use std::path::{Component, Path};

use super::boxed::{file_asked, MOST_DOTS};

/// What a picture with [`MOST_DOTS`] takes in memory, at four bytes each. No
/// file with one in it is larger to speak of.
const MOST_BYTES: usize = 4 * MOST_DOTS as usize;

/// The copy to open for a game that asked for `asked`, made in `copies` in the
/// place of the last one. `None` when that is not one of its screenshots.
pub fn copy(asked: &str, game_dir: &Path, copies: &Path) -> Option<OsString> {
    let path = file_asked(asked)?;
    let real = std::fs::canonicalize(game_dir).ok()?;
    let rel = match path.strip_prefix(game_dir).or_else(|_| path.strip_prefix(&real)) {
        Ok(rel) => rel,
        Err(_) if path.is_relative() => &path,
        Err(_) => return None,
    };
    if !rel.starts_with("screenshots") {
        return None;
    }
    let file = open_inside(&real, rel).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    let mut read = Vec::new();
    file.take(MOST_BYTES as u64).read_to_end(&mut read).ok()?;

    let mut decoder = png::Decoder::new_with_limits(Cursor::new(read), png::Limits { bytes: MOST_BYTES });
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let (wide, high) = (reader.info().width, reader.info().height);
    if u64::from(wide) * u64::from(high) > MOST_DOTS {
        return None;
    }
    let mut dots = vec![0; reader.output_buffer_size()?];
    let shape = reader.next_frame(&mut dots).ok()?;

    std::fs::create_dir_all(copies).ok()?;
    for old in std::fs::read_dir(copies).ok()?.flatten() {
        let _ = std::fs::remove_file(old.path());
    }
    // On Windows one can still be open in a window that keeps it there.
    let name = name(rel.file_stem()?);
    let free = |nth| {
        let more = if nth > 1 { format!(" ({nth})") } else { String::new() };
        let to = copies.join(format!("{name}{more}.png"));
        File::create_new(&to).ok().map(|out| (to, out))
    };
    let (to, out) = (1..100).find_map(free)?;
    let mut encoder = png::Encoder::new(BufWriter::new(out), wide, high);
    encoder.set_color(shape.color_type);
    encoder.set_depth(shape.bit_depth);
    encoder.set_compression(png::Compression::Fast);
    let mut writer = encoder.write_header().ok()?;
    writer.write_image_data(&dots[..shape.buffer_size()]).ok()?;
    writer.finish().ok()?;
    Some(to.into_os_string())
}

/// Minecraft's own name for it, `2026-12-24_14.09.33`, because that is what the
/// window it opens in is called. Any other could be a name that means something.
fn name(stem: &OsStr) -> &str {
    let own = |name: &&str| {
        name.starts_with(|c: char| c.is_ascii_digit())
            && name.len() < 40
            && name.chars().all(|c| c.is_ascii_digit() || "-_.".contains(c))
    };
    stem.to_str().filter(own).unwrap_or("screenshot")
}

/// Open `rel` in `folder` for reading, with no link anywhere on the way: the
/// game can put one there at any moment, so asking first would prove nothing.
#[cfg(unix)]
pub fn open_inside(folder: &Path, rel: &Path) -> std::io::Result<File> {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;

    let mut at = OwnedFd::from(File::open(folder)?);
    for step in rel.components() {
        let Component::Normal(name) = step else {
            return Err(std::io::ErrorKind::InvalidInput.into());
        };
        let name = std::ffi::CString::new(name.as_bytes())?;
        // Not waiting is for a pipe, which would be waited at for good.
        let how = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        // SAFETY: a folder that is open, and a name that ends where it should.
        let next = unsafe { libc::openat(at.as_raw_fd(), name.as_ptr(), how) };
        if next < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: just opened, and nothing else has it.
        at = unsafe { OwnedFd::from_raw_fd(next) };
    }
    Ok(at.into())
}

/// The same on Windows, which says of an open file where it really is.
#[cfg(windows)]
pub fn open_inside(folder: &Path, rel: &Path) -> std::io::Result<File> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    use windows_sys::Win32::Storage::FileSystem::GetFinalPathNameByHandleW;

    if !rel.components().all(|step| matches!(step, Component::Normal(_))) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    let file = File::open(folder.join(rel))?;
    let mut name = [0u16; 32768];
    // SAFETY: a file that is open, and as much room as is said.
    let length = unsafe {
        GetFinalPathNameByHandleW(file.as_raw_handle(), name.as_mut_ptr(), name.len() as u32, 0)
    };
    let name = name.get(..length as usize).unwrap_or_default();
    match Path::new(&OsString::from_wide(name)) == folder.join(rel) {
        true => Ok(file),
        false => Err(std::io::ErrorKind::InvalidInput.into()),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::paths::Scratch;

    /// A picture of 3 by 2, with words in it as somebody else's could have.
    fn picture() -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, 3, 2);
        encoder.set_color(png::ColorType::Rgb);
        encoder.add_text_chunk("Comment".into(), "#!/bin/sh".into()).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&(0..18).collect::<Vec<u8>>()).unwrap();
        writer.finish().unwrap();
        file.extend(b"and more after its end");
        file
    }

    #[test]
    fn a_screenshot_is_opened_as_a_picture_made_anew() {
        let scratch = Scratch::new("game-screenshot");
        let game_dir = scratch.paths.game_dir("own");
        let shots = game_dir.join("screenshots");
        let copies = scratch.paths.opened();
        std::fs::create_dir_all(shots.join("old")).unwrap();
        let huge = {
            let mut file = picture();
            // Its size, which a checksum goes with that a reader looks at first.
            file[16..24].copy_from_slice(&[0, 1, 0, 0, 0, 1, 0, 0]);
            let mut sum = flate2::Crc::new();
            sum.update(&file[12..29]);
            file[29..33].copy_from_slice(&sum.sum().to_be_bytes());
            file
        };
        for (at, what) in [
            (shots.join("2026-12-24_14.09.33.png"), picture()),
            (shots.join("2026-12-24_14.09.33_1.png"), picture()),
            (shots.join("old/autorun.png"), picture()),
            (shots.join("huge.png"), huge),
            (shots.join("evil.png"), b"#!/bin/sh\ntrue".to_vec()),
            (shots.join("evil.desktop"), b"[Desktop Entry]\nExec=true".to_vec()),
            (game_dir.join("beside.png"), picture()),
            (scratch.paths.root.join("outside.png"), picture()),
        ] {
            std::fs::write(at, what).unwrap();
        }
        let copy = |asked: &str| copy(asked, &game_dir, &copies).map(PathBuf::from);
        let url = |path: PathBuf| url::Url::from_file_path(path).unwrap().to_string();

        for (asked, called) in [
            (url(shots.join("2026-12-24_14.09.33.png")), "2026-12-24_14.09.33.png"),
            (shots.join("2026-12-24_14.09.33_1.png").display().to_string(), "2026-12-24_14.09.33_1.png"),
            ("screenshots/old/autorun.png".into(), "screenshot.png"),
        ] {
            let made = copy(&asked).unwrap_or_else(|| panic!("{asked}"));
            assert_eq!(made, copies.join(called));
            // And the last one is gone.
            assert_eq!(std::fs::read_dir(&copies).unwrap().count(), 1);
            let made = std::fs::read(made).unwrap();
            assert!(!made.windows(9).any(|part| part == b"#!/bin/sh" || part == b"and more "));
            let mut reader = png::Decoder::new(Cursor::new(made)).read_info().unwrap();
            let mut dots = vec![0; reader.output_buffer_size().unwrap()];
            reader.next_frame(&mut dots).unwrap();
            assert_eq!(dots, (0..18).collect::<Vec<u8>>());
        }

        // Clicked again while the last one is open in a window that lets nobody
        // else have it, which only Windows knows.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let asked = "screenshots/2026-12-24_14.09.33.png";
            let first = copy(asked).unwrap();
            let held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&first).unwrap();
            assert_eq!(copy(asked).unwrap(), copies.join("2026-12-24_14.09.33 (2).png"));
            drop(held);
            assert_eq!(copy(asked).unwrap(), first);
        }

        for no in [
            "screenshots/huge.png",
            "screenshots/evil.png",
            "screenshots/evil.desktop",
            "screenshots",
            "screenshots/none.png",
            "screenshots/../beside.png",
            "beside.png",
            "../../../outside.png",
            "",
            "https://example.com/screenshots/one.png",
        ] {
            assert_eq!(copy(no), None, "{no}");
        }
        assert_eq!(copy(&url(scratch.paths.root.join("outside.png"))), None);
    }

    /// Not even one that leads to another screenshot, and a pipe is not waited at.
    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed_to_a_picture() {
        let scratch = Scratch::new("game-screenshot-link");
        let game_dir = scratch.paths.game_dir("own");
        let shots = game_dir.join("screenshots");
        std::fs::create_dir_all(&shots).unwrap();
        std::fs::write(shots.join("real.png"), picture()).unwrap();
        std::os::unix::fs::symlink("real.png", shots.join("link.png")).unwrap();
        std::os::unix::fs::symlink(".", shots.join("again")).unwrap();
        let pipe = std::ffi::CString::new(shots.join("pipe.png").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(pipe.as_ptr(), 0o600) }, 0);
        let copy = |asked| copy(asked, &game_dir, &scratch.paths.opened());
        assert!(copy("screenshots/real.png").is_some());
        for no in ["screenshots/link.png", "screenshots/again/real.png", "screenshots/pipe.png"] {
            assert_eq!(copy(no), None, "{no}");
        }
    }
}
