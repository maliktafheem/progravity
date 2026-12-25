//! Work that runs beside the turns: a look at a picture, media Gemini makes, the turns of a deep research, a side question. Each is a
//! conversation of its own in the hidden host, without the project's tools, so it takes no page. A subagent that looks
//! at a picture then never waits for a page that it holds itself, and none waits for a look to give its page back.
//! What limits this work is how much Gemini gets at once: a few of each kind, and the others wait in line. A wait
//! always ends, because everything ahead ends by itself and needs nothing that waits.
use super::*;
use tokio::sync::{Semaphore, SemaphorePermit};

/// So many looks run at once, and so many of the longer jobs beside them.
const AT_ONCE: usize = 3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Kind {
    /// Some seconds: a picture, a PDF or a screenshot with a question.
    Look,
    /// Up to minutes: an image, a video or a track that Gemini makes, a research plan. They never hold up a look.
    Long,
    /// A question the user asks beside a chat (`aside.rs`): one at a time.
    Aside,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Look, Self::Long, Self::Aside];
    const fn places(self) -> usize { if matches!(self, Self::Aside) { 1 } else { AT_ONCE } }
}

static SLOTS: [Semaphore; 3] = [const { Semaphore::const_new(Kind::Look.places()) }, const { Semaphore::const_new(Kind::Long.places()) }, const { Semaphore::const_new(Kind::Aside.places()) }];
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Whether any such work runs now. It keeps a restart, an account switch and the relay setup out.
pub(crate) fn running() -> bool { RUNNING.load(Ordering::SeqCst) > 0 }

/// A place for one job, until dropped.
pub(crate) struct Slot(#[allow(dead_code)] SemaphorePermit<'static>);

impl Slot {
    /// Waits in line for a place.
    pub(crate) async fn take(kind: Kind) -> Result<Self, String> {
        Self::with(SLOTS[kind as usize].acquire().await.map_err(|e| e.to_string())?)
    }

    /// For a button the user pressed: a place now, or the reason why not.
    pub(crate) fn now(kind: Kind) -> Result<Self, String> {
        Self::with(SLOTS[kind as usize].try_acquire().map_err(|_| "Gemini is already making or researching several things. Try again when one of them is done.")?)
    }

    fn with(permit: SemaphorePermit<'static>) -> Result<Self, String> {
        // A restart is reserved under the same lock, so it sees this work or this work sees it.
        let _runs = RUN.lock().unwrap();
        if RESTARTING.load(Ordering::Relaxed) || crate::relay::setup_running() {
            return Err("Progravity is restarting or setting up its address. Try again in a moment.".into());
        }
        RUNNING.fetch_add(1, Ordering::SeqCst);
        Ok(Self(permit))
    }
}

impl Drop for Slot {
    fn drop(&mut self) { RUNNING.fetch_sub(1, Ordering::SeqCst); }
}

/// Every place, for a change that no such work may run through. Waits for what runs, and what comes later waits for it.
pub(crate) async fn all() -> Vec<SemaphorePermit<'static>> {
    let mut held = vec![];
    for kind in Kind::ALL { held.extend(SLOTS[kind as usize].acquire_many(kind.places() as u32).await); }
    held
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn looks_wait_in_line_and_a_long_job_never_holds_them_up() {
        let _runs = super::super::tests::RUNS.lock().await;
        let mut long = vec![];
        for _ in 0..AT_ONCE { long.push(Slot::now(Kind::Long).unwrap()); }
        assert!(Slot::now(Kind::Long).is_err());
        let mut looks = vec![];
        for _ in 0..AT_ONCE { looks.push(Slot::take(Kind::Look).await.unwrap()); }
        let next = tokio::spawn(Slot::take(Kind::Look));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!next.is_finished());
        looks.pop();
        let last = tokio::time::timeout(Duration::from_secs(1), next).await.unwrap().unwrap().unwrap();
        // One that gave up its wait leaves no gap in the line.
        let gone = tokio::spawn(Slot::take(Kind::Look));
        tokio::task::yield_now().await;
        gone.abort();
        drop((looks, last, long));
        assert!(!running() && Slot::now(Kind::Look).is_ok());
    }

    #[tokio::test]
    async fn a_restart_and_the_relay_setup_wait_for_it_and_it_starts_nothing_during_them() {
        let _runs = super::super::tests::RUNS.lock().await;
        let slot = Slot::take(Kind::Look).await.unwrap();
        assert!(reserve_restart().is_err() && check_relay_idle().is_err());
        drop(slot);
        let restart = reserve_restart().unwrap();
        assert!(Slot::take(Kind::Look).await.is_err() && Slot::now(Kind::Long).is_err());
        drop(restart);
        assert!(check_relay_idle().is_ok() && Slot::now(Kind::Long).is_ok());
        // A settings flow has all of them to itself.
        let settings = settings_engine().await;
        assert!(Slot::now(Kind::Look).is_err());
        drop(settings);
        assert!(Slot::now(Kind::Look).is_ok());
    }
}
