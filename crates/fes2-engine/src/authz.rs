//! Authorization seam: an [`Authorizer`] decides, and [`ScopedLibrary`] is the library as one principal may see it.

use crate::library::{KbHandle, LibraryContext};
use fes2_model::{AuthMode, Capability, ErrorCode, FesError, Principal, ReadScope, UnreadableKb};
use std::path::Path;

/// Authorization seam deciding whether `principal` holds `capability` on collection `kb` (ADR-0010 §3).
pub trait Authorizer: Send + Sync {
    fn permits(&self, principal: &Principal, kb: &str, capability: Capability) -> bool;
}

/// Default local single-user policy permitting every operation on every collection.
#[derive(Debug, Default, Clone, Copy)]
pub struct AllowAllAuthorizer;

impl Authorizer for AllowAllAuthorizer {
    fn permits(&self, _principal: &Principal, _kb: &str, _capability: Capability) -> bool {
        true
    }
}

/// Capability-scoped view of a `LibraryContext` bound to one `(Principal, Authorizer)` pair.
pub struct ScopedLibrary<'a> {
    ctx: &'a LibraryContext,
    principal: &'a Principal,
    auth: &'a dyn Authorizer,
}

impl<'a> ScopedLibrary<'a> {
    pub fn new(
        ctx: &'a LibraryContext,
        principal: &'a Principal,
        auth: &'a dyn Authorizer,
    ) -> Self {
        Self {
            ctx,
            principal,
            auth,
        }
    }

    pub fn library_name(&self) -> &str {
        &self.ctx.library_name
    }

    pub fn cache_db_path(&self) -> &Path {
        &self.ctx.cache_db_path
    }

    pub fn principal(&self) -> &Principal {
        self.principal
    }

    pub fn archives(
        &self,
    ) -> std::collections::BTreeMap<String, &'a crate::library::archives::ConfiguredArchiveRoot>
    {
        self.ctx
            .archives()
            .iter()
            .filter(|(_, root)| {
                root.owner_kb
                    .as_deref()
                    .is_none_or(|owner| self.permits(owner, Capability::Read))
            })
            .map(|(k, v)| (k.clone(), v))
            .collect()
    }

    pub fn archive(
        &self,
        name: &str,
    ) -> Option<&'a crate::library::archives::ConfiguredArchiveRoot> {
        self.ctx.archive(name).filter(|root| {
            root.owner_kb
                .as_deref()
                .is_none_or(|owner| self.permits(owner, Capability::Read))
        })
    }

    /// Returns archive roots accessible to `kb_name`: library-level roots plus `kb_name`'s own
    /// `kb.yaml` roots (never another KB's `kb.yaml` roots, and requiring `Read` on `kb_name`).
    pub fn archives_for_kb(
        &self,
        kb_name: &str,
    ) -> std::collections::BTreeMap<String, &'a crate::library::archives::ConfiguredArchiveRoot>
    {
        let mut out = std::collections::BTreeMap::new();
        if !self.permits(kb_name, Capability::Read) {
            return out;
        }
        for (name, root) in self.ctx.archives() {
            if root.owner_kb.is_none() {
                out.insert(name.clone(), root);
            }
        }
        if let Some(owned) = self.ctx.kb_archives(kb_name) {
            for (name, root) in owned {
                if root.owner_kb.as_deref() == Some(kb_name) {
                    out.entry(name.clone()).or_insert(root);
                }
            }
        }
        out
    }

    /// Resolves a named archive root accessible to `kb_name` (library-level or owned by `kb_name`).
    pub fn archive_for_kb(
        &self,
        kb_name: &str,
        name: &str,
    ) -> Option<&'a crate::library::archives::ConfiguredArchiveRoot> {
        if !self.permits(kb_name, Capability::Read) {
            return None;
        }
        if let Some(root) = self.ctx.archive(name).filter(|r| r.owner_kb.is_none()) {
            return Some(root);
        }
        self.ctx
            .kb_archives(kb_name)
            .and_then(|owned| owned.get(name))
            .filter(|r| r.owner_kb.as_deref() == Some(kb_name))
    }

    pub fn permits(&self, kb: &str, cap: Capability) -> bool {
        if cap != Capability::Read
            && self
                .ctx
                .resolve_kb(Some(kb))
                .is_ok_and(KbHandle::is_read_only)
        {
            return false;
        }
        self.auth.permits(self.principal, kb, cap)
    }

    pub fn read_scope(&self) -> ReadScope {
        ReadScope::from_kbs(
            self.authorized_handles(Capability::Read)
                .into_iter()
                .map(KbHandle::name),
        )
    }

    /// Returns every KB name registered in the library (readable and unreadable, regardless of
    /// principal read scope) for internal policy checks such as cross-KB self-citation rejection.
    pub fn all_library_kb_names(&self) -> Vec<String> {
        let mut names: std::collections::BTreeSet<String> =
            self.ctx.kb_names().into_iter().collect();
        for unreadable in self.ctx.unreadable_kbs() {
            names.insert(unreadable.kb.clone());
        }
        names.into_iter().collect()
    }

    pub fn authorized_handles(&self, cap: Capability) -> Vec<&'a KbHandle> {
        self.ctx
            .handles()
            .filter(|h| {
                if cap != Capability::Read && h.is_read_only() {
                    return false;
                }
                self.auth.permits(self.principal, h.name(), cap)
            })
            .collect()
    }

    pub fn unreadable_kbs(&self) -> Vec<UnreadableKb> {
        self.unreadable_kbs_for(Capability::Read)
    }

    fn unreadable_kbs_for(&self, cap: Capability) -> Vec<UnreadableKb> {
        self.ctx
            .unreadable_kbs()
            .iter()
            .filter(|u| self.auth.permits(self.principal, &u.kb, cap))
            .cloned()
            .collect()
    }

    pub fn find_unreadable(&self, kb: &str) -> Option<&'a UnreadableKb> {
        if !self.auth.permits(self.principal, kb, Capability::Read) {
            return None;
        }
        self.ctx.find_unreadable(kb)
    }

    pub fn require_capability(&self, kb: &str, cap: Capability) -> Result<(), FesError> {
        if cap != Capability::Read
            && self
                .ctx
                .resolve_kb(Some(kb))
                .is_ok_and(KbHandle::is_read_only)
        {
            return Err(FesError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "knowledge base '{kb}' is read_only; permission '{}' denied",
                    cap.as_str()
                ),
            ));
        }
        if self.auth.permits(self.principal, kb, cap) {
            return Ok(());
        }
        Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "permission '{}' denied on KB '{kb}' for actor '{}'",
                cap.as_str(),
                self.principal.actor
            ),
        ))
    }

    pub fn require_host_admin(&self, op: &str) -> Result<(), FesError> {
        require_host_admin_access(self.auth, self.principal, op, Some(self.ctx))
    }

    /// Resolves the KB for one operation. Without a requested name, it is the only KB that `cap`
    /// allows. For a write, KBs that cannot be read right now count too, so a passing permission
    /// problem never changes where the write lands.
    pub fn resolve_kb_for(
        &self,
        requested: Option<&str>,
        cap: Capability,
    ) -> Result<&'a KbHandle, FesError> {
        if let Some(name) = requested {
            let Ok(handle) = self.ctx.resolve_kb(Some(name)) else {
                if let Some(u) = self.ctx.find_unreadable(name) {
                    self.require_capability(name, cap)?;
                    return Err(FesError::new(
                        u.error_code,
                        format!(
                            "knowledge base '{name}' at '{}' is unreadable: {}",
                            u.path, u.reason
                        ),
                    )
                    .with_suggestion(
                        "Check directory permissions/sandbox access, or pass --from-index on `get` / `orient` to read cached index data.",
                    ));
                }
                return Err(FesError::new(
                    ErrorCode::KbNotFound,
                    format!(
                        "knowledge base '{name}' not found in library '{}'",
                        self.ctx.library_name
                    ),
                )
                .with_candidate_kbs(self.read_scope().kbs()));
            };
            self.require_capability(handle.name(), cap)?;
            return Ok(handle);
        }

        let candidates = self.authorized_handles(cap);
        let unreadable = self.unreadable_write_targets(cap);
        match candidates.len() {
            1 if unreadable.is_empty() => Ok(candidates[0]),
            0 if self.ctx.kb_names().is_empty() => {
                if let Some(first) = self.unreadable_kbs_for(cap).first() {
                    return Err(FesError::new(
                        first.error_code,
                        format!(
                            "knowledge base '{}' in library '{}' is unreadable: {}",
                            first.kb, self.ctx.library_name, first.reason
                        ),
                    )
                    .with_suggestion(
                        "Check directory permissions/sandbox access, or pass --from-index on `get` / `orient` to read cached index data.",
                    ));
                }
                if !self.ctx.unreadable_kbs().is_empty() {
                    return Err(FesError::new(
                        ErrorCode::PermissionDenied,
                        format!(
                            "permission '{}' denied for actor '{}' across library '{}'",
                            cap.as_str(),
                            self.principal.actor,
                            self.ctx.library_name
                        ),
                    ));
                }
                Err(FesError::new(
                    ErrorCode::KbNotFound,
                    "no knowledge bases registered",
                ))
            }
            0 => Err(FesError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "permission '{}' denied for actor '{}' across library '{}'",
                    cap.as_str(),
                    self.principal.actor,
                    self.ctx.library_name
                ),
            )),
            _ => Err(self.several_kbs_error(&candidates, &unreadable)),
        }
    }

    /// Names of the unreadable KBs that `cap` could write to; none for a read.
    pub(crate) fn unreadable_write_targets(&self, cap: Capability) -> Vec<&'a str> {
        if cap == Capability::Read {
            return Vec::new();
        }
        self.ctx
            .unreadable_writable_kbs()
            .map(|u| u.kb.as_str())
            .filter(|kb| self.auth.permits(self.principal, kb, cap))
            .collect()
    }

    /// Refuses a write by bare id that found its entry in `found_kb` while an unreadable KB, which
    /// may hold the same id, could take the write too.
    pub(crate) fn require_no_unreadable_rival(
        &self,
        found_kb: &str,
        id_or_path: &str,
        cap: Capability,
    ) -> Result<(), FesError> {
        let unreadable = self.unreadable_write_targets(cap);
        if unreadable.is_empty() {
            return Ok(());
        }
        let mut names: Vec<String> = unreadable.iter().map(|kb| (*kb).to_owned()).collect();
        names.push(found_kb.to_owned());
        names.sort_unstable();
        Err(FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "'{id_or_path}' was found in KB '{found_kb}', but '{}' cannot be read and may have it too; name the KB to write to",
                unreadable.join("', '")
            ),
        )
        .with_candidate_kbs(names)
        .with_suggestion(format!(
            "Pass --kb {found_kb} or write '{found_kb}:{id_or_path}' to use the copy that was found."
        )))
    }

    fn several_kbs_error(&self, readable: &[&KbHandle], unreadable: &[&str]) -> FesError {
        let mut names: Vec<String> = readable
            .iter()
            .map(|h| h.name())
            .chain(unreadable.iter().copied())
            .map(str::to_owned)
            .collect();
        names.sort_unstable();
        let skipped = if unreadable.is_empty() {
            String::new()
        } else {
            format!(", and '{}' cannot be read", unreadable.join("', '"))
        };
        let err = FesError::new(
            ErrorCode::InvalidArgument,
            format!(
                "library '{}' contains multiple KBs ({}){skipped}; specify one with -k <kb>",
                self.ctx.library_name,
                names.join(", ")
            ),
        )
        .with_candidate_kbs(names);
        if unreadable.is_empty() {
            return err;
        }
        err.with_suggestion(
            "Pass --kb <kb> to choose. A write does not pick the only readable KB by itself.",
        )
    }
}

/// Enforces local host-level admin authorization for filesystem operations outside a single `KbHandle`
/// (`init`, `migrate`, `feedback`).
pub(crate) fn require_host_admin_access(
    authorizer: &dyn Authorizer,
    principal: &Principal,
    op: &str,
    ctx: Option<&LibraryContext>,
) -> Result<(), FesError> {
    if principal.auth_mode != AuthMode::Local {
        return Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "operation '{op}' is restricted to direct local CLI/in-process callers; HTTP/RPC token caller '{}' is not permitted",
                principal.actor
            ),
        ));
    }
    if !authorizer.permits(principal, "*", Capability::Admin) {
        return Err(FesError::new(
            ErrorCode::PermissionDenied,
            format!(
                "permission 'admin' denied for operation '{op}' and actor '{}'",
                principal.actor
            ),
        ));
    }
    if let Some(lib_ctx) = ctx {
        for handle in lib_ctx.handles() {
            if !authorizer.permits(principal, handle.name(), Capability::Admin) {
                return Err(FesError::new(
                    ErrorCode::PermissionDenied,
                    format!(
                        "permission 'admin' denied on KB '{}' for operation '{op}' and actor '{}'",
                        handle.name(),
                        principal.actor
                    ),
                ));
            }
        }
        for unreadable in lib_ctx.unreadable_kbs() {
            if !authorizer.permits(principal, &unreadable.kb, Capability::Admin) {
                return Err(FesError::new(
                    ErrorCode::PermissionDenied,
                    format!(
                        "permission 'admin' denied on KB '{}' for operation '{op}' and actor '{}'",
                        unreadable.kb, principal.actor
                    ),
                ));
            }
        }
    }
    Ok(())
}
