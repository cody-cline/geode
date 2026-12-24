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
