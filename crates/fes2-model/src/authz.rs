//! Who may do what to a KB: the capability an operation needs, the set of KBs a read may touch,
//! and each KB's storage kind and retention policy.

use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Verb-scoped capability required to perform an operation on a collection (ADR-0010 §2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
    Read,
    Claim,
    #[serde(rename = "meta:append")]
    MetaAppend,
    Write,
    #[serde(rename = "transition:approve")]
    TransitionApprove,
    Admin,
}

impl Capability {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::Claim => "claim",
            Self::MetaAppend => "meta:append",
            Self::Write => "write",
            Self::TransitionApprove => "transition:approve",
            Self::Admin => "admin",
        }
    }
}

/// Authorized set of collections (`kb` names) passed into every `fes2-index` query/read seam (ADR-0010 §3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadScope {
    kbs: BTreeSet<String>,
}

impl ReadScope {
    pub fn from_kbs<I, S>(kbs: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            kbs: kbs.into_iter().map(Into::into).collect(),
        }
    }

    pub fn contains(&self, kb: &str) -> bool {
        self.kbs.contains(kb)
    }

    pub fn kbs(&self) -> Vec<String> {
        self.kbs.iter().cloned().collect()
    }

    pub fn is_empty(&self) -> bool {
        self.kbs.is_empty()
    }
}

/// Per-collection storage backend selector declared in `.fes2-library.toml` (ADR-0009 §2, ADR-0010 §1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StorageKind {
    #[default]
    MarkdownDir,
    Sqlite,
    LogStream,
}

impl StorageKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MarkdownDir => "markdown_dir",
            Self::Sqlite => "sqlite",
            Self::LogStream => "log_stream",
        }
    }
}

/// Per-collection retention lifecycle policy (ADR-0010 §1).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionPolicy {
    #[default]
    Permanent,
    TtlDays(u32),
}

impl RetentionPolicy {
    pub fn is_ephemeral(self) -> bool {
        matches!(self, Self::TtlDays(_))
    }
}
