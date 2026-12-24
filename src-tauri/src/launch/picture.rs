//! A picture that a mod copies in a sandboxed game on Windows.
//!
//! Windows lets a program in a container leave words on the clipboard and
//! nothing else, and says nothing about it: the mod believes that it copied a
//! screenshot. So the agent writes the picture where a game asks for things
//! (`Outside.copied`), and from there it is put on the clipboard out here.
//!
//! What comes from in there is how large it is and one colour after another.
//! Everything that another program will read about it is written here.

use std::io;
use std::path::Path;

use windows_sys::Win32::Foundation::GlobalFree;
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

/// `CF_DIB`: a picture without a file around it. Windows makes the other kinds
/// from it for a program that wants one of those.
const PICTURE: u32 = 8;

/// The size in `image 1920x1080`, if `line` is that. After it comes the picture
/// the way Windows keeps one: three bytes a dot, the lowest row first, and each
/// row filled up to a multiple of four.
///
/// None that is larger than any screen, because all of it is read at once.
pub fn size(line: &str) -> Option<(u32, u32)> {
    let (wide, high) = line.strip_prefix("image ")?.split_once('x')?;
    let (wide, high) = (wide.parse::<u32>().ok()?, high.parse::<u32>().ok()?);
    let dots = u64::from(wide) * u64::from(high);
    (1..=super::boxed::MOST_DOTS).contains(&dots).then_some((wide, high))
}

/// Read the one that comes after `line` in `asks`, or nothing when not all of it
/// is there yet.
pub async fn read(asks: &Path, line: &str, (wide, high): (u32, u32)) -> io::Result<Option<Vec<u8>>> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let length = (wide as usize * 3).next_multiple_of(4) * high as usize;
    let mut picture = [40, wide, high, 1 | 24 << 16, 0, length as u32, 0, 0, 0, 0]
        .map(u32::to_le_bytes)
        .concat();
    let mut asks = tokio::fs::File::open(asks).await?;
    asks.seek(io::SeekFrom::Start(line.len() as u64 + 1)).await?;
    let read = asks.take(length as u64).read_to_end(&mut picture).await?;
    Ok((read == length).then_some(picture))
}

/// Put it on the clipboard, in place of what is there.
pub fn leave(picture: &[u8]) -> io::Result<()> {
    // SAFETY: what is allocated is as long as what is copied into it, and is
    // Windows' own once it has been taken.
    unsafe {
        // Another program can be looking at it at this moment.
        let mut tries = 0;
        while OpenClipboard(std::ptr::null_mut()) == 0 {
            tries += 1;
            if tries == 20 {
                return Err(io::Error::last_os_error());
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        EmptyClipboard();
        let memory = GlobalAlloc(GMEM_MOVEABLE, picture.len());
        let to = GlobalLock(memory);
        let mut left = false;
        if !to.is_null() {
            std::ptr::copy_nonoverlapping(picture.as_ptr(), to.cast(), picture.len());
            GlobalUnlock(memory);
            left = !SetClipboardData(PICTURE, memory).is_null();
        }
        let why = io::Error::last_os_error();
        CloseClipboard();
        if !left {
            GlobalFree(memory);
            return Err(why);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_picture_is_read_once_it_is_all_there() {
        let scratch = crate::paths::Scratch::new("game-picture");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let asks = scratch.paths.root.join("asks");
        // Three dots are nine bytes, and three more to fill up the row.
        let line = "image 3x2";
        for (there, whole) in [(23, false), (24, true), (90, true)] {
            std::fs::write(&asks, [format!("{line}\n").as_bytes(), &vec![7; there]].concat()).unwrap();
            let picture = read(&asks, line, size(line).unwrap()).await.unwrap();
            assert_eq!(picture.is_some(), whole, "{there}");
            assert!(picture.is_none_or(|it| it.len() == 40 + 24 && it[4] == 3 && it[40..] == [7; 24]));
        }
        for no in ["image 0x5", "image -1x5", "image 3", "image 100000x100000", "3x2", ""] {
            assert_eq!(size(no), None, "{no}");
        }
    }
}
