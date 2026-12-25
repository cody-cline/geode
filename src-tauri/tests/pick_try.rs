//! TEMPORARY: the windows that a game's mod gets, shown by the real app shell.
//! pick_try <open|many|save> <folder>
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .build(tauri::test::mock_context(tauri::test::noop_assets()))
        .unwrap();
    // As Geode's own is, in front of nothing or away in the tray.
    if let Ok(how) = std::env::var("PICK_WINDOW") {
        let main = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::External("about:blank".parse().unwrap()))
            .title("Geode").inner_size(700.0, 500.0).build().unwrap();
        if how == "hidden" {
            main.hide().unwrap();
        }
    }
    let window = geode_lib::events::FileWindow {
        title: "Import settings".into(),
        save: args[0] == "save",
        many: args[0] == "many",
        folder: args.get(1).map(PathBuf::from),
        name: (args[0] == "save").then(|| "BSL.txt".into()),
        kinds: vec!["txt".into(), "json".into()],
        label: "Settings (.txt)".into(),
    };
    let (args_ask, asked_in) = (args[0] == "ask", window.folder.clone().unwrap_or_default());
    let _ = (args_ask, &asked_in);
    let sink = geode_lib::desktop::sink(app.handle().clone());
    let handle = app.handle().clone();
    tauri::async_runtime::spawn(async move {
        let wait = std::env::var("PICK_WAIT").ok().and_then(|it| it.parse().ok()).unwrap_or(0);
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        // KIT: once, by what the laptop kit's own player says.
        if args[0] == "kit" {
            let (title, what) = (&args[2], &args[3]);
            if args[1] == "ask" {
                let (said, answer) = tokio::sync::oneshot::channel();
                sink.ask(title, what, true, said);
                println!("said {:?}", answer.await);
            } else {
                let (picked, files) = tokio::sync::oneshot::channel();
                sink.pick(geode_lib::events::FileWindow { title: title.clone(), folder: Some(what.into()), ..Default::default() }, picked);
                println!("picked {:?}", files.await.unwrap_or_default());
            }
            handle.exit(0);
            return;
        }
        // ASK
        if args_ask {
            for _ in 0..3 {
                let (said, answer) = tokio::sync::oneshot::channel();
                let from = std::time::Instant::now();
                sink.ask("Give the game this file?", &format!("{}/one.txt\n\nThe game gets a copy. If you did not just drop this on it, say no.", asked_in.display()), true, said);
                println!("said {:?} after {:?}", answer.await, from.elapsed());
            }
            tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            handle.exit(0);
            return;
        }
        // ASKED
        for turn in 0..2 {
            let (picked, files) = tokio::sync::oneshot::channel();
            let again = geode_lib::events::FileWindow { title: format!("{} {turn}", window.title), kinds: window.kinds.clone(), label: window.label.clone(), folder: window.folder.clone(), name: window.name.clone(), ..window };
            sink.pick(again, picked);
            if turn == 0 {
                // A second one while the first is up is refused at once.
                let (other, nothing) = tokio::sync::oneshot::channel();
                sink.pick(Default::default(), other);
                println!("the second: {:?}", nothing.await);
            }
            println!("picked {:?}", files.await);
        }
        // Long enough to see who is in front afterwards.
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        handle.exit(0);
    });
    app.run(|_, _| {});
}
