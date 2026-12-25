//! Temporary. A Java in a game's sandbox, or in none.
//!
//! voice_try <boxed|server|free> <capabilities or -> <java> <libraries> <own folder> <arguments...>

#[cfg(target_os = "linux")]
fn main() {}

#[cfg(not(target_os = "linux"))]
#[tokio::main]
async fn main() {
    use geode_lib::paths::Paths;
    use geode_lib::sandbox::{self, Reach};
    sandbox::helper();
    #[cfg(windows)]
    if std::env::args().nth(1).as_deref() == Some("wgi") {
        return wgi(&std::env::args().nth(2).unwrap());
    }
    let itself = std::env::var("GEODE_TRY_ITSELF").unwrap_or_default();
    if !itself.is_empty() {
        let say = |what: &str| {
            let marked = std::env::var_os("GEODE_ANSWERS_FOR_ITSELF").is_some();
            let args: Vec<_> = std::env::args_os().collect();
            println!("{what} pid {} marked {marked} variables {} args {args:?}", std::process::id(), std::env::vars_os().count());
        };
        say("before:");
        let answers = sandbox::answer_for_itself();
        println!("answers for itself: {answers}");
        say("after: ");
        match itself.as_str() {
            // As an update does: the new one is started by the old, which ends.
            "again" => {
                std::process::Command::new(std::env::current_exe().unwrap()).env("GEODE_TRY_ITSELF", "exit").spawn().unwrap();
                std::process::exit(0);
            }
            "exit" => std::process::exit(7),
            _ => {}
        }
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [how, caps, java, libraries, own, rest @ ..] = &args[..] else { panic!("{args:?}") };
    std::fs::create_dir_all(own).unwrap();
    let paths = Paths { root: std::path::Path::new(own).join("geode") };
    paths.ensure_all().await.unwrap();
    let reach = match how.as_str() {
        "boxed" => Some(Reach::default().write(own).read(libraries).plays()),
        "server" => Some(Reach::default().write(own).read(libraries)),
        _ => None,
    };
    // What a game asks Geode to open, as `launch/sandbox_elsewhere.rs` hears it.
    let asks = std::path::Path::new(own).join("asks");
    std::fs::write(&asks, "").unwrap();
    let reach = reach.map(|reach| reach.told("GEODE_OPEN", &asks));
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            let asked = std::fs::read_to_string(&asks).unwrap_or_default();
            if asked.ends_with('\n') {
                println!("ASKED {}", asked.trim());
                let _ = std::fs::write(&asks, "");
            }
        }
    });
    let mut command = match (java.contains("java"), &reach) {
        (true, _) => sandbox::java(&paths, java.as_ref(), reach).await.unwrap(),
        (_, Some(reach)) => sandbox::command(java.as_ref(), &reach.clone().read(java)),
        _ => tokio::process::Command::new(java),
    };
    if how == "boxed" && java.contains("java") {
        let (_, playing) = geode_lib::server::probe::boxed_arg(&paths, "playing").await.unwrap();
        command.arg(playing).arg(format!("-Duser.home={own}"));
    }
    let done = command
        .env("GEODE_TRY_CAPS", if caps == "-" { "" } else { caps })
        .args(rest)
        .current_dir(own)
        .status()
        .await
        .unwrap();
    println!("== {how} {caps} ended {done}");
}

/// Which controllers Windows has, by three ways of asking, for two minutes.
#[cfg(windows)]
fn wgi(how: &str) {
    use windows::Foundation::EventHandler;
    use windows::Gaming::Input::{Gamepad, IGameController, RawGameController};
    use windows::core::Interface;
    use windows_sys::Win32::UI::Input::{GetRawInputDeviceInfoW, GetRawInputDeviceList, RAWINPUTDEVICELIST, RIDI_DEVICENAME};
    if how.starts_with("heard") {
        Gamepad::GamepadAdded(&EventHandler::new(|_, _| Ok(()))).unwrap();
    }
    let from = std::time::Instant::now();
    let (mut was, mut seen, mut plugs, mut missed) = (0, true, 0, 0);
    let mut held: Option<(Gamepad, std::time::Instant, bool)> = None;
    while from.elapsed().as_secs() < 330 {
        let pads: Vec<Gamepad> = Gamepad::Gamepads().map(|all| all.into_iter().collect()).unwrap_or_default();
        held = held.take().filter(|(pad, ..)| pads.contains(pad));
        if let (None, Some(pad)) = (&held, pads.first()) {
            held = Some((pad.clone(), std::time::Instant::now(), false));
        }
        let mut now = format!("gamepads {}", pads.len());
        if let Some((pad, since, kind)) = &mut held {
            let after = if how.starts_with("late") { 1500 } else { 0 };
            if !how.starts_with("none") && !*kind && since.elapsed().as_millis() >= after {
                let it: IGameController = pad.cast().unwrap();
                *kind = RawGameController::FromGameController(&it).is_ok_and(|raw| raw.HardwareVendorId().is_ok());
            }
            now += &format!(" read {} kind {kind}", pad.GetCurrentReading().is_ok());
        }
        if how.starts_with("list") {
            now += &format!(" raws {:?}", RawGameController::RawGameControllers().and_then(|all| all.Size()));
        }
        // What is really there, by the oldest of the ways.
        let mut n = 0;
        // SAFETY: a list with room for as many as it was said to have.
        let hid = unsafe {
            let size = size_of::<RAWINPUTDEVICELIST>() as u32;
            GetRawInputDeviceList(std::ptr::null_mut(), &mut n, size);
            let mut all = vec![std::mem::zeroed::<RAWINPUTDEVICELIST>(); n as usize + 8];
            n = all.len() as u32;
            let n = GetRawInputDeviceList(all.as_mut_ptr(), &mut n, size);
            all[..n as usize].iter().filter(|it| {
                let (mut name, mut room) = ([0u16; 300], 300);
                GetRawInputDeviceInfoW(it.hDevice, RIDI_DEVICENAME, name.as_mut_ptr().cast(), &mut room);
                String::from_utf16_lossy(&name).to_uppercase().contains("VID_054C")
            }).count()
        };
        if hid == 1 && was == 0 {
            (plugs, seen) = (plugs + 1, false);
        }
        seen |= hid == 1 && !pads.is_empty();
        if hid == 0 && was == 1 && !seen {
            missed += 1;
            let raws = RawGameController::RawGameControllers().and_then(|all| all.Size());
            println!("{how} {:.1} never saw number {plugs}: {now}, raws {raws:?}", from.elapsed().as_secs_f32());
        }
        was = hid;
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    println!("{how} missed {missed} of {plugs}");
}
