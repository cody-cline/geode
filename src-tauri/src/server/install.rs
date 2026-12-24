//! Putting a server's software in place.
//!
//! Two shapes, decided by the publisher rather than by us: some hand over a jar
//! that *is* the server, and some hand over a tool that has to be run first —
//! an installer that assembles the server, or, for Spigot, a builder that
//! compiles it from source because its licence does not allow anyone to
//! distribute a finished one.

use crate::error::{Error, Result};
use crate::net::{Download, Progress};
use crate::paths::Paths;

use super::installer::{self, LaunchKind};
use super::{meta, Server};

/// Resolve the server's software and put it in the run directory.
///
/// Separate from creating the server so that a failure leaves a real folder
/// with nothing installed — which the UI can offer to retry — rather than no
/// server at all and a half-written record.
pub async fn install_jar(
    client: &reqwest::Client,
    paths: &Paths,
    server: &mut Server,
    progress: &Progress,
) -> Result<()> {
    progress.stage("Finding a build", 1).await;
    let source = meta::resolve(client, server.kind, &server.mc_version).await?;

    // Asked now, while we are certainly online, so starting the server later
    // never needs the network to find out which Java it wants.
    let java_major = meta::required_java(client, server.kind, &server.mc_version).await;

    put_in_place(client, paths, server, source, java_major, progress).await
}

/// The rest of [`install_jar`], once the publisher has said where the software
/// is: fetch it, build it if it has to be built, and record what is there now.
async fn put_in_place(
    client: &reqwest::Client,
    paths: &Paths,
    server: &mut Server,
    source: meta::Source,
    java_major: Option<u32>,
    progress: &Progress,
) -> Result<()> {
    let run = paths.server_run(&server.id);
    tokio::fs::create_dir_all(&run).await?;

    match source {
        meta::Source::Jar(jar) => {
            progress.advance(1, &jar.file_name).await;

            progress.stage("Downloading server", 1).await;
            crate::net::fetch_one(
                client,
                &Download::new(jar.url.clone(), run.join(&jar.file_name))
                    .sha1(jar.sha1.clone())
                    .sha256(jar.sha256.clone())
                    .size(jar.size)
                    .label(format!(
                        "{} {}",
                        server.kind.display_name(),
                        server.mc_version
                    )),
            )
            .await?;
            progress.advance(1, &jar.file_name).await;

            // An older jar left beside the new one is how a server ends up
            // launched from the wrong build after an update.
            if !server.jar.is_empty() && server.jar != jar.file_name {
                let _ = tokio::fs::remove_file(run.join(&server.jar)).await;
            }

            server.jar = jar.file_name;
            server.build = jar.build;
            server.launch = LaunchKind::Jar;
        }

        meta::Source::Build(builder) => {
            progress.advance(1, &builder.jar.file_name).await;

            let workspace = match builder.workspace {
                Some(name) => paths.cache().join(name),
                None => run.clone(),
            };
            // One at a time in one folder, which every Spigot build shares, and
            // which a start putting this server's software back shares with an
            // install somebody asked for. Said if there is a wait, because the
            // one ahead can be a quarter of an hour.
            let mut turn = std::pin::pin!(crate::net::turn(&workspace));
            let soon = tokio::time::timeout(std::time::Duration::from_secs(1), &mut turn);
            let _turn = match soon.await {
                Ok(turn) => turn,
                Err(_) => {
                    progress.stage("Waiting for another build to finish", 0).await;
                    turn.await
                }
            };

            // The Java that runs the *tool*, which is not always the Java the
            // finished server will use. BuildTools names a range it insists on
            // and stops rather than trying, and it compiles, so it needs a JDK.
            let java = match builder.jdk {
                Some(major) => crate::java::ensure_jdk(client, paths, major, progress).await?,
                None => {
                    crate::java::ensure(client, paths, java_major.unwrap_or(21), None, progress)
                        .await?
                }
            };

            if builder.preflight == meta::Preflight::BuildTools {
                installer::preflight_buildtools(paths, &workspace).await?;
                // BuildTools refuses to build a revision newer than itself and
                // says so only after being run, so a copy kept from last time
                // goes stale without any sign of it.
                let _ = tokio::fs::remove_file(paths.cache().join(&builder.jar.file_name)).await;
            }

            let run_path = run.to_string_lossy().to_string();
            let args: Vec<String> = builder
                .args
                .iter()
                .map(|a| a.replace("{run}", &run_path))
                .collect();

            // BuildTools runs Git, and Git needs more than the sandboxes of
            // Windows and macOS let it have: on Windows the empty device, on a
            // Mac whatever Apple's developer tools are made of.
            let sandboxed = !server.settings.allow_unsandboxed
                && (cfg!(target_os = "linux")
                    || builder.preflight != meta::Preflight::BuildTools);
            installer::run_tool(
                client,
                &java,
                &builder.jar.url,
                &builder.jar.file_name,
                paths,
                &workspace,
                &run,
                sandboxed,
                &args,
                builder.heap_mb,
                builder.stage,
                &super::git::path_entries(paths),
                progress,
            )
            .await?;

            progress.stage("Checking what it produced", 1).await;
            match &builder.produces {
                // The tool was told what to call its output, so its absence is
                // a failure even though the tool claimed success.
                meta::Produces::Jar(name) => {
                    if tokio::fs::metadata(run.join(name)).await.is_err() {
                        return Err(Error::msg(format!(
                            "the build reported success but {name} was not produced"
                        )));
                    }
                    if !server.jar.is_empty() && &server.jar != name {
                        let _ = tokio::fs::remove_file(run.join(&server.jar)).await;
                    }
                    server.jar = name.clone();
                    server.launch = LaunchKind::Jar;
                }
                // An installer decides for itself, and what it decided differs
                // by era, so the answer comes from looking at the folder.
                meta::Produces::Server => {
                    let (launch, jar) = installer::detect(&run).await?;
                    server.launch = launch;
                    server.jar = jar;
                }
            }
            server.build = builder.jar.build.clone();
            progress.advance(1, "installed").await;
        }
    }

    server.java_major = java_major;
    // Minutes after this copy was read, so what the admin changed meanwhile is
    // on disk and not in it.
    server.save_if_present(paths).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{load, ServerKind};

    /// A publisher that holds on to its jar until `meanwhile` is done, which is
    /// where everything somebody does during an install lands. How the install
    /// went, and the server it was working on.
    async fn installed_while<F: std::future::Future<Output = ()>>(
        paths: &Paths,
        meanwhile: impl FnOnce(String) -> F,
    ) -> (Result<()>, Server) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut server =
            crate::server::create(paths, "Survival".into(), ServerKind::Paper, "1.21.1".into())
                .await
                .unwrap();
        let id = server.id.clone();
        let publisher = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source = meta::Source::Jar(meta::ServerJar {
            url: format!("http://{}/paper.jar", publisher.local_addr().unwrap()),
            file_name: "paper.jar".into(),
            sha1: None,
            sha256: None,
            size: None,
            build: "130".into(),
        });

        let (client, quiet) = (crate::net::client(), Progress::silent("test"));
        let install = put_in_place(&client, paths, &mut server, source, Some(21), &quiet);
        let asked = async {
            let (mut socket, _) = publisher.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await.unwrap();
            meanwhile(id).await;
            let answer = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\njar";
            socket.write_all(answer).await.unwrap();
            // Nothing more is ever served, so a second ask is refused at once.
            drop(publisher);
        };
        let (done, ()) = tokio::join!(install, asked);
        (done, server)
    }

    /// An install is a download at best and fifteen minutes of compiling at
    /// worst, with the server's own settings open the whole time. It used to
    /// end by saving the copy it began with, which put back every setting
    /// changed since.
    #[tokio::test]
    async fn an_install_records_the_software_and_nothing_else() {
        let scratch = crate::paths::Scratch::new("install-stale");
        let paths = scratch.paths.clone();
        let (done, mut server) = installed_while(&paths, |id| {
            let paths = paths.clone();
            async move {
                let mut admin = load(&paths, &id).await.unwrap();
                admin.name = "Skyblock".into();
                admin.notes = "written during the install".into();
                admin.settings.memory_mb = 8192;
                admin.save(&paths).await.unwrap();
            }
        })
        .await;
        done.unwrap();

        let after = load(&paths, &server.id).await.unwrap();
        assert_eq!((after.jar.as_str(), after.build.as_str()), ("paper.jar", "130"));
        assert_eq!(after.java_major, Some(21));
        assert_eq!(after.name, "Skyblock");
        assert_eq!(after.notes, "written during the install");
        assert_eq!(after.settings.memory_mb, 8192);

        // Whoever asked for the install goes on with the copy it had, and a
        // start ends by saving that.
        server.last_started = Some(7);
        server.save_if_present(&paths).await.unwrap();
        let after = load(&paths, &server.id).await.unwrap();
        assert_eq!((after.settings.memory_mb, after.last_started), (8192, Some(7)));
    }

    /// Every Spigot build uses one folder in the cache, whichever server it is
    /// for, and an installer run by a start uses the same one as an installer
    /// run by hand. Two at once were two BuildTools checking out different
    /// versions of one repository under each other.
    ///
    /// The `java` here says in that folder when it began and when it was done.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_builds_in_one_folder_take_turns() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = crate::paths::Scratch::new("install-together");
        let paths = &scratch.paths;
        let runtime = paths.java().join("fake");
        std::fs::create_dir_all(runtime.join("bin")).unwrap();
        let java = runtime.join("bin/java");
        let script = "#!/bin/sh\necho 'openjdk version \"9998.0.1\"' >&2\n\
                      [ \"$1\" = -jar ] || exit 0\n\
                      echo began >> log; sleep 0.3; touch \"$3\"; echo done >> log\n";
        std::fs::write(&java, script).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A process another test is starting right now may hold a copy of the
        // handle that wrote this, and a file open for writing cannot be run.
        let mut tried = tokio::process::Command::new(&java);
        crate::childenv::keep_geodes_own_out(&mut tried);
        while tried.status().await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        // Already in the cache, so nothing is asked of the network.
        std::fs::create_dir_all(paths.cache()).unwrap();
        std::fs::write(paths.cache().join("Tool.jar"), b"tool").unwrap();

        let build = |name: &'static str| async move {
            let kind = ServerKind::Spigot;
            let mut server =
                crate::server::create(paths, name.into(), kind, "1.21.1".into()).await.unwrap();
            let source = meta::Source::Build(Box::new(meta::Builder {
                jar: meta::ServerJar {
                    url: "http://127.0.0.1:1/Tool.jar".into(),
                    file_name: "Tool.jar".into(),
                    sha1: None,
                    sha256: None,
                    size: None,
                    build: "1".into(),
                },
                args: vec!["{run}/built.jar".into()],
                workspace: Some("workspace"),
                jdk: None,
                heap_mb: None,
                preflight: meta::Preflight::None,
                produces: meta::Produces::Jar("built.jar".into()),
                stage: "Building",
            }));
            let quiet = Progress::silent("test");
            put_in_place(&crate::net::client(), paths, &mut server, source, Some(9998), &quiet).await
        };
        let (first, second) = tokio::join!(build("Survival"), build("Creative"));
        first.unwrap();
        second.unwrap();
        let log = std::fs::read_to_string(paths.cache().join("workspace/log")).unwrap();
        assert_eq!(log.lines().collect::<Vec<_>>(), ["began", "done", "began", "done"]);
    }

    /// Nobody waits for an install before deciding against the server, and the
    /// name is free again the moment it is deleted. The install then ended by
    /// saving the old server over whatever had taken it.
    #[tokio::test]
    async fn an_install_leaves_a_server_that_took_its_name_alone() {
        let scratch = crate::paths::Scratch::new("install-replaced");
        let paths = scratch.paths.clone();
        let (done, _) = installed_while(&paths, |id| {
            let paths = paths.clone();
            async move {
                crate::server::delete(&paths, &id).await.unwrap();
                let (name, version) = ("Survival".to_string(), "1.20.1".to_string());
                let mut new =
                    crate::server::create(&paths, name, ServerKind::Fabric, version).await.unwrap();
                assert_eq!(new.id, id, "it took another name, so nothing is raced");
                new.created_at += 60;
                new.save(&paths).await.unwrap();
            }
        })
        .await;
        done.expect_err("the server this was for has gone");
        let after = load(&paths, "survival").await.unwrap();
        assert_eq!((after.kind, after.jar.as_str()), (ServerKind::Fabric, ""));
    }
}
