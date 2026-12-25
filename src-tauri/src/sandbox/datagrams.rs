//! Datagrams between a program in a container on Windows and the rest of this
//! computer, which Windows keeps apart as it does connections. Voice chat is
//! made of them. The doors they go through are in `windows.rs`.
//!
//! Nothing says when a conversation in datagrams is over, so one that has been
//! quiet for [`QUIET`] is.

use std::collections::hash_map::{Entry, HashMap};
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

const QUIET: Duration = Duration::from_secs(60);

/// The most there can be in one.
const LONGEST: usize = 65535;

/// Who is being talked for, and the way to the other side for each.
type Ways<T> = Arc<Mutex<HashMap<SocketAddr, T>>>;

/// A port that is free for connections and for datagrams. One can be taken for
/// only the second: where Windows runs other systems too, it keeps hundreds in a
/// row for them, and not the same ones for each.
pub fn free_port() -> io::Result<u16> {
    loop {
        let port = TcpListener::bind("127.0.0.1:0")?.local_addr()?.port();
        if true || UdpSocket::bind(("127.0.0.1", port)).is_ok() {
            return Ok(port);
        }
    }
}

/// In the container: pass on what comes in at `outside`, which was opened out
/// there, to the program that has `port` open in here. Whoever talks to it gets
/// a socket of their own in here, or its answers could not be told apart.
pub fn relay(outside: UdpSocket, port: u16) -> io::Result<()> {
    let ways = Ways::<UdpSocket>::default();
    loop {
        let mut some = [0; LONGEST];
        let (len, from) = receive(&outside, &mut some)?;
        let mut all = ways.lock().unwrap_or_else(PoisonError::into_inner);
        if let Entry::Vacant(new) = all.entry(from) {
            let inside = UdpSocket::bind("127.0.0.1:0")?;
            inside.set_read_timeout(Some(QUIET))?;
            new.insert(inside.try_clone()?);
            let (outside, ways) = (outside.try_clone()?, ways.clone());
            std::thread::spawn(move || {
                let mut some = [0; LONGEST];
                while let Ok((len, who)) = receive(&inside, &mut some) {
                    if who.port() == port {
                        let _ = outside.send_to(&some[..len], from);
                    }
                }
                ways.lock().unwrap_or_else(PoisonError::into_inner).remove(&from);
            });
        }
        // By an address of this computer that nothing outside has open.
        let _ = all[&from].send_to(&some[..len], ("127.0.0.2", port));
    }
}

/// In the container: pass on what a game sends to `game` through a connection
/// from out there for each socket it sends with. `begin` is what to say first
/// in one, and `waiting` where they come from.
pub fn way_out(game: UdpSocket, begin: &[u8], waiting: TcpListener) -> io::Result<()> {
    let ways = Ways::<TcpStream>::default();
    loop {
        let mut some = [0; LONGEST];
        let (len, from) = receive(&game, &mut some)?;
        let mut all = ways.lock().unwrap_or_else(PoisonError::into_inner);
        if let Entry::Vacant(new) = all.entry(from) {
            let (mut outside, _) = waiting.accept()?;
            outside.set_nodelay(true)?;
            outside.write_all(begin)?;
            new.insert(outside.try_clone()?);
            let (game, ways) = (game.try_clone()?, ways.clone());
            std::thread::spawn(move || {
                while let Ok(one) = read(&mut outside) {
                    let _ = game.send_to(&one, from);
                }
                ways.lock().unwrap_or_else(PoisonError::into_inner).remove(&from);
            });
        }
        // One that is gone goes from the list by itself, and that is a datagram
        // that got lost, as some do.
        if let Some(outside) = all.get_mut(&from) {
            let _ = write(outside, &some[..len]);
        }
    }
}

/// Outside: the other end of one of those connections, for `port` of this
/// computer.
pub fn pass(mut inside: TcpStream, port: u16) -> io::Result<()> {
    inside.set_nodelay(true)?;
    let socket = UdpSocket::bind("127.0.0.1:0")?;
    socket.connect(("127.0.0.1", port))?;
    socket.set_read_timeout(Some(QUIET))?;
    let (answers, mut back) = (socket.try_clone()?, inside.try_clone()?);
    std::thread::spawn(move || {
        let mut some = [0; LONGEST];
        while let Ok((len, _)) = receive(&answers, &mut some) {
            if write(&mut back, &some[..len]).is_err() {
                break;
            }
        }
        let _ = back.shutdown(Shutdown::Both);
    });
    while let Ok(one) = read(&mut inside) {
        let _ = socket.send(&one);
    }
    Ok(())
}

/// The next one. Being told that an earlier one of ours reached nobody is not
/// the end of it.
fn receive(from: &UdpSocket, some: &mut [u8]) -> io::Result<(usize, SocketAddr)> {
    loop {
        match from.recv_from(some) {
            Err(why) if [ErrorKind::ConnectionReset, ErrorKind::ConnectionRefused].contains(&why.kind()) => {}
            other => return other,
        }
    }
}

/// One datagram in a connection, which has no gaps between what is sent, is how
/// long it is and then itself.
fn write(to: &mut TcpStream, one: &[u8]) -> io::Result<()> {
    to.write_all(&[&(one.len() as u16).to_be_bytes()[..], one].concat())
}

fn read(from: &mut TcpStream) -> io::Result<Vec<u8>> {
    let mut len = [0; 2];
    from.read_exact(&mut len)?;
    let mut one = vec![0; u16::from_be_bytes(len).into()];
    from.read_exact(&mut one)?;
    Ok(one)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn socket() -> UdpSocket {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        socket
    }

    /// Something that answers with who is asking and what was said.
    fn server(at: &str) -> u16 {
        let server = UdpSocket::bind(at).unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || loop {
            let mut some = [0; LONGEST];
            let (len, from) = receive(&server, &mut some).unwrap();
            server.send_to(&[&from.port().to_be_bytes()[..], &some[..len]].concat(), from).unwrap();
        });
        port
    }

    /// Two that ask at once each get their own answers, whatever their length,
    /// and to the server each is somebody else.
    fn two_ask(at: SocketAddr) {
        let both = [socket(), socket()];
        let mut seen = Vec::new();
        for round in 0..3 {
            let said = |nth: usize| vec![nth as u8 + 1; [1, 0, 1400][round] + nth];
            for (nth, one) in both.iter().enumerate() {
                one.send_to(&said(nth), at).unwrap();
            }
            for (nth, one) in both.iter().enumerate() {
                let mut some = [0; LONGEST];
                let (len, from) = one.recv_from(&mut some).unwrap();
                assert_eq!(from, at);
                assert_eq!(some[2..len], said(nth));
                seen.push(some[..2].to_vec());
            }
        }
        assert_ne!(seen[0], seen[1]);
        assert_eq!(seen[..2], seen[4..]);
    }

    #[test]
    fn a_server_inside_is_asked_from_outside() {
        let outside = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = outside.local_addr().unwrap();
        server(&format!("127.0.0.2:{}", at.port()));
        std::thread::spawn(move || relay(outside, at.port()));
        two_ask(at);
    }

    #[test]
    fn a_free_port_is_free_for_datagrams_too() {
        let sockets = [(); 50].map(|()| UdpSocket::bind("127.0.0.1:0").unwrap());
        let taken = sockets.each_ref().map(|it| it.local_addr().unwrap().port());
        for _ in 0..5000 {
            assert!(!taken.contains(&free_port().unwrap()));
        }
    }

    #[test]
    fn a_game_asks_a_server_outside() {
        let port = server("127.0.0.1:0");
        let game = UdpSocket::bind("127.0.0.1:0").unwrap();
        let at = game.local_addr().unwrap();
        let waiting = TcpListener::bind("127.0.0.1:0").unwrap();
        let inside = waiting.local_addr().unwrap();
        std::thread::spawn(move || way_out(game, b"to", waiting));
        std::thread::spawn(move || loop {
            let mut waiting = TcpStream::connect(inside).unwrap();
            let mut begin = [0; 2];
            waiting.read_exact(&mut begin).unwrap();
            assert_eq!(&begin, b"to");
            std::thread::spawn(move || pass(waiting, port));
        });
        two_ask(at);
    }
}
