//! Arguments of `fes artifact` and their conversion to engine requests. An artifact is a source
//! file kept unchanged, either under `.kb/artifacts/` or by reference to an external archive.

use crate::proviso_common::parse_proviso_json;
use clap::{Subcommand, ValueEnum};
use fes2_model::{
    ArtifactAttachLayerRequest, ArtifactAttachRequest, ArtifactIngestProvisoRequest,
    ArtifactLayerKind, ArtifactSliceRequest, ArtifactVerifyRequest, ErrorCode, FesError, Request,
};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CliArtifactLayerKind {
    #[value(alias = "extracted_text", alias = "extracted", alias = "text")]
    ExtractedText,
    #[value(alias = "ocr_text", alias = "ocr")]
    OcrText,
    Transcript,
    #[value(alias = "table_csv", alias = "csv")]
    TableCsv,
    #[value(alias = "structured_json", alias = "json")]
    StructuredJson,
    Screenshot,
}

impl From<CliArtifactLayerKind> for ArtifactLayerKind {
    fn from(value: CliArtifactLayerKind) -> Self {
        match value {
            CliArtifactLayerKind::ExtractedText => Self::ExtractedText,
            CliArtifactLayerKind::OcrText => Self::OcrText,
            CliArtifactLayerKind::Transcript => Self::Transcript,
            CliArtifactLayerKind::TableCsv => Self::TableCsv,
            CliArtifactLayerKind::StructuredJson => Self::StructuredJson,
            CliArtifactLayerKind::Screenshot => Self::Screenshot,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum ArtifactSubcommand {
    /// Attach an immutable raw source artifact (local `.kb/artifacts/` blob or zero-copy external archive ref)
    Attach {
        /// Local primary-source file to hash and store immutably (omit when using `--archive-root` + `--source-hash`)
        file: Option<PathBuf>,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Archive root name configured in `.fes2-library.toml` (external or in-tree) or `kb.yaml` (in-KB only) for zero-copy attach
        #[arg(long = "archive-root")]
        archive_root: Option<String>,
        /// SHA-256 digest in `--archive-root` (`sha256:<hex>` or `<64-hex>`)
        #[arg(long = "source-hash")]
        source_hash: Option<String>,
        /// External URL, docket/filing reference, or source citation
        #[arg(long = "source-ref", visible_alias = "source")]
        source_ref: Option<String>,
        /// Optional capture identifier (e.g. Proviso `#cap=<id>`)
        #[arg(long = "capture-id")]
        capture_id: Option<String>,
    },
    /// Attach an immutable derived layer (`extracted_text`, `ocr_text`, `transcript`, `table_csv`, `structured_json`, `screenshot`)
    AttachLayer {
        /// Raw source artifact SHA-256 digest (`sha256:<hex>` or `<64-hex>`)
        source_hash: String,
        /// Derived layer kind
        #[arg(long = "kind", value_enum)]
        kind: CliArtifactLayerKind,
        /// Local derived layer file to hash and store immutably
        #[arg(long = "file")]
        file: Option<PathBuf>,
        /// External archive root name for zero-copy layer registration
        #[arg(long = "archive-root")]
        archive_root: Option<String>,
        /// Layer SHA-256 digest in `--archive-root`
        #[arg(long = "layer-hash")]
        layer_hash: Option<String>,
        /// Processor / OCR / ASR model identifier (e.g. `tesseract-5`, `pypdf`, `whisper`)
        #[arg(long = "processor")]
        processor: Option<String>,
        /// Whether text comes verbatim from native document text stream (`true`) vs OCR/ASR (`false`)
        #[arg(long = "verbatim-text-layer")]
        verbatim_text_layer: Option<bool>,
        /// Older `layer_hash` explicitly superseded by this layer (flags anchored verifications stale)
        #[arg(long = "supersedes-layer", visible_alias = "supersedes")]
        supersedes_layer: Option<String>,
        /// Optional source URL or citation
        #[arg(long = "source-ref", visible_alias = "source")]
        source_ref: Option<String>,
        /// Optional capture identifier
        #[arg(long = "capture-id")]
        capture_id: Option<String>,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },
    /// Zero-copy ingest raw blobs and derived layers from a Proviso JSON bundle (`--from-proviso <PATH|->`)
    Ingest {
        /// Proviso JSON bundle file path (`-` for stdin)
        #[arg(long = "from-proviso")]
        from_proviso: PathBuf,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
        /// Explicit configured archive root name (defaults to configured `proviso_manifest` root)
        #[arg(long = "archive-root")]
        archive_root: Option<String>,
        /// Optional processor override for ingested layers
        #[arg(long = "processor")]
        processor: Option<String>,
        /// Older `layer_hash` explicitly superseded by the ingested text/OCR layer
        #[arg(long = "supersedes-layer", visible_alias = "supersedes")]
        supersedes_layer: Option<String>,
    },
    /// Verify local `.kb/artifacts/` blobs and external archive references against SHA-256 digests
    Verify {
        /// Optional knowledge base name (defaults to all readable KBs)
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },
    /// Extract a verifiable 1-based line/row slice (`line:1420`, `lines:1420-1435`) from an artifact
    Slice {
        /// Artifact `layer_hash` or `source_hash` (`sha256:<hex>` or `<64-hex>`)
        hash: String,
        /// Positional slice locator (`line:<N>` or `lines:<start>-<end>`)
        locator_pos: Option<String>,
        /// Explicit slice locator (`line:<N>` or `lines:<start>-<end>`)
        #[arg(long = "locator")]
        locator: Option<String>,
        /// Specific derived `layer_hash` when `<HASH>` is a raw `source_hash`
        #[arg(long = "layer-hash")]
        layer_hash: Option<String>,
        /// Optional knowledge base name
        #[arg(short = 'k', long = "kb")]
        kb: Option<String>,
    },
}

pub(crate) fn build_artifact_request(
    sub: ArtifactSubcommand,
    base_cwd: &Path,
) -> Result<Request, FesError> {
    match sub {
        ArtifactSubcommand::Attach {
            file,
            kb,
            archive_root,
            source_hash,
            source_ref,
            capture_id,
        } => Ok(Request::ArtifactAttach(ArtifactAttachRequest {
            kb,
            file: file.map(|p| resolve_path(base_cwd, p)),
            archive_root,
            source_hash,
            source_ref,
            capture_id,
            data: BTreeMap::new(),
        })),
        ArtifactSubcommand::AttachLayer {
            source_hash,
            kind,
            file,
            archive_root,
            layer_hash,
            processor,
            verbatim_text_layer,
            supersedes_layer,
            source_ref,
            capture_id,
            kb,
        } => Ok(Request::ArtifactAttachLayer(ArtifactAttachLayerRequest {
            kb,
            source_hash,
            layer_kind: kind.into(),
            file: file.map(|p| resolve_path(base_cwd, p)),
            content: None,
            archive_root,
            layer_hash,
            processor,
            verbatim_text_layer,
            supersedes_layer_hash: supersedes_layer,
            source_ref,
            capture_id,
            data: BTreeMap::new(),
        })),
        ArtifactSubcommand::Ingest {
            from_proviso,
            kb,
            archive_root,
            processor,
            supersedes_layer,
        } => {
            let resolved = if from_proviso == Path::new("-") {
                from_proviso
            } else {
                resolve_path(base_cwd, from_proviso)
            };
            let payload = parse_proviso_json(&resolved)?;
            Ok(Request::ArtifactIngestProviso(
                ArtifactIngestProvisoRequest {
                    kb,
                    payload,
                    archive_root,
                    processor,
                    supersedes_layer_hash: supersedes_layer,
                },
            ))
        }
        ArtifactSubcommand::Verify { kb } => {
            Ok(Request::ArtifactVerify(ArtifactVerifyRequest { kb }))
        }
        ArtifactSubcommand::Slice {
            hash,
            locator_pos,
            locator,
            layer_hash,
            kb,
        } => {
            let effective_locator = locator.or(locator_pos).ok_or_else(|| {
                FesError::new(
                    ErrorCode::InvalidArgument,
                    "artifact slice requires a locator (e.g. 'line:1420' or '--locator lines:1420-1435')",
                )
            })?;
            Ok(Request::ArtifactSlice(ArtifactSliceRequest {
                kb,
                hash,
                layer_hash,
                locator: effective_locator,
            }))
        }
    }
}

fn resolve_path(base_cwd: &Path, path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else {
        base_cwd.join(path)
    }
}
