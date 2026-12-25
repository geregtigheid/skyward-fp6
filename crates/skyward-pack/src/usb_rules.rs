//! The port's init rules run on a model of init, of the gadget's configfs
//! and of the programs behind its functions (dev8.3): the stock recovery's
//! rules with file transfer's, through the ways the port goes on the
//! phone. What the kernel does is modelled as its sources say
//! (drivers/usb/gadget/configfs.c, function/f_fs.c, Linux 6.1): binding
//! a bound gadget is refused as busy, and one a function of which has no
//! descriptors fails; unbinding one bound to nothing is refused as no
//! device; taking a function out of a bound configuration unbinds it
//! first; a FunctionFS function whose program closes it unbinds the
//! gadget it is bound in. The model is checked against the phone: run
//! with dev8.2's rules, it fails as the phone's log did.

use std::collections::{BTreeMap, BTreeSet};

/// The stock recovery's USB rules, and file transfer's now and in dev8.2.
const STOCK: &str = include_str!("stock_usb.rc");
const MTP: &str = include_str!("mtp.rc");
const MTP_DEV82: &str = include_str!("mtp.dev8.2.rc");

const GADGET: &str = "/config/usb_gadget/g1";
const CONTROLLER: &str = "a600000.dwc3";

/// One `on` block: the event it waits for, if any, the properties it
/// needs, and its commands.
#[derive(Debug)]
struct Action {
    event: Option<String>,
    needs: Vec<(String, String)>,
    commands: Vec<String>,
}

fn parse(rc: &str) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut current: Option<Action> = None;
    for line in rc.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('#') {
            continue;
        }
        if let Some(triggers) = trimmed.strip_prefix("on ") {
            actions.extend(current.take());
            let mut action = Action { event: None, needs: Vec::new(), commands: Vec::new() };
            for t in triggers.split("&&").map(str::trim) {
                match t.strip_prefix("property:") {
                    Some(p) => {
                        let (k, v) = p.split_once('=').expect("a property trigger has a value");
                        action.needs.push((k.into(), v.into()));
                    }
                    None => action.event = Some(t.into()),
                }
            }
            current = Some(action);
        } else if trimmed.is_empty() || !line.starts_with(' ') {
            actions.extend(current.take());
        } else if let Some(a) = current.as_mut() {
            a.commands.push(trimmed.into());
        }
    }
    actions.extend(current);
    actions
}

/// The phone's port as the model has it.
struct Port {
    actions: Vec<Action>,
    props: BTreeMap<String, String>,
    /// The configuration's links, by name: f1, f2.
    links: BTreeMap<String, String>,
    /// The controller the gadget is bound to.
    bound: bool,
    /// The functions whose program has written their descriptors.
    ready: BTreeSet<String>,
    /// What init logged as failed, as the phone logs it.
    failed: Vec<String>,
}

impl Port {
    fn new(rules: &[&str]) -> Port {
        let actions = rules.iter().flat_map(|r| parse(r)).collect();
        let mut props = BTreeMap::new();
        for (k, v) in [("sys.usb.configfs", "1"), ("sys.usb.controller", CONTROLLER), ("sys.usb.config_disable", "0")] {
            props.insert(k.to_string(), v.to_string());
        }
        Port { actions, props, links: BTreeMap::new(), bound: false, ready: BTreeSet::new(), failed: Vec::new() }
    }

    fn prop(&self, k: &str) -> &str {
        self.props.get(k).map_or("", String::as_str)
    }

    fn holds(&self, needs: &[(String, String)]) -> bool {
        needs.iter().all(|(k, v)| v == "*" && !self.prop(k).is_empty() || self.prop(k) == v)
    }

    /// The event `name`, as init triggers it.
    fn event(&mut self, name: &str) {
        let queued: Vec<usize> = (0..self.actions.len()).filter(|&k| self.actions[k].event.as_deref() == Some(name) && self.holds(&self.actions[k].needs)).collect();
        self.run(queued);
    }

    /// A property set, by a program or by init: the actions it completes
    /// run, in the order they are written, each to its end.
    fn setprop(&mut self, k: &str, v: &str) {
        self.props.insert(k.into(), v.into());
        let queued: Vec<usize> = (0..self.actions.len())
            .filter(|&a| self.actions[a].event.is_none() && self.actions[a].needs.iter().any(|(n, _)| n == k) && self.holds(&self.actions[a].needs))
            .collect();
        self.run(queued);
    }

    fn run(&mut self, queued: Vec<usize>) {
        for a in queued {
            for c in self.actions[a].commands.clone() {
                self.command(&c);
            }
        }
    }

    fn expand(&self, s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(at) = rest.find("${") {
            out.push_str(&rest[..at]);
            let end = rest[at..].find('}').expect("closed") + at;
            out.push_str(self.prop(&rest[at + 2..end]));
            rest = &rest[end + 1..];
        }
        out.push_str(rest);
        out.trim_matches('"').to_string()
    }

    fn command(&mut self, c: &str) {
        let words: Vec<&str> = c.split_whitespace().collect();
        let link = |p: &str| p.strip_prefix(&format!("{GADGET}/configs/b.1/")).map(str::to_string);
        match words[..] {
            ["write", path, ref value @ ..] if path == format!("{GADGET}/UDC") => {
                let value = self.expand(&value.join(" "));
                if value == "none" {
                    if !self.bound {
                        self.failed.push("write UDC none: No such device".into());
                    }
                    self.bound = false;
                } else if self.bound {
                    self.failed.push("write UDC: Device or resource busy".into());
                } else if self.links.values().any(|f| !self.ready.contains(f)) {
                    self.failed.push("write UDC: a function has no descriptors (-19)".into());
                } else {
                    self.bound = true;
                }
            }
            ["symlink", function, path] if link(path).is_some() => {
                let name = link(path).unwrap();
                let function = function.rsplit('/').next().unwrap().to_string();
                match self.links.entry(name) {
                    std::collections::btree_map::Entry::Occupied(e) => self.failed.push(format!("symlink {}: File exists", e.key())),
                    std::collections::btree_map::Entry::Vacant(e) => {
                        e.insert(function);
                    }
                }
            }
            ["rm", path] if link(path).is_some() => {
                let name = link(path).unwrap();
                if self.links.remove(&name).is_none() {
                    self.failed.push(format!("rm {name}: No such file or directory"));
                } else {
                    // Taken out of a bound configuration, the gadget unbinds.
                    self.bound = false;
                }
            }
            ["setprop", k, v] => {
                let v = self.expand(v);
                self.setprop(k, &v);
            }
            ["start", "adbd"] => self.ready_again("ffs.adb", "sys.usb.ffs.ready"),
            ["start", "fastbootd"] => self.ready_again("ffs.fastboot", "sys.usb.ffs.ready"),
            ["stop", "adbd"] => self.closed("ffs.adb"),
            ["stop", "fastbootd"] => self.closed("ffs.fastboot"),
            _ => {}
        }
    }

    /// The program behind `function` closes it: bound in the gadget, the
    /// gadget unbinds.
    fn closed(&mut self, function: &str) {
        if self.ready.remove(function) && self.bound && self.links.values().any(|f| f == function) {
            self.bound = false;
        }
    }

    /// The program behind `function` opens it again and writes its
    /// descriptors, as adbd does once the port drops, and says so.
    fn ready_again(&mut self, function: &str, prop: &str) {
        self.closed(function);
        self.ready.insert(function.into());
        self.setprop(prop, "1");
    }

    /// Skyward asks init for `config`, as skyward_sys::usb::set does; init
    /// has it in place once the state says so.
    fn set(&mut self, config: &str) {
        self.setprop("sys.usb.config", config);
        assert_eq!(self.prop("sys.usb.state"), config, "the port reached {config}; failed: {:?}", self.failed);
    }

    /// The port through "none" to `config`, as skyward_sys::usb::switch.
    fn switch(&mut self, config: &str) {
        self.set("none");
        self.set(config);
    }

    /// The phone boots and the recovery starts, as main.rs starts it, with
    /// file transfer on.
    fn boot(&mut self) {
        self.event("fs");
        self.recovery_starts();
    }

    /// The recovery starts: a port left with a function of its own is
    /// cleared, as main.rs clears it with the rules given, then adb, then
    /// file transfer beside it once its descriptors are written.
    fn recovery_starts(&mut self) {
        let state = self.prop("sys.usb.state").to_string();
        if state != "adb" && !state.is_empty() && state != "none" {
            let through = if self.actions.iter().any(|a| a.needs.iter().any(|(k, v)| k == "sys.usb.config" && v == "unbound")) && !self.bound { "unbound" } else { "none" };
            self.set(through);
        }
        self.setprop("sys.usb.config", "adb");
        self.ready.insert("ffs.mtp".into());
        self.setprop("sys.usb.ffs.mtp.ready", "1");
        self.switch("mtp,adb");
    }

    /// The computer resets the port, as libmtp does as it lets the phone
    /// go: adbd opens its function again.
    fn reset(&mut self) {
        self.ready_again("ffs.adb", "sys.usb.ffs.ready");
    }

    /// The recovery stops: on a panic its hook takes file transfer's
    /// readiness back first; killed, nothing does. Its function closes,
    /// adbd opens its own again as the port drops, init sees the recovery
    /// gone and starts it again.
    fn recovery_stops(&mut self, panicked: bool) {
        if panicked {
            self.setprop("sys.usb.ffs.mtp.ready", "0");
        }
        self.closed("ffs.mtp");
        self.reset();
        self.setprop("init.svc.recovery", "restarting");
        self.setprop("init.svc.recovery", "running");
        self.recovery_starts();
    }

    fn serving(&self) -> bool {
        self.bound && self.prop("sys.usb.state") == "mtp,adb" && self.links.get("f1").map(String::as_str) == Some("ffs.mtp") && self.links.get("f2").map(String::as_str) == Some("ffs.adb")
    }

    fn take_failed(&mut self) -> Vec<String> {
        std::mem::take(&mut self.failed)
    }
}

/// The model fails as the phone did with dev8.2's rules: the second
/// function taken away at the first switch though only adb's was there,
/// both linked again as each eject reset the port, the gadget unbound
/// again after a panic, and bound again over a recovery killed (dev8.2
/// acceptance B3, B7, G, K).
#[test]
fn the_rules_of_dev8_2_fail_as_the_phone_logged() {
    let mut port = Port::new(&[STOCK, MTP_DEV82]);
    port.boot();
    assert!(port.serving());
    assert_eq!(port.take_failed(), ["rm f2: No such file or directory"], "every start");
    port.reset();
    assert!(port.serving());
    assert_eq!(port.take_failed(), ["symlink f1: File exists", "symlink f2: File exists"], "every eject on the computer");
    port.recovery_stops(true);
    assert!(port.serving());
    assert_eq!(port.take_failed(), ["write UDC none: No such device", "rm f2: No such file or directory"], "a panic");
    port.recovery_stops(false);
    assert!(port.serving());
    assert_eq!(
        port.take_failed(),
        [
            "symlink f1: File exists",
            "symlink f2: File exists",
            "write UDC: a function has no descriptors (-19)",
            "write UDC none: No such device",
            "rm f2: No such file or directory"
        ],
        "a recovery killed"
    );
}

/// dev8.3: the port goes every way it goes on the phone with nothing
/// failed, serving file transfer and adb at the end of each.
#[test]
fn the_port_goes_every_way_without_a_failed_step() {
    let mut port = Port::new(&[STOCK, MTP]);
    port.boot();
    assert!(port.serving());
    assert!(port.take_failed().is_empty(), "a start");
    for _ in 0..3 {
        port.reset();
        assert!(port.serving());
    }
    assert!(port.take_failed().is_empty(), "ejects on the computer");
    // File transfer off and on again, and fastboot and back.
    port.switch("adb");
    assert!(port.bound && port.links.len() == 1 && port.links["f1"] == "ffs.adb");
    port.switch("mtp,adb");
    port.switch("fastboot");
    assert!(port.bound && port.links.len() == 1 && port.links["f1"] == "ffs.fastboot");
    port.switch("mtp,adb");
    assert!(port.serving());
    assert!(port.take_failed().is_empty(), "the port's own switches");
    port.recovery_stops(true);
    assert!(port.serving());
    assert!(port.take_failed().is_empty(), "a panic");
    for _ in 0..2 {
        port.reset();
    }
    assert!(port.serving() && port.take_failed().is_empty());
}

/// dev8.3: a recovery killed leaves file transfer marked ready until init
/// sees it gone, and adbd is ready again before that: init binds the
/// gadget once over a function nothing serves, which the kernel refuses.
/// That one refusal stays; the recovery started again clears the port
/// without another and serves both functions.
#[test]
fn a_recovery_killed_leaves_one_refused_bind_and_the_port_serves_again() {
    let mut port = Port::new(&[STOCK, MTP]);
    port.boot();
    port.take_failed();
    port.recovery_stops(false);
    assert!(port.serving());
    assert_eq!(port.take_failed(), ["write UDC: a function has no descriptors (-19)"]);
    port.reset();
    assert!(port.serving() && port.take_failed().is_empty());
}

#[test]
fn every_rule_of_file_transfer_parses_into_known_commands() {
    let actions = parse(MTP);
    assert_eq!(actions.len(), 8);
    for a in &actions {
        for c in &a.commands {
            let verb = c.split_whitespace().next().unwrap();
            assert!(["mkdir", "mount", "setprop", "start", "stop", "write", "symlink", "rm"].contains(&verb), "{c}");
        }
    }
}
