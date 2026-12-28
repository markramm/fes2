//! The `software` starter `kb.yaml`: ADRs, components, standards and a pull backlog, with orient
//! profiles for development work.

fn software_orient_profiles_yaml() -> &'static str {
    r#"
orient_profiles:
  dev:
    description: "Developer session context for working one backlog item"
    budget_words: 3500
    sections:
      - name: item
        source: entry
        id: "{id}"
        cap_words: 1500
        meta_tail: { work_log: 3, review: 3, verification: 5, challenge: 5 }
      - name: dependencies
        source: refs
        follow: [blocked_by, blocks, depends_on]
        keep: [id, title, status, priority]
        cap_words: 400
      - name: components
        source: refs
        follow: [touches]
        keep: [id, title, kind, repo_path, implements]
        cap_words: 600
      - name: governing_adrs
        source: refs
        follow: [tracks, "touches -> implements"]
        keep: [id, title, status, date]
        cap_words: 1000
      - name: standards
        source: refs
        follow: ["touches -> validated_by", "touches -> governed_by", "tracks -> validated_by", "tracks -> governed_by"]
        keep: [id, title, category, check_command, pass_criteria]
        cap_words: 500
      - name: pack_cards
        source: pack_cards
        max: 5
        cap_words: 320
  reviewer:
    description: "Reviewer context for evaluating a submitted backlog item"
    budget_words: 3500
    sections:
      - name: item
        source: entry
        id: "{id}"
        cap_words: 1500
        meta_tail: { work_log: 5, review: 5, verification: 8, challenge: 5 }
      - name: governing_adrs
        source: refs
        follow: [tracks, "touches -> implements"]
        keep: [id, title, status, date]
        cap_words: 1500
      - name: standards
        source: refs
        follow: ["touches -> validated_by", "touches -> governed_by", "tracks -> validated_by", "tracks -> governed_by"]
        keep: [id, title, category, check_command, pass_criteria]
        cap_words: 500
      - name: pack_cards
        source: pack_cards
        max: 5
        cap_words: 320
"#
}

fn software_backlog_type_yaml() -> &'static str {
    r#"  backlog_item:
    description: "Pull-kanban work item"
    default_path: "backlog/{id}.md"
    enforce_path: true
    protocols:
      claimable:
        state: status
        dispatchable_states: [accepted]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: done
        assignee: assignee
        priority: priority
        rank: rank
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
        board:
          wip_policy: warn
          lanes:
            - { name: Proposed,    states: [proposed] }
            - { name: Ready,       states: [accepted] }
            - { name: In Progress, states: [in_progress], include_active_leases: true }
            - { name: Review,      states: [review] }
            - { name: Done,        states: [done] }
    state_machine:
      field: status
      initial: proposed
      settled: [done, wont_do]
      states: [proposed, accepted, in_progress, review, done, wont_do]
      transitions:
        - { from: proposed,    to: [accepted] }
        - { from: proposed,    to: [wont_do], reason_required: true }
        - { from: accepted,    to: [in_progress, review, done] }
        - { from: accepted,    to: [proposed, wont_do], reason_required: true }
        - { from: in_progress, to: [review, done] }
        - { from: in_progress, to: [accepted], reason_required: true }
        - { from: review,      to: [done] }
        - { from: review,      to: [accepted, in_progress], reason_required: true }
    fields:
      kind:       { type: select, options: [milestone, feature, bug, spike, refactor, docs], required: true }
      status:     { type: select, options: [proposed, accepted, in_progress, review, done, wont_do], default: proposed, required: true }
      priority:   { type: select, options: [critical, high, medium, low], default: medium }
      rank:       { type: number, default: 0 }
      assignee:   { type: text }
      blocked_by: { type: ref_list, target_types: [backlog_item], inverse: blocks }
      depends_on: { type: ref_list, target_types: [backlog_item, adr, component], inverse: depended_on_by }
      tracks:          { type: ref_list, target_types: [adr], inverse: tracked_by }
      touches:         { type: ref_list, target_types: [component], inverse: touched_by }
      parked_awaiting: { type: text }
      retest_after:    { type: date }
      ask:             { type: object }

  convergence_record:
    description: "Single-file set-based learning record (dominant risk, assumptions, trade-off curve, harvested ideas, eliminated branches)"
    default_path: "convergence/{id}.md"
    enforce_path: false
    protocols:
      temporal: { point: date }
    fields:
      date:          { type: date, default: today, required: true }
      dominant_risk: { type: select, options: [value, usability, technical, viability, operational], required: true }
      status:        { type: select, options: [open, converged, parked], default: open }
      tracks:        { type: ref_list, target_types: [adr, backlog_item], inverse: tracked_by }
"#
}

pub(crate) fn render_software_template(kb_name: &str) -> String {
    let body = format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Software architecture, ADRs, components, standards, pull-kanban backlog, and set-based convergence records."

relations:
  implements:  {{ inverse: implemented_by }}
  tracks:      {{ inverse: tracked_by }}
  touches:     {{ inverse: touched_by }}
  depends_on:  {{ inverse: depended_on_by, epistemic_role: depends_on }}
  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}
  supersedes:  {{ inverse: superseded_by, epistemic_role: supersedes }}
  blocked_by:  {{ inverse: blocks }}
  validates:   {{ inverse: validated_by }}
  governs:     {{ inverse: governed_by }}

types:
  note:
    description: "Design document or synthesis note"
    default_path: "notes/{{id}}.md"
    enforce_path: false
    fields: {{}}

  adr:
    description: "Architecture Decision Record"
    id_template: "adr-{{adr_number}}"
    default_path: "adrs/{{adr_number}}-{{slug}}.md"
    enforce_path: true
    protocols:
      temporal: {{ point: date }}
    state_machine:
      field: status
      initial: proposed
      settled: [rejected, deprecated, superseded]
      states: [proposed, accepted, rejected, deprecated, superseded]
    fields:
      adr_number: {{ type: sequence, format: "{{:04}}" }}
      status:     {{ type: select, options: [proposed, accepted, rejected, deprecated, superseded], default: proposed, required: true }}
      date:       {{ type: date, default: today, required: true }}
      supersedes: {{ type: ref_list, target_types: [adr], inverse: superseded_by }}

  component:
    description: "Crate, module, or service boundary"
    default_path: "components/{{id}}.md"
    enforce_path: true
    fields:
      kind:       {{ type: select, options: [crate, module, service, cli], required: true }}
      repo_path:  {{ type: text, required: true }}
      implements: {{ type: ref_list, target_types: [adr], inverse: implemented_by }}
      depends_on: {{ type: ref_list, target_types: [component], inverse: depended_on_by }}

  validation:
    description: "Programmatic rule checked deterministically by a compiler lint, script, or test"
    default_path: "standards/{{id}}.md"
    enforce_path: true
    fields:
      category:      {{ type: select, options: [architecture, storage, security, testing, style, agent_ux], required: true }}
      check_command: {{ type: text, required: true }}
      pass_criteria: {{ type: text, required: true }}
      validates:     {{ type: ref_list, target_types: [component, adr], inverse: validated_by }}

  convention:
    description: "Development or UX convention requiring human or reviewer judgment"
    default_path: "standards/{{id}}.md"
    enforce_path: true
    fields:
      category: {{ type: select, options: [architecture, process, docs, testing, agent_ux, rust_style], required: true }}
      governs:  {{ type: ref_list, target_types: [component, adr], inverse: governed_by }}
"#
    );
    format!(
        "{body}{}{}",
        software_backlog_type_yaml(),
        software_orient_profiles_yaml()
    )
}
