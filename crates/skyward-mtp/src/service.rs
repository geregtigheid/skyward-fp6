//! Serving MTP on a thread of its own: the function's endpoints, the
//! responder answering the computer over the storages offered, and what the
//! phone asks of the thread meanwhile.

use crate::codes::{op, response};
use crate::dataset::{Command, Header};
use crate::responder::{Device, Event, Incoming, Outgoing, Received, Reply, Responder, Slot, Stops, Storage, DATASET_MAX};
use crate::usb::{Halt, Next, Port};
use std::cell::{Cell, RefCell};
use std::fs::File;
use std::os::fd::RawFd;
use std::time::Instant;
use anyhow::{anyhow, ensure, Context, Result};
use jiff::tz::TimeZone;
use skyward_sys::kmsg;
use skyward_sys::worker::{self, Teller, Told};
use std::collections::VecDeque;
use std::io;
use std::os::unix::fs::FileExt;
use std::sync::atomic::{AtomicBool, Ordering};

use std::sync::mpsc::{self, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// What init waits for, beside adbd's own, before it binds the function:
/// its descriptors are written.
const READY: &str = "sys.usb.ffs.mtp.ready";

/// Whether this process serves the function. The function's descriptors
/// go with the process, and with them the port drops; adbd then makes
/// itself ready again, and init would bind the function nothing serves
/// were it still marked ready, which it is when the process stops on a
/// panic, without the thread's own end. A panic takes the mark back first.
static SERVING: AtomicBool = AtomicBool::new(false);

/// Have a panic take back the function's readiness while it is served,
/// before whatever a panic did before.
fn unready_on_panic() {
    static HOOKED: std::sync::Once = std::sync::Once::new();
    HOOKED.call_once(|| {
        let before = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if SERVING.swap(false, Ordering::SeqCst) {
                let _ = skyward_sys::set_prop(READY, "0");
            }
            before(info);
        }));
    });
}

/// The storage was given back, or made read-only, as asked; but what the
/// computer's session wrote in it could not be let rest: not all gone out
/// to it, or it left writable (dev8.2). Told apart from the thread not
/// giving the storage back at all.
#[derive(Debug)]
pub struct Unrested(pub String);

impl std::fmt::Display for Unrested {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "file transfer let go of the storage, but what it wrote could not be let rest: {}", self.0)
    }
}

impl std::error::Error for Unrested {}

/// Put `line` in the kernel log; in the tests, in their own record.
#[cfg(not(test))]
fn log(line: &str) -> Result<()> {
    kmsg(line)
}

#[cfg(test)]
fn log(line: &str) -> Result<()> {
    tests::LOG.with(|l| l.borrow_mut().push(line.to_string()));
    Ok(())
}

/// How long nothing more may come of a data phase whose storage the phone
/// took back, the rest going nowhere, before it is given up (dev8.4).
const DRAIN_IDLE: Duration = Duration::from_secs(20);

/// How long the phone waits for the thread to give a storage back.
const GIVE_BACK: Duration = Duration::from_secs(10);

/// How long init may take to hand the port to adb alone.
const PORT_SWITCH: Duration = Duration::from_secs(5);

enum Message {
    /// Offer this storage in the slot, or none there; the sender, where
    /// there is one, hears once nothing is under way in the storage offered
    /// there before.
    Offer(Slot, Option<Storage>, Option<Sender<Result<(), String>>>),
    Zone(TimeZone),
    Stop,
}

/// What the phone has asked of the thread, kept until it can be done.
struct Mailbox {
    /// Readable while messages wait.
    asked: Told<Message>,
    pending: VecDeque<Message>,
    /// Set while a storage is wanted back, which ends long work on files
    /// in it.
    stops: Arc<Stops>,
}

impl Mailbox {
    /// Take in what came.
    fn collect(&mut self) {
        self.pending.extend(self.asked.take());
    }

    /// How the phone first asks for one of the storages `slots` among what
    /// came: to be read only, or taken away, or offered anew (dev8.4
    /// review).
    fn taking(&self, slots: &[Slot]) -> Taken {
        self.pending
            .iter()
            .find_map(|m| match m {
                Message::Offer(slot, storage, _) if slots.contains(slot) => Some(match storage {
                    Some(s) if !s.writable => Taken::ReadOnly,
                    _ => Taken::Away,
                }),
                _ => None,
            })
            .unwrap_or(Taken::Away)
    }

    /// Whether the phone asked the thread to stop (dev8.4).
    fn stopping(&self) -> bool {
        self.pending.iter().any(|m| matches!(m, Message::Stop))
    }

    /// Whether what came ends a transfer under way in the storages
    /// `slots`: one of them changes, or the service stops. A transfer in
    /// the other storage goes on.
    fn urgent(&self, slots: &[Slot]) -> bool {
        let changed = self.pending.iter().filter_map(|m| match m {
            Message::Offer(slot, ..) => Some(*slot),
            _ => None,
        });
        let stopping = self.pending.iter().any(|m| matches!(m, Message::Stop));
        crate::responder::breaks_off(changed, stopping, slots)
    }
}

/// MTP served on a thread of its own.
pub struct Service {
    /// What the phone asks of the thread, each of which wakes it.
    messages: Teller<Message>,
    stops: Arc<Stops>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Service {
    /// Set the MTP function up and serve it: init can bind it from now on,
    /// and the computer finds no storage until one is offered.
    pub fn start(device: Device, zone: TimeZone) -> Result<Service> {
        let (messages, asked) = worker::telling().context("make the MTP thread's wake pipe")?;
        let port = Port::open(asked.fd())?;
        let stops = Arc::new(Stops::default());
        let responder = Responder::new(device, zone, stops.clone());
        let mail = Mailbox { asked, pending: VecDeque::new(), stops: stops.clone() };
        unready_on_panic();
        SERVING.store(true, Ordering::SeqCst);
        skyward_sys::set_prop(READY, "1")?;
        let thread = thread::Builder::new()
            .name("mtp".into())
            .spawn(move || {
                let mut port = port;
                let served = serve(&mut port, responder, mail);
                if let Err(e) = &served {
                    let _ = kmsg(&format!("mtp: file transfer stops: {e:#}"));
                    // The port loses the function with its descriptors, and
                    // with it adb, unless it offers adb alone first.
                    skyward_sys::usb::set_mtp(false);
                    if skyward_sys::prop("sys.usb.state").as_deref() == Some("mtp,adb")
                        && let Err(e) = skyward_sys::usb::switch("adb", PORT_SWITCH)
                    {
                        let _ = kmsg(&format!("mtp: the port kept file transfer: {e:#}"));
                    }
                }
                drop(port);
                served
            })
            .context("start the MTP thread")?;
        Ok(Service { messages, stops, thread: Some(thread) })
    }

    /// Whether the thread still serves; one that failed says why once
    /// stopped.
    pub fn running(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }

    fn send(&self, message: Message) -> Result<()> {
        ensure!(self.messages.tell(message), "the MTP thread has ended");
        Ok(())
    }

    /// Offer `storage` in `slot`, or take back what is offered there.
    /// Offered, it is the computer's once the thread takes it, which this
    /// does not wait for. Taken back, once this returns nothing the computer
    /// had under way in it goes on, and no file of it is open: a transfer in
    /// it is broken off and long work on files in it stops; work in the
    /// other storage goes on, and is waited for to end.
    pub fn offer(&self, slot: Slot, storage: Option<Storage>) -> Result<()> {
        if storage.is_some() {
            return self.send(Message::Offer(slot, storage, None));
        }
        self.give_back(slot, None)
    }

    /// Have the storage offered in `slot` taken only to be read, as
    /// `storage` says: once this returns, what the computer was writing or
    /// moving in it is broken off, its files of it closed, its lease on it
    /// given up, and it refuses to write there; reading goes on as it asks.
    pub fn read_only(&self, slot: Slot, storage: Storage) -> Result<()> {
        self.give_back(slot, Some(Storage { writable: false, ..storage }))
    }

    fn give_back(&self, slot: Slot, storage: Option<Storage>) -> Result<()> {
        let (done, given) = mpsc::channel();
        self.stops.want(slot);
        self.send(Message::Offer(slot, storage, Some(done)))?;
        // Given back, the computer's writing may still have failed to be
        // let rest: what it wrote not all gone out, or the storage left
        // writable; the work that wanted the storage hears it (dev8.2).
        match given.recv_timeout(GIVE_BACK) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(why)) => Err(Unrested(why).into()),
            Err(_) => Err(anyhow!("the MTP thread has not let go of the storage")),
        }
    }

    /// Take back what is offered in `slot` without waiting, as for a card
    /// taken out of the slot: work in it stops as it next touches it.
    pub fn drop_now(&self, slot: Slot) -> Result<()> {
        self.stops.want(slot);
        self.send(Message::Offer(slot, None, None))
    }

    /// The zone the times of files are told in.
    pub fn set_zone(&self, zone: TimeZone) -> Result<()> {
        self.send(Message::Zone(zone))
    }

    /// Stop serving. The function's descriptors go with the thread, so the
    /// port must offer the function no longer before.
    pub fn stop(mut self) -> Result<()> {
        self.end()
    }

    fn end(&mut self) -> Result<()> {
        let Some(thread) = self.thread.take() else { return Ok(()) };
        // Work on files in either storage stops for the thread to end.
        for slot in Slot::ALL {
            self.stops.want(slot);
        }
        // A thread that has ended already says why when joined.
        let _ = self.send(Message::Stop);
        let served = thread.join().expect("the MTP thread does not panic");
        skyward_sys::set_prop(READY, "0")?;
        SERVING.store(false, Ordering::SeqCst);
        served
    }
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Err(e) = self.end() {
            let _ = kmsg(&format!("mtp: {e:#}"));
        }
    }
}

/// What the session needs of the function's endpoints: the port, or in
/// the tests a computer of their own (dev8.4).
pub(crate) trait Wire {
    fn command(&mut self, watch: &[RawFd]) -> Result<Next, Halt>;
    fn event(&mut self, code: u16, transaction: u32, param: u32) -> io::Result<()>;
    fn receive(
        &mut self,
        stop: &mut dyn FnMut() -> bool,
        idle: &dyn Fn() -> Option<Duration>,
        unbounded: bool,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(Header, u64, Option<io::Error>), Halt>;
    fn send_data(&mut self, code: u16, transaction: u32, payload: &[u8], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt>;
    #[allow(clippy::too_many_arguments)]
    fn send_file(&mut self, code: u16, transaction: u32, file: &File, offset: u64, length: u64, stop: &mut dyn FnMut() -> bool) -> Result<(), Halt>;
    fn send_response(&mut self, code: u16, transaction: u32, params: &[u32], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt>;
}

impl Wire for Port {
    fn command(&mut self, watch: &[RawFd]) -> Result<Next, Halt> {
        Port::command(self, watch)
    }
    fn event(&mut self, code: u16, transaction: u32, param: u32) -> io::Result<()> {
        Port::event(self, code, transaction, param)
    }
    fn receive(
        &mut self,
        stop: &mut dyn FnMut() -> bool,
        idle: &dyn Fn() -> Option<Duration>,
        unbounded: bool,
        sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
    ) -> Result<(Header, u64, Option<io::Error>), Halt> {
        Port::receive(self, stop, idle, unbounded, sink)
    }
    fn send_data(&mut self, code: u16, transaction: u32, payload: &[u8], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        Port::send_data(self, code, transaction, payload, stop)
    }
    fn send_file(&mut self, code: u16, transaction: u32, file: &File, offset: u64, length: u64, stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        Port::send_file(self, code, transaction, file, offset, length, stop)
    }
    fn send_response(&mut self, code: u16, transaction: u32, params: &[u32], stop: &mut dyn FnMut() -> bool) -> Result<(), Halt> {
        Port::send_response(self, code, transaction, params, stop)
    }
}

/// Packets that came where a command was read and were none, as the log
/// is told of them: the first few each, then how many at most every few
/// seconds, and how many in all once a command comes again or the session
/// ends (dev8.4: the rest of a file the phone had stopped taking came as
/// 98 464 such packets in 47 s, a line each).
#[derive(Default)]
struct Strays {
    count: u64,
    bytes: u64,
    since: u64,
    told_at: Option<Instant>,
}

impl Strays {
    /// How many are told each, one line a packet.
    const EACH: u64 = 3;
    /// How often a line says how many came since.
    const EVERY: Duration = Duration::from_secs(5);

    /// `n` bytes came that are no command: the line to log, if any.
    fn came(&mut self, n: usize, now: Instant) -> Option<String> {
        self.count += 1;
        self.bytes += n as u64;
        self.since += 1;
        if self.count <= Self::EACH {
            // The count is told from a while after the last line told each.
            self.since = 0;
            self.told_at = Some(now);
            return Some(format!("mtp: {n} bytes came that are no command"));
        }
        if self.told_at.is_some_and(|at| now.duration_since(at) < Self::EVERY) {
            return None;
        }
        self.told_at = Some(now);
        let since = std::mem::take(&mut self.since);
        Some(format!("mtp: {since} more packets came that are no command; {} packets, {} bytes so far", self.count, self.bytes))
    }

    /// A command came, or the session ended: how many came in all, where
    /// more came than were told each, and the count starts again.
    fn ended(&mut self) -> Option<String> {
        let all = std::mem::take(self);
        (all.count > Self::EACH).then(|| format!("mtp: {} packets, {} bytes in all, came that were no command", all.count, all.bytes))
    }
}

/// How a session with the computer ended.
enum Ended {
    Disconnected,
    /// The phone asked the thread to stop.
    Stop,
}

/// The thread: wait for the computer, answer it while it stays, and do what
/// the phone asks in between, until it asks the thread to stop.
fn serve(port: &mut Port, mut r: Responder, mut mail: Mailbox) -> Result<()> {
    loop {
        if !port.enabled() && !port.wait_enabled()? {
            mail.collect();
            if attend(port, &mut r, &mut mail, 0)? {
                return Ok(());
            }
            continue;
        }
        kmsg("mtp: the computer configured the function")?;
        let ended = session(port, &mut r, &mut mail);
        r.disconnected();
        for why in r.take_unrested() {
            kmsg(&format!("mtp: the computer let the function go; what its session wrote could not be let rest: {why}"))?;
        }
        log_notes(&mut r)?;
        port.disconnected().context("give up what was under way")?;
        match ended? {
            Ended::Stop => return Ok(()),
            Ended::Disconnected => kmsg("mtp: the computer let the function go")?,
        }
    }
}

/// Log what went wrong that no answer said (dev8.3).
fn log_notes(r: &mut Responder) -> Result<()> {
    for note in r.take_notes() {
        log(&format!("mtp: {note}"))?;
    }
    Ok(())
}

/// Do what the phone asked of the storages, in the order it asked, up to
/// its asking the thread to stop, which stays to be done: what the computer
/// is to be told of it, the transaction `transaction`'s (dev8.4: apart from
/// [`attend`], to be done while a data phase still comes in).
fn attend_offers(r: &mut Responder, mail: &mut Mailbox) -> Result<Vec<Event>> {
    let mut told = Vec::new();
    while let Some(message) = mail.pending.front() {
        if matches!(message, Message::Stop) {
            return Ok(told);
        }
        match mail.pending.pop_front().expect("looked at above") {
            Message::Offer(slot, storage, done) => {
                let what = match &storage {
                    Some(s) if s.writable => "offers",
                    Some(_) => "offers to be read only",
                    None => "takes back",
                };
                told.extend(r.offer(slot, storage).context("offer the storage")?);
                mail.stops.given(slot);
                log(&format!("mtp: file transfer {what} storage {:#010x}; offered now: {:?}", slot.id(), r.slots().iter().map(|s| format!("{:#010x}", s.id())).collect::<Vec<_>>()))?;
                log_notes(r)?;
                let unrested = r.take_unrested();
                for why in &unrested {
                    log(&format!("mtp: what file transfer wrote in storage {:#010x} could not be let rest: {why}", slot.id()))?;
                }
                // The phone may have given up waiting.
                if let Some(done) = done {
                    let _ = done.send(if unrested.is_empty() { Ok(()) } else { Err(unrested.join("; ")) });
                }
            }
            Message::Zone(zone) => r.set_zone(zone),
            Message::Stop => unreachable!("a stop stays to be done"),
        }
    }
    mail.stops.settled();
    Ok(told)
}

/// Do what the phone asked; whether it asked the thread to stop.
fn attend<W: Wire>(port: &mut W, r: &mut Responder, mail: &mut Mailbox, transaction: u32) -> Result<bool> {
    for e in attend_offers(r, mail)? {
        port.event(e.code, transaction, e.param)?;
    }
    if matches!(mail.pending.front(), Some(Message::Stop)) {
        mail.pending.pop_front();
        return Ok(true);
    }
    Ok(false)
}

/// Answer the computer's commands until it lets the function go or the
/// phone stops the thread. Changes other programs make to the folders the
/// computer has read are told as they come.
fn session<W: Wire>(port: &mut W, r: &mut Responder, mail: &mut Mailbox) -> Result<Ended> {
    let mut transaction = 0;
    let mut strays = Strays::default();
    let ended = loop {
        let bytes = match port.command(&r.fds()) {
            Ok(Next::Command(bytes)) => bytes,
            Ok(Next::Changed) => {
                for e in r.changes() {
                    port.event(e.code, transaction, e.param)?;
                }
                continue;
            }
            Ok(Next::Woken) => {
                mail.collect();
                if attend(port, r, mail, transaction)? {
                    break Ended::Stop;
                }
                continue;
            }
            Err(Halt::Disconnected) => break Ended::Disconnected,
            // A read the bus broke off is started again.
            Err(Halt::Aborted(e)) => {
                log(&format!("mtp: reading a command broke off: {e}"))?;
                continue;
            }
            Err(Halt::Failed(e)) => return Err(e).context("read a command"),
            Err(halt @ (Halt::Cancelled | Halt::Stopped)) => unreachable!("waiting for a command is no transaction to end: {halt:?}"),
        };
        let Some(cmd) = Command::read(&bytes) else {
            if let Some(line) = strays.came(bytes.len(), Instant::now()) {
                log(&line)?;
            }
            continue;
        };
        if let Some(line) = strays.ended() {
            log(&line)?;
        }
        transaction = cmd.transaction;
        match answer(port, r, mail, &cmd) {
            Ok(()) => {}
            Err(Halt::Cancelled) => log(&format!("mtp: the computer cancelled {:#06x}", cmd.code))?,
            Err(Halt::Stopped) => log(&format!("mtp: {:#06x} stopped for the storage", cmd.code))?,
            Err(Halt::Aborted(e)) => log(&format!("mtp: {:#06x} given up: {e}", cmd.code))?,
            Err(Halt::Disconnected) => break Ended::Disconnected,
            Err(Halt::Failed(e)) => return Err(e).with_context(|| format!("answer {:#06x}", cmd.code)),
        }
        // What the command ended that its answer did not say: a file the
        // computer announced and then sent nothing for (dev8.3).
        for e in r.take_events() {
            port.event(e.code, transaction, e.param)?;
        }
        log_notes(r)?;
        mail.collect();
        if attend(port, r, mail, transaction)? {
            break Ended::Stop;
        }
    };
    if let Some(line) = strays.ended() {
        log(&line)?;
    }
    Ok(ended)
}

/// How the phone took back a storage a command touched as its data came,
/// as it was asked at that moment (dev8.4 review): the answer says so,
/// whatever the storage is by the time the data has come.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Taken {
    /// To be read only: Full → Read.
    ReadOnly,
    /// Taken away, or offered anew: Full → Away.
    Away,
}

/// Read the data phase of `cmd` into `sink`, to its end (dev8.4). A storage
/// the command touches wanted back meanwhile goes at once, while the data
/// still comes: what the command writes there is let go of first, by
/// `give_up`, and then what the phone asked of the storages is done, what
/// the computer is to be told of it kept in `told`. The data phase is read
/// on to its end all the same, what comes of it going nowhere, for none of
/// it to be taken for a command, as the rest of a 600 MiB file was in
/// dev8.3 (acceptance E). Once let go of, nothing more coming for
/// [`DRAIN_IDLE`] gives the phase up. The phone stopping the thread breaks
/// it off, as before. How the storage was taken back, where it was, as
/// asked at that moment (dev8.4 review), besides.
#[allow(clippy::too_many_arguments)]
fn take_data<W: Wire>(
    port: &mut W,
    r: &mut Responder,
    mail: &mut Mailbox,
    cmd: &Command,
    slots: &[Slot],
    unbounded: bool,
    told: &mut Vec<Event>,
    give_up: &mut dyn FnMut(&mut Responder),
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> (Came, Option<Taken>) {
    let dropped: Cell<Option<Taken>> = Cell::new(None);
    let mut failed: Option<anyhow::Error> = None;
    let came = {
        let mut stop = || {
            mail.collect();
            if mail.stopping() {
                return true;
            }
            if dropped.get().is_none() {
                if !mail.urgent(slots) {
                    return false;
                }
                dropped.set(Some(mail.taking(slots)));
                give_up(r);
                let _ = log(&format!("mtp: {:#06x}: its storage is wanted back; it is let go of now, and what comes of it from here on goes nowhere", cmd.code));
            }
            match attend_offers(r, mail) {
                Ok(t) => {
                    told.extend(t);
                    false
                }
                Err(e) => {
                    failed = Some(e);
                    true
                }
            }
        };
        let idle = || dropped.get().map(|_| DRAIN_IDLE);
        port.receive(&mut stop, &idle, unbounded, sink)
    };
    let dropped = dropped.get();
    if dropped.is_some() && came.is_ok() {
        let _ = log(&format!("mtp: {:#06x}: the rest of its data came, and went nowhere", cmd.code));
    }
    match failed {
        Some(e) => (Err(Halt::Failed(io::Error::other(format!("{e:#}")))), dropped),
        None => (came, dropped),
    }
}

/// How a data phase came: its header, the bytes the sink took and why it
/// stopped taking them; or why the phase did not end.
type Came = Result<(Header, u64, Option<io::Error>), Halt>;

/// The answer to `cmd`, whose storage the phone took back as its data came
/// (dev8.4): to be read only, or taken away, as it was asked then (dev8.4
/// review: not as the storage stands once the data has come, which a check
/// ended meanwhile may have made writable again); what came was not kept,
/// nor what the command asks carried out.
fn given_up(cmd: &Command, taken: Taken) -> Reply {
    let code = match taken {
        Taken::ReadOnly => response::STORE_READ_ONLY,
        Taken::Away => response::STORE_NOT_AVAILABLE,
    };
    let reply = Reply::failed(code, "the phone took the storage back as the data came: what came was not kept, and the rest went nowhere");
    if cmd.code == op::SEND_PARTIAL_OBJECT { reply.params(&[0]) } else { reply }
}

/// One transaction: the data that comes with the command, the answer and
/// its data, and the response.
fn answer<W: Wire>(port: &mut W, r: &mut Responder, mail: &mut Mailbox, cmd: &Command) -> Result<(), Halt> {
    let slots = r.touches(cmd);
    // What the computer is told of storages the phone took back while
    // data came, once the data phase has ended.
    let mut told = Vec::new();
    let reply = match r.incoming(cmd) {
        Incoming::None => r.answer(cmd, None),
        Incoming::Dataset => {
            let mut data = Vec::new();
            let (came, taken) = take_data(port, r, mail, cmd, &slots, false, &mut told, &mut |_| {}, &mut |piece| {
                if data.len() + piece.len() > DATASET_MAX {
                    return Err(io::Error::new(io::ErrorKind::InvalidData, "the dataset is longer than any the phone takes"));
                }
                data.extend_from_slice(piece);
                Ok(())
            });
            tell(port, cmd, &mut told)?;
            let failed = came?.2;
            match (taken, failed) {
                // Its storage taken back as it came, the command is not
                // carried out, though the storage is offered again by now
                // (dev8.4 review).
                (Some(taken), _) => given_up(cmd, taken),
                (None, Some(e)) => Reply::failed(response::INVALID_DATASET, e),
                (None, None) => r.answer(cmd, Some(&data)),
            }
        }
        Incoming::File { file, offset, unbounded } => {
            let file = RefCell::new(Some(file));
            let mut at = offset;
            // Let go of before the storage goes: closed, and the file a
            // SendObject was filling taken away, as for a transfer broken
            // off (dev8.3 order kept).
            let mut give_up = |r: &mut Responder| {
                drop(file.borrow_mut().take());
                r.received(cmd, Received::Stopped);
            };
            let (came, dropped) = take_data(port, r, mail, cmd, &slots, unbounded, &mut told, &mut give_up, &mut |piece| {
                if let Some(f) = file.borrow().as_ref() {
                    f.write_all_at(piece, at)?;
                }
                at += piece.len() as u64;
                Ok(())
            });
            drop(file.into_inner());
            tell(port, cmd, &mut told)?;
            let outcome = match (came, dropped) {
                (Ok(_), Some(taken)) => {
                    let reply = given_up(cmd, taken);
                    return respond(port, mail, cmd, &slots, reply);
                }
                (Ok((_, n, None)), None) => Received::Done(n),
                (Ok((_, _, Some(e))), None) => Received::Failed(e),
                (Err(halt), dropped) => {
                    if dropped.is_none() {
                        r.received(cmd, Received::Stopped);
                    }
                    return Err(halt);
                }
            };
            match r.received(cmd, outcome) {
                Some(reply) => reply,
                None => return Ok(()),
            }
        }
        Incoming::Refused(reply) => {
            let (came, _) = take_data(port, r, mail, cmd, &slots, false, &mut told, &mut |_| {}, &mut |_| Ok(()));
            tell(port, cmd, &mut told)?;
            came?;
            reply
        }
    };
    respond(port, mail, cmd, &slots, reply)
}

/// Tell the computer what it is to be told of storages the phone took back
/// while a data phase came (dev8.4).
fn tell<W: Wire>(port: &mut W, cmd: &Command, told: &mut Vec<Event>) -> Result<(), Halt> {
    for e in told.drain(..) {
        port.event(e.code, cmd.transaction, e.param)?;
    }
    Ok(())
}

/// Log the answer to `cmd` and send it, with its data.
fn respond<W: Wire>(port: &mut W, mail: &mut Mailbox, cmd: &Command, slots: &[Slot], reply: Reply) -> Result<(), Halt> {
    let mut stop = || {
        mail.collect();
        mail.urgent(slots)
    };
    if let Some(why) = &reply.why {
        log(&format!("mtp: {:#06x} answered {:#06x}: {why}", cmd.code, reply.code)).map_err(|e| Halt::Failed(io::Error::other(e)))?;
    }
    if cmd.code == op::OPEN_SESSION && reply.code == response::OK {
        log("mtp: the computer opened a session").map_err(|e| Halt::Failed(io::Error::other(e)))?;
    }
    // A computer's eject ends the session: its writing has let go of the
    // card by now, written out and read-only again where nobody else writes.
    if cmd.code == op::CLOSE_SESSION && reply.code == response::OK {
        log("mtp: the computer closed the session").map_err(|e| Halt::Failed(io::Error::other(e)))?;
    }
    match reply.data {
        Some(Outgoing::Dataset(bytes)) => port.send_data(cmd.code, cmd.transaction, &bytes, &mut stop)?,
        Some(Outgoing::File { file, offset, length }) => port.send_file(cmd.code, cmd.transaction, &file, offset, length, &mut stop)?,
        None => {}
    }
    port.send_response(reply.code, cmd.transaction, &reply.params, &mut stop)
}

#[cfg(test)]
mod tests;
