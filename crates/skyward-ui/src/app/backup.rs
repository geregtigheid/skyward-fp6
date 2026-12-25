//! The backup and restore pages, and the page that follows either at work.

use super::*;

/// What a backup can take, in the order the backup page lists it.
pub const BACKUP_PARTS: [Text; 5] = [
    texts::backup::part::BOOT,
    texts::backup::part::SYSTEM,
    texts::backup::part::DATA,
    texts::backup::part::MEDIA,
    texts::backup::part::MODEM,
];

/// Where the data partition's files and the users' own in internal storage
/// are among [`BACKUP_PARTS`]: both are read and written only with every
/// user's files open.
pub const DATA_PART: usize = 2;
pub const MEDIA_PART: usize = 3;
/// Where the baseband's partitions and EFS are among [`BACKUP_PARTS`].
pub const EFS_PART: usize = 4;
/// Where the system's partitions are among [`BACKUP_PARTS`]: restored only
/// the Classic way.
pub const SYSTEM_PART: usize = 1;

/// A backup found in a place's Skyward/backups folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupEntry {
    pub place: Place,
    /// Its folder's name: when it was begun.
    pub name: String,
    /// What it holds, as its manifest records it, or why that cannot be
    /// read: a backup that did not finish has none.
    pub held: Result<Held, String>,
}

/// What a backup holds, and where it was made.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    /// When it was made, in Unix seconds.
    pub made: i64,
    /// The bytes its files take.
    pub size: u64,
    /// Which of [`BACKUP_PARTS`] it holds.
    pub parts: [bool; 5],
    /// The phone it was made on, by its codename, the system it ran, as
    /// its version reads, and the slot it was made from.
    pub device: String,
    pub system: Option<String>,
    pub slot: Option<Slot>,
    /// Why it did not pass its check once it was written, where it did not:
    /// it is not restored until a check of it again passes.
    pub check_failed: Option<String>,
    /// What is to be known of how it was made.
    pub notes: Vec<String>,
}

/// A restore that did not end, as its note keeps it: the phone starts in
/// the recovery until a restore of the same parts ends, or the user starts
/// the system all the same.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unfinished {
    /// The backup, by its place and its folder's name, and the folder.
    pub place: Place,
    pub name: String,
    pub folder: String,
    /// The parts it was writing, by name, and as [`BACKUP_PARTS`] go.
    pub names: Vec<String>,
    pub parts: [bool; 5],
    /// The error it stopped on, where it said one; none where it was cut
    /// off, why not known. With `partial`, it wrote all but entries left
    /// out as the user chose, which this sums up.
    pub failed: Option<String>,
    pub partial: bool,
    /// How many times a restore of these parts began writing.
    pub attempts: u32,
    /// What it did, where it kept a log.
    pub log: Option<String>,
    /// How it was restoring internal storage.
    pub media: UnfinishedMedia,
}

/// How a restore not ended was restoring internal storage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnfinishedMedia {
    /// It was not restoring internal storage.
    #[default]
    None,
    Merge,
    Mirror,
    /// A Skyward before began it, which did not note how: it is not known.
    Unknown,
}

/// Backing up or restoring, as its page shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupJob {
    /// Restoring a backup, rather than making one.
    pub restore: bool,
    /// Where the backup goes, or comes from.
    pub place: Place,
    /// Each part is read back to check it: all once they are written, for a
    /// backup; all before any is written, for a restore.
    pub checks: bool,
    /// The parts it goes through, by name with their bytes; none while it
    /// still measures them.
    pub plan: Vec<(String, u64)>,
    pub at: Option<BackupAt>,
    pub outcome: Option<BackupEnd>,
    /// Stopping was asked for and is under way.
    pub stopping: bool,
    /// Checking the backup of this name again, rather than making one.
    pub again: Option<String>,
    /// An entry the restore could not put back, which it waits for the user
    /// to decide on.
    pub question: Option<FileQuestion>,
    /// What mirroring internal storage takes away, which the restore waits
    /// for the user to agree to, nothing written yet.
    pub mirror: Option<MirrorAsk>,
}

/// How many of the entries mirroring takes away its question lists.
pub const MIRROR_SHOWN: usize = 20;

/// What mirroring internal storage takes away, as the restore asks about it
/// (dev8.1): how many entries and bytes of files, the first
/// [`MIRROR_SHOWN`] of them in the order of their paths, and where the
/// whole list was saved, or why it could not be. The entries are those
/// counted and agreed to, not a look of their own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorAsk {
    pub entries: u64,
    pub bytes: u64,
    pub first: Vec<MirrorEntry>,
    pub list: Result<String, String>,
    /// Why a list of an earlier preview may still be where the whole list
    /// goes, where it could not be taken away (dev8.2): then the file there
    /// is not this one's, as its first lines say.
    pub earlier: Option<String>,
}

/// An entry mirroring takes away: its path from /data/media as a person
/// reads it, what it is, and a file's bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MirrorEntry {
    pub path: String,
    pub kind: MirrorKind,
    pub bytes: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MirrorKind {
    File,
    Folder,
    Link,
    Other,
}

/// An entry a restore could not put back for a reason of its own: where it
/// goes, whether it is a folder, why, what similar failures share, and
/// whether what the phone had there was already changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileQuestion {
    pub path: String,
    pub folder: bool,
    pub why: String,
    pub similar: String,
    pub changed: bool,
}

/// What the user chose about an entry that could not be put back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    Skip,
    SkipSimilar,
    Abort,
}

/// The part under way, by its place in the plan, and how far it has come:
/// bytes done of how many in this pass over it, and whether this is the
/// pass that checks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BackupAt {
    pub item: usize,
    pub done: u64,
    pub of: u64,
    pub checking: bool,
}

/// How backing up or restoring ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupEnd {
    /// A backup made, in the folder of this name: with why its check once
    /// written failed, where it did, the backup kept all the same; and what
    /// is to be known of how it was made.
    Saved { name: String, failed_check: Option<String>, notes: Vec<String> },
    /// A backup restored, but for what it held in the folders of users gone
    /// since, which only the system makes: where those were. With the files
    /// put back without their fs-verity check, and why, the first few.
    /// And the entries left out as the user chose, how many and the first
    /// few with why: a restore that ended in part.
    /// With how internal storage was restored, where it was: mirrored, and
    /// how many entries the backup does not hold were taken away.
    Restored { unmade: Vec<String>, verity_lost: usize, verity_some: Vec<String>, left: usize, left_some: Vec<String>, media: Option<(bool, u64)> },
    /// A backup checked again: whether it read back whole, and why not.
    Checked(Result<(), String>),
    /// Stopped as asked: a backup stopped leaves nothing of itself, and a
    /// restore stops only while nothing is written.
    Stopped,
    Refused(BackupRefusal),
    /// What went wrong, as the system says it.
    Failed(String),
}

/// Why backing up or restoring did not start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupRefusal {
    /// Too little room where the backup goes: the bytes it takes, and the
    /// bytes free.
    Room { needed: u64, free: u64 },
    /// An update is in flight, and the slot's partitions in super are its
    /// to change.
    Update(SnapshotState),
    /// The backup was made on another phone, by its codename.
    OtherPhone(String),
    /// This partition is not the size it was backed up at, as after an
    /// update.
    Resized(String),
    /// The data partition was backed up on a newer Android than the phone
    /// runs, which does not read its files: the release the backup was
    /// made on, and the phone's.
    OlderAndroid { was: String, now: String },
    /// The backup did not pass its check once it was written, for this
    /// reason; it is checked again first.
    Unchecked(String),
}

impl App {
    /// What was found in the places looked in for backups: the newest
    /// first, by when each was made, and those that cannot be read after
    /// them, by their folder's name, which is when each was begun.
    pub fn set_backups(&mut self, backups: Vec<BackupEntry>) {
        self.set_backups_at(backups, 0);
    }

    /// The same, `now` being when they were found.
    pub fn set_backups_at(&mut self, mut backups: Vec<BackupEntry>, now: u64) {
        let key = |e: &BackupEntry| (e.held.is_ok(), e.held.as_ref().map_or(0, |h| h.made), e.name.clone());
        backups.sort_by_key(|e| std::cmp::Reverse(key(e)));
        self.state.backups = backups;
        // A restore again goes to its backup's page, the parts it was
        // writing ticked; one not found waits on the list for its place.
        if let Some((place, name, parts)) = self.state.retry.take()
            && self.screen() == Screen::Restore
        {
            match self.state.backups.iter().find(|b| b.place == place && b.name == name) {
                Some(entry) => {
                    self.state.restore = Some((entry.clone(), parts));
                    self.state.asking_delete = false;
                    self.state.confirm = 0.0;
                    self.open(Screen::RestoreBackup);
                }
                None => {
                    let l = self.state.lang;
                    self.say(l.pick(texts::toast::BACKUP_NOT_FOUND), now);
                }
            }
        }
        self.refresh();
    }

    /// How the date and time are known, as the recovery set the clock.
    pub fn set_clock(&mut self, clock: Clock, now: u64) {
        let was = self.state.clock;
        self.state.clock = clock;
        if let (Clock::ByHand { .. }, Screen::SetTime) = (clock, self.screen()) {
            self.say(self.state.lang.pick(texts::clock::SET_DONE), now);
            let _ = self.back(now);
        }
        if was != clock {
            self.refresh();
        }
    }

    /// A restore that did not end, as the recovery found its note, or
    /// none: the page that tells of it opens where it is the first the
    /// user sees.
    pub fn set_unfinished(&mut self, unfinished: Option<Unfinished>, open: bool) {
        let some = unfinished.is_some();
        self.state.unfinished = unfinished;
        self.state.unfinished_log = false;
        self.state.asking_start = false;
        if some && open {
            self.open(Screen::RestoreUnfinished);
        }
        self.refresh();
    }

    /// Look for backups in the places that can be read now.
    pub(super) fn find_backups(&self) -> Effect {
        Effect::FindBackups {
            storage: self.state.place_open(Place::Storage),
            usb: self.state.place_open(Place::UsbDrive),
            card: self.state.place_open(Place::SdCard),
        }
    }

    /// Backing up, or restoring, has begun: its page shows how far it comes.
    /// `checks` when each part is read back to check it.
    pub fn backup_started(&mut self, restore: bool, place: Place, checks: bool) {
        self.state.backup_job = Some(BackupJob { restore, place, checks, plan: Vec::new(), at: None, outcome: None, stopping: false, again: None, question: None, mirror: None });
        self.open_job_page();
    }

    /// Open the page of the work just begun. It shows the one job there
    /// is: the page of the job before, left under pages opened from it (a
    /// restore begun again from its end), goes, or going back would come
    /// to it with no job to show (dev7.3 acceptance, Ж.4).
    fn open_job_page(&mut self) {
        self.leave(false);
        self.stack.retain(|(s, ..)| *s != Screen::BackupJob);
        self.push(Screen::BackupJob);
    }

    /// The restore could not put an entry back and waits for the user: the
    /// page asks, lit, and stays lit while it does.
    pub fn backup_asked(&mut self, question: FileQuestion, now: u64) {
        let job = self.state.backup_job.as_mut().expect("only a restore under way asks");
        job.question = Some(question);
        self.wake(now);
        self.refresh();
    }

    /// A question about an entry, or about mirroring, waits for the user's
    /// answer.
    pub(super) fn asking(&self) -> bool {
        self.state.backup_job.as_ref().is_some_and(|j| j.question.is_some() || j.mirror.is_some())
    }

    /// The restore, nothing written yet, asks whether to take away what
    /// mirroring internal storage takes: the page asks, lit.
    pub fn mirror_asked(&mut self, ask: MirrorAsk, now: u64) {
        let job = self.state.backup_job.as_mut().expect("only a restore under way asks");
        job.mirror = Some(ask);
        self.wake(now);
        self.refresh();
    }

    /// Checking the backup `name` in `place` again has begun.
    pub fn check_started(&mut self, place: Place, name: String) {
        self.state.backup_job = Some(BackupJob { restore: false, place, checks: true, plan: Vec::new(), at: None, outcome: None, stopping: false, again: Some(name), question: None, mirror: None });
        self.open_job_page();
    }

    /// The parts the work goes through, once they are measured.
    pub fn backup_plan(&mut self, plan: Vec<(String, u64)>) {
        self.state.backup_job.as_mut().expect("only work under way is measured").plan = plan;
        if self.screen() == Screen::BackupJob {
            self.refresh();
        }
    }

    /// How far the work has come.
    pub fn backup_at(&mut self, at: BackupAt) {
        self.state.backup_job.as_mut().expect("only work under way moves on").at = Some(at);
        if self.screen() == Screen::BackupJob {
            self.refresh();
        }
    }

    /// Backing up or restoring has ended: its page says how, lit for the
    /// user to read.
    pub fn backup_ended(&mut self, end: BackupEnd, now: u64) {
        let job = self.state.backup_job.as_mut().expect("only work under way ends");
        job.stopping = false;
        // A backup that checks now is one that may be restored: the
        // restore page and the list say so at once.
        if let (BackupEnd::Checked(Ok(())), Some(name)) = (&end, &job.again) {
            let place = job.place;
            let passed = |e: &mut BackupEntry| {
                if e.place == place && &e.name == name
                    && let Ok(held) = e.held.as_mut()
                {
                    held.check_failed = None;
                }
            };
            self.state.backups.iter_mut().for_each(passed);
            if let Some((entry, _)) = self.state.restore.as_mut() {
                passed(entry);
            }
        }
        // A restore that wrote all ends one that did not; one that left
        // entries out does not.
        if matches!(end, BackupEnd::Restored { left: 0, .. }) {
            self.state.unfinished = None;
        }
        let job = self.state.backup_job.as_mut().expect("only work under way ends");
        job.question = None;
        job.mirror = None;
        job.outcome = Some(end);
        self.wake(now);
        self.refresh();
    }

    /// How deleting the backup the restore page shows went: deleted, the
    /// page goes, and the backups left are looked for; not, why.
    pub fn backup_deleted(&mut self, outcome: Result<(), String>, now: u64) -> Vec<Effect> {
        match outcome {
            // One just made that did not pass its check goes with its
            // page, back to the backup page to make another.
            Ok(()) if self.screen() == Screen::BackupJob => {
                self.state.asking_delete = false;
                self.state.backup_job = None;
                self.leave(true);
                self.stack.pop();
                self.settle_page();
                self.refresh();
                self.say(self.state.lang.pick(texts::toast::DELETED), now);
                Vec::new()
            }
            Ok(()) => {
                self.state.restore = None;
                self.state.asking_delete = false;
                if self.screen() == Screen::RestoreBackup {
                    self.leave(true);
                    self.stack.pop();
                    self.settle_page();
                }
                self.refresh();
                self.say(self.state.lang.pick(texts::toast::DELETED), now);
                vec![self.find_backups()]
            }
            Err(why) => {
                self.report(&texts::files::job::delete_failed(self.state.lang, why), now);
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    #[test]
    fn a_backup_takes_what_is_ticked_to_where_it_is_sent() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Backup, &f, &i);
        assert_eq!(app.state.backup, [true, true, false, false, true]);
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "internal storage waits for the data partition");
        assert_eq!(app.deadline(0), Some(TOAST_MS), "and says so");
        // The owner's files open first; another user's still wait.
        app.data_waiting(Some((10, Keys::Digits)));
        let first = Effect::Backup { parts: [true, true, false, false, true], place: Place::Storage, compress: false, verify: true };
        assert_eq!(swipe(&mut app, &f, &i, Confirm::Backup), vec![first]);
        tap(&mut app, &f, &i, Action::BackupPart(MEDIA_PART));
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "the users' own files are backed up only with every user's files open");
        tap(&mut app, &f, &i, Action::BackupPart(MEDIA_PART));
        tap(&mut app, &f, &i, Action::BackupPart(DATA_PART));
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "and so is the data partition");
        app.data_waiting(None);
        tap(&mut app, &f, &i, Action::BackupPart(0));
        assert_eq!(app.state.backup, [false, true, true, false, true]);
        tap(&mut app, &f, &i, Action::BackupTo(Place::UsbDrive));
        tap(&mut app, &f, &i, Action::Toggle(Switch::Compress));
        tap(&mut app, &f, &i, Action::Toggle(Switch::Verify));
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "no drive is plugged in");
        app.set_usb_drive(Some(UsbDrive::Shown));
        tap(&mut app, &f, &i, Action::BackupPart(MEDIA_PART));
        let second = Effect::Backup { parts: [false, true, true, true, true], place: Place::UsbDrive, compress: true, verify: false };
        assert_eq!(swipe(&mut app, &f, &i, Confirm::Backup), vec![second]);
        for k in 1..5 {
            tap(&mut app, &f, &i, Action::BackupPart(k));
        }
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "nothing ticked, nothing backed up");
    }

    /// A backup found in `place`, made at `made`, holding `parts`.
    fn found(place: Place, made: i64, parts: [bool; 5]) -> BackupEntry {
        let held = Held {
            made,
            size: 6_200_000_000,
            parts,
            device: "ishtar".into(),
            system: Some("OS3.0.305.0.WMACNXM".into()),
            slot: Some(Slot::B),
            check_failed: None,
            notes: Vec::new(),
        };
        BackupEntry { place, name: fmt::stamp(made, State::default().zone()), held: Ok(held) }
    }

    #[test]
    fn backups_found_are_listed_newest_first_and_those_unread_last() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Restore)), vec![Effect::FindBackups { storage: false, usb: false, card: false }]);
        let unread = BackupEntry { place: Place::Storage, name: "20261021-150000".into(), held: Err("read backup.toml: not found".into()) };
        let (old, new) = (found(Place::UsbDrive, 1_792_000_000, [true; 5]), found(Place::Storage, 1_792_348_260, [true; 5]));
        app.set_backups(vec![unread.clone(), old.clone(), new.clone()]);
        assert_eq!(app.state.backups, [new, old, unread]);
        let opens = app.frame(&f, &i).hits.iter().filter(|h| matches!(h.action, Action::OpenBackup(_))).count();
        assert_eq!(opens, 3, "each opens, one that cannot be read to be deleted");
    }

    #[test]
    fn a_backup_found_opens_to_choose_what_to_restore() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert_eq!(hits, [Action::RestoreMode(false), Action::RestoreMode(true)], "nothing found, nothing to open but the ways to restore");
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [true, true, false, false, true])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        assert_eq!(app.screen(), Screen::RestoreBackup);
        let parts: Vec<Action> =
            app.frame(&f, &i).hits.iter().map(|h| h.action).filter(|a| matches!(a, Action::RestorePart(_))).collect();
        assert_eq!(parts, [Action::RestorePart(0), Action::RestorePart(1), Action::RestorePart(4)], "only what the backup holds");
        tap(&mut app, &f, &i, Action::RestorePart(1));
        assert_eq!(app.state.restore.as_ref().map(|r| r.1), Some([true, false, false, false, true]));
        let name = fmt::stamp(1_792_348_260, State::default().zone());
        assert_eq!(swipe(&mut app, &f, &i, Confirm::Restore), vec![Effect::Restore {
            place: Place::Storage,
            name: name.clone(),
            parts: [true, false, false, false, true],
            mirror: false
        }]);
        for k in [0, 4] {
            tap(&mut app, &f, &i, Action::RestorePart(k));
        }
        assert!(swipe(&mut app, &f, &i, Confirm::Restore).is_empty(), "nothing ticked, nothing restored");
        assert_eq!(app.key(Key::Back, 0), vec![Effect::FindBackups { storage: false, usb: false, card: false }], "back on the list, it is looked for again");
        assert_eq!((app.screen(), app.state.restore.clone()), (Screen::Restore, None));
    }

    #[test]
    fn a_data_backup_is_restored_only_with_every_users_files_open() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [false, false, true, true, false])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        assert!(swipe(&mut app, &f, &i, Confirm::Restore).is_empty());
        assert_eq!(app.deadline(0), Some(TOAST_MS), "the page says to decrypt first");
        tap(&mut app, &f, &i, Action::RestorePart(DATA_PART));
        assert!(swipe(&mut app, &f, &i, Confirm::Restore).is_empty(), "the users' own files wait for it as the data partition does");
        assert_eq!(toast(&app), Some("恢复 data 分区或内部存储需先完成「解密」"));
        tap(&mut app, &f, &i, Action::RestorePart(DATA_PART));
        app.data_waiting(None);
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { parts: [false, false, true, true, false], .. }]), "{fx:?}");
    }

    #[test]
    fn a_data_partition_erased_is_restored_once_the_system_has_made_it_again() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.set_usb_drive(Some(UsbDrive::Shown));
        app.set_backups(vec![found(Place::UsbDrive, 1_792_348_260, [true, false, true, true, false])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        app.state.data = Data::Erased;
        assert!(swipe(&mut app, &f, &i, Confirm::Restore).is_empty(), "there is nothing yet to put the files into");
        assert_eq!(toast(&app), Some("data 分区已清除，需先启动一次系统，重新创建后再恢复"), "and the page says what makes it");
        for k in [DATA_PART, MEDIA_PART] {
            tap(&mut app, &f, &i, Action::RestorePart(k));
        }
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { parts: [true, false, false, false, false], .. }]), "the boot partitions wait for nothing: {fx:?}");
    }

    #[test]
    fn a_backup_made_on_another_phone_is_not_restored_here() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        let mut other = found(Place::Storage, 1_792_348_260, [true; 5]);
        other.held.as_mut().unwrap().device = "aurora".into();
        let unread = BackupEntry { place: Place::Storage, name: "20261021-150000".into(), held: Err("read backup.toml: not found".into()) };
        app.set_backups(vec![other, unread]);
        for k in 0..2 {
            tap(&mut app, &f, &i, Action::OpenBackup(k));
            let actions: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
            assert!(!actions.contains(&Action::Confirm(Confirm::Restore)) && actions.contains(&Action::AskDelete), "{k}: {actions:?}");
            app.key(Key::Back, 0);
        }
    }

    #[test]
    fn a_backup_is_deleted_once_a_swipe_confirms_it() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.data_waiting(None);
        let entry = found(Place::Storage, 1_792_348_260, [true; 5]);
        app.set_backups(vec![entry.clone()]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::Confirm(Confirm::DeleteBackup)), "asked for first");
        tap(&mut app, &f, &i, Action::AskDelete);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::DeleteBackup), vec![Effect::DeleteBackup { place: Place::Storage, name: entry.name }]);
        assert!(app.backup_deleted(Err("Permission denied".into()), 0).is_empty());
        assert_eq!(app.screen(), Screen::RestoreBackup, "not deleted, the page stays and says why");
        assert_eq!(app.backup_deleted(Ok(()), 0), vec![Effect::FindBackups { storage: true, usb: false, card: false }]);
        assert_eq!((app.screen(), app.state.restore.clone()), (Screen::Restore, None));
    }

    #[test]
    fn a_backup_meant_for_the_card_waits_for_it_and_never_goes_to_internal_storage() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Backup, &f, &i);
        app.state.card_slot = true;
        app.refresh();
        app.data_waiting(None);
        tap(&mut app, &f, &i, Action::BackupTo(Place::SdCard));
        assert_eq!(app.state.backup_to, Place::SdCard, "a phone with a slot offers its card");
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "no card is in, and internal storage, open, does not stand in");
        app.set_sd_card(Some(UsbDrive::Unreadable("mmcblk0 holds no filesystem the kernel reads".into())));
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "nor while the card cannot be read");
        app.set_usb_drive(Some(UsbDrive::Shown));
        assert!(swipe(&mut app, &f, &i, Confirm::Backup).is_empty(), "nor does a USB drive");
        app.set_sd_card(Some(UsbDrive::Shown));
        let to_card = Effect::Backup { parts: [true, true, false, false, true], place: Place::SdCard, compress: false, verify: true };
        assert_eq!(swipe(&mut app, &f, &i, Confirm::Backup), vec![to_card]);
    }

    #[test]
    fn a_backup_on_a_card_taken_out_leaves_its_page_and_the_drive_s_stay() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.card_slot = true;
        app.set_usb_drive(Some(UsbDrive::Shown));
        assert_eq!(app.set_sd_card(Some(UsbDrive::Shown)), Vec::new(), "nothing to read away from its pages");
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Restore)), vec![Effect::FindBackups { storage: false, usb: true, card: true }]);
        app.set_backups(vec![found(Place::SdCard, 1_792_348_260, [true; 5]), found(Place::UsbDrive, 1_792_000_000, [true; 5])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        assert_eq!(app.state.restore.as_ref().map(|(e, _)| e.place), Some(Place::SdCard));
        assert_eq!(app.set_sd_card(None), vec![Effect::FindBackups { storage: false, usb: true, card: false }]);
        assert_eq!((app.screen(), app.state.restore.clone()), (Screen::Restore, None));
        assert!(app.state.place_open(Place::UsbDrive), "the USB drive is apart from the card");
    }

    #[test]
    fn a_backup_on_a_drive_pulled_out_leaves_its_page() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.set_usb_drive(Some(UsbDrive::Shown));
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Restore)), vec![Effect::FindBackups { storage: false, usb: true, card: false }]);
        app.set_backups(vec![found(Place::UsbDrive, 1_792_348_260, [true; 5])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        assert_eq!(app.set_usb_drive(None), vec![Effect::FindBackups { storage: false, usb: false, card: false }]);
        assert_eq!((app.screen(), app.state.restore.clone()), (Screen::Restore, None));
        assert_eq!(app.set_usb_drive(Some(UsbDrive::Shown)), vec![Effect::FindBackups { storage: false, usb: true, card: false }], "one plugged in is looked in");
    }

    #[test]
    fn backing_up_shows_how_far_it_has_come_and_stops_when_asked() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Backup, &f, &i);
        app.data_waiting(None);
        app.backup_started(false, Place::Storage, true);
        assert_eq!(app.screen(), Screen::BackupJob);
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::BackupJob, "the page stays while the backup goes on");
        app.backup_plan(vec![("boot".into(), 200), ("system".into(), 800)]);
        app.backup_at(BackupAt { item: 1, done: 400, of: 800, checking: false });
        assert_eq!(tap(&mut app, &f, &i, Action::StopBackup), vec![Effect::StopBackup]);
        assert!(app.state.backup_job.as_ref().unwrap().stopping);
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::StopBackup), "only one stop is asked for");
        app.backup_ended(BackupEnd::Stopped, 0);
        tap_at(&mut app, &f, &i, Action::Back, 1000);
        assert_eq!((app.screen(), app.state.backup_job.clone()), (Screen::Backup, None));
    }

    #[test]
    fn a_restore_checks_its_backup_first_and_goes_on_to_its_end_once_writing() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [true; 5])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        app.backup_started(true, Place::Storage, true);
        app.backup_plan(vec![("boot".into(), 200), ("data".into(), 800)]);
        app.backup_at(BackupAt { item: 0, done: 100, of: 200, checking: true });
        let stops = |app: &mut App| app.frame(&f, &i).hits.iter().any(|h| h.action == Action::StopBackup);
        assert!(stops(&mut app), "nothing is written while the backup is checked");
        app.backup_at(BackupAt { item: 0, done: 0, of: 400, checking: false });
        assert!(!stops(&mut app), "what has begun to be written is not stopped");
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::BackupJob);
        app.backup_ended(BackupEnd::Restored { unmade: vec!["/data/user/10".into()], verity_lost: 0, verity_some: Vec::new(), left: 0, left_some: Vec::new(), media: None }, 0);
        assert_eq!(tap_at(&mut app, &f, &i, Action::RebootTo(Target::System), 1000), vec![Effect::Reboot(Target::System)]);
    }

    fn actions(app: &mut App, f: &Fonts, i: &DeviceInfo) -> Vec<Action> {
        app.frame(f, i).hits.iter().map(|h| h.action).collect()
    }

    /// A backup that did not pass its check when it was made is offered a
    /// check, not a restore, until a check of it passes.
    #[test]
    fn a_backup_that_did_not_pass_its_check_is_checked_again_before_it_is_restored() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.data_waiting(None);
        let mut failed = found(Place::Storage, 1_792_348_260, [false, false, true, false, false]);
        failed.held.as_mut().unwrap().check_failed = Some("check data: read what the archive holds of app-ephemeral: malformed pax extension".into());
        let name = failed.name.clone();
        app.set_backups(vec![failed]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        let offered = actions(&mut app, &f, &i);
        assert!(offered.contains(&Action::CheckBackup) && !offered.contains(&Action::Confirm(Confirm::Restore)), "{offered:?}");
        assert_eq!(tap(&mut app, &f, &i, Action::CheckBackup), vec![Effect::CheckBackup { place: Place::Storage, name: name.clone() }]);
        app.check_started(Place::Storage, name.clone());
        app.backup_plan(vec![("data".into(), 800)]);
        app.backup_at(BackupAt { item: 0, done: 400, of: 800, checking: true });
        assert!(actions(&mut app, &f, &i).contains(&Action::StopBackup), "a check writes nothing and stops when asked");
        app.backup_ended(BackupEnd::Checked(Ok(())), 0);
        tap_at(&mut app, &f, &i, Action::Back, 1000);
        assert_eq!(app.screen(), Screen::RestoreBackup);
        assert!(actions(&mut app, &f, &i).contains(&Action::Confirm(Confirm::Restore)), "checked, it is restored");
        assert_eq!(app.state.backups[0].held.as_ref().unwrap().check_failed, None);
    }

    /// One just made that did not pass its check is kept, and deleted only
    /// when the user asks and slides to confirm.
    #[test]
    fn a_backup_just_made_that_did_not_pass_its_check_is_kept_unless_deleted() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Backup, &f, &i);
        app.backup_started(false, Place::SdCard, true);
        app.backup_plan(vec![("data".into(), 800)]);
        app.backup_at(BackupAt { item: 0, done: 800, of: 800, checking: true });
        let name = "19700103-092340".to_string();
        app.backup_ended(BackupEnd::Saved { name: name.clone(), failed_check: Some("check data: malformed pax extension".into()), notes: Vec::new() }, 0);
        let offered = actions(&mut app, &f, &i);
        assert!(offered.contains(&Action::AskDelete) && !offered.contains(&Action::Confirm(Confirm::DeleteBackup)), "asked first: {offered:?}");
        // The page is lit for the user to read once the backup ends; a
        // second on, it takes touches.
        tap_at(&mut app, &f, &i, Action::AskDelete, 1000);
        assert!(actions(&mut app, &f, &i).contains(&Action::Confirm(Confirm::DeleteBackup)), "the swipe is offered once asked");
        assert_eq!(app.confirmed(Confirm::DeleteBackup, 1000), vec![Effect::DeleteBackup { place: Place::SdCard, name }]);
        assert!(app.backup_deleted(Ok(()), 0).is_empty());
        assert_eq!((app.screen(), app.state.backup_job.clone(), app.state.asking_delete), (Screen::Backup, None, false), "back to make another");
    }

    /// One made with persist read unfrozen is kept, with the note, unless
    /// the user deletes it.
    #[test]
    fn a_backup_made_with_a_warning_is_kept_unless_deleted() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Backup, &f, &i);
        app.backup_started(false, Place::SdCard, true);
        let note = "persist was read while mounted at /odm/persist without being frozen".to_string();
        app.backup_ended(BackupEnd::Saved { name: "20261128-120000".into(), failed_check: None, notes: vec![note] }, 0);
        tap_at(&mut app, &f, &i, Action::AskDelete, 1000);
        assert_eq!(app.confirmed(Confirm::DeleteBackup, 1000), vec![Effect::DeleteBackup { place: Place::SdCard, name: "20261128-120000".into() }]);
        app.backup_started(false, Place::SdCard, true);
        app.backup_ended(BackupEnd::Saved { name: "20261128-130000".into(), failed_check: None, notes: Vec::new() }, 0);
        assert!(!actions(&mut app, &f, &i).contains(&Action::AskDelete), "one made whole and checked is just done");
    }

    fn unfinished() -> Unfinished {
        Unfinished {
            place: Place::SdCard,
            name: "19700103-092340".into(),
            folder: "/mnt/microsd/Skyward/backups/19700103-092340".into(),
            names: vec!["data".into()],
            parts: [false, false, true, false, false],
            failed: None,
            partial: false,
            attempts: 1,
            log: Some("restore of data from /mnt/microsd/Skyward/backups/19700103-092340".into()),
            media: UnfinishedMedia::None,
        }
    }

    /// A restore that did not end opens its page, keeps the system from
    /// being started but on that page, and is restored again through the
    /// backup's own page, its parts ticked.
    #[test]
    fn a_restore_that_did_not_end_keeps_the_phone_here_until_the_user_chooses() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.card_slot = true;
        app.set_sd_card(Some(UsbDrive::Shown));
        app.set_unfinished(Some(unfinished()), true);
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        let offered = actions(&mut app, &f, &i);
        for a in [Action::RetryRestore(false), Action::RestoreLog, Action::Dismiss, Action::AskStartAnyway] {
            assert!(offered.contains(&a), "{a:?} in {offered:?}");
        }
        assert!(!offered.contains(&Action::Confirm(Confirm::StartAnyway)), "asked first");
        assert!(app.act(Action::RebootTo(Target::System), 0).is_empty(), "the system does not start over it");
        assert_eq!(app.screen(), Screen::RestoreUnfinished, "its page stays to choose on");
        assert_eq!(app.act(Action::RebootTo(Target::Recovery), 0), vec![Effect::Reboot(Target::Recovery)], "anywhere else is let be");
        tap(&mut app, &f, &i, Action::RestoreLog);
        assert!(app.state.unfinished_log);
        assert_eq!(tap(&mut app, &f, &i, Action::RetryRestore(false)), vec![Effect::FindBackups { storage: false, usb: false, card: true }]);
        assert_eq!(app.screen(), Screen::Restore);
        app.set_backups(vec![found(Place::SdCard, 1_792_348_260, [true; 5]), BackupEntry { name: "19700103-092340".into(), ..found(Place::SdCard, 203_020, [true; 5]) }]);
        assert_eq!(app.screen(), Screen::RestoreBackup);
        assert_eq!(app.state.restore.as_ref().map(|(e, parts)| (e.name.as_str(), *parts)), Some(("19700103-092340", [false, false, true, false, false])));
        app.backup_started(true, Place::SdCard, true);
        app.backup_ended(
            BackupEnd::Restored { unmade: Vec::new(), verity_lost: 64, verity_some: vec!["/data/system/packages.xml (Operation not supported)".into()], left: 0, left_some: Vec::new(), media: None },
            0,
        );
        assert_eq!(app.state.unfinished, None, "a restore that wrote all ends it");
        assert_eq!(app.act(Action::RebootTo(Target::System), 1000), vec![Effect::Reboot(Target::System)]);
    }

    #[test]
    fn the_system_is_started_over_a_restore_not_ended_only_by_a_swipe() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.set_unfinished(Some(Unfinished { failed: Some("restore /data/x: No space left on device".into()), ..unfinished() }), false);
        assert_eq!(app.screen(), Screen::Home, "opened only where asked to");
        assert!(actions(&mut app, &f, &i).contains(&Action::Open(Screen::RestoreUnfinished)), "the home page tells of it");
        tap(&mut app, &f, &i, Action::Open(Screen::RestoreUnfinished));
        tap(&mut app, &f, &i, Action::AskStartAnyway);
        assert_eq!(swipe(&mut app, &f, &i, Confirm::StartAnyway), vec![Effect::StartAnyway]);
    }

    // On the FP6 a stray short press of the power key, in one of the
    // restores, may have started the system. With the keys working the
    // pages already, the page of a restore not ended opens with nothing
    // chosen on it: a hold works nothing, and a short press only turns the
    // panel off (dev8.1). Asking to start the system all the same takes that
    // control chosen with the volume keys and held, and starting it the
    // swipe's knob held to its end.
    #[test]
    fn a_stray_power_press_on_the_page_of_a_restore_not_ended_works_nothing() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.frame(&f, &i);
        press(&mut app, Key::VolumeDown, 0);
        assert!(app.keys, "the keys work the pages");
        app.set_unfinished(Some(unfinished()), true);
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        app.frame(&f, &i);
        assert!(hold_power(&mut app, 1000).is_empty(), "held with nothing chosen, it works nothing");
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        assert!(!app.state.asking_start);
        // Asked with the keys: the swipe comes, with nothing chosen on it.
        light_on(&mut app, &f, &i, Stop::Hit(Action::AskStartAnyway));
        app.state.vibrate = false;
        assert!(hold_power(&mut app, 5000).is_empty());
        assert!(app.state.asking_start, "the user chose to be asked");
        app.frame(&f, &i);
        assert!(hold_power(&mut app, 10_000).is_empty(), "held with nothing chosen on the swipe, it starts nothing");
        // A stray press on the swipe asked for turns the panel off, and
        // works nothing (dev8.1).
        app.frame(&f, &i);
        assert_eq!(press(&mut app, Key::Power, 15_000), vec![Effect::Ticks]);
        assert!(!app.display_on && app.screen() == Screen::RestoreUnfinished);
        assert!(press(&mut app, Key::Power, 15_500).is_empty(), "the key lights it again, and only that");
        assert!(app.display_on && app.chosen.is_none(), "nothing chosen on the panel lit again");
        // Past the guard of the panel lit (the helper presses at time 0).
        app.woke_at = None;
        light_on(&mut app, &f, &i, Stop::Hit(Action::Confirm(Confirm::StartAnyway)));
        // A hold let go short of the knob's end only says to hold the key.
        app.key(Key::Power, 20_000);
        app.tick(20_000 + CHORD_MS);
        app.tick(20_000 + POWER_HOLD_MS / 2);
        assert!(app.key_up(Key::Power, 20_000 + POWER_HOLD_MS / 2).is_empty());
        assert_eq!(app.state.confirm, 0.0);
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        // Held to the knob's end, the system starts all the same.
        assert_eq!(hold_power(&mut app, 30_000), vec![Effect::StartAnyway]);
    }

    // A control the user chose with the keys that goes from the page, as
    // the answers to a restore's question go once it is answered, leaves
    // nothing chosen: the light falls on another control, which a hold
    // does not work.
    #[test]
    fn a_control_chosen_that_goes_from_the_page_leaves_nothing_chosen() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.state.vibrate = false;
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [false, false, true, false, false])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        app.backup_started(true, Place::Storage, true);
        app.backup_plan(vec![("data".into(), 800)]);
        app.backup_at(BackupAt { item: 0, done: 400, of: 800, checking: false });
        app.backup_asked(question(), 0);
        // Past the guard of the panel the question lit, the keys go down
        // to the last answer.
        let abort = Some(Stop::Hit(Action::Answer(Answer::Abort)));
        let mut at = 1000;
        while lit(&mut app, &f, &i) != abort || !app.keys {
            assert!(at < 2000, "the keys never came to the last answer");
            press(&mut app, Key::VolumeDown, at);
            at += 100;
        }
        assert_eq!(hold_power(&mut app, at), vec![Effect::Answer(Answer::Abort)], "chosen, it is worked");
        app.backup_ended(BackupEnd::Failed("restore data: stopped as asked".into()), 3000);
        let screen = app.screen();
        assert_ne!(lit(&mut app, &f, &i), abort, "the answer went with the question");
        assert!(hold_power(&mut app, 5000).is_empty(), "held with nothing chosen, it works nothing");
        assert_eq!(app.screen(), screen);
    }

    fn question() -> FileQuestion {
        FileQuestion {
            path: "/data/data/com.example/files/db".into(),
            folder: false,
            why: "restore /data/data/com.example/files/db: give it its attribute security.selinux: Permission denied (os error 13)".into(),
            similar: "give it its attribute security.selinux: Permission denied (os error 13)".into(),
            changed: false,
        }
    }

    /// An entry the restore could not put back is asked about on the page
    /// of the restore, which stays lit and cannot be left while it waits;
    /// each answer goes once.
    #[test]
    fn a_restore_asks_about_an_entry_it_could_not_put_back() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [false, false, true, false, false])]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        app.backup_started(true, Place::Storage, true);
        app.backup_plan(vec![("data".into(), 800)]);
        app.backup_at(BackupAt { item: 0, done: 400, of: 800, checking: false });
        app.backup_asked(question(), 0);
        let offered = actions(&mut app, &f, &i);
        assert_eq!(offered, [Action::Answer(Answer::Skip), Action::Answer(Answer::SkipSimilar), Action::Answer(Answer::Abort)], "nothing else is offered");
        assert_eq!(app.deadline(0), None, "the panel stays lit while it asks, however long");
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::BackupJob, "the page stays");
        assert_eq!(tap_at(&mut app, &f, &i, Action::Answer(Answer::SkipSimilar), 1000), vec![Effect::Answer(Answer::SkipSimilar)]);
        assert!(app.state.backup_job.as_ref().unwrap().question.is_none(), "answered once");
        assert!(app.act(Action::Answer(Answer::Abort), 1000).is_empty(), "nothing waits for a second answer");
        app.backup_asked(question(), 2000);
        assert_eq!(tap_at(&mut app, &f, &i, Action::Answer(Answer::Abort), 3000), vec![Effect::Answer(Answer::Abort)]);
    }

    /// Restoring the Advanced way names the files' parts by what they hold
    /// and offers merging or mirroring internal storage, merging first;
    /// mirroring is asked for only where internal storage is restored, and
    /// the Classic way never mirrors.
    #[test]
    fn an_advanced_restore_merges_internal_storage_unless_mirrored() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.set_backups(vec![found(Place::Storage, 1_792_348_260, [false, true, true, true, false])]);
        app.data_waiting(None);
        tap(&mut app, &f, &i, Action::RestoreMode(true));
        assert!(app.state.advanced_restore);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        let offered = actions(&mut app, &f, &i);
        assert!(offered.contains(&Action::MediaMirror(false)) && offered.contains(&Action::MediaMirror(true)), "{offered:?}");
        assert!(offered.contains(&Action::RestorePart(SYSTEM_PART)), "the Advanced way restores all the Classic does: {offered:?}");
        app.state.restore.as_mut().unwrap().1[SYSTEM_PART] = false;
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { mirror: false, .. }]), "merged unless chosen: {fx:?}");
        tap(&mut app, &f, &i, Action::MediaMirror(true));
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { parts: [false, false, true, true, false], mirror: true, .. }]), "{fx:?}");
        tap(&mut app, &f, &i, Action::RestorePart(MEDIA_PART));
        assert!(!actions(&mut app, &f, &i).contains(&Action::MediaMirror(true)), "nothing to mirror without internal storage");
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { mirror: false, .. }]), "the data partition alone is never mirrored as storage: {fx:?}");
        tap(&mut app, &f, &i, Action::RestorePart(MEDIA_PART));
        assert!(!app.state.media_mirror, "internal storage chosen again starts merging");
        tap(&mut app, &f, &i, Action::RestorePart(SYSTEM_PART));
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { parts: [false, true, true, true, false], mirror: false, .. }]), "the system's partitions as ticked: {fx:?}");
        tap(&mut app, &f, &i, Action::MediaMirror(true));
        app.state.advanced_restore = false;
        app.refresh();
        assert!(!actions(&mut app, &f, &i).contains(&Action::MediaMirror(true)), "the Classic way offers no mirroring");
        let fx = swipe(&mut app, &f, &i, Confirm::Restore);
        assert!(matches!(&fx[..], [Effect::Restore { mirror: false, .. }]), "the Classic way never mirrors, whatever was chosen: {fx:?}");
    }

    /// Mirroring asks, before anything is written, whether to take away
    /// what the backup does not hold, saying how much; the page stays lit
    /// and cannot be left, and the answer goes once.
    #[test]
    fn a_mirrored_restore_asks_before_taking_anything_away() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.backup_started(true, Place::Storage, true);
        app.backup_plan(vec![("media".into(), 800)]);
        app.mirror_asked(asked(1234, 21), 0);
        assert_eq!(actions(&mut app, &f, &i), [Action::MirrorGo(true), Action::MirrorGo(false)], "nothing else is offered: the entries listed are not controls");
        assert_eq!(app.deadline(0), None, "the panel stays lit while it asks");
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::BackupJob, "the page stays");
        assert_eq!(tap_at(&mut app, &f, &i, Action::MirrorGo(false), 1000), vec![Effect::MirrorGo(false)]);
        assert!(app.state.backup_job.as_ref().unwrap().mirror.is_none(), "answered once");
        assert!(app.act(Action::MirrorGo(true), 1000).is_empty(), "nothing waits for a second answer");
        app.mirror_asked(asked(1, 1), 2000);
        assert_eq!(tap_at(&mut app, &f, &i, Action::MirrorGo(true), 3000), vec![Effect::MirrorGo(true)]);
    }

    /// What mirroring asks about: `entries` in all, the first of them (at
    /// most [`MIRROR_SHOWN`] of `listed`), the whole list saved.
    fn asked(entries: u64, listed: usize) -> MirrorAsk {
        let first = (0..listed.min(MIRROR_SHOWN)).map(|k| MirrorEntry { path: format!("0/Extra/{k:04}.bin"), kind: MirrorKind::File, bytes: 3 }).collect();
        MirrorAsk { entries, bytes: entries * 3, first, list: Ok("/skyward/run/mirror-preview.txt".into()), earlier: None }
    }

    /// dev8.1: the question lists the first entries that go, says how many
    /// more and how to fetch the whole list where there are more than it
    /// lists, and says so where the list could not be saved; the answers
    /// stay the only controls, above the list, for the keys as for a
    /// finger. Folders, links and long or odd names are listed as they are.
    #[test]
    fn mirroring_lists_what_goes_under_its_question() {
        let (f, i) = (fonts(), info());
        let l = Lang::En;
        for (entries, listed) in [(0u64, 0usize), (1, 1), (20, 20), (21, 20), (5000, 20)] {
            let ask = asked(entries, listed);
            assert_eq!(ask.first.len(), listed);
            let note = pages::mirror_note(l, &ask);
            match entries {
                0..=20 => assert_eq!(note, None, "{entries}: all are listed"),
                _ => assert_eq!(note.as_deref(), Some(format!("And {} more. The whole list: adb pull /skyward/run/mirror-preview.txt", entries - 20).as_str())),
            }
            let mut app = opened(Screen::Restore, &f, &i);
            app.state.lang = l;
            app.backup_started(true, Place::Storage, true);
            app.mirror_asked(ask, 0);
            assert_eq!(actions(&mut app, &f, &i), [Action::MirrorGo(true), Action::MirrorGo(false)], "{entries}");
            let fr = app.frame(&f, &i);
            let go = fr.hits.iter().find(|h| h.action == Action::MirrorGo(true)).unwrap().rect;
            assert!(go.y < H as f32, "{entries}: the answers show without scrolling");
        }
        let failed = MirrorAsk { list: Err("No space left on device (os error 28)".into()), ..asked(3, 3) };
        assert_eq!(pages::mirror_note(l, &failed).as_deref(), Some("The whole list couldn't be saved: No space left on device (os error 28)"), "said even where all are listed");
        // dev8.2: an earlier list that could not be taken away is said not
        // to be this one.
        let stale = MirrorAsk { earlier: Some("take away /skyward/run/mirror-preview.txt: Permission denied (os error 13)".into()), ..failed.clone() };
        let note = pages::mirror_note(l, &stale).unwrap();
        assert!(note.starts_with("The whole list couldn't be saved") && note.contains("An earlier list may still be at that path; it is not this one") && note.ends_with("Permission denied (os error 13)"), "{note}");
        // Folders, links and long names as they come.
        let odd = MirrorAsk {
            entries: 3,
            bytes: 0,
            first: vec![
                MirrorEntry { path: format!("0/{}", "очень длинное имя ".repeat(30)), kind: MirrorKind::Folder, bytes: 0 },
                MirrorEntry { path: "0/a\\x0ab".into(), kind: MirrorKind::Link, bytes: 0 },
                MirrorEntry { path: "0/写真 1.jpg".into(), kind: MirrorKind::Other, bytes: 0 },
            ],
            list: Ok("/skyward/run/mirror-preview.txt".into()),
            earlier: None,
        };
        let mut app = opened(Screen::Restore, &f, &i);
        app.backup_started(true, Place::Storage, true);
        app.mirror_asked(odd, 0);
        assert_eq!(actions(&mut app, &f, &i), [Action::MirrorGo(true), Action::MirrorGo(false)]);
        // The keys come to the answers, and to nothing listed.
        press(&mut app, Key::VolumeDown, 1000);
        assert_eq!(lit(&mut app, &f, &i), Some(Stop::Hit(Action::MirrorGo(true))));
    }

    /// Restoring again a restore not ended goes as its note says internal
    /// storage was being restored: mirrored, again mirrored, or merged
    /// instead as chosen; not known, merged unless mirroring is chosen;
    /// without internal storage, the Classic way. The backup's page then
    /// shows the way chosen, which the swipe restores by.
    #[test]
    fn restoring_again_goes_the_way_the_note_says_or_as_chosen() {
        let (f, i) = (fonts(), info());
        let with_media = |media| Unfinished { names: vec!["data".into(), "media".into()], parts: [false, false, true, true, false], media, ..unfinished() };
        for (media, offered_first, offered_second) in [
            (UnfinishedMedia::Mirror, Action::RetryRestore(true), Some(Action::RetryRestore(false))),
            (UnfinishedMedia::Unknown, Action::RetryRestore(false), Some(Action::RetryRestore(true))),
            (UnfinishedMedia::Merge, Action::RetryRestore(false), None),
        ] {
            let mut app = App::new(Screen::Home, W, H, PPD);
            app.state.card_slot = true;
            app.set_sd_card(Some(UsbDrive::Shown));
            app.data_waiting(None);
            app.set_unfinished(Some(with_media(media)), true);
            let offered: Vec<Action> = actions(&mut app, &f, &i).into_iter().filter(|a| matches!(a, Action::RetryRestore(_))).collect();
            assert_eq!(offered, [Some(offered_first), offered_second].into_iter().flatten().collect::<Vec<_>>(), "{media:?}");
            for &choice in &offered {
                let Action::RetryRestore(mirror) = choice else { unreachable!() };
                app.state.advanced_restore = !mirror;
                app.state.media_mirror = !mirror;
                app.act(choice, 0);
                assert!(app.state.advanced_restore && app.state.media_mirror == mirror, "{media:?} {choice:?}");
                app.set_backups(vec![BackupEntry { name: "19700103-092340".into(), ..found(Place::SdCard, 203_020, [true; 5]) }]);
                assert_eq!(app.screen(), Screen::RestoreBackup);
                assert!(actions(&mut app, &f, &i).contains(&Action::MediaMirror(!mirror)), "the page shows the way chosen, and the other");
                let fx = swipe(&mut app, &f, &i, Confirm::Restore);
                assert!(matches!(&fx[..], [Effect::Restore { parts: [false, false, true, true, false], mirror: m, .. }] if *m == mirror), "{media:?}: {fx:?}");
                app.open(Screen::RestoreUnfinished);
            }
        }
        let mut app = opened(Screen::Restore, &f, &i);
        app.state.advanced_restore = true;
        app.state.media_mirror = true;
        app.set_unfinished(Some(unfinished()), false);
        app.act(Action::RetryRestore(false), 0);
        assert!(!app.state.advanced_restore && !app.state.media_mirror, "without internal storage, the Classic way");
    }

    /// A restore that left entries out is no success: the page says so in
    /// red, lists the first, offers restoring again, and the phone stays
    /// kept here.
    #[test]
    fn a_restore_that_left_entries_out_ends_in_part_and_keeps_the_phone_here() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Restore, &f, &i);
        app.backup_started(true, Place::SdCard, true);
        app.backup_plan(vec![("data".into(), 800)]);
        let left_some: Vec<String> = (0..5).map(|k| format!("/data/x{k}: give it its owner: Operation not permitted (os error 1)")).collect();
        app.backup_ended(BackupEnd::Restored { unmade: Vec::new(), verity_lost: 0, verity_some: Vec::new(), left: 7, left_some, media: None }, 0);
        app.set_unfinished(Some(Unfinished { failed: Some("7 entries were left out as the user chose".into()), partial: true, ..unfinished() }), false);
        let offered = actions(&mut app, &f, &i);
        assert!(offered.contains(&Action::RetryRestore(false)) && offered.contains(&Action::Open(Screen::RestoreUnfinished)), "{offered:?}");
        assert!(!offered.contains(&Action::RebootTo(Target::System)), "no restart into the system is offered");
        assert!(app.act(Action::RebootTo(Target::System), 1000).is_empty(), "nor done");
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        assert!(app.state.unfinished.as_ref().is_some_and(|u| u.partial));
    }

    /// dev7.3 acceptance, Ж.4: a restore left in part was restored again
    /// from its own page, and going back over the pages afterwards
    /// restarted the recovery: the first job's page, still under the
    /// second's, was drawn with no job to show. Going back, fast or slow,
    /// after a restore again or a check again, reaches the home page with
    /// every page on the way drawn.
    #[test]
    fn going_back_after_restoring_again_passes_no_page_of_work_gone() {
        let (f, i) = (fonts(), info());
        for again in ["restore", "check"] {
            for fast in [false, true] {
                let mut app = App::new(Screen::Home, W, H, PPD);
                app.state.card_slot = true;
                app.set_sd_card(Some(UsbDrive::Shown));
                app.data_waiting(None);
                app.open(Screen::Restore);
                app.backup_started(true, Place::SdCard, true);
                app.backup_plan(vec![("media".into(), 800)]);
                app.backup_ended(BackupEnd::Restored { unmade: Vec::new(), verity_lost: 0, verity_some: Vec::new(), left: 1, left_some: vec!["/data/media/0/b.bin: Skip".into()], media: None }, 0);
                app.set_unfinished(Some(Unfinished { names: vec!["data".into(), "media".into()], parts: [false, false, true, true, false], media: UnfinishedMedia::Merge, failed: Some("1 entries were left out as the user chose".into()), partial: true, ..unfinished() }), false);
                assert!(actions(&mut app, &f, &i).contains(&Action::RetryRestore(false)), "the job's page offers restoring again");
                if again == "restore" {
                    assert!(matches!(&app.act(Action::RetryRestore(false), 0)[..], [Effect::FindBackups { card: true, .. }]));
                    app.set_backups(vec![BackupEntry { name: "19700103-092340".into(), ..found(Place::SdCard, 203_020, [true; 5]) }]);
                    assert_eq!(app.screen(), Screen::RestoreBackup);
                    assert!(actions(&mut app, &f, &i).contains(&Action::Confirm(Confirm::Restore)));
                    let fx = app.confirmed(Confirm::Restore, 0);
                    assert!(matches!(&fx[..], [Effect::Restore { .. }]), "{fx:?} {:?}", toast(&app));
                    app.backup_started(true, Place::SdCard, true);
                    app.backup_plan(vec![("media".into(), 800)]);
                    app.backup_ended(BackupEnd::Restored { unmade: Vec::new(), verity_lost: 0, verity_some: Vec::new(), left: 0, left_some: Vec::new(), media: None }, 0);
                    app.set_unfinished(None, false);
                } else {
                    app.check_started(Place::SdCard, "19700103-092340".into());
                }
                actions(&mut app, &f, &i);
                let mut now = 10_000;
                for _ in 0..12 {
                    if app.screen() == Screen::Home {
                        break;
                    }
                    if again == "check" && app.state.backup_job.as_ref().is_some_and(|j| j.outcome.is_none()) {
                        app.backup_ended(BackupEnd::Checked(Ok(())), now);
                    }
                    app.act(Action::Back, now);
                    now += if fast { 40 } else { 2_000 };
                    app.tick(now);
                    actions(&mut app, &f, &i);
                }
                assert_eq!(app.screen(), Screen::Home, "{again} fast {fast}");
            }
        }
    }

    /// A time not known says so on the home page; the date and time page
    /// starts from the clock's reading, sets what is typed on the clock of
    /// the zone chosen, and turns down what does not read.
    #[test]
    fn the_date_and_time_are_set_by_hand_when_not_known() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.set_now(1_796_000_000);
        assert!(!actions(&mut app, &f, &i).contains(&Action::Open(Screen::SetTime)), "nothing told yet, nothing said");
        app.set_clock(Clock::Unknown, 0);
        assert!(actions(&mut app, &f, &i).contains(&Action::Open(Screen::SetTime)), "the home page tells of a time not known");
        tap(&mut app, &f, &i, Action::Open(Screen::SetTime));
        assert_eq!(app.screen(), Screen::SetTime);
        assert_eq!(app.state.time_text, fmt::typed_time(app.state.now, app.state.zone()), "it starts from the clock's reading");
        app.state.time_text = "2026-11-29 25:00".into();
        assert!(app.act(Action::Type(Cap::Enter), 0).is_empty(), "a time that does not read is turned down");
        app.state.time_text = "2026-11-29 14:05".into();
        let unix = fmt::read_typed_time("2026-11-29 14:05", app.state.zone()).unwrap();
        assert_eq!(app.act(Action::Type(Cap::Enter), 0), vec![Effect::SetTime(unix)]);
        app.set_clock(Clock::ByHand { set: unix }, 1000);
        assert_ne!(app.screen(), Screen::SetTime, "set, the page is left");
        assert!(!actions(&mut app, &f, &i).contains(&Action::Open(Screen::SetTime)), "and the home page no longer warns");
    }

    // dev8.3 (dev8.2 acceptance, G): Restore again, from a restore that
    // ended in part, came back over the pages of the restores before it,
    // and going back reached a page of a backup with none to show: the
    // recovery stopped. The dev8.1 test above began its restore with no
    // page of the backup under it, which the phone always has.

    /// A phone with a card holding one backup of internal storage, its
    /// data partition open, on the home page.
    fn with_a_backup(f: &Fonts, i: &DeviceInfo) -> (App, BackupEntry) {
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.card_slot = true;
        app.set_sd_card(Some(UsbDrive::Shown));
        app.data_waiting(None);
        actions(&mut app, f, i);
        let entry = BackupEntry { name: "19700103-092340".into(), ..found(Place::SdCard, 203_020, [false, false, false, true, false]) };
        (app, entry)
    }

    /// The restore under way ends, wholly or leaving `left` entries out,
    /// and the runtime tells of the restore not ended, as it does.
    fn restore_ends(app: &mut App, left: usize, now: u64) {
        app.backup_plan(vec![("media".into(), 800)]);
        let left_some = (0..left.min(3)).map(|k| format!("/data/media/0/b{k}.bin: Operation not permitted (os error 1)")).collect();
        app.backup_ended(BackupEnd::Restored { unmade: Vec::new(), verity_lost: 0, verity_some: Vec::new(), left, left_some, media: Some((false, 0)) }, now);
        let note = (left > 0).then(|| Unfinished {
            names: vec!["media".into()],
            parts: [false, false, false, true, false],
            media: UnfinishedMedia::Merge,
            failed: Some(format!("{left} entries were left out as the user chose")),
            partial: true,
            ..unfinished()
        });
        app.set_unfinished(note, false);
    }

    /// Restore the backup, from the page of its backup, its control slid
    /// to its end.
    fn restore_from_its_page(app: &mut App, f: &Fonts, i: &DeviceInfo, now: u64) {
        assert_eq!(app.screen(), Screen::RestoreBackup);
        assert!(actions(app, f, i).contains(&Action::Confirm(Confirm::Restore)));
        let fx = app.confirmed(Confirm::Restore, now);
        assert!(matches!(&fx[..], [Effect::Restore { .. }]), "{fx:?} {:?}", toast(app));
        app.backup_started(true, Place::SdCard, true);
        actions(app, f, i);
    }

    #[test]
    fn restoring_again_any_number_of_times_keeps_the_pages_few_and_going_back_reaches_home() {
        let (f, i) = (fonts(), info());
        for again in [1, 2, 5, 15, 25] {
            for fast in [false, true] {
                let (mut app, entry) = with_a_backup(&f, &i);
                let mut now = 1_000;
                assert!(matches!(&tap(&mut app, &f, &i, Action::Open(Screen::Restore))[..], [Effect::FindBackups { card: true, .. }]));
                app.set_backups(vec![entry.clone()]);
                tap(&mut app, &f, &i, Action::OpenBackup(0));
                restore_from_its_page(&mut app, &f, &i, now);
                restore_ends(&mut app, 1, now);
                for k in 1..=again {
                    now += 1_000;
                    assert!(actions(&mut app, &f, &i).contains(&Action::RetryRestore(false)), "{again}/{k}: the end in part offers restoring again");
                    assert!(matches!(&app.act(Action::RetryRestore(false), now)[..], [Effect::FindBackups { card: true, .. }]));
                    app.set_backups_at(vec![entry.clone()], now);
                    assert!(app.state.restore.as_ref().is_some_and(|(_, parts)| parts[MEDIA_PART]), "the parts it was writing are ticked");
                    restore_from_its_page(&mut app, &f, &i, now);
                    // The last one writes all, the rest leave an entry out.
                    restore_ends(&mut app, if k == again { 0 } else { 1 }, now);
                    let pages: Vec<Screen> = app.stack.iter().map(|(s, ..)| *s).collect();
                    assert_eq!(pages, [Screen::Home, Screen::Restore, Screen::RestoreBackup, Screen::BackupJob], "{again}/{k}: no pages gather");
                }
                assert!(app.state.unfinished.is_none());
                let mut passed = vec![app.screen()];
                for _ in 0..10 {
                    if app.screen() == Screen::Home {
                        break;
                    }
                    app.act(Action::Back, now);
                    now += if fast { 40 } else { 2_000 };
                    app.tick(now);
                    actions(&mut app, &f, &i);
                    passed.push(app.screen());
                }
                assert_eq!(passed, [Screen::BackupJob, Screen::RestoreBackup, Screen::Restore, Screen::Home], "{again} fast {fast}");
                assert!(app.take_notes().is_empty(), "no page had to be left out: {again} fast {fast}");
            }
        }
    }

    /// The sequence of dev8.2 acceptance G as the phone went through it:
    /// a Merge of internal storage left an entry out twice, Restore again
    /// each time, then wrote all; going back thrice stopped the recovery.
    #[test]
    fn the_sequence_that_stopped_the_recovery_on_the_phone_goes_back_home() {
        let (f, i) = (fonts(), info());
        let (mut app, entry) = with_a_backup(&f, &i);
        tap(&mut app, &f, &i, Action::Open(Screen::Restore));
        app.set_backups(vec![entry.clone()]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        restore_from_its_page(&mut app, &f, &i, 0);
        restore_ends(&mut app, 1, 0);
        for left in [1, 0] {
            app.act(Action::RetryRestore(false), 100);
            app.set_backups(vec![entry.clone()]);
            restore_from_its_page(&mut app, &f, &i, 100);
            restore_ends(&mut app, left, 100);
        }
        let mut now = 3_052_684;
        for _ in 0..6 {
            now += 4_000;
            app.act(Action::Back, now);
            app.tick(now);
            actions(&mut app, &f, &i);
        }
        assert_eq!(app.screen(), Screen::Home);
        assert!(app.take_notes().is_empty());
    }

    #[test]
    fn restores_that_keep_ending_in_part_keep_the_phone_here_however_the_pages_are_left() {
        let (f, i) = (fonts(), info());
        let (mut app, entry) = with_a_backup(&f, &i);
        tap(&mut app, &f, &i, Action::Open(Screen::Restore));
        app.set_backups(vec![entry.clone()]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        restore_from_its_page(&mut app, &f, &i, 0);
        restore_ends(&mut app, 2, 0);
        // Restored again from the page of the restore not ended, opened
        // from the end of the first.
        for k in 0..5u64 {
            assert!(actions(&mut app, &f, &i).contains(&Action::Open(Screen::RestoreUnfinished)));
            app.act(Action::Open(Screen::RestoreUnfinished), k * 100);
            assert_eq!(app.screen(), Screen::RestoreUnfinished);
            app.act(Action::RetryRestore(false), k * 100);
            app.set_backups_at(vec![entry.clone()], k * 100);
            restore_from_its_page(&mut app, &f, &i, k * 100);
            restore_ends(&mut app, 1, k * 100);
            assert!(app.stack.len() <= 5, "{:?}", app.stack.iter().map(|(s, ..)| *s).collect::<Vec<_>>());
        }
        // Gone back to the home page, the restore not ended still keeps
        // the phone here: the system is not started, its page opens.
        for _ in 0..8 {
            app.act(Action::Back, 10_000);
            actions(&mut app, &f, &i);
        }
        assert_eq!(app.screen(), Screen::Home);
        assert!(actions(&mut app, &f, &i).contains(&Action::Open(Screen::RestoreUnfinished)), "the home page tells of it");
        assert!(app.reboot(Target::System, 20_000).is_empty(), "the system is not started");
        assert_eq!(app.screen(), Screen::RestoreUnfinished);
        assert!(app.take_notes().is_empty());
    }

    #[test]
    fn a_page_whose_state_is_gone_is_left_out_with_a_word_and_a_note_not_drawn() {
        let (f, i) = (fonts(), info());
        // Opened from the list, or from the home page alone, as nothing
        // opens it now; with a restore not ended keeping the phone here, or
        // not. The page under it shows, or with only the home page left and
        // a restore not ended, that restore's page.
        for (from_list, unfinished_kept, expected) in [
            (true, false, Screen::Restore),
            (true, true, Screen::Restore),
            (false, false, Screen::Home),
            (false, true, Screen::RestoreUnfinished),
        ] {
            let (mut app, entry) = with_a_backup(&f, &i);
            app.state.backups = vec![entry.clone()];
            if from_list {
                app.open(Screen::Restore);
            }
            app.state.restore = Some((entry.clone(), [false, false, false, true, false]));
            app.open(Screen::RestoreBackup);
            actions(&mut app, &f, &i);
            if unfinished_kept {
                app.set_unfinished(Some(unfinished()), false);
            }
            // What the page shows went, as no way through the pages takes it
            // now: the page is not drawn.
            app.state.restore = None;
            app.refresh();
            let shown = actions(&mut app, &f, &i);
            assert_eq!(app.screen(), expected, "from the list {from_list}, a restore not ended {unfinished_kept}");
            assert!(!shown.contains(&Action::Confirm(Confirm::Restore)));
            let notes = app.take_notes();
            assert!(notes.len() == 1 && notes[0].contains("RestoreBackup") && notes[0].contains("a backup to show"), "{notes:?}");
            app.tick(5_000);
            assert_eq!(toast(&app), Some(app.state.lang.pick(texts::toast::PAGE_GONE)), "the user is told");
            assert_eq!(app.state.unfinished.is_some(), unfinished_kept, "what keeps the phone here is kept");
        }
        // A page of work with none to show, the only page open: home.
        let mut app = App::new(Screen::BackupJob, W, H, PPD);
        actions(&mut app, &f, &i);
        assert_eq!(app.screen(), Screen::Home);
        assert_eq!(app.take_notes().len(), 1);
    }

    #[test]
    fn a_page_open_further_down_is_gone_back_to_but_never_over_work_under_way() {
        let (f, i) = (fonts(), info());
        let (mut app, entry) = with_a_backup(&f, &i);
        tap(&mut app, &f, &i, Action::Open(Screen::Restore));
        app.set_backups(vec![entry.clone()]);
        tap(&mut app, &f, &i, Action::OpenBackup(0));
        restore_from_its_page(&mut app, &f, &i, 0);
        // While the restore runs, nothing opens over it from further down.
        app.open(Screen::Restore);
        let pages: Vec<Screen> = app.stack.iter().map(|(s, ..)| *s).collect();
        assert_eq!(pages, [Screen::Home, Screen::Restore, Screen::RestoreBackup, Screen::BackupJob, Screen::Restore]);
        assert!(app.state.backup_job.is_some(), "the work's page keeps its work");
        let notes = app.take_notes();
        assert!(notes.len() == 1 && notes[0].contains("BackupJob"), "{notes:?}");
    }

    /// dev8.3: any sequence of what the pages offer in backing up, checking
    /// and restoring, with the runtime answering as it does, keeps every
    /// page drawable, leaves no page out and keeps the pages few. A fixed
    /// sequence of pseudo-random choices, the same on every run.
    #[test]
    fn no_way_through_the_backup_and_restore_pages_reaches_a_page_with_nothing_to_show() {
        let (f, i) = (fonts(), info());
        let mut seed: u64 = 0x5eed_d3e8_3000_0001;
        let mut next = move |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        let flow = |a: &Action| {
            matches!(
                a,
                Action::Back
                    | Action::Open(Screen::Restore | Screen::Backup | Screen::RestoreUnfinished)
                    | Action::OpenBackup(_)
                    | Action::RetryRestore(_)
                    | Action::CheckBackup
                    | Action::AskDelete
                    | Action::Confirm(Confirm::Restore | Confirm::Backup | Confirm::DeleteBackup)
                    | Action::RestorePart(_)
                    | Action::RestoreMode(_)
                    | Action::MediaMirror(_)
                    | Action::MirrorGo(_)
                    | Action::Answer(_)
                    | Action::StopBackup
                    | Action::BackupTo(Place::SdCard)
                    | Action::RebootTo(Target::System)
            )
        };
        // What the runs went through, that none of it was left untried.
        let (mut taken, mut started, mut again, mut backs, mut in_part) = (0, 0, 0, 0, 0);
        for run in 0..40 {
            let (mut app, entry) = with_a_backup(&f, &i);
            let other = BackupEntry { name: "19700104-101010".into(), ..found(Place::SdCard, 290_000, [false, false, true, true, false]) };
            let mut now = 1_000;
            // The work under way, as the runtime goes on with it.
            let mut running: Option<&'static str> = None;
            for step in 0..50 {
                now += 700;
                let offered: Vec<Action> = actions(&mut app, &f, &i).into_iter().filter(flow).collect();
                let mut fx = Vec::new();
                // Now and then the runtime moves first: work under way ends.
                if let Some(kind) = running.filter(|_| next(3) == 0) {
                    match (kind, next(5)) {
                        ("restore", 0) => {
                            app.backup_asked(FileQuestion { path: "/data/media/0/b.bin".into(), folder: false, why: "Operation not permitted".into(), similar: "EPERM".into(), changed: false }, now);
                            continue;
                        }
                        ("restore", k) => {
                            let left = [0, 1, 0, 3][k - 1];
                            in_part += usize::from(left > 0);
                            restore_ends(&mut app, left, now);
                        }
                        ("backup", _) => app.backup_ended(BackupEnd::Saved { name: "19700105-000000".into(), failed_check: None, notes: Vec::new() }, now),
                        (_, _) => app.backup_ended(BackupEnd::Checked(Ok(())), now),
                    }
                    running = None;
                } else if !offered.is_empty() {
                    let a = offered[next(offered.len())];
                    taken += 1;
                    again += usize::from(matches!(a, Action::RetryRestore(_)));
                    backs += usize::from(a == Action::Back);
                    fx = match a {
                        Action::Confirm(c) => app.confirmed(c, now),
                        a => app.act(a, now),
                    };
                }
                for e in fx {
                    match e {
                        Effect::FindBackups { .. } => app.set_backups_at(vec![entry.clone(), other.clone()], now),
                        Effect::Restore { .. } if running.is_none() => {
                            started += 1;
                            app.backup_started(true, Place::SdCard, true);
                            running = Some("restore");
                        }
                        Effect::Backup { .. } if running.is_none() => {
                            app.backup_started(false, Place::SdCard, true);
                            running = Some("backup");
                        }
                        Effect::CheckBackup { place, name } if running.is_none() => {
                            app.check_started(place, name);
                            running = Some("check");
                        }
                        Effect::StopBackup => {
                            app.backup_ended(BackupEnd::Stopped, now);
                            running = None;
                        }
                        Effect::DeleteBackup { .. } => {
                            for e in app.backup_deleted(Ok(()), now) {
                                if let Effect::FindBackups { .. } = e {
                                    app.set_backups_at(vec![entry.clone()], now);
                                }
                            }
                        }
                        Effect::MirrorGo(_) | Effect::Answer(_) => {}
                        _ => {}
                    }
                }
                app.tick(now);
                actions(&mut app, &f, &i);
                let pages: Vec<Screen> = app.stack.iter().map(|(s, ..)| *s).collect();
                assert!(pages.len() <= 6, "run {run} step {step}: {pages:?}");
                assert!(app.take_notes().is_empty(), "run {run} step {step}: a page had to be left out, at {pages:?}");
            }
        }
        assert!(taken > 1_000 && started > 20 && again > 5 && backs > 150 && in_part > 5, "{taken} taken, {started} restores, {again} again, {backs} back, {in_part} in part");
    }
}
