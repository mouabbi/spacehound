//! The parts of spacehound that know nothing about the screen: measuring a
//! drive, sorting what is on it into categories, labelling items as junk or
//! unused, finding where the space in a folder really is, and removing things
//! safely. The terminal app and a future desktop app both build on this.

pub mod browse;
pub mod categories;
pub mod classify;
pub mod clean;
pub mod demo;
pub mod drives;
pub mod format;
pub mod layout;
pub mod paths;
pub mod recycle;
pub mod scan;
pub mod sys;

pub use categories::{CategoryId, Tier};
pub use scan::Item;
