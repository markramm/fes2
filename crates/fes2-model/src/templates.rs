use crate::interface::InitTemplate;

/// Renders a domain-neutral `kb.yaml` v2 starter file for `fes2 init`.
pub fn render_init_kb_yaml(kb_name: &str, template: InitTemplate) -> String {
    match template {
        InitTemplate::Empty => render_empty_template(kb_name),
        InitTemplate::Notes => render_notes_template(kb_name),
        InitTemplate::Research => render_research_template(kb_name),
        InitTemplate::Software => render_software_template(kb_name),
    }
}

fn render_empty_template(kb_name: &str) -> String {
    format!(
        "version: 2\nname: {kb_name}\ndescription: \"Knowledge base {kb_name}\"\n\ntypes:\n  note:\n    description: \"Plain Markdown note\"\n    default_path: \"notes/{{id}}.md\"\n    enforce_path: false\n    fields: {{}}\n"
    )
}

fn render_notes_template(kb_name: &str) -> String {
    format!(
        r#"version: 2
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

fn render_research_template(kb_name: &str) -> String {
    format!(
        r#"version: 2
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
    state_machine:
      field: status
      initial: open
      settled: [done, wont_do]
      states: [open, in_progress, review, done, wont_do]
    fields:
      status:     {{ type: select, options: [open, in_progress, review, done, wont_do], default: open, required: true }}
      priority:   {{ type: select, options: [critical, high, medium, low], default: medium }}
      blocked_by: {{ type: ref_list, target_types: [ticket], inverse: blocks }}
"#
    )
}

fn render_software_template(kb_name: &str) -> String {
    format!(
        r#"version: 2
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
    state_machine:
      field: status
      initial: proposed
      settled: [rejected, deprecated, superseded]
      states: [proposed, accepted, rejected, deprecated, superseded]
    fields:
      adr_number: {{ type: sequence, format: "{{:04}}" }}
      status:     {{ type: select, options: [proposed, accepted, rejected, deprecated, superseded], default: proposed, required: true }}
      date:       {{ type: date, required: true }}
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

  backlog_item:
    description: "Pull-kanban work item"
    default_path: "backlog/{{id}}.md"
    enforce_path: true
    state_machine:
      field: status
      initial: proposed
      settled: [done, wont_do]
      states: [proposed, accepted, in_progress, review, done, wont_do]
    fields:
      kind:       {{ type: select, options: [milestone, feature, bug, spike, refactor, docs], required: true }}
      status:     {{ type: select, options: [proposed, accepted, in_progress, review, done, wont_do], default: proposed, required: true }}
      priority:   {{ type: select, options: [critical, high, medium, low], default: medium }}
      blocked_by: {{ type: ref_list, target_types: [backlog_item], inverse: blocks }}
      tracks:     {{ type: ref_list, target_types: [adr], inverse: tracked_by }}
      touches:    {{ type: ref_list, target_types: [component], inverse: touched_by }}
"#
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
            InitTemplate::Software,
        ] {
            let yaml = render_init_kb_yaml("demo-kb", tmpl);
            let parsed = KbSchema::parse_yaml(&yaml).unwrap();
            assert_eq!(parsed.version, 2);
            assert_eq!(parsed.name, "demo-kb");
        }
    }
}
