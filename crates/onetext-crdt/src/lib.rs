//! Pure-Rust run-compressed Tree-Fugue CRDT engine for OneText real-time collaboration.
//!
//! Features:
//! - Run-compressed arena storage (zero heap-node explosion for large initial documents or fast typing).
//! - 100% iterative tree traversals (immune to stack overflow on adversarial edit chains).
//! - Deterministic non-interleaving convergence under arbitrary concurrent, duplicated, or out-of-order delivery.
//! - Immutable cross-replica [`CrdtAnchor`] positioning even across tombstones.
//! - Per-replica collaborative undo/redo (`Ctrl+Z` reverts only your own edits).

mod doc;
mod id;
mod op;
mod undo;

pub use doc::CrdtDoc;
pub use id::{AnchorBias, CrdtAnchor, OpId, ReplicaId, SEED_REPLICA, Side, VersionVector, random_replica_id};
pub use op::{CrdtOp, LocalUndoAtom, TextPatch};
pub use undo::{CollabUndoManager, UndoKind};
