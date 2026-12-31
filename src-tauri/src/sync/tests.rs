//! Two computers, each with its data in a folder of its own, paired and talking
//! over TLS on loopback as they do over the internet.

use std::net::{Ipv4Addr, TcpListener};

use crate::events::Recorder;
use crate::instance::Instance;
use crate::launch::RunningGame;
use crate::manage::door::tests::PASSWORD;
use crate::manage::door::Change;
use crate::meta::Loader;
use crate::paths::Scratch;

use super::*;

/// One that is turned on. Its folder stays when it is turned off.
struct Computer {
    paths: Paths,
    state: AppState,
    computers: Computers,
    window: Arc<Recorder>,
    work: tokio::task::JoinHandle<()>,
}

impl Computer {
    async fn on(scratch: &Scratch) -> Self {
        let paths = scratch.paths.clone();
        paths.ensure_all().await.unwrap();
        let mut state = AppState::new(paths.clone(), Default::default());
        state.manage = Arc::new(ManageService::quietly());
        let window = Arc::new(Recorder::default());
        let computers = Computers::new(paths.clone(), None);
        state.manage.begin(
            crate::daemon::Shared::of(&state),
            state.share.clone(),
            state.sync.clone(),
            window.clone(),
        );
        assert!(state.sync.set_up(App::of(&state, computers.clone(), window.clone())));
        let sync = state.sync.clone();
        let work = tokio::spawn(async move { sync.run().await });
        Self { paths, state, computers, window, work }
    }

    /// As when the power goes: whatever it was doing, it does no more.
    async fn off(self) {
        self.work.abort();
        let _ = self.work.await;
        self.state.manage.shutdown().await;
    }

    async fn make(&self, name: &str) -> Instance {
        crate::instance::create(&self.paths, name.into(), "1.21.1".into(), Loader::Fabric, "0.16.9".into())
            .await
            .unwrap()
    }

    fn write(&self, id: &str, rel: &str, text: &str) {
        let file = self.paths.game_dir(id).join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn read(&self, id: &str, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.paths.game_dir(id).join(rel)).ok()
    }

    async fn has(&self) -> Vec<String> {
        let list = crate::instance::list(&self.paths).await.unwrap();
        let mut ids: Vec<String> = list.into_iter().map(|instance| instance.id).collect();
        ids.sort();
        ids
    }

    async fn says(&self, id: &str) -> Option<State> {
        let status = self.state.sync.status().await.unwrap();
        status.instances.get(id).map(|said| said.state)
    }

    /// Until this instance is in this state here, or for a while.
    async fn until(&self, id: &str, state: State) {
        for _ in 0..200 {
            if self.says(id).await == Some(state) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("{id} is never {state:?}: {:?}", self.state.sync.status().await);
    }

    async fn play(&self, id: &str, anyway: bool) -> Result<()> {
        let claim = self.state.games.claim_launch(id)?;
        self.state.sync.before_play(id, anyway, &Progress::silent("launch")).await?;
        self.state.games.insert(id.into(), RunningGame::none_really());
        drop(claim);
        Ok(())
    }

    fn quit(&self, id: &str) {
        self.state.games.remove(id);
    }

    async fn delete(&self, id: &str) {
        let hold = self.state.games.hold(id, None).unwrap();
        self.state.sync.before_delete(id).await.unwrap();
        crate::instance::delete(&self.paths, id).await.unwrap();
        drop(hold);
        self.state.sync.poke();
    }

    fn was_told(&self, title: &str) -> bool {
        self.window
            .events()
            .iter()
            .any(|(topic, said)| topic == "geode://notice" && said["title"].as_str().unwrap().contains(title))
    }
}

/// Until something is so, or for a while.
async fn until(what: &str, is: impl Fn() -> bool) {
    for _ in 0..200 {
        if is() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never so: {what}");
}

/// A PC and a laptop that are paired, with nothing turned on.
async fn paired(pc: &Scratch, laptop: &Scratch) -> (Computer, Computer) {
    let (pc, laptop) = (Computer::on(pc).await, Computer::on(laptop).await);
    // Another test may be given the same port in the moment it is free.
    for left in (0..5).rev() {
        let port = {
            let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
            held.local_addr().unwrap().port()
        };
        let on = Change { enabled: Some(true), password: Some(PASSWORD.into()), port: Some(port) };
        let status = pc.state.manage.set(on).await.unwrap();
        if status.listening {
            break;
        }
        assert!(left > 0, "{status:?}");
    }
    let link = pc.state.manage.pair().await.unwrap().link;
    laptop.computers.add(&link, PASSWORD, "Laptop").await.unwrap();
    (pc, laptop)
}

/// And with it turned on at both.
async fn same(pc: &Scratch, laptop: &Scratch) -> (Computer, Computer) {
    let (pc, laptop) = paired(pc, laptop).await;
    let device = pc.state.manage.status().await.unwrap().devices[0].id.clone();
    pc.state.sync.allow(&device, true).await.unwrap();
    let computer = laptop.computers.list().await.unwrap()[0].id.clone();
    laptop.state.sync.follow(&computer, true).await.unwrap();
    (pc, laptop)
}

fn two(tag: &str) -> (Scratch, Scratch) {
    (Scratch::new(&format!("sync-{tag}-pc")), Scratch::new(&format!("sync-{tag}-laptop")))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn both_have_the_same_instances_once_it_is_on_at_both() {
    let (a, b) = two("both");
    let (pc, laptop) = paired(&a, &b).await;
    let mut survival = pc.make("Survival").await;
    survival.overrides.memory_mb = Some(12288);
    survival.save(&pc.paths).await.unwrap();
    pc.write("survival", "saves/Home/level.dat", "level");
    pc.write("survival", "mods/a.jar", &"a".repeat(700_000));
    laptop.make("Creative").await;
    laptop.write("creative", "config/x.txt", "x");

    // On at one end is on at none, and says what is missing.
    let computer = laptop.computers.list().await.unwrap()[0].id.clone();
    laptop.state.sync.follow(&computer, true).await.unwrap();
    for _ in 0..100 {
        let status = laptop.state.sync.status().await.unwrap();
        if status.peers[0].problem.as_ref().is_some_and(|why| why.starts_with("Switch this on at ")) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let status = laptop.state.sync.status().await.unwrap();
    assert!(status.peers[0].problem.is_some() && !status.peers[0].connected, "{status:?}");
    assert_eq!(laptop.has().await, ["creative"]);

    let device = pc.state.manage.status().await.unwrap().devices[0].id.clone();
    pc.state.sync.allow(&device, true).await.unwrap();
    laptop.state.sync.poke();
    laptop.until("survival", State::Same).await;
    pc.until("creative", State::Same).await;
    pc.until("survival", State::Same).await;
    assert_eq!(pc.has().await, ["creative", "survival"]);
    assert_eq!(laptop.has().await, ["creative", "survival"]);
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "level");
    assert_eq!(laptop.read("survival", "mods/a.jar").unwrap().len(), 700_000);
    assert_eq!(pc.read("creative", "config/x.txt").unwrap(), "x");
    let there = crate::instance::load(&laptop.paths, "survival").await.unwrap();
    assert_eq!(there.overrides.memory_mb, None, "the laptop has not that much");

    // And from then on, whatever changes on either.
    pc.write("survival", "mods/b.jar", "b");
    std::fs::remove_file(laptop.paths.game_dir("survival").join("mods/a.jar")).unwrap();
    until("a new mod comes and an old one goes", || {
        laptop.read("survival", "mods/b.jar").is_some() && pc.read("survival", "mods/a.jar").is_none()
    })
    .await;
    // One computer is one or the other.
    let refused = pc.state.sync.follow("x", true).await.unwrap_err().to_string();
    assert!(refused.contains("Laptop"), "{refused}");
    laptop.off().await;
    pc.off().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_is_played_on_one_computer_at_a_time() {
    let (a, b) = two("turns");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    laptop.until("survival", State::Same).await;

    laptop.play("survival", false).await.unwrap();
    pc.until("survival", State::Playing).await;
    let refused = pc.play("survival", true).await.unwrap_err().to_string();
    assert!(refused.starts_with("Laptop is still playing this"), "{refused}");
    laptop.write("survival", "saves/Home/level.dat", "from the laptop");
    laptop.quit("survival");
    pc.until("survival", State::Same).await;
    assert_eq!(pc.read("survival", "saves/Home/level.dat").unwrap(), "from the laptop");

    // The other way round, and with no time in between.
    pc.play("survival", false).await.unwrap();
    laptop.until("survival", State::Playing).await;
    let refused = laptop.play("survival", true).await.unwrap_err().to_string();
    assert!(refused.contains("is playing this now"), "{refused}");
    pc.write("survival", "saves/Home/level.dat", "from the pc");
    pc.quit("survival");
    for _ in 0..100 {
        if laptop.play("survival", false).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "from the pc");
    laptop.off().await;
    pc.off().await;
}

/// "I'm playing on laptop, pc shuts off, then laptop does too, then I turn on pc."
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pc_that_was_off_knows_the_laptop_has_something_newer() {
    let (a, b) = two("off");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    laptop.until("survival", State::Same).await;

    laptop.play("survival", false).await.unwrap();
    pc.off().await;
    laptop.write("survival", "saves/Home/level.dat", "from the laptop");
    until("the laptop notices", || !laptop.state.sync.running().unwrap().device.reaches()).await;
    laptop.quit("survival");
    until("the laptop says what stayed on it", || laptop.was_told("Survival is not copied to")).await;
    laptop.until("survival", State::Waiting).await;
    laptop.off().await;

    let pc = Computer::on(&a).await;
    pc.until("survival", State::Behind).await;
    let refused = pc.play("survival", false).await.unwrap_err().to_string();
    assert!(refused.starts_with("Laptop has newer changes"), "{refused}");
    until("the PC says so by itself", || pc.was_told("Laptop has newer changes to Survival")).await;

    // The laptop comes back, and then it is all here.
    let laptop = Computer::on(&b).await;
    pc.until("survival", State::Same).await;
    assert_eq!(pc.read("survival", "saves/Home/level.dat").unwrap(), "from the laptop");
    pc.play("survival", false).await.unwrap();
    laptop.off().await;
    pc.off().await;
}

/// The same, by somebody who does not want to wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn playing_the_older_copy_anyway_loses_neither_world() {
    let (a, b) = two("anyway");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    pc.write("survival", "saves/Other/level.dat", "1");
    laptop.until("survival", State::Same).await;

    laptop.play("survival", false).await.unwrap();
    pc.off().await;
    laptop.write("survival", "saves/Home/level.dat", "from the laptop");
    laptop.quit("survival");
    laptop.off().await;

    let pc = Computer::on(&a).await;
    pc.until("survival", State::Behind).await;
    pc.play("survival", true).await.unwrap();
    pc.write("survival", "saves/Home/level.dat", "from the pc");
    pc.quit("survival");

    let laptop = Computer::on(&b).await;
    laptop.until("survival", State::Same).await;
    pc.until("survival", State::Same).await;
    assert!(laptop.was_told("was played on both computers"));
    for computer in [&pc, &laptop] {
        assert_eq!(computer.read("survival", "saves/Home/level.dat").unwrap(), "from the pc");
        let saves = std::fs::read_dir(computer.paths.instance_saves("survival")).unwrap();
        let mut worlds: Vec<_> = saves.map(|world| world.unwrap().file_name().into_string().unwrap()).collect();
        worlds.sort();
        assert_eq!(worlds.len(), 3, "{worlds:?}");
        let theirs = worlds.iter().find(|world| world.starts_with("Home (")).unwrap();
        let level = format!("saves/{theirs}/level.dat");
        assert_eq!(computer.read("survival", &level).unwrap(), "from the laptop");
    }
    laptop.off().await;
    pc.off().await;
}

/// The other way round: played on the PC, which goes off before the laptop has
/// any of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_laptop_knows_the_pc_was_playing_when_it_went_off() {
    let (a, b) = two("behind");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    laptop.until("survival", State::Same).await;
    pc.play("survival", false).await.unwrap();
    laptop.until("survival", State::Playing).await;
    pc.write("survival", "saves/Home/level.dat", "from the pc");
    pc.off().await;
    laptop.until("survival", State::Behind).await;
    laptop.off().await;

    let laptop = Computer::on(&b).await;
    laptop.until("survival", State::Behind).await;
    let refused = laptop.play("survival", false).await.unwrap_err().to_string();
    assert!(refused.contains("has newer changes"), "{refused}");
    let pc = Computer::on(&a).await;
    laptop.until("survival", State::Same).await;
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "from the pc");

    // Nothing new anywhere, and the PC off: then it is just played.
    pc.off().await;
    laptop.until("survival", State::Away).await;
    laptop.play("survival", false).await.unwrap();
    laptop.until("survival", State::Waiting).await;
    laptop.off().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_instance_goes_from_both_when_somebody_deletes_it_and_only_then() {
    let (a, b) = two("delete");
    let (pc, laptop) = same(&a, &b).await;
    for name in ["One", "Two", "Three", "Four"] {
        pc.make(name).await;
        pc.write(&name.to_lowercase(), "saves/Home/level.dat", "1");
    }
    for id in ["one", "two", "three", "four"] {
        laptop.until(id, State::Same).await;
    }

    pc.delete("one").await;
    let gone = laptop.paths.instance("one");
    until("one deleted on the PC goes from the laptop", || !gone.exists()).await;

    // While the PC is off, and one the PC changes before it hears of it.
    pc.off().await;
    laptop.delete("two").await;
    laptop.delete("three").await;
    let pc = Computer::on(&a).await;
    pc.write("three", "saves/Home/level.dat", "played since");
    let gone = pc.paths.instance("two");
    until("one deleted on the laptop goes from the PC", || !gone.exists()).await;
    let back = || laptop.read("three", "saves/Home/level.dat").is_some();
    until("one that was played since comes back", back).await;
    assert_eq!(laptop.read("three", "saves/Home/level.dat").unwrap(), "played since");

    // A folder that is not there is not a delete.
    laptop.until("four", State::Same).await;
    std::fs::remove_dir_all(laptop.paths.instance("four")).unwrap();
    until("it is fetched again", || laptop.read("four", "saves/Home/level.dat").is_some()).await;
    assert!(pc.paths.instance("four").exists());
    laptop.off().await;
    pc.off().await;
}

/// Both had joined the same server, and each has one called Test besides that is
/// not the other's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_both_had_before_is_one_only_when_it_is_the_same() {
    let (a, b) = two("twins");
    let (pc, laptop) = paired(&a, &b).await;
    for (computer, version) in [(&pc, "2"), (&laptop, "1")] {
        let mut joined = computer.make("Friends").await;
        joined.joined_server_id = Some("their-server".into());
        // Joined on different days.
        joined.created_at -= 100 * version.parse::<i64>().unwrap();
        joined.save(&computer.paths).await.unwrap();
        computer.write("friends", &format!("mods/sodium-{version}.jar"), version);
        let mut test = computer.make("Test").await;
        test.created_at -= 100 * version.parse::<i64>().unwrap();
        test.save(&computer.paths).await.unwrap();
        computer.write("test", "config/whose.txt", version);
    }
    let device = pc.state.manage.status().await.unwrap().devices[0].id.clone();
    pc.state.sync.allow(&device, true).await.unwrap();
    let computer = laptop.computers.list().await.unwrap()[0].id.clone();
    laptop.state.sync.follow(&computer, true).await.unwrap();
    for id in ["friends", "test", "test-2"] {
        pc.until(id, State::Same).await;
        laptop.until(id, State::Same).await;
    }
    assert_eq!(pc.has().await, ["friends", "test", "test-2"]);
    assert_eq!(laptop.has().await, ["friends", "test", "test-2"]);
    assert_eq!(laptop.read("friends", "mods/sodium-2.jar").unwrap(), "2");
    assert!(laptop.read("friends", "mods/sodium-1.jar").is_none(), "two versions of one mod");
    // Each kept its own under its own id, and has the other's beside it.
    assert_eq!(pc.read("test", "config/whose.txt").unwrap(), "2");
    assert_eq!(pc.read("test-2", "config/whose.txt").unwrap(), "1");
    assert_eq!(laptop.read("test", "config/whose.txt").unwrap(), "1");
    assert_eq!(laptop.read("test-2", "config/whose.txt").unwrap(), "2");
    let renamed = crate::instance::load(&pc.paths, "test-2").await.unwrap().name;
    assert!(renamed.starts_with("Test ("), "{renamed}");
    laptop.off().await;
    pc.off().await;
}

/// Begun while the PC was off, and the PC comes back while it is still played.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pc_that_comes_back_hears_that_the_laptop_is_playing() {
    let (a, b) = two("late");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    laptop.until("survival", State::Same).await;
    pc.off().await;
    laptop.until("survival", State::Away).await;
    laptop.play("survival", false).await.unwrap();
    laptop.write("survival", "saves/New/level.dat", "1");

    let pc = Computer::on(&a).await;
    pc.until("survival", State::Playing).await;
    assert!(pc.play("survival", true).await.is_err());
    laptop.quit("survival");
    pc.until("survival", State::Same).await;
    assert_eq!(pc.read("survival", "saves/New/level.dat").unwrap(), "1");
    laptop.off().await;
    pc.off().await;
}

/// A PC that was alone for a while hardly looks at its files, until the laptop is
/// there again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pc_that_was_alone_looks_again_when_the_laptop_comes() {
    let (a, b) = two("alone");
    let (pc, laptop) = same(&a, &b).await;
    until("the laptop is there", || laptop.state.sync.running().unwrap().device.reaches()).await;
    laptop.off().await;
    tokio::time::sleep(wire::IS_THERE + Duration::from_secs(1)).await;

    let laptop = Computer::on(&b).await;
    until("the laptop is back", || laptop.state.sync.running().unwrap().device.reaches()).await;
    pc.make("Survival").await;
    laptop.until("survival", State::Same).await;
    laptop.off().await;
    pc.off().await;
}

/// The PC loses its power while the laptop's files are being put in place, and
/// nobody plays, or is sent, half of that.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_cut_off_is_finished_before_anybody_has_it() {
    let (a, b) = two("cut");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    pc.write("survival", "saves/Home/region/r.0", "1");
    laptop.until("survival", State::Same).await;
    laptop.off().await;
    pc.off().await;

    // As far as it got: written down, and one of the two files in place.
    let paths = &a.paths;
    let before = index::read(paths, "survival").await.unwrap();
    let arrived = apply::Arrived::of(paths, "survival");
    let mut change = plan::Change::default();
    for (path, text) in [("level.dat", "2"), ("region/r.0", "22")] {
        let path = format!(".minecraft/saves/Home/{path}");
        let hash = index::hash_of(&path, &mut text.as_bytes()).unwrap();
        let entry = index::Entry { hash, size: text.len() as u64, at: 0 };
        arrived.take(&path, &entry, &mut text.as_bytes()).unwrap();
        change.put.insert(path, entry);
    }
    let kept = a.paths.root.join("kept");
    std::fs::create_dir(&kept).unwrap();
    let staged = paths.sync_arriving("survival");
    for file in std::fs::read_dir(&staged).unwrap().flatten() {
        std::fs::copy(file.path(), kept.join(file.file_name())).unwrap();
    }
    let instance = crate::instance::load(paths, "survival").await.unwrap();
    let job = serde_json::json!({ "change": change, "instance": instance, "aside": "then" });
    apply::apply(paths, "survival", &before, change.clone()).await.unwrap();
    std::fs::create_dir_all(&staged).unwrap();
    let last = &change.put[".minecraft/saves/Home/region/r.0"].hash;
    std::fs::copy(kept.join(last), staged.join(last)).unwrap();
    std::fs::write(paths.game_dir("survival").join("saves/Home/region/r.0"), "1").unwrap();
    std::fs::write(staged.join("job.json"), job.to_string()).unwrap();

    let (pc, laptop) = (Computer::on(&a).await, Computer::on(&b).await);
    until("the laptop has it whole", || {
        laptop.read("survival", "saves/Home/region/r.0").as_deref() == Some("22")
            && laptop.read("survival", "saves/Home/level.dat").as_deref() == Some("2")
    })
    .await;
    assert_eq!(pc.read("survival", "saves/Home/region/r.0").unwrap(), "22");
    pc.until("survival", State::Same).await;
    laptop.off().await;
    pc.off().await;
}

/// Somebody makes an instance on the laptop while one of that name is still on its
/// way from the PC.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_made_here_meanwhile_is_not_the_one_that_comes() {
    let (a, b) = two("meanwhile");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("First").await;
    laptop.until("first", State::Same).await;
    // As it is when the PC goes off before any of it has come.
    pc.off().await;
    laptop.until("first", State::Away).await;
    let pc = Computer::on(&a).await;
    let mut theirs = pc.make("Survival").await;
    theirs.created_at -= 1000;
    theirs.save(&pc.paths).await.unwrap();
    pc.write("survival", "saves/Home/level.dat", "the pc's");
    laptop.make("Survival").await;
    laptop.write("survival", "saves/Home/level.dat", "the laptop's");

    for computer in [&pc, &laptop] {
        until("both have both", || computer.paths.instance("survival-2").join("instance.json").exists()).await;
        for id in ["survival", "survival-2"] {
            computer.until(id, State::Same).await;
        }
    }
    assert_eq!(pc.read("survival", "saves/Home/level.dat").unwrap(), "the pc's");
    assert_eq!(pc.read("survival-2", "saves/Home/level.dat").unwrap(), "the laptop's");
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "the laptop's");
    assert_eq!(laptop.read("survival-2", "saves/Home/level.dat").unwrap(), "the pc's");
    laptop.off().await;
    pc.off().await;
}

/// A name that was deleted once and used again, and then a disk that dies.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_delete_is_of_one_instance_and_not_of_its_name() {
    let (a, b) = two("again");
    let (pc, laptop) = same(&a, &b).await;
    let old = pc.make("Survival").await;
    laptop.until("survival", State::Same).await;
    pc.delete("survival").await;
    until("it goes from the laptop", || !laptop.paths.instance("survival").exists()).await;
    let mut new = pc.make("Survival").await;
    new.created_at = old.created_at + 5;
    new.save(&pc.paths).await.unwrap();
    pc.write("survival", "saves/Home/level.dat", "new");
    until("the new one comes", || laptop.read("survival", "saves/Home/level.dat").is_some()).await;
    laptop.until("survival", State::Same).await;

    std::fs::remove_dir_all(pc.paths.instance("survival")).unwrap();
    until("the PC gets it back", || pc.read("survival", "saves/Home/level.dat").is_some()).await;
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "new");
    laptop.off().await;
    pc.off().await;
}

/// The PC has it all, and the laptop goes off before it hears that. Then it is
/// played on the laptop again, and only there.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_that_was_lost_does_not_make_two_worlds() {
    let (a, b) = two("answer");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    laptop.until("survival", State::Same).await;
    let device = b.paths.sync_dir().join("device.json");
    let was = std::fs::read(&device).unwrap();
    let key = serde_json::from_slice::<serde_json::Value>(&was).unwrap()["pairs"][0]["key"].clone();
    let base = b.paths.sync_base(key.as_str().unwrap());
    let agreed = std::fs::read(&base).unwrap();

    laptop.write("survival", "saves/Home/level.dat", "2");
    until("the PC has it", || pc.read("survival", "saves/Home/level.dat").unwrap() == "2").await;
    laptop.until("survival", State::Same).await;
    laptop.off().await;
    // As it was before the answer: what it expected, and nothing of what came of it.
    std::fs::rename(&base, b.paths.sync_base(&format!("{}.next", key.as_str().unwrap()))).unwrap();
    std::fs::write(&base, agreed).unwrap();
    std::fs::write(&device, was).unwrap();
    std::fs::write(b.paths.game_dir("survival").join("saves/Home/level.dat"), "played again").unwrap();

    let laptop = Computer::on(&b).await;
    until("the PC has that too", || pc.read("survival", "saves/Home/level.dat").unwrap() == "played again").await;
    laptop.until("survival", State::Same).await;
    assert!(!laptop.was_told("was played on both computers"));
    assert_eq!(std::fs::read_dir(pc.paths.instance_saves("survival")).unwrap().count(), 1);
    laptop.off().await;
    pc.off().await;
}

/// Geode has only just started when somebody presses Play.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn play_asks_the_pc_even_right_after_a_start() {
    let (a, b) = two("at-once");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    pc.write("survival", "saves/Home/level.dat", "1");
    laptop.until("survival", State::Same).await;
    laptop.off().await;
    pc.write("survival", "saves/Home/level.dat", "newer");
    let laptop = Computer::on(&b).await;
    laptop.play("survival", false).await.unwrap();
    assert_eq!(laptop.read("survival", "saves/Home/level.dat").unwrap(), "newer");
    pc.until("survival", State::Playing).await;
    laptop.off().await;
    pc.off().await;
}

/// Taken off the list, a device knows nothing more and nobody waits for it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_device_that_was_removed_is_waited_for_no_longer() {
    let (a, b) = two("removed");
    let (pc, laptop) = same(&a, &b).await;
    pc.make("Survival").await;
    laptop.until("survival", State::Same).await;
    laptop.play("survival", false).await.unwrap();
    pc.until("survival", State::Playing).await;
    let device = pc.state.manage.status().await.unwrap().devices[0].id.clone();
    pc.state.manage.remove(&device).await.unwrap();
    pc.state.sync.forget(&device).await.unwrap();
    pc.play("survival", false).await.unwrap();
    assert_eq!(pc.says("survival").await, None);
    until("the laptop hears no more", || !laptop.state.sync.running().unwrap().device.reaches()).await;
    pc.write("survival", "mods/secret.jar", "x");
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert!(laptop.read("survival", "mods/secret.jar").is_none());
    laptop.off().await;
    pc.off().await;
}
