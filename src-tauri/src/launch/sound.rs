//! Sound for a sandboxed game, less the one thing that would let it out.
//!
//! Whoever can play a sound can also ask the sound server to load a plug-in,
//! by the name of a file anywhere on the computer. The sound server is not in
//! the sandbox, so a mod that puts such a file in its own folder and asks is
//! not in it any more either. PulseAudio does as it is asked, and so did
//! PipeWire until some time after 1.4. So the game talks to Geode, which
//! passes everything on but that.

use std::io::{Error, ErrorKind, Result};
use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinSet;

/// PulseAudio's numbers for the two commands looked at here.
const AUTH: u32 = 8;
const LOAD_MODULE: u32 = 51;

/// The most it takes in one frame, and what marks one that is a command.
const LONGEST: u32 = 16 * 1024 * 1024;
const COMMAND: u32 = u32::MAX;

/// Pass on whatever connects to `game` to the sound server at `server`.
pub async fn pass_on(game: UnixListener, server: PathBuf) {
    let mut open = JoinSet::new();
    while let Ok((game, _)) = game.accept().await {
        while open.try_join_next().is_some() {}
        let server = server.clone();
        open.spawn(async move {
            let (mut said, mut heard) = game.into_split();
            let (mut answers, mut server) = UnixStream::connect(server).await?.into_split();
            tokio::select! {
                over = pass_commands(&mut said, &mut server) => over,
                over = tokio::io::copy(&mut answers, &mut heard) => over.map(drop),
            }
        });
    }
}

/// Everything the game says, up to the first thing it may not.
async fn pass_commands(
    game: &mut (impl AsyncRead + Unpin),
    server: &mut (impl AsyncWrite + Unpin),
) -> Result<()> {
    loop {
        // How long it is, what it is for, where that goes (twice), and flags.
        let mut head = [0; 20];
        game.read_exact(&mut head).await?;
        let word = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
        let (length, channel, flags) = (word(0), word(4), word(16));
        // The high bits are for sound handed over in shared memory. Some of
        // those frames are shorter than they say, and then what follows would
        // be read one way here and another way there.
        if length > LONGEST || flags >> 24 != 0 {
            return Err(ErrorKind::InvalidData.into());
        }
        if channel != COMMAND {
            server.write_all(&head).await?;
            tokio::io::copy(&mut (&mut *game).take(length.into()), server).await?;
            continue;
        }
        let mut body = vec![0; length as usize];
        game.read_exact(&mut body).await?;
        // `L` and a number is how it writes a number: the command, then which
        // one this is, then what goes with it.
        let [b'L', a, b, c, d, rest @ ..] = &mut body[..] else {
            return Err(ErrorKind::InvalidData.into());
        };
        match u32::from_be_bytes([*a, *b, *c, *d]) {
            LOAD_MODULE => return Err(Error::other("a game asked the sound server to load a plug-in")),
            // The version it speaks, with two bits that offer shared memory.
            AUTH => match rest {
                [b'L', _, _, _, _, b'L', version, ..] => *version &= 0x3F,
                _ => return Err(ErrorKind::InvalidData.into()),
            },
            _ => {}
        }
        server.write_all(&head).await?;
        server.write_all(&body).await?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(channel: u32, flags: u32, body: &[u8]) -> Vec<u8> {
        let head = [body.len() as u32, channel, 0, 0, flags];
        [head.iter().flat_map(|word| word.to_be_bytes()).collect(), body.to_vec()].concat()
    }

    fn command(number: u32, rest: &[u8]) -> Vec<u8> {
        let number = number.to_be_bytes();
        frame(COMMAND, 0, &[b"L", &number[..], b"L\0\0\0\x07", rest].concat())
    }

    /// What reaches the sound server of `said`.
    async fn passed(said: &[u8]) -> Vec<u8> {
        let mut heard = Vec::new();
        let _ = pass_commands(&mut &said[..], &mut heard).await;
        heard
    }

    #[tokio::test]
    async fn a_game_plays_and_records_and_loads_nothing() {
        let play = command(3, b"\0\0\0\0");
        let sound = frame(0, 0, &[1; 5000]);
        let load = command(LOAD_MODULE, b"tmodule-ladspa-sink\0tplugin=/home/me/mod.so\0");
        let said = [&play[..], &sound, &load, &sound].concat();
        assert_eq!(passed(&said).await, [&play[..], &sound].concat());
    }

    /// Every way of hiding the command in something else.
    #[tokio::test]
    async fn a_plug_in_cannot_be_asked_for_sideways() {
        let load = command(LOAD_MODULE, b"");
        // A frame the sound server takes to be empty, whatever it says.
        assert!(passed(&frame(0, 0x4000_0000, &load)).await.is_empty());
        assert!(passed(&frame(COMMAND, 0xC000_0000, &load)).await.is_empty());
        // A command that does not start as one.
        assert!(passed(&frame(COMMAND, 0, b"")).await.is_empty());
        assert!(passed(&frame(COMMAND, 0, &[b"t\0", &load[..]].concat())).await.is_empty());
    }

    #[tokio::test]
    async fn shared_memory_is_not_offered() {
        let heard = passed(&command(AUTH, &[b"L", &0xC000_0023u32.to_be_bytes()[..], b"x"].concat())).await;
        assert_eq!(heard, command(AUTH, &[b"L", &0x23u32.to_be_bytes()[..], b"x"].concat()));
    }
}
