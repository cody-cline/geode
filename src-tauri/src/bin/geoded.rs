//! Geode's server host: the same library the app uses, with no window.
//!
//! All of its configuration is in the environment — `geode_lib::daemon` lists
//! it — so there are no options to parse here, only the few this program gives
//! itself when it starts itself again. Any other is refused rather than ignored,
//! because a command line that looks accepted and does nothing is worse than one
//! that says what to set instead.

use geode_lib::daemon::lock;

fn main() -> std::process::ExitCode {
    geode_lib::sandbox::helper();
    geode_lib::share::host::run_if_asked();
    geode_lib::instance::pack_reader::run_if_asked();

    let Some(start) = lock::Start::asked_for() else {
        let unexpected: Vec<String> = std::env::args().skip(1).collect();
        eprintln!(
            "geoded: takes no arguments, and was given {}.\n\
             Set GEODE_TOKEN_FILE (or GEODE_TOKEN), GEODE_LISTEN, GEODE_PLAIN_HTTP, GEODE_MAX_HEAP_MB and GEODE_HOME in the environment instead.",
            unexpected.join(" ")
        );
        return std::process::ExitCode::FAILURE;
    };

    // A runtime of its own, built here rather than by a macro, so the only
    // thing in this file is the process and the only thing in the library is
    // the work.
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            geode_lib::ownlog::say(format!("could not start: {e}"));
            return std::process::ExitCode::FAILURE;
        }
    };

    let unlocked = match start {
        lock::Start::Try => return runtime.block_on(lock::try_it()),
        lock::Start::Inside => None,
        lock::Start::Outside => match runtime.block_on(lock::lock_up()) {
            Ok(ended) => return ended,
            Err(why) => Some(why),
        },
    };

    // Here and not sooner, so a command line that was a mistake leaves no data
    // directory behind, and one process writes the log rather than two.
    let paths = geode_lib::paths::Paths::new();
    geode_lib::ownlog::start(&paths, "geoded");
    geode_lib::ownlog::running();
    if unlocked.is_none() {
        lock::say_what_is_out_of_reach(&paths);
    }

    match runtime.block_on(geode_lib::daemon::run(unlocked)) {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            // The one thing a person sees when the host will not start, so it
            // is the error's own words and nothing added to them.
            geode_lib::ownlog::say(e);
            std::process::ExitCode::FAILURE
        }
    }
}
