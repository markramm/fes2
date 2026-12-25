//! Fits a profile brief's own ticket into its share of the word budget.

use crate::library::KbHandle;
use crate::ops_orient::cold;
use crate::ops_orient_budget::{
    apply_focal_section_filters, apply_profile_meta_tail_filters, effective_priority_kinds,
    enforce_focal_budget, omit_orient_detail_fields, FocalBudgetParams,
};
use fes2_model::{
    EntryProjection, LeftOutItem, OrientProfileSpec, OrientRequest, OrientSectionSpec,
};

pub(crate) struct ProfileFocal<'a> {
    pub handle: &'a KbHandle,
    pub prof: &'a OrientProfileSpec,
    pub section: Option<&'a OrientSectionSpec>,
    pub req: &'a OrientRequest,
}

impl ProfileFocal<'_> {
    /// Trims `focal` to its section's cap plus `unused_words`, and returns the words it takes.
    pub(crate) fn fit(
        &self,
        focal: &mut EntryProjection,
        unused_words: usize,
        left_out: &mut Vec<LeftOutItem>,
    ) -> usize {
        let Self {
            handle,
            prof,
            section: focal_sec_opt,
            req,
        } = *self;

        let focal_sec_name = focal_sec_opt.map_or("focal_entry", |s| s.name.as_str());
        let budget = req.budget_words.unwrap_or(prof.budget_words);
        let priority_kinds = effective_priority_kinds(prof, focal_sec_opt);
        let mut pinned_keep_owned = prof.fields.clone();
        if let Some(focal_sec) = focal_sec_opt {
            for f in &focal_sec.keep {
                if !pinned_keep_owned.contains(f) {
                    pinned_keep_owned.push(f.clone());
                }
            }
        }
        if req.cold_copy {
            cold::strip_for_cold_copy(focal, Some(handle), &req.strip_sections);
            if req.budget_words.is_none() {
                left_out.clear();
                return focal.body.split_whitespace().count();
            }
        } else {
            omit_orient_detail_fields(
                focal,
                Some(handle.schema()),
                focal_sec_name,
                &pinned_keep_owned,
                left_out,
            );
            if let Some(focal_sec) = focal_sec_opt {
                apply_focal_section_filters(focal, prof, focal_sec, left_out);
            } else {
                apply_profile_meta_tail_filters(focal, prof, focal_sec_name, left_out);
            }
        }

        let has_other_sections = prof
            .sections
            .iter()
            .any(|s| !(s.source == "entry" && s.id.as_deref() == Some("{id}")));
        let scaling_active =
            !req.cold_copy && req.budget_words.is_some_and(|b| b < prof.budget_words);
        let focal_budget = if req.cold_copy
            || (!scaling_active && req.budget_words.is_some())
            || !has_other_sections
        {
            budget
        } else {
            focal_sec_opt
                .and_then(|s| s.cap_words)
                .map_or(budget, |c| c.saturating_add(unused_words).min(budget))
        };
        let used_words = enforce_focal_budget(
            focal,
            &FocalBudgetParams {
                schema: Some(handle.schema()),
                section_name: focal_sec_name,
                budget: focal_budget,
                profile_budget: budget,
                priority_kinds,
                pinned_keep: &pinned_keep_owned,
                cold_copy: req.cold_copy,
            },
            left_out,
        );
        if req.cold_copy {
            left_out.clear();
        }
        used_words
    }

    /// Refits the ticket once the sections are filled, when it was cut and they left words over.
    /// `left_out[..cut]` is what the first fit dropped; returns the brief's new word count.
    pub(crate) fn give_back_unused(
        &self,
        focal: &mut EntryProjection,
        whole: EntryProjection,
        first: FirstFit,
        used_words: usize,
        left_out: &mut Vec<LeftOutItem>,
    ) -> usize {
        let unused = self
            .req
            .budget_words
            .map_or(0, |budget| budget.saturating_sub(used_words));
        if unused == 0 || first.cut == 0 {
            return used_words;
        }
        let from_sections = left_out.split_off(first.cut);
        left_out.clear();
        *focal = whole;
        let focal_words = self.fit(focal, unused, left_out);
        left_out.extend(from_sections);
        used_words.saturating_sub(first.words) + focal_words
    }
}

/// What the ticket took, and how much of it was dropped, before the sections were filled.
#[derive(Clone, Copy)]
pub(crate) struct FirstFit {
    pub words: usize,
    pub cut: usize,
}
