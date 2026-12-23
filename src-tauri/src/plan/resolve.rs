//! Finding a loader and game version that can run a whole plan.
//!
//! The shape of the problem: every mod publishes files for some set of
//! *(loader, game version)* pairs, and we need the one pair that covers as much
//! of the plan as possible — preferring Fabric, then NeoForge, then Forge.
//!
//! Two things make it more than a set intersection:
//!
//! * **Sinytra Connector** lets a Fabric file run on (Neo)Forge, so a mod with
//!   no native build is not necessarily a dead end. It is a compromise rather
//!   than a solution, so it costs.
//! * **Neighbouring patch versions** usually load — a 1.21.3 Fabric jar on
//!   1.21.1 is normally fine, the same jar on NeoForge normally is not. Also a
//!   compromise, and a dearer one on the Forge side.
//!
//! Pairs are read from the files themselves, never from a project's `loaders`
//! and `game_versions` arrays: those are independent unions, and a mod listing
//! both Fabric and 1.21.1 has not promised a Fabric build *for* 1.21.1. The
//! same trap [`crate::connector`] documents, for the same reason.

use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

use futures::stream::{FuturesUnordered, StreamExt};
use serde::Serialize;
use tokio::sync::RwLock;

use crate::connector::SupportMatrix;
use crate::error::Result;
use crate::net::Progress;
use crate::providers::{self, Provider, Version};

use super::PlanMod;

/// Loaders a plan can target, most preferred first.
///
/// Fabric leads by the user's preference, then NeoForge, then Forge. Quilt is
/// last: it runs Fabric mods, so it is only ever the answer when something
/// ships a Quilt file and nothing else.
pub const LOADER_ORDER: [&str; 4] = ["fabric", "neoforge", "forge", "quilt"];

fn loader_rank(loader: &str) -> usize {
    LOADER_ORDER
        .iter()
        .position(|l| *l == loader)
        .unwrap_or(LOADER_ORDER.len())
}

fn is_forge_family(loader: &str) -> bool {
    matches!(loader, "forge" | "neoforge")
}

/// A plain Minecraft release: `1.21` or `1.21.1`, never `24w14a` or `1.21-pre2`.
///
/// Snapshots would multiply the candidate list by an order of magnitude to
/// suggest targets nobody plays a modpack on.
fn is_release(v: &str) -> bool {
    let mut parts = 0;
    for segment in v.split('.') {
        if segment.is_empty() || !segment.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        parts += 1;
    }
    (2..=3).contains(&parts)
}

/// `1.21.1` and `1.21.3` share the family `1.21`; `1.20.1` does not.
///
/// This is the unit of "minor versions can generally be combined" — within a
/// family a jar usually still loads, across families it does not.
fn family(v: &str) -> &str {
    match v.match_indices('.').nth(1) {
        Some((at, _)) => &v[..at],
        None => v,
    }
}

/// Sortable form of a release version, so `1.21.10` ranks above `1.21.9`.
fn version_key(v: &str) -> (u32, u32, u32) {
    let mut parts = v.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// The newest Minecraft release one file says it is for.
///
/// A single file commonly lists several, and which one it "is for" matters
/// twice: it is what a report says the mod was carried over on, and it is the
/// version the mod's own dependencies are resolved against, which everything
/// that installs a mod against a pair other than the instance's already does.
/// Snapshots are skipped the way [`is_release`] skips them everywhere else,
/// and a list of nothing but snapshots answers `None` rather than picking one —
/// the caller then has nothing to claim, which is the honest outcome.
pub(crate) fn newest_game_version(game_versions: &[String]) -> Option<&String> {
    game_versions
        .iter()
        .filter(|v| is_release(v))
        .max_by_key(|v| version_key(v))
}

/// Every (loader, game version) pair one project ships a usable file for.
#[derive(Debug, Clone, Default)]
pub struct Support {
    pairs: HashSet<(String, String)>,
}

impl Support {
    pub fn from_versions(versions: &[Version]) -> Self {
        Self::from_pairs(providers::pairs_from_versions(versions))
    }

    /// Keep the pairs a plan can actually target: a loader we can install, and
    /// a plain Minecraft release.
    pub fn from_pairs(pairs: impl IntoIterator<Item = (String, String)>) -> Self {
        let mut kept = HashSet::new();
        for (loader, game) in pairs {
            let loader = loader.to_ascii_lowercase();
            if LOADER_ORDER.contains(&loader.as_str()) && is_release(&game) {
                kept.insert((loader, game));
            }
        }
        Self { pairs: kept }
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    fn has(&self, loader: &str, game: &str) -> bool {
        self.pairs
            .contains(&(loader.to_string(), game.to_string()))
    }

    /// The newest version this loader is covered for inside `game`'s family,
    /// ignoring `game` itself. Newest because a jar built for a later patch of
    /// the same family is the usual case and normally still loads.
    fn nearest(&self, loader: &str, game: &str) -> Option<String> {
        let want = family(game);
        self.pairs
            .iter()
            .filter(|(l, g)| l == loader && g != game && family(g) == want)
            .map(|(_, g)| g.clone())
            .max_by_key(|g| version_key(g))
    }

    /// Whether carrying this mod onto `target_loader` would find anything at
    /// all — the question
    /// [`crate::instance::content::ContentRecord::ignore_game_version`] asks
    /// once the ladder has run out.
    ///
    /// Answerable from the pairs already in hand, with no request of anyone,
    /// because the carry drops the Minecraft version from the question and
    /// nothing else: it asks [`crate::plan::build::newest_file_for`] for the
    /// newest build published for the target's loader, and that walks the same
    /// `loaders_to_try` a native fit does — which is the list read here rather
    /// than a second copy of it.
    ///
    /// One consequence is worth stating, because it is the half people expect
    /// the box to override and it does not: a Fabric-only mod is **not**
    /// carried onto a NeoForge target, since the list for `neoforge` is
    /// `["neoforge"]` alone. The box drops the version filter, never the
    /// loader — a Fabric jar in a NeoForge `mods/` folder does nothing, and
    /// the one case where crossing loaders works is Connector, which is a rung
    /// of the ladder and modelled from Connector's own published files.
    fn carried_to(&self, target_loader: &str) -> bool {
        let loaders = crate::plan::build::loaders_to_try(Fit::Native, target_loader);
        self.pairs
            .iter()
            .any(|(l, _)| loaders.contains(&l.as_str()))
    }

    /// Where this mod *can* run, one entry per loader it supports.
    ///
    /// One per loader rather than the best few overall, because the best few
    /// overall is a lie by omission: JEI publishes for three loaders across
    /// dozens of versions, and taking the top three by our own loader
    /// preference listed three Fabric versions while hiding all thirty-nine
    /// Forge ones. Every loader appears here, so the list can be read as
    /// complete.
    ///
    /// The version shown is the target's own wherever the mod has it, because
    /// "the same version, on another loader" is the most useful thing this can
    /// say — it means change one thing, not two.
    fn reachable_on(&self, game: &str) -> Vec<(String, String)> {
        let mut loaders: Vec<String> = self.pairs.iter().map(|(l, _)| l.clone()).collect();
        loaders.sort_by_key(|l| loader_rank(l));
        loaders.dedup();

        loaders
            .into_iter()
            .filter_map(|loader| {
                let version = if self.has(&loader, game) {
                    game.to_string()
                } else {
                    self.pairs
                        .iter()
                        .filter(|(l, _)| *l == loader)
                        .map(|(_, g)| g.clone())
                        .max_by_key(|g| version_key(g))?
                };
                Some((loader, version))
            })
            .collect()
    }
}

/// How well one mod fits a candidate target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Fit {
    /// A file for exactly this loader and version.
    Native,
    /// A file for this loader, but a neighbouring patch version.
    NearVersion,
    /// A Fabric file, run on (Neo)Forge through Sinytra Connector.
    Connector,
    /// A Fabric file from a neighbouring patch version, through Connector.
    ConnectorNear,
    /// Nothing here works.
    Missing,
}

impl Fit {
    /// What this compromise costs the plan.
    ///
    /// Zero for a native file. A near-version jar is cheap on Fabric, where
    /// cross-patch loading usually works, and dear on the Forge side, where it
    /// usually does not. Connector sits between them, and stacking both is the
    /// sum of the two.
    fn cost(self, loader: &str) -> u32 {
        match self {
            Fit::Native => 0,
            Fit::NearVersion => {
                if is_forge_family(loader) {
                    4
                } else {
                    2
                }
            }
            Fit::Connector => 3,
            Fit::ConnectorNear => 7,
            // Counted separately: a missing mod is not a compromise, it is a
            // hard conflict, and no amount of cost should outweigh one.
            Fit::Missing => 0,
        }
    }
}

/// One mod's verdict at one target.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModFit {
    pub provider: String,
    pub project_id: String,
    pub name: String,
    pub fit: Fit,
    /// The game version whose file would be used, when it is not the target's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub via_version: Option<String>,
    /// Where this mod can run instead, when it cannot run here: one
    /// human-readable pair like `Fabric 1.20.1` per loader it supports, in
    /// preference order. Complete, so it can be read as the whole answer.
    ///
    /// Filled for a carried mod too — where else it exists is still true, and
    /// it is the only other thing the screen can say about one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub elsewhere: Vec<String>,
    /// Nothing published runs at this target, but this mod's own box is
    /// ticked, so applying will carry its newest build over rather than turn
    /// it off.
    ///
    /// Deliberately not a [`Fit`], and deliberately costing nothing. A `Fit`
    /// is something the resolver ranks when it decides which targets to offer
    /// for a whole instance, and this is not evidence about a target — it is
    /// one person's judgement about one mod. Put in the cost model it would
    /// start recommending versions on the strength of a box somebody ticked,
    /// which is the opposite of deriving support from what the upstream
    /// publishes. [`crate::instance::retarget`] keeps the override the same
    /// shape on the applying side: one rung below the ladder, never in it.
    ///
    /// True only when a carry would actually find something — see
    /// [`Support::carried_to`]. A screen that promised a mod would be carried
    /// over where the install will turn it off is the exact bug this whole
    /// path was rewritten for once already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub carried: bool,
}

/// A candidate answer: one loader, one game version, and what it costs.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    pub loader: String,
    pub game_version: String,
    pub fits: Vec<ModFit>,
    /// Mods with no way to run here at all.
    ///
    /// The ranking's first key, and read off what the providers publish and
    /// nothing else: a ticked box never moves it. That is what keeps a target
    /// where a mod has a real build genuinely better than one where it only
    /// gets carried.
    pub missing: usize,
    /// Of [`Self::missing`], the ones a ticked box will carry over anyway.
    pub carried: usize,
    /// Of [`Self::missing`], the ones that really will not be here afterwards —
    /// the number somebody is being asked to accept.
    ///
    /// Three counts where two would do, deliberately. The alternative is the
    /// frontend working out `missing - carried` for itself, which is a second
    /// copy of a count, and a second copy of a count is what this repo keeps
    /// getting bitten by. `missing == carried + blocked` holds at every target
    /// and is pinned by a test.
    pub blocked: usize,
    /// Mods that would need Sinytra Connector.
    pub connector: usize,
    /// Mods that would run on a jar built for a neighbouring version.
    pub near: usize,
    pub native: usize,
    /// Summed compromise cost, for ordering. Lower is better.
    pub cost: u32,
}

/// A mod that has nowhere to go, and why.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UnresolvedMod {
    pub provider: String,
    pub project_id: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Resolution {
    /// Candidate targets, best first.
    pub targets: Vec<Target>,
    /// Mods we could not read a file list for at all.
    pub unresolved: Vec<UnresolvedMod>,
    /// Non-fatal problems worth showing, e.g. a missing CurseForge key.
    pub warnings: Vec<String>,
}

fn label(loader: &str, game: &str) -> String {
    let name = match loader {
        "fabric" => "Fabric",
        "quilt" => "Quilt",
        "neoforge" => "NeoForge",
        "forge" => "Forge",
        other => other,
    };
    format!("{name} {game}")
}

/// Every way one mod could run at one target, cheapest first — each one a file
/// that can actually be asked for, with the game version to ask it at.
///
/// Empty for a mod with nothing here at all, which is [`Fit::Missing`].
///
/// The ranking reads the first entry and stops; installing walks the whole
/// list. That is the point of it being one function: a preview that ranked a
/// target on a neighbouring-patch build and an install that only ever asked
/// for the target's own version turned off the very mods the screen had just
/// shown as fitting. Whatever is offered here is what
/// [`crate::instance::retarget`] tries, in this order.
pub(crate) fn ladder(
    support: &Support,
    loader: &str,
    game: &str,
    matrix: &SupportMatrix,
) -> Vec<(Fit, Option<String>)> {
    let mut rungs = Vec::new();

    // One rung for both, because one request answers both: Quilt loads Fabric
    // mods directly — no compatibility layer involved — and `loaders_to_try`
    // asks for a Quilt build and then a Fabric one.
    if support.has(loader, game) || (loader == "quilt" && support.has("fabric", game)) {
        rungs.push((Fit::Native, None));
    }

    let connector_here = is_forge_family(loader) && matrix.supports(game, loader);
    if connector_here && support.has("fabric", game) {
        rungs.push((Fit::Connector, None));
    }

    if let Some(near) = support.nearest(loader, game) {
        rungs.push((Fit::NearVersion, Some(near)));
    }
    if loader == "quilt" {
        if let Some(near) = support.nearest("fabric", game) {
            rungs.push((Fit::NearVersion, Some(near)));
        }
    }
    if connector_here {
        if let Some(near) = support.nearest("fabric", game) {
            rungs.push((Fit::ConnectorNear, Some(near)));
        }
    }
    // Quilt's two near rungs are the same request when the mod's newest Quilt
    // and Fabric builds are the same version.
    rungs.dedup();
    rungs
}

/// Decide how one mod fares at one target: the best rung of its ladder.
fn classify(
    support: &Support,
    loader: &str,
    game: &str,
    matrix: &SupportMatrix,
) -> (Fit, Option<String>) {
    ladder(support, loader, game, matrix)
        .into_iter()
        .next()
        .unwrap_or((Fit::Missing, None))
}

/// Score and order every target the plan's mods make possible.
///
/// Pure, so the whole ranking is testable without touching the network.
///
/// The ordering is lexicographic rather than a weighted sum, because each step
/// answers a different question and they are not interchangeable: a target that
/// drops a mod is never rescued by being on a nicer loader, and a shaky Fabric
/// answer should lose to a clean NeoForge one.
///
/// Nothing is left off the end. A target missing from this list is one nobody
/// can choose, and one already chosen that drops out of it is a choice lost.
///
/// `ignore_version` holds the keys — [`PlanMod::key`]'s own shape, so the two
/// cannot disagree about case — of the mods whose own box is ticked. It changes
/// nothing about the ranking: which targets are offered and in what order is
/// read off what the providers publish, and a box somebody ticked is not
/// evidence about a target. All it decides is whether a mod with nothing here
/// is reported as [`Target::carried`] or as [`Target::blocked`], so that the
/// preview says what applying will actually do with it.
/// [`crate::instance::replan`] fills the set from an installed instance's
/// records; a saved plan has no instance and no records, so it passes an empty
/// one.
pub fn rank(
    mods: &[(PlanMod, Support)],
    ignore_version: &HashSet<(String, String)>,
    matrix: &SupportMatrix,
) -> Vec<Target> {
    let mut candidates: HashSet<(String, String)> = HashSet::new();
    for (_, support) in mods {
        for pair in &support.pairs {
            candidates.insert(pair.clone());
        }
    }

    let mut targets: Vec<Target> = candidates
        .into_iter()
        .map(|(loader, game)| {
            let mut target = Target {
                fits: Vec::with_capacity(mods.len()),
                missing: 0,
                carried: 0,
                blocked: 0,
                connector: 0,
                near: 0,
                native: 0,
                cost: 0,
                loader: loader.clone(),
                game_version: game.clone(),
            };

            for (plan_mod, support) in mods {
                let (fit, via) = classify(support, &loader, &game, matrix);
                // Both halves, or the screen promises a carry the install
                // cannot make: the box is only consulted where the honest
                // question had no answer, and it only buys anything where the
                // author has published something for this loader.
                let carried = fit == Fit::Missing
                    && ignore_version.contains(&plan_mod.key())
                    && support.carried_to(&loader);
                match fit {
                    Fit::Native => target.native += 1,
                    Fit::Connector => target.connector += 1,
                    Fit::NearVersion => target.near += 1,
                    Fit::ConnectorNear => {
                        target.connector += 1;
                        target.near += 1;
                    }
                    Fit::Missing => {
                        target.missing += 1;
                        if carried {
                            target.carried += 1;
                        } else {
                            target.blocked += 1;
                        }
                    }
                }
                target.cost += fit.cost(&loader);

                target.fits.push(ModFit {
                    provider: plan_mod.provider.clone(),
                    project_id: plan_mod.project_id.clone(),
                    name: plan_mod.name.clone(),
                    fit,
                    via_version: via,
                    elsewhere: if fit == Fit::Missing {
                        support
                            .reachable_on(&game)
                            .iter()
                            .map(|(l, g)| label(l, g))
                            .collect()
                    } else {
                        Vec::new()
                    },
                    carried,
                });
            }
            target
        })
        .collect();

    targets.sort_by(|a, b| {
        a.missing
            .cmp(&b.missing)
            .then_with(|| a.cost.cmp(&b.cost))
            .then_with(|| loader_rank(&a.loader).cmp(&loader_rank(&b.loader)))
            .then_with(|| version_key(&b.game_version).cmp(&version_key(&a.game_version)))
    });
    targets
}

/// Read every mod's file list, then rank the targets they allow.
///
/// Takes the mods rather than the plan holding them: an installed instance's
/// mods are the same question asked of a list that was never a plan on disk —
/// see [`crate::instance::replan`].
///
/// `ignore_version` is passed straight through to [`rank`], which is where it
/// is documented. It is a parameter rather than a field on [`PlanMod`] because
/// a plan is saved to disk: a saved plan has no instance and no records, so it
/// could never set the flag, and the field would be dead weight in a persisted
/// type.
pub async fn resolve(
    client: &reqwest::Client,
    mods: &[PlanMod],
    ignore_version: &HashSet<(String, String)>,
    matrix: &SupportMatrix,
    cache: &SupportCache,
    curseforge_key: Option<&str>,
    progress: &Progress,
) -> Result<Resolution> {
    let mut warnings = Vec::new();
    let mut unresolved = Vec::new();
    let mut resolved: Vec<(PlanMod, Support)> = Vec::new();

    if mods.is_empty() {
        return Ok(Resolution {
            targets: Vec::new(),
            unresolved,
            warnings,
        });
    }

    progress
        .stage("Reading published versions", mods.len() as u64)
        .await;

    // Bounded concurrency: Modrinth is generous but a 60-mod plan firing 60
    // simultaneous requests is rude and gets rate-limited for it.
    const CONCURRENCY: usize = 8;
    let mut pending = mods.iter().cloned();
    let mut inflight = FuturesUnordered::new();

    for _ in 0..CONCURRENCY.min(mods.len()) {
        if let Some(plan_mod) = pending.next() {
            inflight.push(support_for(client, cache, plan_mod, curseforge_key));
        }
    }

    while let Some((plan_mod, outcome)) = inflight.next().await {
        progress.advance(1, &plan_mod.name).await;
        progress.check_cancelled()?;

        match outcome {
            Ok(support) if support.is_empty() => unresolved.push(UnresolvedMod {
                provider: plan_mod.provider.clone(),
                project_id: plan_mod.project_id.clone(),
                name: plan_mod.name.clone(),
                reason: match &plan_mod.version {
                    Some(v) => format!("version {} has no file a plan can use", v.number),
                    None => "publishes no downloadable file for any loader".into(),
                },
            }),
            Ok(support) => resolved.push((plan_mod, support)),
            Err(e) => unresolved.push(UnresolvedMod {
                provider: plan_mod.provider.clone(),
                project_id: plan_mod.project_id.clone(),
                name: plan_mod.name.clone(),
                reason: e.to_string(),
            }),
        }

        if let Some(plan_mod) = pending.next() {
            inflight.push(support_for(client, cache, plan_mod, curseforge_key));
        }
    }

    if curseforge_key.is_none()
        && mods
            .iter()
            .any(|m| m.provider.eq_ignore_ascii_case("curseforge"))
    {
        warnings.push(
            "CurseForge is off in this build, so mods from there cannot be checked."
                .into(),
        );
    }
    if matrix.is_empty() {
        warnings.push(
            "Sinytra Connector's version list could not be read, so Fabric mods are not \
             being offered on Forge or NeoForge."
                .into(),
        );
    }

    // Order is otherwise whatever the requests finished in, which would make
    // the same plan rank differently between runs.
    resolved.sort_by_key(|(plan_mod, _)| plan_mod.key());

    Ok(Resolution {
        targets: rank(&resolved, ignore_version, matrix),
        unresolved,
        warnings,
    })
}

async fn support_for(
    client: &reqwest::Client,
    cache: &SupportCache,
    plan_mod: PlanMod,
    curseforge_key: Option<&str>,
) -> (PlanMod, Result<Support>) {
    let result = cache
        .support_of(
            client,
            &plan_mod.provider,
            &plan_mod.project_id,
            plan_mod.version.as_ref().map(|v| v.id.as_str()),
            curseforge_key,
        )
        .await;
    (plan_mod, result)
}

/// Caches each project's support table for the session.
///
/// Resolving re-reads every mod in the plan, and adding one mod re-resolves the
/// lot — without this, a 40-mod plan would spend 40 requests to answer a
/// question that changed for one of them.
pub struct SupportCache {
    inner: RwLock<HashMap<SupportKey, (Instant, Support)>>,
}

/// A provider, a project, and one version of it where only that one counts.
type SupportKey = (String, String, Option<String>);

/// Long enough that editing a plan is instant, short enough that a mod
/// publishing a new build shows up within one sitting.
const TTL: Duration = Duration::from_secs(900);

impl SupportCache {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(HashMap::new()),
        }
    }

    /// One project's support table, from this session or from the provider.
    ///
    /// Public because two callers want one project's table rather than a
    /// plan's: the ranking here, and installing in
    /// [`crate::instance::retarget`], which walks the same [`ladder`] the
    /// ranking read. They go through the same cache deliberately — a target
    /// ranked on one file list and then installed from another is a screen
    /// that promised what the install did not do.
    pub async fn support(
        &self,
        client: &reqwest::Client,
        provider: &str,
        project_id: &str,
        curseforge_key: Option<&str>,
    ) -> Result<Support> {
        self.support_of(client, provider, project_id, None, curseforge_key)
            .await
    }

    /// The same, or what one version of it supports: a mod with a version
    /// picked runs where that file does and nowhere else.
    async fn support_of(
        &self,
        client: &reqwest::Client,
        provider: &str,
        project_id: &str,
        version_id: Option<&str>,
        curseforge_key: Option<&str>,
    ) -> Result<Support> {
        let key = (
            provider.to_ascii_lowercase(),
            project_id.to_string(),
            version_id.map(str::to_string),
        );
        if let Some(hit) = self.get(&key).await {
            return Ok(hit);
        }
        let parsed = Provider::parse(provider)
            .ok_or_else(|| crate::error::Error::msg("unknown provider"))?;
        let support = match version_id {
            Some(id) => Support::from_versions(&[providers::version(
                client,
                parsed,
                project_id,
                id,
                curseforge_key,
            )
            .await?]),
            // Everything the project has ever shipped, not a recent page of it:
            // what a plan can target is defined by the whole history.
            None => Support::from_pairs(
                providers::support_pairs(client, parsed, project_id, curseforge_key).await?,
            ),
        };
        self.put(key, support.clone()).await;
        Ok(support)
    }

    /// Put one project's table in by hand, so a test can ask what would be
    /// done with it without a provider to ask.
    #[cfg(test)]
    pub(crate) async fn seed(&self, provider: &str, project_id: &str, support: Support) {
        self.put(
            (provider.to_ascii_lowercase(), project_id.to_string(), None),
            support,
        )
        .await;
    }

    async fn get(&self, key: &SupportKey) -> Option<Support> {
        let map = self.inner.read().await;
        let (at, support) = map.get(key)?;
        (at.elapsed() < TTL).then(|| support.clone())
    }

    async fn put(&self, key: SupportKey, support: Support) {
        self.inner
            .write()
            .await
            .insert(key, (Instant::now(), support));
    }
}

impl Default for SupportCache {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connector::SupportPair;

    fn support(pairs: &[(&str, &str)]) -> Support {
        Support {
            pairs: pairs
                .iter()
                .map(|(l, g)| (l.to_string(), g.to_string()))
                .collect(),
        }
    }

    fn plan_mod(name: &str) -> PlanMod {
        PlanMod {
            provider: "modrinth".into(),
            project_id: name.into(),
            name: name.into(),
            slug: None,
            icon_url: None,
            version: None,
        }
    }

    fn entry(name: &str, pairs: &[(&str, &str)]) -> (PlanMod, Support) {
        (plan_mod(name), support(pairs))
    }

    /// Nobody's box is ticked — what a saved plan always passes, and what
    /// every target in every other test here is ranked with.
    fn none() -> HashSet<(String, String)> {
        HashSet::new()
    }

    /// The boxes these mods' own rows have ticked, keyed the way
    /// [`PlanMod::key`] keys them.
    fn ignoring(names: &[&str]) -> HashSet<(String, String)> {
        names.iter().map(|n| plan_mod(n).key()).collect()
    }

    /// Connector covering NeoForge on 1.21.1 only, like the real matrix.
    fn matrix() -> SupportMatrix {
        SupportMatrix::from_pairs(vec![SupportPair {
            loader: "neoforge".into(),
            game_version: "1.21.1".into(),
        }])
    }

    fn empty_matrix() -> SupportMatrix {
        SupportMatrix::from_pairs(Vec::new())
    }

    #[test]
    fn reads_release_versions_and_ignores_snapshots() {
        assert!(is_release("1.21"));
        assert!(is_release("1.21.1"));
        assert!(!is_release("24w14a"));
        assert!(!is_release("1.21-pre2"));
        assert!(!is_release("1"));
        assert!(!is_release("1.21.1.1"));
    }

    #[test]
    fn groups_patch_versions_into_one_family() {
        assert_eq!(family("1.21.1"), "1.21");
        assert_eq!(family("1.21.10"), "1.21");
        assert_eq!(family("1.21"), "1.21");
        assert_ne!(family("1.20.1"), family("1.21.1"));
    }

    #[test]
    fn prefers_fabric_when_both_loaders_work() {
        let mods = vec![
            entry("a", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
            entry("b", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
        ];
        let best = &rank(&mods, &none(), &matrix())[0];
        assert_eq!(best.loader, "fabric");
        assert_eq!(best.game_version, "1.21.1");
        assert_eq!(best.missing, 0);
        assert_eq!(best.cost, 0);
    }

    #[test]
    fn covering_every_mod_beats_the_preferred_loader() {
        // Fabric would drop `b` entirely; NeoForge runs the lot.
        let mods = vec![
            entry("a", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
            entry("b", &[("neoforge", "1.21.1")]),
        ];
        let best = &rank(&mods, &none(), &empty_matrix())[0];
        assert_eq!(best.loader, "neoforge");
        assert_eq!(best.missing, 0);
    }

    #[test]
    fn a_clean_neoforge_beats_a_compromised_fabric() {
        // Both cover everything, but Fabric only by reaching across the family.
        let mods = vec![
            entry("a", &[("fabric", "1.21.3"), ("neoforge", "1.21.1")]),
            entry("b", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
        ];
        let best = &rank(&mods, &none(), &empty_matrix())[0];
        assert_eq!(best.loader, "neoforge");
        assert_eq!(best.cost, 0);
    }

    #[test]
    fn connector_carries_a_fabric_only_mod_onto_neoforge() {
        let mods = vec![
            entry("native", &[("neoforge", "1.21.1")]),
            entry("fabric-only", &[("fabric", "1.21.1")]),
        ];
        let targets = rank(&mods, &none(), &matrix());
        let neoforge = targets
            .iter()
            .find(|t| t.loader == "neoforge" && t.game_version == "1.21.1")
            .expect("a NeoForge target");
        assert_eq!(neoforge.missing, 0);
        assert_eq!(neoforge.connector, 1);
        assert_eq!(neoforge.cost, Fit::Connector.cost("neoforge"));
    }

    #[test]
    fn connector_is_not_offered_where_it_has_no_build() {
        // Same shape as above, but Connector covers nothing at 1.20.1.
        let mods = vec![
            entry("native", &[("neoforge", "1.20.1")]),
            entry("fabric-only", &[("fabric", "1.20.1")]),
        ];
        let targets = rank(&mods, &none(), &matrix());
        let neoforge = targets
            .iter()
            .find(|t| t.loader == "neoforge" && t.game_version == "1.20.1")
            .expect("a NeoForge target");
        assert_eq!(neoforge.missing, 1);
        assert_eq!(neoforge.connector, 0);
    }

    #[test]
    fn a_native_build_is_used_rather_than_connector() {
        // The mod ships both; Connector is a last resort, not a coin toss.
        let mods = vec![entry("both", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")])];
        let targets = rank(&mods, &none(), &matrix());
        let neoforge = targets
            .iter()
            .find(|t| t.loader == "neoforge")
            .expect("a NeoForge target");
        assert_eq!(neoforge.fits[0].fit, Fit::Native);
        assert_eq!(neoforge.connector, 0);
    }

    #[test]
    fn reaching_across_versions_costs_more_on_the_forge_side() {
        assert!(Fit::NearVersion.cost("neoforge") > Fit::NearVersion.cost("fabric"));
        assert!(Fit::NearVersion.cost("forge") > Fit::NearVersion.cost("quilt"));
        // Stacking both compromises is dearer than either alone.
        assert!(Fit::ConnectorNear.cost("neoforge") > Fit::Connector.cost("neoforge"));
        assert!(Fit::ConnectorNear.cost("neoforge") > Fit::NearVersion.cost("neoforge"));
    }

    #[test]
    fn a_near_version_names_the_build_it_would_use() {
        let mods = vec![entry("a", &[("fabric", "1.21.3"), ("fabric", "1.21.4")])];
        let targets = rank(&mods, &none(), &empty_matrix());
        let at_3 = targets
            .iter()
            .find(|t| t.game_version == "1.21.3")
            .expect("a 1.21.3 target");
        // Its own build is used where it exists.
        assert_eq!(at_3.fits[0].fit, Fit::Native);

        let at_4 = targets
            .iter()
            .find(|t| t.game_version == "1.21.4")
            .expect("a 1.21.4 target");
        assert_eq!(at_4.fits[0].fit, Fit::Native);
    }

    /// Which version one file "is for", when it lists several.
    ///
    /// Read twice over by the version override: it is what a re-target report
    /// says a carried mod was built for, and the version that mod's own
    /// dependencies are resolved against. Both have to be a release — a
    /// dependency walk at `24w14a` finds nothing, and a report naming a
    /// snapshot tells somebody their mod is built for a version they have
    /// never heard of.
    #[test]
    fn the_version_a_file_is_for_is_its_newest_release() {
        let of = |vs: &[&str]| {
            let owned: Vec<String> = vs.iter().map(|s| s.to_string()).collect();
            newest_game_version(&owned).cloned()
        };

        assert_eq!(of(&["1.21.1", "1.21", "1.21.4"]), Some("1.21.4".into()));
        // Numeric, not alphabetical: `1.21.10` is newer than `1.21.9`.
        assert_eq!(of(&["1.21.9", "1.21.10"]), Some("1.21.10".into()));
        assert_eq!(of(&["1.21.4", "24w14a", "1.21.5-pre1"]), Some("1.21.4".into()));
        // Nothing to claim rather than a snapshot claimed as a release.
        assert_eq!(of(&["24w14a"]), None);
        assert_eq!(of(&[]), None);
    }

    #[test]
    fn a_neighbouring_patch_is_reached_for_but_a_different_family_is_not() {
        let mods = vec![
            entry("anchor", &[("fabric", "1.21.1")]),
            entry("late", &[("fabric", "1.21.4"), ("fabric", "1.20.1")]),
        ];
        let targets = rank(&mods, &none(), &empty_matrix());
        let at_1211 = targets
            .iter()
            .find(|t| t.loader == "fabric" && t.game_version == "1.21.1")
            .expect("a 1.21.1 target");
        let late = &at_1211.fits[1];
        assert_eq!(late.fit, Fit::NearVersion);
        // 1.21.4 is in the family; 1.20.1 is not, so it is never the answer.
        assert_eq!(late.via_version.as_deref(), Some("1.21.4"));
    }

    #[test]
    fn a_mod_that_fits_nowhere_here_says_where_it_does_fit() {
        let mods = vec![
            entry("modern", &[("fabric", "1.21.1")]),
            entry("ancient", &[("forge", "1.12.2")]),
        ];
        let best = &rank(&mods, &none(), &empty_matrix())[0];
        assert_eq!(best.missing, 1);
        let stranded = best
            .fits
            .iter()
            .find(|f| f.name == "ancient")
            .expect("the stranded mod");
        assert_eq!(stranded.fit, Fit::Missing);
        assert_eq!(stranded.elsewhere, vec!["Forge 1.12.2"]);
    }

    #[test]
    fn a_stranded_mod_names_every_loader_it_supports() {
        // Shaped like JEI: many Forge versions, fewer elsewhere. Reporting the
        // best three overall used to list three Fabric builds and hide Forge
        // entirely, which is how a mod that runs almost everywhere came to read
        // as Fabric-only.
        let mods = vec![
            entry("anchor", &[("fabric", "1.20.4")]),
            entry(
                "jei",
                &[
                    ("forge", "1.12.2"),
                    ("forge", "1.20.1"),
                    ("forge", "1.21.1"),
                    ("neoforge", "1.21.1"),
                    ("fabric", "26.1.2"),
                    ("fabric", "26.2"),
                ],
            ),
        ];
        let targets = rank(&mods, &none(), &empty_matrix());
        let at = targets
            .iter()
            .find(|t| t.loader == "fabric" && t.game_version == "1.20.4")
            .expect("a 1.20.4 Fabric target");
        let stranded = at
            .fits
            .iter()
            .find(|f| f.name == "jei")
            .expect("the stranded mod");

        assert_eq!(stranded.fit, Fit::Missing);
        // Every loader present, newest version of each, preference order.
        assert_eq!(
            stranded.elsewhere,
            vec!["Fabric 26.2", "NeoForge 1.21.1", "Forge 1.21.1"]
        );
    }

    #[test]
    fn a_stranded_mod_points_at_the_targets_own_version_where_it_has_one() {
        // Forge has both 1.21.1 and a newer 1.22. The useful answer is the one
        // that changes only the loader, not the loader *and* the version.
        let mods = vec![
            entry("anchor", &[("fabric", "1.21.1")]),
            entry("forge-only", &[("forge", "1.21.1"), ("forge", "1.22")]),
        ];
        let targets = rank(&mods, &none(), &empty_matrix());
        let at = targets
            .iter()
            .find(|t| t.loader == "fabric" && t.game_version == "1.21.1")
            .expect("a 1.21.1 Fabric target");
        let stranded = at
            .fits
            .iter()
            .find(|f| f.name == "forge-only")
            .expect("the stranded mod");

        assert_eq!(stranded.elsewhere, vec!["Forge 1.21.1"]);
    }

    #[test]
    fn quilt_runs_fabric_mods_without_a_compatibility_layer() {
        let mods = vec![
            entry("quilt-only", &[("quilt", "1.21.1")]),
            entry("fabric-only", &[("fabric", "1.21.1")]),
        ];
        let targets = rank(&mods, &none(), &empty_matrix());
        let quilt = targets
            .iter()
            .find(|t| t.loader == "quilt")
            .expect("a Quilt target");
        assert_eq!(quilt.missing, 0);
        assert_eq!(quilt.connector, 0);
        assert_eq!(quilt.cost, 0);
    }

    #[test]
    fn the_newest_version_wins_an_otherwise_exact_tie() {
        let mods = vec![entry(
            "a",
            &[("fabric", "1.21.1"), ("fabric", "1.20.1"), ("fabric", "1.21")],
        )];
        let best = &rank(&mods, &none(), &empty_matrix())[0];
        assert_eq!(best.game_version, "1.21.1");
    }

    /// The list was once cut at six targets, and then at thirty. Popular mods
    /// run on all of Fabric's versions, which rank first, so either cut hid
    /// NeoForge 1.21.1 and Forge 1.20.1 from plans that run on them whole —
    /// and taking a mod off the plan could push out the target already picked,
    /// which put the choice back to the best one without saying so.
    ///
    /// Asked of [`resolve`] rather than [`rank`], since it is what a screen
    /// gets, and of a plan both before and after the mod in its way is gone.
    #[tokio::test]
    async fn every_target_is_offered_however_many_there_are() {
        let everywhere: Vec<(&str, String)> = ["fabric", "neoforge", "forge"]
            .into_iter()
            .flat_map(|loader| (0..40).map(move |n| (loader, format!("1.{n}"))))
            .collect();
        let everywhere: Vec<(&str, &str)> =
            everywhere.iter().map(|(l, g)| (*l, g.as_str())).collect();
        let cache = SupportCache::new();
        cache.seed("modrinth", "popular", support(&everywhere)).await;
        cache
            .seed("modrinth", "limiting", support(&[("forge", "1.20")]))
            .await;

        for names in [vec!["popular", "limiting"], vec!["popular"]] {
            let mods: Vec<PlanMod> = names.iter().map(|name| plan_mod(name)).collect();
            let found = resolve(
                &reqwest::Client::new(),
                &mods,
                &none(),
                &empty_matrix(),
                &cache,
                None,
                &Progress::silent("test"),
            )
            .await
            .unwrap();

            let mut offered: Vec<(&str, &str)> = found
                .targets
                .iter()
                .map(|t| (t.loader.as_str(), t.game_version.as_str()))
                .collect();
            offered.sort_unstable();
            let mut published = everywhere.clone();
            published.sort_unstable();
            assert_eq!(offered, published, "a plan of {names:?}");
        }
    }

    /// A picked version is the file that will be installed, so a target only
    /// some other version of the mod runs on is one this mod is missing from.
    #[tokio::test]
    async fn a_picked_version_runs_only_where_that_version_does() {
        let cache = SupportCache::new();
        let all = support(&[("neoforge", "1.21.1"), ("forge", "1.20.1")]);
        cache.seed("modrinth", "create", all.clone()).await;
        cache.seed("modrinth", "other", all).await;
        cache
            .put(
                ("modrinth".into(), "create".into(), Some("old".into())),
                support(&[("forge", "1.20.1")]),
            )
            .await;
        let mut create = plan_mod("create");
        create.version = Some(crate::plan::PlanVersion {
            id: "old".into(),
            number: "0.5.1".into(),
        });

        let found = resolve(
            &reqwest::Client::new(),
            &[create, plan_mod("other")],
            &none(),
            &empty_matrix(),
            &cache,
            None,
            &Progress::silent("test"),
        )
        .await
        .unwrap();
        let missing: Vec<(&str, usize)> = found
            .targets
            .iter()
            .map(|t| (t.loader.as_str(), t.missing))
            .collect();
        assert_eq!(missing, [("forge", 0), ("neoforge", 1)]);
    }

    #[test]
    fn ranking_is_stable_for_the_same_input() {
        let mods = vec![
            entry("a", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
            entry("b", &[("fabric", "1.21.1")]),
        ];
        let first = rank(&mods, &none(), &matrix());
        let second = rank(&mods, &none(), &matrix());
        let shape = |t: &[Target]| -> Vec<(String, String)> {
            t.iter()
                .map(|t| (t.loader.clone(), t.game_version.clone()))
                .collect()
        };
        assert_eq!(shape(&first), shape(&second));
    }

    #[test]
    fn a_blocked_file_supports_nothing() {
        let mut version = crate::providers::Version {
            provider: Provider::Modrinth,
            id: "v".into(),
            project_id: "p".into(),
            name: "v".into(),
            version_number: "1".into(),
            game_versions: vec!["1.21.1".into()],
            loaders: vec!["fabric".into()],
            release_type: "release".into(),
            published: None,
            downloads: 0,
            files: vec![crate::providers::VersionFile {
                url: "https://example.invalid/a.jar".into(),
                filename: "a.jar".into(),
                sha1: None,
                sha512: None,
                size: None,
                primary: true,
            }],
            dependencies: vec![],
            blocked_reason: None,
            blocked_sha1: None,
        };
        assert!(!Support::from_versions(&[version.clone()]).is_empty());

        version.blocked_reason = Some("author opted out".into());
        assert!(Support::from_versions(&[version]).is_empty());
    }

    #[test]
    fn an_empty_plan_has_no_targets() {
        assert!(rank(&[], &none(), &matrix()).is_empty());
    }

    /// The verdict a screen shows is the first thing an install tries, because
    /// they are the same list read to different depths. Anything else is a
    /// preview that ranked a target on a fit the install never asked for.
    ///
    /// Read what this does and does not prove. [`classify`] *is*
    /// `ladder(..).next()`, so while it stays written that way this cannot
    /// fail, and it is no evidence that either one is right — the cost order
    /// is pinned by `the_ladder_climbs_in_the_order_the_cost_model_ranks` and
    /// the fits themselves by their own tests. What it catches is the day
    /// somebody gives `classify` a body of its own, which is how the preview
    /// and the install came apart the first time: a screen promised a target
    /// worked and the install turned off the mods it had promised for. That is
    /// the whole job, and it is worth a test that can only fail on a refactor.
    #[test]
    fn the_verdict_is_the_first_rung_of_the_ladder() {
        let cases = [
            vec![("neoforge", "1.21.1")],
            vec![("fabric", "1.21.1")],
            vec![("fabric", "1.21.3")],
            vec![("fabric", "1.21.3"), ("neoforge", "1.21.4")],
            vec![("forge", "1.12.2")],
            vec![],
        ];
        for pairs in cases {
            let support = support(&pairs);
            for loader in LOADER_ORDER {
                let rungs = ladder(&support, loader, "1.21.1", &matrix());
                let first = rungs.first().cloned().unwrap_or((Fit::Missing, None));
                assert_eq!(
                    classify(&support, loader, "1.21.1", &matrix()),
                    first,
                    "{loader} on {pairs:?}",
                );
            }
        }
    }

    /// The ladder is in the cost model's own order, and every rung on it is a
    /// fit the installer knows how to ask for.
    #[test]
    fn the_ladder_climbs_in_the_order_the_cost_model_ranks() {
        // A mod with a Fabric build for the target and another for a later
        // patch, on a NeoForge target Connector covers: Connector on the
        // target's own version comes before a NeoForge build from next door,
        // which comes before both compromises at once.
        let support = support(&[
            ("fabric", "1.21.1"),
            ("fabric", "1.21.3"),
            ("neoforge", "1.21.4"),
        ]);
        let rungs = ladder(&support, "neoforge", "1.21.1", &matrix());
        assert_eq!(
            rungs,
            vec![
                (Fit::Connector, None),
                (Fit::NearVersion, Some("1.21.4".into())),
                (Fit::ConnectorNear, Some("1.21.3".into())),
            ]
        );
        // Which is the cost model's order, not a hand-kept one.
        let costs: Vec<u32> = rungs.iter().map(|(f, _)| f.cost("neoforge")).collect();
        assert!(costs.windows(2).all(|w| w[0] <= w[1]), "{costs:?}");
    }

    /// A mod whose only build is for a neighbouring patch has somewhere to go,
    /// and the version to ask for is on the rung. This is the half an install
    /// used to drop on the floor.
    #[test]
    fn a_neighbouring_patch_is_a_rung_and_not_a_dead_end() {
        let support = support(&[("fabric", "1.21.3")]);
        assert_eq!(
            ladder(&support, "fabric", "1.21.1", &empty_matrix()),
            vec![(Fit::NearVersion, Some("1.21.3".into()))]
        );
        // Another family is not a neighbour, so there is genuinely nothing.
        assert!(ladder(&support, "fabric", "1.20.1", &empty_matrix()).is_empty());
    }

    /// Every target, as a row that can be compared between two rankings:
    /// where it sits, and the three counts that have to add up.
    fn shape(targets: &[Target]) -> Vec<(String, String, usize, usize, usize, u32)> {
        targets
            .iter()
            .map(|t| {
                (
                    t.loader.clone(),
                    t.game_version.clone(),
                    t.missing,
                    t.carried,
                    t.blocked,
                    t.cost,
                )
            })
            .collect()
    }

    /// The whole ranking, written out, with nobody's box ticked. The order is
    /// the product here and the rest of this file tests it a key at a time;
    /// this is the one that would notice a target appearing, disappearing or
    /// changing places for any reason at all — including the override below,
    /// whose entire discipline is that it must not do that.
    #[test]
    fn with_no_boxes_ticked_the_ranking_is_exactly_this() {
        let mods = vec![
            entry(
                "anchor",
                &[("fabric", "1.21.1"), ("fabric", "1.21.3"), ("neoforge", "1.21.1")],
            ),
            entry(
                "old",
                &[("fabric", "1.21.1"), ("fabric", "1.21.3"), ("fabric", "1.20.1")],
            ),
        ];
        assert_eq!(
            shape(&rank(&mods, &none(), &empty_matrix())),
            vec![
                // Two targets cover both mods, so the newer leads.
                ("fabric".into(), "1.21.3".into(), 0, 0, 0, 0),
                ("fabric".into(), "1.21.1".into(), 0, 0, 0, 0),
                // Then the two that drop one each, Fabric before NeoForge.
                ("fabric".into(), "1.20.1".into(), 1, 0, 1, 0),
                ("neoforge".into(), "1.21.1".into(), 1, 0, 1, 0),
            ],
        );
    }

    /// A mod the target has nothing for, whose own box is ticked, is reported
    /// as carried rather than as a blocker — because that is what applying
    /// will do with it. It stays in `missing` all the same, and the ranking
    /// does not move: which targets are offered and in what order is read off
    /// what the providers publish, never off a box somebody ticked.
    #[test]
    fn a_ticked_box_carries_a_mod_the_target_has_nothing_for() {
        let mods = vec![
            entry("anchor", &[("fabric", "1.21.1"), ("fabric", "1.20.1")]),
            entry("old", &[("fabric", "1.20.1")]),
        ];
        let unflagged = rank(&mods, &none(), &empty_matrix());
        let flagged = rank(&mods, &ignoring(&["old"]), &empty_matrix());

        let at = |targets: &[Target]| -> Target {
            targets
                .iter()
                .find(|t| t.loader == "fabric" && t.game_version == "1.21.1")
                .expect("a 1.21.1 Fabric target")
                .clone()
        };

        // Nothing it publishes runs at 1.21.1 — 1.20.1 is another family — so
        // the honest question still has no answer and the count still says so.
        assert_eq!(at(&flagged).missing, 1);
        assert_eq!(at(&flagged).carried, 1);
        assert_eq!(at(&flagged).blocked, 0);
        // The same mod, with nobody's box ticked, is simply blocked.
        assert_eq!(at(&unflagged).carried, 0);
        assert_eq!(at(&unflagged).blocked, 1);

        let carried = at(&flagged)
            .fits
            .into_iter()
            .find(|f| f.name == "old")
            .expect("the carried mod");
        assert_eq!(carried.fit, Fit::Missing, "the box is not a fit");
        assert!(carried.carried);
        // Where it does exist is still true of a carried mod, and the only
        // other thing the screen can say about one.
        assert_eq!(carried.elsewhere, vec!["Fabric 1.20.1"]);

        // And every target is where it was, at the cost it was, with the same
        // `missing`. Only the split of that count moved.
        let places = |t: &[Target]| -> Vec<(String, String, usize, u32)> {
            shape(t)
                .into_iter()
                .map(|(l, g, missing, _, _, cost)| (l, g, missing, cost))
                .collect()
        };
        assert_eq!(places(&flagged), places(&unflagged));
    }

    /// The box drops the Minecraft version from the question and never the
    /// loader. A Fabric-only mod on a NeoForge target is blocked whatever its
    /// row says, because the carry asks for a NeoForge build and its author
    /// has published none — so the screen says it will be turned off, which is
    /// what the re-target will do.
    #[test]
    fn a_ticked_box_cannot_carry_a_mod_onto_a_loader_it_was_never_built_for() {
        let mods = vec![
            entry("anchor", &[("neoforge", "1.21.1")]),
            entry("fabric-only", &[("fabric", "1.21.1")]),
        ];
        // Without Connector in the picture, or the Fabric mod would have a
        // rung at this very pair and never reach the question.
        let targets = rank(&mods, &ignoring(&["fabric-only"]), &empty_matrix());
        let neoforge = targets
            .iter()
            .find(|t| t.loader == "neoforge" && t.game_version == "1.21.1")
            .expect("a NeoForge target");

        assert_eq!(neoforge.missing, 1);
        assert_eq!(neoforge.carried, 0);
        assert_eq!(neoforge.blocked, 1);
        let stranded = neoforge
            .fits
            .iter()
            .find(|f| f.name == "fabric-only")
            .expect("the stranded mod");
        assert!(
            !stranded.carried,
            "the screen promised a carry the install cannot make",
        );

        // Quilt is the case that proves the list is read and not invented: it
        // loads Fabric mods, so a carry onto Quilt does find something.
        let quilt = vec![
            entry("anchor", &[("quilt", "1.21.1")]),
            entry("fabric-only", &[("fabric", "1.20.1")]),
        ];
        let targets = rank(&quilt, &ignoring(&["fabric-only"]), &empty_matrix());
        let at = targets
            .iter()
            .find(|t| t.loader == "quilt" && t.game_version == "1.21.1")
            .expect("a Quilt target");
        assert_eq!(at.carried, 1);
        assert_eq!(at.blocked, 0);
    }

    /// `missing == carried + blocked`, at every target. The frontend reads
    /// `blocked` as the number somebody is being asked to accept and never
    /// subtracts one count from another to get it, which is only safe while
    /// this holds.
    #[test]
    fn every_missing_mod_is_either_carried_or_blocked() {
        let mods = vec![
            entry("native", &[("fabric", "1.21.1"), ("neoforge", "1.21.1")]),
            // Ticked, and published for both loaders at another version.
            entry("carried", &[("fabric", "1.20.1"), ("neoforge", "1.20.1")]),
            // Ticked, and Fabric-only, so it cannot be carried onto NeoForge.
            entry("fabric-only", &[("fabric", "1.20.1")]),
            // Not ticked at all.
            entry("stranded", &[("forge", "1.12.2")]),
        ];
        let ticked = ignoring(&["carried", "fabric-only"]);

        for set in [none(), ticked] {
            let targets = rank(&mods, &set, &matrix());
            assert!(!targets.is_empty());
            for target in targets {
                assert_eq!(
                    target.missing,
                    target.carried + target.blocked,
                    "{} {}: {} missing, {} carried, {} blocked",
                    target.loader,
                    target.game_version,
                    target.missing,
                    target.carried,
                    target.blocked,
                );
                // And the per-mod flag agrees with the count that summarises it.
                assert_eq!(
                    target.fits.iter().filter(|f| f.carried).count(),
                    target.carried,
                );
                assert!(
                    target.fits.iter().all(|f| !f.carried || f.fit == Fit::Missing),
                    "a mod with somewhere to go was reported as carried",
                );
            }
        }
    }

    /// A ticked box never makes a mod look worse off than it is. The override
    /// is asked only after the honest question has no answer — everywhere it
    /// is read — so a mod with a real build here is native, and nothing on the
    /// screen says otherwise about it.
    #[test]
    fn a_ticked_box_does_nothing_to_a_mod_that_has_a_build_here() {
        let mods = vec![entry("flagged", &[("fabric", "1.21.1")])];
        let targets = rank(&mods, &ignoring(&["flagged"]), &empty_matrix());
        let at = &targets[0];

        assert_eq!(at.game_version, "1.21.1");
        assert_eq!(at.fits[0].fit, Fit::Native);
        assert!(!at.fits[0].carried);
        assert_eq!((at.missing, at.carried, at.blocked), (0, 0, 0));
        assert_eq!(at.native, 1);
        assert_eq!(at.cost, 0);
    }
}
