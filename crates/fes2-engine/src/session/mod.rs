//! Routes a [`Request`](fes2_model::Request) to the operation that runs it, in a warm read or write session.

pub(crate) mod dispatch;
pub(crate) mod scope;
