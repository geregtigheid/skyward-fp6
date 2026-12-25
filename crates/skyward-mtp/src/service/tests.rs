//! The session over a computer of the tests' own (dev8.4): what it sends
//! on the bus, packet by packet, and what the phone asks of the thread at
//! a point of it. The computer goes on sending a data phase the phone
//! broke off, as the one of dev8.3 acceptance E did, so a session that
//! takes the rest for commands shows it here.

use super::*;
use crate::codes::{container, event, format};
use crate::dataset::{data_header, short, Writer, HEADER};
use crate::responder::Leases;
use skyward_block::writers::{Remount, Writers};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::Mutex;

thread_local! {
    /// What the session logged, in this test's thread.
    pub(super) static LOG: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn logged() -> Vec<String> {
    LOG.with(|l| l.borrow().clone())
}

const PACKET: usize = 512;
const CHUNK: usize = 1 << 20;
const COMMAND_MAX: usize = 512;
const CARD: u32 = 0x0002_0001;
const STORAGE: u32 = 0x0001_0001;

/// What the computer does on the bus, in order.
enum Out {
    /// One transfer, ending in a short packet.
    Bytes(Vec<u8>),
    /// A packet of nothing, after a transfer that fills its last packet.
    Zlp,
    /// It cancels the transaction under way, sending nothing more of it.
    Cancel,
    /// The cable comes out.
    Disconnect,
    /// It sends nothing for this long.
    Pause(Duration),
}

/// The computer, and what came back to it.
struct Host {
    out: VecDeque<Out>,
    /// How far into all it sends the phone has read.
    read: Arc<AtomicU64>,
    /// What the phone asks of the thread once it has read this far.
    wakes: VecDeque<(u64, Message)>,
    teller: Teller<Message>,
    responses: Vec<(u32, u16)>,
    events: Vec<(u16, u32)>,
}

impl Host {
    fn new(teller: Teller<Message>) -> Host {
        Host { out: VecDeque::new(), read: Arc::default(), wakes: VecDeque::new(), teller, responses: Vec::new(), events: Vec::new() }
    }

    /// Send `bytes` as one transfer.
    fn send(&mut self, bytes: Vec<u8>) -> &mut Host {
        let full = bytes.len().is_multiple_of(PACKET);
        self.out.push_back(Out::Bytes(bytes));
        if full {
            self.out.push_back(Out::Zlp);
        }
        self
    }

    fn command(&mut self, code: u16, transaction: u32, params: &[u32]) -> &mut Host {
        self.send(short(container::COMMAND, code, transaction, params))
    }

    /// A data phase of `payload`, whole.
    fn data(&mut self, code: u16, transaction: u32, payload: &[u8]) -> &mut Host {
        let mut bytes = data_header(code, transaction, payload.len() as u64).to_vec();
        bytes.extend_from_slice(payload);
        self.send(bytes)
    }

    /// The bytes the computer will have sent by the end of what is queued.
    fn queued(&self) -> u64 {
        self.out.iter().map(|o| if let Out::Bytes(b) = o { b.len() as u64 } else { 0 }).sum()
    }

    /// The phone asks `message` of the thread once it has read `at` bytes.
    fn phone_at(&mut self, at: u64, message: Message) -> &mut Host {
        self.wakes.push_back((at, message));
        self
    }

    /// The phone's ask due now, told the thread.
    fn due(&mut self) -> bool {
        let at = self.read.load(Ordering::SeqCst);
        match self.wakes.front() {
            Some((when, _)) if *when <= at => {
                let (_, message) = self.wakes.pop_front().expect("looked at");
                assert!(self.teller.tell(message));
                true
            }
            _ => false,
        }
    }

    /// One read request of `asked` bytes: what the bus brings, up to a
    /// short packet. The phone's asks wake the thread, `stop` saying
    /// whether that ends the transfer: broken off, the request goes, and
    /// the computer goes on sending what is left.
    fn request(&mut self, asked: usize, stop: &mut dyn FnMut() -> bool, idle: &dyn Fn() -> Option<Duration>) -> Result<Vec<u8>, Halt> {
        loop {
            if self.due() {
                if stop() {
                    return Err(Halt::Stopped);
                }
                continue;
            }
            match self.out.front_mut() {
                Some(Out::Bytes(b)) => {
                    let n = asked.min(b.len());
                    let piece: Vec<u8> = b.drain(..n).collect();
                    if b.is_empty() {
                        self.out.pop_front();
                    }
                    self.read.fetch_add(n as u64, Ordering::SeqCst);
                    return Ok(piece);
                }
                Some(Out::Zlp) => {
                    self.out.pop_front();
                    return Ok(Vec::new());
                }
                Some(Out::Cancel) => {
                    self.out.pop_front();
                    return Err(Halt::Cancelled);
                }
                Some(Out::Disconnect) | None => return Err(Halt::Disconnected),
                Some(Out::Pause(d)) => {
                    let d = *d;
                    self.out.pop_front();
                    if let Some(limit) = idle()
                        && d >= limit
                    {
                        return Err(Halt::Aborted(io::Error::new(io::ErrorKind::TimedOut, format!("nothing more of the data came in {} s", limit.as_secs()))));
                    }
                }
            }
        }
    }
}

impl Wire for Host {
    fn command(&mut self, _watch: &[RawFd]) -> Result<Next, Halt> {
        loop {
            if self.due() {
                return Ok(Next::Woken);
            }
            match self.out.front() {
                Some(Out::Cancel) | Some(Out::Pause(_)) => {
                    self.out.pop_front();
                }
                Some(Out::Disconnect) | None => return Err(Halt::Disconnected),
                _ => {
                    let bytes = self.request(COMMAND_MAX, &mut || false, &|| None)?;
                    if !bytes.is_empty() {
                        return Ok(Next::Command(bytes));
                    }
                }
            }
        }
    }

    fn event(&mut self, code: u16, _transaction: u32, param: u32) -> io::Result<()> {
        self.events.push((code, param));
        Ok(())
    }

    /// As the port reads a data phase: the header with what follows it in
    /// the first request, then as much as the header says, or up to a short
    /// packet where it says nothing.
    fn receive(
        &mut self,
        stop: &mut dyn FnMut() -> bool,
        idle: &dyn Fn() -> Option<Duration>,
        unbounded: bool,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(Header, u64, Option<io::Error>), Halt> {
        let first = loop {
            let b = self.request(CHUNK, stop, idle)?;
            if !b.is_empty() {
                break b;
            }
        };
        let Some(header) = Header::read(&first).filter(|h| h.kind == container::DATA) else {
            return Err(Halt::Aborted(io::Error::new(io::ErrorKind::InvalidData, "no data phase")));
        };
        let mut left = (!unbounded && header.length != u32::MAX).then(|| u64::from(header.length) - HEADER as u64);
        let (mut taken, mut failed) = (0u64, None);
        let mut piece = first[HEADER..].to_vec();
        let mut more = match &mut left {
            Some(l) => {
                piece.truncate(*l as usize);
                *l -= piece.len() as u64;
                *l > 0
            }
            None => first.len() == CHUNK,
        };
        loop {
            if failed.is_none() {
                match sink(&piece) {
                    Ok(()) => taken += piece.len() as u64,
                    Err(e) => failed = Some(e),
                }
            }
            if !more {
                break;
            }
            let asked = match left {
                Some(l) => (l as usize).min(CHUNK).next_multiple_of(PACKET).min(CHUNK),
                None => CHUNK,
            };
            piece = self.request(asked, stop, idle)?;
            more = match &mut left {
                Some(l) => {
                    piece.truncate(*l as usize);
                    *l -= piece.len() as u64;
                    *l > 0
                }
                None => piece.len() == asked,
            };
        }
        Ok((header, taken, failed))
    }

    fn send_data(&mut self, _code: u16, _transaction: u32, _payload: &[u8], _stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        Ok(())
    }

    fn send_file(&mut self, _code: u16, _transaction: u32, _file: &File, _offset: u64, _length: u64, _stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        Ok(())
    }

    fn send_response(&mut self, code: u16, transaction: u32, _params: &[u32], _stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        self.responses.push((transaction, code));
        Ok(())
    }
}

/// The card's turns, each with how far the computer had sent as it came,
/// and whether a file of the card was open to be written then.
struct Turns {
    log: Arc<Mutex<Vec<(String, u64)>>>,
    read: Arc<AtomicU64>,
}

fn open_for_writing(top: &Path) -> bool {
    let Ok(top) = fs::canonicalize(top) else { return false };
    fs::read_dir("/proc/self/fd").unwrap().flatten().any(|fd| {
        let Ok(target) = fs::read_link(fd.path()) else { return false };
        let Ok(info) = fs::read_to_string(Path::new("/proc/self/fdinfo").join(fd.file_name())) else { return false };
        let flags = info.lines().find_map(|l| l.strip_prefix("flags:")).map(|f| u32::from_str_radix(f.trim(), 8).unwrap()).unwrap();
        target.starts_with(&top) && flags & (libc::O_WRONLY | libc::O_RDWR) as u32 != 0
    })
}

impl Remount for Turns {
    fn remount(&self, at: &Path, writable: bool) -> anyhow::Result<()> {
        let what = match (writable, open_for_writing(at)) {
            (true, _) => "rw",
            (false, false) => "ro",
            (false, true) => "ro with a file open",
        };
        self.log.lock().unwrap().push((what.into(), self.read.load(Ordering::SeqCst)));
        Ok(())
    }
    fn sync(&self, _: &Path) -> anyhow::Result<()> {
        self.log.lock().unwrap().push(("sync".into(), self.read.load(Ordering::SeqCst)));
        Ok(())
    }
    fn unmount(&self, _: &Path) -> anyhow::Result<()> {
        Ok(())
    }
}

/// A phone with internal storage and a card, the card lent to file
/// transfer, a computer to talk to it, and what the session needs.
struct Bench {
    inner: PathBuf,
    card: PathBuf,
    host: Host,
    r: Responder,
    mail: Mailbox,
    writers: Arc<Writers>,
    turns: Arc<Mutex<Vec<(String, u64)>>>,
    /// Last, to go once what holds the card has let it go.
    _dir: tempfile::TempDir,
}

fn device() -> Device {
    Device { manufacturer: "Maker".into(), model: "Model 1".into(), version: "1.0".into(), serial: "0123456789".into(), name: "Phone".into(), battery: Box::new(|| Some(76)) }
}

fn bench() -> Bench {
    LOG.with(|l| l.borrow_mut().clear());
    let dir = tempfile::Builder::new().prefix("skyward-mtp-session-").tempdir().unwrap();
    let (inner, card) = (dir.path().join("internal"), dir.path().join("card"));
    fs::create_dir_all(&inner).unwrap();
    fs::create_dir_all(&card).unwrap();
    let (teller, told) = worker::telling().unwrap();
    let host = Host::new(teller);
    let turns = Arc::new(Mutex::new(Vec::new()));
    let writers = Writers::new(&card, "card", Box::new(Turns { log: turns.clone(), read: host.read.clone() }), Box::new(|_: &str| {}));
    writers.shown(false);
    let stops = Arc::new(Stops::default());
    let mut r = Responder::new(device(), TimeZone::UTC, stops.clone());
    r.offer(Slot::Internal, Some(Storage { top: inner.clone(), description: "Internal shared storage".into(), writable: true, leases: None })).unwrap();
    r.offer(Slot::Card, Some(card_storage(&card, &writers, true))).unwrap();
    let mail = Mailbox { asked: told, pending: VecDeque::new(), stops };
    Bench { inner, card, host, r, mail, writers, turns, _dir: dir }
}

fn card_storage(card: &Path, writers: &Arc<Writers>, writable: bool) -> Storage {
    Storage { top: card.to_path_buf(), description: "microSD card".into(), writable, leases: Some(Leases(writers.clone())) }
}

/// An object info as the computer sends it with SendObjectInfo.
fn object_info(size: u32, name: &str) -> Vec<u8> {
    let mut w = Writer::new();
    w.u32(0).u16(format::TEXT).u16(0).u32(size).u16(0);
    for _ in 0..7 {
        w.u32(0);
    }
    w.u16(0).u32(0).u32(0).string(name).string("").string("20261203T190000").string("");
    w.into_bytes()
}

/// Bytes of a file, none the same as the next few.
fn contents(n: usize) -> Vec<u8> {
    (0..n).map(|k| (k % 251) as u8).collect()
}

impl Bench {
    /// SendObjectInfo for `name` in storage `id`, and SendObject with
    /// `size` bytes, as transactions `t` and `t + 1`; where the SendObject's
    /// data starts on the bus.
    fn send_file(&mut self, id: u32, t: u32, name: &str, size: usize) -> u64 {
        let announced = u32::try_from(size).unwrap_or(u32::MAX);
        self.host.command(op::SEND_OBJECT_INFO, t, &[id, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, t, &object_info(announced, name));
        self.host.command(op::SEND_OBJECT, t + 1, &[]);
        let at = self.host.queued();
        self.host.data(op::SEND_OBJECT, t + 1, &contents(size));
        at
    }

    fn run(&mut self) -> Ended {
        session(&mut self.host, &mut self.r, &mut self.mail).unwrap()
    }

    fn response(&self, transaction: u32) -> u16 {
        self.host.responses.iter().find(|(t, _)| *t == transaction).map(|(_, c)| *c).unwrap_or_else(|| panic!("no response to {transaction}: {:?}", self.host.responses))
    }

    fn strays(&self) -> Vec<String> {
        logged().into_iter().filter(|l| l.contains("no command")).collect()
    }
}

const MIB: usize = 1 << 20;

#[test]
fn a_storage_taken_back_as_a_file_comes_goes_at_once_and_the_rest_is_never_taken_for_commands() {
    for (read_only, code) in [(true, response::STORE_READ_ONLY), (false, response::STORE_NOT_AVAILABLE)] {
        let mut b = bench();
        b.host.command(op::OPEN_SESSION, 1, &[1]);
        let data_at = b.send_file(CARD, 2, "big.bin", 8 * MIB);
        let end = b.host.queued();
        // A second into it the phone checks a backup on the card (Full →
        // Read), or backs up to it (Full → Away).
        let (done, given) = mpsc::channel();
        let wanted = read_only.then(|| card_storage(&b.card, &b.writers, false));
        b.host.phone_at(data_at + MIB as u64, Message::Offer(Slot::Card, wanted, Some(done)));
        // The session goes on: a command, a file into internal storage, and
        // one to the card.
        b.host.command(op::GET_STORAGE_IDS, 4, &[]);
        b.send_file(STORAGE, 5, "after.txt", 3000);
        b.host.command(op::SEND_OBJECT_INFO, 7, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 7, &object_info(5, "x.txt"));
        assert!(matches!(b.run(), Ended::Disconnected));
        assert_eq!(given.try_recv().unwrap(), Ok(()), "the phone has the card back, let rest");
        let turns = b.turns.lock().unwrap().clone();
        let ro = turns.iter().find(|(t, _)| t.starts_with("ro")).expect("made read-only");
        assert_eq!(ro.0, "ro", "no file of the card open as it was made read-only: {turns:?}");
        assert!(ro.1 < end, "read-only while the data still came ({} of {end}): {turns:?}", ro.1);
        assert!(!b.writers.standing().writable && b.writers.standing().writers.is_empty());
        assert!(!b.card.join("big.bin").exists(), "the file broken off is not left behind");
        assert!(b.strays().is_empty(), "nothing taken for a command: {:?}", b.strays());
        assert_eq!(b.response(3), code, "the SendObject is answered once all of it came");
        assert_eq!(b.response(4), response::OK, "the next command is one");
        assert_eq!((b.response(5), b.response(6)), (response::OK, response::OK));
        assert_eq!(fs::read(b.inner.join("after.txt")).unwrap(), contents(3000), "the next file comes whole");
        let next = if read_only { response::STORE_READ_ONLY } else { response::INVALID_STORAGE_ID };
        assert_eq!(b.response(7), next, "nothing more is written on the card");
        let told = if read_only { event::STORE_INFO_CHANGED } else { event::STORE_REMOVED };
        assert!(b.host.events.contains(&(told, CARD)), "{:?}", b.host.events);
        assert!(logged().iter().any(|l| l.contains("the rest of its data came, and went nowhere")), "{:?}", logged());
    }
}

#[test]
fn a_file_cancelled_or_cut_off_by_the_computer_is_not_left_behind_and_the_session_goes_on() {
    // Cancelled two MiB in: the computer sends nothing more of it.
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(8 * MIB as u32, "big.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let mut part = data_header(op::SEND_OBJECT, 3, 8 * MIB as u64).to_vec();
    part.extend(contents(2 * MIB));
    b.host.send(part);
    b.host.out.push_back(Out::Cancel);
    b.host.command(op::GET_STORAGE_IDS, 4, &[]);
    assert!(matches!(b.run(), Ended::Disconnected));
    assert!(!b.card.join("big.bin").exists());
    assert!(logged().iter().any(|l| l.contains("the computer cancelled 0x100d")));
    assert_eq!(b.response(4), response::OK);
    assert!(b.strays().is_empty());
    // The cable out halfway: the session ends, the card let rest.
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(8 * MIB as u32, "big.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let mut part = data_header(op::SEND_OBJECT, 3, 8 * MIB as u64).to_vec();
    part.extend(contents(MIB));
    b.host.send(part);
    b.host.out.push_back(Out::Disconnect);
    assert!(matches!(b.run(), Ended::Disconnected));
    b.r.disconnected();
    assert!(!b.card.join("big.bin").exists());
    assert!(!b.writers.standing().writable);
}

#[test]
fn a_computer_that_stops_sending_the_rest_is_given_up_in_time_and_one_that_pauses_otherwise_is_not() {
    // Taken back, and then nothing more comes: given up after the limit,
    // and the next command is read as one.
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(8 * MIB as u32, "big.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let data_at = b.host.queued();
    let mut part = data_header(op::SEND_OBJECT, 3, 8 * MIB as u64).to_vec();
    part.extend(contents(3 * MIB));
    b.host.send(part);
    b.host.out.push_back(Out::Pause(DRAIN_IDLE + Duration::from_secs(1)));
    b.host.command(op::GET_STORAGE_IDS, 4, &[]);
    let (done, given) = mpsc::channel();
    b.host.phone_at(data_at + MIB as u64, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, false)), Some(done)));
    assert!(matches!(b.run(), Ended::Disconnected));
    assert_eq!(given.try_recv().unwrap(), Ok(()));
    assert!(logged().iter().any(|l| l.contains("0x100d given up: nothing more of the data came in 20 s")), "{:?}", logged());
    assert_eq!(b.response(4), response::OK);
    assert!(!b.card.join("big.bin").exists());
    // A pause as long in a transfer the phone has not stopped taking is no
    // reason to give it up.
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(4 * MIB as u32, "slow.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let whole = contents(4 * MIB);
    let mut part = data_header(op::SEND_OBJECT, 3, whole.len() as u64).to_vec();
    part.extend_from_slice(&whole[..MIB]);
    b.host.send(part);
    b.host.out.push_back(Out::Pause(DRAIN_IDLE * 3));
    b.host.send(whole[MIB..].to_vec());
    assert!(matches!(b.run(), Ended::Disconnected));
    assert_eq!(b.response(3), response::OK);
    assert_eq!(fs::read(b.card.join("slow.bin")).unwrap(), whole);
}

#[test]
fn a_file_of_4_gib_or_more_taken_back_is_read_to_its_short_packet() {
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(u32::MAX, "huge.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let data_at = b.host.queued();
    // Its header says the largest length; the data runs on to a short
    // packet, a few MiB here for the test.
    let mut bytes = Header { length: u32::MAX, kind: container::DATA, code: op::SEND_OBJECT, transaction: 3 }.bytes().to_vec();
    bytes.extend(contents(6 * MIB + 100));
    b.host.send(bytes);
    b.host.command(op::GET_STORAGE_IDS, 4, &[]);
    let (done, _given) = mpsc::channel();
    b.host.phone_at(data_at + 2 * MIB as u64, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, false)), Some(done)));
    assert!(matches!(b.run(), Ended::Disconnected));
    assert_eq!(b.response(3), response::STORE_READ_ONLY);
    assert_eq!(b.response(4), response::OK);
    assert!(b.strays().is_empty() && !b.card.join("huge.bin").exists());
}

#[test]
fn the_phone_stopping_the_thread_still_breaks_a_transfer_off() {
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    let data_at = b.send_file(CARD, 2, "big.bin", 4 * MIB);
    b.host.phone_at(data_at + MIB as u64, Message::Stop);
    assert!(matches!(b.run(), Ended::Stop));
    assert!(!b.card.join("big.bin").exists());
}

#[test]
fn packets_that_are_no_command_are_told_a_few_and_then_counted() {
    let mut strays = Strays::default();
    let start = Instant::now();
    let mut lines = Vec::new();
    // 98 464 packets of 512 bytes over 47 s, as in dev8.3 acceptance E.
    for k in 0..98_464u64 {
        let now = start + Duration::from_micros(k * 47_000_000 / 98_464);
        lines.extend(strays.came(512, now));
    }
    lines.extend(strays.ended());
    assert!(lines.len() <= 3 + 47 / 5 + 2, "{} lines", lines.len());
    assert_eq!(lines[0], "mtp: 512 bytes came that are no command");
    assert_eq!(lines.last().unwrap(), "mtp: 98464 packets, 50413568 bytes in all, came that were no command");
    assert!(strays.ended().is_none(), "counted afresh");
    // A few alone are told each, and no sum after them.
    let mut few = Strays::default();
    assert!(few.came(20, start).is_some() && few.came(20, start).is_some());
    assert!(few.ended().is_none());
}

// dev8.4 review: the answer to a command whose storage was taken back says
// why as it was taken back, whatever the storage is when the data ends; and
// a dataset whose storage was taken back as it came is not carried out,
// though the storage is offered again before it ends.

#[test]
fn the_answer_says_how_the_storage_was_taken_back_though_it_is_offered_again_before_the_data_ends() {
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    let data_at = b.send_file(CARD, 2, "big.bin", 8 * MIB);
    // A check of a backup on the card ends while the rest still comes.
    let (done, given) = mpsc::channel();
    b.host.phone_at(data_at + MIB as u64, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, false)), Some(done)));
    let (again, given_again) = mpsc::channel();
    b.host.phone_at(data_at + 3 * MIB as u64, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, true)), Some(again)));
    b.host.command(op::GET_STORAGE_IDS, 4, &[]);
    b.send_file(CARD, 5, "after.bin", 3000);
    assert!(matches!(b.run(), Ended::Disconnected));
    assert_eq!((given.try_recv().unwrap(), given_again.try_recv().unwrap()), (Ok(()), Ok(())));
    assert_eq!(b.response(3), response::STORE_READ_ONLY, "taken to be read only: so it is answered");
    assert!(!b.card.join("big.bin").exists());
    assert_eq!(b.response(4), response::OK);
    assert_eq!((b.response(5), b.response(6)), (response::OK, response::OK), "writable again, the next file goes on the card");
    assert_eq!(fs::read(b.card.join("after.bin")).unwrap(), contents(3000));
    assert!(b.strays().is_empty());
}

#[test]
fn a_dataset_whose_storage_was_taken_back_as_it_came_is_not_carried_out_once_it_is_offered_again() {
    for read_only in [true, false] {
        let mut b = bench();
        b.host.command(op::OPEN_SESSION, 1, &[1]);
        b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]);
        let data_at = b.host.queued();
        b.host.data(op::SEND_OBJECT_INFO, 2, &object_info(5, "info.txt"));
        // Taken back as its dataset comes, and offered writable again before
        // the dataset has ended.
        let wanted = read_only.then(|| card_storage(&b.card, &b.writers, false));
        b.host.phone_at(data_at, Message::Offer(Slot::Card, wanted, None));
        b.host.phone_at(data_at, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, true)), None));
        b.host.command(op::GET_STORAGE_IDS, 3, &[]);
        assert!(matches!(b.run(), Ended::Disconnected));
        let code = if read_only { response::STORE_READ_ONLY } else { response::STORE_NOT_AVAILABLE };
        assert_eq!(b.response(2), code, "read only {read_only}: not carried out");
        assert!(!b.card.join("info.txt").exists(), "nothing made");
        assert!(b.turns.lock().unwrap().is_empty(), "the card was never made writable for it");
        assert_eq!(b.response(3), response::OK);
    }
}

/// dev8.4 review: a computer that goes on with the old data phase once the
/// phone has given it up for nothing coming: none of the rest is carried
/// out as a command, few lines are logged, and the next command is one.
#[test]
fn the_rest_of_a_data_phase_given_up_that_comes_after_all_is_carried_out_as_nothing() {
    let mut b = bench();
    b.host.command(op::OPEN_SESSION, 1, &[1]);
    b.host.command(op::SEND_OBJECT_INFO, 2, &[CARD, 0xFFFF_FFFF]).data(op::SEND_OBJECT_INFO, 2, &object_info(8 * MIB as u32, "big.bin"));
    b.host.command(op::SEND_OBJECT, 3, &[]);
    let data_at = b.host.queued();
    let whole = contents(8 * MIB);
    let mut part = data_header(op::SEND_OBJECT, 3, whole.len() as u64).to_vec();
    part.extend_from_slice(&whole[..2 * MIB]);
    b.host.send(part);
    b.host.out.push_back(Out::Pause(DRAIN_IDLE + Duration::from_secs(5)));
    b.host.send(whole[2 * MIB..].to_vec());
    b.host.command(op::GET_STORAGE_IDS, 4, &[]);
    let (done, given) = mpsc::channel();
    b.host.phone_at(data_at + MIB as u64, Message::Offer(Slot::Card, Some(card_storage(&b.card, &b.writers, false)), Some(done)));
    assert!(matches!(b.run(), Ended::Disconnected));
    assert_eq!(given.try_recv().unwrap(), Ok(()));
    assert!(logged().iter().any(|l| l.contains("0x100d given up: nothing more of the data came in 20 s")));
    assert_eq!(b.host.responses.iter().map(|(t, _)| *t).collect::<Vec<_>>(), [1, 2, 4], "the rest is answered as nothing: no command of it");
    assert_eq!(b.response(4), response::OK, "the next command is one");
    let strays = b.strays();
    assert!(strays.len() <= Strays::EACH as usize + 1, "a few lines and a sum: {strays:?}");
    assert!(strays.last().unwrap().contains("12288 packets, 6291456 bytes in all"), "{strays:?}");
    assert!(!b.card.join("big.bin").exists());
}
