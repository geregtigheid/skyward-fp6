//! Going from page to page: one opened over another, gone back from, and
//! what each asks of the runtime as it opens.

use super::*;

/// What going back is told while work that can be stopped goes on.
const WAIT_OR_STOP: Text = texts::toast::back::WAIT_OR_STOP;

impl App {
    /// Open `screen` over the page shown, sliding in over it.
    pub(super) fn open(&mut self, screen: Screen) {
        self.leave(false);
        self.push(screen);
    }

    /// Open `screen` over the pages open. A page is open once at most: one
    /// open already, further down, is gone back to, the pages over it
    /// leaving as going back leaves them, and shows what it is opened with
    /// now (dev8.3: a restore begun again from its end left a page of the
    /// backup under the next, whose backup the first went back from took
    /// with it, and going back on came to it with none to show; dev8.2
    /// acceptance, G). Pages over it with work under way stay, the page
    /// opening over them, and why is noted.
    pub(super) fn push(&mut self, screen: Screen) {
        if let Some(k) = self.stack.iter().position(|(s, ..)| *s == screen) {
            let over: Vec<Screen> = self.stack[k + 1..].iter().map(|(s, ..)| *s).collect();
            match over.iter().copied().find(|&s| self.busy(s)) {
                Some(busy) => self.notes.push(format!("the {screen:?} page opens again over {busy:?}, whose work goes on; the one open further down stays")),
                None => {
                    for s in over.into_iter().rev() {
                        self.forget(s);
                    }
                    self.stack.truncate(k);
                }
            }
        }
        self.stack.push((screen, 0.0, Focus::Unset));
        self.settle_page();
        self.refresh();
    }

    /// What `screen` shows that the state no longer holds, where it shows
    /// something only the state holds: such a page is never drawn
    /// (dev8.3). Every page whose drawing takes something of the state as
    /// given is here.
    pub(super) fn lacks(&self, screen: Screen) -> Option<&'static str> {
        let s = &self.state;
        match screen {
            Screen::RestoreBackup if s.restore.is_none() => Some("a backup to show"),
            Screen::BackupJob if s.backup_job.is_none() => Some("a backup, restore or check to show"),
            Screen::PartWork if s.part_work.is_none() => Some("work on a partition to show"),
            Screen::Filesystem if self.fs_row().is_none() => Some("a partition read to show"),
            Screen::FileInfo | Screen::Permissions if s.file.is_none() => Some("an entry to show"),
            Screen::Clash if s.clash.is_none() => Some("a clash to show"),
            Screen::FileJob if s.job.is_none() => Some("work on files to show"),
            Screen::Editor if s.editor.is_none() => Some("a file to edit"),
            Screen::Wlan if s.wlan.is_none() => Some("a WLAN brought up"),
            Screen::WlanPassword if s.joining.is_none() => Some("a network to join"),
            Screen::WlanAdd if s.adding.is_none() => Some("a network to add"),
            Screen::WlanNetwork if s.details.is_none() => Some("a network to show"),
            _ => None,
        }
    }

    /// Whether `screen` stands for work under way, or for changes not
    /// saved, which only going back to it and from it may end: such a page
    /// is never left out unseen.
    fn busy(&self, screen: Screen) -> bool {
        let s = &self.state;
        match screen {
            Screen::BackupJob => s.backup_job.as_ref().is_some_and(|j| j.outcome.is_none()),
            Screen::FileJob => s.job.as_ref().is_some_and(|j| j.outcome.is_none()),
            Screen::Relabel => s.relabel.as_ref().is_some_and(|j| j.outcome.is_none()),
            Screen::PartWork => s.part_work.as_ref().is_some_and(|w| w.outcome.is_none()),
            Screen::Systems => s.systems_work.is_some(),
            Screen::SkywardUpdate => s.skyward_job.as_ref().is_some_and(|j| j.outcome.is_none()),
            Screen::Editor => s.editor.as_ref().is_some_and(|e| e.changed),
            Screen::Installing => !matches!(s.install, Install::Idle),
            _ => false,
        }
    }

    /// Put down what `screen` held as it is left out of the pages open,
    /// as going back from it puts it down.
    fn forget(&mut self, screen: Screen) {
        let s = &mut self.state;
        match screen {
            Screen::Mount => s.mount_failure = None,
            Screen::Slot => s.next_slot = None,
            Screen::Systems => {
                s.system_pick = None;
                s.asking_delete = false;
            }
            Screen::Files => s.clip = None,
            Screen::FileInfo => {
                s.file = None;
                s.asking_delete = false;
            }
            Screen::Editor => s.editor = None,
            Screen::Clash => s.clash = None,
            Screen::WlanPassword => {
                s.joining = None;
                s.password.clear();
            }
            Screen::WlanNetwork => s.details = None,
            Screen::WlanAdd => {
                s.adding = None;
                s.password.clear();
            }
            Screen::FileJob => s.job = None,
            Screen::Relabel => s.relabel = None,
            Screen::PartWork => {
                s.part_work = None;
                s.fs_action = FsAction::Repair;
            }
            Screen::RestoreBackup => {
                s.restore = None;
                s.asking_delete = false;
            }
            Screen::BackupJob => {
                s.backup_job = None;
                s.asking_delete = false;
            }
            _ => {}
        }
    }

    /// Leave out of the pages open each whose state is gone, before the
    /// page shown is drawn: what it would have shown is not there to show.
    /// The page shown so left out, the user is told, and where a restore
    /// that did not end keeps the phone here, its page comes up rather than
    /// the home page. Why goes to the log; a page left out is a fault to
    /// find, not a way through (dev8.3).
    pub(super) fn mend(&mut self) {
        let gone: Vec<(usize, Screen, &'static str)> = self.stack.iter().enumerate().filter_map(|(k, (s, ..))| self.lacks(*s).map(|w| (k, *s, w))).collect();
        if gone.is_empty() {
            return;
        }
        let shown = self.screen();
        for &(k, _, _) in gone.iter().rev() {
            self.stack.remove(k);
        }
        if self.stack.is_empty() {
            self.stack.push((Screen::Home, 0.0, Focus::Unset));
        }
        if self.screen() == Screen::Home && self.state.unfinished.is_some() {
            self.stack.push((Screen::RestoreUnfinished, 0.0, Focus::Unset));
        }
        for (_, screen, what) in &gone {
            self.notes.push(format!("the {screen:?} page had no {what} and is left out of the pages open; {:?} shows now", self.screen()));
        }
        if self.screen() != shown {
            self.page_gone = true;
            self.end_turn();
            self.settle_page();
            self.refresh();
        }
    }

    /// What the pages had to put right since last asked, for the log
    /// (dev8.3).
    pub fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    /// The page shown gives way to another, opened over it or, `back`, gone
    /// back to under it: draw it as it last showed, to slide away. Changes
    /// made before the slide's first frame keep the page that showed; a
    /// page rendered anew since it last showed gives way at once.
    pub(super) fn leave(&mut self, back: bool) {
        if let Some(turn) = self.turn.as_mut().filter(|t| t.spring.is_none()) {
            turn.back = back;
            return;
        }
        self.end_turn();
        let Some(view) = self.shown.take() else { return };
        let mut left = self.backdrop.take().unwrap_or_else(|| Canvas::new(self.w, self.h));
        // The `<` comes up with the finger, before its page goes.
        let view = View { pressing: None, ..view };
        let t = self.theme();
        self.paint_page(&mut left, &t, None, &view);
        // A page left within the first frames of sliding in, before it was
        // drawn across, shows its colour where it was not drawn yet.
        if let Some(fr) = self.frame.as_ref().filter(|_| self.cols < self.w) {
            left.fill_rect(self.cols as f32, 0.0, (self.w - self.cols) as f32, self.h as f32, fr.bg);
        }
        self.turn = Some(Turn { back, left, spring: None });
        self.dirty = true;
    }

    /// Set the home page's search bar moving up to the search page's field,
    /// or back down, before the page changes: from where a move not yet
    /// done has it, at the speed it has.
    pub(super) fn start_morph(&mut self, into: bool, now: u64) {
        let (q, speed, title, cancel) = match self.morph.take() {
            Some(m) => {
                let (q, _) = m.at(now);
                let speed = (q - m.at(now.saturating_sub(8)).0) / 0.008;
                (q, speed, m.title, m.cancel)
            }
            None => (if into { 0.0 } else { 1.0 }, 0.0, None, None),
        };
        let target = if into { 1.0 } else { 0.0 };
        // The home page is the page shown, or the one under the search.
        let home = self.stack.len() - if into { 1 } else { 2 };
        // On the way down the keyboard goes with the search page's frame.
        let keyboard = if into { None } else { self.frame.as_ref().map(|fr| keyboard_strip(&self.theme(), fr)) };
        self.morph = Some(Morph {
            into,
            spring: Spring::new(now, (q - target) * 1000.0, speed * 1000.0, MORPH_PERIOD),
            start: now,
            scroll: self.stack[home].1,
            keyboard,
            body: None,
            title,
            cancel,
        });
        self.dirty = true;
    }

    /// Go back a page. Leaving the installing page stops what can be
    /// stopped; while a package is being read or written, the page stays.
    /// In the file manager, back climbs a folder until it reaches the root,
    /// and in a place, until it reaches the place's top.
    pub(super) fn back(&mut self, now: u64) -> Vec<Effect> {
        let (l, mut fx) = (self.state.lang, Vec::new());
        if self.stack.len() <= 1 {
            return fx;
        }
        let morph = self.screen() == Screen::Search && self.stack[self.stack.len() - 2].0 == Screen::Home;
        if morph {
            self.start_morph(false, now);
        }
        let left = self.screen();
        match left {
            Screen::Mount => self.state.mount_failure = None,
            // A slot picked and not switched to is put down.
            Screen::Slot => self.state.next_slot = None,
            // So is a system; the page stays while the boot partitions are
            // being written, which nothing may cut short.
            Screen::Systems => {
                if self.state.systems_work.is_some() {
                    self.say(l.pick(texts::toast::back::WRITING), now);
                    return fx;
                }
                self.state.system_pick = None;
                self.state.asking_delete = false;
            }
            Screen::Files => {
                if let Some(up) = self.state.files.up() {
                    return vec![Effect::ReadDir(up)];
                }
                // Leaving the file manager puts a picked entry down.
                self.state.clip = None;
            }
            Screen::Choose(place) => {
                if let Some(up) = self.state.folder(Screen::Choose(place)).up() {
                    return vec![Effect::ReadPlace(place, up)];
                }
            }
            Screen::FileInfo => {
                self.state.file = None;
                self.state.asking_delete = false;
            }
            // Changes not saved are given up only by going back again while
            // the warning shows.
            Screen::Editor => {
                let changed = self.state.editor.as_ref().expect("the editor page shows a file").changed;
                if changed && self.unsaved_warned.is_none_or(|at| now >= at + TOAST_MS) {
                    self.unsaved_warned = Some(now);
                    self.say(l.pick(texts::toast::back::UNSAVED), now);
                    return fx;
                }
                self.state.editor = None;
                self.unsaved_warned = None;
            }
            // Turning the choice down leaves the entry picked, for another
            // folder.
            Screen::Clash => self.state.clash = None,
            Screen::WlanPassword => {
                self.state.joining = None;
                self.state.password.clear();
            }
            Screen::WlanNetwork => self.state.details = None,
            // A list open over the page closes first.
            Screen::WlanAdd => {
                if let Some(a) = self.state.adding.as_mut().filter(|a| a.choosing) {
                    a.choosing = false;
                    self.refresh();
                    return fx;
                }
                self.state.adding = None;
                self.state.password.clear();
            }
            Screen::FileJob => {
                if self.state.job.as_ref().is_some_and(|j| j.outcome.is_none()) {
                    self.say(l.pick(WAIT_OR_STOP), now);
                    return fx;
                }
                self.state.job = None;
            }
            Screen::Relabel => {
                if self.state.relabel.as_ref().is_some_and(|j| j.outcome.is_none()) {
                    self.say(l.pick(WAIT_OR_STOP), now);
                    return fx;
                }
                self.state.relabel = None;
            }
            // Work on a partition cannot be stopped halfway. Done, the
            // partition may hold another filesystem, and what is to be done
            // to it is chosen afresh.
            Screen::PartWork => {
                if self.state.part_work.as_ref().is_some_and(|w| w.outcome.is_none()) {
                    self.say(l.pick(texts::toast::back::WAIT), now);
                    return fx;
                }
                self.state.part_work = None;
                self.state.fs_action = FsAction::Repair;
            }
            Screen::RestoreBackup => {
                self.state.restore = None;
                self.state.asking_delete = false;
            }
            // The page stays while Skyward is updated: once downloaded, the
            // build is written at once, which nothing may cut short.
            Screen::SkywardUpdate => match self.state.skyward_job.as_ref().filter(|j| j.outcome.is_none()).map(|j| j.stage) {
                Some(Some(SkywardStage::Write { .. })) => {
                    self.say(l.pick(texts::toast::back::WRITING), now);
                    return fx;
                }
                Some(_) => {
                    self.say(l.pick(WAIT_OR_STOP), now);
                    return fx;
                }
                None => {}
            },
            // A restore that has begun writing cannot be stopped.
            Screen::BackupJob => {
                let job = self.state.backup_job.as_ref().expect("the backup page shows work");
                if job.outcome.is_none() {
                    let writing = job.restore && job.at.is_some_and(|a| !a.checking);
                    let said = if writing { texts::toast::back::RESTORING } else { WAIT_OR_STOP };
                    self.say(l.pick(said), now);
                    return fx;
                }
                self.state.backup_job = None;
                self.state.asking_delete = false;
            }
            _ => {}
        }
        if self.screen() == Screen::Installing {
            match self.state.install {
                // Checking a signature only reads the package, and stops
                // when the page is left.
                Install::Checking { stage: Some(Stage::Signature { .. }), .. } => {
                    self.state.install = Install::Ending;
                    fx.push(Effect::Cancel);
                }
                Install::Checking { .. } => {
                    self.say(l.pick(texts::toast::back::READING), now);
                    return fx;
                }
                Install::Updating { .. } | Install::Scripting { .. } => {
                    self.say(l.pick(texts::toast::back::INSTALLING), now);
                    return fx;
                }
                Install::Flashing { .. } => {
                    self.say(l.pick(texts::toast::back::FLASHING), now);
                    return fx;
                }
                Install::Systeming { .. } => {
                    self.say(l.pick(texts::toast::back::INSTALLING), now);
                    return fx;
                }
                Install::Opening => {
                    self.say(l.pick(DATA_OPENING), now);
                    return fx;
                }
                Install::Wiping => {
                    self.say(l.pick(texts::toast::back::WIPING), now);
                    return fx;
                }
                Install::Starting
                | Install::Locked(_)
                | Install::Waiting
                | Install::Choosing(_)
                | Install::SystemChoosing(_)
                | Install::Confirming { .. }
                | Install::ConfirmingScript => {
                    self.state.install = Install::Ending;
                    fx.push(Effect::Cancel);
                }
                // Rescue waits on for the computer's next command until
                // its page is left.
                Install::Finished { .. } | Install::Wiped(_) if self.state.source == Source::Rescue => {
                    self.state.install = Install::Ending;
                    fx.push(Effect::Cancel);
                }
                Install::Finished { .. } | Install::Wiped(_) => self.state.install = Install::Idle,
                Install::Idle | Install::Ending => {}
            }
        }
        if !morph {
            self.leave(true);
        }
        self.stack.pop();
        self.state.confirm = 0.0;
        self.settle_page();
        self.refresh();
        // Coming back to the list of backups looks for them again: one may
        // have been made, deleted or opened up to be read since. So does
        // coming back to the partitions after work on one, which may have
        // changed what it holds.
        match self.screen() {
            Screen::Restore => fx.push(self.find_backups()),
            Screen::Filesystem | Screen::Filesystems if left == Screen::PartWork => fx.push(Effect::ReadFilesystems),
            _ => {}
        }
        fx
    }

    /// What the page shown first asks of the runtime as it shows.
    pub fn arrive(&mut self) -> Vec<Effect> {
        self.arrive_at(self.screen())
    }

    /// What a page asks of the runtime as it opens: what it shows read, or
    /// started. The decrypt page opens the data partition, which is also
    /// how it learns which control a user's screen lock is answered with.
    pub(super) fn arrive_at(&mut self, s: Screen) -> Vec<Effect> {
        match s {
            Screen::Mount => vec![Effect::ReadMounts],
            Screen::Filesystems => vec![Effect::ReadFilesystems],
            Screen::Slot | Screen::Reboot => vec![Effect::ReadSlots],
            Screen::Systems => vec![Effect::ReadSystems],
            Screen::Restore => vec![self.find_backups()],
            Screen::Files => vec![Effect::ReadDir(self.state.files.path.clone())],
            Screen::Choose(place) if self.state.place_open(place) => vec![Effect::ReadPlace(place, self.state.folder(s).path.clone())],
            Screen::Search => {
                self.state.search.clear();
                self.state.layer = Layer::Letters;
                Vec::new()
            }
            // The time to start from is the one the clock reads, digits
            // first.
            Screen::SetTime => {
                self.state.time_text = fmt::typed_time(self.state.now, self.state.zone());
                self.state.layer = Layer::Digits;
                Vec::new()
            }
            Screen::Terminal => {
                self.state.layer = Layer::Letters;
                if self.term.is_none() {
                    self.shell_folder = "/".into();
                    vec![Effect::StartShell(self.shell_folder.clone())]
                } else {
                    Vec::new()
                }
            }
            Screen::Decrypt if matches!(self.state.data, Data::Closed | Data::Failed(_)) => self.open_data(),
            // As the stock updater does, the page asks the update server as
            // it opens, once a network is joined and nothing has been heard.
            Screen::Update => {
                let mut fx = vec![Effect::ReadUpdate];
                if self.state.update_server && matches!(self.state.check, Check::Idle | Check::Failed(_)) && self.state.online() {
                    self.state.check = Check::Asking;
                    fx.push(Effect::CheckUpdate);
                }
                fx
            }
            // Skyward's own page asks GitHub the same way.
            Screen::SkywardUpdate if crate::SELF_UPDATE && matches!(self.state.skyward_check, SkywardCheck::Idle | SkywardCheck::Failed(_)) && self.state.online() => {
                self.state.skyward_check = SkywardCheck::Asking;
                vec![Effect::CheckSkyward]
            }
            Screen::Wlan if self.state.wlan.as_ref().is_some_and(|w| w.power == Power::On) => vec![Effect::ScanWlan],
            _ => Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    #[test]
    fn rows_open_pages_and_back_returns() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        tap(&mut app, &f, &i, Action::Open(Screen::Settings));
        assert_eq!(app.screen(), Screen::Settings);
        tap_back(&mut app, &f, &i, 0);
        assert_eq!(app.screen(), Screen::Home);
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::Home, "back on the first page stays there");
    }

    #[test]
    fn the_back_control_stays_put_while_the_page_scrolls() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        tap(&mut app, &f, &i, Action::Open(Screen::Settings));
        app.frame(&f, &i);
        app.touch(Touch::Down(700.0, 2400.0), &f, 0);
        app.touch(Touch::Move(700.0, 2200.0), &f, 0);
        app.touch(Touch::Move(700.0, 2100.0), &f, 0);
        app.touch(Touch::Up, &f, 0);
        assert_eq!(app.top().1, 300.0);
        tap_back(&mut app, &f, &i, 0);
        assert_eq!(app.screen(), Screen::Home);
    }

    #[test]
    fn a_page_opened_slides_in_over_the_page_it_opens_from_and_back_off_it() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        let mut c = Canvas::new(W, H);
        app.compose(&mut c, &f, &i, "12:00", 0);
        let home = shot(&c);
        tap_at(&mut app, &f, &i, Action::Open(Screen::Mount), 1000);
        assert_eq!(app.screen(), Screen::Mount);
        assert_eq!(app.deadline(1000), Some(0), "it slides frame by frame");
        // The slide sets off with its first frame, the page opened still
        // past the right edge.
        app.compose(&mut c, &f, &i, "12:00", 1000);
        let first = shot(&c);
        app.compose(&mut c, &f, &i, "12:00", 1050);
        let mid = shot(&c);
        app.compose(&mut c, &f, &i, "12:00", 3000);
        assert!(app.turn.is_none(), "come to rest, the page left is let go");
        assert_ne!(app.deadline(3000), Some(0));
        let mount = shot(&c);
        for y in [H / 3, H / 2, H - 200] {
            check_slide(&first, &mount, &home, y, (W, 0, 256));
            check_slide(&mid, &mount, &home, y, slid(false, 50));
        }
        let (front, _, _) = slid(false, 50);
        assert!((front as f32 / W as f32 - 0.728).abs() < 0.01, "about three quarters of the way in after 50 ms: {front}");

        tap_back(&mut app, &f, &i, 4000);
        assert_eq!(app.screen(), Screen::Home);
        app.compose(&mut c, &f, &i, "12:00", 4000);
        let first = shot(&c);
        app.compose(&mut c, &f, &i, "12:00", 4060);
        let mid = shot(&c);
        app.compose(&mut c, &f, &i, "12:00", 6000);
        assert!(app.turn.is_none());
        let home = shot(&c);
        for y in [H / 3, H / 2, H - 200] {
            check_slide(&first, &mount, &home, y, (0, W / 4, ((1.0 - BEHIND_DIM) * 256.0).round() as u32));
            check_slide(&mid, &mount, &home, y, slid(true, 60));
        }
    }

    #[test]
    fn a_page_sliding_has_its_leading_corners_rounded_as_the_screens_are() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.set_screen_corners(140.0);
        let mut c = Canvas::new(W, H);
        app.compose(&mut c, &f, &i, "12:00", 0);
        let home = shot(&c);
        tap_at(&mut app, &f, &i, Action::Open(Screen::Mount), 1000);
        app.compose(&mut c, &f, &i, "12:00", 1000);
        app.compose(&mut c, &f, &i, "12:00", 1050);
        let mid = shot(&c);
        app.compose(&mut c, &f, &i, "12:00", 3000);
        let mount = shot(&c);
        let (front, behind, keep) = slid(false, 50);
        let at = |c: &Canvas, x: u32, y: u32| c.data[((y * W + x) * 4) as usize] as u32;
        let y = H - 3;
        assert_eq!(at(&mid, front + 5, y), (at(&home, front + 5 + behind, y) * keep) >> 8, "the corner's tip shows the page behind");
        assert_eq!(at(&mid, front + 140, y), at(&mount, 140, y), "past the corner's curve the page in front is whole");
        assert_eq!(at(&mid, front + 5, H / 2), at(&mount, 5, H / 2), "between the corners its edge is straight");
    }

    #[test]
    fn a_finger_brings_a_sliding_page_to_rest_and_a_page_never_shown_gives_way_at_once() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        let mut c = Canvas::new(W, H);
        app.compose(&mut c, &f, &i, "12:00", 0);
        tap_at(&mut app, &f, &i, Action::Open(Screen::Mount), 1000);
        app.compose(&mut c, &f, &i, "12:00", 1000);
        app.touch(Touch::Down(W as f32 / 2.0, H as f32 / 2.0), &f, 1030);
        assert!(app.turn.is_none(), "a finger brings it to rest");
        app.touch(Touch::Up, &f, 1060);

        // A page rendered anew since it last showed is not drawn as it
        // stands: what replaces it shows at once.
        app.refresh();
        tap_back(&mut app, &f, &i, 2000);
        assert_eq!(app.screen(), Screen::Home);
        assert!(app.turn.is_none());
    }

    #[test]
    fn every_unfinished_entry_now_opens_its_page() {
        let (f, i) = (fonts(), DeviceInfo { slot: Some(Slot::B), ..info() });
        let routes: [(Screen, Screen); 13] = [
            (Screen::Home, Screen::Search),
            (Screen::Home, Screen::Backup),
            (Screen::Home, Screen::Restore),
            (Screen::Home, Screen::Advanced),
            (Screen::Advanced, Screen::Files),
            (Screen::Advanced, Screen::Terminal),
            (Screen::Advanced, Screen::Logs),
            (Screen::Settings, Screen::Language),
            (Screen::Settings, Screen::TimeZone),
            (Screen::Settings, Screen::Terminal),
            (Screen::About, Screen::Logs),
            (Screen::Specs, Screen::License),
            (Screen::Specs, Screen::FontLicense),
        ];
        for (from, to) in routes {
            let mut app = App::new(from, W, H, PPD);
            tap(&mut app, &f, &i, Action::Open(to));
            assert_eq!(app.screen(), to, "from {from:?}");
        }
        let mut app = App::new(Screen::Reboot, W, H, PPD);
        tap(&mut app, &f, &i, Action::Open(Screen::Slot));
        assert_eq!(app.screen(), Screen::Slot);
    }
}
