//! Parses an entry's Markdown and frontmatter and applies patch operations to its text, changing
//! only the bytes an operation names. Also hashes the text a meta record is anchored to, and
//! reads and writes `.kb/meta/` JSONL lines.
//!
//! Nothing here touches the filesystem or the index: every function works on in-memory strings.

pub mod anchor;
pub mod document;
mod frontmatter_scan;
mod markdown_embeds;
mod markdown_file_links;
mod markdown_links;
mod markdown_scan;
pub mod patcher;
pub mod yaml_emit;

pub use anchor::{
    collapse_ascii_whitespace, compute_blake3_hex, compute_stale_anchor_diff, compute_target_hash,
    encode_meta_jsonl_line, evaluate_verification, evaluate_verification_with_superseded_layers,
    extract_target_excerpt, parse_meta_jsonl, recorded_position, resolve_strict_jcs_field_value,
    truncate_anchored_excerpt, ItemAnchor, ItemAnchors, MAX_ANCHORED_EXCERPT_BYTES,
};
pub use document::{
    build_outline_from_body, compute_layer_hashes, parse_entry, parse_entry_lenient, BlockSpan,
    FrontmatterKeySpan, HeadingSpan, ParsedEntry, WikilinkRef,
};
pub use markdown_embeds::AssetEmbedRef;
pub use markdown_links::MarkdownLinkRef;
pub use patcher::list_split::try_surgical_strip_list_item_subkeys;
pub use patcher::{
    apply_patch_ops, link_target_names_entry, qualify_bare_wikilinks, relative_markdown_path,
    render_unified_diff, resolve_relative_markdown_path, rewrite_links_for_moved_entry,
    verify_untouched_frontmatter_keys, LazyParsedEntry, LinkEdit, MoveLinkSpec, PatchedDocument,
    RewrittenLinks, RewrittenWikilinks, WikilinkResolution, WikilinkRewrite,
};
pub use yaml_emit::{
    create_entry_markdown, format_yaml_key, format_yaml_scalar, format_yaml_top_level_field,
    NewEntrySpec,
};
