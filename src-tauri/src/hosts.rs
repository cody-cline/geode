//! The servers on `geoded` hosts, used from this app as its own are.
//!
//! A server is the same to somebody wherever it runs, so its page is the same,
//! and so is what is asked: a command of `commands.rs` about a server on a host
//! is sent to that host by its name and done there ([`crate::daemon::whole`]).
//! What this file adds is what a command cannot do from elsewhere, which is to
//! hear what happens there, and to bring files over.
//!
//! # Whose server it is
//!
//! Two machines can each have a server called `survival`. The one on a host is
//! `survival@<host>` everywhere in this app, which no id of its own can be, and
//! is `survival` in all that is sent. What comes from a host is given that name
//! here ([`from_there`]), so the window never sees one without it.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use reqwest::{Method, StatusCode};
use serde_json::{json, Value};

use crate::error::{Error, Result};
use crate::events::EventSink;
use crate::manage::client::{answered, as_a_socket, follow, the_socket, Socket, Trouble, FIRST_WAIT, LONGEST_WAIT};
use crate::paths::Paths;
use crate::remote::{self, Host};

/// Said when a host is reached and when it is lost: `{host, open, problem}`.
pub const STATE: &str = "geode://host-state";

/// What a host has to say that the window is told. The rest is for whoever reads
/// the host's own log, or is nothing a host should be saying.
const HEARD: [&str; 8] = [
    "geode://progress",
    "geode://server-log",
    "geode://server-started",
    "geode://server-exit",
    "geode://notice",
    "geode://share-status",
    "geode://share-listen",
    "geode://share-pack-failed",
];

/// Whether this is how far a server is on its way there or back, which this end
/// says as well.
fn told_here(said: &Value) -> bool {
    said["id"].as_str().is_some_and(|job| job.starts_with("server-transfer:"))
}

/// What a server on a host is called in this app.
fn id_here(host: &str, id: &str) -> String {
    format!("{id}@{host}")
}

/// Something that happened on a host, about the servers as this app calls them.
/// A job is `what:server` or `what:server:more`, and so is told the same way.
fn from_there(host: &str, mut said: Value) -> Value {
    let Some(fields) = said.as_object_mut() else { return said };
    if let Some(id) = fields.get("serverId").and_then(Value::as_str) {
        let id = id_here(host, id);
        fields.insert("serverId".into(), json!(id));
    }
    if let Some(job) = fields.get("id").and_then(Value::as_str) {
        let mut parts: Vec<String> = job.splitn(3, ':').map(str::to_string).collect();
        if let Some(id) = parts.get_mut(1) {
            *id = id_here(host, id);
            fields.insert("id".into(), json!(parts.join(":")));
        }
    }
    fields.insert("host".into(), json!(host));
    said
}

/// One of these for the whole app: it is told by every host while it is open.
#[derive(Clone)]
pub struct Hosts(Arc<Inner>);

struct Inner {
    paths: Paths,
    sink: EventSink,
    /// By host, with the token and address each is followed with.
    following: Mutex<HashMap<String, (Host, Following)>>,
}

/// A host being listened to, until this is dropped.
struct Following(crate::rt::JoinHandle<()>);

impl Drop for Following {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Hosts {
    pub fn new(paths: Paths, sink: EventSink) -> Self {
        Self(Arc::new(Inner { paths, sink, following: Default::default() }))
    }

    /// Listen to every host in the list and to no other. For when the app opens,
    /// and when the list changes.
    pub async fn listen(&self) -> Result<()> {
        let hosts = remote::Hosts::load(&self.0.paths).await?.hosts;
        let mut following = self.0.following.lock().unwrap_or_else(|p| p.into_inner());
        following.retain(|_, (host, _)| hosts.contains(host));
        for host in hosts {
            if !following.contains_key(&host.id) {
                let task = crate::rt::spawn(self.clone().keep_hearing(host.clone()));
                following.insert(host.id.clone(), (host, Following(task)));
            }
        }
        Ok(())
    }

    async fn keep_hearing(self, host: Host) {
        let mut wait = FIRST_WAIT;
        loop {
            let problem = match self.events(&host).await {
                Ok(mut socket) => {
                    wait = FIRST_WAIT;
                    self.tell(&host, true, None);
                    follow(&mut socket, |topic, said| {
                        if HEARD.contains(&topic) && !told_here(&said) {
                            self.0.sink.emit(topic, from_there(&host.id, said));
                        }
                    })
                    .await;
                    format!("The connection to {} was lost.", host.name)
                }
                Err(trouble) => trouble.said,
            };
            self.tell(&host, false, Some(problem));
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    fn tell(&self, host: &Host, open: bool, problem: Option<String>) {
        self.0.sink.emit(STATE, json!({ "host": host.id, "open": open, "problem": problem }));
    }

    async fn events(&self, host: &Host) -> Result<Socket, Trouble> {
        let passing = |e: Error| Trouble::passing(e.to_string());
        let request = remote::patient_client(host)
            .map_err(passing)?
            .get(format!("{}/v1/events", host.address));
        let answer = remote::send(host, as_a_socket(request)).await.map_err(passing)?;
        if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
            return Err(match answered(&host.name, answer).await {
                Ok(_) => Trouble::passing(format!("{} answered with something else.", host.name)),
                Err(trouble) => trouble,
            });
        }
        the_socket(&host.name, answer).await
    }

    async fn host(&self, id: &str) -> Result<Host> {
        Ok(remote::Hosts::load(&self.0.paths).await?.get(id)?.clone())
    }

    /// Have a host do one of `server::control`'s, with the ids it knows.
    pub async fn ask(&self, host: &str, name: &str, args: Value) -> Result<Value> {
        // A modpack is a few gigabytes and takes what it takes. What is only
        // read does not, and a screen waits for it.
        let read = ["list_", "get_", "read_", "recent_"].iter().any(|kind| name.starts_with(kind));
        let within = Duration::from_secs(if read { 30 } else { 2 * 60 * 60 });
        let host = self.host(host).await?;
        let request = remote::patient_client(&host)?
            .post(format!("{}/v1/do/{name}", host.address))
            .timeout(within)
            .json(&args);
        Ok(answered(&host.name, remote::send(&host, request).await?).await?)
    }

    /// The servers on a host, their pictures fetched so the window can show them.
    pub async fn servers(&self, id: &str) -> Result<Value> {
        let mut servers = self.ask(id, "list_servers", json!({})).await?;
        for server in servers.as_array_mut().into_iter().flatten() {
            self.server_here(id, server).await;
        }
        Ok(servers)
    }

    /// What a host answered to one of `server::control`'s, as the window is told
    /// it of a server here.
    pub async fn as_here(&self, host: &str, name: &str, said: &mut Value) {
        match name {
            "get_server" | "create_server" | "update_server" | "accept_server_eula"
            | "add_cardboard" | "clear_server_image" => self.server_here(host, said).await,
            "create_server_from_plan" | "create_server_from_modpack" => {
                if let Some(id) = said["serverId"].as_str() {
                    said["serverId"] = json!(id_here(host, id));
                }
            }
            _ => {}
        }
    }

    async fn server_here(&self, host: &str, server: &mut Value) {
        let Some(id) = server["id"].as_str().map(str::to_string) else { return };
        for (slot, field) in [("icon", "iconPath"), ("banner", "bannerPath")] {
            if let Some(there) = server[field].as_str() {
                // Its last part, whichever system the host is.
                let name = there.rsplit(['/', '\\']).next().unwrap_or_default().to_string();
                server[field] = match self.picture(host, &id, slot, &name).await {
                    Ok(path) => json!(path),
                    // Its letters are shown instead.
                    Err(_) => Value::Null,
                };
            }
        }
        server["id"] = json!(id_here(host, &id));
        server["host"] = json!(host);
    }

    /// A picture's name changes with it, so one that is here is the one there.
    async fn picture(&self, host: &str, id: &str, slot: &str, name: &str) -> Result<String> {
        const LARGEST: usize = 8 * 1024 * 1024;
        let folder = self.0.paths.host_pictures(host, id);
        let path = crate::paths::media_file(&folder, name)
            .filter(|path| path.extension().is_some_and(|ext| {
                ["png", "jpg", "jpeg", "webp", "gif"].iter().any(|known| ext == *known)
            }))
            .ok_or_else(|| Error::msg("that is not a picture"))?;
        if !path.is_file() {
            let host = self.host(host).await?;
            let request = remote::patient_client(&host)?
                .get(format!("{}/v1/servers/{id}/pictures/{slot}", host.address))
                .timeout(Duration::from_secs(60));
            let mut answer = remote::send(&host, request).await?.error_for_status()?;
            let mut bytes = Vec::new();
            while let Some(chunk) = answer.chunk().await? {
                if bytes.len() + chunk.len() > LARGEST {
                    return Err(Error::msg("that picture is too large"));
                }
                bytes.extend_from_slice(&chunk);
            }
            // Only the newest is ever shown.
            if let Ok(mut old) = tokio::fs::read_dir(&folder).await {
                while let Ok(Some(old)) = old.next_entry().await {
                    if old.file_name().to_string_lossy().starts_with(slot) {
                        let _ = tokio::fs::remove_file(old.path()).await;
                    }
                }
            }
            tokio::fs::create_dir_all(&folder).await?;
            tokio::fs::write(&path, bytes).await?;
        }
        Ok(path.to_string_lossy().into_owned())
    }

    /// Put files from this computer into one of a server's folders over there.
    pub async fn add_files(&self, host: &str, id: &str, kind: &str, files: &[String]) -> Result<usize> {
        let mut added = 0;
        for file in files {
            let done = self.send_file(host, id, "files", &[("kind", kind)], Path::new(file)).await?;
            added += done.as_u64().unwrap_or(0) as usize;
        }
        Ok(added)
    }

    pub async fn set_picture(&self, host: &str, id: &str, slot: &str, source: &str) -> Result<Value> {
        let to = format!("pictures/{slot}");
        let mut server = self.send_file(host, id, &to, &[], Path::new(source)).await?;
        self.server_here(host, &mut server).await;
        Ok(server)
    }

    async fn send_file(
        &self,
        host: &str,
        id: &str,
        to: &str,
        about: &[(&str, &str)],
        file: &Path,
    ) -> Result<Value> {
        let host = self.host(host).await?;
        let id = crate::daemon::api::server_id(id)
            .ok_or_else(|| Error::msg("that is not the name of a server"))?;
        let name = file
            .file_name()
            .ok_or_else(|| Error::msg("that is not a file"))?
            .to_string_lossy()
            .into_owned();
        let bytes = tokio::fs::File::open(file).await?;
        let size = bytes.metadata().await?.len();
        let request = remote::patient_client(&host)?
            .request(Method::PUT, format!("{}/v1/servers/{id}/{to}", host.address))
            .query(about)
            .query(&[("name", &name)])
            .header(reqwest::header::CONTENT_LENGTH, size)
            .body(reqwest::Body::wrap_stream(tokio_util::io::ReaderStream::new(bytes)));
        Ok(answered(&host.name, remote::send(&host, request).await?).await?)
    }
}

#[cfg(test)]
mod tests {
    //! Against a real `geoded` on loopback, with a scratch directory each.

    use super::*;
    use crate::config::Config;
    use crate::daemon::serve::tests::{started_over, TOKEN};
    use crate::daemon::token::Token;
    use crate::events::Recorder;
    use crate::paths::Scratch;
    use crate::share::identity::Identity;
    use crate::state::AppState;

    async fn until(events: &Recorder, what: &str, seen: impl Fn(&str, &Value) -> bool) {
        for _ in 0..1000 {
            if events.events().iter().any(|(topic, said)| seen(topic, said)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never saw {what}: {:?}", events.events());
    }

    #[test]
    fn what_happens_there_is_told_with_the_names_used_here() {
        let line = from_there("box", json!({ "serverId": "smp", "line": "Done!" }));
        assert_eq!(line, json!({ "serverId": "smp@box", "line": "Done!", "host": "box" }));
        for (there, here) in [
            ("server:smp", "server:smp@box"),
            ("server-content:smp:AANobbMI", "server-content:smp@box:AANobbMI"),
            ("git", "git"),
        ] {
            assert_eq!(from_there("box", json!({ "id": there }))["id"], here);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_on_a_host_is_used_as_one_here_is() {
        let (here, there) = (Scratch::new("hosts-here"), Scratch::new("hosts-there"));
        let app = Arc::new(AppState::new(there.paths.clone(), Config::default()));
        let geoded = Arc::new(crate::daemon::Host::new(app, Token::new(TOKEN), None));
        let identity = Identity::for_host(&there.paths).await.unwrap();
        let listening = started_over(geoded.clone(), Some(identity.server_config().unwrap())).await;
        let address = format!("{} {}", listening.local_addr, identity.pin().to_hex());
        remote::add(&here.paths, "The cupboard".into(), address, TOKEN.into()).await.unwrap();
        let host = remote::Hosts::load(&here.paths).await.unwrap().hosts[0].id.clone();

        let kind = crate::server::ServerKind::Fabric;
        crate::server::create(&there.paths, "Survival".into(), kind, "1.21.1".into()).await.unwrap();

        let events = Arc::new(Recorder::default());
        let hosts = Hosts::new(here.paths.clone(), events.clone());
        hosts.listen().await.unwrap();
        until(&events, "it answer", |topic, said| topic == STATE && said["open"] == true).await;

        let listed = hosts.servers(&host).await.unwrap();
        assert_eq!(listed[0]["id"], format!("survival@{host}"));
        assert_eq!((&listed[0]["host"], &listed[0]["takesMods"]), (&json!(host), &json!(true)));

        // A mod off this computer, listed there as any other is.
        let jar = here.paths.root.join("My mod [1.0].jar");
        std::fs::write(&jar, "not really a jar").unwrap();
        let files = [jar.to_string_lossy().into_owned()];
        assert_eq!(hosts.add_files(&host, "survival", "mod", &files).await.unwrap(), 1);
        let mods = json!({ "id": "survival", "kind": "mod" });
        let mods = hosts.ask(&host, "list_server_content", mods).await.unwrap();
        assert_eq!(mods[0]["fileName"], "My mod [1.0].jar", "{mods}");
        assert!(std::fs::read_dir(there.paths.cache().join("arriving")).unwrap().next().is_none());

        // A picture comes back to be shown here.
        let icon = here.paths.root.join("icon.png");
        std::fs::write(&icon, "a picture").unwrap();
        let shown = hosts.set_picture(&host, "survival", "icon", &icon.to_string_lossy()).await.unwrap();
        let shown = shown["iconPath"].as_str().unwrap();
        assert!(Path::new(shown).starts_with(&here.paths.root), "{shown}");
        assert_eq!(std::fs::read_to_string(shown).unwrap(), "a picture");

        // Why not, in the words a server here is refused with.
        let start = hosts.ask(&host, "start_server", json!({ "id": "survival" })).await;
        assert!(start.unwrap_err().to_string().contains("no jar yet"));
        let odd = hosts.ask(&host, "format_the_disk", json!({})).await;
        assert!(odd.unwrap_err().to_string().contains("older Geode"));

        geoded.sink.emit("geode://server-log", json!({ "serverId": "survival", "line": "Done!" }));
        geoded.sink.emit("geode://join-link", json!("geode://join?a=b"));
        geoded.sink.emit("geode://progress", json!({ "id": "server-transfer:survival" }));
        geoded.sink.emit("geode://progress", json!({ "id": "server:survival", "done": true }));
        until(&events, "how far it is", |_, said| said["id"] == format!("server:survival@{host}")).await;
        until(&events, "the line", |_, said| said["serverId"] == format!("survival@{host}")).await;
        assert!(!events.events().iter().any(|(topic, said)| {
            topic == "geode://join-link" || said["id"].as_str().is_some_and(|id| id.contains("transfer"))
        }));
        let said = hosts.ask(&host, "recent_server_lines", json!({ "id": "survival" })).await.unwrap();
        assert_eq!(said[0]["line"], "Done!");

        hosts.ask(&host, "delete_server", json!({ "id": "survival" })).await.unwrap();
        assert_eq!(hosts.servers(&host).await.unwrap(), json!([]));

        // Forgotten, it is not listened to any more.
        remote::forget(&here.paths, &host).await.unwrap();
        hosts.listen().await.unwrap();
        assert!(hosts.0.following.lock().unwrap().is_empty());
        listening.stop().await;
    }
}
