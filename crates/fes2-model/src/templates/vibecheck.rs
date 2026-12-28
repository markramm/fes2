//! The `vibecheck` starter `kb.yaml`: product planning, design comps, framework notes, ADRs,
//! milestones and a pull backlog.

pub(crate) fn render_vibecheck_template(kb_name: &str) -> String {
    let body = format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Visual product planning, design comps, framework notes, ADRs, milestones, and pull-kanban backlog."

relations:
  implements:  {{ inverse: implemented_by }}
  illustrates: {{ inverse: illustrated_by }}
  informs:     {{ inverse: informed_by }}
  tracks:      {{ inverse: tracked_by }}
  milestone:   {{ inverse: has_item }}
  depends_on:  {{ inverse: depended_on_by, epistemic_role: depends_on }}
  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}
  supersedes:  {{ inverse: superseded_by, epistemic_role: supersedes }}
  blocked_by:  {{ inverse: blocks }}

types:
  comp:
    description: "UI design comp, screen mockup, or visual reference"
    default_path: "comps/{{id}}.md"
    enforce_path: true
    state_machine:
      field: status
      initial: draft
      settled: [approved, archived]
      states: [draft, review, approved, archived]
    fields:
      status:      {{ type: select, options: [draft, review, approved, archived], default: draft, required: true }}
      surface:     {{ type: text }}
      asset_path:  {{ type: text }}
      illustrates: {{ type: ref_list, target_types: [design, milestone, backlog_item], inverse: illustrated_by }}
      supersedes:  {{ type: ref_list, target_types: [comp], inverse: superseded_by }}

  framework_note:
    description: "Framework, library, or platform behavior note and gotcha"
    default_path: "framework/{{id}}.md"
    enforce_path: true
    fields:
      framework:  {{ type: text }}
      version:    {{ type: text }}
      source_url: {{ type: text }}
      informs:    {{ type: ref_list, target_types: [design, adr, backlog_item], inverse: informed_by }}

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

  design:
    description: "Product, UX, or technical design specification"
    default_path: "designs/{{id}}.md"
    enforce_path: true
    state_machine:
      field: status
      initial: draft
      settled: [accepted, deprecated, superseded]
      states: [draft, review, accepted, deprecated, superseded]
    fields:
      status:     {{ type: select, options: [draft, review, accepted, deprecated, superseded], default: draft, required: true }}
      tracks:     {{ type: ref_list, target_types: [adr], inverse: tracked_by }}
      depends_on: {{ type: ref_list, target_types: [design, adr, framework_note], inverse: depended_on_by }}
      supersedes: {{ type: ref_list, target_types: [design], inverse: superseded_by }}

  milestone:
    description: "Project delivery milestone and acceptance target"
    default_path: "milestones/{{id}}.md"
    enforce_path: true
    protocols:
      temporal: {{ point: target_date }}
    state_machine:
      field: status
      initial: planned
      settled: [done, dropped]
      states: [planned, active, done, dropped]
    fields:
      status:      {{ type: select, options: [planned, active, done, dropped], default: planned, required: true }}
      target_date: {{ type: date }}
      tracks:      {{ type: ref_list, target_types: [adr, design], inverse: tracked_by }}
      blocked_by:  {{ type: ref_list, target_types: [milestone], inverse: blocks }}
"#
    );
    format!(
        "{body}{}{}",
        vibecheck_backlog_type_yaml(),
        vibecheck_orient_profiles_yaml()
    )
}

fn vibecheck_backlog_type_yaml() -> &'static str {
    r#"
  backlog_item:
    description: "Pull-kanban build task or bug fix"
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
      kind:            { type: select, options: [feature, bug, spike, polish, refactor, docs], default: feature, required: true }
      status:          { type: select, options: [proposed, accepted, in_progress, review, done, wont_do], default: proposed, required: true }
      priority:        { type: select, options: [critical, high, medium, low], default: medium }
      rank:            { type: number, default: 0 }
      assignee:        { type: text }
      milestone:       { type: ref, target_types: [milestone], inverse: has_item }
      blocked_by:      { type: ref_list, target_types: [backlog_item], inverse: blocks }
      implements:      { type: ref_list, target_types: [design, comp], inverse: implemented_by }
      tracks:          { type: ref_list, target_types: [adr], inverse: tracked_by }
      depends_on:      { type: ref_list, target_types: [backlog_item, framework_note, design, adr], inverse: depended_on_by }
      parked_awaiting: { type: text }
      retest_after:    { type: date }
      ask:             { type: object }
"#
}

fn vibecheck_orient_profiles_yaml() -> &'static str {
    r#"
orient_profiles:
  builder:
    description: "Builder session context for implementing a backlog item with designs, comps, framework notes, and ADRs"
    budget_words: 4000
    sections:
      - name: item
        source: entry
        id: "{id}"
        cap_words: 1500
        meta_tail: { work_log: 5, review: 3, verification: 5, challenge: 5 }
      - name: dependencies
        source: refs
        follow: [blocked_by, blocks, milestone]
        keep: [id, title, status, priority]
        cap_words: 400
      - name: designs_and_comps
        source: refs
        follow: [implements, illustrated_by]
        keep: [id, title, status, surface, asset_path]
        cap_words: 1000
      - name: framework_notes
        source: refs
        follow: [informed_by, depends_on, "implements -> informed_by"]
        keep: [id, title, framework, version, source_url]
        cap_words: 600
      - name: governing_adrs
        source: refs
        follow: [tracks, "implements -> tracks"]
        keep: [id, title, adr_number, status, date]
        cap_words: 500
  architect:
    description: "Architect context for reviewing designs, ADRs, milestones, visual comps, and framework notes"
    budget_words: 4500
    sections:
      - name: focal
        source: entry
        id: "{id}"
        cap_words: 1800
        meta_tail: { review: 5, verification: 8, challenge: 5, work_log: 3 }
      - name: adrs
        source: refs
        follow: [tracks, tracked_by, supersedes, superseded_by]
        keep: [id, title, adr_number, status, date]
        cap_words: 1000
      - name: designs_and_comps
        source: refs
        follow: [illustrated_by, illustrates, implemented_by, implements, depends_on, depended_on_by]
        keep: [id, title, type, status, asset_path]
        cap_words: 1000
      - name: framework_notes
        source: refs
        follow: [informed_by, informs]
        keep: [id, title, framework, version, source_url]
        cap_words: 700
"#
}
