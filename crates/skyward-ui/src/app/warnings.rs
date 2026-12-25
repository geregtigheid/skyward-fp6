//! What may be wrong with what a microSD card or a USB drive holds, kept on
//! the home page until it is put right or the user has read it (dev8.3).
//! Writing out failing leaves files that may be incomplete: that stays
//! until the user says they have read it, as a later write-out that works
//! does not show the earlier files went out whole. A card left writable is
//! not safe to take out: that stays until it is read-only again or
//! ejected, which the user's word does not make it. Each is told once on
//! the page the user is on, as soon as the screen is lit.

use super::*;

/// What a warning is of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WarningKind {
    /// Writing out what was written failed: files may be incomplete.
    WriteOut,
    /// It could not be made read-only again and stays writable: not safe
    /// to take out.
    ReadOnly,
    /// It was taken out while it stayed writable: files may be incomplete.
    TakenOut,
}

impl WarningKind {
    /// Whether the user's word ends it; otherwise only the place standing
    /// safe does.
    pub fn read_away(self) -> bool {
        self != WarningKind::ReadOnly
    }

    fn word(self) -> &'static str {
        match self {
            WarningKind::WriteOut => "write_out",
            WarningKind::ReadOnly => "read_only",
            WarningKind::TakenOut => "taken_out",
        }
    }

    fn of_word(word: &str) -> Option<WarningKind> {
        [WarningKind::WriteOut, WarningKind::ReadOnly, WarningKind::TakenOut].into_iter().find(|k| k.word() == word)
    }
}

/// One warning: of which place, of what, why as the system said it the
/// first time, how many times it happened, and whether the user was told.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StorageWarning {
    pub id: u64,
    pub place: Place,
    pub kind: WarningKind,
    pub why: String,
    pub times: u32,
    pub told: bool,
}

/// How a removable place stands, as the runtime finds it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaceNow {
    /// Shown, and read-only.
    ReadOnly,
    /// Shown, and writable.
    Writable,
    /// Ejected: no longer shown, the filesystem let go of whole.
    Ejected,
    /// Taken out, or gone, without being ejected.
    TakenOut,
}

impl App {
    /// Writing out what was written to `place` failed, or making it
    /// read-only did, or both, as the system says why. A warning of the
    /// same place and kind already kept counts once more and is told again;
    /// none takes the place of another.
    pub fn storage_failed(&mut self, place: Place, write_out: Option<&str>, read_only: Option<&str>) {
        for (kind, why) in [(WarningKind::WriteOut, write_out), (WarningKind::ReadOnly, read_only)] {
            if let Some(why) = why {
                self.warn(place, kind, why);
            }
        }
    }

    fn warn(&mut self, place: Place, kind: WarningKind, why: &str) {
        match self.state.storage_warnings.iter_mut().find(|w| w.place == place && w.kind == kind) {
            Some(w) => {
                w.times += 1;
                w.told = false;
            }
            None => {
                self.warning_ids += 1;
                let id = self.warning_ids;
                self.state.storage_warnings.push(StorageWarning { id, place, kind, why: why.to_string(), times: 1, told: false });
            }
        }
        self.warnings_changed();
    }

    /// How `place` stands now: read-only again, or ejected, ends its
    /// warning that it is not safe to take out; taken out while that
    /// warning stood, the warning becomes one of what may be lost, for the
    /// user to read.
    pub fn place_now(&mut self, place: Place, now: PlaceNow) {
        let unsafe_kept = self.state.storage_warnings.iter().position(|w| w.place == place && w.kind == WarningKind::ReadOnly);
        let Some(k) = unsafe_kept else { return };
        match now {
            PlaceNow::Writable => return,
            PlaceNow::ReadOnly | PlaceNow::Ejected => {
                self.state.storage_warnings.remove(k);
            }
            PlaceNow::TakenOut => {
                let w = self.state.storage_warnings.remove(k);
                self.warn(place, WarningKind::TakenOut, &w.why);
                return;
            }
        }
        self.warnings_changed();
    }

    /// The user has read the warning `id`: one of what may be lost goes;
    /// one of a place not safe to take out stays until it is safe.
    pub(super) fn read_warning(&mut self, id: u64) {
        let before = self.state.storage_warnings.len();
        self.state.storage_warnings.retain(|w| w.id != id || !w.kind.read_away());
        if self.state.storage_warnings.len() != before {
            self.warnings_changed();
        }
    }

    fn warnings_changed(&mut self) {
        self.warnings_dirty = true;
        if matches!(self.screen(), Screen::Home | Screen::StorageWarnings) {
            self.refresh();
        }
    }

    /// The warnings kept, as a recovery before this one left them in this
    /// boot, a warning being told was not.
    pub fn set_warnings(&mut self, warnings: Vec<StorageWarning>) {
        self.state.storage_warnings = warnings;
        for w in &mut self.state.storage_warnings {
            self.warning_ids += 1;
            w.id = self.warning_ids;
        }
        self.refresh();
    }

    /// Whether the warnings changed since last asked, to be kept anew.
    pub fn take_warnings_changed(&mut self) -> bool {
        std::mem::take(&mut self.warnings_dirty)
    }

    /// Tell a warning not told yet, once the screen is lit and nothing else
    /// is being said, for as long as it takes to read; told only once it
    /// showed that long, lit: another word said over it, or the screen
    /// going dark, has it told again.
    pub(super) fn tell_warnings(&mut self, now: u64) {
        if let Some((id, _, until)) = self.telling {
            if !self.display_on {
                self.telling = None;
            } else if now >= until {
                if let Some(w) = self.state.storage_warnings.iter_mut().find(|w| w.id == id) {
                    w.told = true;
                    self.warnings_dirty = true;
                }
                self.telling = None;
            } else {
                return;
            }
        }
        if !self.display_on || self.starting || self.toast.is_some() {
            return;
        }
        let Some(w) = self.state.storage_warnings.iter().find(|w| !w.told) else { return };
        let l = self.state.lang;
        let text = match w.kind {
            WarningKind::WriteOut => fmt::rest_failed(l, w.place, true, &w.why),
            WarningKind::ReadOnly => fmt::rest_failed(l, w.place, false, &w.why),
            WarningKind::TakenOut => texts::warnings::taken_out_toast(l, place_word(l, w.place)),
        };
        let id = w.id;
        self.say_long(&text, now);
        let until = self.toast.as_ref().map_or(now, |(_, until)| *until);
        self.telling = Some((id, text, until));
    }
}

/// The place's name, as the warnings say it.
pub fn place_word(l: Lang, place: Place) -> &'static str {
    l.pick(match place {
        Place::Storage => texts::place::STORAGE,
        Place::UsbDrive => texts::place::USB_DRIVE,
        Place::SdCard => texts::place::SD_CARD,
    })
}

/// The warnings as kept between runs of the recovery in one boot: a line
/// each, its fields apart by tabs, what the system said escaped.
pub fn warnings_text(warnings: &[StorageWarning]) -> String {
    let mut out = String::new();
    for w in warnings {
        let place = match w.place {
            Place::SdCard => "card",
            Place::UsbDrive => "usb",
            Place::Storage => "storage",
        };
        let why = w.why.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n");
        out.push_str(&format!("{}\t{place}\t{}\t{}\t{why}\n", w.kind.word(), w.times, u8::from(w.told)));
    }
    out
}

/// The warnings kept, as [`warnings_text`] wrote them; a line that does
/// not read is left out.
pub fn read_warnings(text: &str) -> Vec<StorageWarning> {
    let mut out = Vec::new();
    for line in text.lines() {
        let fields: Vec<&str> = line.splitn(5, '\t').collect();
        let [kind, place, times, told, why] = fields[..] else { continue };
        let (Some(kind), Ok(times)) = (WarningKind::of_word(kind), times.parse::<u32>()) else { continue };
        let place = match place {
            "card" => Place::SdCard,
            "usb" => Place::UsbDrive,
            "storage" => Place::Storage,
            _ => continue,
        };
        let mut unescaped = String::new();
        let mut chars = why.chars();
        while let Some(c) = chars.next() {
            match (c, c == '\\') {
                (_, true) => match chars.next() {
                    Some('t') => unescaped.push('\t'),
                    Some('n') => unescaped.push('\n'),
                    Some(other) => unescaped.push(other),
                    None => {}
                },
                (c, false) => unescaped.push(c),
            }
        }
        out.push(StorageWarning { id: 0, place, kind, why: unescaped, times, told: told == "1" });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;

    fn kinds(app: &App) -> Vec<(Place, WarningKind, u32)> {
        app.state.storage_warnings.iter().map(|w| (w.place, w.kind, w.times)).collect()
    }

    fn actions(app: &mut App, f: &Fonts, i: &DeviceInfo) -> Vec<Action> {
        app.frame(f, i).hits.iter().map(|h| h.action).collect()
    }

    #[test]
    fn a_failed_write_out_stays_until_read_and_a_later_one_that_works_ends_nothing() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.storage_failed(Place::SdCard, Some("Input/output error (os error 5)"), None);
        assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::WriteOut, 1)]);
        assert!(app.take_warnings_changed());
        // The card read-only again, ejected even: the warning of what may be
        // lost stays.
        app.place_now(Place::SdCard, PlaceNow::ReadOnly);
        app.place_now(Place::SdCard, PlaceNow::Ejected);
        assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::WriteOut, 1)]);
        assert!(actions(&mut app, &f, &i).contains(&Action::Open(Screen::StorageWarnings)), "the home page keeps it");
        tap(&mut app, &f, &i, Action::Open(Screen::StorageWarnings));
        let id = app.state.storage_warnings[0].id;
        assert!(actions(&mut app, &f, &i).contains(&Action::ReadWarning(id)));
        tap(&mut app, &f, &i, Action::ReadWarning(id));
        assert!(app.state.storage_warnings.is_empty(), "read, it goes");
        assert!(app.take_warnings_changed());
        app.act(Action::Back, 0);
        assert!(!actions(&mut app, &f, &i).contains(&Action::Open(Screen::StorageWarnings)));
    }

    #[test]
    fn a_card_left_writable_stays_unsafe_until_it_is_read_only_or_ejected_whatever_the_user_says() {
        let (f, i) = (fonts(), info());
        for safe in [PlaceNow::ReadOnly, PlaceNow::Ejected] {
            let mut app = App::new(Screen::Home, W, H, PPD);
            app.storage_failed(Place::SdCard, None, Some("Device or resource busy (os error 16)"));
            let id = app.state.storage_warnings[0].id;
            tap(&mut app, &f, &i, Action::Open(Screen::StorageWarnings));
            let offered = actions(&mut app, &f, &i);
            assert!(!offered.contains(&Action::ReadWarning(id)), "the user's word does not make it safe");
            assert!(offered.contains(&Action::Open(Screen::Mount)), "ejecting it is offered");
            app.act(Action::ReadWarning(id), 0);
            app.place_now(Place::SdCard, PlaceNow::Writable);
            assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::ReadOnly, 1)]);
            app.place_now(Place::SdCard, safe);
            assert!(app.state.storage_warnings.is_empty(), "{safe:?}");
        }
    }

    #[test]
    fn both_failures_stand_apart_and_one_put_right_leaves_the_other() {
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.storage_failed(Place::SdCard, Some("EIO"), Some("EBUSY"));
        app.storage_failed(Place::UsbDrive, Some("EIO"), None);
        app.storage_failed(Place::SdCard, Some("EIO again"), None);
        assert_eq!(
            kinds(&app),
            [(Place::SdCard, WarningKind::WriteOut, 2), (Place::SdCard, WarningKind::ReadOnly, 1), (Place::UsbDrive, WarningKind::WriteOut, 1)],
            "none takes the place of another; the first reason is kept"
        );
        assert_eq!(app.state.storage_warnings[0].why, "EIO");
        app.place_now(Place::SdCard, PlaceNow::ReadOnly);
        assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::WriteOut, 2), (Place::UsbDrive, WarningKind::WriteOut, 1)]);
        let usb = app.state.storage_warnings[1].id;
        app.read_warning(usb);
        assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::WriteOut, 2)]);
    }

    #[test]
    fn a_card_taken_out_while_it_stayed_writable_leaves_a_warning_to_read() {
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.storage_failed(Place::SdCard, None, Some("EBUSY"));
        app.place_now(Place::SdCard, PlaceNow::TakenOut);
        assert_eq!(kinds(&app), [(Place::SdCard, WarningKind::TakenOut, 1)]);
        assert!(!app.state.storage_warnings[0].told, "told anew");
        // Taken out while read-only, as most are: nothing to warn of.
        let mut quiet = App::new(Screen::Home, W, H, PPD);
        quiet.place_now(Place::SdCard, PlaceNow::TakenOut);
        assert!(quiet.state.storage_warnings.is_empty());
    }

    #[test]
    fn each_warning_is_told_once_lit_and_long_enough_not_over_another_nor_in_the_dark() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Backup, W, H, PPD);
        actions(&mut app, &f, &i);
        // It happens with the screen dark: nothing is said until it lights.
        go_dark(&mut app, 0);
        app.storage_failed(Place::SdCard, Some("Input/output error (os error 5)"), Some("EBUSY"));
        for now in [1_000, 30_000] {
            app.tick(now);
            assert!(toast(&app).is_none(), "said to nobody");
        }
        press(&mut app, Key::Power, 31_000);
        app.key_up(Key::Power, 31_100);
        assert!(app.display_on);
        app.tick(31_200);
        let first = toast(&app).expect("told as the screen lights").to_string();
        assert!(first.contains("Input/output error"), "{first}");
        // Something else said over it: it is told again after.
        app.say("Choose what to back up", 32_000);
        app.tick(32_100);
        let until = 32_000 + TOAST_MS + 10;
        app.tick(until);
        assert_eq!(toast(&app), Some(first.as_str()), "told again, whole");
        // Told whole, the next comes, and then nothing more.
        let mut now = until;
        let mut said = vec![first.clone()];
        for _ in 0..200 {
            now += 500;
            app.tick(now);
            if let Some(t) = toast(&app)
                && said.last() != Some(&t.to_string())
            {
                said.push(t.to_string());
            }
        }
        assert_eq!(said.len(), 2, "{said:?}");
        assert!(said[1].contains("EBUSY"));
        assert!(app.state.storage_warnings.iter().all(|w| w.told));
        assert_eq!(app.screen(), Screen::Backup, "told on the page the user is on");
        assert_eq!(app.state.storage_warnings.len(), 2, "and kept on the home page");
    }

    #[test]
    fn the_warnings_are_kept_whole_between_runs_of_the_recovery() {
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.storage_failed(Place::SdCard, Some("write out\tthe card:\nInput/output error \\ 5"), Some("EBUSY"));
        app.storage_failed(Place::UsbDrive, Some("EIO"), None);
        app.state.storage_warnings[1].told = true;
        let text = warnings_text(&app.state.storage_warnings);
        assert_eq!(text.lines().count(), 3, "a line each");
        let back = read_warnings(&format!("{text}junk\nwrite_out\tmoon\t1\t0\tx\n"));
        let mut again = App::new(Screen::Home, W, H, PPD);
        again.set_warnings(back);
        let strip = |a: &App| a.state.storage_warnings.iter().map(|w| (w.place, w.kind, w.why.clone(), w.times, w.told)).collect::<Vec<_>>();
        assert_eq!(strip(&again), strip(&app), "what does not read is left out");
        let ids: std::collections::BTreeSet<u64> = again.state.storage_warnings.iter().map(|w| w.id).collect();
        assert_eq!(ids.len(), 3, "each its own");
    }

    #[test]
    fn the_warnings_read_whole_in_every_language() {
        let (f, i) = (fonts(), info());
        for lang in Lang::ALL {
            let mut app = App::new(Screen::Home, W, H, PPD);
            app.state.lang = lang;
            app.storage_failed(Place::SdCard, Some("Input/output error (os error 5)"), Some("Device or resource busy (os error 16)"));
            app.storage_failed(Place::UsbDrive, Some("EIO"), None);
            app.place_now(Place::UsbDrive, PlaceNow::ReadOnly);
            let home = actions(&mut app, &f, &i);
            assert_eq!(home.iter().filter(|a| **a == Action::Open(Screen::StorageWarnings)).count(), 3, "{lang:?}");
            tap(&mut app, &f, &i, Action::Open(Screen::StorageWarnings));
            let page = actions(&mut app, &f, &i);
            assert_eq!(page.iter().filter(|a| matches!(a, Action::ReadWarning(_))).count(), 2, "{lang:?}");
            app.state.storage_warnings.clear();
            app.refresh();
            assert!(!actions(&mut app, &f, &i).iter().any(|a| matches!(a, Action::ReadWarning(_))), "{lang:?}: none left, none offered");
        }
    }
}
