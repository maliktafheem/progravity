//! How many rounds of tool calls a reply has left. Google ends a reply after eleven and says so nowhere. Gemini ran into
//! that before it could close its plan and wrote a whole answer, and one more message had to ask for the rest: 23 of 25
//! plan reminders in three days, 7 of them only to close the plan of finished work. So the app counts, and a tool result says it.
use super::*;

const MOST: u32 = 11;
/// Calls of one round come within moments of each other. Before the next round Gemini reads the results.
const APART: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 3_000 });

#[derive(Default)]
pub(super) struct Rounds { count: u32, running: u32, last: Option<Instant>, said: u32 }

impl Rounds {
    fn starts(&mut self, arrived: Instant) {
        if self.running == 0 && self.last.is_none_or(|last| arrived.saturating_duration_since(last) > APART) { self.count += 1; }
        self.running += 1;
        self.last = self.last.max(Some(arrived));
    }

    /// The rounds that are left, once for each of the two before the last.
    fn ends(&mut self, now: Instant) -> Option<u32> {
        self.running = self.running.saturating_sub(1);
        self.last = Some(now);
        let left = MOST.checked_sub(self.count).filter(|left| matches!(left, 1 | 2) && self.said < self.count)?;
        self.said = self.count;
        Some(left)
    }

    /// The reply used them up. One less than all, since two quick rounds can count as one.
    pub(super) fn spent(&self) -> bool { self.count + 1 >= MOST }
}

pub(crate) fn starts(turn: u64, arrived: Instant) {
    if let Some(r) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.turn == turn) { r.rounds.starts(arrived); }
}

/// What Gemini reads with the result of a call that ended.
pub(crate) fn ends(turn: u64) -> Option<String> {
    let (left, chat, worker) = {
        let mut runs = RUN.lock().unwrap();
        let r = runs.iter_mut().flatten().find(|r| r.turn == turn)?;
        let left = r.rounds.ends(Instant::now())?;
        if r.harness || r.permission == Permission::Plan { return None; }
        (left, r.chat.clone(), r.worker.is_some())
    };
    // Only where the app itself sends the next message.
    (worker || crate::api::settings().wake_chats || goal::works(&chat)).then(|| note(left))
}

fn note(left: u32) -> String {
    format!("Google ends this reply after about {left} more round{} of tool calls. That ends only the reply, not the task, so \
        there is no hurry: Progravity sends you on at once and you get new rounds. Work as carefully as before. Never skip a \
        check, shorten the work or call a step completed to fit. Only if everything is already done and checked, send \
        update_plan with every step completed together with your last calls, and answer. Otherwise make sure \
        update_plan shows what is still open, go on working, and end with one sentence on where you are, not with an answer for the whole task.", if left == 1 { "" } else { "s" })
}

#[test]
fn a_reply_hears_twice_that_its_rounds_run_out() {
    let start = Instant::now();
    let at = |ms: u64| start + Duration::from_millis(ms);
    let mut r = Rounds::default();
    let mut said = vec![];
    for round in 0..12u64 {
        let t = round * 10_000;
        // Two calls together, the first of which runs for longer than the pause between rounds.
        r.starts(at(t));
        r.starts(at(t + 60));
        said.extend(r.ends(at(t + 100)));
        // One more of the same round comes late.
        r.starts(at(t + 4_000));
        said.extend(r.ends(at(t + 4_100)));
        said.extend(r.ends(at(t + 5_000)));
    }
    assert_eq!((r.count, r.spent(), said), (12, true, vec![2, 1]));
    assert!(!Rounds { count: 9, ..Default::default() }.spent());
    assert!(note(1).contains("about 1 more round of") && note(2).contains("about 2 more rounds of"));
}
