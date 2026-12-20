//! Persistent B-Tree `SumTree` Rope, `O(1)` lock-free snapshots, and logical `Anchor` core for OneText.

mod anchor;
mod buffer;
mod summary;
mod tree;

pub use anchor::{Anchor, Bias, EditPatch};
pub use buffer::{Buffer, BufferSnapshot};
pub use summary::{Point, TextSummary, Utf16Point};
pub use tree::Rope;
