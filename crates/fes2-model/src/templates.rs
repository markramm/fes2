use crate::request::InitTemplate;

/// Renders a domain-neutral `kb.yaml` Format-1 starter file for `fes2 init` (ADR-0055 #16).
pub fn render_init_kb_yaml(kb_name: &str, template: InitTemplate) -> String {
    match template {
        InitTemplate::Empty => render_empty_template(kb_name),
        InitTemplate::Notes => render_notes_template(kb_name),
        InitTemplate::Research => render_research_template(kb_name),
        InitTemplate::Editorial => render_editorial_template(kb_name),
        InitTemplate::Software => render_software_template(kb_name),
        InitTemplate::Vibecheck => crate::templates_vibecheck::render_vibecheck_template(kb_name),
    }
}

fn render_empty_template(kb_name: &str) -> String {
    format!(
        "version: 1\nstrict_fields: true\nname: {kb_name}\ndescription: \"Knowledge base {kb_name}\"\n\ntypes:\n  note:\n    description: \"Plain Markdown note\"\n    default_path: \"notes/{{id}}.md\"\n    enforce_path: false\n    fields: {{}}\n"
    )
}

fn render_notes_template(kb_name: &str) -> String {
    format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Progressive truth-functional notes, claims, and syntheses."

relations:
  supports:    {{ inverse: supported_by,    epistemic_role: supports }}
  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}
  depends_on:  {{ inverse: depended_on_by,  epistemic_role: depends_on }}
  supersedes:  {{ inverse: superseded_by,   epistemic_role: supersedes }}

types:
  note:
    description: "Zero-ceremony observation, fleeting note, or reference"
    default_path: "notes/{{id}}.md"
    enforce_path: false
    fields:
      supports:    {{ type: ref_list, target_types: [note, claim, synthesis], inverse: supported_by }}
      contradicts: {{ type: ref_list, target_types: [note, claim, synthesis], inverse: contradicted_by }}
      depends_on:  {{ type: ref_list, target_types: [note, claim, synthesis], inverse: depended_on_by }}

  claim:
    description: "Testable hypothesis, factual assertion, or finding"
    default_path: "claims/{{id}}.md"
    enforce_path: false
    state_machine:
      field: status
      initial: hypothesis
      settled: [verified, refuted]
      states: [hypothesis, supported, verified, contested, refuted]
    fields:
      status:      {{ type: select, options: [hypothesis, supported, verified, contested, refuted], default: hypothesis, required: true }}
      confidence:  {{ type: select, options: [low, medium, high] }}
      supports:    {{ type: ref_list, target_types: [note, claim, synthesis], inverse: supported_by }}
      contradicts: {{ type: ref_list, target_types: [note, claim, synthesis], inverse: contradicted_by }}
      depends_on:  {{ type: ref_list, target_types: [note, claim, synthesis], inverse: depended_on_by }}
      supersedes:  {{ type: ref_list, target_types: [claim], inverse: superseded_by }}

  synthesis:
    description: "Compound conclusion or decision memo whose validity depends on underlying claims"
    default_path: "syntheses/{{id}}.md"
    enforce_path: false
    fields:
      depends_on:  {{ type: ref_list, target_types: [note, claim, synthesis], inverse: depended_on_by }}
      supersedes:  {{ type: ref_list, target_types: [synthesis], inverse: superseded_by }}
"#
    )
}

fn research_orient_profiles_yaml() -> &'static str {
    r#"
orient_profiles:
  triage:
    description: "Triage ticket with blockers and linked evidence"
    budget_words: 2000
    sections:
      - name: ticket
        source: entry
        id: "{id}"
        cap_words: 800
        meta_tail: { verification: 5, work_log: 3, challenge: 3 }
      - name: blockers
        source: refs
        follow: [blocked_by, blocks]
        keep: [id, title, status, priority]
        cap_words: 400
  investigator:
    description: "Deep epistemic verification context for claim/hypothesis work"
    budget_words: 4000
    sections:
      - name: target
        source: entry
        id: "{id}"
        cap_words: 1500
        meta_tail: { verification: 8, sweep: 5, challenge: 5, work_log: 5 }
      - name: evidence
        source: refs
        follow: [supports, contradicts, depends_on]
        keep: [id, title, status, source_url]
        cap_words: 2000
  research-worker:
    description: "Bounded worker context for investigation tickets, hypotheses, and linked evidence"
    budget_words: 2400
    sections:
      - name: focal
        source: entry
        id: "{id}"
        cap_words: 1200
        meta_tail: { verification: 8, sweep: 5, challenge: 5, work_log: 5 }
      - name: evidence
        source: refs
        follow: [supports, contradicts, depends_on, supported_by, contradicted_by, depended_on_by]
        keep: [id, title, status, source_url]
        cap_words: 1200
"#
}

fn editorial_orient_profiles_yaml() -> &'static str {
    r#"
orient_profiles:
  editorial-reviser:
    description: "Editorial reviser context: draft prose, pass logs, review notes, and supporting sources"
    budget_words: 3500
    sections:
      - name: draft
        source: entry
        id: "{id}"
        cap_words: 2200
        meta_tail: { pass_log: 10, review: 5, comment: 5, challenge: 5 }
      - name: sources
        source: refs
        follow: [supports, depends_on, supported_by, depended_on_by]
        keep: [id, title, type, status, summary]
        cap_words: 1300
  editorial-fact-checker:
    description: "Adversarial editorial fact-checker context: draft anchors, verifications, challenges, sweeps, and evidence"
    budget_words: 4000
    sections:
      - name: draft
        source: entry
        id: "{id}"
        cap_words: 2000
        meta_tail: { verification: 15, challenge: 10, sweep: 5, pass_log: 10, review: 5, comment: 10 }
      - name: evidence
        source: refs
        follow: [supports, contradicts, depends_on, supported_by, contradicted_by, depended_on_by]
        keep: [id, title, type, status, summary]
        cap_words: 2000
"#
}

fn render_editorial_template(kb_name: &str) -> String {
    let body = format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Editorial drafts, primary sources, factual claims, and adversarial verification passes."

relations:
  supports:    {{ inverse: supported_by,    epistemic_role: supports }}
  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}
  depends_on:  {{ inverse: depended_on_by,  epistemic_role: depends_on }}
  supersedes:  {{ inverse: superseded_by,   epistemic_role: supersedes }}
  blocked_by:  {{ inverse: blocks }}

types:
  note:
    description: "Working editorial note or outline"
    default_path: "notes/{{id}}.md"
    enforce_path: false
    fields:
      supports:   {{ type: ref_list, target_types: [draft, claim], inverse: supported_by }}
      depends_on: {{ type: ref_list, target_types: [note, source, claim], inverse: depended_on_by }}

  source:
    description: "Primary or archival source document"
    default_path: "sources/{{id}}.md"
    enforce_path: false
    fields:
      source_url: {{ type: text }}
      supports:   {{ type: ref_list, target_types: [claim, draft], inverse: supported_by }}

  claim:
    description: "Fact-checked assertion anchored to primary sources"
    default_path: "claims/{{id}}.md"
    enforce_path: false
    fields:
      status:      {{ type: select, options: [unverified, verified, contested, refuted], default: unverified, required: true }}
      supports:    {{ type: ref_list, target_types: [draft, claim], inverse: supported_by }}
      contradicts: {{ type: ref_list, target_types: [draft, claim], inverse: contradicted_by }}
      depends_on:  {{ type: ref_list, target_types: [source, claim], inverse: depended_on_by }}

  draft:
    description: "Editorial piece progressing through drafting, revision, and fact-checking"
    default_path: "drafts/{{id}}.md"
    enforce_path: false
    protocols:
      claimable:
        state: status
        dispatchable_states: [idea, drafting, revising]
        effective_in_progress_state: revising
        review_state: fact_check
        approved_state: ready
        priority: priority
        blocked_by: blocked_by
    state_machine:
      field: status
      initial: idea
      settled: [published, archived]
      states: [idea, drafting, revising, fact_check, ready, published, archived]
      transitions:
        - {{ from: idea,       to: [drafting, revising] }}
        - {{ from: idea,       to: [archived], reason_required: true }}
        - {{ from: drafting,   to: [revising, fact_check] }}
        - {{ from: revising,   to: [fact_check, ready] }}
        - {{ from: fact_check, to: [ready, published] }}
        - {{ from: fact_check, to: [revising, drafting], reason_required: true }}
        - {{ from: ready,      to: [published] }}
        - {{ from: ready,      to: [revising, fact_check], reason_required: true }}
    fields:
      status:     {{ type: select, options: [idea, drafting, revising, fact_check, ready, published, archived], default: idea, required: true }}
      priority:   {{ type: select, options: [critical, high, medium, low], default: medium }}
      section:    {{ type: text }}
      byline:     {{ type: text }}
      blocked_by: {{ type: ref_list, target_types: [draft, claim, source], inverse: blocks }}
      supports:   {{ type: ref_list, target_types: [draft], inverse: supported_by }}
      depends_on: {{ type: ref_list, target_types: [source, claim, note], inverse: depended_on_by }}
      supersedes: {{ type: ref_list, target_types: [draft], inverse: superseded_by }}
"#
    );
    format!("{body}{}", editorial_orient_profiles_yaml())
}

fn render_research_template(kb_name: &str) -> String {
    let body = format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Truth-functional research, hypotheses, source claims, syntheses, and investigation queue."

relations:
  supports:    {{ inverse: supported_by,    epistemic_role: supports }}
  contradicts: {{ inverse: contradicted_by, epistemic_role: contradicts }}
  depends_on:  {{ inverse: depended_on_by,  epistemic_role: depends_on }}
  supersedes:  {{ inverse: superseded_by,   epistemic_role: supersedes }}
  blocked_by:  {{ inverse: blocks }}

types:
  note:
    description: "Raw observation, lab/field note, or source excerpt"
    default_path: "notes/{{id}}.md"
    enforce_path: false
    fields:
      source_url: {{ type: text }}
      supports:   {{ type: ref_list, target_types: [hypothesis, claim, synthesis], inverse: supported_by }}

  hypothesis:
    description: "Falsifiable conjecture under investigation"
    default_path: "hypotheses/{{id}}.md"
    enforce_path: false
    state_machine:
      field: status
      initial: proposed
      settled: [supported, refuted]
      states: [proposed, testing, supported, contested, refuted]
    fields:
      status:      {{ type: select, options: [proposed, testing, supported, contested, refuted], default: proposed, required: true }}
      supports:    {{ type: ref_list, target_types: [hypothesis, claim, synthesis], inverse: supported_by }}
      contradicts: {{ type: ref_list, target_types: [hypothesis, claim, synthesis], inverse: contradicted_by }}
      depends_on:  {{ type: ref_list, target_types: [note, hypothesis, claim], inverse: depended_on_by }}

  claim:
    description: "Source-grounded factual claim"
    default_path: "claims/{{id}}.md"
    enforce_path: false
    fields:
      status:      {{ type: select, options: [unverified, verified, contested, refuted], default: unverified, required: true }}
      supports:    {{ type: ref_list, target_types: [hypothesis, claim, synthesis], inverse: supported_by }}
      contradicts: {{ type: ref_list, target_types: [hypothesis, claim, synthesis], inverse: contradicted_by }}
      depends_on:  {{ type: ref_list, target_types: [note, claim], inverse: depended_on_by }}

  synthesis:
    description: "Compound briefing or synthesis memo resting on claims and hypotheses"
    default_path: "syntheses/{{id}}.md"
    enforce_path: false
    fields:
      depends_on: {{ type: ref_list, target_types: [note, hypothesis, claim, synthesis], inverse: depended_on_by }}
      supersedes: {{ type: ref_list, target_types: [synthesis], inverse: superseded_by }}

  ticket:
    description: "Bounded research question or verification errand"
    default_path: "tickets/{{id}}.md"
    enforce_path: true
    protocols:
      claimable:
        state: status
        dispatchable_states: [open]
        effective_in_progress_state: in_progress
        review_state: review
        approved_state: done
        priority: priority
        blocked_by: blocked_by
        parked_awaiting: parked_awaiting
        retest_after: retest_after
    state_machine:
      field: status
      initial: open
      settled: [done, wont_do]
      states: [open, in_progress, review, done, wont_do]
      transitions:
        - {{ from: open,        to: [in_progress, review, done] }}
        - {{ from: open,        to: [wont_do], reason_required: true }}
        - {{ from: in_progress, to: [review, done] }}
        - {{ from: in_progress, to: [open], reason_required: true }}
        - {{ from: review,      to: [done] }}
        - {{ from: review,      to: [open, in_progress], reason_required: true }}
    fields:
      status:          {{ type: select, options: [open, in_progress, review, done, wont_do], default: open, required: true }}
      priority:        {{ type: select, options: [critical, high, medium, low], default: medium }}
      blocked_by:      {{ type: ref_list, target_types: [ticket], inverse: blocks }}
      parked_awaiting: {{ type: text }}
      retest_after:    {{ type: date }}
      ask:             {{ type: object }}
"#
    );
    format!("{body}{}", research_orient_profiles_yaml())
}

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
"#
}

fn render_software_template(kb_name: &str) -> String {
    let body = format!(
        r#"version: 1
strict_fields: true
name: {kb_name}
description: "Software architecture, ADRs, components, standards, and pull-kanban backlog."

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

#[cfg(test)]
mod tests {
    use super::render_init_kb_yaml;
    use crate::{InitTemplate, KbSchema};

    #[test]
    fn all_init_templates_parse_and_validate() {
        for tmpl in [
            InitTemplate::Empty,
            InitTemplate::Notes,
            InitTemplate::Research,
            InitTemplate::Editorial,
            InitTemplate::Software,
            InitTemplate::Vibecheck,
        ] {
            let yaml = render_init_kb_yaml("demo-kb", tmpl);
            let parsed = KbSchema::parse_yaml(&yaml).unwrap();
            assert_eq!(parsed.version, 1);
            assert_eq!(parsed.strict_fields, Some(true));
            assert_eq!(parsed.name, "demo-kb");
            if tmpl == InitTemplate::Software {
                assert!(parsed.types.contains_key("convention"));
                assert!(parsed.types.contains_key("validation"));
                assert!(parsed.relations.contains_key("validates"));
                assert!(parsed.relations.contains_key("governs"));
                assert_eq!(
                    parsed.types["adr"].fields["date"]
                        .default
                        .as_ref()
                        .and_then(|v| v.as_str()),
                    Some("today")
                );
                assert!(parsed.orient_profiles["dev"].sections[0]
                    .meta_tail
                    .contains_key("challenge"));
                assert!(parsed.orient_profiles["reviewer"].sections[0]
                    .meta_tail
                    .contains_key("challenge"));
            }
            if tmpl == InitTemplate::Vibecheck {
                for ty in [
                    "comp",
                    "framework_note",
                    "adr",
                    "design",
                    "milestone",
                    "backlog_item",
                ] {
                    assert!(parsed.types.contains_key(ty), "missing type {ty}");
                }
                assert!(parsed.orient_profiles.contains_key("builder"));
                assert!(parsed.orient_profiles.contains_key("architect"));
            }
        }
    }
}
