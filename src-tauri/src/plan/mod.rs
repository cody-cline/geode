//! Versionless modpack plans.
//!
//! A plan is a list of mods with no Minecraft version and no loader attached.
//! That is the whole point: you collect what you want to play with first, and
//! the launcher works out afterwards which loader and game version can actually
//! run all of it. [`resolve`] is where that answer comes from.
//!
//! Plans live outside `instances/` because they are not instances — nothing is
//! downloaded, nothing is installed, and the same plan can be built more than
//! once at different versions.

pub mod build;
pub mod pack;
pub mod prefer;
pub mod resolve;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

/// One mod in a plan: an identity, and enough to draw a row for it.
///
/// Carries no version unless somebody picked one. A plan that pinned them by
/// itself would be an instance with extra steps, and would go stale the moment
/// either the mod or the plan's target moved.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanMod {
    /// `modrinth` or `curseforge`.
    pub provider: String,
    pub project_id: String,
    pub name: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// The one version of it to use, where somebody picked one. It is then the
    /// only file the targets are ranked by and the one a build installs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<PlanVersion>,
}

/// A version picked for a mod: what to ask its provider for, and what to call
/// it on screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanVersion {
    pub id: String,
    pub number: String,
}

impl PlanMod {
    /// Identity for de-duplication. The same project added twice — from a
    /// search and again from a pack — is one mod.
    pub fn key(&self) -> (String, String) {
        (self.provider.to_ascii_lowercase(), self.project_id.clone())
    }

    pub fn from_project(project: &crate::providers::Project) -> Self {
        Self {
            provider: project.provider.as_str().to_string(),
            project_id: project.id.clone(),
            name: project.name.clone(),
            slug: Some(project.slug.clone()),
            icon_url: project.icon_url.clone(),
            version: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub mods: Vec<PlanMod>,
}

impl Plan {
    pub fn new(name: String) -> Self {
        let now = chrono::Utc::now().timestamp();
        Self {
            id: crate::instance::slugify(&name),
            name,
            notes: String::new(),
            created_at: now,
            updated_at: now,
            mods: Vec::new(),
        }
    }

    /// Drop repeats, keeping the first occurrence so the order the user built
    /// the list in survives.
    pub fn dedupe(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.mods.retain(|m| seen.insert(m.key()));
    }

    /// The id of the version picked for one of its mods.
    pub fn picked(&self, provider: &str, project_id: &str) -> Option<&str> {
        self.mods
            .iter()
            .find(|m| m.provider.eq_ignore_ascii_case(provider) && m.project_id == project_id)
            .and_then(|m| m.version.as_ref())
            .map(|v| v.id.as_str())
    }

    pub async fn save(&self, paths: &Paths) -> Result<()> {
        // The whole plan comes from the webview, its id included, and
        // `paths.plan` joins that id straight onto `plans/` — so an id holding
        // `..` writes a file outside `GEODE_HOME` as the user. [`delete`]
        // below has refused exactly that from the start; the write side did
        // not. See [`crate::instance::one_name`].
        crate::instance::one_name(&self.id)?;
        let dir = paths.plans();
        tokio::fs::create_dir_all(&dir).await?;
        crate::server::write_atomic(&paths.plan(&self.id), &serde_json::to_vec_pretty(self)?).await
    }
}

pub async fn load(paths: &Paths, id: &str) -> Result<Plan> {
    let bytes = tokio::fs::read(paths.plan(id))
        .await
        .map_err(|_| Error::msg(format!("plan '{id}' was not found")))?;
    serde_json::from_slice(&bytes).map_err(|e| Error::json("plan file", e))
}

pub async fn list(paths: &Paths) -> Result<Vec<Plan>> {
    let mut out = Vec::new();
    let mut entries = match tokio::fs::read_dir(paths.plans()).await {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };

    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name().to_string_lossy().to_string();
        let Some(id) = name.strip_suffix(".json") else {
            continue;
        };
        // A file we cannot read is skipped rather than failing the listing.
        if let Ok(plan) = load(paths, id).await {
            out.push(plan);
        }
    }

    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

pub async fn create(paths: &Paths, name: String) -> Result<Plan> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(Error::msg("give the plan a name"));
    }

    let mut plan = Plan::new(name);
    plan.id = unique_id(paths, &plan.id).await;
    plan.save(paths).await?;
    Ok(plan)
}

/// Append a numeric suffix until the id is free on disk.
async fn unique_id(paths: &Paths, base: &str) -> String {
    let mut candidate = base.to_string();
    let mut n = 2;
    while tokio::fs::metadata(paths.plan(&candidate)).await.is_ok() {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    candidate
}

pub async fn save(paths: &Paths, mut plan: Plan) -> Result<Plan> {
    plan.name = plan.name.trim().to_string();
    if plan.name.is_empty() {
        return Err(Error::msg("the plan needs a name"));
    }
    plan.dedupe();
    plan.updated_at = chrono::Utc::now().timestamp();
    plan.save(paths).await?;
    Ok(plan)
}

pub async fn delete(paths: &Paths, id: &str) -> Result<()> {
    let path = paths.plan(id);
    // Guard against an id that would reach outside the plans directory.
    if path.parent() != Some(paths.plans().as_path()) {
        return Err(Error::msg("refusing to delete an unexpected path"));
    }
    tokio::fs::remove_file(&path)
        .await
        .map_err(|_| Error::msg(format!("plan '{id}' was not found")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan_mod(provider: &str, id: &str) -> PlanMod {
        PlanMod {
            provider: provider.into(),
            project_id: id.into(),
            name: id.into(),
            slug: None,
            icon_url: None,
            version: None,
        }
    }

    /// Plans saved before a version could be picked have no such field, and
    /// one with nothing picked is still written without it.
    #[tokio::test]
    async fn a_picked_version_is_kept_and_an_older_plan_still_reads() {
        let old = r#"{"provider":"modrinth","projectId":"AAA","name":"A"}"#;
        let mut one: PlanMod = serde_json::from_str(old).unwrap();
        assert_eq!(one.version, None);
        assert!(!serde_json::to_string(&one).unwrap().contains("version"));

        let scratch = crate::paths::Scratch::new("plan-picked-version");
        one.version = Some(PlanVersion {
            id: "v1".into(),
            number: "1.0".into(),
        });
        let mut plan = Plan::new("Test".into());
        plan.mods = vec![one, plan_mod("modrinth", "BBB")];
        let plan = save(&scratch.paths, plan).await.unwrap();
        let plan = load(&scratch.paths, &plan.id).await.unwrap();
        assert_eq!(plan.picked("Modrinth", "AAA"), Some("v1"));
        assert_eq!(plan.picked("modrinth", "BBB"), None);
    }

    #[test]
    fn the_same_project_twice_is_one_mod() {
        let mut plan = Plan::new("Test".into());
        plan.mods = vec![
            plan_mod("modrinth", "AAA"),
            plan_mod("modrinth", "BBB"),
            plan_mod("modrinth", "AAA"),
        ];
        plan.dedupe();
        assert_eq!(plan.mods.len(), 2);
        // The first occurrence survives, so the list keeps its order.
        assert_eq!(plan.mods[0].project_id, "AAA");
        assert_eq!(plan.mods[1].project_id, "BBB");
    }

    #[test]
    fn the_same_id_on_two_platforms_is_two_mods() {
        let mut plan = Plan::new("Test".into());
        plan.mods = vec![plan_mod("modrinth", "123"), plan_mod("curseforge", "123")];
        plan.dedupe();
        assert_eq!(plan.mods.len(), 2);
    }

    #[test]
    fn provider_case_does_not_split_a_mod_in_two() {
        assert_eq!(
            plan_mod("Modrinth", "AAA").key(),
            plan_mod("modrinth", "AAA").key()
        );
    }

    /// A plan is saved on every change to it, and one that stops half-way does
    /// not read and so is not listed. A save puts a whole file in the old one's
    /// place, which a second name for the old file can see.
    #[tokio::test]
    async fn a_save_puts_a_whole_file_in_the_old_ones_place() {
        let scratch = crate::paths::Scratch::new("plan-save-whole");
        let paths = scratch.paths.clone();
        let mut plan = create(&paths, "My Pack".into()).await.unwrap();
        let old = paths.root.join("the-old-file");
        std::fs::hard_link(paths.plan(&plan.id), &old).unwrap();

        plan.notes = "changed".into();
        let plan = save(&paths, plan).await.unwrap();
        let old: Plan = serde_json::from_slice(&std::fs::read(old).unwrap()).unwrap();
        assert_eq!(old.notes, "", "the file was written over in place");
        assert_eq!(load(&paths, &plan.id).await.unwrap().notes, "changed");
        // And what it was written to first is not left to be listed as another.
        assert_eq!(std::fs::read_dir(paths.plans()).unwrap().count(), 1);
    }

    /// A whole plan arrives from the webview, its id included, and
    /// `paths.plan` joins that id straight onto `plans/`. [`delete`] has
    /// refused an id that reaches outside from the start; the write beside it
    /// did not, so one holding `..` wrote a file wherever it named — as the
    /// user, over whatever was there.
    #[tokio::test]
    async fn a_plan_cannot_be_saved_outside_the_plans_directory() {
        let scratch = crate::paths::Scratch::new("plan-escape");
        let paths = scratch.paths.clone();
        tokio::fs::create_dir_all(paths.plans()).await.unwrap();
        let elsewhere = paths.root.join("config");
        tokio::fs::write(&elsewhere.with_extension("json"), b"the real config")
            .await
            .unwrap();

        for id in ["../config", "..", "a/b", &paths.root.join("config").to_string_lossy()] {
            let mut plan = Plan::new("Escaped".into());
            plan.id = id.to_string();
            let refused = save(&paths, plan).await.expect_err("an id outside plans/");
            assert!(
                refused.to_string().contains("not a name Geode can keep files under"),
                "{id}: {refused}"
            );
        }

        assert_eq!(
            tokio::fs::read(elsewhere.with_extension("json")).await.unwrap(),
            b"the real config",
            "a plan was written over something outside plans/"
        );
        // And an ordinary plan still saves, under `plans/<id>.json`.
        let kept = save(&paths, Plan::new("My Pack".into())).await.unwrap();
        assert!(paths.plan(&kept.id).exists());
    }
}
