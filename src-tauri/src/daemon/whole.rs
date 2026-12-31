//! What an app does with a server here that has more than the routes in
//! [`super::api`]: everything its own window does with one of its own.
//!
//! ```text
//! POST /v1/do/{name}                   one of `server::control`, by its name
//! GET  /v1/events      WebSocket       everything that happens on this host
//! PUT  /v1/servers/{id}/files          ?kind=mod&name=a.jar, and its bytes
//! PUT  /v1/servers/{id}/pictures/icon  ?name=a.png, and its bytes
//! GET  /v1/servers/{id}/pictures/icon  that picture
//! ```
//!
//! Only for the holder of a token, who may do everything on a host anyway. The
//! app has the same listener for the devices it is paired with, and those do not
//! get this: among it is what the window has to ask a person about first.

use std::path::Path;
use std::sync::Arc;

use futures::StreamExt;
use http_body_util::{BodyExt, Limited};
use hyper::body::Incoming;
use hyper::{Method, Request, Response, StatusCode};
use tokio::io::AsyncWriteExt;

use crate::error::{Error, Result};
use crate::server::control::{self, Control};
use crate::state::AppState;

use super::api::{json, message, not_found, refused, to_the_end, too_large, whole as body_with, Body, Sent};
use super::{console, Host};

/// The most that is asked for at once. A plan of a few hundred mods is the
/// largest of them, and is a fraction of this.
const MAX_ASKED: usize = 16 * 1024 * 1024;

/// The largest file that is taken, well past any mod there is.
const MAX_FILE: u64 = 2 * 1024 * 1024 * 1024;

pub(super) enum Route {
    Do(String),
    Events,
    AddFile,
    SetPicture(String),
    Picture(String),
}

impl Route {
    pub fn of(method: &Method, segments: &[&str]) -> Option<Self> {
        match (method, segments) {
            (&Method::POST, ["v1", "do", name]) => Some(Self::Do(name.to_string())),
            (&Method::GET, ["v1", "events"]) => Some(Self::Events),
            (&Method::PUT, ["v1", "servers", _, "files"]) => Some(Self::AddFile),
            (&Method::PUT, ["v1", "servers", _, "pictures", slot]) => {
                Some(Self::SetPicture(slot.to_string()))
            }
            (&Method::GET, ["v1", "servers", _, "pictures", slot]) => {
                Some(Self::Picture(slot.to_string()))
            }
            _ => None,
        }
    }
}

pub(super) async fn respond(
    host: &Arc<Host>,
    app: &Arc<AppState>,
    route: Route,
    id: String,
    mut request: Request<Incoming>,
) -> Response<Body> {
    // On tasks of their own, so that what was begun is finished even when nobody
    // waits for the answer any more.
    let (here, all) = (host.clone(), app.clone());
    let done = match route {
        Route::Events => return console::open(host, None, None, &mut request),
        Route::Picture(slot) => return picture(app, &id, &slot).await,
        Route::Do(name) => {
            let Ok(body) = Limited::new(request.into_body(), MAX_ASKED).collect().await else {
                return too_large();
            };
            let args: serde_json::Value = match serde_json::from_slice(&body.to_bytes()) {
                Ok(args) => args,
                Err(e) => return message(StatusCode::BAD_REQUEST, &format!("that is not JSON: {e}")),
            };
            // Not among those, because it is kept beside the servers here.
            if name == "recent_server_lines" {
                let id = args["id"].as_str().unwrap_or_default();
                return json(StatusCode::OK, &host.console.lines_of(id));
            }
            if !control::knows(&name) {
                return not_found();
            }
            let gone = args["id"].as_str().filter(|_| name == "delete_server").map(str::to_string);
            let done =
                to_the_end(async move { control::call(&with(&here, &all), &name, args).await }).await;
            if let Some(id) = gone {
                host.console.forget(&id);
            }
            done
        }
        Route::AddFile => {
            let (kind, name) = (asked(&request, "kind"), asked(&request, "name"));
            let arrived = match Arrived::take(app, &name, request).await {
                Ok(arrived) => arrived,
                Err(e) => return refused(e),
            };
            to_the_end(async move {
                let (cx, files) = (with(&here, &all), vec![arrived.path()]);
                let added = control::add_local_server_content(&cx, id, kind, files).await?;
                Ok(serde_json::json!(added))
            })
            .await
        }
        Route::SetPicture(slot) => {
            let name = asked(&request, "name");
            let arrived = match Arrived::take(app, &name, request).await {
                Ok(arrived) => arrived,
                Err(e) => return refused(e),
            };
            to_the_end(async move {
                let (cx, picked) = (with(&here, &all), Some(arrived.path()));
                Ok(serde_json::to_value(control::set_server_image(&cx, id, slot, picked).await?)?)
            })
            .await
        }
    };
    match done {
        Ok(said) => json(StatusCode::OK, &said),
        Err(e) => refused(e),
    }
}

fn with<'a>(host: &Host, app: &'a AppState) -> Control<'a> {
    Control { state: app, sink: host.sink.clone(), max_heap_mb: host.max_heap_mb }
}

/// What the address asked for under `name`, or nothing.
fn asked(request: &Request<Incoming>, name: &str) -> String {
    let query = request.uri().query().unwrap_or_default();
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.into_owned())
        .unwrap_or_default()
}

/// A file somebody sent, in a folder of its own until it was dealt with.
struct Arrived {
    folder: std::path::PathBuf,
    name: String,
}

impl Drop for Arrived {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.folder);
    }
}

impl Arrived {
    async fn take(app: &AppState, name: &str, request: Request<Incoming>) -> Result<Self> {
        if !crate::paths::is_one_name(Path::new(name)) {
            return Err(Error::msg("that is not the name of a file"));
        }
        let folder = app.paths.cache().join("arriving").join(uuid::Uuid::new_v4().to_string());
        tokio::fs::create_dir_all(&folder).await?;
        let arrived = Self { folder, name: name.to_string() };
        let mut file = tokio::fs::File::create(arrived.folder.join(name)).await?;
        let mut body = Sent(Some(request.into_body().into_data_stream()));
        let mut size = 0;
        while let Some(chunk) = body.next().await {
            let chunk = chunk.map_err(|_| Error::msg("that file did not arrive whole"))?;
            size += chunk.len() as u64;
            if size > MAX_FILE {
                return Err(Error::msg("that file is larger than 2 GB"));
            }
            file.write_all(&chunk).await?;
        }
        file.flush().await?;
        Ok(arrived)
    }

    fn path(&self) -> String {
        self.folder.join(&self.name).to_string_lossy().into_owned()
    }
}

async fn picture(app: &AppState, id: &str, slot: &str) -> Response<Body> {
    let Ok(server) = crate::server::load(&app.paths, id).await else {
        return not_found();
    };
    let name = if slot == "icon" { server.icon } else { server.banner };
    let path = name.and_then(|name| crate::paths::media_file(&app.paths.server_media(id), &name));
    match path {
        Some(path) => match tokio::fs::read(path).await {
            Ok(bytes) => Response::new(body_with(bytes)),
            Err(_) => not_found(),
        },
        None => not_found(),
    }
}
