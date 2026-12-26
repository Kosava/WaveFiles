//! SlintCommander core: everything that is not drawing pixels.
//!
//! The UI crate owns a [`Workspace`] on the UI thread. Anything that can block
//! (directory reads, copy/move/trash, previews, disk-space queries) runs on a
//! worker thread and reports back through plain `Send` events
//! ([`LoadEvent`], [`JobEvent`], [`PreviewData`]); the UI forwards them to the
//! event loop. Nothing in this crate knows about Slint.

pub mod appmenu;
pub mod apps;
pub mod archive;
pub mod batchrename;
pub mod columns;
pub mod compare;
pub mod entry;
pub mod fmt;
pub mod folder_views;
/// every parser of untrusted input behind one entry point (tests and `fuzz/`)
#[cfg(any(test, feature = "fuzzing"))]
pub mod fuzzing;
pub mod gallery;
pub mod grouping;
pub mod icons;
pub mod jobs;
pub mod loader;
pub mod ops;
pub mod pane;
pub mod paste;
pub mod pathcomp;
pub mod places;
pub mod preview;
pub mod props;
pub mod recent;
pub mod recovery;
pub mod runguard;
pub mod search;
pub mod servers;
pub mod session;
pub mod sort;
pub mod tab;
pub mod thumbs;
pub mod tools;
pub mod trashbin;
pub mod viewer;
pub mod volumes;
pub mod workspace;

pub use entry::{EntryKind, FileEntry};
pub use jobs::{JobEvent, JobHandle, JobOutcome, Op};
pub use loader::{DiskSpace, LoadEvent};
pub use ops::{Progress, UndoRecord};
pub use pane::{Pane, ViewMode};
pub use sort::{SortKey, SortSpec};
pub use tab::Tab;
pub use workspace::{Clipboard, UndoStack, Workspace};
pub mod i18n;
