//! A long history for tests and for `measure`, in the forms real 1.0.x files have.
use serde_json::{json, Value};
use std::path::Path;

/// An id as the app makes them, the same one for the same number.
pub(crate) fn id(kind: char, n: usize) -> String { format!("{kind}{n:011}") }

/// Text of about this many bytes that differs from place to place.
fn words(seed: usize, bytes: usize) -> String {
    const WORDS: [&str; 16] = ["project", "überall", "\"quoted\"", "file.rs", "returns", "the", "chat", "東京", "saved", "line\nbreak", "and", "path\\to", "value", "tested", "again", "slowly"];
    let (mut text, mut n) = (String::with_capacity(bytes + 16), seed.wrapping_mul(2_654_435_761) + 1);
    while text.len() < bytes { n = n.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407); text.push_str(WORDS[(n >> 33) % 16]); text.push(' '); }
    text
}

/// A turn: what the user asked and Gemini's reply. `old`: as the first versions saved it.
fn turn(chat: usize, n: usize, old: bool, weight: usize) -> [Value; 2] {
    let (seed, time) = (chat * 1000 + n, 1_760_000_000_000_u64 + (chat * 1_000_000 + n * 60_000) as u64);
    let blocks = json!([{ "t": "p", "c": [{ "s": words(seed, weight / 2) }] }, { "t": "ul", "items": [[{ "s": words(seed + 1, 60) }], [{ "s": "two", "b": true }]] },
        { "t": "code", "lang": "rust", "s": words(seed + 2, weight / 3) }]);
    if old { return [json!({ "role": "user", "text": words(seed + 3, 120) }), json!({ "role": "gemini", "blocks": blocks, "error": null })]; }
    let tools = json!([
        { "name": "read_file", "args": { "path": format!("src/{seed}.rs") }, "ok": true, "summary": "120 lines", "time": time },
        { "name": "edit_file", "args": { "path": format!("src/{seed}.rs") }, "ok": true, "summary": "+3 −1", "detail": words(seed + 4, weight / 3), "time": time },
    ]);
    [json!({ "time": time, "role": "user", "text": words(seed + 3, 200), "mode": "Hydrogen", "files": [{ "name": "a.png", "size": 12, "image": true }] }),
     json!({ "time": time, "done": time + 40_000, "id": id('m', seed), "role": "gemini", "blocks": blocks, "format": 2, "tools": tools, "tokens": 900 + n,
        "receipt": { "mode": "auto", "input_sha256": "ab".repeat(32), "delivery": "delivered", "attempts": [{ "at_ms": time, "mode": "auto", "model": { "mode": "Hydrogen", "level": "High" },
            "connector": "verified", "prompt_sha256": "cd".repeat(32), "attachment_sha256": [], "conversation_path": format!("/app/{chat:016x}"), "evidence": "reply", "tools_before": 0 }] } })]
}

/// chats.json with `chats` chats of `messages` messages, each reply of about `weight` bytes: every fourth
/// chat in the oldest form still read, every tenth with a subagent's chat, every seventh with older
/// messages in recall (`recall` writes those).
pub(crate) fn history(chats: usize, messages: usize, weight: usize) -> Value {
    let project = |n: usize| json!({ "id": id('p', n), "name": format!("Project {n}"), "path": format!("/work/{n}"), "from_an_older_version": true });
    let mut all = Vec::with_capacity(chats);
    for n in 0..chats {
        let old = n % 4 == 3;
        let messages: Vec<Value> = (0..messages / 2).flat_map(|m| turn(n, m, old, weight)).collect();
        let mut chat = json!({ "id": id('c', n), "project": id('p', n % 5), "title": format!("Chat {n}: {}", words(n, 30).replace('\n', " ")), "url": format!("/app/{n:016x}"),
            "updated": 1_760_000_000_000_u64 + (n * 1000) as u64, "messages": messages });
        if !old {
            let more = json!({ "title_source": "gemini", "pinned": n % 50 == 0, "archived": n % 9 == 0, "prompt_version": 19, "account_id": "default", "previous_urls": [format!("/app/f{n:015x}")],
                "hollow_token": "t".repeat(300), "last_seen_at": 5, "reply_finished_at": if n % 11 == 0 { 9 } else { 4 }, "input": { "queue": [], "steering": [], "paused": null, "request": null } });
            chat.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            if n % 7 == 0 { chat["recall_archived"] = json!(3); chat["goal"] = json!("The first goal"); }
            if n % 10 == 1 { chat["parent"] = json!(id('c', n - 1)); chat["project"] = json!(id('p', (n - 1) % 5)); }
        }
        all.push(chat);
    }
    json!({ "saved_by": "1.0.12", "projects": (0..5).map(project).collect::<Vec<_>>(), "chats": all })
}

/// The older messages that [`history`] says its chats have.
pub(crate) fn recall(root: &Path, history: &Value) {
    for chat in history["chats"].as_array().unwrap() {
        for i in 0..chat["recall_archived"].as_u64().unwrap_or(0) {
            let dir = root.join("recall").join(chat["id"].as_str().unwrap());
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(format!("{i}.json")), json!({ "role": "user", "text": format!("older {i}") }).to_string()).unwrap();
        }
    }
}

/// Memory of this process that nothing shares, in MB.
#[cfg(target_os = "linux")]
fn private_mb() -> f64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap();
    status.lines().find_map(|l| l.strip_prefix("RssAnon:")).and_then(|l| l.trim().split(' ').next()?.parse::<f64>().ok()).unwrap() / 1024.0
}

/// Numbers for one size: `PROGRAVITY_MEASURE=300 cargo test --profile fast-release measure -- --ignored --nocapture`.
/// With `PROGRAVITY_MEASURE_DIR` the folder stays, and a second run measures a start of its own process on it.
#[cfg(target_os = "linux")]
#[test]
#[ignore]
fn measure() {
    use std::time::Instant;
    let _store = super::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let chats: usize = std::env::var("PROGRAVITY_MEASURE").ok().and_then(|n| n.parse().ok()).unwrap_or(300);
    let messages = if chats > 1000 { 20 } else { 200 };
    let own = crate::test_dir::test_dir();
    let dir = std::env::var_os("PROGRAVITY_MEASURE_DIR").map_or_else(|| own.path().to_owned(), std::path::PathBuf::from);
    let path = dir.join("chats.json");
    if !path.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        let history = history(chats, messages, 1100);
        std::fs::write(&path, history.to_string()).unwrap();
        recall(&dir, &history);
    }
    #[cfg(target_env = "gnu")]
    unsafe { extern "C" { fn malloc_trim(pad: usize) -> i32; } malloc_trim(0); }
    println!("{chats} chats, {messages} messages, chats.json {:.1} MB, process before {:.1} MB", std::fs::metadata(&path).unwrap().len() as f64 / 1e6, private_mb());
    let time = |what: &str, act: &mut dyn FnMut()| { let at = Instant::now(); act(); println!("{what}: {:.1} ms, process {:.1} MB", at.elapsed().as_secs_f64() * 1e3, private_mb()); };
    time("first start", &mut || super::load(path.clone()).unwrap());
    time("second start", &mut || super::load(path.clone()).unwrap());
    let one = id('c', chats - 4);
    let reply = super::chat(&one).unwrap().messages.last().unwrap().id.clone();
    let step = |i: usize| json!({ "name": "exec_command", "args": { "cmd": format!("npm test {i}") }, "ok": true, "summary": "exit 0", "detail": words(i, 400) });
    time("one step saved, the first", &mut || super::add_step(&one, &reply, step(0), 10, None).unwrap());
    let at = Instant::now();
    for i in 1..11 { super::add_step(&one, &reply, step(i), 10, None).unwrap(); }
    println!("one step saved, mean of ten: {:.1} ms", at.elapsed().as_secs_f64() * 100.0);
    time("the list", &mut || assert!(!super::chat_list().is_empty()));
    time("another chat opened", &mut || assert!(super::chat(&id('c', 4)).is_some()));
    time("the end of the app", &mut || super::close());
    time("a third start", &mut || super::load(path.clone()).unwrap());
    if let Ok(index) = std::fs::metadata(dir.join("history/index.json")) { println!("index {:.0} KB", index.len() as f64 / 1e3); }
}

#[test]
#[ignore = "disk timing"]
fn measure_step_cost() {
    let _store = super::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    for weight in [850, 12100, 37000, 155000] {
        let own = crate::test_dir::test_dir();
        let path = own.path().join("chats.json");
        let mut data = history(1, 200, weight);
        let reply = &mut data["chats"][0]["messages"][199];
        reply.as_object_mut().unwrap().remove("done");
        let msg = reply["id"].as_str().unwrap().to_string();
        recall(own.path(), &data);
        std::fs::write(&path, data.to_string()).unwrap();
        super::load(path).unwrap();
        let one = id('c', 0);
        let size = super::files::file(&own.path().join("history"), &one).metadata().unwrap().len();
        let mut samples = Vec::new();
        for i in 0..21 {
            let step = json!({"name":"exec_command","args":{"cmd":"npm test"},"ok":true,"detail":words(i,400)});
            let at = std::time::Instant::now();
            super::add_step(&one, &msg, step, 10, None).unwrap();
            samples.push(at.elapsed().as_micros());
        }
        samples.sort_unstable();
        println!("{size} bytes: median {} us, p90 {} us, max {} us", samples[10],samples[18],samples[20]);
        super::close();
    }
}
