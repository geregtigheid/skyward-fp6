//! Who writes to a removable place: the one account of whether its
//! filesystem is writable. It is read-only while nobody writes, and
//! writable while anyone does: file transfer offering it whole, a backup
//! written into it, the record of a backup's check, a backup deleted, the
//! file manager's work. Each writer holds a [`Lease`] for as long as it
//! writes; the first makes the filesystem writable, which failing it is
//! told, and the last to let go has what was written go out to the card
//! and the filesystem made read-only again. A writer that lets go while
//! another still writes leaves it writable. Remounting and taking a lease
//! are done under one lock, so the filesystem is never made read-only under
//! a writer that holds one.
//!
//! What writes to the place without a lease, a shell over adb among them,
//! is not known here: while the place is writable for a writer that holds
//! one, such writes go through too.

use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

/// What is done to the filesystem at a place.
pub trait Remount: Send + Sync {
    /// Make it writable, or read-only, which writes all it holds out first.
    fn remount(&self, at: &Path, writable: bool) -> Result<()>;
    /// Write out all it holds that is not on the card yet.
    fn sync(&self, at: &Path) -> Result<()>;
    /// Unmount it, which fails while anything has a file of it open.
    fn unmount(&self, at: &Path) -> Result<()>;
}

/// The kernel's mounts.
pub struct Kernel;

impl Remount for Kernel {
    fn remount(&self, at: &Path, writable: bool) -> Result<()> {
        crate::mount::remount_writable(at, writable)
    }

    fn sync(&self, at: &Path) -> Result<()> {
        use std::os::fd::AsRawFd;
        let dir = std::fs::File::open(at).with_context(|| format!("open {}", at.display()))?;
        if unsafe { libc::syncfs(dir.as_raw_fd()) } != 0 {
            return Err(std::io::Error::last_os_error()).with_context(|| format!("write out what {} holds", at.display()));
        }
        Ok(())
    }

    fn unmount(&self, at: &Path) -> Result<()> {
        crate::mount::umount(at)
    }
}

/// What the account says of the place now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Standing {
    /// The filesystem is shown at the place.
    pub shown: bool,
    /// It is writable.
    pub writable: bool,
    /// Who writes, by what each said it is, in the order they came.
    pub writers: Vec<String>,
    /// Why it was last left writable with nobody writing, where it was.
    pub stuck: Option<String>,
}

#[derive(Default)]
struct State {
    shown: bool,
    writable: bool,
    writers: BTreeMap<u64, String>,
    next: u64,
    stuck: Option<String>,
    /// Failures to let the place rest not yet taken to be told the user.
    alerts: Vec<Alert>,
}

/// Why the place could not be let rest (dev8.2): what was written could not
/// be written out to it, or it could not be made read-only again; each said
/// apart, both where both failed. A failure to write out is kept though the
/// place was then made read-only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestFailed {
    pub write_out: Option<String>,
    pub read_only: Option<String>,
}

impl std::fmt::Display for RestFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts: Vec<String> = [self.write_out.as_ref().map(|e| format!("write out what was written: {e}")), self.read_only.as_ref().map(|e| format!("make it read-only: {e}"))].into_iter().flatten().collect();
        write!(f, "{}", parts.join("; "))
    }
}

impl std::error::Error for RestFailed {}

/// A failure to let the place rest, for the user to be told of: what
/// failed, and as whose writing ended (or "settling", "ejecting").
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Alert {
    pub failed: RestFailed,
    pub after: String,
}

pub struct Writers {
    at: PathBuf,
    /// What the place is called in the log.
    what: &'static str,
    ops: Box<dyn Remount>,
    tell: Box<dyn Fn(&str) + Send + Sync>,
    state: Mutex<State>,
}

/// A writer's hold on the place: writable while it lasts. Let go with
/// [`Lease::end`] to hear whether the place could be let rest; dropped, it
/// is let go all the same, a failure told to the log and kept as an alert.
pub struct Lease {
    writers: Arc<Writers>,
    id: u64,
    ended: bool,
}

impl Lease {
    /// Let go of the place: the last writer has what was written go out
    /// and the place made read-only, and hears whether that failed.
    pub fn end(mut self) -> std::result::Result<(), RestFailed> {
        self.ended = true;
        self.writers.release(self.id)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        if !self.ended {
            let _ = self.writers.release(self.id);
        }
    }
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Lease({} #{})", self.writers.at.display(), self.id)
    }
}

impl Writers {
    /// The account of the place at `at`, called `what` in the log, which
    /// `tell` writes to; nothing is shown there yet.
    pub fn new(at: &Path, what: &'static str, ops: Box<dyn Remount>, tell: Box<dyn Fn(&str) + Send + Sync>) -> Arc<Writers> {
        Arc::new(Writers { at: at.to_path_buf(), what, ops, tell, state: Mutex::new(State::default()) })
    }

    /// Where the place is.
    pub fn at(&self) -> &Path {
        &self.at
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// A filesystem is shown at the place, `writable` or not as it was
    /// found: mounted read-only, or left as it was by a recovery that ran
    /// before this one. Nobody writes to it yet.
    pub fn shown(&self, writable: bool) {
        let mut s = self.lock();
        s.shown = true;
        s.writable = writable;
        s.stuck = None;
        (self.tell)(&format!("{} shown, {}", self.what, if writable { "writable as it was found" } else { "read-only" }));
    }

    /// Nothing is shown at the place any more: taken away with its card,
    /// or unmounted. Leases still held come to nothing as they end.
    pub fn gone(&self) {
        let mut s = self.lock();
        s.shown = false;
        s.writable = false;
        s.stuck = None;
        if !s.writers.is_empty() {
            (self.tell)(&format!("{} gone while {} wrote to it", self.what, s.writers.values().cloned().collect::<Vec<_>>().join(", ")));
        }
    }

    /// What the account says of the place now.
    pub fn standing(&self) -> Standing {
        let s = self.lock();
        Standing { shown: s.shown, writable: s.writable, writers: s.writers.values().cloned().collect(), stuck: s.stuck.clone() }
    }

    /// Hold the place writable for `who`, making it so where it is not; a
    /// place that cannot be made writable gives no lease, and says why.
    pub fn acquire(self: &Arc<Self>, who: &str) -> Result<Lease> {
        let mut s = self.lock();
        if !s.shown {
            bail!("the {} is not shown at {}", self.what, self.at.display());
        }
        if !s.writable {
            self.ops.remount(&self.at, true).with_context(|| format!("make the {} writable for {who}", self.what))?;
            s.writable = true;
            s.stuck = None;
        }
        let id = s.next;
        s.next += 1;
        s.writers.insert(id, who.to_string());
        (self.tell)(&format!("{} writable: {who} writes; writing now: {:?}", self.what, s.writers.values().collect::<Vec<_>>()));
        Ok(Lease { writers: self.clone(), id, ended: false })
    }

    fn release(&self, id: u64) -> std::result::Result<(), RestFailed> {
        let mut s = self.lock();
        let Some(who) = s.writers.remove(&id) else { return Ok(()) };
        if !s.shown {
            (self.tell)(&format!("{who} let go of the {}, which is gone", self.what));
            return Ok(());
        }
        if !s.writers.is_empty() {
            (self.tell)(&format!("{who} let go of the {}; still writing: {:?}", self.what, s.writers.values().collect::<Vec<_>>()));
            return Ok(());
        }
        self.rest(&mut s).inspect_err(|e| {
            let left = if s.writable { "stays writable" } else { "is read-only" };
            (self.tell)(&format!("{who} let go of the {}, which {left}, but could not be let rest: {e}", self.what));
            s.alerts.push(Alert { failed: e.clone(), after: who.clone() });
        })
    }

    /// The failures to let the place rest since last asked, to tell the
    /// user of.
    pub fn take_alerts(&self) -> Vec<Alert> {
        std::mem::take(&mut self.lock().alerts)
    }

    /// With nobody writing, have what was written go out to the card and
    /// make the filesystem read-only, telling the log; why not, where not.
    fn rest(&self, s: &mut State) -> std::result::Result<(), RestFailed> {
        if !s.writable {
            return Ok(());
        }
        let synced = self.ops.sync(&self.at);
        let read_only = self.ops.remount(&self.at, false);
        if read_only.is_ok() {
            s.writable = false;
        }
        match (synced, read_only) {
            (Ok(()), Ok(())) => {
                s.stuck = None;
                (self.tell)(&format!("{} read-only again, nobody writing to it", self.what));
                Ok(())
            }
            // A failure to write out is told though the place was made
            // read-only after: what failed to go out may be lost.
            (synced, read_only) => {
                let failed = RestFailed { write_out: synced.err().map(|e| format!("{e:#}")), read_only: read_only.err().map(|e| format!("{e:#}")) };
                s.stuck = Some(failed.to_string());
                Err(failed)
            }
        }
    }

    /// With nobody writing, make the place read-only where it is not: as
    /// it is first shown writable, and again where it was left so. A
    /// failure is kept as an alert the first time it is met, not again as
    /// the same failure is met again on every try.
    pub fn settle(&self) -> std::result::Result<(), RestFailed> {
        let mut s = self.lock();
        if !s.shown || !s.writers.is_empty() {
            return Ok(());
        }
        let before = s.stuck.clone();
        self.rest(&mut s).inspect_err(|e| {
            if before.as_deref() != Some(e.to_string().as_str()) {
                s.alerts.push(Alert { failed: e.clone(), after: "settling".into() });
            }
        })
    }

    /// Unmount the place for its card to be taken out: only with nobody
    /// writing, what was written gone out to the card, and the filesystem
    /// read-only first. Where any of it fails the place stays shown, and
    /// says why.
    pub fn eject(&self) -> Result<()> {
        let mut s = self.lock();
        if !s.shown {
            bail!("the {} is not shown", self.what);
        }
        if !s.writers.is_empty() {
            bail!("{} writes to the {}", s.writers.values().cloned().collect::<Vec<_>>().join(", "), self.what);
        }
        // Nothing is said to be ready to take out unless written out,
        // read-only, and unmounted; no forced or lazy unmount.
        // A failure to write out or to make it read-only is the answer to
        // the eject, and is kept as an alert besides, as letting go and
        // settling keep it, for the warning it brings to stay until put
        // right or read (dev8.4: it was the answer alone, and the warning
        // went with the message). The same failure met again as the place
        // settles is not kept again. An unmount refused, the place
        // read-only, is neither: only the eject's answer.
        let before = s.stuck.clone();
        if let Err(e) = self.rest(&mut s) {
            if before.as_deref() != Some(e.to_string().as_str()) {
                s.alerts.push(Alert { failed: e.clone(), after: "ejecting".into() });
            }
            return Err(anyhow::Error::new(e).context(format!("the {} was not unmounted", self.what)));
        }
        self.ops.unmount(&self.at).with_context(|| format!("unmount {}", self.at.display()))?;
        s.shown = false;
        (self.tell)(&format!("{} unmounted, to be taken out", self.what));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A filesystem that does as asked, or fails where told to, keeping
    /// what was done.
    #[derive(Default)]
    struct Fake {
        done: Mutex<Vec<String>>,
        fail_writable: AtomicBool,
        fail_read_only: AtomicBool,
        fail_sync: AtomicBool,
        busy: AtomicBool,
    }

    struct Shared(Arc<Fake>);

    impl Remount for Shared {
        fn remount(&self, _: &Path, writable: bool) -> Result<()> {
            let f = &self.0;
            if (writable && f.fail_writable.load(Ordering::Relaxed)) || (!writable && f.fail_read_only.load(Ordering::Relaxed)) {
                bail!("Device or resource busy (os error 16)");
            }
            f.done.lock().unwrap().push(if writable { "rw" } else { "ro" }.into());
            Ok(())
        }

        fn sync(&self, _: &Path) -> Result<()> {
            if self.0.fail_sync.load(Ordering::Relaxed) {
                bail!("Input/output error (os error 5)");
            }
            self.0.done.lock().unwrap().push("sync".into());
            Ok(())
        }

        fn unmount(&self, _: &Path) -> Result<()> {
            if self.0.busy.load(Ordering::Relaxed) {
                bail!("Device or resource busy (os error 16)");
            }
            self.0.done.lock().unwrap().push("umount".into());
            Ok(())
        }
    }

    fn card() -> (Arc<Writers>, Arc<Fake>, Arc<Mutex<Vec<String>>>) {
        let fake = Arc::new(Fake::default());
        let log = Arc::new(Mutex::new(Vec::new()));
        let told = log.clone();
        let w = Writers::new(Path::new("/mnt/microsd"), "card", Box::new(Shared(fake.clone())), Box::new(move |line| told.lock().unwrap().push(line.to_string())));
        (w, fake, log)
    }

    fn done(fake: &Fake) -> Vec<String> {
        std::mem::take(&mut *fake.done.lock().unwrap())
    }

    #[test]
    fn the_first_writer_makes_the_place_writable_and_the_last_read_only_again() {
        let (w, fake, _) = card();
        assert!(w.acquire("mtp").is_err(), "nothing shown");
        w.shown(false);
        let mtp = w.acquire("file transfer").unwrap();
        assert_eq!(done(&fake), ["rw"]);
        let backup = w.acquire("backup").unwrap();
        assert!(done(&fake).is_empty(), "writable already");
        assert_eq!(w.standing().writers, ["file transfer", "backup"]);
        drop(mtp);
        assert!(done(&fake).is_empty(), "a writer letting go while another writes leaves it writable");
        assert!(w.standing().writable);
        drop(backup);
        assert_eq!(done(&fake), ["sync", "ro"], "the last: written out, then read-only");
        assert_eq!(w.standing(), Standing { shown: true, writable: false, writers: Vec::new(), stuck: None });
    }

    #[test]
    fn a_place_that_cannot_be_made_writable_gives_no_lease_and_says_why() {
        let (w, fake, _) = card();
        w.shown(false);
        fake.fail_writable.store(true, Ordering::Relaxed);
        let e = w.acquire("backup").unwrap_err();
        assert!(format!("{e:#}").contains("make the card writable for backup"), "{e:#}");
        assert_eq!(w.standing().writers, Vec::<String>::new());
        assert!(!w.standing().writable);
        fake.fail_writable.store(false, Ordering::Relaxed);
        drop(w.acquire("backup").unwrap());
        assert_eq!(done(&fake), ["rw", "sync", "ro"]);
    }

    #[test]
    fn a_place_left_writable_by_a_failure_is_told_so_and_settled_later() {
        let (w, fake, log) = card();
        w.shown(false);
        let lease = w.acquire("file manager").unwrap();
        fake.fail_read_only.store(true, Ordering::Relaxed);
        drop(lease);
        let st = w.standing();
        assert!(st.writable && st.writers.is_empty());
        assert!(st.stuck.as_deref().is_some_and(|why| why.contains("busy")), "{st:?}");
        assert!(log.lock().unwrap().iter().any(|l| l.contains("stays writable")));
        fake.fail_read_only.store(false, Ordering::Relaxed);
        w.settle().unwrap();
        assert_eq!(w.standing().stuck, None);
        assert!(!w.standing().writable);
        // A sync that fails is told too, the place read-only all the same.
        let lease = w.acquire("backup").unwrap();
        fake.fail_sync.store(true, Ordering::Relaxed);
        drop(lease);
        assert!(!w.standing().writable);
        assert!(w.standing().stuck.unwrap().contains("Input/output error"));
    }

    #[test]
    fn a_place_found_writable_is_settled_read_only_unless_someone_writes() {
        let (w, fake, _) = card();
        // As a recovery started again finds it.
        w.shown(true);
        let mtp = w.acquire("file transfer").unwrap();
        assert!(done(&fake).is_empty(), "writable as found: not made so again");
        w.settle().unwrap();
        assert!(done(&fake).is_empty(), "someone writes");
        drop(mtp);
        assert_eq!(done(&fake), ["sync", "ro"]);
        let (w, fake, _) = card();
        w.shown(true);
        w.settle().unwrap();
        assert_eq!(done(&fake), ["sync", "ro"], "nobody writes: read-only");
    }

    #[test]
    fn a_card_is_ejected_only_with_nobody_writing_and_the_umount_done() {
        let (w, fake, _) = card();
        w.shown(false);
        let backup = w.acquire("backup").unwrap();
        let e = w.eject().unwrap_err();
        assert!(format!("{e}").contains("backup writes to the card"), "{e}");
        assert!(w.standing().shown);
        drop(backup);
        done(&fake);
        fake.busy.store(true, Ordering::Relaxed);
        let e = w.eject().unwrap_err();
        assert!(format!("{e:#}").contains("busy"), "{e:#}");
        assert!(w.standing().shown, "not unmounted, not told so");
        fake.busy.store(false, Ordering::Relaxed);
        w.eject().unwrap();
        assert!(!w.standing().shown);
        assert_eq!(done(&fake), ["umount"], "read-only already");
        assert!(w.acquire("file transfer").is_err(), "gone with the umount");
        // Writable, it is written out and made read-only before the umount.
        let (w, fake, _) = card();
        w.shown(true);
        w.eject().unwrap();
        assert_eq!(done(&fake), ["sync", "ro", "umount"]);
    }

    #[test]
    fn a_card_taken_out_while_written_to_comes_to_nothing_as_its_writers_let_go() {
        let (w, fake, log) = card();
        w.shown(false);
        let backup = w.acquire("backup").unwrap();
        done(&fake);
        w.gone();
        drop(backup);
        assert!(done(&fake).is_empty(), "nothing is remounted at a place that is gone");
        assert!(log.lock().unwrap().iter().any(|l| l.contains("gone while backup wrote")));
        assert!(w.acquire("file transfer").is_err());
        w.shown(false);
        drop(w.acquire("file transfer").unwrap());
        assert_eq!(done(&fake), ["rw", "sync", "ro"], "a card put in again is written to again");
    }

    #[test]
    fn writers_on_other_threads_never_find_the_place_read_only_under_them() {
        let (w, fake, _) = card();
        w.shown(false);
        let threads: Vec<_> = (0..8)
            .map(|k| {
                let w = w.clone();
                std::thread::spawn(move || {
                    for _ in 0..200 {
                        let lease = w.acquire(&format!("writer {k}")).unwrap();
                        assert!(w.standing().writable, "writable while held");
                        drop(lease);
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let st = w.standing();
        assert!(st.writers.is_empty() && !st.writable);
        // Each read-only follows the writable before it.
        let steps: Vec<String> = done(&fake).into_iter().filter(|d| d != "sync").collect();
        assert!(steps.chunks(2).all(|c| c == ["rw", "ro"]), "{steps:?}");
    }

    // dev8.2: a writer letting go hears whether the place could be let
    // rest, each failure said apart and kept for the user, none lost.

    #[test]
    fn a_failure_to_write_out_is_told_though_the_place_was_then_made_read_only() {
        let (w, fake, _) = card();
        w.shown(false);
        let mtp = w.acquire("file transfer").unwrap();
        done(&fake);
        fake.fail_sync.store(true, Ordering::Relaxed);
        let e = mtp.end().unwrap_err();
        assert_eq!(e.write_out.as_deref(), Some("Input/output error (os error 5)"));
        assert_eq!(e.read_only, None, "made read-only after");
        assert!(e.to_string().starts_with("write out what was written:"), "{e}");
        assert_eq!(done(&fake), ["ro"]);
        let s = w.standing();
        assert!(!s.writable && s.writers.is_empty(), "no lease is left behind");
        assert_eq!(w.take_alerts(), [Alert { failed: e.clone(), after: "file transfer".into() }]);
        assert!(w.take_alerts().is_empty(), "told once");
        // Settling a read-only place does not hide what failed: it was told.
        fake.fail_sync.store(false, Ordering::Relaxed);
        assert!(w.settle().is_ok() && w.take_alerts().is_empty());
    }

    #[test]
    fn a_failure_to_make_the_place_read_only_is_said_apart_and_tried_again() {
        let (w, fake, _) = card();
        w.shown(false);
        let mtp = w.acquire("file transfer").unwrap();
        done(&fake);
        fake.fail_read_only.store(true, Ordering::Relaxed);
        let e = mtp.end().unwrap_err();
        assert_eq!((e.write_out.as_deref(), e.read_only.as_deref()), (None, Some("Device or resource busy (os error 16)")));
        assert!(w.standing().writable, "still writable");
        assert_eq!(w.take_alerts().len(), 1);
        // Tried again on every turn, the same failure is not told again.
        assert!(w.settle().is_err() && w.settle().is_err());
        assert!(w.take_alerts().is_empty());
        // A writer coming meanwhile finds it writable; once the failure
        // passes, the last one leaves it read-only.
        let again = w.acquire("file transfer").unwrap();
        fake.fail_read_only.store(false, Ordering::Relaxed);
        assert!(again.end().is_ok());
        assert!(!w.standing().writable && w.standing().stuck.is_none());
    }

    #[test]
    fn a_writer_letting_go_while_another_writes_leaves_the_place_as_it_is_and_fails_nothing() {
        let (w, fake, _) = card();
        w.shown(false);
        let mtp = w.acquire("file transfer").unwrap();
        let backup = w.acquire("backup").unwrap();
        done(&fake);
        fake.fail_sync.store(true, Ordering::Relaxed);
        fake.fail_read_only.store(true, Ordering::Relaxed);
        assert!(mtp.end().is_ok(), "nothing is tried while the backup writes");
        assert!(done(&fake).is_empty() && w.standing().writable);
        assert!(w.take_alerts().is_empty());
        drop(backup);
        assert_eq!(w.take_alerts().len(), 1, "a lease dropped is let go all the same, its failure kept");
        assert_eq!(w.take_alerts(), []);
    }

    #[test]
    fn a_card_is_not_ejected_where_what_was_written_cannot_go_out_and_says_so() {
        let (w, fake, _) = card();
        w.shown(true);
        fake.fail_sync.store(true, Ordering::Relaxed);
        let e = w.eject().unwrap_err();
        assert!(format!("{e:#}").contains("write out what was written: Input/output error"), "{e:#}");
        assert!(!done(&fake).contains(&"umount".to_string()), "no unmount after a failure");
        assert!(w.standing().shown, "it stays shown");
        // dev8.4: kept as an alert besides the eject's answer, for the
        // warning to stay (it was the answer alone in dev8.2–dev8.3).
        let alerts = w.take_alerts();
        assert!(alerts.len() == 1 && alerts[0].failed.write_out.is_some() && alerts[0].after == "ejecting", "{alerts:?}");
        // A failed unmount says so too, and leaves it shown, read-only.
        fake.fail_sync.store(false, Ordering::Relaxed);
        fake.busy.store(true, Ordering::Relaxed);
        let e = w.eject().unwrap_err();
        assert!(format!("{e:#}").contains("unmount /mnt/microsd"), "{e:#}");
        assert!(w.standing().shown && !w.standing().writable);
        fake.busy.store(false, Ordering::Relaxed);
        assert!(w.eject().is_ok());
        assert!(!w.standing().shown);
    }

    // dev8.4: an eject that fails to write out or to make the place
    // read-only keeps the failure as an alert, as letting go and settling
    // do, once; an unmount refused is no such failure.

    #[test]
    fn an_eject_that_cannot_let_the_place_rest_keeps_the_failure_once_whatever_comes_after() {
        for (sync, read_only) in [(true, false), (false, true), (true, true)] {
            let (w, fake, _) = card();
            w.shown(true);
            fake.fail_sync.store(sync, Ordering::Relaxed);
            fake.fail_read_only.store(read_only, Ordering::Relaxed);
            assert!(w.eject().is_err());
            let alerts = w.take_alerts();
            assert_eq!(alerts.len(), 1, "{sync} {read_only}: kept once");
            let failed = &alerts[0].failed;
            assert_eq!((failed.write_out.is_some(), failed.read_only.is_some()), (sync, read_only), "both told apart");
            assert_eq!(w.standing().writable, read_only, "left writable only where it could not be made read-only");
            if read_only {
                // Left writable: the same failure met again, as it settles
                // or is ejected again, is not kept again.
                let _ = w.settle();
                assert!(w.eject().is_err());
                assert!(w.take_alerts().is_empty(), "{sync} {read_only}: not again");
                // Put right, it settles, and ejects, with nothing more kept.
                fake.fail_sync.store(false, Ordering::Relaxed);
                fake.fail_read_only.store(false, Ordering::Relaxed);
                assert!(w.settle().is_ok());
            }
            // Read-only, as after writing out alone failed, it is ejected
            // with nothing more kept: the alert kept stays the user's to
            // read (the warning of what may be lost).
            assert!(w.eject().is_ok() && !w.standing().shown);
            assert!(w.take_alerts().is_empty());
        }
    }

    #[test]
    fn a_settle_s_failure_then_an_eject_s_and_another_kind_are_each_kept_once() {
        let (w, fake, _) = card();
        w.shown(true);
        fake.fail_read_only.store(true, Ordering::Relaxed);
        assert!(w.settle().is_err());
        assert_eq!(w.take_alerts().len(), 1, "settling keeps it");
        assert!(w.eject().is_err());
        assert!(w.take_alerts().is_empty(), "the eject meets the same failure: not kept again");
        // Another failure now, writing out as well: kept.
        fake.fail_sync.store(true, Ordering::Relaxed);
        assert!(w.eject().is_err());
        let alerts = w.take_alerts();
        assert!(alerts.len() == 1 && alerts[0].failed.write_out.is_some() && alerts[0].failed.read_only.is_some(), "{alerts:?}");
    }

    #[test]
    fn an_unmount_refused_on_a_read_only_place_is_no_failure_to_let_it_rest() {
        let (w, fake, _) = card();
        w.shown(false);
        fake.busy.store(true, Ordering::Relaxed);
        let e = w.eject().unwrap_err();
        assert!(format!("{e:#}").contains("busy"), "{e:#}");
        assert!(w.take_alerts().is_empty(), "EBUSY of the unmount is the eject's answer alone");
        assert!(w.standing().shown && !w.standing().writable);
    }
}
