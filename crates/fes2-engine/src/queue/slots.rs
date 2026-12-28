//! Which frontmatter fields and states a type's `claimable:` block names, resolved once per type.

use fes2_model::TypeSpec;

#[derive(Clone)]
pub(crate) struct ClaimableSlots {
    pub state_field: String,
    pub assignee_field: String,
    pub has_explicit_assignee_slot: bool,
    pub blocked_by_field: String,
    pub priority_field: String,
    pub rank_field: String,
    pub parked_awaiting_field: String,
    pub retest_after_field: String,
    pub ask_field: String,
    pub dispatchable_states: Vec<String>,
    pub effective_in_progress_state: String,
    pub claimed_state: Option<String>,
    pub review_state: String,
    pub approved_state: String,
    pub ready_gates: Vec<String>,
    pub review_gates: Vec<String>,
    pub done_gates: Vec<String>,
    pub settled: Vec<String>,
    pub write_through: bool,
    pub release_state: Option<String>,
    pub default_ttl_secs: Option<u64>,
    pub claimable_states: Vec<String>,
    pub allow_reclaim_in_progress: bool,
    pub exclusions: super::rules::ClaimableExclusions,
    pub ask_slots: super::rules::ClaimableAskSlots,
}

pub(crate) fn claimable_slots_for(tspec: &TypeSpec) -> Option<ClaimableSlots> {
    let claimable = tspec.protocols.claimable.as_ref()?;
    let opt = |val: Option<&str>, default_val: &str| -> String {
        val.map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_val)
            .to_owned()
    };
    let dispatchable_states: Vec<String> = if claimable.dispatchable_states.is_empty() {
        vec!["accepted".to_owned(), "open".to_owned(), "ready".to_owned()]
    } else {
        claimable
            .dispatchable_states
            .iter()
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let (ready_gates, review_gates, done_gates) = match &claimable.board {
        Some(board) => (
            board.gates.ready.clone(),
            board.gates.review.clone(),
            board.gates.done.clone(),
        ),
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    let default_state = tspec
        .state_machine
        .as_ref()
        .map_or("status", |sm| sm.field.as_str());
    let state_field = opt(claimable.state.as_deref(), default_state);
    let has_explicit_assignee_slot = claimable
        .assignee
        .as_deref()
        .map(str::trim)
        .is_some_and(|s| !s.is_empty() && !s.eq_ignore_ascii_case("assignee"));
    let settled = tspec.effective_settled_states();
    let policy = super::rules::parse_claimable_policy_config(claimable);
    let claimed_state = policy
        .claimed_state
        .as_deref()
        .map(|st| super::rules::canonicalize_state_name(tspec, &state_field, st));
    let raw_in_progress = policy.claimed_state.unwrap_or_else(|| {
        opt(
            claimable.effective_in_progress_state.as_deref(),
            "in_progress",
        )
    });
    let effective_in_progress_state =
        super::rules::canonicalize_state_name(tspec, &state_field, &raw_in_progress);
    let release_state = policy
        .release_state
        .map(|st| super::rules::canonicalize_state_name(tspec, &state_field, &st));

    Some(ClaimableSlots {
        state_field,
        assignee_field: opt(claimable.assignee.as_deref(), "assignee"),
        has_explicit_assignee_slot,
        blocked_by_field: opt(claimable.blocked_by.as_deref(), "blocked_by"),
        priority_field: opt(claimable.priority.as_deref(), "priority"),
        rank_field: opt(claimable.rank.as_deref(), "rank"),
        parked_awaiting_field: opt(claimable.parked_awaiting.as_deref(), "parked_awaiting"),
        retest_after_field: opt(claimable.retest_after.as_deref(), "retest_after"),
        ask_field: opt(claimable.ask.as_deref(), "ask"),
        dispatchable_states,
        effective_in_progress_state,
        claimed_state,
        review_state: opt(claimable.review_state.as_deref(), "review"),
        approved_state: opt(claimable.approved_state.as_deref(), "done"),
        ready_gates,
        review_gates,
        done_gates,
        settled,
        write_through: policy.write_through,
        release_state,
        default_ttl_secs: policy.default_ttl_secs,
        claimable_states: policy.claimable_states,
        allow_reclaim_in_progress: policy.allow_reclaim_in_progress,
        exclusions: super::rules::parse_claimable_exclusions(claimable),
        ask_slots: super::rules::parse_claimable_ask_slots(claimable),
    })
}
