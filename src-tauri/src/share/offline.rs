//! Keeping a process that holds a socket from using it to go anywhere.
//!
//! The pack host has no network of its own, but it is handed the port it
//! answers on, and every connection it accepts is one more socket that belongs
//! to the network outside its sandbox. Linux lets a program take such a socket
//! apart and connect it to somewhere else, so whoever broke in could reach the
//! router, or anything that listens only on this computer. A sandbox made of
//! folders and namespaces says nothing about that. What follows does, by having
//! the system refuse to connect anything.

use std::io::{Error, Result};

const ARCH: u32 = if cfg!(target_arch = "x86_64") { 0xC000_003E } else { 0xC000_00B7 };

/// System calls made under this bit are for another kind of program, and
/// numbered as if they were others.
const X32: u32 = 0x4000_0000;

/// Where the system call's number, its architecture and its arguments are in
/// what the filter is shown.
const NUMBER: u32 = 0;
const MADE_FOR: u32 = 4;
const ARGUMENTS: u32 = 16;

/// From here on nothing this thread does, or a thread or program it starts,
/// can open a socket or connect one. Accepting connections, and answering
/// them, goes on working.
pub(super) fn go_offline() -> Result<()> {
    use libc::*;

    let look = |at: u32| unsafe { BPF_STMT((BPF_LD | BPF_W | BPF_ABS) as u16, at) };
    let refuse =
        || unsafe { BPF_STMT((BPF_RET | BPF_K) as u16, SECCOMP_RET_ERRNO | EPERM as u32) };
    let allow = || unsafe { BPF_STMT((BPF_RET | BPF_K) as u16, SECCOMP_RET_ALLOW) };
    // Go on to the next step, or skip `past` of them.
    let step_if = |test: u32, than: u32, past: u8| unsafe {
        BPF_JUMP((BPF_JMP | test | BPF_K) as u16, than, 0, past)
    };

    let mut filter = vec![
        look(MADE_FOR),
        // Skipping the refusal is for the one that matches, so the other way
        // round from every step below.
        unsafe { BPF_JUMP((BPF_JMP | BPF_JEQ | BPF_K) as u16, ARCH, 1, 0) },
        refuse(),
        look(NUMBER),
        step_if(BPF_JGE, X32, 1),
        refuse(),
    ];
    // The last is a way to have the others done without calling them.
    for call in [SYS_socket, SYS_connect, SYS_bind, SYS_listen, SYS_io_uring_setup] {
        filter.extend([step_if(BPF_JEQ, call as u32, 1), refuse()]);
    }
    // Sending can connect too, when asked to with a flag.
    for (call, flags) in [(SYS_sendto, 3), (SYS_sendmsg, 2), (SYS_sendmmsg, 3)] {
        filter.extend([
            step_if(BPF_JEQ, call as u32, 4),
            look(ARGUMENTS + 8 * flags),
            step_if(BPF_JSET, MSG_FASTOPEN as u32, 1),
            refuse(),
            allow(),
        ]);
    }
    filter.push(allow());

    let program = sock_fprog { len: filter.len() as u16, filter: filter.as_mut_ptr() };
    // SAFETY: two system calls, the second on a program that outlives it.
    let done = unsafe {
        prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &program) == 0
    };
    if done { Ok(()) } else { Err(Error::last_os_error()) }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
    use std::os::fd::AsRawFd;

    use super::*;

    /// Take a socket apart, and connect it to `port` on this computer.
    fn reuse(socket: i32, port: u16, by_sending: bool) -> Result<()> {
        let to = libc::sockaddr_in {
            sin_family: libc::AF_INET as u16,
            sin_port: port.to_be(),
            sin_addr: libc::in_addr { s_addr: u32::from(Ipv4Addr::LOCALHOST).to_be() },
            sin_zero: [0; 8],
        };
        let (at, size) = (&raw const to, std::mem::size_of_val(&to) as u32);
        // SAFETY: system calls on a socket the caller has open and an address
        // that outlives them.
        let done = unsafe {
            let mut nowhere: libc::sockaddr = std::mem::zeroed();
            nowhere.sa_family = libc::AF_UNSPEC as u16;
            // Enough for a listener, and nothing refuses it.
            libc::shutdown(socket, libc::SHUT_RDWR);
            libc::connect(socket, &nowhere, 16);
            if by_sending {
                libc::sendto(socket, b"hi".as_ptr().cast(), 2, libc::MSG_FASTOPEN, at.cast(), size)
                    as i32
            } else {
                libc::connect(socket, at.cast(), size)
            }
        };
        if done < 0 { Err(Error::last_os_error()) } else { Ok(()) }
    }

    /// The first half is what makes the second worth anything: it is how
    /// somebody would get out.
    #[test]
    fn a_port_that_was_handed_over_leads_nowhere_else() {
        let private = TcpListener::bind("127.0.0.1:0").unwrap();
        let there = private.local_addr().unwrap().port();
        let another = || TcpListener::bind("127.0.0.1:0").unwrap();

        for by_sending in [false, true] {
            reuse(another().as_raw_fd(), there, by_sending).expect("this is no longer a way out");
            private.accept().unwrap();
        }

        let (ours, spare) = (another(), another());
        let address: SocketAddr = ours.local_addr().unwrap();
        let mut player = TcpStream::connect(address).unwrap();
        // A thread of its own, because it cannot be undone.
        let locked = std::thread::spawn(move || {
            go_offline().unwrap();
            let refused = |tried: Result<()>| {
                assert_eq!(tried.unwrap_err().raw_os_error(), Some(libc::EPERM));
            };
            refused(TcpListener::bind("127.0.0.1:0").map(drop));
            let (mut accepted, _) = ours.accept().unwrap();
            accepted.write_all(b"a pack").unwrap();
            // Until it is read, taking the connection apart would lose it.
            accepted.read_exact(&mut [0]).unwrap();
            for by_sending in [false, true] {
                refused(reuse(accepted.as_raw_fd(), there, by_sending));
                refused(reuse(spare.as_raw_fd(), there, by_sending));
            }
        });
        let mut got = [0; 6];
        player.read_exact(&mut got).unwrap();
        assert_eq!(&got, b"a pack", "it could not do its job");
        player.write_all(b"!").unwrap();
        locked.join().unwrap();
        private.set_nonblocking(true).unwrap();
        assert!(private.accept().is_err(), "it got out");
    }
}
