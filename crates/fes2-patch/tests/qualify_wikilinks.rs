#![allow(clippy::unwrap_used)]

use fes2_patch::{parse_entry, qualify_bare_wikilinks, WikilinkResolution};

#[test]
fn qualify_bare_wikilinks_preserves_bom_crlf_aliases_anchors_and_code_spans() {
    let original = concat!(
        "\u{feff}---\r\n",
        "# Keep YAML comment untouched\r\n",
        "id: alpha-1\r\n",
        "title: \"Alpha — Entry\"\r\n",
        "type: note\r\n",
        "summary: \"Ignore frontmatter [[beta-only]]\"\r\n",
        "---\r\n",
        "\r\n",
        "# Alpha — Entry\r\n",
        "\r\n",
        "See [[beta-only]], [[beta-only|Display Name]], [[beta-only#Decision]], [[beta-only^blk-1]],\r\n",
        "and [[ beta-only#Sec | Café — Note ]].\r\n",
        "Keep [[local-ok]], [[beta:already-qualified]], [[ambig-id]], and [[missing-id]].\r\n",
        "Ignore inline code `[[beta-only]]` and double-backtick ``[[beta-only|x]]``.\r\n",
        "\r\n",
        "```markdown\r\n",
        "Inside backtick fence: [[beta-only]]\r\n",
        "```\r\n",
        "\r\n",
        "~~~\r\n",
        "Inside tilde fence: [[beta-only#Heading]]\r\n",
        "~~~\r\n",
    );

    let res = qualify_bare_wikilinks(original, |target| match target {
        "beta-only" => WikilinkResolution::Qualify {
            target_kb: "beta".to_owned(),
            target_id: "beta-only".to_owned(),
        },
        "local-ok" => WikilinkResolution::KeepInScope,
        "ambig-id" => WikilinkResolution::Ambiguous,
        _ => WikilinkResolution::Missing,
    });

    assert!(res.changed);
    assert_eq!(res.rewrites.len(), 5);
    assert_eq!(res.ambiguous_skipped, 1);
    assert_eq!(res.missing_skipped, 1);

    assert!(res.content.starts_with('\u{feff}'));
    assert!(res
        .content
        .contains("summary: \"Ignore frontmatter [[beta-only]]\"\r\n"));
    assert!(res.content.contains(
        "See [[beta:beta-only]], [[beta:beta-only|Display Name]], [[beta:beta-only#Decision]], [[beta:beta-only^blk-1]],\r\n"
    ));
    assert!(res
        .content
        .contains("and [[ beta:beta-only#Sec | Café — Note ]].\r\n"));
    assert!(res.content.contains(
        "Keep [[local-ok]], [[beta:already-qualified]], [[ambig-id]], and [[missing-id]].\r\n"
    ));
    assert!(res.content.contains(
        "Ignore inline code `[[beta-only]]` and double-backtick ``[[beta-only|x]]``.\r\n"
    ));
    assert!(res
        .content
        .contains("Inside backtick fence: [[beta-only]]\r\n"));
    assert!(res
        .content
        .contains("Inside tilde fence: [[beta-only#Heading]]\r\n"));
    assert!(!res.content.replace("\r\n", "").contains('\n'));

    // Second pass is strictly idempotent
    let second = qualify_bare_wikilinks(&res.content, |target| match target {
        "beta-only" => WikilinkResolution::Qualify {
            target_kb: "beta".to_owned(),
            target_id: "beta-only".to_owned(),
        },
        "local-ok" => WikilinkResolution::KeepInScope,
        "ambig-id" => WikilinkResolution::Ambiguous,
        _ => WikilinkResolution::Missing,
    });
    assert!(!second.changed);
    assert_eq!(second.content, res.content);
    assert!(second.rewrites.is_empty());
    assert_eq!(second.ambiguous_skipped, 1);
    assert_eq!(second.missing_skipped, 1);
}

fn resolve_fixture(target: &str) -> WikilinkResolution {
    match target {
        "beta-only" | "notes/beta-only" => WikilinkResolution::Qualify {
            target_kb: "beta".to_owned(),
            target_id: "beta-only".to_owned(),
        },
        "local-ok" => WikilinkResolution::KeepInScope,
        "ambig-id" => WikilinkResolution::Ambiguous,
        _ => WikilinkResolution::Missing,
    }
}

#[test]
fn qualify_bare_wikilinks_respects_nested_and_mixed_fences_and_inline_backticks() {
    let original = concat!(
        "---\r\n",
        "id: fence-test\r\n",
        "title: Fence Test\r\n",
        "type: note\r\n",
        "prose_block: |\r\n",
        "  Frontmatter block prose [[beta-only]] and [[beta-only|Alias]] must stay untouched.\r\n",
        "---\r\n",
        "\r\n",
        "````markdown\r\n",
        "Outer 4-backtick fence:\r\n",
        "```rust\r\n",
        "[[beta-only]]\r\n",
        "```\r\n",
        "Still inside 4-backtick fence: [[beta-only|Inside]]\r\n",
        "````\r\n",
        "\r\n",
        "~~~\r\n",
        "Outer tilde fence:\r\n",
        "```\r\n",
        "[[beta-only]]\r\n",
        "```\r\n",
        "Still inside tilde fence: [[beta-only#Sec]]\r\n",
        "~~~\r\n",
        "\r\n",
        "```\r\n",
        "```not-closing\r\n",
        "~~~still-inside\r\n",
        "[[beta-only]]\r\n",
        "```\r\n",
        "\r\n",
        "~~~~\r\n",
        "~~~\r\n",
        "[[beta-only]]\r\n",
        "~~~~\r\n",
        "\r\n",
        "```[[beta-only]]``` inline triple-backtick followed by [[beta-only]]\r\n",
        "Unclosed `backtick does not hide [[beta-only]]\r\n",
    );

    let res = qualify_bare_wikilinks(original, resolve_fixture);
    assert!(res.changed);
    assert_eq!(res.rewrites.len(), 2);
    assert!(res.content.contains(
        "Frontmatter block prose [[beta-only]] and [[beta-only|Alias]] must stay untouched.\r\n"
    ));
    assert!(res
        .content
        .contains("Still inside 4-backtick fence: [[beta-only|Inside]]\r\n"));
    assert!(res
        .content
        .contains("Still inside tilde fence: [[beta-only#Sec]]\r\n"));
    assert!(res
        .content
        .contains("```[[beta-only]]``` inline triple-backtick followed by [[beta:beta-only]]\r\n"));
    assert!(res
        .content
        .contains("Unclosed `backtick does not hide [[beta:beta-only]]\r\n"));
    assert!(!res.content.replace("\r\n", "").contains('\n'));

    // `parse_entry` shares the same nested/mixed fence rules so fenced links/headings are ignored too.
    let parsed = parse_entry(&res.content).unwrap();
    assert_eq!(parsed.wikilinks.len(), 2);
    assert!(parsed
        .wikilinks
        .iter()
        .all(|wl| wl.kb.as_deref() == Some("beta") && wl.target_id == "beta-only"));
}

#[test]
fn qualify_bare_wikilinks_handles_adjacent_links_triple_brackets_and_stage0_bom_crlf() {
    let original = concat!(
        "\u{feff}# Stage-0 Heading — UTF-8\r\n",
        "\r\n",
        "Adjacent: [[beta-only]][[beta-only|Two]][[local-ok]][[beta-only#H]][[beta-only^b]][[notes/beta-only|Rel]]\r\n",
        "Triple brackets: [[[beta-only]]] and trailing [[beta-only]] and [[ambig-id]][[missing-id]].\r\n",
    );

    let res = qualify_bare_wikilinks(original, resolve_fixture);
    assert!(res.changed);
    assert_eq!(res.rewrites.len(), 6);
    assert_eq!(res.ambiguous_skipped, 1);
    assert!(res.content.starts_with('\u{feff}'));
    assert!(!res.content.replace("\r\n", "").contains('\n'));
    assert!(res.content.contains(
        "Adjacent: [[beta:beta-only]][[beta:beta-only|Two]][[local-ok]][[beta:beta-only#H]][[beta:beta-only^b]][[beta:beta-only|Rel]]\r\n"
    ));
    assert!(res.content.contains(
        "Triple brackets: [[[beta-only]]] and trailing [[beta:beta-only]] and [[ambig-id]][[missing-id]].\r\n"
    ));

    let second = qualify_bare_wikilinks(&res.content, resolve_fixture);
    assert!(!second.changed);
    assert_eq!(second.content, res.content);
}

#[test]
fn qualify_bare_wikilinks_skips_escaped_indented_code_unclosed_outer_and_empty_prefix() {
    let original = concat!(
        "---\n",
        "id: stage3-patch\n",
        "title: Stage3 Patch\n",
        "type: note\n",
        "---\n",
        "Escaped \\[[beta-only]] and double-escaped \\\\[[beta-only]].\n",
        "\n",
        "    [[beta-only]]\n",
        "\t[[beta-only]]\n",
        "\n",
        "Paragraph before list:\n",
        "\n",
        "    - List item with [[beta-only]] should qualify\n",
        "Unclosed [[outer [[beta-only]] and empty prefix [[:beta-only]].\n",
    );

    let res = qualify_bare_wikilinks(original, resolve_fixture);
    assert!(res.changed);
    // Double backslash \\[[beta-only]], indented list item [[beta-only]], and inner [[beta-only]] after unclosed [[ qualify (3).
    assert_eq!(res.rewrites.len(), 3, "rewrites: {:?}", res.rewrites);
    assert!(res
        .content
        .contains("Escaped \\[[beta-only]] and double-escaped \\\\[[beta:beta-only]].\n"));
    assert!(res
        .content
        .contains("\n    [[beta-only]]\n\t[[beta-only]]\n"));
    assert!(res
        .content
        .contains("    - List item with [[beta:beta-only]] should qualify\n"));
    assert!(res
        .content
        .contains("Unclosed [[outer [[beta:beta-only]] and empty prefix [[:beta-only]].\n"));

    let parsed = parse_entry(&res.content).unwrap();
    assert!(!parsed
        .wikilinks
        .iter()
        .any(|wl| wl.kb.as_deref() == Some("")));
}
