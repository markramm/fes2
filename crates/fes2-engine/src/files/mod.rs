//! Filesystem primitives: atomic writes, safe tree copies and the per-KB write lock.

pub(crate) mod atomic;
pub(crate) mod copy;
pub(crate) mod lock;
