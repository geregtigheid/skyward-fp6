//! Backing up and restoring on a thread of its own, telling the screen how
//! far it has come.

use anyhow::{bail, ensure, Context, Result};
use skyward_backup::archive::{self, Others, Skipped};
use skyward_backup::store::{self, Reader, Stored, Writer};
use skyward_backup::{Check, Item, Manifest, Part, FORMAT, FORMAT_WITHOUT_STORAGE};
use skyward_block::writers::Writers;
use skyward_block::{mount, BY_NAME};
use skyward_crypto::data::SHARED_STORAGE;
use skyward_files::{Cancelled, Ownership};
use skyward_vab::{Slot, SnapshotState};
use std::cell::Cell;
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// The most often how far the work has come is told.
const PROGRESS_EVERY: Duration = Duration::from_millis(100);

/// How much is read or written at a time between two checks of whether
/// the work is to stop.
const CHUNK: usize = 4 << 20;

/// The data partition, and the reference of the key its own folders are
/// encrypted with: one made afresh has another.
const DATA: &str = "/data";
const DATA_KEY: &str = "/data/unencrypted/ref";

/// What the data partition's archive takes for each entry beyond what a
/// file holds: its headers, and the end of its last block.
const ENTRY_BYTES: u64 = 2048;

/// Where a restore keeps a note of itself, beside the recovery's settings,
/// from before it writes anything until it has written all: the backup's
/// folder, and the parts. One there when the recovery starts tells of a
/// restore cut off partway, whose parts are to be restored again.
pub const RESTORING: &str = "/metadata/skyward/restoring";

/// What a restore that stopped partway left of why, beside its note: a
/// few kilobytes the recovery's pages show, with no more than the paths and
/// the errors met. The log of the recovery itself is in memory, and goes
/// with a restart.
pub const RESTORE_LOG: &str = "/metadata/skyward/restore-error.log";

/// The most of it kept.
const RESTORE_LOG_BYTES: usize = 64 << 10;

/// Where the note of a restore goes once the user starts the system all
/// the same, the phone no longer kept in the recovery for it.
pub const ABANDONED: &str = "/metadata/skyward/restoring.abandoned";

/// What a restore leaves free in the data partition beyond all it adds,
/// for the system to start in.
const ROOM_KEPT: u64 = 256 << 20;

/// vold's record of a checkpoint of the data partition: an update was
/// installed and has not yet started whole, and the system may still roll
/// the data partition back with it.
const CHECKPOINT: &str = "/metadata/vold/checkpoint";

/// What a restore that wrote part of what it was to says of the phone.
const PARTWAY: &str = "the restore stopped partway, and what it was writing is a mix of the backup and what was there: restore the same parts of the backup again before starting the system";

/// The slot's partitions that start the phone and check what it starts, in
/// the order a backup takes them: those the phone has.
const BOOT: [&str; 8] = ["boot", "init_boot", "vendor_boot", "dtbo", "vbmeta", "vbmeta_system", "vbmeta_vendor", "recovery"];

/// The order a restore writes the parts in: what starts the phone and what
/// it starts, then the baseband's, then the files of the data partition
/// and of internal storage, which take longest. The data partition's go
/// first, the users' own folders in internal storage being among what
/// they are put back into.
const RESTORE_ORDER: [Part; 5] = [Part::Boot, Part::System, Part::Efs, Part::Data, Part::Media];

/// Internal storage, from the data partition.
const STORAGE: &str = "media";

/// Each user's Android folder in internal storage, and the folders in it
/// the apps keep theirs in.
const APPS_FOLDER: &str = "Android";
const APPS_KINDS: [&str; 3] = ["data", "media", "obb"];

/// Where each user the phone has keeps a folder named by the user's
/// number, from the data partition: what the user's apps read before the
/// screen lock is entered.
const USERS: &str = "user_de";

/// What of the data partition a backup in the layout `format` leaves out
/// on this phone, and a restore leaves as it is: what every phone's does,
/// and what the phone's own secure world keeps in step, which `phone`
/// lists; as the one account of the partition's places has it.
fn data_skipped(phone: &[String], format: u32) -> Skipped {
    skyward_backup::layout::data_skipped(phone, format)
}

/// What of internal storage a backup of the users' own files leaves out,
/// and a restore of them leaves as it is: the apps' folders, which go with
/// the data partition's files, and the backups kept there, this one among
/// them.
fn storage_skipped() -> Skipped {
    skyward_backup::layout::backup_storage_skipped()
}

pub struct BackupTask {
    /// Which of [`Part::ALL`] to take.
    pub parts: [bool; 5],
    /// The folder of backups at the place chosen; this one goes into a
    /// folder of its own there, called `stamp`.
    pub into: PathBuf,
    pub stamp: String,
    pub ownership: Ownership,
    pub compress: bool,
    pub verify: bool,
    /// Who writes to the place, where it is a USB drive or the card, read-
    /// only while nobody does: the backup holds it writable while it
    /// writes, and lets go once done, whatever came of it.
    pub writers: Option<Arc<Writers>>,
    /// When the backup is made, in Unix seconds, the phone by its
    /// codename, and the system it runs, by its version and by the
    /// Android it is.
    pub made: i64,
    pub device: String,
    pub system: Option<String>,
    pub android: Option<String>,
    /// The phone's partitions of the baseband's settings and the sensors'
    /// calibration, and what of the data partition its own secure world
    /// keeps in step, which a backup leaves out.
    pub efs: Vec<String>,
    pub skipped: Vec<String>,
}

/// How internal storage is restored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaMode {
    /// What the backup does not hold stays.
    Merge,
    /// What the backup does not hold goes, as the user agrees once told
    /// how much.
    Mirror,
}

impl MediaMode {
    fn word(self) -> &'static str {
        match self {
            MediaMode::Merge => "merge",
            MediaMode::Mirror => "mirror",
        }
    }

    fn read(word: &str) -> Option<MediaMode> {
        match word {
            "merge" => Some(MediaMode::Merge),
            "mirror" => Some(MediaMode::Mirror),
            _ => None,
        }
    }
}

pub struct RestoreTask {
    pub folder: PathBuf,
    /// Which of [`Part::ALL`] to restore.
    pub parts: [bool; 5],
    pub device: String,
    /// The system the phone runs, as its version reads, and the Android it
    /// is, as its release reads.
    pub system: Option<String>,
    pub android: Option<String>,
    /// The partitions the recovery never writes, as the phone's description
    /// lists them.
    pub protected: Vec<String>,
    /// What of the data partition the phone's own secure world keeps in
    /// step, which a restore leaves as it is.
    pub skipped: Vec<String>,
    /// The partitions of the baseband and EFS a backup keeps and a restore
    /// never writes back, as the phone's description lists them.
    pub never_restored: Vec<String>,
    /// Internal storage is mirrored: what it holds that the backup does not
    /// goes, as the user agrees once told how much.
    pub media_mirror: bool,
    /// What has to happen before the slot's partitions in super are written
    /// over, as before an update.
    pub detach: skyward_install::Detach,
}

/// Read a backup made before back whole again, and check every entry of
/// its archives, as a restore would; then record how that went in its
/// manifest, given what `ownership` says, the place held writable for that
/// alone where it is a USB drive or the card: the check itself only reads.
pub struct CheckTask {
    pub folder: PathBuf,
    pub ownership: Ownership,
    pub writers: Option<Arc<Writers>>,
}

pub enum Task {
    Backup(BackupTask),
    Restore(RestoreTask),
    Check(CheckTask),
}

/// Why backing up or restoring does not start.
#[derive(Debug)]
pub enum Refusal {
    /// Too little room where the backup goes: the bytes it takes, and the
    /// bytes free.
    Room { needed: u64, free: u64 },
    /// An update is in flight, and the slot's partitions in super are its
    /// to change.
    Update(SnapshotState),
    /// The backup was made on this other phone.
    OtherPhone(String),
    /// This partition in super is not the size it was backed up at.
    Resized(String),
    /// The data partition's files are those of a newer Android than the
    /// phone's system is, which does not read them: the release the backup
    /// was made on, and the phone's.
    OlderAndroid { was: String, now: String },
    /// The backup did not pass its check once it was written, for this
    /// reason: it is restored only once a check of it again passes.
    Unchecked(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Room { needed, free } => write!(f, "the backup takes {needed} bytes, and {free} are free"),
            Refusal::Update(state) => write!(f, "an update is in flight ({state:?})"),
            Refusal::OtherPhone(device) => write!(f, "the backup was made on {device}"),
            Refusal::Resized(name) => write!(f, "{name} is not the size it was backed up at"),
            Refusal::OlderAndroid { was, now } => write!(f, "the data partition was backed up on Android {was}, and the phone runs Android {now}"),
            Refusal::Unchecked(why) => write!(f, "the backup did not pass its check once it was written ({why}); check it again first"),
        }
    }
}

impl std::error::Error for Refusal {}

/// An entry a restore could not put back for a reason of its own, the
/// archive reading on past it: the user chooses what to do.
#[derive(Clone, Debug)]
pub struct Question {
    /// Where it goes on the phone.
    pub path: PathBuf,
    pub folder: bool,
    /// What failed in full, and what the failures that are similar share.
    pub why: String,
    pub similar: String,
    /// What the phone had there was already changed.
    pub changed: bool,
}

/// Where the whole list of what mirroring would take away goes, for the
/// user to fetch: `adb pull /skyward/run/mirror-preview.txt`.
pub const MIRROR_PREVIEW: &str = "/skyward/run/mirror-preview.txt";

/// A name for a Mirror preview no other has: the backup's, and when, to the
/// millisecond, with a count of the previews this recovery made (dev8.2).
fn preview_id(folder: &Path) -> String {
    static MADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or_default();
    let n = MADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    format!("{} at {ms} ms #{n}", folder.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
}

/// What the page asks about mirroring: how much goes, the first of what
/// goes, as counted, and where the whole list is.
fn mirror_ask(preview: &archive::Preview, saved: archive::ListSaved) -> skyward_ui::app::MirrorAsk {
    use skyward_ui::app::{MirrorEntry, MirrorKind, MIRROR_SHOWN};
    let first = preview
        .listed
        .iter()
        .take(MIRROR_SHOWN)
        .map(|g| MirrorEntry {
            path: archive::shown_path(&g.rel),
            kind: match g.kind {
                archive::GoneKind::File => MirrorKind::File,
                archive::GoneKind::Folder => MirrorKind::Folder,
                archive::GoneKind::Link => MirrorKind::Link,
                archive::GoneKind::Other => MirrorKind::Other,
            },
            bytes: g.bytes,
        })
        .collect();
    let list = saved.saved.map(|()| MIRROR_PREVIEW.to_string());
    skyward_ui::app::MirrorAsk { entries: preview.cleared.entries, bytes: preview.cleared.bytes, first, list, earlier: saved.earlier }
}

pub enum Event {
    /// An entry could not be put back: the restore waits for
    /// [`Worker::answer`], as long as it takes.
    Ask(Question),
    /// Mirroring internal storage takes away this much the backup does not
    /// hold, these first, and the whole list is where it says: the restore,
    /// nothing written yet, waits for [`Worker::mirror`].
    Mirror(skyward_ui::app::MirrorAsk),
    /// The parts the work goes through, each by name with its bytes; told
    /// once they are known, as measuring the data partition's files takes
    /// a while.
    Plan(Vec<(String, u64)>),
    /// The part under way, the bytes of it done of how many in this pass
    /// over it, and whether this is the pass that checks a backup against
    /// what it recorded.
    At { item: usize, done: u64, of: u64, checking: bool },
    Ended(End),
}

pub enum End {
    /// A backup made, in this folder: with why its check once it was
    /// written failed, where it did, the backup kept all the same and
    /// marked as not to be restored; and what is to be known of how it was
    /// read.
    Saved { folder: PathBuf, failed_check: Option<String>, notes: Vec<String> },
    /// A backup restored, but for the folders a key of their own began in
    /// that are gone, which only the system makes, with what the backup
    /// held in them: those of users the phone has not got. With the files
    /// put back without the fs-verity check they were archived with, and
    /// why.
    /// And how internal storage was restored, where it was, with what was
    /// taken away from it that the backup does not hold.
    Restored { unmade: Vec<PathBuf>, verity_lost: Vec<(PathBuf, String)>, left: Vec<archive::Left>, media: Option<(MediaMode, archive::Cleared)> },
    /// A backup checked again: whether it read back whole, and why not.
    Checked(Result<(), String>),
    /// Stopped as asked, with nothing of the backup left, or nothing of
    /// the restore written.
    Stopped,
    Refused(Refusal),
    Failed(String),
}

pub struct Worker {
    /// Where the user's answers go to a restore asking about an entry. It
    /// goes first when the worker goes, which waits for its thread: a
    /// restore still waiting for an answer then hears none and stops.
    answers: Option<Sender<Reply>>,
    cancel: Arc<AtomicBool>,
    /// The screen lets it go once the work has ended.
    worker: skyward_sys::worker::Worker<Event>,
}

impl Worker {
    pub fn start(task: Task) -> Result<Worker> {
        let cancel = Arc::new(AtomicBool::new(false));
        let stop = cancel.clone();
        let (answers, heard) = mpsc::channel();
        let worker = skyward_sys::worker::Worker::start("backup", move |teller| {
            let tell = |event: Event| {
                teller.tell(event);
            };
            let ended = match task {
                Task::Backup(t) => backup(t, &tell, &stop),
                Task::Restore(t) => restore(t, &tell, &stop, &heard),
                Task::Check(t) => check_again(t, &tell, &stop).map(End::Checked),
            };
            let end = match ended {
                Ok(end) => end,
                Err(e) if e.is::<Cancelled>() => End::Stopped,
                Err(e) => match e.downcast::<Refusal>() {
                    Ok(refusal) => End::Refused(refusal),
                    Err(e) => End::Failed(format!("{e:#}")),
                },
            };
            let said = match &end {
                End::Saved { folder, failed_check: None, notes } => format!("backup saved in {}, checked as asked; notes {notes:?}", folder.display()),
                End::Saved { folder, failed_check: Some(why), notes } => {
                    format!("backup saved in {} but did not pass its check, and is kept marked so: {why}; notes {notes:?}", folder.display())
                }
                End::Restored { unmade, verity_lost, left, media } if left.is_empty() => {
                    format!("backup restored, all but {unmade:?}; {} files without their fs-verity check; internal storage {media:?}", verity_lost.len())
                }
                End::Restored { unmade, verity_lost, left, media } => format!(
                    "backup restored in part: {} entries left out as the user chose; all but {unmade:?}; {} files without their fs-verity check; internal storage {media:?}",
                    left.len(),
                    verity_lost.len()
                ),
                End::Checked(Ok(())) => "backup checked again: it reads back whole".into(),
                End::Checked(Err(why)) => format!("backup checked again and did not pass: {why}"),
                End::Stopped => "backup stopped".into(),
                End::Refused(why) => format!("backup refused: {why}"),
                End::Failed(why) => format!("backup failed: {why}"),
            };
            skyward_sys::kmsg(&said).expect("the kernel log takes a line");
            tell(Event::Ended(end));
        })?;
        Ok(Worker { answers: Some(answers), cancel, worker })
    }

    /// What the user chose about the entry a restore asked about.
    pub fn answer(&self, decision: archive::Decision) {
        // A restore that has ended hears nothing; nothing waits on it.
        if let Some(answers) = &self.answers {
            let _ = answers.send(Reply::Decision(decision));
        }
    }

    /// Whether the user agreed to what mirroring takes away.
    pub fn mirror(&self, go: bool) {
        if let Some(answers) = &self.answers {
            let _ = answers.send(Reply::Mirror(go));
        }
    }

    /// Readable while events wait.
    pub fn fd(&self) -> RawFd {
        self.worker.fd()
    }

    /// The events since the last call.
    pub fn events(&self) -> Vec<Event> {
        self.worker.events()
    }

    /// Ask the work to stop; it does between two chunks, and a restore
    /// only while nothing is written yet.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Drop for Worker {
    /// The answers go before the thread is waited for: one waiting for an
    /// answer stops, rather than both waiting on each other.
    fn drop(&mut self) {
        self.answers.take();
    }
}

/// What the user answers a restore waiting on them.
pub enum Reply {
    Decision(archive::Decision),
    Mirror(bool),
}

/// Where a part comes from for a backup.
enum Source {
    /// A partition of its own, at this device.
    Block(PathBuf),
    /// One of the slot's partitions in super, by its base name.
    Logical(String),
    /// The data partition's files.
    Data,
    /// The users' own files in internal storage.
    Media,
}

/// A partition by its name among the links the phone gives them.
fn partition(name: &str) -> PathBuf {
    Path::new(BY_NAME).join(name)
}

/// Tells how far a part has come in a pass over it, at most every
/// [`PROGRESS_EVERY`].
struct Telling<'a> {
    tell: &'a dyn Fn(Event),
    item: usize,
    of: u64,
    checking: bool,
    told: Instant,
}

impl Telling<'_> {
    fn new(tell: &dyn Fn(Event), item: usize, of: u64, checking: bool) -> Telling<'_> {
        tell(Event::At { item, done: 0, of, checking });
        Telling { tell, item, of, checking, told: Instant::now() }
    }

    fn done(&mut self, done: u64) {
        if self.told.elapsed() >= PROGRESS_EVERY {
            self.told = Instant::now();
            (self.tell)(Event::At { item: self.item, done, of: self.of, checking: self.checking });
        }
    }
}

/// Copy `len` bytes from `from` to `to`, telling how far, and stopping when
/// asked.
fn copy(from: &mut impl Read, to: &mut impl Write, len: u64, cancel: &AtomicBool, telling: &mut Telling) -> Result<()> {
    let mut buf = vec![0u8; CHUNK];
    let mut done = 0u64;
    while done < len {
        if cancel.load(Ordering::Relaxed) {
            return Err(Cancelled.into());
        }
        let want = (len - done).min(CHUNK as u64) as usize;
        from.read_exact(&mut buf[..want]).context("read")?;
        to.write_all(&buf[..want]).context("write")?;
        done += want as u64;
        telling.done(done);
    }
    Ok(())
}

/// The reference of the key the data partition's own folders are encrypted
/// with, in hex.
fn data_key() -> Result<String> {
    let bytes = fs::read(DATA_KEY).with_context(|| format!("read {DATA_KEY}"))?;
    Ok(hex::encode(bytes))
}

/// The bytes free where `path` is, or would be made.
fn free_bytes(path: &Path) -> Result<u64> {
    let there = path.ancestors().find(|p| p.exists()).context("the root is always there")?;
    Ok(mount::space(there).with_context(|| format!("look at the room on {}", there.display()))?.available)
}

/// The slot's partitions in super are read or written whole only while no
/// update is changing them.
fn no_update() -> Result<()> {
    let state = skyward_vab::snapshot_state()?;
    if state != SnapshotState::None {
        return Err(Refusal::Update(state).into());
    }
    Ok(())
}

fn backup(t: BackupTask, tell: &dyn Fn(Event), cancel: &AtomicBool) -> Result<End> {
    let slot = skyward_vab::current_slot()?.context("not an A/B phone")?;
    let [boot, system, data, media, efs] = t.parts;
    if system {
        no_update()?;
    }
    // What a backup takes is what the classifier says, the same as the
    // restore's own lists (layout's tests hold them to each other).
    let skipped = data_skipped(&t.skipped, FORMAT);
    let storage_skipped = storage_skipped();
    let mut plan: Vec<(Part, String, Source, u64)> = Vec::new();
    // What the parts' files take uncompressed: the bytes each holds, and
    // the data partition's archive headers.
    let mut needed = 0;
    if boot {
        // The boot partitions are backed up as the installed system's,
        // whose boot set goes back into them first.
        skyward_systems::install::ensure_installed()?;
        for name in BOOT {
            let device = partition(&format!("{name}{}", slot.suffix()));
            if device.exists() {
                let size = skyward_block::size_bytes(&device)?;
                plan.push((Part::Boot, name.to_string(), Source::Block(device), size));
            }
        }
    }
    if system {
        // A partition of the slot that holds nothing has nothing to keep.
        for (base, size) in skyward_vab::slot_sizes(slot)?.into_iter().filter(|(_, size)| *size > 0) {
            plan.push((Part::System, base.clone(), Source::Logical(base), size));
        }
    }
    if data {
        let (bytes, entries) = archive::measure(Path::new(DATA), &skipped, cancel).context("measure the data partition's files")?;
        plan.push((Part::Data, "data".into(), Source::Data, bytes));
        needed += entries * ENTRY_BYTES;
    }
    if media {
        let (bytes, entries) = archive::measure(Path::new(SHARED_STORAGE), &storage_skipped, cancel).context("measure internal storage's files")?;
        plan.push((Part::Media, "media".into(), Source::Media, bytes));
        needed += entries * ENTRY_BYTES;
    }
    if efs {
        for name in &t.efs {
            let device = partition(name);
            ensure!(device.exists(), "the phone has no partition {name}");
            let size = skyward_block::size_bytes(&device)?;
            plan.push((Part::Efs, name.clone(), Source::Block(device), size));
        }
    }
    // Compressed, what the files take is not known until they are written.
    needed += plan.iter().map(|p| p.3).sum::<u64>();
    let free = free_bytes(&t.into)?;
    if !t.compress && needed > free {
        return Err(Refusal::Room { needed, free }.into());
    }
    tell(Event::Plan(plan.iter().map(|(_, name, _, size)| (name.clone(), *size)).collect()));
    let lease = t.writers.as_ref().map(|w| w.acquire("backup")).transpose()?;
    let folder = t.into.join(&t.stamp);
    let made = (|| -> Result<(Option<String>, Vec<String>)> {
        skyward_files::make_folders(&folder, t.ownership)?;
        let mut items = Vec::new();
        let mut notes = Vec::new();
        for (k, (part, name, source, size)) in plan.iter().enumerate() {
            let file = match (part, t.compress) {
                (Part::Data | Part::Media, false) => format!("{name}.tar"),
                (Part::Data | Part::Media, true) => format!("{name}.tar.lz4"),
                (_, false) => format!("{name}.img"),
                (_, true) => format!("{name}.img.lz4"),
            };
            let mut writer = Writer::create(&folder, &file, t.compress, t.ownership);
            let mut telling = Telling::new(tell, k, *size, false);
            match source {
                Source::Block(device) => {
                    // A partition the phone's own programs keep mounted is
                    // frozen while it is read: all they wrote is on it, and
                    // nothing is written meanwhile.
                    let _frozen = match *part == Part::Efs {
                        true => match Frozen::mounted(device)? {
                            Freeze::Frozen(frozen) => Some(frozen),
                            Freeze::NotMounted => None,
                            Freeze::Failed(note) => {
                                notes.push(note);
                                None
                            }
                        },
                        false => None,
                    };
                    let mut from = File::open(device).with_context(|| format!("open {}", device.display()))?;
                    // What is read comes from the storage, not pages kept
                    // from before.
                    unsafe { libc::posix_fadvise(from.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
                    copy(&mut from, &mut writer, *size, cancel, &mut telling).with_context(|| format!("back up {name}"))?;
                }
                Source::Logical(base) => {
                    let whole = skyward_vab::map_whole(slot, base, &format!("skyward-backup-{base}{}", slot.suffix()), true)?;
                    let copied = File::open(&whole.device)
                        .with_context(|| format!("open {}", whole.device.display()))
                        .and_then(|mut from| copy(&mut from, &mut writer, whole.size, cancel, &mut telling));
                    skyward_vab::unmap_whole(&whole)?;
                    copied.with_context(|| format!("back up {name}"))?;
                }
                Source::Data => {
                    let packed = archive::pack(Path::new(DATA), &skipped, &mut writer, cancel, &mut |done| telling.done(done))
                        .context("back up the data partition's files")?;
                    tell_verity("the data partition", &packed.verity)?;
                }
                Source::Media => {
                    let packed = archive::pack(Path::new(SHARED_STORAGE), &storage_skipped, &mut writer, cancel, &mut |done| telling.done(done))
                        .context("back up internal storage's files")?;
                    tell_verity("internal storage", &packed.verity)?;
                }
            }
            items.push(Item { part: *part, name: name.clone(), stored: writer.finish()? });
        }
        // A backup written whole that does not check is kept, marked as
        // not to be restored, rather than taken away: it may check once
        // the recovery reads it better. One stopped is taken away.
        let failed_check = match t.verify {
            true => check_parts(&folder, &items, tell, cancel)?,
            false => None,
        };
        let data_key = if data { Some(data_key()?) } else { None };
        let manifest = Manifest {
            format: FORMAT,
            device: t.device.clone(),
            made: t.made,
            slot: slot.suffix().into(),
            system: t.system.clone(),
            android: t.android.clone(),
            data_key,
            check: t.verify.then_some(if failed_check.is_some() { Check::Failed } else { Check::Passed }),
            check_error: failed_check.clone(),
            notes: notes.clone(),
            items,
        };
        manifest.write(&folder, t.ownership)?;
        unsafe { libc::sync() };
        Ok((failed_check, notes))
    })();
    // A backup that did not finish is not left half made.
    let made = match made {
        Err(e) if folder.exists() => match fs::remove_dir_all(&folder) {
            Ok(()) => Err(e),
            Err(r) => Err(e.context(format!("taking away {} afterwards failed too: {r}", folder.display()))),
        },
        other => other,
    };
    // Let go: with nobody else writing, what was written goes out to the
    // card and the place is read-only again; one that stays writable is
    // told in the log and made read-only later.
    drop(lease);
    let (failed_check, notes) = made?;
    Ok(End::Saved { folder, failed_check, notes })
}

/// Read a part back from its files whole and see that it is what was
/// stored.
fn check(folder: &Path, stored: &Stored, cancel: &AtomicBool, telling: &mut Telling) -> Result<()> {
    let mut reader = Reader::open(folder, stored);
    copy(&mut reader, &mut io::sink(), stored.size, cancel, telling)?;
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).context("read")?;
    ensure!(rest.is_empty(), "the backup holds more than was stored");
    reader.check(stored)
}

/// Read a part back from its files whole and see that it is what was
/// stored; for the files of the data partition or of internal storage,
/// check every entry of the archive as a restore reads it, as it goes.
fn check_part(folder: &Path, item: &Item, cancel: &AtomicBool, telling: &mut Telling) -> Result<()> {
    if !matches!(item.part, Part::Data | Part::Media) {
        return check(folder, &item.stored, cancel, telling);
    }
    let read = Cell::new(0);
    let mut reader = Reader::open(folder, &item.stored);
    let report = {
        let from = Counted { inner: &mut reader, read: &read };
        archive::validate(from, cancel, &mut || telling.done(read.get()))?
    };
    let mut rest = Vec::new();
    reader.read_to_end(&mut rest).context("read")?;
    ensure!(rest.is_empty(), "the backup holds more than its archive");
    reader.check(&item.stored)?;
    skyward_sys::kmsg(&format!(
        "{} checked: {} entries, {} files of {} bytes, {} with an fs-verity check",
        item.name,
        report.entries,
        report.files,
        report.bytes,
        report.verity.len()
    ))
}

/// Check each of `items` in the backup's `folder` in turn, telling how
/// far: why the first that does not check failed, or none. Stopping is
/// not a failure of the check.
fn check_parts(folder: &Path, items: &[Item], tell: &dyn Fn(Event), cancel: &AtomicBool) -> Result<Option<String>> {
    for (k, item) in items.iter().enumerate() {
        let mut telling = Telling::new(tell, k, item.stored.size, true);
        match check_part(folder, item, cancel, &mut telling) {
            Ok(()) => {}
            Err(e) if e.is::<Cancelled>() => return Err(e),
            Err(e) => return Ok(Some(format!("check {}: {e:#}", item.name))),
        }
    }
    Ok(None)
}

/// Check the backup in `t.folder` again, and record how it went in its
/// manifest: one that now checks may be restored, as after the recovery
/// learned to read it. A backup whose manifest records no check, made by a
/// recovery that did not record one, is left as it is when it passes: its
/// manifest is written only to record a failure, or to take one away.
fn check_again(t: CheckTask, tell: &dyn Fn(Event), cancel: &AtomicBool) -> Result<Result<(), String>> {
    let manifest = Manifest::read(&t.folder)?;
    tell(Event::Plan(manifest.items.iter().map(|i| (i.name.clone(), i.stored.size)).collect()));
    let failed = check_parts(&t.folder, &manifest.items, tell, cancel)?;
    let checked = Manifest { check: Some(if failed.is_some() { Check::Failed } else { Check::Passed }), check_error: failed.clone(), ..manifest.clone() };
    let recorded = failed.is_some() || manifest.check == Some(Check::Failed);
    if recorded && checked != manifest {
        let lease = t.writers.as_ref().map(|w| w.acquire("the record of a backup's check")).transpose()?;
        let written = checked.rewrite(&t.folder, t.ownership);
        drop(lease);
        written.context("record the check in the backup's manifest")?;
    }
    Ok(failed.map_or(Ok(()), Err))
}

/// Whether `item` is a partition of the baseband and EFS the phone's
/// description says is never restored.
fn never_restored(item: &Item, never: &[String]) -> bool {
    item.part == Part::Efs && never.contains(&item.name)
}

/// The index of a part in [`Part::ALL`].
fn index(part: Part) -> usize {
    Part::ALL.iter().position(|&p| p == part).expect("every part is listed")
}

/// A reader that counts the bytes it gives, where the count can be read
/// while the reader is lent out.
struct Counted<'a, R> {
    inner: R,
    read: &'a Cell<u64>,
}

impl<R: Read> Read for Counted<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

fn restore(t: RestoreTask, tell: &dyn Fn(Event), cancel: &AtomicBool, heard: &Receiver<Reply>) -> Result<End> {
    let manifest = Manifest::read(&t.folder)?;
    if manifest.device != t.device {
        return Err(Refusal::OtherPhone(manifest.device).into());
    }
    if let Some(why) = manifest.failed_check() {
        return Err(Refusal::Unchecked(why.to_string()).into());
    }
    let slot = skyward_vab::current_slot()?.context("not an A/B phone")?;
    let mut items: Vec<&Item> = manifest.items.iter().filter(|i| t.parts[index(i.part)]).collect();
    ensure!(!items.is_empty(), "nothing chosen to restore is in the backup");
    // What the phone's description says is never restored stays in the
    // backup, of any backup: the rest of its part is restored as ever.
    let kept_out: Vec<String> = items.iter().filter(|i| never_restored(i, &t.never_restored)).map(|i| i.name.clone()).collect();
    if !kept_out.is_empty() {
        items.retain(|i| !never_restored(i, &t.never_restored));
        skyward_sys::kmsg(&format!("{} kept in the backup and never restored, as the phone's description says", kept_out.join(", ")))?;
        ensure!(!items.is_empty(), "{} is kept in the backup and never restored; nothing else was chosen, and nothing was written", kept_out.join(", "));
    }
    items.sort_by_key(|i| RESTORE_ORDER.iter().position(|&p| p == i.part));
    // All that can be seen before anything is read or written. Nothing is
    // restored while an update is in flight: its partitions are its own,
    // and the data partition may yet be rolled back with it.
    let system = items.iter().any(|i| i.part == Part::System);
    let boot = items.iter().any(|i| i.part == Part::Boot);
    let files = items.iter().any(|i| matches!(i.part, Part::Data | Part::Media));
    no_update()?;
    if files {
        ensure!(
            !Path::new(CHECKPOINT).exists(),
            "the data partition keeps a checkpoint of an update that has not yet started whole ({CHECKPOINT}): start the system once first; nothing was written"
        );
        ensure!(mount::is_mount_point(Path::new(DATA))?, "the data partition is not open; nothing was written");
    }
    // The boot partitions go back over the system they were backed up
    // with, and over no other: with the system's partitions from the same
    // backup, or onto the very system they were taken from.
    if boot && !system {
        match (&manifest.system, &t.system) {
            (Some(was), Some(now)) if was == now => {}
            (was, now) => bail!(
                "the boot partitions were backed up with the system {}, and the phone runs {}: they go back only onto that system, or with its partitions from the same backup; nothing was written",
                was.as_deref().unwrap_or("not known"),
                now.as_deref().unwrap_or("not known")
            ),
        }
    }
    let sizes = if system { skyward_vab::slot_sizes(slot)? } else { Vec::new() };
    for item in &items {
        match item.part {
            Part::Boot | Part::Efs => {
                ensure!(!t.protected.contains(&item.name), "{} is a partition the recovery never writes; nothing was written", item.name);
                let device = target(item, slot);
                ensure!(device.exists(), "the phone has no partition {}", device.display());
                let size = skyward_block::size_bytes(&device)?;
                ensure!(size == item.stored.size, "{} holds {size} bytes, and its backup {}", device.display(), item.stored.size);
                // A partition the phone's own programs hold files open on
                // cannot be taken from them to be written.
                let dev = skyward_block::devnum(&device)?;
                if let Some(point) = mount::points_of(dev)?.first() {
                    let by = holders(dev)?;
                    ensure!(
                        by.is_empty(),
                        "{} is in use at {} by {}: it cannot be written while the phone's own programs use it; nothing was written",
                        item.name,
                        point.display(),
                        by.join(", ")
                    );
                }
            }
            Part::System => {
                let size = sizes.iter().find(|(base, _)| *base == item.name).map(|(_, size)| *size);
                if size != Some(item.stored.size) {
                    return Err(Refusal::Resized(item.name.clone()).into());
                }
            }
            Part::Data => {
                if let (Some(was), Some(now)) = (&manifest.android, &t.android)
                    && let (Some(backed_up), Some(running)) = (release(was), release(now))
                    && running < backed_up
                {
                    return Err(Refusal::OlderAndroid { was: was.clone(), now: now.clone() }.into());
                }
            }
            Part::Media => {}
        }
    }
    // A data partition made afresh since the backup, as a factory reset
    // makes it, has another key: the backup's files go into it under the
    // keys it has now.
    let afresh = match items.iter().any(|i| i.part == Part::Data) {
        true => manifest.data_key.as_deref() != Some(data_key()?.as_str()),
        false => false,
    };
    tell(Event::Plan(items.iter().map(|i| (i.name.clone(), i.stored.size)).collect()));
    // A damaged backup is not written anywhere. The files of the data
    // partition and of internal storage are read through as a restore
    // would put them back, to see the room they take and the folders they
    // go into, which must be open.
    let mut grows = 0u64;
    let mut largest = 0u64;
    let mut key_roots = Vec::new();
    let media = items.iter().any(|i| i.part == Part::Media).then_some(if t.media_mirror { MediaMode::Mirror } else { MediaMode::Merge });
    // A list an earlier Mirror preview left is no list of this restore's,
    // merged or mirrored: it goes first, or the log says it may remain and
    // is not this one's (dev8.2).
    if media.is_some() {
        match archive::clear_preview_list(Path::new(MIRROR_PREVIEW)) {
            Ok(()) => skyward_sys::kmsg("mirror preview: none for this restore yet; an earlier list, if any, taken away")?,
            Err(why) => skyward_sys::kmsg(&format!("mirror preview: none for this restore yet; an earlier list could not be taken away and is not this restore's: {why}"))?,
        }
    }
    let mut agreed = None;
    for (k, item) in items.iter().enumerate() {
        let mut telling = Telling::new(tell, k, item.stored.size, true);
        let (root, skipped) = match item.part {
            Part::Data => (Path::new(DATA), restored_data_skipped(Path::new(DATA), &t.skipped, manifest.format)?),
            Part::Media => (Path::new(SHARED_STORAGE), storage_skipped()),
            _ => {
                check(&t.folder, &item.stored, cancel, &mut telling).with_context(|| format!("check {}; nothing was written", item.name))?;
                continue;
            }
        };
        let survey = survey(&t.folder, &item.stored, root, &skipped, cancel, &mut telling).with_context(|| format!("check {}; nothing was written", item.name))?;
        // Mirrored, internal storage loses what the backup does not hold:
        // the user is told how much before anything is written, and the
        // restore goes on only as they agree.
        if item.part == Part::Media && media == Some(MediaMode::Mirror) {
            let preview = survey.would_take_away(root, &skipped).context("count what mirroring takes away; nothing was written")?;
            let gone = preview.cleared;
            // The whole list goes to a file of its own, not the log: the
            // same entries, counted once, that the page lists the first of
            // and the user agrees to (dev8.1), its first line naming this
            // preview, as the log does (dev8.2).
            let id = preview_id(&t.folder);
            let path = Path::new(MIRROR_PREVIEW);
            let saved = archive::save_preview_list(path, &archive::preview_list(root, &preview, &id));
            match (&saved.saved, &saved.earlier) {
                (Ok(()), _) => skyward_sys::kmsg(&format!("mirror preview {id}: mirroring internal storage takes away {} entries, {} bytes, all listed, saved at {MIRROR_PREVIEW}; asking the user", gone.entries, gone.bytes))?,
                (Err(why), earlier) => skyward_sys::kmsg(&format!(
                    "mirror preview {id}: mirroring internal storage takes away {} entries, {} bytes; the list of them was not saved: {why}{}; asking the user",
                    gone.entries,
                    gone.bytes,
                    earlier.as_ref().map(|e| format!("; an earlier list may remain there, not this one: {e}")).unwrap_or_default()
                ))?,
            }
            let listed = saved.saved.is_ok();
            tell(Event::Mirror(mirror_ask(&preview, saved)));
            let agreed_to = matches!(heard.recv(), Ok(Reply::Mirror(true)));
            let answer = if agreed_to { "agreed" } else { "cancelled, nothing written" };
            skyward_sys::kmsg(&format!("mirror preview {id}: {answer}"))?;
            if listed && let Err(why) = archive::mark_preview_list(path, &id, answer) {
                skyward_sys::kmsg(&format!("mirror preview {id}: the answer could not be said in the list: {why}"))?;
            }
            if !agreed_to {
                return Err(Cancelled.into());
            }
            skyward_sys::kmsg("the user agreed to mirror internal storage")?;
            agreed = Some(preview.agreed);
        }
        let r = &survey.report;
        skyward_sys::kmsg(&format!(
            "{} checked before writing: {} entries ({} folders, {} files of {} bytes, {} links, {} second names), {} with an fs-verity check",
            item.name,
            r.entries,
            r.folders,
            r.files,
            r.bytes,
            r.symlinks,
            r.hardlinks,
            r.verity.len()
        ))?;
        grows += survey.growth;
        largest = largest.max(survey.largest);
        key_roots.extend(survey.key_roots.iter().map(|rel| root.join(rel)));
    }
    if files {
        for folder in &key_roots {
            ensure!(
                skyward_crypto::fscrypt::unlocked(folder)?,
                "{} is locked: every user's files must be open for a restore; nothing was written",
                folder.display()
            );
        }
        let needed = grows + largest + ROOM_KEPT;
        let free = free_bytes(Path::new(DATA))?;
        skyward_sys::kmsg(&format!(
            "the restore adds at most {grows} bytes to the data partition, its largest file {largest}; {free} are free"
        ))?;
        if needed > free {
            return Err(Refusal::Room { needed, free }.into());
        }
    }
    for item in items.iter().filter(|i| matches!(i.part, Part::Boot | Part::Efs)) {
        let device = target(item, slot);
        for point in mount::points_of(skyward_block::devnum(&device)?)? {
            mount::umount(&point).with_context(|| format!("{} is in use at {}; nothing was written", device.display(), point.display()))?;
        }
    }
    if system {
        (t.detach)().context("take the slot's partitions off before writing over them")?;
    }
    // The boot partitions are restored as the installed system's, whose
    // boot set goes back into them first, so that the second system's is
    // not left kept as being there.
    if boot {
        skyward_systems::install::ensure_installed()?;
    }
    // Once anything is written, the restore goes on to its end; until then
    // the phone starts in the recovery, and a note on /metadata tells what
    // was being restored.
    let said = begin_writing(&t.folder, &items, media)?;
    let mut log = vec![format!("restore of {} from {}", items.iter().map(|i| i.name.as_str()).collect::<Vec<_>>().join(" "), t.folder.display())];
    log.extend(said);
    // An entry that cannot be put back for a reason of its own is the
    // user's to decide on: the restore waits, as long as it takes, the
    // screen showing the question; no answer, as when the screen lets the
    // restore go, stops it.
    let mut ask = |path: &Path, f: &archive::Failure| -> archive::Decision {
        let _ = skyward_sys::kmsg(&format!("could not restore {}: {}; asking the user", path.display(), f.why));
        tell(Event::Ask(Question { path: path.to_path_buf(), folder: f.folder, why: f.why.clone(), similar: f.similar.clone(), changed: f.changed }));
        // No answer, or one to another question, stops the restore.
        let decision = match heard.recv() {
            Ok(Reply::Decision(decision)) => decision,
            Ok(Reply::Mirror(_)) | Err(_) => archive::Decision::Abort,
        };
        let _ = skyward_sys::kmsg(&format!("{}: {decision:?}, as the user chose", path.display()));
        decision
    };
    let others = match agreed {
        Some(agreed) => Others::Agreed(agreed),
        None => Others::Kept,
    };
    let written = write_parts(&t.folder, &t.skipped, &t.never_restored, others, &manifest, &items, slot, afresh, tell, &mut log, &mut ask);
    let outcome = match &written {
        Ok((_, _, left, _)) if left.is_empty() => Ended::Whole,
        Ok((_, _, left, _)) => Ended::Partial(left),
        Err(e) => Ended::Failed(e),
    };
    let ended = end_writing(&t.folder, &items, outcome, &log);
    match written {
        Ok((unmade, verity_lost, left, taken)) => {
            ended?;
            Ok(End::Restored { unmade, verity_lost, left, media: media.map(|m| (m, taken.unwrap_or_default())) })
        }
        Err(e) => {
            if let Err(why) = ended {
                skyward_sys::kmsg(&format!("the restore's end was not noted: {why:#}"))?;
            }
            Err(e.context(PARTWAY))
        }
    }
}

/// The folders of users gone that a restore did not make, the files it put
/// back without their fs-verity check, with why, and the entries left out
/// as the user chose, by where they are on the phone; and what was taken
/// away from internal storage, where it was restored.
type Written = (Vec<PathBuf>, Vec<(PathBuf, String)>, Vec<archive::Left>, Option<archive::Cleared>);

/// Write the parts `items` of the backup in `folder` back, in their order;
/// `phone_skipped` is what of the data partition the phone's secure world
/// keeps in step. What each part came to goes into `log`.
#[allow(clippy::too_many_arguments)]
fn write_parts(
    folder: &Path,
    phone_skipped: &[String],
    never: &[String],
    media_others: Others,
    manifest: &Manifest,
    items: &[&Item],
    slot: Slot,
    afresh: bool,
    tell: &dyn Fn(Event),
    log: &mut Vec<String>,
    ask: &mut dyn FnMut(&Path, &archive::Failure) -> archive::Decision,
) -> Result<Written> {
    let go_on = AtomicBool::new(false);
    let mut unmade = Vec::new();
    let mut verity_lost = Vec::new();
    let mut left = Vec::new();
    let mut media_taken = None;
    let mut media_others = Some(media_others);
    for (k, item) in items.iter().enumerate() {
        // Whatever chose the parts, a partition never restored is not
        // written.
        ensure!(!never_restored(item, never), "{} is never restored", item.name);
        log.push(format!("writing {}", item.name));
        match item.part {
            Part::Boot | Part::Efs => {
                let mut telling = Telling::new(tell, k, item.stored.size * 2, false);
                write_image(&target(item, slot), folder, &item.stored, &mut telling)?;
            }
            Part::System => {
                let mut telling = Telling::new(tell, k, item.stored.size * 2, false);
                let whole = skyward_vab::map_whole(slot, &item.name, &format!("skyward-restore-{}{}", item.name, slot.suffix()), false)?;
                let written = write_image(&whole.device, folder, &item.stored, &mut telling);
                skyward_vab::unmap_whole(&whole)?;
                written?;
            }
            Part::Data | Part::Media => {
                let mut telling = Telling::new(tell, k, item.stored.size, false);
                let read = Cell::new(0);
                let mut reader = Reader::open(folder, &item.stored);
                let from = Counted { inner: &mut reader, read: &read };
                let mut progress = |_: u64| telling.done(read.get());
                let root = if item.part == Part::Data { Path::new(DATA) } else { Path::new(SHARED_STORAGE) };
                let mut decide = |f: &archive::Failure| ask(&root.join(&f.rel), f);
                let put = match item.part {
                    Part::Data => restore_data(from, root, phone_skipped, manifest.format, afresh, &go_on, &mut progress, &mut decide)
                        .context("restore the data partition's files")?,
                    _ => {
                        let others = media_others.take().unwrap_or_default();
                        restore_storage(from, root, others, &go_on, &mut progress, &mut decide).context("restore internal storage's files")?
                    }
                };
                io::copy(&mut reader, &mut io::sink()).context("read the rest of the backup")?;
                // What the phone holds that the backup does not goes only
                // once all that was read is known to be the backup's.
                reader.check(&item.stored).context("what was read of the backup is not what was stored, so nothing the backup does not hold was taken away")?;
                let taken = put.finish().with_context(|| format!("take away what the backup does not hold from {}", root.display()))?;
                if taken.entries > 0 {
                    let said = format!("took away {} entries of {} ({} bytes of files) the backup does not hold", taken.entries, root.display(), taken.bytes);
                    skyward_sys::kmsg(&said)?;
                    log.push(said);
                }
                if item.part == Part::Media {
                    media_taken = Some(taken);
                }
                let unpacked = &put.unpacked;
                if !unpacked.verity_lost.is_empty() {
                    let some: Vec<String> = unpacked.verity_lost.iter().take(10).map(|(p, why)| format!("{} ({why})", p.display())).collect();
                    let said = format!("{} files of {} came back without their fs-verity check: {}", unpacked.verity_lost.len(), item.name, some.join("; "));
                    skyward_sys::kmsg(&said)?;
                    log.push(said);
                }
                if unpacked.links_left > 0 {
                    skyward_sys::kmsg(&format!("{} second names of files left out were left out with them", unpacked.links_left))?;
                }
                // A backup made before dev7.2 took a file right in internal
                // storage into the data partition's part as well. It is
                // internal storage's alone: that copy is not put back,
                // whether the phone has the file or not (the customer's
                // answer В3); what the phone has there stays.
                if !unpacked.apart.is_empty() {
                    let some: Vec<String> = unpacked.apart.iter().take(10).map(|p| root.join(p).display().to_string()).collect();
                    let said = format!(
                        "{} entries of {} lie right in internal storage, which is internal storage's alone: not put back from this part, whether the phone has them or not; what it has stays: {}",
                        unpacked.apart.len(),
                        item.name,
                        some.join("; ")
                    );
                    skyward_sys::kmsg(&said)?;
                    log.push(said);
                }
                for l in &unpacked.left {
                    let inside = if l.folder { format!(", with the {} entries it holds", l.inside) } else { String::new() };
                    let changed = if l.changed { "; what the phone had there was already changed" } else { "" };
                    log.push(format!("left out {}{inside}{changed}: {}", root.join(&l.rel).display(), l.why));
                }
                unmade.extend(unpacked.unmade.iter().map(|u| root.join(u)));
                verity_lost.extend(unpacked.verity_lost.iter().map(|(p, why)| (root.join(p), why.clone())));
                left.extend(unpacked.left.iter().map(|l| archive::Left { rel: root.join(&l.rel), ..l.clone() }));
            }
        }
        skyward_sys::kmsg(&format!("restored {}", item.name))?;
        log.push(format!("restored {}", item.name));
    }
    unsafe { libc::sync() };
    Ok((unmade, verity_lost, left, media_taken))
}

/// Read a part of files back whole, see that it is what was stored, and
/// what putting it back into `root` takes.
fn survey(folder: &Path, stored: &Stored, root: &Path, skipped: &Skipped, cancel: &AtomicBool, telling: &mut Telling) -> Result<archive::Survey> {
    let read = Cell::new(0);
    let mut reader = Reader::open(folder, stored);
    let surveyed = {
        let from = Counted { inner: &mut reader, read: &read };
        archive::survey(from, root, skipped, cancel, &mut || telling.done(read.get()))?
    };
    io::copy(&mut reader, &mut io::sink()).context("read the rest of the backup")?;
    reader.check(stored)?;
    Ok(surveyed)
}

/// The note a restore keeps on /metadata while it writes and after it
/// stopped partway: the backup's folder, the parts by name, then what is
/// known of how it stands, a line each.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub folder: PathBuf,
    pub parts: Vec<String>,
    /// Writing, or stopped by an error the restore met, which it says; or,
    /// with `partial`, ended with entries left out as the user chose, which
    /// it sums up.
    pub failed: Option<String>,
    pub partial: bool,
    /// How many times a restore of these parts began writing.
    pub attempts: u32,
    /// How internal storage is restored, where it is among the parts: none
    /// where a recovery before did not note it, which is then not known.
    pub media: Option<MediaMode>,
    /// How the first attempt of these parts restored it, where known.
    pub first_media: Option<MediaMode>,
}

impl Note {
    /// The note as kept: what a recovery before kept, its first two lines,
    /// and those without how internal storage was restored, reads as well.
    pub fn read(text: &str) -> Note {
        let mut lines = text.lines();
        let folder = PathBuf::from(lines.next().unwrap_or_default());
        let parts = lines.next().unwrap_or_default().split_whitespace().map(str::to_string).collect();
        let mut note = Note { folder, parts, failed: None, partial: false, attempts: 1, media: None, first_media: None };
        for line in lines {
            match line.split_once('=') {
                Some(("state", "partial")) => note.partial = true,
                Some(("error", why)) => note.failed = Some(why.to_string()),
                Some(("attempts", n)) => note.attempts = n.parse().unwrap_or(1),
                Some(("media", how)) => note.media = MediaMode::read(how),
                Some(("first-media", how)) => note.first_media = MediaMode::read(how),
                _ => {}
            }
        }
        note
    }

    fn text(&self) -> String {
        let mut text = format!("{}\n{}\n", self.folder.display(), self.parts.join(" "));
        let state = match (&self.failed, self.partial) {
            (Some(_), true) => "partial",
            (Some(_), false) => "failed",
            (None, _) => "writing",
        };
        text += &format!("state={state}\nattempts={}\n", self.attempts);
        if let Some(how) = self.media {
            text += &format!("media={}\n", how.word());
        }
        if let Some(how) = self.first_media {
            text += &format!("first-media={}\n", how.word());
        }
        if let Some(why) = &self.failed {
            text += &format!("error={}\n", why.replace('\n', " "));
        }
        text
    }

    /// The note kept now, where there is one.
    pub fn kept() -> Result<Option<Note>> {
        Ok(crate::settings::note(RESTORING)?.map(|text| Note::read(&text)))
    }
}

/// Note on /metadata that a restore of `items` from `folder` writes from
/// now on, restoring internal storage as `media` says where it is among
/// them, and have the phone start in the recovery until it ends: a
/// restore cut off, by a flat battery or a restart, leaves the phone in
/// the recovery that tells of it, rather than in a system started on half
/// its files. A restore of the same parts again counts its attempts on,
/// and keeps how the first restored internal storage. Gives what is to go
/// into the restore's log of that.
fn begin_writing(folder: &Path, items: &[&Item], media: Option<MediaMode>) -> Result<Vec<String>> {
    let parts: Vec<String> = items.iter().map(|i| i.name.clone()).collect();
    let before = Note::kept().ok().flatten().filter(|before| before.folder == folder && before.parts == parts);
    let note = again(before.as_ref(), folder, parts, media);
    let mut said = Vec::new();
    if let Some(how) = media {
        said.push(format!("internal storage restored by {}", how.word()));
    }
    if let Some(before) = &before {
        let was = before.media.map_or("a way not noted", MediaMode::word);
        said.push(format!("attempt {} of these parts; the attempt before restored internal storage by {was}", note.attempts));
        if before.media != media {
            said.push(format!("switched from {was} to {}", media.map_or("none", MediaMode::word)));
        }
    }
    crate::settings::keep_note(RESTORING, &note.text()).context("note the restore on /metadata; nothing was written")?;
    skyward_sys::bcb::arm_restore(&skyward_sys::bcb::misc()).context("have the phone start in the recovery until the restore ends; nothing was written")?;
    skyward_sys::kmsg(&format!("the restore writes from now on, attempt {}; until it ends the phone starts in the recovery; {}", note.attempts, said.join("; ")))?;
    Ok(said)
}

/// The note of a restore of `parts` from `folder` beginning to write,
/// internal storage restored as `media` says, after the note `before` of
/// the same parts, where there is one.
fn again(before: Option<&Note>, folder: &Path, parts: Vec<String>, media: Option<MediaMode>) -> Note {
    let (attempts, first_media) = match before {
        Some(before) => (before.attempts + 1, before.first_media.or(before.media)),
        None => (1, media),
    };
    Note { folder: folder.to_path_buf(), parts, failed: None, partial: false, attempts, media, first_media }
}

/// The restore has ended. Where it wrote all, its mark goes from misc,
/// leaving the rest of misc as it was, and its note goes: the phone starts
/// as it is asked to again. Where it `failed`, the mark stays and the note
/// says why, with a log of what it did beside it.
/// Where the mark cannot be taken from misc, the note stays, saying so,
/// and the phone goes on starting in the recovery: nothing of it is lost.
fn end_writing(folder: &Path, items: &[&Item], outcome: Ended, log: &[String]) -> Result<()> {
    let misc = skyward_sys::bcb::misc();
    let mut unmarked = None;
    let (why, partial) = match outcome {
        Ended::Whole => match skyward_sys::bcb::disarm_restore(&misc) {
            Ok(_) => {
                crate::settings::drop_note(RESTORING)?;
                let _ = crate::settings::drop_note(RESTORE_LOG);
                return Ok(());
            }
            Err(e) => {
                let why = format!("the restore wrote all, but its mark could not be taken from misc ({e:#}): restore again, or start the system all the same");
                unmarked = Some(e);
                (why, false)
            }
        },
        Ended::Failed(e) => (format!("{e:#}"), false),
        Ended::Partial(left) => {
            let first = left.first().map(|l| format!(", the first {}: {}", l.rel.display(), l.why)).unwrap_or_default();
            (format!("{} entries were left out as the user chose{first}", left.len()), true)
        }
    };
    let mut note = Note::kept()
        .ok()
        .flatten()
        .unwrap_or_else(|| Note { folder: folder.to_path_buf(), parts: items.iter().map(|i| i.name.clone()).collect(), attempts: 1, ..Note::default() });
    note.failed = Some(why.clone());
    note.partial = partial;
    let noted = crate::settings::keep_note(RESTORING, &note.text());
    // The mark is put back, should anything have taken it since.
    let armed = skyward_sys::bcb::arm_restore(&misc);
    // The log of the attempts before goes first, as much of it as is kept.
    let mut text = match crate::settings::note(RESTORE_LOG).ok().flatten() {
        Some(before) if note.attempts > 1 => format!("{before}--- attempt {} ---\n", note.attempts),
        _ => String::new(),
    };
    text += &format!("{}\n", log.join("\n"));
    let ended = if partial { "ended in part" } else { "failed" };
    text += &format!("{ended}: {why}\nattempt {}; the phone starts in the recovery until a restore of the same parts ends\n", note.attempts);
    if text.len() > RESTORE_LOG_BYTES {
        let cut = text.len() - RESTORE_LOG_BYTES;
        text = text[text.ceil_char_boundary(cut)..].to_string();
    }
    let logged = crate::settings::keep_note(RESTORE_LOG, &text);
    let said = if partial { "the restore ended in part" } else { "the restore stopped partway" };
    skyward_sys::kmsg(&format!("{said}, attempt {}; the phone stays in the recovery: {why}", note.attempts))?;
    noted?;
    armed?;
    logged?;
    match unmarked {
        Some(e) => Err(e.context("the restore wrote all, but its mark could not be taken from misc; the note of it stays")),
        None => Ok(()),
    }
}

/// How the writing of a restore ended: all written, written but for entries
/// left out as the user chose, or stopped by an error, the user's choice to
/// stop among them.
enum Ended<'a> {
    Whole,
    Partial(&'a [archive::Left]),
    Failed(&'a anyhow::Error),
}

/// The user starts the system all the same, the restore not ended: its mark
/// goes from misc, and its note is kept aside with its log, the phone no
/// longer kept here for it.
pub fn abandon() -> Result<()> {
    let note = crate::settings::note(RESTORING)?;
    let disarmed = skyward_sys::bcb::disarm_restore(&skyward_sys::bcb::misc())?;
    if let Some(text) = note {
        crate::settings::keep_note(ABANDONED, &format!("{text}abandoned, the system started all the same\n"))?;
        crate::settings::drop_note(RESTORING)?;
    }
    skyward_sys::kmsg(&format!("the restore not ended is let be, and the system starts all the same; the mark {}", if disarmed { "was taken from misc" } else { "was not in misc" }))
}

/// The programs holding files open on the filesystem of the device
/// numbered `(major, minor)`, each by name and process id.
fn holders((major, minor): (u32, u32)) -> Result<Vec<String>> {
    use std::os::unix::fs::MetadataExt;
    let dev = libc::makedev(major, minor) as u64;
    let on = |path: &Path| fs::metadata(path).is_ok_and(|m| m.dev() == dev);
    let mut by = Vec::new();
    for entry in fs::read_dir("/proc").context("read /proc")? {
        let Ok(entry) = entry else { continue };
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let at = entry.path();
        let mut held = on(&at.join("cwd"));
        if let Ok(fds) = fs::read_dir(at.join("fd")) {
            held = held || fds.flatten().any(|fd| on(&fd.path()));
        }
        if held {
            let name = fs::read_to_string(at.join("comm")).unwrap_or_default();
            by.push(format!("{} ({pid})", name.trim()));
        }
    }
    Ok(by)
}

/// What freezing a partition's filesystem while it is read came to.
enum Freeze {
    Frozen(Frozen),
    /// It is not mounted: nothing writes to it.
    NotMounted,
    /// It is mounted and could not be frozen: read all the same, with a
    /// note of it.
    Failed(String),
}

/// A filesystem frozen while its partition is read whole, thawed again
/// when this goes.
struct Frozen {
    at: File,
    point: PathBuf,
}

/// _IOWR('X', 119, int) and _IOWR('X', 120, int).
const FIFREEZE: libc::c_int = 0xc004_5877_u32 as libc::c_int;
const FITHAW: libc::c_int = 0xc004_5878_u32 as libc::c_int;

impl Frozen {
    /// Freeze the filesystem on `device` where it is mounted. One that
    /// cannot be frozen is read all the same, with a note that what it
    /// holds may not be all of a piece, which the kernel log is told too.
    fn mounted(device: &Path) -> Result<Freeze> {
        let Some(point) = mount::points_of(skyward_block::devnum(device)?)?.into_iter().next() else { return Ok(Freeze::NotMounted) };
        let at = File::open(&point).with_context(|| format!("open {}", point.display()))?;
        if unsafe { libc::ioctl(at.as_raw_fd(), FIFREEZE, 0) } != 0 {
            let why = io::Error::last_os_error();
            let name = device.file_name().map_or_else(|| device.display().to_string(), |n| n.to_string_lossy().into_owned());
            let note = format!("{name} was read while mounted at {} without being frozen ({why}): what it holds may not be all of a piece", point.display());
            skyward_sys::kmsg(&note)?;
            return Ok(Freeze::Failed(note));
        }
        skyward_sys::kmsg(&format!("{} frozen at {} while it is read", device.display(), point.display()))?;
        Ok(Freeze::Frozen(Frozen { at, point }))
    }
}

impl Drop for Frozen {
    fn drop(&mut self) {
        if unsafe { libc::ioctl(self.at.as_raw_fd(), FITHAW, 0) } != 0 {
            let why = io::Error::last_os_error();
            let _ = skyward_sys::kmsg(&format!("{} did not thaw: {why}", self.point.display()));
        }
    }
}

/// Tell the kernel log of the files of `what` that fs-verity checks, which
/// the backup keeps with their check.
fn tell_verity(what: &str, verity: &[PathBuf]) -> Result<()> {
    if verity.is_empty() {
        return Ok(());
    }
    let some: Vec<String> = verity.iter().take(20).map(|p| p.display().to_string()).collect();
    skyward_sys::kmsg(&format!("{} files of {what} that fs-verity checks are kept with their check: {}", verity.len(), some.join(", ")))
}

/// The Android a release names, by its number: 17 for "17", 8 for "8.1.0".
fn release(text: &str) -> Option<u32> {
    text.split('.').next()?.trim().parse().ok()
}

/// The users the phone whose data partition is at `data` has: the system
/// makes each a folder named by the user's number, under a key of the
/// user's own.
fn users(data: &Path) -> Result<BTreeSet<u32>> {
    let folder = data.join(USERS);
    let mut users = BTreeSet::new();
    for entry in fs::read_dir(&folder).with_context(|| format!("read {}", folder.display()))? {
        let entry = entry.with_context(|| format!("read {}", folder.display()))?;
        let kind = entry.file_type().with_context(|| format!("look at {}", entry.path().display()))?;
        if let Some(user) = entry.file_name().to_str().and_then(|name| name.parse().ok())
            && kind.is_dir()
        {
            users.insert(user);
        }
    }
    Ok(users)
}

/// The user that `rel`, from the data partition, is kept for alone outside
/// the folders a key of that user's own begins in: the system's record of
/// the user, which is what has it count the user among the phone's, with
/// the copies it keeps of the record as it writes; the settings it keeps
/// for them; the certificates they trust; and their apps' profiles.
fn user_of(rel: &Path) -> Option<u32> {
    let names: Vec<&str> = rel.components().map(|c| c.as_os_str().to_str().unwrap_or_default()).collect();
    let name = match names.as_slice() {
        ["system", "users", name, ..] | ["misc", "user", name, ..] | ["misc", "profiles", "cur", name, ..] => name,
        _ => return None,
    };
    name.split('.').next()?.parse().ok()
}

/// Make the data partition at `data` hold the files the backup read from
/// `from` holds of it, in the layout `format`: all but what backups leave
/// out, which stays as the phone has it, as do the phone's own keys, under
/// which the backup's files are written. Nothing kept for one user alone is
/// put back for a user the phone has not got, whose own folders only the
/// system makes: the system counts as its users those it has a record of.
/// On a data partition made `afresh` since a backup in the layout before,
/// which holds nothing of the apps' folders in internal storage, what is in
/// those folders now goes: it is owned by the apps as the system made
/// afresh numbered them, and the backup's apps, numbered as they were,
/// could not open it. Gives the folders of users gone, which are not made.
#[allow(clippy::too_many_arguments)]
fn restore_data(
    from: impl Read,
    data: &Path,
    phone_skipped: &[String],
    format: u32,
    afresh: bool,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    decide: &mut dyn FnMut(&archive::Failure) -> archive::Decision,
) -> Result<Put> {
    let skipped = restored_data_skipped(data, phone_skipped, format)?;
    let unpacked = archive::unpack(from, data, &skipped, Others::Removed, cancel, progress, decide)?;
    Ok(Put { unpacked, root: data.to_path_buf(), skipped, empty_apps: afresh && format == FORMAT_WITHOUT_STORAGE })
}

/// Files put back, and what is left to do once all that was read is known
/// to be the backup's: take away what the folder holds that the backup
/// does not, where that goes, and empty the apps' folders a data partition
/// made afresh has, for a backup in the layout before.
struct Put {
    unpacked: archive::Unpacked,
    root: PathBuf,
    skipped: Skipped,
    empty_apps: bool,
}

impl Put {
    /// What was taken away, unpacking and since.
    fn finish(&self) -> Result<archive::Cleared> {
        let mut taken = self.unpacked.taken;
        taken += self.unpacked.finish(&self.root, &self.skipped)?;
        if self.empty_apps {
            empty_apps_folders(&self.root.join(STORAGE))?;
        }
        Ok(taken)
    }
}

/// What a restore of the data partition at `data` leaves out: what the
/// backup did, and all kept for one user alone of a user the phone has
/// not got.
fn restored_data_skipped(data: &Path, phone_skipped: &[String], format: u32) -> Result<Skipped> {
    let users = users(data)?;
    Ok(data_skipped(phone_skipped, format).and(move |rel| user_of(rel).is_some_and(|user| !users.contains(&user))))
}

/// Put the users' own files the backup read from `from` holds back into
/// internal storage at `storage`: a file of the same name is the backup's
/// again, and what the backup does not hold stays, merging, or goes as the
/// user agreed to, mirroring. Gives the folders of users gone, which are
/// not made.
fn restore_storage(
    from: impl Read,
    storage: &Path,
    others: Others,
    cancel: &AtomicBool,
    progress: &mut dyn FnMut(u64),
    decide: &mut dyn FnMut(&archive::Failure) -> archive::Decision,
) -> Result<Put> {
    let skipped = storage_skipped();
    let unpacked = archive::unpack(from, storage, &skipped, others, cancel, progress, decide)?;
    Ok(Put { unpacked, root: storage.to_path_buf(), skipped, empty_apps: false })
}

/// Take away what the apps keep in each user's internal storage under
/// `storage`, the folders they keep it in staying: each entry on its own,
/// the deepest first, as erasing takes it, so that nothing mounted there
/// and no folder a key of its own begins in goes.
fn empty_apps_folders(storage: &Path) -> Result<()> {
    for user in fs::read_dir(storage).with_context(|| format!("read {}", storage.display()))? {
        let user = user.with_context(|| format!("read {}", storage.display()))?.path();
        for kind in APPS_KINDS {
            let folder = user.join(APPS_FOLDER).join(kind);
            match fs::symlink_metadata(&folder) {
                Ok(there) if there.is_dir() => {}
                Ok(_) => continue,
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => continue,
                Err(e) => return Err(e).with_context(|| format!("look at {}", folder.display())),
            }
            archive::clear(&folder, &Skipped::new(&[]), &[], &mut |_| {})?;
        }
    }
    Ok(())
}

/// The partition a part of a backup goes back to.
fn target(item: &Item, slot: Slot) -> PathBuf {
    match item.part {
        Part::Efs => partition(&item.name),
        _ => partition(&format!("{}{}", item.name, slot.suffix())),
    }
}

/// Write a part's image to the partition at `device`, then read it back
/// from the storage and see that it holds what was stored: twice the
/// part's bytes, told as they go.
fn write_image(device: &Path, folder: &Path, stored: &Stored, telling: &mut Telling) -> Result<()> {
    let mut reader = Reader::open(folder, stored);
    let mut out = OpenOptions::new().write(true).open(device).with_context(|| format!("open {}", device.display()))?;
    copy(&mut reader, &mut out, stored.size, &AtomicBool::new(false), telling).with_context(|| format!("write {}", device.display()))?;
    reader.check(stored)?;
    out.sync_all().with_context(|| format!("write {}", device.display()))?;
    // What is read back comes from the storage, not the pages just written.
    let rc = unsafe { libc::posix_fadvise(out.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc)).with_context(|| format!("drop the cached pages of {}", device.display()));
    }
    let back = File::open(device).with_context(|| format!("open {}", device.display()))?;
    let read = store::digest(back, stored.size, &mut |n| telling.done(stored.size + n)).with_context(|| format!("read {} back", device.display()))?;
    ensure!(read == stored.sha256, "{} reads back different from the backup", device.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use skyward_crypto::fscrypt::{self, NAME_BYTES};

    /// A folder for a test, in the folder the users' shared storage is in:
    /// on the data partition, and encrypted under no key of its own, as
    /// the data partition's own top is, so a folder in it takes a key the
    /// way the system's and each user's folders do.
    fn scratch(test: &str) -> PathBuf {
        let at = Path::new(SHARED_STORAGE).join(format!("skyward-backup-{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&at);
        fs::create_dir_all(&at).unwrap();
        at
    }

    /// The `n`th key of a test, let into the filesystem `root` is on, as
    /// the kernel names it.
    fn key(root: &Path, n: u8) -> [u8; NAME_BYTES] {
        let raw: Vec<u8> = (0..64u8).map(|b| b.wrapping_mul(7) ^ n.wrapping_mul(31) ^ std::process::id() as u8).collect();
        fscrypt::add_key(root, &raw, false).unwrap()
    }

    /// Make `folder` and encrypt what it comes to hold under the key the
    /// kernel names `key`, as a phone encrypts its files: contents with
    /// AES-256-XTS, names with AES-256-CTS padded to 16 bytes.
    fn encrypted(folder: &Path, key: &[u8; NAME_BYTES]) {
        const SET_POLICY: u32 = 0x800c_6613;
        fs::create_dir_all(folder).unwrap();
        let mut policy = [0u8; 24];
        policy[..4].copy_from_slice(&[2, 1, 4, 2]);
        policy[8..].copy_from_slice(key);
        let dir = File::open(folder).unwrap();
        let set = unsafe { libc::ioctl(dir.as_raw_fd(), SET_POLICY as libc::Ioctl, policy.as_ptr()) };
        assert_eq!(set, 0, "encrypt {}: {}", folder.display(), io::Error::last_os_error());
    }

    /// Take the key the kernel names `key` out of the filesystem `folder`
    /// is on; nothing it was used on is open any more.
    fn remove_key(folder: &Path, key: &[u8; NAME_BYTES]) {
        const REMOVE_KEY: u32 = 0xc040_6618;
        const BY_IDENTIFIER: u32 = 2;
        let mut arg = [0u8; 64];
        arg[..4].copy_from_slice(&BY_IDENTIFIER.to_ne_bytes());
        arg[8..8 + NAME_BYTES].copy_from_slice(key);
        let dir = File::open(folder).unwrap();
        let removed = unsafe { libc::ioctl(dir.as_raw_fd(), REMOVE_KEY as libc::Ioctl, arg.as_mut_ptr()) };
        assert_eq!(removed, 0, "remove the key: {}", io::Error::last_os_error());
        assert_eq!(&arg[40..44], &[0; 4], "no file kept the key in use");
    }

    fn put(path: &Path, holds: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, holds).unwrap();
    }

    /// The folders of a data partition at `data` as the system makes them:
    /// its own under the key `system`, and for each of `users` those a key
    /// of the user's own begins in, in the folders that hold every user's.
    fn partition(data: &Path, system: &[u8; NAME_BYTES], users: &[(u32, [u8; NAME_BYTES])]) {
        for own in ["system", "misc"] {
            encrypted(&data.join(own), system);
        }
        fs::create_dir_all(data.join("unencrypted")).unwrap();
        for (user, key) in users {
            for of_every_user in [USERS, STORAGE] {
                encrypted(&data.join(of_every_user).join(user.to_string()), key);
            }
        }
    }

    fn quiet(_: u64) {}

    fn unasked(f: &archive::Failure) -> archive::Decision {
        panic!("asked about {f:?}")
    }

    #[test]
    fn on_the_phone_a_backup_goes_back_under_the_keys_of_a_data_partition_made_afresh() {
        let root = scratch("afresh");
        let (was, now) = (root.join("was"), root.join("now"));
        let old_keys = [key(&root, 1), key(&root, 2), key(&root, 3)];
        let new_keys = [key(&root, 4), key(&root, 5)];
        // The phone as it was backed up: the owner, and a second user.
        partition(&was, &old_keys[0], &[(0, old_keys[1]), (10, old_keys[2])]);
        put(&was.join("unencrypted/ref"), b"the key it had");
        put(&was.join("system/users/userlist.xml"), b"the users then");
        put(&was.join("system/locksettings.db"), b"the screen lock then");
        put(&was.join("system/packages.list"), b"com.example 10123");
        put(&was.join("misc/vold/user_keys/de/0/encrypted_key"), b"wrapped then");
        for user in ["0", "10"] {
            put(&was.join("system/users").join(format!("{user}.xml")), b"a user then");
            put(&was.join("system/users").join(format!("{user}.xml.reservecopy")), b"a copy of it");
            put(&was.join("system/users").join(user).join("settings_secure.xml"), b"settings then");
            put(&was.join("misc/user").join(user).join("cacerts-added/1.0"), b"a certificate");
            put(&was.join("misc/profiles/cur").join(user).join("com.example/primary.prof"), b"a profile");
            put(&was.join(USERS).join(user).join("com.example/files/alarm"), b"7:00");
            put(&was.join(STORAGE).join(user).join("DCIM/Camera/IMG_0001.jpg"), b"a photo");
            put(&was.join(STORAGE).join(user).join("Android/data/com.example/files/export.txt"), b"exported");
            put(&was.join(STORAGE).join(user).join("Skyward/backups/20261021-200110/data.tar.000"), b"an older backup");
        }
        put(&was.join(STORAGE).join("obb/com.example/main.obb"), b"expansion");
        let never = AtomicBool::new(false);
        let (mut data, mut storage) = (Vec::new(), Vec::new());
        archive::pack(&was, &data_skipped(&[], FORMAT), &mut data, &never, &mut quiet).unwrap();
        archive::pack(&was.join(STORAGE), &storage_skipped(), &mut storage, &never, &mut quiet).unwrap();
        // The backup's keys are gone with the data partition it was made
        // on.
        fs::remove_dir_all(&was).unwrap();
        for old in &old_keys {
            remove_key(&root, old);
        }

        // The phone since a factory reset, started once: the owner alone.
        partition(&now, &new_keys[0], &[(0, new_keys[1])]);
        put(&now.join("unencrypted/ref"), b"the key it has now");
        put(&now.join("system/users/userlist.xml"), b"the users now");
        put(&now.join("system/users/0.xml"), b"a user now");
        put(&now.join("system/locksettings.db"), b"the screen lock now");
        put(&now.join("system/packages.list"), b"com.fresh 10087");
        put(&now.join("misc/vold/user_keys/de/0/encrypted_key"), b"wrapped now");
        put(&now.join(USERS).join("0/com.fresh/files/first"), b"made as it started");
        put(&now.join(STORAGE).join("0/DCIM/Camera/IMG_0002.jpg"), b"a photo since");
        put(&now.join(STORAGE).join("0/Android/data/com.fresh/files/first"), b"made as it started");
        assert_eq!(users(&now).unwrap(), BTreeSet::from([0]));

        let put = restore_data(data.as_slice(), &now, &[], FORMAT, true, &never, &mut quiet, &mut unasked).unwrap();
        put.finish().unwrap();
        let unmade: Vec<PathBuf> = put.unpacked.unmade.iter().map(|u| now.join(u)).collect();
        assert_eq!(unmade, [now.join(STORAGE).join("10"), now.join(USERS).join("10")], "the second user's own folders are not made");
        let read = |rel: &str| fs::read(now.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"));
        assert_eq!(read("system/users/userlist.xml"), b"the users then");
        assert_eq!(read("system/users/0.xml"), b"a user then");
        assert_eq!(read("system/users/0/settings_secure.xml"), b"settings then");
        assert_eq!(read("system/packages.list"), b"com.example 10123");
        assert_eq!(read("misc/profiles/cur/0/com.example/primary.prof"), b"a profile");
        assert_eq!(read("user_de/0/com.example/files/alarm"), b"7:00");
        assert_eq!(read("media/0/Android/data/com.example/files/export.txt"), b"exported");
        assert_eq!(read("media/obb/com.example/main.obb"), b"expansion");
        for kept in [("unencrypted/ref", &b"the key it has now"[..]), ("system/locksettings.db", b"the screen lock now"), ("misc/vold/user_keys/de/0/encrypted_key", b"wrapped now")] {
            assert_eq!(read(kept.0), kept.1, "the phone's own keys and screen lock stay");
        }
        for gone in ["system/users/10.xml", "system/users/10.xml.reservecopy", "system/users/10", "misc/user/10", "misc/profiles/cur/10"] {
            assert!(!now.join(gone).exists(), "{gone}: the system finds no record of a user whose folders it cannot open");
        }
        for swept in ["user_de/0/com.fresh", "media/0/Android/data/com.fresh"] {
            assert!(!now.join(swept).exists(), "{swept}: an app the backup does not hold goes, with its folder in internal storage");
        }
        assert_eq!(read("media/0/DCIM/Camera/IMG_0002.jpg"), b"a photo since", "the user's own files stay");
        assert!(!now.join("media/0/DCIM/Camera/IMG_0001.jpg").exists(), "and are a part of their own");

        let put = restore_storage(storage.as_slice(), &now.join(STORAGE), Others::Kept, &never, &mut quiet, &mut unasked).unwrap();
        put.finish().unwrap();
        let unmade: Vec<PathBuf> = put.unpacked.unmade.iter().map(|u| now.join(STORAGE).join(u)).collect();
        assert_eq!(unmade, [now.join(STORAGE).join("10")]);
        assert_eq!(read("media/0/DCIM/Camera/IMG_0001.jpg"), b"a photo");
        assert_eq!(read("media/0/DCIM/Camera/IMG_0002.jpg"), b"a photo since", "what the backup does not hold stays");
        assert!(!now.join("media/0/Skyward/backups").exists(), "a backup holds none of the backups");
        assert_eq!(read("media/0/Android/data/com.example/files/export.txt"), b"exported");

        fs::remove_dir_all(&now).unwrap();
        for new in &new_keys {
            remove_key(&root, new);
        }
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn on_the_phone_a_backup_in_the_layout_before_holds_nothing_of_internal_storage() {
        let root = scratch("before");
        let (was, same, afresh) = (root.join("was"), root.join("same"), root.join("afresh"));
        for data in [&was, &same, &afresh] {
            put(&data.join("system/packages.list"), b"com.example 10123");
            put(&data.join(USERS).join("0/com.example/files/alarm"), b"7:00");
            put(&data.join(STORAGE).join("0/DCIM/Camera/IMG_0001.jpg"), b"a photo");
            for kind in APPS_KINDS {
                put(&data.join(STORAGE).join("0").join(APPS_FOLDER).join(kind).join("com.example/kept"), b"the app's own");
            }
            put(&data.join(STORAGE).join("0/Android/data/.nomedia"), b"");
        }
        let never = AtomicBool::new(false);
        let mut data = Vec::new();
        archive::pack(&was, &data_skipped(&[], FORMAT_WITHOUT_STORAGE), &mut data, &never, &mut quiet).unwrap();
        fs::write(same.join(USERS).join("0/com.example/files/alarm"), b"8:30").unwrap();

        // The data partition the backup was made on leaves internal
        // storage as it is.
        let put = restore_data(data.as_slice(), &same, &[], FORMAT_WITHOUT_STORAGE, false, &never, &mut quiet, &mut unasked).unwrap();
        put.finish().unwrap();
        assert!(put.unpacked.unmade.is_empty());
        assert_eq!(fs::read(same.join(USERS).join("0/com.example/files/alarm")).unwrap(), b"7:00");
        for kind in APPS_KINDS {
            assert_eq!(fs::read(same.join(STORAGE).join("0/Android").join(kind).join("com.example/kept")).unwrap(), b"the app's own");
        }

        // One made afresh has the apps' folders emptied, the folders that
        // hold them and the user's own files staying.
        let put = restore_data(data.as_slice(), &afresh, &[], FORMAT_WITHOUT_STORAGE, true, &never, &mut quiet, &mut unasked).unwrap();
        assert_eq!(fs::read_dir(afresh.join(STORAGE).join("0/Android/data")).unwrap().count(), 2, "nothing goes before the backup is known to be whole");
        put.finish().unwrap();
        assert!(put.unpacked.unmade.is_empty());
        for kind in APPS_KINDS {
            let folder = afresh.join(STORAGE).join("0/Android").join(kind);
            assert_eq!(fs::read_dir(&folder).unwrap().count(), 0, "{}", folder.display());
        }
        assert_eq!(fs::read(afresh.join(STORAGE).join("0/DCIM/Camera/IMG_0001.jpg")).unwrap(), b"a photo");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn on_the_phone_what_is_kept_for_one_user_alone_is_told_by_where_it_is() {
        for (rel, user) in [
            ("system/users/10.xml", Some(10)),
            ("system/users/10.xml.reservecopy", Some(10)),
            ("system/users/999/settings_secure.xml", Some(999)),
            ("system/users/0", Some(0)),
            ("misc/user/10/cacerts-added/1.0", Some(10)),
            ("misc/profiles/cur/10/com.example/primary.prof", Some(10)),
            ("system/users/userlist.xml", None),
            ("system/users", None),
            ("misc/profiles/ref/com.example/primary.prof", None),
            ("user_de/10/com.example", None),
        ] {
            assert_eq!(user_of(Path::new(rel)), user, "{rel}");
        }
        assert_eq!((release("17"), release("8.1.0"), release("Baklava")), (Some(17), Some(8), None));
    }

    #[test]
    fn a_restore_s_note_reads_as_kept_and_as_a_recovery_before_kept_it() {
        let note = Note {
            folder: "/mnt/microsd/Skyward/backups/19700103-092340".into(),
            parts: vec!["data".into()],
            failed: Some("restore /data/x: No space\nleft".into()),
            partial: false,
            attempts: 2,
            media: None,
            first_media: None,
        };
        let read = Note::read(&note.text());
        assert_eq!(read, Note { failed: Some("restore /data/x: No space left".into()), ..note.clone() });
        let partial = Note { failed: Some("2 entries were left out as the user chose".into()), partial: true, ..note };
        assert!(partial.text().contains("state=partial\n"));
        assert_eq!(Note::read(&partial.text()), partial);
        let before = Note::read("/mnt/microsd/Skyward/backups/19700103-092340\ndata media\n");
        assert_eq!(
            before,
            Note { folder: "/mnt/microsd/Skyward/backups/19700103-092340".into(), parts: vec!["data".into(), "media".into()], failed: None, partial: false, attempts: 1, media: None, first_media: None }
        );
    }

    /// A note keeps how internal storage was restored, in every state, and
    /// how the first attempt restored it; one a recovery before kept, which
    /// did not note it, reads as not known, and is not taken for either.
    #[test]
    fn a_restore_s_note_keeps_how_internal_storage_was_restored() {
        let folder = Path::new("/mnt/microsd/Skyward/backups/20261201-100000");
        let parts = || vec!["data".to_string(), "media".to_string()];
        for media in [Some(MediaMode::Merge), Some(MediaMode::Mirror), None] {
            for (failed, partial) in [(None, false), (Some("restore /data/media/0/x: Permission denied (os error 13)"), false), (Some("2 entries were left out"), true)] {
                let note = Note { failed: failed.map(String::from), partial, ..again(None, folder, parts(), media) };
                assert_eq!(Note::read(&note.text()), note, "{note:?}");
                assert_eq!(note.first_media, media);
            }
        }
        // dev7 mirrored, and noted nothing of it.
        let dev7 = Note::read("/mnt/microsd/Skyward/backups/19700103-092340\ndata media\nstate=failed\nattempts=1\nerror=stopped\n");
        assert_eq!((dev7.media, dev7.first_media), (None, None), "not known");
        // Again, the same parts: the attempts go on, the first's way is kept.
        let first = Note { failed: Some("x".into()), ..again(None, folder, parts(), Some(MediaMode::Mirror)) };
        let switched = again(Some(&first), folder, parts(), Some(MediaMode::Merge));
        assert_eq!((switched.attempts, switched.media, switched.first_media), (2, Some(MediaMode::Merge), Some(MediaMode::Mirror)));
        assert_eq!(Note::read(&switched.text()), switched);
        let after_dev7 = again(Some(&dev7), Path::new("/mnt/microsd/Skyward/backups/19700103-092340"), parts(), Some(MediaMode::Merge));
        assert_eq!((after_dev7.attempts, after_dev7.first_media), (2, None), "the first's way stays not known");
        // A restore without internal storage notes no way of restoring it.
        let data = again(None, folder, vec!["data".into()], None);
        assert!(!data.text().contains("media="), "{}", data.text());
    }
}
