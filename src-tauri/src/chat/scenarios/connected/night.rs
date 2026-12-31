//! A night of work with the real queue, bridge and simulator. Only the command processes are virtual.
use super::*;
use tokio::time::{advance, sleep};
include!("../known.rs");

// The other half of the adapter's cancel/prompt test: the actual queued item still
// owns its attachment when the adapter tries to steer it.
#[tokio::test(start_paused = true)]
async fn words_before_the_start_are_refused_and_the_app_sends_both() {
    crate::attach::init_for_test();
    let mut f = Front::new().await;
    let file = f.client.call("file_add", json!({"name":"pixel.png","data":PIXEL,"last":true})).await.unwrap();
    let mut message = f.message("Read this", "ask");
    message["files"] = json!([file["attachment"]]);
    interaction::hold_at_limit();
    f.client.send("chat_send", message).await;
    let queued = f.to("queued").await.0;
    sleep(Duration::from_millis(200)).await;
    let result = f.beside("chat_steer", json!({"chat":queued["chat"],"text":"and summarize"})).await;
    f.beside("chat_stop", json!({"chat":queued["chat"],"queued":queued["queued"]})).await.unwrap();
    interaction::clear_hold(&f.scene.app);
    assert_eq!(result.unwrap_err()["code"], "gone");
    // Its program keeps the message and the picture for the next one (bin/progravity-cli/acp.rs).
    assert_eq!(f.to("failed").await.0["message"], "The queued turn was removed before it started.");
    assert!(f.sim.sends().is_empty());
}

#[derive(Debug, Clone, Copy)]
enum Event { Jobs(usize), Limit(bool), Steer, Queue, Account, Sleep, Stop, Crash, Drop, Restart, Silent, Relay, Late, Agent, Disk }

#[tokio::test(start_paused = true)]
async fn night_run() {
    let range = std::env::var("PROGRAVITY_SEEDS").unwrap_or_else(|_| "1..=1".into());
    let (first, last) = range.split_once("..=").expect("Use PROGRAVITY_SEEDS=1..=20");
    let (first, last) = (first.parse::<u64>().unwrap(), last.parse::<u64>().unwrap());
    assert!(first <= last);
    for seed in first..=last { play(seed).await; }
}

async fn play(seed: u64) {
    use Event::*;
    let mut events = [Jobs(6), Jobs(5), Jobs(5), Jobs(4), Jobs(5), Limit(true), Limit(false),
        Steer, Queue, Account, Sleep, Stop, Crash, Drop, Restart, Silent, Relay, Late, Agent, Disk];
    let mut rng = seed;
    for i in (1..events.len()).rev() {
        rng = rng.wrapping_mul(6364136223846793005).wrapping_add(1);
        events.swap(i, (rng >> 32) as usize % (i + 1));
    }
    let mut f = Front::new().await;
    f.sim.pause_wall_time();
    let _settings = crate::api::test_settings(|s| {
        s.local_bridge_allow_full_access = true;
        s.go_on_after_limit = true;
    });
    let mut jobs = 0;
    let mut file = f.scene._dir.path().join("chats.json");
    for (i, &event) in events.iter().enumerate() {
        // libtest prints captured output only on failure. Keep the tail, never prompts or frames.
        eprintln!("seed {seed}, event {}: {:?}", i + 1, &events[i.saturating_sub(3)..=i]);
        let before = f.sim.sends().len();
        let prompt = format!("Request {i:02}.");
        // ACP opens a new connection per prompt. An idle pipe closes after twenty minutes.
        if matches!(event, Jobs(_) | Limit(true) | Late) {
            f.client = TestClient::new(&f.scene.app).await;
        }
        match event {
            Jobs(count) => {
                for n in jobs + 1..=jobs + count {
                    f.sim.push(calls_then(&f.title, &[("exec_command", json!({"cmd":format!("echo night-{n}"),"background":true}))], &format!("Started {n}.")));
                }
                f.sim.push(answer(CONV, "All finished."));
                f.send(&prompt, "full_access").await;
                let chat = f.to("queued").await.0["chat"].as_str().unwrap().to_owned();
                let mut next = jobs + 1;
                let mut held_silently = false;
                loop {
                    let (kind, data) = f.client.next().await;
                    match kind.as_str() {
                        "tool" => {
                            assert_eq!(data["ok"], true);
                            assert_eq!(data["args"]["cmd"], format!("echo night-{next}"));
                            next += 1;
                        }
                        "result" => {
                            if data["text"] == "All finished." { break; }
                            assert_eq!(data["text"], format!("Started {}.", jobs + count));
                            assert!(crate::shell::untold(&chat, &format!("night-{}", jobs + count)));
                            assert!(!held_silently);
                            held_silently = true;
                            let mut resume = f.message("Continue", "full_access");
                            resume["chat"] = json!(chat);
                            f.client.send("chat_send", resume).await;
                        }
                        "started" => assert_eq!(data["mode"], "full_access", "it goes on as its user chose"),
                        "approval" => panic!("asked in full access: {}", data["ask"]),
                        "failed" => panic!("job {next} failed: {}", data["code"]),
                        _ => {}
                    }
                }
                assert_eq!(held_silently, count == 6 && KNOWN_FAULTS.contains(&"A12-01"), "A12-01");
                assert_eq!(next, jobs + count + 1);
                let sends = f.sim.sends();
                assert_eq!(sends.len(), before + count + 1);
                for (k, send) in sends[before + 1..].iter().enumerate() {
                    assert_eq!(send.prompt.matches(&format!("[command-night-{}]", jobs + k + 1)).count(), 1);
                }
                jobs += count;
                crate::shell::forget_owned(&chat);
            }
            Limit(known) => {
                let reset = store::now() + 1_800_000;
                f.sim.set_usage(sim::usage(100, known.then_some(reset)));
                if known {
                    f.sim.push(answer(CONV, LIMIT_TEXT));
                    f.sim.push(answer(CONV, "After reset."));
                    f.send(&prompt, "auto").await;
                    f.to("queued").await;
                    until("reset time", || interaction::held_until() == Some(reset)).await;
                    f.sim.set_usage(sim::usage(3, None));
                    advance(Duration::from_secs(1900)).await;
                    let result = f.to("result").await.0;
                    let (reply, report) = result["text"].as_str().unwrap().split_once("\n\n**This took ").unwrap();
                    assert!(reply == "After reset." && report.contains("for the usage limit"), "{reply}|{report}");
                } else {
                    // Keep a real user message in the queue when the first usage read has no time.
                    f.sim.push(gated(CONV, REPLY, "usage", LIMIT_TEXT));
                    f.sim.push(answer(CONV, "After reset."));
                    let start = f.scene.start(None, &prompt, Permission::Auto);
                    let (chat, turn) = (start.chat.clone(), start.turn);
                    let running = f.scene.spawn(start);
                    until("usage gate", || f.sim.waiting_at("usage")).await;
                    interaction::queue_message(turn, "After the limit").unwrap();
                    f.sim.open("usage");
                    running.await.unwrap();
                    f.sim.set_usage(sim::usage(100, Some(reset)));
                    advance(Duration::from_secs(600)).await;
                    sleep(Duration::from_secs(1)).await;
                    assert_eq!(f.sim.sends().len(), before + 1);
                    f.sim.set_usage(sim::usage(3, None));
                    advance(Duration::from_secs(1300)).await;
                    sleep(Duration::from_secs(1)).await;
                    until("the queued message ran", || idle() && f.sim.sends().len() == before + 2).await;
                    assert!(f.sim.sends()[before + 1].prompt.contains("After the limit"));
                    assert_eq!(reply_text(&store::chat(&chat).unwrap()), "After reset.");
                }
                assert_eq!(f.sim.sends().len(), before + 2);
                interaction::clear_hold(&f.scene.app);
            }
            Steer | Queue | Account | Stop | Crash | Restart | Disk => {
                let gate = match event {
                    Steer => "steer", Queue => "queue", Account => "switch", Stop => "stop",
                    Crash => "crash", Restart => "restart", _ => "disk",
                };
                f.sim.push(gated(CONV, REPLY, gate, "Finished."));
                let started = f.scene.start(None, &prompt, Permission::Auto);
                let (chat, turn) = (started.chat.clone(), started.turn);
                let task = f.scene.spawn(started);
                until("partial answer", || f.sim.waiting_at(gate)).await;
                let mut saved = None;
                let state = f.scene.app.state::<crate::server::Shared>().inner().clone();
                let mut account = None;
                match event {
                    Steer => {
                        interaction::steer_message(turn, "Follow up").unwrap();
                        f.sim.push(answer(CONV, "Second."));
                    }
                    Queue | Account => {
                        interaction::queue_message(turn, "Follow up").unwrap();
                        f.sim.push(answer(CONV, "Second."));
                        if matches!(event, Account) {
                            account = Some(std::mem::replace(&mut state.lock().unwrap().saved.account.id, "another".into()));
                        }
                    }
                    Restart => {
                        saved = Some(store::copy_for_test(&file, &f.scene._dir.path().join("restart")));
                        chat_stop(Some(turn));
                    }
                    Crash => {
                        f.sim.push(answer(CONV, "Went on."));
                        interrupt_page(Page::MAIN);
                    }
                    Stop => { chat_stop(Some(turn)); }
                    Disk => store::refuse_saves_for_test(&file, true),
                    _ => unreachable!(),
                }
                f.sim.open(gate);
                task.await.unwrap();
                if let Some(original) = account {
                    until("account change visible", || paused(&chat).is_some()).await;
                    assert_eq!(f.sim.sends().len(), before + 1);
                    state.lock().unwrap().saved.account.id = original;
                    store::resume_queue(None).unwrap();
                    interaction::wake_queue();
                }
                if let Some(saved) = saved {
                    file = saved;
                    store::load(file.clone()).unwrap();
                    assert!(listed_interrupted().contains(&chat));
                    f.sim.push(answer(CONV, "Resumed."));
                    f.scene.send(Some(&chat), "Resume", Permission::Auto).await;
                    assert!(!listed_interrupted().contains(&chat));
                    store::close();
                    store::load(file.clone()).unwrap();
                    assert_eq!(reply_text(&store::chat(&chat).unwrap()), "Resumed.");
                }
                if matches!(event, Disk) {
                    store::refuse_saves_for_test(&file, false);
                    assert_eq!(reply_text(&store::chat(&chat).unwrap()), "Finished.");
                }
                if matches!(event, Queue | Account | Steer) {
                    until("next reply", || idle() && f.sim.sends().len() > before + 1).await;
                    let c = store::chat(&chat).unwrap();
                    assert_eq!(c.messages.len(), 4);
                    assert_eq!(c.messages[0].text, prompt);
                    assert_eq!(c.messages[2].text, "Follow up");
                    assert_eq!(reply_text(&c), "Second.");
                }
                if matches!(event, Stop | Crash) {
                    let c = store::chat(&chat).unwrap();
                    assert_eq!(c.messages[1].error.as_deref(), Some(if matches!(event, Stop) { STOPPED } else { gemini::PAGE_FAILED }));
                    // The page's end is not the user's: the reply goes on by itself. Their Stop stays one.
                    if matches!(event, Crash) {
                        until("the reply went on", || idle() && f.sim.sends().len() == before + 2).await;
                        assert_eq!(reply_text(&store::chat(&chat).unwrap()), "Went on.");
                    }
                }
            }
            Sleep => {
                let start = store::now();
                advance(Duration::from_secs(8 * 3600)).await;
                assert!(store::now() >= start + 28_800_000);
            }
            Silent => {
                f.sim.push(silence(CONV, REPLY));
                f.sim.push(answer(CONV, "Recovered."));
                let c = f.scene.send(None, &prompt, Permission::Auto).await;
                assert_eq!(reply_text(&c), "Recovered.");
                assert_eq!(c.messages.len(), 2);
                assert_eq!(f.sim.sends().len(), before + 2);
            }
            Drop => {
                f.sim.push(Reply::Stream(vec![Downlink::new().chunk(&[frame().model(sim::MODEL).text("Partial")]), Ev::Fail("the page dropped the stream".into())]));
                let c = f.scene.send(None, &prompt, Permission::Auto).await;
                assert!(c.messages[1].error.is_some());
                assert_eq!(f.sim.sends().len(), before + 1);
            }
            Relay => {
                let state = f.scene.app.state::<crate::server::Shared>().inner().clone();
                state.lock().unwrap().live[0].origin = None;
                let relay = crate::server::test_relay(&state, 0);
                state.lock().unwrap().read_tools_ago(0, Duration::from_secs(301));
                f.sim.leave_unread(1);
                f.sim.push(answer(CONV, "Connected."));
                let warmed = f.sim.warmed().len();
                let task = f.scene.spawn(f.scene.start(None, &prompt, Permission::Auto));
                until("list requested", || f.sim.warmed().len() > warmed).await;
                drop(relay);
                sleep(Duration::from_secs(13)).await;
                assert_eq!(f.sim.sends().len(), before);
                let _relay = crate::server::test_relay(&state, 0);
                task.await.unwrap();
                state.lock().unwrap().live[0].origin = Some("https://sim.invalid".into());
            }
            Late => {
                let _window = Window::short();
                f.sim.push(calls_then(&f.title, &[("edit_file", edit())], "Waiting."));
                f.send(&prompt, "ask").await;
                let chat = f.to("queued").await.0["chat"].clone();
                let ask = f.to("approval").await.0["ask"]["id"].clone();
                until("late approval", idle).await;
                assert_eq!(f.notes(), "first line\n");
                f.sim.push(answer(CONV, "Applied."));
                f.beside("chat_approve", json!({"chat":chat,"id":ask,"allow":true})).await.unwrap();
                assert_eq!(f.to("result").await.0["text"], "Applied.");
                assert_eq!(f.notes(), "changed\n");
            }
            Agent => {
                let state = f.scene.app.state::<crate::server::Shared>().inner().clone();
                let _relays = [0,1].map(|n| crate::server::test_relay(&state, n));
                let _off = crate::api::test_settings(|s| s.wake_chats = false);
                f.sim.push(answer(CONV, "Delegating."));
                f.sim.push(answer("5c0ffee9", "Checked."));
                let parent = f.scene.send(None, &prompt, Permission::Auto).await;
                let job = agents::test_start(&f.scene.app, &parent.id, &f.scene.project, "Check notes", Permission::Auto, sim::MODEL);
                let dispatcher = tokio::spawn(agents::run(f.scene.app.clone()));
                until("worker done", || agents::test_job(&job).unwrap().finished.is_some()).await;
                dispatcher.abort();
                assert_eq!(agents::test_job(&job).unwrap().status, agents::Status::Done);
                agents::test_clear();
                crate::shell::forget_owned(&parent.id);
            }
        }
        until("resources returned", idle).await;
        let h = super::super::held(&f.sim);
        assert_eq!((h.page_streams, h.run_slots, h.page_slots, h.in_flight), (0, 0, 0, 0));
        assert_eq!(f.sim.unused(), 0);
        assert!(!interaction::holding());
        assert!(!interaction::has_queue(), "an input has neither run nor been accounted for");
        if !matches!(event, Silent | Sleep) { assert_eq!(sent(&f.sim, &prompt), 1); }
    }
    assert_eq!(jobs, 25);
}
