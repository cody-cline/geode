use std::path::Path;

use tokio::process::Command;

use super::Reach;

pub async fn unavailable() -> Option<&'static str> {
    Some("Geode cannot sandbox on this system yet")
}

pub fn command(program: &Path, _: &Reach) -> Command {
    Command::new(program)
}
