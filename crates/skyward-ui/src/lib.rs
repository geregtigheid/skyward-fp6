/// Whether this build updates Skyward from its releases on GitHub. The FP6
/// build does not: the update page is offered nowhere, asking GitHub and
/// writing a build are refused at every step, and nothing turns it on
/// but building with the `self-update` feature.
pub const SELF_UPDATE: bool = cfg!(feature = "self-update");

pub mod app;
pub mod boot;
pub mod canvas;
pub mod charge;
pub mod color;
pub mod editor;
pub mod files;
pub mod fling;
pub mod fmt;
pub mod focus;
pub mod font;
pub mod geom;
pub mod glow;
pub mod icons;
pub mod lang;
pub mod motion;
pub mod pages;
pub mod search;
pub mod settings;
pub mod sprite;
pub mod surface;
pub mod term;
pub(crate) mod texts;
pub mod theme;
pub mod widgets;

pub use app::App;
pub use canvas::Canvas;
pub use color::Rgba;
pub use font::Fonts;
pub use lang::Lang;
pub use pages::Ctx;
pub use surface::Surface;
pub use theme::Theme;
