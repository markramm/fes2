#![allow(clippy::unwrap_used)]

use fes2_patch::{qualify_bare_wikilinks, WikilinkResolution};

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
