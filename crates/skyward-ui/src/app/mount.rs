//! The mount page: the slot's partitions, each mounted or not.

use super::*;

/// A partition the mount page lists: its name, where it sits, and how it
/// shows now. The runtime fills these in; the page draws them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountRow {
    /// The partition's base name in super, such as `system`: the row's
    /// title, and what the runtime acts on.
    pub base: String,
    pub point: String,
    pub mounted: bool,
    /// The programs using it, which keep it from being unmounted.
    pub holders: Vec<String>,
}

/// A mount or unmount the runtime could not carry out. The mount page says
/// so until the next try, or until it is left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountFailure {
    /// Mounting, rather than unmounting.
    pub mounting: bool,
    pub base: String,
    /// The error and its causes.
    pub detail: String,
}

impl App {
    /// The runtime read the mount table again, or could not: keep it and
    /// show it if it changed.
    pub fn set_mounts(&mut self, mounts: Result<Vec<MountRow>, String>) {
        if self.state.mounts != mounts {
            self.state.mounts = mounts;
            self.refresh();
        }
    }

    /// The runtime could not mount or unmount a partition: the mount page
    /// says so, and why.
    pub fn mount_failed(&mut self, failure: MountFailure) {
        self.state.mount_failure = Some(failure);
        self.refresh();
    }

    /// The runtime ejected the card or the USB drive at `place`, or could
    /// not: ejected, it is not shown until it is taken out and put in
    /// again, and the page says it can be taken out; not, the page says
    /// why, and it stays as it was.
    pub fn ejected(&mut self, place: Place, ejected: Result<(), String>, now: u64) -> Vec<Effect> {
        let l = self.state.lang;
        match ejected {
            Ok(()) => {
                self.state.eject_failure = None;
                let (fx, said) = match place {
                    Place::UsbDrive => (self.set_usb_drive(Some(UsbDrive::Ejected)), texts::usb_drive::EJECTED),
                    _ => (self.set_sd_card(Some(UsbDrive::Ejected)), texts::sd_card::EJECTED),
                };
                self.say(l.pick(said), now);
                self.refresh();
                fx
            }
            Err(why) => {
                self.say(&fmt::not_ejected(l, place, &why), now);
                self.state.eject_failure = Some((place, why));
                self.refresh();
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
    fn home_opens_the_mount_page() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        assert_eq!(tap(&mut app, &f, &i, Action::Open(Screen::Mount)), vec![Effect::ReadMounts], "the page shows the partitions as they are now");
        assert_eq!(app.screen(), Screen::Mount);
    }

    #[test]
    fn an_unreadable_partition_table_leaves_nothing_to_toggle() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Mount, &f, &i);
        app.set_mounts(Err("read the metadata in super: Input/output error (os error 5)".into()));
        assert!(app.frame(&f, &i).hits.is_empty());
    }

    #[test]
    fn partitions_mount_while_an_update_waits_to_merge() {
        let (f, mut i) = (fonts(), info());
        i.snapshot = SnapshotState::Snapshotted;
        let mut app = opened(Screen::Mount, &f, &i);
        app.set_mounts(Ok(vec![
            MountRow { base: "vendor".into(), point: "/vendor".into(), mounted: false, holders: Vec::new() },
            MountRow { base: "odm".into(), point: "/odm".into(), mounted: true, holders: Vec::new() },
        ]));
        let frame = app.frame(&f, &i);
        assert_eq!(frame.hits.iter().map(|h| h.action).collect::<Vec<_>>(), [Action::MountToggle(0), Action::MountToggle(1)]);
        assert_eq!(tap(&mut app, &f, &i, Action::MountToggle(0)), vec![Effect::Mount("vendor".into())], "through its snapshot");
    }

    #[test]
    fn the_mount_page_toggles_each_partition() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Mount, &f, &i);
        app.set_mounts(Ok(vec![
            MountRow { base: "system".into(), point: "/mnt/system".into(), mounted: true, holders: Vec::new() },
            MountRow { base: "vendor".into(), point: "/vendor".into(), mounted: false, holders: Vec::new() },
        ]));
        let frame = app.frame(&f, &i);
        assert!(frame.hits.iter().any(|h| h.action == Action::MountToggle(0)), "the first partition has a toggle");
        assert!(frame.hits.iter().any(|h| h.action == Action::MountToggle(1)), "the second partition has a toggle");
        assert!(!frame.hits.iter().any(|h| matches!(h.action, Action::Toggle(_))), "partitions mount read-only");
        // A mounted partition unmounts, an unmounted one mounts.
        assert_eq!(app.act(Action::MountToggle(0), 0), vec![Effect::Unmount("system".into())]);
        assert_eq!(app.act(Action::MountToggle(1), 0), vec![Effect::Mount("vendor".into())]);
    }

    #[test]
    fn a_partition_in_use_cannot_be_unmounted() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Mount, &f, &i);
        let held = vec!["touch_report".to_string(), "touchsensor".to_string()];
        app.set_mounts(Ok(vec![
            MountRow { base: "odm".into(), point: "/odm".into(), mounted: true, holders: held },
            MountRow { base: "vendor".into(), point: "/vendor".into(), mounted: true, holders: Vec::new() },
        ]));
        let frame = app.frame(&f, &i);
        assert!(matches!(frame.hits[0].action, Action::Unavailable(_)), "the programs using odm keep it");
        assert_eq!(frame.hits[1].action, Action::MountToggle(1));
        let busy = frame.hits[0].action;
        assert!(tap(&mut app, &f, &i, busy).is_empty());
        app.tick(1000);
        assert_eq!(app.deadline(1000), Some(TOAST_MS), "it says why");
    }

    #[test]
    fn a_failed_mount_stays_on_the_page_until_the_next_try() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Mount, &f, &i);
        app.set_mounts(Ok(vec![MountRow { base: "vendor".into(), point: "/vendor".into(), mounted: false, holders: Vec::new() }]));
        let failure = MountFailure { mounting: true, base: "vendor".into(), detail: "mount vendor_b: no filesystem".into() };
        app.mount_failed(failure.clone());
        assert_eq!(app.state.mount_failure, Some(failure.clone()));
        assert_eq!(app.act(Action::MountToggle(0), 0), vec![Effect::Mount("vendor".into())]);
        assert_eq!(app.state.mount_failure, None, "trying again clears it");
        app.mount_failed(failure);
        app.key(Key::Back, 0);
        assert_eq!(app.screen(), Screen::Home);
        assert_eq!(app.state.mount_failure, None, "leaving the page clears it");
    }

    #[test]
    fn the_mount_page_notes_when_there_is_nothing_to_mount() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Mount, &f, &i);
        let frame = app.frame(&f, &i);
        assert!(frame.hits.is_empty(), "no partition rows, and nothing else to touch");
    }

    #[test]
    fn a_control_that_cannot_work_explains_itself() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Mount, W, H, PPD);
        app.set_mounts(Ok(vec![MountRow { base: "odm".into(), point: "/odm".into(), mounted: true, holders: vec!["qseecomd".into()] }]));
        tap(&mut app, &f, &i, Action::Unavailable("无法卸载正在使用的分区"));
        assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("无法卸载正在使用的分区"));
        // Once the row tapped has faded back, only the message waits.
        app.tick(1000);
        assert_eq!(app.deadline(1000), Some(TOAST_MS));
        app.tick(TOAST_MS);
        assert_eq!(app.deadline(TOAST_MS), app.idle_due());
    }

    // dev8: the card is ejected from the mount page before it is taken out.
    #[test]
    fn the_card_is_ejected_from_the_mount_page_and_stays_as_it_was_where_it_cannot_be() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.lang = Lang::En;
        app.state.card_slot = true;
        app.set_sd_card(Some(UsbDrive::Shown));
        tap(&mut app, &f, &i, Action::Open(Screen::Mount));
        app.set_mounts(Ok(Vec::new()));
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::Eject(Place::SdCard)), "the card shown can be ejected");
        assert_eq!(tap(&mut app, &f, &i, Action::Eject(Place::SdCard)), vec![Effect::Eject(Place::SdCard)]);
        // Not ejected: the page says why, and the card stays.
        assert!(app.ejected(Place::SdCard, Err("the file manager writes to the card".into()), 0).is_empty());
        assert_eq!(app.state.sd_card, Some(UsbDrive::Shown));
        assert!(app.state.place_open(Place::SdCard));
        assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Couldn't eject the microSD card: the file manager writes to the card"));
        assert_eq!(app.state.eject_failure, Some((Place::SdCard, "the file manager writes to the card".into())), "a footnote says why");
        // Trying again clears it; ejected, it can be taken out.
        assert_eq!(app.act(Action::Eject(Place::SdCard), 0), vec![Effect::Eject(Place::SdCard)]);
        assert_eq!(app.state.eject_failure, None);
        app.ejected(Place::SdCard, Ok(()), 0);
        assert_eq!(app.state.sd_card, Some(UsbDrive::Ejected));
        assert!(!app.state.place_open(Place::SdCard), "nothing of it can be read or written");
        assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Ejected — you can take it out"));
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::Eject(Place::SdCard)), "nothing to eject");
        // Taken out and put in again, it is shown and can be ejected again.
        app.set_sd_card(None);
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::Eject(Place::SdCard)));
        app.set_sd_card(Some(UsbDrive::Shown));
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::Eject(Place::SdCard)));
    }

    #[test]
    fn a_card_ejected_is_neither_chosen_from_nor_backed_up_to() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Choose(Place::SdCard), W, H, PPD);
        app.state.card_slot = true;
        app.set_sd_card(Some(UsbDrive::Ejected));
        assert!(!app.state.place_open(Place::SdCard));
        assert_eq!(app.arrive(), Vec::new(), "nothing of it is read");
        assert!(app.frame(&f, &i).hits.iter().all(|h| !matches!(h.action, Action::ChooseEntry(_))), "no entries listed");
        let found = app.find_backups();
        assert_eq!(found, Effect::FindBackups { storage: false, usb: false, card: false }, "no backups looked for on it");
    }

    // dev8.1 (answer В3): a USB drive is ejected from the mount page as the
    // card is, each with a section of its own, and a failure is told under
    // the one that failed.
    #[test]
    fn a_usb_drive_is_ejected_from_the_mount_page_beside_the_card() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Home, W, H, PPD);
        app.state.lang = Lang::En;
        app.state.card_slot = true;
        app.set_sd_card(Some(UsbDrive::Shown));
        tap(&mut app, &f, &i, Action::Open(Screen::Mount));
        app.set_mounts(Ok(Vec::new()));
        assert!(app.frame(&f, &i).hits.iter().all(|h| h.action != Action::Eject(Place::UsbDrive)), "no drive, no section for it");
        app.set_usb_drive(Some(UsbDrive::Shown));
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(hits.contains(&Action::Eject(Place::UsbDrive)) && hits.contains(&Action::Eject(Place::SdCard)), "{hits:?}");
        assert_eq!(tap(&mut app, &f, &i, Action::Eject(Place::UsbDrive)), vec![Effect::Eject(Place::UsbDrive)]);
        assert!(app.ejected(Place::UsbDrive, Err("the file manager writes to the USB drive".into()), 0).is_empty());
        assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Couldn't eject the USB drive: the file manager writes to the USB drive"));
        assert_eq!(app.state.eject_failure, Some((Place::UsbDrive, "the file manager writes to the USB drive".into())));
        assert_eq!((app.state.usb_drive.clone(), app.state.sd_card.clone()), (Some(UsbDrive::Shown), Some(UsbDrive::Shown)), "both stay");
        app.ejected(Place::UsbDrive, Ok(()), 0);
        assert_eq!(app.state.usb_drive, Some(UsbDrive::Ejected));
        assert_eq!(app.state.sd_card, Some(UsbDrive::Shown), "the card is not touched");
        assert!(!app.state.place_open(Place::UsbDrive));
        assert_eq!(app.toast.as_ref().map(|t| t.0.as_str()), Some("Ejected — you can unplug it"));
        let hits: Vec<Action> = app.frame(&f, &i).hits.iter().map(|h| h.action).collect();
        assert!(!hits.contains(&Action::Eject(Place::UsbDrive)) && hits.contains(&Action::Eject(Place::SdCard)), "{hits:?}");
        assert_eq!(app.find_backups(), Effect::FindBackups { storage: false, usb: false, card: true }, "no backups looked for on it");
        app.set_usb_drive(None);
        app.set_usb_drive(Some(UsbDrive::Shown));
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::Eject(Place::UsbDrive)), "plugged in again, it can be ejected again");
    }
}
