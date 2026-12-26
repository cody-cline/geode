//! Temporary: what a rule of Windows' firewall that blocks a program does to
//! connections that never leave the computer, in a sandbox and out of one.
#[cfg(not(windows))]
fn main() {}

#[cfg(windows)]
fn main() {
    use geode_lib::sandbox::{self, Reach};
    use std::path::PathBuf;
    use std::time::Duration;
    sandbox::helper();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("matrix") => return matrix(),
        Some("serve") => {
            let on = std::net::TcpListener::bind((args[1].as_str(), args[2].parse::<u16>().unwrap())).unwrap();
            for one in on.incoming().flatten() {
                use std::io::Write;
                let _ = (&one).write_all(b"served");
            }
            return;
        }
        Some("at once") => {
            use std::io::Read;
            let from = std::time::Instant::now();
            let port: u16 = args[1].parse().unwrap();
            let through: u16 = std::env::var("GEODE_LOCALHOST").unwrap().parse().unwrap();
            let to = (std::net::Ipv4Addr::new(127, 1, (port >> 8) as u8, port as u8), through);
            let mut said = String::new();
            for _ in 0..2 {
                let went = std::net::TcpStream::connect(to).and_then(|mut stream| stream.read_to_string(&mut said));
                print!("{} after {} ms, ", went.map_or_else(|why| format!("NO {:?}", why.kind()), |_| "ok".into()), from.elapsed().as_millis());
            }
            return println!();
        }
        Some("join") => {
            let port: u16 = args[1].parse().unwrap();
            let through: u16 = std::env::var("GEODE_LOCALHOST").unwrap().parse().unwrap();
            return println!("{}", said((std::net::Ipv4Addr::new(127, 1, (port >> 8) as u8, port as u8), through).into()));
        }
        _ => {}
    }
    let geode = std::env::current_exe().unwrap();
    let java = geode.with_file_name("javalike.exe");
    let root = std::env::temp_dir().join(format!("block try {}", std::process::id()));
    std::fs::create_dir_all(root.join("own")).unwrap();
    let reach = |plays: bool| {
        let reach = Reach::default().write(root.join("own")).read(&java).read(&geode);
        if plays { reach.plays() } else { reach }
    };
    let _: PathBuf = java.clone();
    if let Some(times) = args.first().filter(|one| one.as_str() == "race").map(|_| args[1].parse::<u32>().unwrap()) {
        let outside = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = outside.local_addr().unwrap().port();
        std::thread::spawn(move || for one in outside.incoming().flatten() {
            use std::io::Write;
            let _ = (&one).write_all(b"served");
        });
        tokio::runtime::Runtime::new().unwrap().block_on(async {
            for _ in 0..times {
                let from = std::time::Instant::now();
                let out = sandbox::command(&geode, &reach(true)).args(["at once", &port.to_string()]).output().await.unwrap();
                println!("{}all of it {} ms {}", String::from_utf8_lossy(&out.stdout).replace('\n', ""), from.elapsed().as_millis(), String::from_utf8_lossy(&out.stderr));
            }
        });
        return;
    }
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        for (name, program) in [("geode", &geode), ("java", &java)] {
            let out = std::process::Command::new(program).arg("matrix").output().unwrap();
            println!("{name}, no sandbox\n{}", String::from_utf8_lossy(&out.stdout));
            for (what, plays) in [("a server's", false), ("a game's", true)] {
                let out = sandbox::command(program, &reach(plays)).arg("matrix").output().await.unwrap();
                println!("{name}, {what} sandbox\n{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
            }
        }
        for (at, port) in [("0.0.0.0", 25701u16), ("127.0.0.1", 25702), ("127.0.0.2", 25703)] {
            let mut server = sandbox::command(&java, &reach(false)).args(["serve", at, &port.to_string()]).spawn().unwrap();
            tokio::time::sleep(Duration::from_secs(4)).await;
            for to in ["127.0.0.1", "::1"] {
                let to = std::net::SocketAddr::new(to.parse().unwrap(), port);
                println!("java's server at {at} in a sandbox, from this computer at {to}: {}", said(to));
            }
            let _ = server.kill().await;
        }
        let outside = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = outside.local_addr().unwrap().port();
        std::thread::spawn(move || for one in outside.incoming().flatten() {
            use std::io::Write;
            let _ = (&one).write_all(b"served");
        });
        let out = sandbox::command(&java, &reach(true)).args(["join", &port.to_string()]).output().await.unwrap();
        println!("a sandboxed game joins this computer: {}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    });
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(windows)]
fn said(to: std::net::SocketAddr) -> String {
    use std::io::Read;
    let wait = std::time::Duration::from_secs(3);
    let mut said = String::new();
    let went = std::net::TcpStream::connect_timeout(&to, wait).and_then(|mut stream| {
        stream.set_read_timeout(Some(wait))?;
        stream.read_to_string(&mut said)
    });
    match went {
        Ok(_) => format!("ok {said}"),
        Err(why) => format!("NO {:?} {said}", why.kind()),
    }
}

/// One program that listens and connects to itself, each address with each.
#[cfg(windows)]
fn matrix() {
    use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
    let wait = std::time::Duration::from_millis(700);
    for (on, tos) in [
        ("0.0.0.0", &["127.0.0.1", "127.0.0.2", "127.1.99.221"][..]),
        ("127.0.0.1", &["127.0.0.1"]),
        ("127.0.0.2", &["127.0.0.2"]),
        ("127.1.99.221", &["127.1.99.221"]),
        ("::", &["::1"]),
        ("::1", &["::1"]),
    ] {
        let mut line = format!("  listens at {on:<13}");
        for to in tos {
            let to: IpAddr = to.parse().unwrap();
            let tcp = TcpListener::bind(SocketAddr::new(on.parse().unwrap(), 0)).and_then(|listener| {
                TcpStream::connect_timeout(&SocketAddr::new(to, listener.local_addr()?.port()), wait)
            });
            let udp = UdpSocket::bind(SocketAddr::new(on.parse().unwrap(), 0)).and_then(|there| {
                let from = UdpSocket::bind(SocketAddr::new(if to.is_ipv4() { "0.0.0.0" } else { "::" }.parse().unwrap(), 0))?;
                from.send_to(b"knock", SocketAddr::new(to, there.local_addr()?.port()))?;
                there.set_read_timeout(Some(wait))?;
                there.recv_from(&mut [0; 9])
            });
            let again = (0..3).map(|_| {
                let went = TcpListener::bind(SocketAddr::new(on.parse().unwrap(), 0)).and_then(|listener| {
                    TcpStream::connect_timeout(&SocketAddr::new(to, listener.local_addr()?.port()), wait)
                });
                if went.is_ok() { "+" } else { "-" }
            });
            let again: String = again.collect();
            let how = |went: Result<(), std::io::Error>| went.map_or_else(|why| format!("NO {:?}", why.kind()), |()| "ok".into());
            line += &format!(" | {to}: tcp {} {again} udp {}", how(tcp.map(drop)), how(udp.map(drop)));
        }
        println!("{line}");
    }
}
