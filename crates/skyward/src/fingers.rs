//! The fingers on a multitouch protocol B panel, as its events tell them,
//! and the one the pages follow: kept apart from reading the panel, so
//! that traces taken on phones can be played through it.

/// What the kernel keeps of one slot of a multitouch protocol B panel: the
/// tracking id of the finger in it, negative while it is empty, and where
/// that finger, or the last one in it, was.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Contact {
    pub id: i32,
    pub x: i32,
    pub y: i32,
}

/// A change to the finger followed, in the panel's own units.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Raw {
    Down(i32, i32),
    Move(i32, i32),
    Up,
}

/// The fingers on a multitouch protocol B panel, as its events and the
/// kernel's state of each slot tell them, of which one is followed: the
/// first to come down while none is followed, in whichever slot the panel
/// puts it, until it lifts. Panels number slots as they please: some put
/// a lone finger in slot 1 or 2, after one far across the screen lifted;
/// a finger beside the one followed is not followed.
#[derive(Debug)]
pub struct Fingers {
    pub slots: Vec<Contact>,
    /// The slot the events coming in are for; none while the panel names
    /// one beyond those it reported having.
    slot: Option<usize>,
    /// The slots a finger came down in since the last report.
    began: Vec<usize>,
    /// The finger followed, by its slot and tracking id, as of the last
    /// report.
    followed: Option<(usize, i32)>,
    /// A finger already down is followed at the next report: the state was
    /// read back, as at the start or after the kernel dropped events.
    adopt: bool,
    moved: bool,
}

impl Fingers {
    pub fn new(slots: usize) -> Fingers {
        Fingers {
            slots: vec![Contact { id: -1, x: 0, y: 0 }; slots.max(1)],
            slot: Some(0),
            began: Vec::new(),
            followed: None,
            adopt: true,
            moved: false,
        }
    }

    /// Take in the state the kernel holds: the slot events go to, and each
    /// slot's tracking id and position.
    pub fn resync(&mut self, slot: i32, ids: &[i32], xs: &[i32], ys: &[i32]) {
        for (k, c) in self.slots.iter_mut().enumerate() {
            *c = Contact { id: ids.get(k).copied().unwrap_or(-1), x: xs.get(k).copied().unwrap_or(0), y: ys.get(k).copied().unwrap_or(0) };
        }
        self.slot = usize::try_from(slot).ok().filter(|&s| s < self.slots.len());
        self.began.clear();
        self.adopt = true;
        self.moved = true;
    }

    pub fn set_slot(&mut self, value: i32) {
        self.slot = usize::try_from(value).ok().filter(|&s| s < self.slots.len());
    }

    pub fn set_tracking(&mut self, value: i32) {
        let Some(s) = self.slot else { return };
        self.slots[s].id = value;
        if value >= 0 && !self.began.contains(&s) {
            self.began.push(s);
        }
    }

    pub fn set_position(&mut self, x: Option<i32>, y: Option<i32>) {
        let Some(s) = self.slot else { return };
        let c = &mut self.slots[s];
        if let Some(x) = x {
            c.x = x;
        }
        if let Some(y) = y {
            c.y = y;
        }
        if self.followed.is_some_and(|(f, _)| f == s) {
            self.moved = true;
        }
    }

    /// A report ends a frame: what it changed for the finger followed.
    pub fn report(&mut self) -> Vec<Raw> {
        let was = self.followed;
        // The finger followed lifted, or another took its slot.
        if let Some((s, id)) = self.followed
            && self.slots[s].id != id
        {
            self.followed = None;
        }
        if self.followed.is_none() {
            let came = self.began.iter().copied().filter(|&s| self.slots[s].id >= 0).min();
            let down = || self.slots.iter().position(|c| c.id >= 0);
            let pick = came.or_else(|| if self.adopt { down() } else { None });
            self.followed = pick.map(|s| (s, self.slots[s].id));
        }
        self.began.clear();
        self.adopt = false;
        let moved = std::mem::take(&mut self.moved);
        let at = |(s, _): (usize, i32)| (self.slots[s].x, self.slots[s].y);
        match (was, self.followed) {
            (None, Some(now)) => vec![Raw::Down(at(now).0, at(now).1)],
            (Some(before), Some(now)) if before == now => {
                if moved {
                    vec![Raw::Move(at(now).0, at(now).1)]
                } else {
                    Vec::new()
                }
            }
            (Some(_), Some(now)) => vec![Raw::Up, Raw::Down(at(now).0, at(now).1)],
            (Some(_), None) => vec![Raw::Up],
            (None, None) => Vec::new(),
        }
    }

    /// The slot of the finger followed.
    pub fn followed_slot(&self) -> Option<usize> {
        self.followed.map(|(s, _)| s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Feed `getevent -lt` lines to `fingers`, as the panel's events would
    /// come in: what the reports change for the finger followed, each with
    /// the time of its report and the slot followed then.
    fn replay(fingers: &mut Fingers, trace: &str) -> Vec<(String, Raw, Option<usize>)> {
        let mut out = Vec::new();
        for line in trace.lines() {
            let Some((time, rest)) = line.trim_start_matches('[').split_once(']') else { continue };
            let words: Vec<&str> = rest.split_whitespace().collect();
            let [kind, code, value] = words[..] else { continue };
            let value = u32::from_str_radix(value, 16).map(|v| v as i32).unwrap_or(0);
            match (kind, code) {
                ("EV_ABS", "ABS_MT_SLOT") => fingers.set_slot(value),
                ("EV_ABS", "ABS_MT_TRACKING_ID") => fingers.set_tracking(value),
                ("EV_ABS", "ABS_MT_POSITION_X") => fingers.set_position(Some(value), None),
                ("EV_ABS", "ABS_MT_POSITION_Y") => fingers.set_position(None, Some(value)),
                ("EV_SYN", "SYN_REPORT") => {
                    for raw in fingers.report() {
                        out.push((time.trim().to_string(), raw, fingers.followed_slot()));
                    }
                }
                _ => {}
            }
        }
        out
    }

    fn downs(changes: &[(String, Raw, Option<usize>)]) -> Vec<(&str, i32, i32, usize)> {
        changes
            .iter()
            .filter_map(|(t, raw, slot)| match raw {
                Raw::Down(x, y) => Some((t.as_str(), *x, *y, slot.expect("a finger down is followed"))),
                _ => None,
            })
            .collect()
    }

    /// The FP6's ESWIN panel, as dev2 traced it: one finger at a time, put
    /// in slot 0, then 1 after a jump across the screen, back in 0, then
    /// in 2. Slot 0 alone saw 2 of these 10 touches.
    const FP6: &str = include_str!("../testdata/fp6-touch-slots.log");

    #[test]
    fn a_lone_finger_is_followed_in_whichever_slot_the_panel_puts_it() {
        let mut fingers = Fingers::new(10);
        fingers.resync(0, &[-1; 10], &[0; 10], &[0; 10]);
        let changes = replay(&mut fingers, FP6);
        let downs = downs(&changes);
        let ups = changes.iter().filter(|(_, raw, _)| *raw == Raw::Up).count();
        assert_eq!((downs.len(), ups), (10, 10), "every touch comes down and lifts: {changes:?}");
        let slots: Vec<usize> = downs.iter().map(|d| d.3).collect();
        assert_eq!(slots, [0, 1, 1, 1, 1, 1, 1, 1, 0, 2]);
        assert_eq!(downs[1], ("1343.853395", 0x61, 0xc9, 1), "the finger the panel moved to slot 1");
        assert_eq!(downs[9], ("1363.987652", 0x1c9, 0x280, 2), "the finger the panel moved to slot 2");
        // The touch at 1346.97 lands where the last one in slot 1 lifted,
        // and the kernel gives it no position: it is where that one was.
        assert_eq!(downs[6], ("1346.971695", 95, 209, 1), "a touch without a position of its own");
    }

    /// What a frame tells of one slot: the slot, the tracking id it is
    /// given, if any (`i32::MIN` for none), and where its finger is, if it
    /// says.
    type Told = (i32, i32, Option<(i32, i32)>);

    #[test]
    fn a_finger_beside_the_one_followed_is_left_alone() {
        let mut f = Fingers::new(10);
        f.resync(0, &[-1; 10], &[0; 10], &[0; 10]);
        let mut tell = |events: &[Told]| {
            for &(slot, id, at) in events {
                f.set_slot(slot);
                if id != i32::MIN {
                    f.set_tracking(id);
                }
                if let Some((x, y)) = at {
                    f.set_position(Some(x), Some(y));
                }
            }
            f.report()
        };
        assert_eq!(tell(&[(1, 7, Some((10, 20)))]), [Raw::Down(10, 20)], "the first finger, in slot 1");
        assert_eq!(tell(&[(0, 8, Some((500, 600)))]), [], "a second finger, in slot 0, is not followed");
        assert_eq!(tell(&[(0, i32::MIN, Some((510, 610)))]), [], "nor its moves");
        assert_eq!(tell(&[(1, i32::MIN, Some((11, 22)))]), [Raw::Move(11, 22)]);
        assert_eq!(tell(&[(1, -1, None)]), [Raw::Up], "the first lifts");
        assert_eq!(tell(&[(0, i32::MIN, Some((520, 620)))]), [], "the one still down is not taken up mid-way");
        assert_eq!(tell(&[(0, -1, None)]), []);
        assert_eq!(tell(&[(3, 9, Some((1, 2)))]), [Raw::Down(1, 2)], "the next finger down is followed again");
    }

    #[test]
    fn a_new_finger_in_the_slot_followed_lifts_the_old_one_first() {
        let mut f = Fingers::new(4);
        f.resync(0, &[-1; 4], &[0; 4], &[0; 4]);
        f.set_tracking(5);
        f.set_position(Some(1), Some(1));
        assert_eq!(f.report(), [Raw::Down(1, 1)]);
        f.set_tracking(6);
        f.set_position(Some(9), Some(9));
        assert_eq!(f.report(), [Raw::Up, Raw::Down(9, 9)]);
    }

    #[test]
    fn a_finger_down_when_the_state_is_read_back_is_followed() {
        let mut f = Fingers::new(4);
        f.resync(2, &[-1, -1, 4, -1], &[0, 0, 30, 0], &[0, 0, 40, 0]);
        assert_eq!(f.report(), [Raw::Down(30, 40)], "as at the start, or after dropped events");
        f.resync(2, &[-1, -1, 4, -1], &[0, 0, 33, 0], &[0, 0, 44, 0]);
        assert_eq!(f.report(), [Raw::Move(33, 44)], "the same finger, read back after a drop, moved");
        f.resync(2, &[-1; 4], &[0; 4], &[0; 4]);
        assert_eq!(f.report(), [Raw::Up], "it lifted while events were dropped");
    }

    #[test]
    fn a_slot_beyond_those_the_panel_has_is_ignored() {
        let mut f = Fingers::new(2);
        f.resync(0, &[-1; 2], &[0; 2], &[0; 2]);
        f.set_slot(7);
        f.set_tracking(3);
        f.set_position(Some(5), Some(5));
        assert_eq!(f.report(), []);
        f.set_slot(1);
        f.set_tracking(4);
        f.set_position(Some(6), Some(6));
        assert_eq!(f.report(), [Raw::Down(6, 6)]);
    }

    /// A whole trace, where one is given: `SKYWARD_TOUCH_TRACE=… cargo test`.
    #[test]
    fn a_whole_trace_given_comes_down_and_lifts_as_often_as_it_touches() {
        let Ok(path) = std::env::var("SKYWARD_TOUCH_TRACE") else { return };
        let trace = std::fs::read_to_string(&path).unwrap();
        let mut f = Fingers::new(10);
        f.resync(0, &[-1; 10], &[0; 10], &[0; 10]);
        let changes = replay(&mut f, &trace);
        let touches = trace.lines().filter(|l| l.contains("ABS_MT_TRACKING_ID") && !l.contains("ffffffff")).count();
        let downs = downs(&changes);
        let ups = changes.iter().filter(|(_, raw, _)| *raw == Raw::Up).count();
        let mut slots = std::collections::BTreeMap::new();
        for d in &downs {
            *slots.entry(d.3).or_insert(0) += 1;
        }
        eprintln!("{path}: {touches} touches, {} followed down, {ups} up, by slot {slots:?}", downs.len());
        assert_eq!((downs.len(), ups), (touches, touches));
    }
}
