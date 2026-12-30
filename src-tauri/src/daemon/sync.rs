//! The routes a paired computer keeps its instances the same with.
//!
//! ```text
//! GET    /v1/sync/since/{rev}/{version}            every instance, once something
//!                                                  is newer than that. Two
//!                                                  different Geodes may not mean
//!                                                  the same by what they keep, so
//!                                                  another version gets none
//! GET    /v1/sync/instances/{id}                   what one is made of
//! POST   /v1/sync/instances/{id}/files             [[path, entry]] → their bytes
//! POST   /v1/sync/instances/{id}/missing           a change → what of it to send
//! POST   /v1/sync/instances/{id}/store             a list like that, and the bytes
//! POST   /v1/sync/instances/{id}/apply             {from, change}
//! POST   /v1/sync/instances/{id}/turn              {take, stamp}
//! DELETE /v1/sync/instances/{id}                   {from}
//! ```
//!
//! Only for a device that was paired and then allowed this too, by somebody at
//! this computer ([`Door::share_instances`](crate::manage::door::Door)). No route
//! turns that on, and `geoded` has none of these. [`crate::sync`] does the work;
//! as in [`super::api`], what is here is the envelope.
//!
//! What a device may write to is an instance's game folder and its pictures. Its
//! settings for this computer, which hold the commands Geode runs and the switch
//! for the sandbox, are not among what travels.

use std::sync::Arc;

use futures::TryStreamExt;
use http_body_util::{BodyExt, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{CACHE_CONTROL, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::error::Error;
use crate::net::Progress;
use crate::share::link::Pin;
use crate::sync::hub::No;
use crate::sync::other_end;
use crate::sync::wire::{may_pass, receive, send, Files, MAX_LIST};

use super::api::{json, message, not_found, refused, too_large, Body, Sent};
use super::{Guard, Host};

#[derive(Deserialize)]
struct From {
    from: String,
}

pub(super) async fn respond(
    host: &Arc<Host>,
    shown: Option<Pin>,
    method: &Method,
    path: &[&str],
    request: Request<Incoming>,
) -> Response<Body> {
    let (Guard::Devices(door), Some(sync), Some(shown)) = (&host.guard, &host.sync, shown) else {
        return not_found();
    };
    let Some(device) = door.device(shown).filter(|device| device.instances) else {
        return message(StatusCode::FORBIDDEN, &other_end(&super::api::our_name()));
    };
    let (app, hub) = match sync.hub() {
        Ok(running) => running,
        Err(e) => return refused(e),
    };
    let answer = match (method, path) {
        (&Method::GET, ["since", rev, theirs]) => {
            let Ok(seen) = rev.parse() else { return not_found() };
            let (us, ours) = (super::api::our_name(), env!("CARGO_PKG_VERSION"));
            if *theirs != ours {
                return message(
                    StatusCode::FORBIDDEN,
                    &format!(
                        "Both computers need the same Geode. {us} has {ours} and {} has {theirs}.",
                        device.name
                    ),
                );
            }
            Ok(json(StatusCode::OK, &hub.list(app, &device.id, seen).await))
        }
        (&Method::GET, ["instances", id]) => {
            hub.index(app, id).await.map(|index| json(StatusCode::OK, &index))
        }
        (&Method::POST, ["instances", id, "store"]) => {
            let copying = hub.copies(id, &device.name);
            let progress = Progress::new(host.sink.clone(), format!("sync:{id}"));
            progress.stage(&format!("Copying from {}", device.name), 0).await;
            let body = Sent(Some(request.into_body().into_data_stream()));
            let stored = match hub.arrived(id) {
                Ok(arrived) => receive(body, arrived, None, &progress).await,
                Err(e) => Err(e),
            };
            drop(copying);
            // It is the device that says when it does not work, and tries again.
            progress.finish().await;
            hub.heard_from(&device.id);
            stored.map(|()| json(StatusCode::OK, &serde_json::json!({}))).map_err(|e| match may_pass(&e) {
                true => No::Later(e.to_string()),
                false => No::Never(e),
            })
        }
        _ => {
            let body = match Limited::new(request.into_body(), MAX_LIST).collect().await {
                Ok(body) => body.to_bytes(),
                Err(_) => return too_large(),
            };
            match (method, path) {
                (&Method::DELETE, ["instances", id]) => match read::<From>(&body) {
                    Ok(asked) => hub.delete(app, &device.id, id, &asked.from).await.map(ok),
                    Err(e) => Err(e),
                },
                (&Method::POST, ["instances", id, "files"]) => match read::<Files>(&body) {
                    Ok(files) => match hub.folder(id, &files) {
                        Ok(root) => {
                            let copying = hub.copies(id, &device.name);
                            let progress = Progress::silent(format!("sync:{id}"));
                            let sending = send(root, files, false, progress).map_ok(move |bytes| {
                                let _until_it_is_sent = &copying;
                                Frame::data(bytes)
                            });
                            Ok(Response::builder()
                                .status(StatusCode::OK)
                                .header(CONTENT_TYPE, "application/octet-stream")
                                .header(CACHE_CONTROL, "no-store")
                                .body(BodyExt::boxed(StreamBody::new(sending)))
                                .expect("a response built from fixed, valid parts"))
                        }
                        Err(e) => Err(No::Never(e)),
                    },
                    Err(e) => Err(e),
                },
                (&Method::POST, ["instances", id, "missing"]) => match read(&body) {
                    Ok(change) => hub.missing(id, change).await.map(ok).map_err(No::Never),
                    Err(e) => Err(e),
                },
                (&Method::POST, ["instances", id, "apply"]) => match read(&body) {
                    Ok(asked) => {
                        // Not cut off when the device goes: what is begun here is
                        // half of a world until it is done.
                        let (sync, device, id) = (sync.clone(), device.id, id.to_string());
                        let applying = tokio::spawn(async move {
                            let (app, hub) = sync.hub()?;
                            hub.apply(app, &device, &id, asked).await
                        });
                        match applying.await {
                            Ok(done) => done.map(ok),
                            Err(e) => Err(No::Never(Error::msg(format!("putting files in place failed: {e}")))),
                        }
                    }
                    Err(e) => Err(e),
                },
                (&Method::POST, ["instances", id, "turn"]) => match read(&body) {
                    Ok(asked) => hub.turn(app, &device, id, asked).await.map(ok),
                    Err(e) => Err(e),
                },
                _ => return not_found(),
            }
        }
    };
    match answer {
        Ok(answer) => answer,
        Err(No::Later(why)) => message(StatusCode::CONFLICT, &why),
        Err(No::Never(e)) => refused(e),
    }
}

fn ok<T: serde::Serialize>(value: T) -> Response<Body> {
    json(StatusCode::OK, &value)
}

fn read<T: DeserializeOwned>(body: &Bytes) -> Result<T, No> {
    serde_json::from_slice(body)
        .map_err(|e| No::Never(Error::msg(format!("that is not what this route expects: {e}"))))
}
