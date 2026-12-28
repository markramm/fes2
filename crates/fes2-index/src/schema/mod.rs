//! The index database itself: its tables, the connection that owns them, and upgrades between
//! versions.

pub mod ddl;
pub(crate) mod sql;
pub(crate) mod upgrade;
