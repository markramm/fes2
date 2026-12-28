//! A relation declared in `kb.yaml`: its inverse, its shape as a graph and its part in epistemic status.

use super::EpistemicRole;
use serde::{Deserialize, Serialize};

/// Graph topology invariant for a declared relation (ADR-0007 §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelationTopology {
    /// Strict rooted tree/forest with declared `parent` polarity (`dst` or `src`) and zero cycles.
    Tree,
    /// Directed acyclic graph (multi-parent diamonds allowed, zero cycles).
    Dag,
    /// General directed network (cycles allowed).
    Network,
    /// Symmetric relation (cycles allowed; `inverse == relation_name` default).
    Symmetric,
}

impl RelationTopology {
    /// Returns lowercase wire/SQL identifier for this topology.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Tree => "tree",
            Self::Dag => "dag",
            Self::Network => "network",
            Self::Symmetric => "symmetric",
        }
    }
}

/// Parent direction for `topology: tree` relations (`ADR-0007` §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TreeParent {
    /// Child points to parent (`src -> dst`, e.g. `subtask_of`, `parent_org`): `out-degree <= 1`.
    Dst,
    /// Parent points to children (`src -> dst`, e.g. `subsidiaries`): `in-degree <= 1`.
    Src,
}

impl TreeParent {
    /// Returns lowercase wire/SQL identifier for tree parent direction.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Dst => "dst",
            Self::Src => "src",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelationSpec {
    pub inverse: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epistemic_role: Option<EpistemicRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<RelationTopology>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<TreeParent>,
}

impl RelationSpec {
    /// Resolves explicit `epistemic_role` or infers standard truth-functional conventions.
    pub fn effective_epistemic_role(&self, relation_name: &str) -> Option<EpistemicRole> {
        self.epistemic_role
            .or_else(|| crate::schema::compat::default_epistemic_role(relation_name))
    }

    /// Resolves explicit `topology`, or the default: `symmetric` if `inverse == name`, else
    /// `network`. See ADR-0007 §3.
    pub fn effective_topology(&self, relation_name: &str) -> RelationTopology {
        if let Some(explicit) = self.topology {
            return explicit;
        }
        if self.inverse == relation_name {
            RelationTopology::Symmetric
        } else {
            RelationTopology::Network
        }
    }
}
