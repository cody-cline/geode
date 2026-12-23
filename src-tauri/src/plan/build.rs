//! Turning a resolved plan into a real instance.
//!
//! The plan says *which* mods; the chosen target says which loader and game
//! version. Together those pin down exactly one file per mod — including the
//! awkward ones, where the answer is a Fabric build run through Connector, or a
//! build from a neighbouring patch version. Each mod is installed against the
//! pair its own verdict named, not the instance's, or those two cases would
//! quietly fetch the wrong file or nothing at all.

use serde::Serialize;

use crate::error::{Error, Result};
use crate::instance::{self, Instance};
use crate::meta::Loader;
use crate::net::Progress;
use crate::paths::Paths;
use crate::providers::{self, Project, Provider, Version};

use super::resolve::{Fit, Target};
use super::Plan;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub instance_id: String,
    pub instance_name: String,
    /// Display names of everything that landed, mods and dependencies alike.
    pub installed: Vec<String>,
    /// What could not be installed, with the reason.
    pub skipped: Vec<String>,
}

/// The newest loader build for a target, which is what an instance created at
/// it runs.
///
/// A loader build is Minecraft-specific — a NeoForge or Forge version names
/// the game version it was built for — so it is resolved from what the loader
/// actually publishes rather than carried over from somewhere else.
pub(crate) async fn newest_loader_build(
    client: &reqwest::Client,
    loader: Loader,
    game_version: &str,
    progress: &Progress,
) -> Result<String> {
    progress.stage("Finding a loader build", 1).await;
    let builds = crate::meta::loader_versions(client, loader, game_version).await?;
    let build = builds.first().cloned().ok_or_else(|| {
        Error::msg(format!(
            "no {} build exists for Minecraft {game_version}",
            loader.display_name(),
        ))
    })?;
    progress.advance(1, &build).await;
    Ok(build)
}

/// Which loaders to ask for this mod's files, in order of preference.
///
/// Normally just the target's own. Two exceptions: a Connector fit wants the
/// Fabric build by definition, and a Quilt target should take a Fabric build
/// when the mod ships no Quilt one — Quilt loads those directly, which is why
/// the resolver counted it as a native fit in the first place.
///
/// Reachable from `plan::resolve` because this list is also the whole answer to
/// "would carrying this mod find anything?" — `Support::carried_to` reads it
/// rather than keeping a second copy. Two copies of which loaders stand in for
/// which would drift, and then a screen would promise a carry the install
/// cannot make.
pub(crate) fn loaders_to_try(fit: Fit, target_loader: &str) -> Vec<&'static str> {
    match fit {
        Fit::Connector | Fit::ConnectorNear => vec!["fabric"],
        _ if target_loader == "quilt" => vec!["quilt", "fabric"],
        _ => match target_loader {
            "fabric" => vec!["fabric"],
            "neoforge" => vec!["neoforge"],
            "forge" => vec!["forge"],
            _ => vec![],
        },
    }
}

/// Create the instance the target describes and install the plan into it.
pub async fn build(
    client: &reqwest::Client,
    paths: &Paths,
    plan: &Plan,
    target: &Target,
    name: Option<String>,
    curseforge_key: Option<&str>,
    progress: &Progress,
) -> Result<BuildReport> {
    let loader = Loader::parse(&target.loader)
        .filter(|l| l.supports_mods())
        .ok_or_else(|| Error::msg(format!("'{}' is not a mod loader", target.loader)))?;

    let loader_version =
        newest_loader_build(client, loader, &target.game_version, progress).await?;

    let display_name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| plan.name.clone());

    let mut inst = instance::create(
        paths,
        display_name,
        target.game_version.clone(),
        loader,
        loader_version,
    )
    .await?;

    let mut report = BuildReport {
        instance_id: inst.id.clone(),
        instance_name: inst.name.clone(),
        installed: Vec::new(),
        skipped: Vec::new(),
    };

    // The Connector runtime goes in before any Fabric jar does: a Fabric mod in
    // a NeoForge mods folder does nothing on its own, and a failure here should
    // stop before the folder fills up with jars that cannot load.
    let needs_connector = target
        .fits
        .iter()
        .any(|f| matches!(f.fit, Fit::Connector | Fit::ConnectorNear));
    if needs_connector {
        match crate::connector::ensure_stack(client, paths, &mut inst, progress).await {
            Ok(added) => report.installed.extend(added),
            Err(e) => {
                let _ = inst.save(paths).await;
                return Err(e);
            }
        }
    }

    let wanted: Vec<_> = target
        .fits
        .iter()
        .filter(|f| f.fit != Fit::Missing)
        .collect();
    progress.stage("Installing mods", wanted.len() as u64).await;

    for fit in wanted {
        progress.check_cancelled()?;
        progress.advance(1, &fit.name).await;

        // The version this mod's verdict named, which is the target's own
        // except where the resolver reached into a neighbouring patch.
        let game_version = fit
            .via_version
            .clone()
            .unwrap_or_else(|| target.game_version.clone());

        match install_one(
            client,
            paths,
            &mut inst,
            fit.fit,
            &target.loader,
            &fit.provider,
            &fit.project_id,
            plan.picked(&fit.provider, &fit.project_id),
            &game_version,
            curseforge_key,
            progress,
        )
        .await
        {
            Ok(installed) => report.installed.extend(installed),
            Err(e) => report.skipped.push(format!("{}: {e}", fit.name)),
        }
    }

    for fit in target.fits.iter().filter(|f| f.fit == Fit::Missing) {
        report.skipped.push(format!(
            "{}: nothing runs on {} {}",
            fit.name,
            loader.display_name(),
            target.game_version
        ));
    }

    // Save regardless of what failed: a part-built instance is more useful than
    // a directory the launcher refuses to acknowledge.
    inst.save(paths).await?;
    Ok(report)
}

/// The project, the file and the loader that file is built for: one mod's
/// answer at one target.
///
/// `Ok(None)` is an answer — the provider was asked and publishes nothing that
/// would run here — while `Err` is the absence of one, a question that could
/// not be put at all. Keeping those apart is the whole reason this is not
/// folded back into [`install_one`]: re-targeting an installed instance turns
/// a mod off when the answer is no, and must never do that because a request
/// failed.
#[allow(clippy::too_many_arguments)] // one mod's coordinates, travelling together
pub(crate) async fn file_for(
    client: &reqwest::Client,
    fit: Fit,
    target_loader: &str,
    provider: &str,
    project_id: &str,
    game_version: &str,
    curseforge_key: Option<&str>,
) -> Result<Option<(Project, Version, &'static str)>> {
    let provider = Provider::parse(provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let project = providers::project(client, provider, project_id, curseforge_key).await?;

    for loader in loaders_to_try(fit, target_loader) {
        let versions = providers::versions(
            client,
            provider,
            project_id,
            Some(game_version),
            Some(loader),
            curseforge_key,
        )
        .await?;

        if let Some(best) = crate::install::content::pick_best(&versions) {
            return Ok(Some((project, best.clone(), loader)));
        }
    }

    Ok(None)
}

/// The same answer with the Minecraft version left out of the question: the
/// newest file this project has for the target's loader, whatever version its
/// author built it for.
///
/// [`file_for`] cannot be asked this, because every rung of the ladder it
/// serves names a version — which is the whole point of a ladder. This is what
/// [`crate::instance::content::ContentRecord::ignore_game_version`] reaches
/// when the ladder has run out, and it keeps the two halves of that override
/// honest: the loader is still asked for, through the same
/// [`loaders_to_try`] as a native fit, so Quilt still falls back to Fabric and
/// nothing is ever handed a jar for a loader that would not load it.
///
/// `Ok(None)` and `Err` mean here exactly what they mean in [`file_for`], and
/// for the same reason: the caller turns a mod off over the first and must
/// never turn one off over the second.
pub(crate) async fn newest_file_for(
    client: &reqwest::Client,
    target_loader: &str,
    provider: &str,
    project_id: &str,
    curseforge_key: Option<&str>,
) -> Result<Option<(Project, Version, &'static str)>> {
    let provider = Provider::parse(provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let project = providers::project(client, provider, project_id, curseforge_key).await?;

    for loader in loaders_to_try(Fit::Native, target_loader) {
        let mut versions =
            providers::versions(client, provider, project_id, None, Some(loader), curseforge_key)
                .await?;
        crate::install::content::newest_first(&mut versions);
        if let Some(best) = crate::install::content::pick_best(&versions) {
            return Ok(Some((project, best.clone(), loader)));
        }
    }

    Ok(None)
}

/// The same answer for a mod with a version picked: that version, and which of
/// the loaders it could run through here it is built for.
async fn picked_file(
    client: &reqwest::Client,
    fit: Fit,
    target_loader: &str,
    provider: &str,
    project_id: &str,
    version_id: &str,
    curseforge_key: Option<&str>,
) -> Result<Option<(Project, Version, &'static str)>> {
    let provider = Provider::parse(provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let version =
        providers::version(client, provider, project_id, version_id, curseforge_key).await?;
    let Some(loader) = built_for(&version.loaders, fit, target_loader) else {
        return Ok(None);
    };
    let project = providers::project(client, provider, project_id, curseforge_key).await?;
    Ok(Some((project, version, loader)))
}

fn built_for(loaders: &[String], fit: Fit, target_loader: &str) -> Option<&'static str> {
    loaders_to_try(fit, target_loader)
        .into_iter()
        .find(|want| loaders.iter().any(|l| l.eq_ignore_ascii_case(want)))
}

#[allow(clippy::too_many_arguments)] // one mod's coordinates, travelling together
async fn install_one(
    client: &reqwest::Client,
    paths: &Paths,
    inst: &mut Instance,
    fit: Fit,
    target_loader: &str,
    provider: &str,
    project_id: &str,
    picked: Option<&str>,
    game_version: &str,
    curseforge_key: Option<&str>,
    progress: &Progress,
) -> Result<Vec<String>> {
    let found = match picked {
        Some(id) => {
            picked_file(client, fit, target_loader, provider, project_id, id, curseforge_key)
                .await?
        }
        None => {
            file_for(
                client,
                fit,
                target_loader,
                provider,
                project_id,
                game_version,
                curseforge_key,
            )
            .await?
        }
    };
    let Some((project, version, loader)) = found else {
        return Err(Error::msg(format!(
            "no installable build for Minecraft {game_version}"
        )));
    };

    let report = crate::install::content::install_with_dependencies(
        client,
        paths,
        inst,
        &version,
        &project,
        // Dependencies follow the mod, not the instance: a Fabric mod
        // running through Connector needs its Fabric dependencies.
        game_version,
        loader,
        curseforge_key,
        progress,
    )
    .await?;

    let mut names = report.installed;
    names.extend(report.skipped.into_iter().map(|s| format!("(skipped) {s}")));
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_connector_fit_always_installs_the_fabric_build() {
        assert_eq!(loaders_to_try(Fit::Connector, "neoforge"), vec!["fabric"]);
        assert_eq!(
            loaders_to_try(Fit::ConnectorNear, "neoforge"),
            vec!["fabric"]
        );
    }

    #[test]
    fn a_native_fit_installs_the_targets_own_loader() {
        assert_eq!(loaders_to_try(Fit::Native, "neoforge"), vec!["neoforge"]);
        assert_eq!(loaders_to_try(Fit::NearVersion, "fabric"), vec!["fabric"]);
    }

    #[test]
    fn quilt_falls_back_to_a_fabric_build() {
        // The resolver counts a Fabric-only mod as native on Quilt, so the
        // install has to be able to actually find that file.
        assert_eq!(loaders_to_try(Fit::Native, "quilt"), vec!["quilt", "fabric"]);
    }

    /// Its dependencies are looked up for the loader named here, so a picked
    /// Fabric file going onto NeoForge through Connector must say Fabric.
    #[test]
    fn a_picked_file_says_which_loader_it_is_built_for() {
        let on = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let both = on(&["fabric", "neoforge"]);
        assert_eq!(built_for(&both, Fit::Native, "neoforge"), Some("neoforge"));
        assert_eq!(built_for(&both, Fit::Connector, "neoforge"), Some("fabric"));
        assert_eq!(built_for(&on(&["Fabric"]), Fit::Native, "quilt"), Some("fabric"));
        assert_eq!(built_for(&on(&["forge"]), Fit::Native, "neoforge"), None);
    }
}
