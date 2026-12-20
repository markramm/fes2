//! Pure byte-preserving YAML/Markdown span patcher and `.kb/meta/` JSONL codec.
//!
//! Zero filesystem or SQLite I/O: operates strictly on in-memory `&str` buffers.

pub mod anchor;
pub mod document;
mod frontmatter_scan;
mod markdown_embeds;
mod markdown_scan;
pub mod patcher;
mod patcher_body;
mod patcher_list;
mod patcher_list_split;
mod patcher_list_split_flow;
#[cfg(test)]
mod patcher_tests;
mod patcher_wikilinks;
pub mod yaml_emit;

pub use anchor::{
    collapse_ascii_whitespace, compute_blake3_hex, compute_stale_anchor_diff, compute_target_hash,
    encode_meta_jsonl_line, evaluate_verification, evaluate_verification_with_superseded_layers,
    extract_target_excerpt, parse_meta_jsonl, truncate_anchored_excerpt,
    MAX_ANCHORED_EXCERPT_BYTES,
};
pub use document::{
    build_outline_from_body, compute_layer_hashes, parse_entry, parse_entry_lenient, BlockSpan,
    FrontmatterKeySpan, HeadingSpan, ParsedEntry, WikilinkRef,
};
pub use markdown_embeds::AssetEmbedRef;
pub use patcher::{
    apply_patch_ops, qualify_bare_wikilinks, render_unified_diff,
    verify_untouched_frontmatter_keys, LazyParsedEntry, PatchedDocument, RewrittenWikilinks,
    WikilinkResolution, WikilinkRewrite,
};
pub use patcher_list_split::try_surgical_strip_list_item_subkeys;
pub use yaml_emit::{
    create_entry_markdown, format_yaml_key, format_yaml_scalar, format_yaml_top_level_field,
    NewEntrySpec,
};
