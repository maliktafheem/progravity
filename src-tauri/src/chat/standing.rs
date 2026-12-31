//! Where each chat stands, said once for every place that shows it: the sidebar, the start page, the tray and
//! other apps. A chat that is not in the list is at rest.
use super::*;
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Is {
    /// Only the user can go on.
    You,
    /// The last reply failed, and the user has not seen that.
    Failed,
    /// The user paused it, or something did until they say Continue.
    Paused,
    Works,
    /// It goes on by itself, `until` if a time is known.
    Waits,
}

/// `why`: one line without its full stop.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Standing {
    pub is: Is,
    pub why: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<u64>,
}

/// What runs or is due for one chat, beside what its row says.
#[derive(Default)]
struct Live {
    asks: bool,
    replies: bool,
    agents: usize,
    commands: Vec<String>,
    /// Something looks whether its goal is met.
    proves: bool,
    /// Other work whose end wakes the chat: a check, a hook, a watched pull request.
    other: bool,
    held: Option<wake::Held>,
    /// It goes on by itself; true: when the usage limit resets.
    due: Option<bool>,
    /// What its next message waits for.
    behind: Option<String>,
}

fn some(n: usize, one: &str, many: &str) -> String { if n == 1 { one.into() } else { format!("{n} {many}") } }

/// `limit`: the usage limit holds what waits, until then once the reset is known.
fn of(c: &store::Row, live: &Live, pause: bool, limit: Option<Option<u64>>) -> Option<Standing> {
    let say = |is, why: String| Some(Standing { is, why, until: None });
    if live.asks || c.input.waits() { return say(Is::You, "Waits for your answer".into()); }
    if c.unresolved.is_some() { return say(Is::You, "It is not clear whether your message reached Gemini".into()); }
    if live.replies { return say(Is::Works, "Gemini works in it".into()); }
    match live.held {
        Some(wake::Held::Row) => return say(Is::You, "Gemini made no progress in its last replies. Continue lets it go on".into()),
        Some(wake::Held::Failed) => return say(Is::You, "The last reply did not finish. Continue lets it go on".into()),
        Some(wake::Held::Account) => return say(Is::You, "Another Google account is in use now. Continue lets it go on there".into()),
        Some(wake::Held::Paused) => return say(Is::Paused, "Continue lets it go on".into()),
        None => {}
    }
    if live.proves { return say(Is::Works, "Checks whether the goal is met".into()); }
    if live.agents > 0 { return say(Is::Works, some(live.agents, "A subagent works", "subagents work")); }
    if let [first, rest @ ..] = &live.commands[..] {
        return say(Is::Works, if rest.is_empty() { format!("A command runs: {}", first.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(120).collect::<String>()) } else { format!("{} commands run", rest.len() + 1) });
    }
    if live.due == Some(true) { return Some(Standing { is: Is::Waits, why: "Goes on when the usage limit resets".into(), until: limit.flatten() }); }
    if c.input.has_queue() {
        if pause || c.input.paused().is_some() { return say(Is::Paused, "A message waits here until you press Continue".into()); }
        if let Some(until) = limit { return Some(Standing { is: Is::Waits, why: "A message goes out when the usage limit resets".into(), until }); }
        return say(Is::Waits, live.behind.as_ref().map_or_else(|| "A message goes out when Gemini is free".into(), |why| format!("A message waits: {}", why.trim_end_matches('.'))));
    }
    if live.other { return say(Is::Waits, "Goes on when its background work ends".into()); }
    if live.due.is_some() { return say(Is::Waits, "Goes on in a moment".into()); }
    (c.unread && c.broke == Some(store::Broke::Failed)).then(|| Standing { is: Is::Failed, why: "Gemini stopped before it was done".into(), until: None })
}

/// Every chat of the user that is not at rest.
pub fn all() -> BTreeMap<String, Standing> {
    let mut live: HashMap<String, Live> = HashMap::new();
    {
        let runs = RUN.lock().unwrap();
        let (account, now) = (crate::accounts::pending_limit_turn(), Instant::now());
        for r in runs.iter().flatten().filter(|r| !r.harness && !r.snapshot) {
            let own = live.entry(r.worker.as_ref().map_or(&r.chat, |w| &w.parent).clone()).or_default();
            own.asks |= waiting_input(r.stop, r.asks.iter().any(|a| now < a.due), Some(r.turn) == account);
            own.replies |= r.worker.is_none();
            if let Some(why) = &r.folder.notice { live.entry(r.chat.clone()).or_default().behind = Some(why.clone()); }
        }
    }
    for id in late::chats() { live.entry(id).or_default().asks = true; }
    for (id, n) in crate::agents::at_work() { live.entry(id).or_default().agents = n; }
    for id in goal::looking() { live.entry(id).or_default().proves = true; }
    for id in crate::shell::background_chats() {
        let own = live.entry(id.clone()).or_default();
        own.commands = crate::shell::left_running(&id);
        own.other = true;
    }
    for (id, due) in crate::shell::news() {
        if !wake::follows(&id, false) { continue; }
        live.entry(id).or_default().due = Some(due.limit);
    }
    for (id, held) in wake::all_held() { live.entry(id).or_default().held = Some(held); }
    let (none, limit) = (Live::default(), interaction::holding().then(interaction::held_until));
    store::inspect_chats(|chats, pause| chats.iter().filter(|c| c.parent.is_none() && c.harness_run.is_none() && c.unread_file.is_none())
        .filter_map(|c| Some((c.id.clone(), of(c, live.get(&c.id).unwrap_or(&none), pause.is_some(), limit)?))).collect())
}

#[test]
fn the_most_pressing_state_of_a_chat_is_the_one_shown() {
    let row = |more: Value| -> store::Row {
        let mut row = json!({ "id": "c", "project": "p", "title": "", "updated": 1, "account_id": "default" });
        row.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(row).unwrap()
    };
    let is = |c: &store::Row, live: &Live, limit| of(c, live, false, limit).map(|s| (s.is, s.until));
    let rest = row(json!({}));
    assert_eq!(is(&rest, &Live::default(), None), None);
    // Each line adds what presses more than everything before it.
    let mut live = Live { due: Some(false), ..Default::default() };
    assert_eq!(is(&rest, &live, Some(Some(9))), Some((Is::Waits, None)));
    live.due = Some(true);
    assert_eq!(is(&rest, &live, Some(Some(9))), Some((Is::Waits, Some(9))));
    live.commands = vec!["python\n  train.py".into()];
    assert_eq!(of(&rest, &live, false, None).unwrap().why, "A command runs: python train.py");
    live.commands.push("npm test".into());
    assert_eq!(of(&rest, &live, false, None).unwrap().why, "2 commands run");
    live.agents = 1;
    assert_eq!(of(&rest, &live, false, None).unwrap().why, "A subagent works");
    live.held = Some(wake::Held::Paused);
    assert_eq!(is(&rest, &live, None), Some((Is::Paused, None)));
    live.held = Some(wake::Held::Row);
    assert_eq!(is(&rest, &live, None), Some((Is::You, None)));
    live.replies = true;
    assert_eq!(is(&rest, &live, None), Some((Is::Works, None)));
    assert_eq!(is(&row(json!({ "unresolved": "r1" })), &live, None), Some((Is::You, None)));
    live.asks = true;
    assert_eq!(of(&rest, &live, false, None).unwrap().why, "Waits for your answer");
    // A failure is said until it is seen; what the user stopped is no failure.
    let quiet = Live::default();
    assert_eq!(is(&row(json!({ "unread": true, "broke": "failed" })), &quiet, None), Some((Is::Failed, None)));
    assert_eq!(is(&row(json!({ "unread": false, "broke": "failed" })), &quiet, None), None);
    assert_eq!(is(&row(json!({ "unread": true, "broke": "stopped" })), &quiet, None), None);
}
