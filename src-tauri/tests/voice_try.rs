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
    let mut command = sandbox::java(&paths, java.as_ref(), reach).await.unwrap();
    if how == "boxed" {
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
