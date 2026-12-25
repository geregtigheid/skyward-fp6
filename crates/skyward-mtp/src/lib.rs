//! Media Transfer Protocol: the phone's internal storage and the card in its
//! slot on a computer over USB, each a storage of its own, the way the stock
//! system offers them.

pub mod codes;
pub mod dataset;
pub mod format;
pub mod responder;
pub mod store;
pub mod time;

// The service and the port are the phone's; the tests run the session on
// the computer as well, over a computer of their own (dev8.4).
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod service;
#[cfg(any(target_os = "android", test))]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
mod usb;

pub use responder::{Device, Leases, Slot, Storage};
#[cfg(target_os = "android")]
pub use service::{Service, Unrested};
