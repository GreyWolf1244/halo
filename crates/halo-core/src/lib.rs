//! Halo core: everything in the dictation pipeline that doesn't touch the OS
//! or a model. Pure functions, unit-tested on any platform.
//!
//! - [`text`]: voice commands, fillers, dictionary replacements, snippets,
//!   custom-vocabulary correction, the punctuation/grammar check pass,
//!   search-box text, word diff.
//! - [`field`]: decides how to insert into the focused control (search box,
//!   Google Docs, normal field) from what UI Automation reported.
//! - [`voice`]: speaker-embedding math (cosine match, centroid adaptation).
//! - [`stats`]: totals, WPM, time saved, streaks and the charts' data.

pub mod field;
pub mod focus;
pub mod stats;
pub mod text;
pub mod voice;
