//! Bind a tool request to the running turn that made it, using that turn's own processSession
//! announcements. OAuth identifies the entry. Gemini MCP requests carry no page, conversation or
//! reply ID, so a call is tied to a turn only when the evidence leaves exactly one possibility:
//! the entry's own turn announced it and no other running or recently stopped turn could have.
pub(crate) mod channel;

use crate::{
    gemini::{Page, PAGES},
    log, server,
};
use std::{
    collections::{HashMap, VecDeque},
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};

const LEAD: Duration = Duration::from_secs(25);
pub(crate) const LAG: Duration = Duration::from_millis(2500);
/// While several turns run, a call that its own turn announced still waits this long, in case another turn's
/// announcement comes late. None did: 100 calls of Neon and Helium, two and three chats at once, were all announced
/// before they came, the closest by 403 ms (live 2026-12-31). Whatever is unclear by then has the whole lag.
const LATE: Duration = Duration::from_millis(500);
const MAX_ANNOUNCEMENTS: usize = 1024;
/// How long an entry takes no call after a turn on it ended before its reply finished, with an
/// announced call that never arrived. Gemini sets no known limit on how late such a call can
/// come; this is a trial bound to measure live, with a call held across Stop.
pub(crate) const OWED_FOR: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Page(Page),
    Hollow(u64),
    Nobody,
}

#[derive(Default)]
struct Slot {
    generation: u64,
    /// The one entry this slot's turn uses. Only calls through it can be this turn's.
    entry: Option<usize>,
    attempt: Option<Attempt>,
    retired: VecDeque<String>,
}

#[derive(Default)]
struct Attempt {
    sent: Option<Instant>,
    conversation: Option<String>,
    #[cfg_attr(not(test), allow(dead_code))]
    path_confirmed: bool,
    reply: Option<String>,
    /// Replies this attempt already moved past: a confirmed card continues the turn as a new
    /// reply on a new stream, and an earlier one must never count again.
    earlier: Vec<String>,
    last_position: Option<(u64, usize)>,
    last_counter: Option<u64>,
    announcements: VecDeque<Announcement>,
    /// For the log: calls announced, and those of them that were earlier steps told again after a card.
    announced: usize,
    replayed: usize,
    gap: bool,
}

struct Announcement {
    at: Instant,
    entry: usize,
    /// Its call came, or it stands for none.
    spent: bool,
    /// Gemini has its result.
    over: bool,
}

static SLOTS: Mutex<[Slot; PAGES]> = Mutex::new(
    [const {
        Slot {
            generation: 0,
            entry: None,
            attempt: None,
            retired: VecDeque::new(),
        }
    }; PAGES],
);

/// Per entry: until when it takes no call, because a turn on it ended unfinished with an
/// announced call still unaccounted for. Locked after `SLOTS` and `HOLLOW_SLOTS`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Debt { until: Instant, mode: crate::chat::Permission }
static OWED: Mutex<[Option<Debt>; server::MAX_ENTRIES]> = Mutex::new([None; server::MAX_ENTRIES]);
/// A late call could have come through a different, more permissive entry.
pub(crate) fn check_mode(mode: crate::chat::Permission) -> Result<(), String> {
    let now = Instant::now();
    if OWED.lock().unwrap().iter().flatten().any(|d| d.until > now && d.mode.rank() < mode.rank()) {
        return Err("A stopped reply may still have a call in flight. Call it again in a few seconds.".into());
    }
    Ok(())
}

/// How long an announced call may still be on its way once Google has stopped the reply that made it.
const STOPPED_SETTLES: Duration = Duration::from_secs(5);
/// Per entry: until when the turn now on it can still make a call, once Google has stopped its reply. Locked last.
static STOPPED: Mutex<[Option<Instant>; server::MAX_ENTRIES]> = Mutex::new([None; server::MAX_ENTRIES]);
/// Google has stopped the reply on `entry` (`hollow::close_stream`): it makes no new call any more. The turn may have
/// ended here before this word or may still end after it, so what is written down gets shorter, and `settles` knows.
pub(crate) fn stopped(entry: usize) {
    let until = Instant::now() + STOPPED_SETTLES;
    STOPPED.lock().unwrap()[entry] = Some(until);
    if let Some(owed) = &mut OWED.lock().unwrap()[entry] { owed.until = until.min(owed.until); }
    if let Some(Ended { rests: Some(rests), .. }) = &mut ENDED.lock().unwrap()[entry] { *rests = until.min(*rests); }
}
/// Until when a call of the unfinished turn that ends on `entry` now can still come.
fn settles(entry: usize, now: Instant) -> Instant { STOPPED.lock().unwrap()[entry].unwrap_or(now + OWED_FOR) }
/// Wait until `entry` takes calls again, so that a message does not go out only to have its calls refused.
pub(crate) async fn takes_calls(entry: usize) {
    loop {
        let until = OWED.lock().unwrap()[entry].map(|d| d.until).filter(|&until| until > Instant::now());
        let Some(until) = until else { return };
        tokio::time::sleep_until(until.into()).await;
    }
}
/// Wakes single-turn `lookup()` calls immediately when a new announcement is recorded instead of polling every 50 ms.
static ANNOUNCED: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);

/// Forget every owed entry. Test-only: a scenario that stops a turn mid-call leaves its entry
/// owed for `OWED_FOR`, and the next scenario on that entry must not inherit it.
#[cfg(test)]
pub(crate) fn forget_owed() {
    *OWED.lock().unwrap() = [None; server::MAX_ENTRIES];
    *STOPPED.lock().unwrap() = [None; server::MAX_ENTRIES];
    *ENDED.lock().unwrap() = [None; server::MAX_ENTRIES]; // nor rest because that turn was cut off
}

/// Mark the entries this attempt announced calls through, but whose calls never arrived, as owed.
fn owe(attempt: &Attempt, now: Instant, mode: crate::chat::Permission) {
    let mut owed = OWED.lock().unwrap();
    for a in attempt.announcements.iter().filter(|a| !a.spent) {
        let until = settles(a.entry, now);
        let slot = &mut owed[a.entry];
        let mut debt = Debt { until, mode };
        if let Some(old) = slot.filter(|d| d.until > now) {
            debt.until = debt.until.max(old.until);
            if old.mode.rank() < mode.rank() { debt.mode = old.mode; }
        }
        *slot = Some(debt);
        log::add(format!(
            "binding: {} owed for {} s: a call announced before the turn ended never arrived",
            server::name(a.entry),
            until.saturating_duration_since(now).as_secs()
        ));
    }
}

/// Per entry: when the last turn on it ended, and until when it rests if Gemini had not finished its reply then.
/// Locked after `HOLLOW_SLOTS`, and never together with `OWED`.
static ENDED: Mutex<[Option<Ended>; server::MAX_ENTRIES]> = Mutex::new([None; server::MAX_ENTRIES]);

#[derive(Clone, Copy, Debug)]
struct Ended {
    at: Instant,
    rests: Option<Instant>,
}

fn ended(entry: Option<usize>, finished: bool, now: Instant) {
    if let Some(entry) = entry.filter(|&e| e < server::MAX_ENTRIES) {
        ENDED.lock().unwrap()[entry] = Some(Ended { at: now, rests: (!finished).then(|| settles(entry, now)) });
    }
}

/// How much longer `entry` should start no new turn of its own choosing. A turn that ended
/// before Gemini finished its reply (Stop, cancel, a stream error) may still have a call coming
/// that its capture never saw announced, so nothing is owed for it; if the next turn on the
/// entry announced a call just then, that late call would bind to the next turn. An owed entry
/// waits until its owed time ends.
fn unsettled(ended: Option<Ended>, owed_until: Option<Instant>, now: Instant) -> Option<Duration> {
    // Even a confirmed stop only shortens the call gate. A different turn
    // choosing from the pool skips this entry for the full minute.
    [ended.and_then(|e| e.rests.map(|_| e.at + OWED_FOR)), owed_until]
        .into_iter()
        .flatten()
        .max()
        .filter(|&until| until > now)
        .map(|until| until - now)
}

fn rank(
    entries: &[usize],
    ended: &[Option<Ended>; server::MAX_ENTRIES],
    owed: &[Option<Instant>; server::MAX_ENTRIES],
    now: Instant,
) -> Result<Vec<usize>, Duration> {
    let mut settled = Vec::new();
    let mut waits = Vec::new();
    for &e in entries.iter().filter(|&&e| e < server::MAX_ENTRIES) {
        match unsettled(ended[e], owed[e], now) {
            Some(wait) => waits.push(wait),
            None => settled.push(e),
        }
    }
    if settled.is_empty() {
        return Err(waits.into_iter().min().unwrap_or_default());
    }
    // The entry idle longest first, one never used before any other: a call Gemini holds
    // longer than any bound then finds no turn on its entry, and is refused for want of an owner.
    settled.sort_by_key(|&e| ended[e].map(|x| x.at));
    Ok(settled)
}

/// Order the free entries a new subagent turn may take, best first. Entries still settling after
/// an unfinished turn are left out; `Err` holds the shortest wait when every one of them is.
pub(crate) fn rank_for_new_turn(entries: &[usize], now: Instant) -> Result<Vec<usize>, Duration> {
    let ended = *ENDED.lock().unwrap();
    let owed = OWED.lock().unwrap().map(|d| d.map(|d| d.until));
    rank(entries, &ended, &owed, now)
}

static HOLLOW_SLOTS: LazyLock<Mutex<HashMap<u64, Slot>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Dedicated binding capture for a single hollow-origin `processSession` stream.
/// Isolated from `SLOTS[Page]` so concurrent hollow streams and real Gemini pages
/// never collide.
#[derive(Clone, Copy)]
pub(crate) struct HollowCapture {
    stream_id: u64,
    generation: u64,
}

impl HollowCapture {
    /// `entry` is the one entry this turn's prompt mentions; `None` lets it take no call.
    pub fn open(stream_id: u64, entry: Option<usize>) -> Self {
        if let Some(entry) = entry { STOPPED.lock().unwrap()[entry] = None; }
        let mut slots = HOLLOW_SLOTS.lock().unwrap();
        let slot = slots.entry(stream_id).or_default();
        slot.retire();
        slot.generation += 1;
        slot.entry = entry;
        slot.attempt = Some(Attempt::default());
        Self {
            stream_id,
            generation: slot.generation,
        }
    }

    fn with_slot(self, f: impl FnOnce(&mut Slot)) {
        let mut slots = HOLLOW_SLOTS.lock().unwrap();
        if let Some(slot) = slots.get_mut(&self.stream_id) {
            if slot.generation == self.generation && slot.attempt.is_some() {
                f(slot);
            }
        }
    }

    pub fn begin(self, sent: Instant, path: Option<&str>) {
        self.with_slot(|slot| {
            let gap = slot.attempt.as_ref().unwrap().gap;
            slot.retire();
            slot.attempt = Some(Attempt {
                sent: path
                    .is_none_or(|p| conversation_from_path(p).is_some())
                    .then_some(sent),
                conversation: path.and_then(conversation_from_path).map(String::from),
                path_confirmed: path.is_some(),
                gap,
                ..Attempt::default()
            });
        });
    }

    pub fn record(self, sent: Instant, at: Instant, record: channel::Record<'_>) {
        self.with_slot(|slot| {
            if slot
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.sent == Some(sent))
            {
                slot.record(at, record);
            }
        });
    }

    /// End the turn's capture. `finished` says Gemini completed the reply: a call it announced
    /// and never sent cannot come any more. Otherwise each such call makes its entry owed.
    pub fn close(self, finished: bool) { self.close_in(finished, crate::chat::Permission::Plan); }

    pub fn close_in(self, finished: bool, mode: crate::chat::Permission) {
        let mut slots = HOLLOW_SLOTS.lock().unwrap();
        if let Some(slot) = slots.get_mut(&self.stream_id) {
            if slot.generation == self.generation {
                let now = Instant::now();
                if let Some(attempt) = slot.attempt.as_ref().filter(|_| !finished) {
                    owe(attempt, now, mode);
                }
                ended(slot.entry, finished, now);
                slot.retire();
                slots.remove(&self.stream_id);
            }
        }
    }
}

#[derive(Clone, Copy)]
#[cfg(test)]
pub(crate) struct Capture {
    page: Page,
    generation: u64,
}

#[cfg(test)]
impl Capture {
    pub fn open(page: Page) -> Self {
        let mut slots = SLOTS.lock().unwrap();
        let slot = &mut slots[page.i()];
        slot.retire();
        slot.generation += 1;
        slot.entry = Some(page.entry());
        slot.attempt = Some(Attempt::default());
        Self {
            page,
            generation: slot.generation,
        }
    }

    fn with_slot(self, f: impl FnOnce(&mut Slot)) {
        let mut slots = SLOTS.lock().unwrap();
        let slot = &mut slots[self.page.i()];
        if slot.generation == self.generation && slot.attempt.is_some() {
            f(slot);
        }
    }

    pub fn begin(self, sent: Instant, path: Option<&str>) {
        self.with_slot(|slot| {
            let gap = slot.attempt.as_ref().unwrap().gap;
            slot.retire();
            slot.attempt = Some(Attempt {
                sent: path
                    .is_none_or(|p| conversation_from_path(p).is_some())
                    .then_some(sent),
                conversation: path.and_then(conversation_from_path).map(String::from),
                path_confirmed: path.is_some(),
                gap,
                ..Attempt::default()
            });
        });
    }

    pub fn close(self) {
        self.with_slot(Slot::retire);
    }

    pub fn record(self, sent: Instant, at: Instant, record: channel::Record<'_>) {
        self.with_slot(|slot| {
            if slot
                .attempt
                .as_ref()
                .is_some_and(|attempt| attempt.sent == Some(sent))
            {
                slot.record(at, record);
            }
        });
    }
}

fn conversation_from_path(path: &str) -> Option<&str> {
    path.strip_prefix("/app/")
        .filter(|id| channel::is_hex_id(id))
}

impl Slot {
    fn retire(&mut self) {
        let Some(attempt) = self.attempt.take() else { return };
        for reply in attempt.earlier.into_iter().chain(attempt.reply) {
            if self.retired.len() == MAX_ANNOUNCEMENTS {
                self.retired.pop_front();
            }
            self.retired.push_back(reply);
        }
    }

    fn record(&mut self, at: Instant, record: channel::Record<'_>) {
        let Some(attempt) = self.attempt.as_mut() else {
            return;
        };
        if attempt.sent.is_none_or(|sent| at < sent)
            || self.retired.iter().any(|id| id == record.reply)
            || attempt.earlier.iter().any(|id| id == record.reply)
            || attempt
                .conversation
                .as_deref()
                .is_some_and(|id| id != record.conversation)
        {
            return;
        }
        // After the app answers a confirmation card, Gemini continues the same turn as a new
        // reply in the same conversation, on a new stream whose sequence starts again (seen live
        // 2026-12-03). Move forward to it; the old reply can never count again.
        if let Some(current) = attempt.reply.take_if(|id| id != record.reply) {
            attempt.earlier.push(current);
            attempt.last_position = None;
            attempt.last_counter = None;
            attempt.announcements.iter_mut().for_each(|a| a.over = true);
        }
        attempt
            .conversation
            .get_or_insert_with(|| record.conversation.into());
        attempt.reply.get_or_insert_with(|| record.reply.into());
        // Retransmission, including on a replacement long poll, must never mint a
        // second grant. A sequence reset in this reply therefore fails closed.
        if attempt
            .last_position
            .is_some_and(|last| record.position <= last)
            || attempt
                .last_counter
                .is_some_and(|last| record.counter <= last)
        {
            return;
        }
        attempt.last_position = Some(record.position);
        attempt.last_counter = Some(record.counter);
        // A card's new reply first tells the turn's earlier calls again, each with its result right behind it and
        // under numbers of its own (seen live 2026-12-31). No call can come for what has a result already: those
        // are no new calls, and the next real one keeps its announcement.
        if let Some(entry) = record.delivered {
            let mut open = attempt.announcements.iter_mut().filter(|a| a.entry == entry && !a.over).collect::<Vec<_>>();
            open.sort_by_key(|a| !a.spent);
            if let Some(a) = open.into_iter().next() {
                attempt.replayed += usize::from(!a.spent);
                (a.spent, a.over) = (true, true);
            }
        }
        let Some(entry) = record.entry else { return };
        attempt.announced += 1;
        attempt
            .announcements
            .retain(|a| at.saturating_duration_since(a.at) <= LEAD + LAG || a.spent && !a.over);
        if attempt.announcements.len() == MAX_ANNOUNCEMENTS {
            if let Some(evicted) = attempt.announcements.pop_front() {
                if !evicted.spent {
                    attempt.gap = true;
                }
            }
        }
        attempt.announcements.push_back(Announcement {
            at,
            entry,
            spent: false,
            over: false,
        });
        ANNOUNCED.notify_waiters();
    }
}

impl Attempt {
    #[cfg(test)]
    fn invalidate(&mut self) {
        self.announcements.clear();
        self.gap = true;
        self.sent = None;
    }

    #[cfg(test)]
    fn observe_path(&mut self, path: &str) {
        if let Some(id) = conversation_from_path(path) {
            self.path_confirmed = true;
            if self.conversation.get_or_insert_with(|| id.into()) != id {
                self.invalidate();
            }
        } else if path != "/app" || self.path_confirmed {
            self.invalidate();
        }
    }

    fn matching(
        &self,
        entry: usize,
        arrived: Instant,
    ) -> impl Iterator<Item = (usize, &Announcement)> {
        self.announcements.iter().enumerate().filter(move |(_, a)| {
            self.sent.is_some_and(|sent| sent <= arrived)
                && a.entry == entry
                && a.at.saturating_duration_since(arrived) <= LAG
                && arrived.saturating_duration_since(a.at) <= LEAD
        })
    }
}

/// Why a call could not be tied to one running turn. `server.rs` words the error Gemini sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// No running turn is assigned the entry the call came through.
    NoOwner,
    /// Two running turns are assigned the same entry. Neither may take the call.
    Shared,
    /// A turn on this entry ended before its reply finished, with an announced call that never
    /// arrived. That call may still come, so the entry takes no call for this long.
    Owed(Duration),
    /// Another running turn announced a call through this entry: Gemini used a connection that
    /// is not its own chat's. `Some(e)` when exactly one turn did, and that turn's own entry is `e`.
    Foreign(Option<usize>),
    /// Another running turn's capture missed traffic, so a call it announced could be hidden.
    Gap,
    /// The entry's own turn announced no call through it in the window.
    NoEvidence,
}

/// The result of attributing one tool call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attribution {
    pub caller: Caller,
    pub refusal: Option<Refusal>,
}

struct Candidate<'a> {
    who: Caller,
    slot: &'a mut Slot,
}

/// Strict attribution: the receiving entry must equal the page's assigned entry. A call that came
/// through `entry` belongs only to the
/// running turn assigned that entry, and only when nothing else running could have made it:
/// no other turn announced a call through the same entry, no other turn's capture has a gap,
/// and no earlier turn on the entry left an announced call unaccounted for.
///
/// `claim` spends the owner's matching announcement. Without it, an announcement already
/// spent still counts, so an admitted call can be re-checked (steering) without minting a
/// grant. A refusal for a foreign announcement spends every matching announcement it saw on
/// either side, so implicated evidence never admits a later call.
fn select(
    cands: &mut [Candidate<'_>],
    missing: bool,
    owed_until: Option<Instant>,
    entry: usize,
    arrived: Instant,
    now: Instant,
    claim: bool,
) -> Result<Caller, Refusal> {
    let usable = |a: &Announcement| !claim || !a.spent;
    let mut owners = cands
        .iter()
        .enumerate()
        .filter(|(_, c)| c.slot.entry == Some(entry))
        .map(|(i, _)| i);
    let owner = owners.next();
    if owners.next().is_some() {
        return Err(Refusal::Shared);
    }
    if let Some(until) = owed_until.filter(|&until| until > now) {
        return Err(Refusal::Owed(until - now));
    }
    let overlap = cands.len() > 1 || missing;
    let mut foreign = Vec::new();
    let mut gap = missing;
    for (i, c) in cands.iter().enumerate() {
        if Some(i) == owner {
            continue;
        }
        let Some(attempt) = c.slot.attempt.as_ref() else {
            gap |= overlap;
            continue;
        };
        if attempt.matching(entry, arrived).any(|(_, a)| usable(a)) {
            foreign.push(c.slot.entry);
        } else if overlap && (attempt.gap || attempt.sent.is_none()) {
            // A turn without a match could only hide a foreign announcement in traffic it
            // missed. The owner's own gaps cannot make it match falsely.
            gap = true;
        }
    }
    if !foreign.is_empty() {
        if claim {
            for c in cands.iter_mut() {
                if let Some(attempt) = c.slot.attempt.as_mut() {
                    let hit: Vec<usize> = attempt.matching(entry, arrived).map(|(i, _)| i).collect();
                    for i in hit {
                        attempt.announcements[i].spent = true;
                    }
                }
            }
        }
        let single = (foreign.len() == 1).then(|| foreign[0]).flatten();
        return Err(Refusal::Foreign(single));
    }
    if gap {
        return Err(Refusal::Gap);
    }
    let Some(owner) = owner else {
        return Err(Refusal::NoOwner);
    };
    let c = &mut cands[owner];
    let Some(attempt) = c.slot.attempt.as_mut() else {
        return Err(Refusal::NoOwner);
    };
    let Some(index) = attempt
        .matching(entry, arrived)
        .find(|(_, a)| usable(a))
        .map(|(i, _)| i)
    else {
        return Err(Refusal::NoEvidence);
    };
    if claim {
        attempt.announcements[index].spent = true;
    }
    Ok(c.who)
}

/// The turn that made an already admitted call, re-checked without spending anything: user
/// steering text and command notices may go only to that turn.
pub async fn unique_caller_with_hollow(
    entry: usize,
    arrived: Instant,
    pages: Vec<Page>,
    hollow_ids: Vec<u64>,
) -> Caller {
    lookup(entry, arrived, pages, hollow_ids, false).await.caller
}

/// Attribute a tool call that came through `entry` to the one running turn that made it.
pub async fn caller_with_hollow(
    entry: usize,
    arrived: Instant,
    pages: Vec<Page>,
    hollow_ids: Vec<u64>,
) -> Attribution {
    lookup(entry, arrived, pages, hollow_ids, true).await
}

#[cfg(test)]
pub async fn caller(entry: usize, arrived: Instant, pages: Vec<Page>) -> Caller {
    lookup(entry, arrived, pages, Vec::new(), true).await.caller
}

async fn lookup(
    entry: usize,
    arrived: Instant,
    pages: Vec<Page>,
    hollow_ids: Vec<u64>,
    claim: bool,
) -> Attribution {
    let refused = |refusal| Attribution { caller: Caller::Nobody, refusal: Some(refusal) };
    if pages.is_empty() && hollow_ids.is_empty() {
        log::add(format!("binding: no running turn for {}", server::name(entry)));
        return refused(Refusal::NoOwner);
    }
    let until = arrived + LAG;
    // With more than one turn running, a foreign announcement could trail the call. It has to be seen
    // before anything is decided.
    let overlap = pages.len() + hollow_ids.len() > 1;
    if overlap {
        tokio::time::sleep_until((arrived + LATE).into()).await;
    }
    loop {
        let woken = ANNOUNCED.notified();
        tokio::pin!(woken);
        woken.as_mut().enable();
        let now = Instant::now();
        let (result, heard) = {
            let mut page_slots = SLOTS.lock().unwrap();
            let mut hollow = HOLLOW_SLOTS.lock().unwrap();
            let owed_until = OWED.lock().unwrap()[entry].map(|d| d.until);
            let mut cands: Vec<Candidate<'_>> = Vec::new();
            for (i, slot) in page_slots.iter_mut().enumerate() {
                let page = Page::from_entry(i);
                if pages.contains(&page) {
                    cands.push(Candidate { who: Caller::Page(page), slot });
                }
            }
            for (&id, slot) in hollow.iter_mut() {
                if hollow_ids.contains(&id) {
                    cands.push(Candidate { who: Caller::Hollow(id), slot });
                }
            }
            let missing = cands.len() < pages.len() + hollow_ids.len();
            let result = select(&mut cands, missing, owed_until, entry, arrived, now, claim);
            // For the log: what the entry's own turn announced, as numbers only.
            let heard = result.is_err().then(|| cands.iter().filter(|c| c.slot.entry == Some(entry)).filter_map(|c| c.slot.attempt.as_ref())
                .map(|a| format!("announced={} unspent={} replayed={} replies={} last_ms={:?}", a.announced, a.announcements.iter().filter(|a| !a.spent).count(), a.replayed,
                    a.earlier.len() + 1, a.announcements.back().map(|a| arrived.saturating_duration_since(a.at).as_millis()))).collect::<Vec<_>>().join(" | "));
            (result, heard.unwrap_or_default())
        };
        // Another turn may only be starting (`Gap`, `NoOwner`). A foreign announcement is final.
        let unclear = match result {
            Err(Refusal::NoEvidence) => true,
            Err(Refusal::Foreign(_)) | Ok(_) => false,
            Err(_) => overlap,
        };
        if unclear && now < until {
            tokio::select! {
                _ = &mut woken => {}
                _ = tokio::time::sleep_until(until.into()) => {}
            }
            continue;
        }
        let waited = arrived.elapsed().as_millis();
        let name = server::name(entry);
        return match result {
            Ok(caller) => {
                match caller {
                    Caller::Page(page) => log::add(format!(
                        "binding: {name} announced by page {} after {waited} ms",
                        page.entry() + 1
                    )),
                    Caller::Hollow(sid) => log::add(format!(
                        "binding: {name} announced by hollow stream {sid} after {waited} ms"
                    )),
                    Caller::Nobody => {}
                }
                Attribution { caller, refusal: None }
            }
            Err(refusal) => {
                log::add(format!("binding: refused {name} after {waited} ms ({refusal:?})"));
                crate::gemini::hollow::append_hollow_log(&format!("call refused tool={name} waited_ms={waited} ({refusal:?}) {heard}"));
                refused(refusal)
            }
        };
    }
}

/// Debug builds with PROGRAVITY_CALL_PROBE=1 log what binding sees, to measure the attribution
/// directions live.
#[cfg(debug_assertions)]
pub fn probing() -> bool {
    std::env::var("PROGRAVITY_CALL_PROBE").as_deref() == Ok("1")
}

/// One stream frame that carries a connector status or tool names: its sequence, the status code
/// and entry of its announcement, and the (connector, tool, code) triples of `detail[24]`. Reply
/// and connector IDs are cut to their last 6 characters; no text, arguments or tokens.
#[cfg(debug_assertions)]
pub fn probe_frame(frame: &crate::gemini::protocol::TurnFrame, titles: &[String]) -> String {
    let tail = |s: &str| s.chars().rev().take(6).collect::<Vec<_>>().into_iter().rev().collect::<String>();
    let announced = frame.tool_announcement.as_ref().map_or_else(|| "-".into(), |a| {
        let entry = titles.iter().position(|t| *t == a.title).map_or("?".into(), |i| (i + 1).to_string());
        format!("status {} entry {entry} connector …{} marker {}", a.status, tail(&a.connector_id), a.marker.is_some())
    });
    let calls: Vec<String> = frame.tool_calls.iter().map(|(cid, name, code)| format!("…{} {name} {code}", tail(cid))).collect();
    format!(
        "probe frame pos {:?} counter {:?} reply …{} done {} | announcement {announced} | calls [{}]",
        frame.position, frame.counter, frame.reply.as_deref().map(tail).unwrap_or_default(), frame.done, calls.join(", ")
    )
}

/// Debug probe (PROGRAVITY_CALL_PROBE=1): how long before the call its turn sent, and the turn's
/// announcements so far (after this call claimed one).
#[cfg(debug_assertions)]
pub fn probe(caller: Caller, arrived: Instant) -> String {
    let describe = |slot: &Slot| {
        let Some(attempt) = slot.attempt.as_ref() else { return "no capture".to_string() };
        let sent = attempt.sent.map_or("not sent".into(), |s| {
            format!("sent {} ms before", arrived.saturating_duration_since(s).as_millis())
        });
        let unspent = attempt.announcements.iter().filter(|a| !a.spent).count();
        format!("{sent}, {} announcements, {unspent} unspent", attempt.announcements.len())
    };
    match caller {
        Caller::Page(page) => describe(&SLOTS.lock().unwrap()[page.i()]),
        Caller::Hollow(sid) => HOLLOW_SLOTS
            .lock()
            .unwrap()
            .get(&sid)
            .map_or_else(|| "no capture".into(), describe),
        Caller::Nobody => "no caller".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use channel::{tests::fixture, Decoder};

    /// Every page has sent at `start`, each assigned its own entry.
    fn slots(start: Instant) -> [Slot; PAGES] {
        std::array::from_fn(|i| Slot {
            entry: Some(i),
            attempt: Some(Attempt {
                sent: Some(start),
                ..Attempt::default()
            }),
            ..Slot::default()
        })
    }

    fn pick(
        slots: &mut [Slot; PAGES],
        pages: &[Page],
        owed: Option<Instant>,
        entry: usize,
        arrived: Instant,
        claim: bool,
    ) -> Result<Caller, Refusal> {
        let mut cands: Vec<Candidate<'_>> = slots
            .iter_mut()
            .enumerate()
            .filter(|(i, _)| pages.contains(&Page::from_entry(*i)))
            .map(|(i, slot)| Candidate { who: Caller::Page(Page::from_entry(i)), slot })
            .collect();
        select(&mut cands, false, owed, entry, arrived, arrived, claim)
    }

    /// Claim a call, as the MCP server does.
    fn take(slots: &mut [Slot; PAGES], pages: &[Page], entry: usize, arrived: Instant) -> Caller {
        pick(slots, pages, None, entry, arrived, true).unwrap_or(Caller::Nobody)
    }

    fn record(slot: &mut Slot, at: Instant, c: &str, r: &str, entry: Option<usize>) {
        let next = slot
            .attempt
            .as_ref()
            .and_then(|a| a.last_counter)
            .unwrap_or(0)
            + 1;
        let frame = serde_json::json!([[next, [fixture(c, r, entry, next as u8)]]]).to_string();
        Decoder::default()
            .feed(frame.as_bytes(), |record| slot.record(at, record))
            .unwrap();
    }

    const BOTH: &[Page] = &[Page::MAIN, Page::EXTRA];

    #[test]
    fn binds_a_text_first_call_once_and_refuses_calls_without_evidence() {
        let start = Instant::now();
        let arrived = start + Duration::from_secs(10);
        let mut slots = slots(start);
        let main = &[Page::MAIN];
        record(&mut slots[0], start, "abcd", "1234", None);
        assert_eq!(pick(&mut slots, main, None, 0, arrived, true), Err(Refusal::NoEvidence));
        record(&mut slots[0], arrived - Duration::from_secs(2), "abcd", "1234", Some(0));
        assert_eq!(take(&mut slots, main, 0, arrived), Caller::Page(Page::MAIN));
        assert_eq!(take(&mut slots, main, 0, arrived), Caller::Nobody);
    }

    #[test]
    fn redelivery_on_another_stream_cannot_refresh_or_multiply_evidence() {
        let at = Instant::now();
        let mut slots = slots(at);
        let packet = fixture("abcd", "1234", Some(0), 5);
        for (seq, expected) in [
            (7, Caller::Page(Page::MAIN)),
            (7, Caller::Nobody),
            (8, Caller::Nobody),
        ] {
            let frame = serde_json::json!([[seq, [&packet]]]).to_string();
            Decoder::default()
                .feed(frame.as_bytes(), |r| slots[0].record(at, r))
                .unwrap();
            assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), expected);
        }
    }

    #[test]
    fn a_confirmed_card_continues_on_a_new_reply_and_stream() {
        // The live sequence of 2026-12-03: read_file announced on the first reply's stream; after
        // the edit_file card was allowed, a new reply's stream restarted at counter 2. The restart
        // carries the earlier calls again, each with its result, at the same numbers (2026-12-12) or
        // at others (2026-12-31, where the new call had the number of an earlier one).
        let at = Instant::now();
        let mut slots = slots(at);
        let feed = |slot: &mut Slot, seq: u64, c: &str, r: &str, entry: Option<usize>, counter: u8| {
            let frame = serde_json::json!([[seq, [fixture(c, r, entry, counter)]]]).to_string();
            Decoder::default().feed(frame.as_bytes(), |rec| slot.record(at, rec)).unwrap();
        };
        let result = |slot: &mut Slot, seq: u64, r: &str, counter: u8| {
            let frame = serde_json::json!([[seq, [channel::tests::result("abcd", r, 0, counter)]]]).to_string();
            Decoder::default().feed(frame.as_bytes(), |rec| slot.record(at, rec)).unwrap();
        };
        feed(&mut slots[0], 4, "abcd", "1111", None, 2);
        // Two calls at once, and the result of one before the call of the other: that one still counts.
        feed(&mut slots[0], 7, "abcd", "1111", Some(0), 5);
        feed(&mut slots[0], 8, "abcd", "1111", Some(0), 6);
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Page(Page::MAIN), "first call");
        result(&mut slots[0], 9, "1111", 7);
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Page(Page::MAIN), "second call");
        result(&mut slots[0], 10, "1111", 8);
        for (seq, counter) in [(3, 1), (5, 3)] {
            feed(&mut slots[0], seq, "abcd", "2222", Some(0), counter);
            result(&mut slots[0], seq + 1, "2222", counter + 1);
        }
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Nobody, "a call told again is no new call");
        feed(&mut slots[0], 7, "abcd", "2222", Some(0), 5);
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Page(Page::MAIN), "the call after the card, at the number of the first one");
        assert!(slots[0].attempt.as_ref().unwrap().announcements.iter().all(|a| a.spent),
            "nothing is left unspent, so a Stop now owes nothing");
        feed(&mut slots[0], 11, "abcd", "1111", Some(0), 9);
        feed(&mut slots[0], 6, "ffff", "3333", Some(0), 4);
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Nobody,
            "an earlier reply of this turn, or another conversation, never counts");
        slots[0].retire();
        assert!(slots[0].retired.iter().any(|r| r == "1111") && slots[0].retired.iter().any(|r| r == "2222"));
    }

    #[test]
    fn provisional_conversation_survives_new_chat_path_until_confirmed() {
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "aa", "bb", Some(0));
        let attempt = slots[0].attempt.as_mut().unwrap();
        attempt.observe_path("/app");
        assert_eq!(attempt.matching(0, at).count(), 1);
        attempt.observe_path("/app/aa");
        assert_eq!(attempt.matching(0, at).count(), 1);
        attempt.observe_path("/app");
        assert_eq!(attempt.matching(0, at).count(), 0);
        assert!(attempt.gap);
    }

    #[test]
    fn a_claimed_call_can_be_rechecked_but_not_claimed_again() {
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Page(Page::MAIN));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, false), Ok(Caller::Page(Page::MAIN)), "steering re-check");
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Nobody, "still one call per announcement");
    }

    #[test]
    fn a_quiet_second_turn_does_not_block_a_call() {
        // The subagent's page streams nothing while it waits on its own tool call; the
        // parent's wait_agent must still bind. Coverage (attempt, no gap) is the guard.
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Page(Page::MAIN));
    }

    #[test]
    fn a_call_through_its_own_entry_binds_to_that_turn_only() {
        // Two identical calls at once, one in each chat, each through its own entry.
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        record(&mut slots[1], at, "dcba", "4321", Some(1));
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Page(Page::MAIN));
        assert_eq!(take(&mut slots, BOTH, 1, at), Caller::Page(Page::EXTRA));
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Nobody);
        assert_eq!(take(&mut slots, BOTH, 1, at), Caller::Nobody);
    }

    #[test]
    fn the_wrong_entry_test_refuses_both_crossed_calls() {
        // Each chat told to call the other's entry.
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(1));
        record(&mut slots[1], at, "dcba", "4321", Some(0));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::Foreign(Some(1))));
        assert_eq!(pick(&mut slots, BOTH, None, 1, at, true), Err(Refusal::Foreign(Some(0))));
        // The refusals spent the evidence: nothing is left to admit a later call.
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::NoEvidence));
        assert_eq!(pick(&mut slots, BOTH, None, 1, at, true), Err(Refusal::NoEvidence));
    }

    #[test]
    fn a_crossed_call_cannot_take_the_owners_own_announcement() {
        // Chat 2 calls entry 1 while chat 1 is calling entry 1 too: either call could be the
        // first to arrive, so the arrival is refused and both announcements are spent.
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        record(&mut slots[1], at, "dcba", "4321", Some(0));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::Foreign(Some(1))));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::NoEvidence),
            "the owner's announcement was spent with the foreign one");
        // A fresh announcement by the owner alone (Gemini's retry) binds again.
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        assert_eq!(take(&mut slots, BOTH, 0, at), Caller::Page(Page::MAIN));
    }

    #[test]
    fn a_single_chat_calling_another_entry_is_refused_and_told_its_own() {
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(2));
        assert_eq!(pick(&mut slots, &[Page::MAIN], None, 2, at, true), Err(Refusal::Foreign(Some(0))));
        assert_eq!(pick(&mut slots, &[Page::MAIN], None, 3, at, true), Err(Refusal::NoOwner));
    }

    #[test]
    fn two_turns_on_one_entry_take_nothing() {
        let at = Instant::now();
        let mut slots = slots(at);
        slots[1].entry = Some(0);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::Shared));
    }

    #[test]
    fn an_owed_entry_refuses_every_call_until_its_time_passes() {
        // Turn A on entry 1 was stopped with an announced call outstanding; turn B now runs on
        // the same entry and announces an identical call. A's held call and B's own are
        // indistinguishable, so both are refused until the owed time passes.
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        let owed = Some(at + Duration::from_secs(5));
        assert_eq!(pick(&mut slots, &[Page::MAIN], owed, 0, at, true), Err(Refusal::Owed(Duration::from_secs(5))));
        let mut cands = vec![Candidate { who: Caller::Page(Page::MAIN), slot: &mut slots[0] }];
        assert_eq!(
            select(&mut cands, false, owed, 0, at, at + Duration::from_secs(5), true),
            Ok(Caller::Page(Page::MAIN)),
            "the refusal spent nothing, and the entry takes calls once the time has passed"
        );
    }

    #[test]
    fn refuses_late_evidence_from_an_earlier_reply_or_another_conversation() {
        let at = Instant::now();
        let later = at + Duration::from_secs(3);
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        slots[0].retire();
        slots[0].attempt = Some(Attempt {
            sent: Some(later),
            conversation: Some("abcd".into()),
            ..Attempt::default()
        });
        record(&mut slots[0], at, "abcd", "4321", Some(0));
        record(&mut slots[0], later, "abcd", "1234", Some(0));
        record(&mut slots[0], later, "dcba", "4321", Some(0));
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, later), Caller::Nobody);
        record(&mut slots[0], later, "abcd", "4321", Some(0));
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, at), Caller::Nobody);
        assert_eq!(
            take(&mut slots, &[Page::MAIN], 0, later + LEAD + Duration::from_millis(1)),
            Caller::Nobody
        );
        assert_eq!(take(&mut slots, &[Page::MAIN], 0, later), Caller::Page(Page::MAIN));
    }

    #[test]
    fn foreign_evidence_within_the_lag_and_gaps_elsewhere_refuse() {
        let at = Instant::now();
        let mut slots = slots(at);
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        record(&mut slots[1], at + LAG, "dcba", "4321", Some(0));
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::Foreign(Some(1))));
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        slots[1].attempt.as_mut().unwrap().gap = true;
        assert_eq!(pick(&mut slots, BOTH, None, 0, at, true), Err(Refusal::Gap));
        slots[1].attempt.as_mut().unwrap().gap = false;
        slots[0].attempt.as_mut().unwrap().gap = true;
        assert_eq!(
            take(&mut slots, BOTH, 0, at),
            Caller::Page(Page::MAIN),
            "the owner's own gap does not hide a competitor"
        );
        // A running turn whose capture is gone could hide a competitor too.
        record(&mut slots[0], at, "abcd", "1234", Some(0));
        let mut cands = vec![Candidate { who: Caller::Page(Page::MAIN), slot: &mut slots[0] }];
        assert_eq!(select(&mut cands, true, None, 0, at, at, true), Err(Refusal::Gap));
    }

    #[tokio::test]
    async fn a_held_call_across_stop_and_reuse_is_refused() {
        let _entries = crate::gemini::sim::SCENARIO.lock().await;
        // Entry index 3 ("Progravity 4") is used by no other test, so the global owed state
        // is this test's alone.
        let start = Instant::now();
        let rec = |reply| channel::Record { position: (1, 0), counter: 1, conversation: "cccc", reply, entry: Some(3), delivered: None };
        let finished = HollowCapture::open(7001, Some(3));
        finished.begin(start, None);
        finished.record(start, start, rec("5555"));
        finished.close(true);
        assert_eq!(OWED.lock().unwrap()[3], None, "a finished reply leaves nothing owed");

        // Turn A is stopped after announcing a call that has not arrived. Turn B reuses the
        // entry and announces the same call. The held call is refused.
        let a = HollowCapture::open(7002, Some(3));
        a.begin(start, None);
        a.record(start, start, rec("6666"));
        a.close(false);
        let owed = OWED.lock().unwrap()[3].map(|d| d.until);
        assert!(owed.is_some_and(|until| until > Instant::now() + OWED_FOR - Duration::from_secs(5)));
        assert!(rank_for_new_turn(&[3], Instant::now()).is_err(), "no new subagent starts on an owed entry");
        let b = HollowCapture::open(7003, Some(3));
        let resent = Instant::now();
        b.begin(resent, None);
        b.record(resent, resent, rec("7777"));
        let late = caller_with_hollow(3, Instant::now(), Vec::new(), vec![7003]).await;
        assert_eq!(late.caller, Caller::Nobody);
        assert!(matches!(late.refusal, Some(Refusal::Owed(_))));
        OWED.lock().unwrap()[3] = None;
        assert_eq!(
            caller_with_hollow(3, Instant::now(), Vec::new(), vec![7003]).await.caller,
            Caller::Hollow(7003),
            "B's announcement was not spent by the refusal"
        );
        b.close(true);
    }

    /// Seen live 2026-12-27: the next turn's first call was refused 15 s after Google had confirmed the stop.
    #[tokio::test]
    async fn once_google_has_stopped_a_reply_its_entry_soon_takes_calls_again() {
        let _entries = crate::gemini::sim::SCENARIO.lock().await;
        let rec = |reply| channel::Record { position: (1, 0), counter: 1, conversation: "eeee", reply, entry: Some(1), delivered: None };
        let rest = || (OWED.lock().unwrap()[1].map(|d| d.until), ENDED.lock().unwrap()[1].unwrap().rests);
        let soon = |until: Option<Instant>| until.is_some_and(|until| until <= Instant::now() + STOPPED_SETTLES);
        // Google's word comes after the turn ended here, and before.
        for (stream, before) in [(7201, false), (7202, true)] {
            let turn = HollowCapture::open(stream, Some(1));
            let sent = Instant::now();
            turn.begin(sent, None);
            turn.record(sent, sent, rec("1111"));
            if before { stopped(1); }
            turn.close(false);
            if !before {
                assert!(!soon(rest().0) && !soon(rest().1), "without its word a call can come for longer");
                stopped(1);
            }
            assert!(soon(rest().0) && soon(rest().1), "only a call on its way can still come");
            // The next turn on the entry does not bring the long wait back.
            let next = HollowCapture::open(stream + 10, Some(1));
            assert!(soon(rest().0));
            next.close(true);
            OWED.lock().unwrap()[1] = None;
        }
        // The word was about that turn only.
        let turn = HollowCapture::open(7203, Some(1));
        turn.close(false);
        assert!(!soon(rest().1));
        HollowCapture::open(7204, Some(1)).close(true);
    }

    #[test]
    fn an_entry_stopped_mid_reply_settles_for_the_owed_time_even_with_nothing_announced() {
        let now = Instant::now();
        let stopped = Some(Ended { at: now, rests: Some(now + OWED_FOR) });
        let done = Some(Ended { at: now, rests: None });
        assert_eq!(unsettled(None, None, now), None);
        assert_eq!(unsettled(done, None, now), None, "a finished reply leaves no call to come");
        assert_eq!(unsettled(stopped, None, now), Some(OWED_FOR));
        assert_eq!(unsettled(stopped, None, now + OWED_FOR), None, "settled once the owed time passed");
        assert_eq!(
            unsettled(stopped, Some(now + OWED_FOR + Duration::from_secs(9)), now),
            Some(OWED_FOR + Duration::from_secs(9)),
            "the later of the two waits counts"
        );
        assert_eq!(unsettled(done, Some(now + Duration::from_secs(5)), now), Some(Duration::from_secs(5)));
    }

    #[test]
    fn a_new_subagent_takes_a_settled_entry_idle_longest_first() {
        let now = Instant::now();
        let mut ended = [None; server::MAX_ENTRIES];
        let owed = [None; server::MAX_ENTRIES];
        ended[1] = Some(Ended { at: now - Duration::from_secs(5), rests: None });
        ended[2] = Some(Ended { at: now - Duration::from_secs(50), rests: None });
        assert_eq!(rank(&[1, 2, 3], &ended, &owed, now), Ok(vec![3, 2, 1]), "never used, then idle longest");

        ended[3] = Some(Ended { at: now - Duration::from_secs(10), rests: Some(now + OWED_FOR - Duration::from_secs(10)) });
        assert_eq!(rank(&[1, 2, 3], &ended, &owed, now), Ok(vec![2, 1]), "a stopped entry rests");
        assert_eq!(rank(&[3], &ended, &owed, now), Err(OWED_FOR - Duration::from_secs(10)));

        let mut owed = owed;
        owed[1] = Some(now + Duration::from_secs(3));
        ended[2] = Some(Ended { at: now - Duration::from_secs(1), rests: Some(now + OWED_FOR - Duration::from_secs(1)) });
        assert_eq!(rank(&[1, 2, 3], &ended, &owed, now), Err(Duration::from_secs(3)), "the shortest wait");
        assert_eq!(rank(&[1, 2, 3], &ended, &owed, now + OWED_FOR), Ok(vec![3, 1, 2]), "all rested: idle longest first");
        ended[15] = Some(Ended { at: now - Duration::from_secs(10), rests: Some(now - Duration::from_secs(5)) });
        assert_eq!(rank(&[15, 4], &ended, &owed, now), Ok(vec![4]), "entry 16 rests too");
        assert_eq!(rank(&[], &ended, &owed, now), Err(Duration::ZERO));
        assert_eq!(rank(&[server::MAX_ENTRIES], &ended, &owed, now), Err(Duration::ZERO), "an unknown entry is never offered");
    }

    #[tokio::test]
    async fn a_stop_with_nothing_announced_still_rests_the_entry() {
        let _entries = crate::gemini::sim::SCENARIO.lock().await;
        // Entry index 2 has no other hollow capture in the tests.
        let start = Instant::now();
        let quiet = HollowCapture::open(7101, Some(2));
        quiet.begin(start, None);
        quiet.close(false);
        assert_eq!(OWED.lock().unwrap()[2], None, "nothing announced, so nothing owed");
        assert!(rank_for_new_turn(&[2], Instant::now()).is_err(), "but no new subagent starts on it yet");
        assert_eq!(rank_for_new_turn(&[1, 2], Instant::now() + OWED_FOR).map(|r| r.contains(&2)), Ok(true));
        let done = HollowCapture::open(7102, Some(2));
        done.begin(Instant::now(), None);
        done.close(true);
        assert_eq!(rank_for_new_turn(&[2], Instant::now()), Ok(vec![2]), "a finished reply settles it at once");

        // One call is one announcement, and one told again after a card, with its result, is no new one
        // (live 2026-12-31): a Stop after the call owes nothing, but the page still rests.
        let rec = |reply| channel::Record { position: (1, 0), counter: 1, conversation: "dddd", reply, entry: Some(2), delivered: None };
        let card = HollowCapture::open(7103, Some(2));
        let sent = Instant::now();
        card.begin(sent, None);
        card.record(sent, sent, rec("8888"));
        assert_eq!(caller_with_hollow(2, Instant::now(), Vec::new(), vec![7103]).await.caller, Caller::Hollow(7103));
        let result = |reply| channel::Record { position: (2, 0), counter: 2, conversation: "dddd", reply, entry: None, delivered: Some(2) };
        card.record(sent, Instant::now(), result("8888"));
        card.record(sent, Instant::now(), rec("9999"));
        card.record(sent, Instant::now(), result("9999"));
        assert_eq!(
            caller_with_hollow(2, Instant::now(), Vec::new(), vec![7103]).await.caller,
            Caller::Nobody,
            "the replayed announcement grants no second call"
        );
        card.close(false);
        assert_eq!(OWED.lock().unwrap()[2], None, "the one call arrived, so nothing is owed");
        assert!(rank_for_new_turn(&[2], Instant::now()).is_err(), "but the stopped page rests before a new subagent");
        let settle = HollowCapture::open(7104, Some(2));
        settle.begin(Instant::now(), None);
        settle.close(true);
    }

    #[tokio::test]
    async fn hollow_streams_have_dedicated_slots_isolated_from_real_pages() {
        let _entries = crate::gemini::sim::SCENARIO.lock().await;
        // Page 3 and entry 1: the protocol tests reopen the main page's slot at any time.
        let start = Instant::now();
        let page = Page::from_entry(2);
        let page_cap = Capture::open(page);
        page_cap.begin(start, None);
        let hollow_cap = HollowCapture::open(42, Some(1));
        hollow_cap.begin(start, None);

        // Page 3 announces entry 2; Hollow stream 42 announces entry 1.
        page_cap.record(
            start,
            start,
            channel::Record { position: (1, 0), counter: 1, conversation: "aaaa", reply: "1111", entry: Some(2), delivered: None },
        );
        hollow_cap.record(
            start,
            start,
            channel::Record { position: (1, 0), counter: 1, conversation: "bbbb", reply: "2222", entry: Some(1), delivered: None },
        );

        assert_eq!(
            caller_with_hollow(2, start, vec![page], vec![42]).await.caller,
            Caller::Page(page)
        );
        assert_eq!(
            caller_with_hollow(1, start, vec![page], vec![42]).await.caller,
            Caller::Hollow(42)
        );
        // An unannounced retry through entry 0 ("Progravity"), which neither turn uses, is refused.
        assert_eq!(
            caller_with_hollow(0, start, vec![page], vec![42]).await.refusal,
            Some(Refusal::NoOwner)
        );

        hollow_cap.close(true);
        page_cap.close();
    }

    #[tokio::test]
    async fn a_call_waits_shortly_for_another_turn_and_long_for_its_own() {
        let _entries = crate::gemini::sim::SCENARIO.lock().await;
        let start = Instant::now();
        let (own, other) = (HollowCapture::open(43, Some(1)), HollowCapture::open(44, Some(2)));
        own.begin(start, None);
        other.begin(start, None);
        let says = |capture: &HollowCapture, n: u64, conversation, reply| {
            capture.record(start, Instant::now(), channel::Record { position: (n, 0), counter: n, conversation, reply, entry: Some(1), delivered: None });
        };
        let call = || async { let at = Instant::now(); (caller_with_hollow(1, at, vec![], vec![43, 44]).await, at.elapsed()) };
        let later = |ms| tokio::time::sleep(Duration::from_millis(ms));

        says(&own, 1, "aaab", "1112");
        let (found, waited) = call().await;
        assert_eq!(found.caller, Caller::Hollow(43));
        assert!(waited >= LATE && waited < LATE * 3, "{waited:?}");

        // Its own announcement comes late: the call waits for it.
        let ((found, waited), ()) = tokio::join!(call(), async { later(1_200).await; says(&own, 2, "aaab", "1112"); });
        assert_eq!(found.caller, Caller::Hollow(43));
        assert!(waited >= Duration::from_millis(1_150) && waited < LAG, "{waited:?}");

        // The other turn's comes after the call: neither turn gets it.
        says(&own, 3, "aaab", "1112");
        let ((found, _), ()) = tokio::join!(call(), async { later(250).await; says(&other, 1, "bbbc", "2223"); });
        assert_eq!(found.refusal, Some(Refusal::Foreign(Some(2))));
        own.close(true);
        other.close(true);
    }
}
