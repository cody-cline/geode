//! What has to happen on each of two computers for both to have the same.
//!
//! Decided from three things: the instance here, the instance there, and what
//! both had when they were last the same ([`Base`]). What differs from that on
//! one side is a change, and goes to the other. Three rules follow from what
//! is at stake:
//!
//! * **A world is one thing.** Its files only make sense together, so one that
//!   was changed on both computers is never put together from both. It is named
//!   in [`Plan::worlds`] and both are kept.
//! * **A change beats a delete**, so what somebody did last week on one computer
//!   does not go because they tidied up on the other.
//! * **Of any other file changed on both, the newer one stays**, and the older
//!   one is put aside rather than written over ([`Change::keep`]). What a server or
//!   a modpack put together goes as one, and of one mod there is one version.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::index::{fits_windows, world_of, Entry, Index, Record, MODS};

/// What both computers had when they were last the same.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Base {
    pub record: Record,
    /// Each file, by the hash both had of it.
    pub files: BTreeMap<String, String>,
}

impl Base {
    /// Whether an instance is just this.
    pub fn is(&self, index: &Index) -> bool {
        let files = index.files.iter().map(|(path, entry)| (path.as_str(), entry.hash.as_str()));
        files.eq(self.files.iter().map(|(path, hash)| (path.as_str(), hash.as_str())))
            && self.record == index.record
    }
}

/// What one computer has to do.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// The files to put in place.
    pub put: BTreeMap<String, Entry>,
    /// And the ones to take away.
    pub delete: BTreeSet<String>,
    /// Those of either whose old version was a change too, and is put aside.
    pub keep: BTreeSet<String>,
    /// What `instance.json` says from now on, when that is not what it says.
    pub record: Option<Record>,
}

impl Change {
    pub fn is_empty(&self) -> bool {
        self.put.is_empty() && self.delete.is_empty() && self.record.is_none()
    }

    fn give(&mut self, path: &str, entry: Option<&Entry>) {
        match entry {
            Some(entry) => drop(self.put.insert(path.to_string(), entry.clone())),
            None => drop(self.delete.insert(path.to_string())),
        }
    }

    /// Whether an instance that was `before` is `now` what this makes of it, and
    /// nothing else happened to it.
    pub fn explains(&self, before: &Index, now: &Index) -> bool {
        let mut files: BTreeMap<&str, &str> =
            before.files.iter().map(|(path, entry)| (path.as_str(), entry.hash.as_str())).collect();
        for path in &self.delete {
            files.remove(path.as_str());
        }
        for (path, entry) in &self.put {
            files.insert(path, &entry.hash);
        }
        let now_files = now.files.iter().map(|(path, entry)| (path.as_str(), entry.hash.as_str()));
        now_files.eq(files) && now.record == *self.record.as_ref().unwrap_or(&before.record)
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub here: Change,
    pub there: Change,
    /// The worlds both computers changed, by their folders. Nothing else in here
    /// is of any use until there are none.
    pub worlds: Vec<String>,
    /// What both have once this is done.
    pub next: Base,
}

/// How the two computers got the instance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Known<'a> {
    /// They were the same once.
    Since(&'a Base),
    /// Each has one, and nobody has compared them yet: both joined the same
    /// server. What the other one has is used, but for worlds. Two sets of mods
    /// put together would hold the old and the new version of the same mod.
    Apart,
}

/// What is to be done so that both are the same.
///
/// `ahead` is how much further the other computer's clock is than this one's,
/// in milliseconds. `windows` is whether either of them is Windows, which can
/// hold neither every name nor two that differ by a capital letter.
pub fn plan(here: &Index, there: &Index, known: Known, ahead: i64, windows: bool) -> Plan {
    let nothing = Base::default();
    let base = match known {
        Known::Since(base) => base,
        Known::Apart => &nothing,
    };
    let paths: BTreeSet<&str> = here
        .files
        .keys()
        .chain(there.files.keys())
        .chain(base.files.keys())
        .map(String::as_str)
        .collect();
    let alone = left_alone(&paths, here, there, windows);
    let newer_here = here.record_at + ahead > there.record_at;
    let mods = match known {
        Known::Since(base) => Mods::of(here, there, base, newer_here),
        Known::Apart => Mods::Each(BTreeMap::new()),
    };

    let mut plan = Plan::default();
    let mut worlds: BTreeMap<&str, Vec<Three>> = BTreeMap::new();
    for path in paths {
        let three = Three {
            path,
            here: here.files.get(path),
            there: there.files.get(path),
            base: base.files.get(path).map(String::as_str),
        };
        if alone.contains(path) {
            if let Some(hash) = three.base {
                plan.next.files.insert(path.to_string(), hash.to_string());
            }
        } else if let Some(world) = world_of(path) {
            worlds.entry(world).or_default().push(three);
        } else if let Some(theirs) = mods.says(path) {
            plan.one_of(three, theirs);
        } else {
            plan.file(three, known, ahead);
        }
    }
    for (world, files) in worlds {
        plan.world(world, files);
    }

    let record = match known {
        Known::Since(base) => record(&here.record, &there.record, &base.record, newer_here, &mods),
        Known::Apart => {
            let mut record = there.record.clone();
            for total in ["playSeconds", "lastPlayed"] {
                let most = number(&here.record, total).max(number(&there.record, total));
                most.map(|most| record.insert(total.into(), most.into()));
            }
            record
        }
    };
    plan.here.record = (record != here.record).then(|| record.clone());
    plan.there.record = (record != there.record).then(|| record.clone());
    plan.next.record = record;
    plan
}

/// What becomes of the mods when they were changed on both.
enum Mods {
    /// They came from a server or a modpack, which are one set each time. Whether
    /// it is the other computer's that stays.
    OneSet { theirs: bool },
    /// Everybody adds their own. Then only two versions of one mod cannot both
    /// stay: these files go, by path, and whether it is this computer that has
    /// each.
    Each(BTreeMap<String, bool>),
}

/// The fields of `instance.json` that say nothing about its mods.
const WORDS: [&str; 7] =
    ["name", "notes", "group", "icon", "banner", "playSeconds", "lastPlayed"];

impl Mods {
    fn of(here: &Index, there: &Index, base: &Base, newer_here: bool) -> Self {
        let mods = |index: &Index| -> BTreeMap<String, String> {
            let all = index.files.iter().filter(|(path, _)| path.starts_with(MODS));
            all.map(|(path, entry)| (path.clone(), entry.hash.clone())).collect()
        };
        let was: BTreeMap<String, String> =
            base.files.clone().into_iter().filter(|(path, _)| path.starts_with(MODS)).collect();
        let (h, t) = (mods(here), mods(there));
        let set = |record: &Record| {
            ["joined", "pack"].iter().any(|field| record.get(*field).is_some_and(|from| !from.is_null()))
        };
        if h != t && h != was && t != was && (set(&here.record) || set(&there.record)) {
            return Self::OneSet { theirs: !newer_here };
        }

        let items = |record: &Record| -> Vec<Value> {
            let items = record.get("content").and_then(Value::as_array).cloned().unwrap_or_default();
            items.into_iter().filter(|item| item["kind"] == "mod").collect()
        };
        let known = items(&base.record);
        let new = |record: &Record| -> Vec<Value> {
            let mut items = items(record);
            items.retain(|item| !known.iter().any(|known| known["fileName"] == item["fileName"]));
            items
        };
        let (ours, theirs) = (new(&here.record), new(&there.record));
        let mut go = BTreeMap::new();
        for our in &ours {
            for their in &theirs {
                // One that came from nowhere has no number of its own.
                let one = our["projectId"].as_str().is_some_and(|id| !id.is_empty())
                    && our["projectId"] == their["projectId"]
                    && our["provider"] == their["provider"];
                if one && our["fileName"] != their["fileName"] {
                    let older = if newer_here { their } else { our };
                    if let Some(name) = older["fileName"].as_str() {
                        go.insert(format!("{MODS}{name}"), !newer_here);
                        // As one is called that somebody turned off.
                        go.insert(format!("{MODS}{name}.disabled"), !newer_here);
                    }
                }
            }
        }
        Self::Each(go)
    }

    /// Whose this file is to be, where that is not decided file by file: the other
    /// computer's, or ours.
    fn says(&self, path: &str) -> Option<bool> {
        match self {
            Self::OneSet { theirs } => path.starts_with(MODS).then_some(*theirs),
            // Gone, which is what the one that has it not says.
            Self::Each(go) => go.get(path).copied(),
        }
    }
}

/// One file, as it is here, there and was on both.
#[derive(Clone, Copy)]
struct Three<'a> {
    path: &'a str,
    here: Option<&'a Entry>,
    there: Option<&'a Entry>,
    base: Option<&'a str>,
}

fn hash(entry: Option<&Entry>) -> Option<&str> {
    entry.map(|entry| entry.hash.as_str())
}

impl<'a> Three<'a> {
    fn same(&self) -> bool {
        hash(self.here) == hash(self.there)
    }

    fn changed_here(&self) -> bool {
        hash(self.here) != self.base
    }

    fn changed_there(&self) -> bool {
        hash(self.there) != self.base
    }
}

impl Plan {
    /// Both have `entry` of this from now on.
    fn settle(&mut self, three: Three, entry: Option<&Entry>) {
        if hash(three.here) != hash(entry) {
            self.here.give(three.path, entry);
        }
        if hash(three.there) != hash(entry) {
            self.there.give(three.path, entry);
        }
        if let Some(entry) = entry {
            self.next.files.insert(three.path.to_string(), entry.hash.clone());
        }
    }

    /// One of the two goes for both, whatever the other changed.
    fn one_of(&mut self, three: Three, theirs: bool) {
        let path = three.path.to_string();
        if theirs && three.changed_here() && three.here.is_some() && !three.same() {
            self.here.keep.insert(path);
        } else if !theirs && three.changed_there() && three.there.is_some() && !three.same() {
            self.there.keep.insert(path);
        }
        self.settle(three, if theirs { three.there } else { three.here });
    }

    fn file(&mut self, three: Three, known: Known, ahead: i64) {
        let path = || three.path.to_string();
        if known == Known::Apart && !three.same() {
            match (three.here, three.there) {
                // A mod only this one has: the server's list is the other's.
                (Some(_), None) if three.path.starts_with(MODS) => {
                    self.here.keep.insert(path());
                    self.settle(three, None);
                }
                (Some(_), None) => self.settle(three, three.here),
                (here, there) => {
                    here.map(|_| self.here.keep.insert(path()));
                    self.settle(three, there);
                }
            }
            return;
        }
        let entry = match (three.changed_here(), three.changed_there()) {
            (_, false) => three.here,
            (false, true) => three.there,
            (true, true) => match (three.here, three.there) {
                (Some(here), Some(there)) if here.hash != there.hash => {
                    if here.at + ahead > there.at {
                        self.there.keep.insert(path());
                        Some(here)
                    } else {
                        self.here.keep.insert(path());
                        Some(there)
                    }
                }
                (here, there) => here.or(there),
            },
        };
        self.settle(three, entry);
    }

    fn world(&mut self, world: &str, files: Vec<Three>) {
        let here = files.iter().any(Three::changed_here);
        let there = files.iter().any(Three::changed_there);
        let same = files.iter().all(Three::same);
        let gone_here = files.iter().all(|file| file.here.is_none());
        let gone_there = files.iter().all(|file| file.there.is_none());
        let theirs = match (here, there) {
            _ if same => false,
            (_, false) => false,
            (false, true) => true,
            (true, true) if gone_here => true,
            (true, true) if gone_there => false,
            (true, true) => {
                self.worlds.push(world.to_string());
                return;
            }
        };
        for file in files {
            self.settle(file, if theirs { file.there } else { file.here });
        }
    }
}

/// The files neither computer is to touch: what one of them could not read, and
/// what one of them could not hold.
fn left_alone<'a>(
    paths: &BTreeSet<&'a str>,
    here: &Index,
    there: &Index,
    windows: bool,
) -> BTreeSet<&'a str> {
    let skipped: Vec<&str> =
        here.skipped.iter().chain(&there.skipped).map(String::as_str).collect();
    let under = |path: &str| {
        skipped.iter().any(|skipped| {
            path.strip_prefix(skipped).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    };
    let mut alone: BTreeSet<&str> = paths.iter().copied().filter(|path| under(path)).collect();
    if windows {
        let mut spelt: HashMap<String, Vec<&str>> = HashMap::new();
        for path in paths {
            spelt.entry(path.to_lowercase()).or_default().push(path);
        }
        alone.extend(paths.iter().copied().filter(|path| !fits_windows(path)));
        alone.extend(spelt.into_values().filter(|same| same.len() > 1).flatten());
    }
    alone
}

fn number(record: &Record, field: &str) -> Option<i64> {
    record.get(field).and_then(Value::as_i64)
}

/// `instance.json` on both, field by field, each as a file is. Playing on both
/// adds up, and the list of what is installed is looked at one by one, unless the
/// mods are of one of the two: then so is what they are for.
fn record(here: &Record, there: &Record, base: &Record, newer_here: bool, mods: &Mods) -> Record {
    let fields: BTreeSet<&String> = here.keys().chain(there.keys()).chain(base.keys()).collect();
    let mut both = Record::new();
    for field in fields {
        let (h, t, b) = (here.get(field), there.get(field), base.get(field));
        let value = match field.as_str() {
            of_the_set if matches!(mods, Mods::OneSet { .. }) && !WORDS.contains(&of_the_set) => {
                if matches!(mods, Mods::OneSet { theirs: true }) { t.cloned() } else { h.cloned() }
            }
            _ if h == t || t == b => h.cloned(),
            _ if h == b => t.cloned(),
            "playSeconds" => {
                let [h, t, b] = [here, there, base].map(|of| number(of, field).unwrap_or(0));
                Some((b + (h - b).max(0) + (t - b).max(0)).into())
            }
            "lastPlayed" => number(here, field).max(number(there, field)).map(Value::from),
            "content" => Some(content([h, t, b], newer_here, mods)),
            _ if newer_here => h.cloned(),
            _ => t.cloned(),
        };
        value.map(|value| both.insert(field.clone(), value));
    }
    both
}

/// The list of what is installed, on both.
fn content(lists: [Option<&Value>; 3], newer_here: bool, mods: &Mods) -> Value {
    let named = |list: Option<&Value>| -> Vec<(String, Value)> {
        let items = list.and_then(Value::as_array).cloned().unwrap_or_default();
        items.into_iter().map(|item| (format!("{}/{}", item["kind"], item["fileName"]), item)).collect()
    };
    let [here, there, base] = lists.map(named);
    fn find<'a>(list: &'a [(String, Value)], name: &str) -> Option<&'a Value> {
        list.iter().find(|(other, _)| other == name).map(|(_, item)| item)
    }
    let mut both: Vec<Value> = Vec::new();
    let only_here = here.iter().filter(|(name, _)| find(&there, name).is_none());
    for (name, _) in there.iter().chain(only_here) {
        let (h, t, b) = (find(&here, name), find(&there, name), find(&base, name));
        let item = match (h, t) {
            _ if t == b => h,
            _ if h == b => t,
            (Some(_), Some(_)) if newer_here => h,
            _ => t.or(h),
        };
        let file = item.and_then(|item| item["fileName"].as_str()).unwrap_or_default();
        let is_a_mod = item.is_some_and(|item| item["kind"] == "mod");
        if !is_a_mod || mods.says(&format!("{MODS}{file}")).is_none() {
            both.extend(item.cloned());
        }
    }
    Value::Array(both)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An instance of these files, each `path=content@time`.
    fn index(files: &str) -> Index {
        let entries = files.split_whitespace().map(|said| {
            let (path, rest) = said.split_once('=').unwrap();
            let (hash, at) = rest.split_once('@').unwrap_or((rest, "0"));
            let path = match path.strip_prefix("w/") {
                Some(world) => format!(".minecraft/saves/{world}"),
                None => format!(".minecraft/{path}"),
            };
            (path, Entry { hash: hash.into(), size: 1, at: at.parse().unwrap() })
        });
        Index { files: entries.collect(), ..Default::default() }
    }

    fn base(files: &str) -> Base {
        let index = index(files);
        Base {
            files: index.files.into_iter().map(|(path, entry)| (path, entry.hash)).collect(),
            ..Default::default()
        }
    }

    /// What `change` makes of `index`.
    fn after(index: &Index, change: &Change) -> Index {
        let mut after = index.clone();
        after.files.retain(|path, _| !change.delete.contains(path));
        after.files.extend(change.put.clone());
        if let Some(record) = &change.record {
            after.record = record.clone();
        }
        assert!(change.explains(index, &after));
        after
    }

    /// Plan, do it, and check that both are then the same and stay so. Answers
    /// with what both have, spelt as it went in.
    fn both(here: &str, there: &str, was: &str) -> (String, Plan) {
        let (here, there, was) = (index(here), index(there), base(was));
        let plan = plan(&here, &there, Known::Since(&was), 0, false);
        assert!(plan.worlds.is_empty(), "{:?}", plan.worlds);
        let (h, t) = (after(&here, &plan.here), after(&there, &plan.there));
        let files = |index: &Index| -> Vec<(String, String)> {
            index.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect()
        };
        assert_eq!(files(&h), files(&t));
        assert_eq!(files(&h), plan.next.files.clone().into_iter().collect::<Vec<_>>());
        let again = super::plan(&h, &t, Known::Since(&plan.next), 0, false);
        assert!(again.here.is_empty() && again.there.is_empty(), "{again:?}");
        let said: Vec<String> = files(&h)
            .into_iter()
            .map(|(path, hash)| {
                let path = path.strip_prefix(".minecraft/").unwrap();
                match path.strip_prefix("saves/") {
                    Some(world) => format!("w/{world}={hash}"),
                    None => format!("{path}={hash}"),
                }
            })
            .collect();
        (said.join(" "), plan)
    }

    #[test]
    fn a_change_on_either_computer_goes_to_the_other() {
        // One changed, one added and one removed on each.
        let was = "a=1 b=1 c=1 d=1 e=1";
        let (now, plan) = both("a=2 b=1 d=1 e=1 f=1", "a=1 b=2 c=1 e=1 g=1", was);
        assert_eq!(now, "a=2 b=2 e=1 f=1 g=1");
        assert!(plan.here.keep.is_empty() && plan.there.keep.is_empty());

        // Everything, to one that has nothing yet, and nothing goes back.
        let (now, plan) = both("", "a=1 w/Home/level.dat=1", "");
        assert_eq!(now, "a=1 w/Home/level.dat=1");
        assert!(plan.there.is_empty());
    }

    #[test]
    fn a_change_beats_a_delete() {
        assert_eq!(both("a=2", "", "a=1").0, "a=2");
        assert_eq!(both("", "a=2", "a=1").0, "a=2");
        // Of a whole world too, and then all of it comes back.
        let was = "w/Home/level.dat=1 w/Home/r.0=1";
        let changed = "w/Home/level.dat=2 w/Home/r.0=1";
        assert_eq!(both("", changed, was).0, changed);
        assert_eq!(both(changed, "", was).0, changed);
        assert_eq!(both("", was, was).0, "", "and one nobody played goes");
    }

    #[test]
    fn of_two_changes_the_newer_stays_and_the_older_is_put_aside() {
        let (now, plan) = both("a=2@20", "a=3@10", "a=1");
        assert_eq!(now, "a=2");
        assert_eq!((plan.here.keep.len(), plan.there.keep.len()), (0, 1));

        // By one clock: theirs is an hour ahead, so what looks newer is not.
        let (here, there) = (index("a=2@20"), index("a=3@3600010"));
        let plan = super::plan(&here, &there, Known::Since(&base("a=1")), 3_600_000, false);
        assert_eq!(plan.next.files[".minecraft/a"], "2");
    }

    /// Two halves of two worlds is no world.
    #[test]
    fn a_world_played_on_both_is_never_put_together_from_both() {
        let was = base("w/Home/level.dat=1 w/Home/r.0=1 w/Other/level.dat=1");
        // Not even when no one file changed on both.
        let here = index("w/Home/level.dat=1 w/Home/r.0=2 w/Other/level.dat=2");
        let there = index("w/Home/level.dat=2 w/Home/r.0=1 w/Other/level.dat=1");
        let plan = super::plan(&here, &there, Known::Since(&was), 0, false);
        assert_eq!(plan.worlds, ["Home"]);

        // Ours under another name, both are whole on both.
        let (now, _) = both(
            "w/Home-2/level.dat=1 w/Home-2/r.0=2",
            "w/Home/level.dat=2 w/Home/r.0=1",
            "w/Home/level.dat=1 w/Home/r.0=1",
        );
        assert_eq!(
            now,
            "w/Home-2/level.dat=1 w/Home-2/r.0=2 w/Home/level.dat=2 w/Home/r.0=1"
        );
        // Changed on both to the same is not changed on both.
        assert_eq!(both("w/A/x=2", "w/A/x=2", "w/A/x=1").0, "w/A/x=2");
    }

    /// Both joined the server, and one has not been updated since.
    #[test]
    fn two_that_were_never_compared_use_the_mods_of_one() {
        let here = index("mods/sodium-1.jar=1 config/a=1 map/x=1 w/Mine/level.dat=1");
        let there = index("mods/sodium-2.jar=2 config/a=2 w/Theirs/level.dat=1");
        let plan = super::plan(&here, &there, Known::Apart, 0, false);
        let now: Vec<&str> = plan.next.files.keys().map(String::as_str).collect();
        assert_eq!(
            now,
            [
                ".minecraft/config/a",
                ".minecraft/map/x",
                ".minecraft/mods/sodium-2.jar",
                ".minecraft/saves/Mine/level.dat",
                ".minecraft/saves/Theirs/level.dat",
            ]
        );
        assert_eq!(plan.next.files[".minecraft/config/a"], "2");
        // And nothing it had is lost.
        let kept: Vec<&str> = plan.here.keep.iter().map(String::as_str).collect();
        assert_eq!(kept, [".minecraft/config/a", ".minecraft/mods/sodium-1.jar"]);
        assert!(plan.there.delete.is_empty() && plan.there.keep.is_empty());
        // A world each has is two worlds.
        let one = index("w/Home/level.dat=1");
        let two = index("w/Home/level.dat=2");
        assert_eq!(super::plan(&one, &two, Known::Apart, 0, false).worlds, ["Home"]);
    }

    /// Missing here because it cannot be here, which is not somebody having
    /// deleted it.
    #[test]
    fn what_one_computer_cannot_hold_or_read_is_left_alone_on_both() {
        let was = base("a:b=1 Foo=1 w/Home/level.dat=1");
        let mut here = index("");
        here.skipped.insert(".minecraft/saves".into());
        let there = index("a:b=2 Foo=1 foo=1 w/Home/level.dat=2");
        let plan = super::plan(&here, &there, Known::Since(&was), 0, true);
        assert!(plan.here.is_empty() && plan.there.is_empty(), "{plan:?}");
        assert_eq!(plan.next, was);
    }

    fn a_mod(name: &str, project: &str) -> Value {
        json!({ "kind": "mod", "fileName": name, "provider": "modrinth", "projectId": project })
    }

    /// Two versions of one mod, and the game does not start.
    #[test]
    fn a_mod_updated_on_both_is_there_once() {
        let with = |files: &str, content: Value, at: i64| {
            let record = told(json!({ "name": "Survival", "content": content }));
            Index { record, record_at: at, ..index(files) }
        };
        let was = with("mods/x-1.jar=1 mods/y.jar=1", json!([a_mod("x-1.jar", "x"), a_mod("y.jar", "y")]), 0);
        let was = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };
        // Each has one of its own besides, and those both stay.
        let here = with(
            "mods/x-2.jar=2 mods/y.jar=1 mods/a.jar=1",
            json!([a_mod("x-2.jar", "x"), a_mod("y.jar", "y"), a_mod("a.jar", "a")]),
            10,
        );
        let there = with(
            "mods/x-3.jar.disabled=3 mods/y.jar=1 mods/b.jar=1",
            json!([a_mod("x-3.jar", "x"), a_mod("y.jar", "y"), a_mod("b.jar", "b")]),
            20,
        );
        let plan = super::plan(&here, &there, Known::Since(&was), 0, false);
        let (h, t) = (after(&here, &plan.here), after(&there, &plan.there));
        assert_eq!((&h.files, &h.record), (&t.files, &t.record));
        let names: Vec<&str> = h.files.keys().map(|path| path.strip_prefix(".minecraft/mods/").unwrap()).collect();
        assert_eq!(names, ["a.jar", "b.jar", "x-3.jar.disabled", "y.jar"]);
        assert!(plan.here.keep.contains(".minecraft/mods/x-2.jar"));
        let listed: Vec<&str> =
            h.record["content"].as_array().unwrap().iter().map(|item| item["fileName"].as_str().unwrap()).collect();
        assert_eq!(listed, ["x-3.jar", "y.jar", "b.jar", "a.jar"]);
    }

    /// The same server's pack, of two different days.
    #[test]
    fn a_servers_mods_are_of_one_computer_or_the_other() {
        let with = |files: &str, version: &str, played: i64, at: i64| {
            let record = told(json!({
                "joined": "a link", "mcVersion": version, "joinedRevision": files, "lastPlayed": played,
            }));
            Index { record, record_at: at, ..index(files) }
        };
        let was = with("mods/a-1.jar=1 mods/z.jar=1 config/c=1", "1.21.1", 1, 0);
        let was = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };
        let here = with("mods/a-2.jar=2 mods/z.jar=1 config/c=2 map=1", "1.21.1", 9, 10);
        let there = with("mods/a-3.jar=3 mods/new.jar=1 config/c=1", "1.21.4", 5, 20);
        let plan = super::plan(&here, &there, Known::Since(&was), 0, false);
        let (h, t) = (after(&here, &plan.here), after(&there, &plan.there));
        assert_eq!((&h.files, &h.record), (&t.files, &t.record));
        let files: Vec<&str> = h.files.keys().map(|path| path.strip_prefix(".minecraft/").unwrap()).collect();
        assert_eq!(files, ["config/c", "map", "mods/a-3.jar", "mods/new.jar"]);
        assert_eq!(h.record["mcVersion"], "1.21.4");
        assert_eq!(h.record["joinedRevision"], there.record["joinedRevision"]);
        assert_eq!(h.record["lastPlayed"], 9);
        assert_eq!(plan.here.keep.iter().collect::<Vec<_>>(), [".minecraft/mods/a-2.jar"]);

        // Changed on one only, it is that one's as ever.
        let still = with("mods/a-1.jar=1 mods/z.jar=1 config/c=1", "1.21.1", 9, 30);
        let plan = super::plan(&still, &there, Known::Since(&was), 0, false);
        assert!(after(&still, &plan.here).files.contains_key(".minecraft/mods/a-3.jar"));
    }

    fn told(record: serde_json::Value) -> Record {
        record.as_object().unwrap().clone()
    }

    #[test]
    fn what_was_changed_about_an_instance_on_both_adds_up() {
        let item = |name: &str, version: &str| json!({ "kind": "mod", "fileName": name, "versionId": version });
        let was = told(json!({
            "name": "Survival", "notes": "", "playSeconds": 100, "lastPlayed": 5,
            "content": [item("a", "1"), item("b", "1"), item("c", "1")],
        }));
        let here = told(json!({
            "name": "Renamed", "notes": "", "playSeconds": 150, "lastPlayed": 9,
            "content": [item("a", "2"), item("b", "1"), item("d", "1")],
        }));
        let there = told(json!({
            "name": "Survival", "notes": "x", "playSeconds": 130, "lastPlayed": 7,
            "content": [item("a", "1"), item("c", "1"), item("e", "1")],
        }));
        let record = |here, there, was, newer_here| {
            super::record(here, there, was, newer_here, &Mods::Each(BTreeMap::new()))
        };
        let both = record(&here, &there, &was, false);
        assert_eq!(both["name"], "Renamed");
        assert_eq!(both["notes"], "x");
        assert_eq!(both["playSeconds"], 180);
        assert_eq!(both["lastPlayed"], 9);
        assert_eq!(both["content"], json!([item("a", "2"), item("e", "1"), item("d", "1")]));

        // Said differently on both, the later one is meant.
        let there = told(json!({ "name": "Theirs" }));
        assert_eq!(record(&here, &there, &was, true)["name"], "Renamed");
        assert_eq!(record(&here, &there, &was, false)["name"], "Theirs");
    }
}
