//! The app ends by itself in the middle of another app's task (chat/journal.rs). That app shows what goes on once it is
//! back, or hears later how it went.
use super::*;
use super::super::{journeys::works, restarts::{restart, tasks}};

struct Crashed { id: String, file: Option<journal::TestFile>, f: Front }

impl Crashed {
    /// A task that read a file when the app ended. Its other app has lost the connection.
    async fn new() -> Crashed { Self::with_mode("auto").await }

    async fn with_mode(mode: &str) -> Crashed {
        let mut f = Front::new().await;
        let access = crate::api::test_settings(|s| s.local_bridge_allow_full_access = true);
        *USAGE.lock().unwrap() = sim::usage(3, None);
        f.sim.set_usage(sim::usage(3, None));
        let mut file = Some(journal::TestFile::new(f.scene._dir.path()));
        f.sim.push(works(&f.scene, &[("read_file", json!({ "path": "notes.txt" }))], Some("crash"), "Never seen."));
        f.send("Sum up my notes", mode).await;
        let id = f.to("started").await.0["chat"].as_str().unwrap().to_owned();
        until("it works", || f.sim.waiting_at("crash")).await;
        until("it is on the list", || tasks(file.as_ref())["chats"][&id]["running"] == true).await;
        f.sim.push(answer("5c0ffee1", "Your notes say one."));
        drop(access);
        restart(&f.scene, &id, &mut file).await;
        f.client = TestClient::new(&f.scene.app).await;
        Crashed { id, file, f }
    }

    async fn attach(&mut self) {
        let mut message = self.f.message("Sum up my notes", "auto");
        (message["chat"], message["attach"]) = (json!(self.id), json!(true));
        self.f.client.send("chat_send", message).await;
    }

    async fn went_on(&self) {
        until("it went on", || { let c = store::chat(&self.id).unwrap(); c.messages.len() == 4 && c.messages[3].done.is_some() && idle() }).await;
    }
}

impl Drop for Crashed { fn drop(&mut self) { self.file = None; crate::shell::forget_owned(&self.id); wake::forget(&self.id); *USAGE.lock().unwrap() = Value::Null; } }

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_that_is_back_in_time_shows_what_goes_on() {
    let mut c = Crashed::new().await;
    let mut other = c.f.message("Sum up my notes", "auto");
    other["chat"] = json!(c.id);
    other["attach"] = json!(true);
    other["project"] = json!("wrong-project");
    c.f.client.send("chat_send", other).await;
    assert_eq!(c.f.client.next().await.0, "failed");
    c.attach().await;
    let (started, seen) = c.f.to("started").await;
    assert_eq!((&started["wake"], seen.contains(&"meanwhile".to_owned())), (&json!(true), false), "{seen:?}");
    assert_eq!(c.f.to("done").await.0["text"], "Your notes say one.");
    c.f.to("result").await;
    assert_eq!(c.f.sim.sends().len(), 2);
    let mode = store::chat(&c.id).unwrap().messages[3].receipt.as_ref().unwrap().mode;
    assert_eq!(mode, Permission::Auto, "in the mode its user chose there");
    c.attach().await;
    assert_eq!(c.f.client.next().await.0, "failed", "nothing of it goes on any more");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_resumed_task_cannot_recover_revoked_full_access() {
    let c = Crashed::with_mode("full_access").await;
    c.went_on().await;
    assert_eq!(store::chat(&c.id).unwrap().messages[3].receipt.as_ref().unwrap().mode, Permission::Ask);
}

/// Back too late, or with the user's next message only: what came meanwhile is told once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_app_that_is_back_late_hears_how_it_went() {
    let mut c = Crashed::new().await;
    c.went_on().await;
    c.attach().await;
    let (told, _) = c.f.to("meanwhile").await;
    assert_eq!(told["text"], "Your notes say one.");
    assert_eq!(c.f.to("result").await.1.iter().filter(|e| *e == "started").count(), 0);
    drop(c);

    let mut c = Crashed::new().await;
    c.went_on().await;
    for (text, tells) in [("And then?", true), ("And now?", false)] {
        c.f.sim.push(answer("5c0ffee1", "Nothing more."));
        let mut message = c.f.message(text, "auto");
        message["chat"] = json!(c.id);
        c.f.client.send("chat_send", message).await;
        let (_, seen) = c.f.to("done").await;
        assert_eq!(seen.contains(&"meanwhile".to_owned()), tells, "{seen:?}");
        c.f.to("result").await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_while_it_starts_again_ends_the_task() {
    let mut c = Crashed::new().await;
    let id = json!({ "chat": c.id });
    c.f.beside("chat_leave", id.clone()).await.unwrap();
    assert!(c.f.beside("chat_leave", id).await.is_err());
    tokio::time::sleep(Duration::from_millis(2_600)).await;
    assert!(idle() && c.f.sim.sends().len() == 1);
    c.attach().await;
    assert_eq!(c.f.client.next().await.0, "failed");
}
