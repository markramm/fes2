use fes2_engine::discover_library;
use fes2_engine::library_archives::{
    decode_tsv_escapes, resolve_configured_archive_hash, validate_proviso_stored_name,
    verify_configured_archive_blob, BlobVerifyStatus, ProvisoLayerKind, ProvisoManifestArchive,
    LEGACY_MANIFEST_FILENAME, PROVISO_MANIFEST_FILENAME,
};
use fes2_engine::sha256::sha256_bytes_hex;
use fes2_model::{ArchiveRootKind, ErrorCode};
use std::fs;
use tempfile::TempDir;

#[test]
fn parses_proviso_manifest_6_and_7_col_escapes_and_capture_triples() {
    let tmp = TempDir::new().unwrap();
    let archive_dir = tmp.path().join("proviso-archive");
    fs::create_dir_all(&archive_dir).unwrap();

    let raw_bytes = b"%PDF-1.7 primary filing bytes\n";
    let ext_bytes = b"Extracted text layer line 1\n";
    let shot_bytes = b"\x89PNG\r\n\x1a\nscreenshot-stub";
    let raw_sha = sha256_bytes_hex(raw_bytes);
    let ext_sha = sha256_bytes_hex(ext_bytes);
    let shot_sha = sha256_bytes_hex(shot_bytes);

    let raw_name = format!("filing.{}.pdf", &raw_sha[..12]);
    let ext_name = format!("filing.{}.txt", &ext_sha[..12]);
    let shot_name = format!("filing.{}.png", &shot_sha[..12]);
    fs::write(archive_dir.join(&raw_name), raw_bytes).unwrap();
    fs::write(archive_dir.join(&ext_name), ext_bytes).unwrap();
    fs::write(archive_dir.join(&shot_name), shot_bytes).unwrap();

    // Mix 6-column and 7-column TSV rows with %09/%0A/%0D escapes and #cap= triple
    let raw_len = raw_bytes.len();
    let ext_len = ext_bytes.len();
    let shot_len = shot_bytes.len();
    let manifest = [
        format!("2026-12-16T10:00:00Z\t{raw_name}\t{raw_sha}\t{raw_len}\tplaywright%09fetch#cap=cap-99\thttps://example.gov/doc?a=1%0Ab=2%0Dc=3\tapplication/pdf"),
        format!("2026-12-16T10:00:01Z\t{ext_name}\t{ext_sha}\t{ext_len}\tplaywright:extracted#cap=cap-99\thttps://example.gov/doc"),
        format!("2026-12-16T10:00:02Z\t{shot_name}\t{shot_sha}\t{shot_len}\tplaywright:screenshot#cap=cap-99\thttps://example.gov/doc\timage/png"),
    ]
    .join("\n")
        + "\n";
    fs::write(archive_dir.join(PROVISO_MANIFEST_FILENAME), manifest).unwrap();

    let archive = ProvisoManifestArchive::open(&archive_dir).unwrap();
    assert!(archive.manifest_errors().is_empty());
    assert_eq!(archive.entries().len(), 3);

    // Verify %09/%0A/%0D decoding in method and url
    assert_eq!(
        decode_tsv_escapes("a%09b%0Ac%0Dd%20keep"),
        "a\tb\nc\rd%20keep"
    );
    let resolved_raw = archive
        .resolve_hash(&format!("sha256:{raw_sha}"))
        .unwrap()
        .unwrap();
    assert_eq!(resolved_raw.stored_name, raw_name);
    assert_eq!(resolved_raw.entry.method, "playwright\tfetch#cap=cap-99");
    assert_eq!(
        resolved_raw.entry.url,
        "https://example.gov/doc?a=1\nb=2\rc=3"
    );
    assert_eq!(resolved_raw.entry.layer_kind, ProvisoLayerKind::Raw);
    assert_eq!(resolved_raw.entry.extra.as_deref(), Some("application/pdf"));

    // Verify capture triple indexing
    let triple = archive.capture_triple("cap-99").unwrap();
    assert_eq!(triple.raw.as_ref().unwrap().sha256, raw_sha);
    assert_eq!(triple.extracted.as_ref().unwrap().sha256, ext_sha);
    assert_eq!(triple.screenshot.as_ref().unwrap().sha256, shot_sha);

    // Verify live SHA-256 verification across all 3 layers
    for (sha, expected_len) in [
        (&raw_sha, raw_bytes.len() as u64),
        (&ext_sha, ext_bytes.len() as u64),
        (&shot_sha, shot_bytes.len() as u64),
    ] {
        let ver = archive.verify_blob(sha).unwrap();
        assert_eq!(ver.status, BlobVerifyStatus::Verified);
        assert_eq!(ver.actual_size, Some(expected_len));
    }

    // Unlisted valid hash returns NotInManifest / None
    let unlisted = sha256_bytes_hex(b"not-archived");
    assert!(archive.resolve_hash(&unlisted).unwrap().is_none());
    assert_eq!(
        archive.verify_blob(&unlisted).unwrap().status,
        BlobVerifyStatus::NotInManifest
    );
}

#[test]
fn falls_back_to_legacy_evidence_search_manifest_and_detects_missing_or_tampered_blobs() {
    let tmp = TempDir::new().unwrap();
    let archive_dir = tmp.path().join("legacy-archive");
    fs::create_dir_all(&archive_dir).unwrap();

    let good_bytes = b"immutable legacy record";
    let missing_bytes = b"deleted blob";
    let tampered_orig = b"original blob bytes";
    let good_sha = sha256_bytes_hex(good_bytes);
    let missing_sha = sha256_bytes_hex(missing_bytes);
    let tampered_sha = sha256_bytes_hex(tampered_orig);

    fs::write(archive_dir.join("good.pdf"), good_bytes).unwrap();
    fs::write(archive_dir.join("tampered.pdf"), b"TAMPERED BYTES!").unwrap();

    // Only legacy MANIFEST-evidence-search.txt exists (no MANIFEST-proviso.txt)
    let g_len = good_bytes.len();
    let m_len = missing_bytes.len();
    let t_len = tampered_orig.len();
    let legacy_tsv = [
        format!("2025-11-01T00:00:00Z\tgood.pdf\t{good_sha}\t{g_len}\thttp\thttps://example.org/good.pdf"),
        format!("2025-11-01T00:00:01Z\tmissing.pdf\t{missing_sha}\t{m_len}\thttp\thttps://example.org/missing.pdf"),
        format!("2025-11-01T00:00:02Z\ttampered.pdf\t{tampered_sha}\t{t_len}\thttp\thttps://example.org/tampered.pdf"),
    ]
    .join("\n")
        + "\n";
    fs::write(archive_dir.join(LEGACY_MANIFEST_FILENAME), legacy_tsv).unwrap();

    let archive = ProvisoManifestArchive::open(&archive_dir).unwrap();
    assert_eq!(
        archive.manifest_path().file_name().and_then(|s| s.to_str()),
        Some(LEGACY_MANIFEST_FILENAME)
    );
    assert_eq!(
        archive.verify_blob(&good_sha).unwrap().status,
        BlobVerifyStatus::Verified
    );

    // Missing file
    let err_missing = archive.resolve_hash(&missing_sha).unwrap_err();
    assert_eq!(err_missing.code, ErrorCode::NotFound);
    assert_eq!(
        archive.verify_blob(&missing_sha).unwrap().status,
        BlobVerifyStatus::MissingFile
    );

    // Tampered file
    let ver_tampered = archive.verify_blob(&tampered_sha).unwrap();
    assert_eq!(
        ver_tampered.status,
        BlobVerifyStatus::HashMismatch {
            expected: tampered_sha,
            actual: sha256_bytes_hex(b"TAMPERED BYTES!"),
        }
    );
}

#[test]
fn rejects_unsafe_stored_names_path_traversal_and_control_chars() {
    for bad_name in [
        "",
        ".",
        "..",
        ".hidden",
        ".env",
        "../escape.pdf",
        "sub/file.pdf",
        "sub\\file.pdf",
        "a..b.pdf",
        "C:drive.pdf",
        "bad\0null.pdf",
        "bad\x07ctrl.pdf",
    ] {
        let err = validate_proviso_stored_name(bad_name).unwrap_err();
        assert_eq!(
            err.code,
            ErrorCode::OutsideKbRoot,
            "expected OutsideKbRoot for '{bad_name}'"
        );
    }

    let tmp = TempDir::new().unwrap();
    let archive_dir = tmp.path().join("unsafe-archive");
    fs::create_dir_all(&archive_dir).unwrap();
    fs::write(tmp.path().join("outside-secret.txt"), b"top secret").unwrap();
    let secret_sha = sha256_bytes_hex(b"top secret");

    let evil_manifest = format!(
        "2026-12-16T00:00:00Z\t../outside-secret.txt\t{secret_sha}\t10\thttp\thttps://example.org/x\n"
    );
    fs::write(archive_dir.join(PROVISO_MANIFEST_FILENAME), evil_manifest).unwrap();

    let archive = ProvisoManifestArchive::open(&archive_dir).unwrap();
    assert_eq!(archive.manifest_errors().len(), 1);
    let err = archive.resolve_hash(&secret_sha).unwrap_err();
    assert_eq!(err.code, ErrorCode::OutsideKbRoot);
    assert!(matches!(
        archive.verify_blob(&secret_sha).unwrap().status,
        BlobVerifyStatus::UnsafePath { .. }
    ));
}

#[cfg(unix)]
#[test]
fn rejects_symlink_escaping_archive_root_for_blob_and_manifest() {
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let outside = tmp.path().join("outside-secret.pdf");
    fs::write(&outside, b"outside secret bytes").unwrap();
    let sha = sha256_bytes_hex(b"outside secret bytes");

    // 1. Symlinked blob inside archive root
    let archive_dir = tmp.path().join("sym-blob-archive");
    fs::create_dir_all(&archive_dir).unwrap();
    symlink(&outside, archive_dir.join("linked.pdf")).unwrap();
    let manifest =
        format!("2026-12-16T00:00:00Z\tlinked.pdf\t{sha}\t20\thttp\thttps://example.org/s\n");
    fs::write(archive_dir.join(PROVISO_MANIFEST_FILENAME), manifest).unwrap();

    let archive = ProvisoManifestArchive::open(&archive_dir).unwrap();
    let err = archive.resolve_hash(&sha).unwrap_err();
    assert_eq!(err.code, ErrorCode::OutsideKbRoot);
    assert!(matches!(
        archive.verify_blob(&sha).unwrap().status,
        BlobVerifyStatus::UnsafePath { .. }
    ));

    // 2. Symlinked MANIFEST-proviso.txt pointing outside archive root
    let sym_manifest_dir = tmp.path().join("sym-manifest-archive");
    fs::create_dir_all(&sym_manifest_dir).unwrap();
    let outside_manifest = tmp.path().join("outside-manifest.txt");
    fs::write(&outside_manifest, "").unwrap();
    symlink(
        &outside_manifest,
        sym_manifest_dir.join(PROVISO_MANIFEST_FILENAME),
    )
    .unwrap();
    let err_m = ProvisoManifestArchive::open(&sym_manifest_dir).unwrap_err();
    assert_eq!(err_m.code, ErrorCode::OutsideKbRoot);
}

#[test]
fn library_and_kb_archive_config_supports_cas_and_proviso_with_trust_rules() {
    let tmp = TempDir::new().unwrap();
    let workspace = tmp.path().join("workspace");
    let kb_dir = workspace.join("notes");
    let cas_dir = workspace.join("archives/cas");
    let prov_dir = workspace.join("archives/proviso");
    fs::create_dir_all(&kb_dir).unwrap();
    fs::create_dir_all(&cas_dir).unwrap();
    fs::create_dir_all(&prov_dir).unwrap();

    fs::write(
        kb_dir.join("kb.yaml"),
        "version: 2\nname: notes\ntypes:\n  note:\n    fields: {}\n",
    )
    .unwrap();

    let cas_bytes = b"cas blob payload";
    let cas_sha = sha256_bytes_hex(cas_bytes);
    fs::write(cas_dir.join(&cas_sha), cas_bytes).unwrap();

    let prov_bytes = b"proviso manifest payload";
    let prov_sha = sha256_bytes_hex(prov_bytes);
    fs::write(prov_dir.join("doc.pdf"), prov_bytes).unwrap();
    fs::write(
        prov_dir.join(PROVISO_MANIFEST_FILENAME),
        format!(
            "2026-12-16T00:00:00Z\tdoc.pdf\t{prov_sha}\t{}\thttp\thttps://example.gov/doc.pdf\n",
            prov_bytes.len()
        ),
    )
    .unwrap();

    // 1. Contained archives in .fes2-library.toml work without extra trust
    fs::write(
        workspace.join(".fes2-library.toml"),
        concat!(
            "library = \"archive-lib\"\n",
            "[kbs]\n",
            "notes = \"notes\"\n",
            "[archives.cas]\n",
            "path = \"archives/cas\"\n",
            "kind = \"cas_sha256\"\n",
            "[archives.proviso]\n",
            "path = \"archives/proviso\"\n",
            "kind = \"proviso_manifest\"\n",
        ),
    )
    .unwrap();

    let cache = tmp.path().join("cache");
    let ctx = discover_library(&workspace, Some(&cache)).unwrap();
    assert_eq!(ctx.archives().len(), 2);
    let cas_cfg = ctx.archive("cas").unwrap();
    assert_eq!(cas_cfg.kind, ArchiveRootKind::CasSha256);
    assert!(resolve_configured_archive_hash(cas_cfg, &cas_sha)
        .unwrap()
        .is_some());
    assert_eq!(
        verify_configured_archive_blob(cas_cfg, &cas_sha)
            .unwrap()
            .status,
        BlobVerifyStatus::Verified
    );

    let prov_cfg = ctx.archive("proviso").unwrap();
    assert_eq!(prov_cfg.kind, ArchiveRootKind::ProvisoManifest);
    assert_eq!(
        verify_configured_archive_blob(prov_cfg, &prov_sha)
            .unwrap()
            .status,
        BlobVerifyStatus::Verified
    );

    // 2. Untrusted .fes2-library.toml pointing outside workspace -> LibraryTrustViolation
    let external_dir = tmp.path().join("external-proviso");
    fs::create_dir_all(&external_dir).unwrap();
    fs::write(
        workspace.join(".fes2-library.toml"),
        format!(
            "library = \"archive-lib\"\n[kbs]\nnotes = \"notes\"\n[archives.ext]\npath = \"{}\"\nkind = \"proviso_manifest\"\n",
            external_dir.display()
        ),
    )
    .unwrap();
    let err = discover_library(&workspace, Some(&cache)).unwrap_err();
    assert_eq!(err.code, ErrorCode::LibraryTrustViolation);
}

#[test]
fn standalone_kb_yaml_archive_config_enforces_containment() {
    let tmp = TempDir::new().unwrap();
    let external_dir = tmp.path().join("external-proviso");
    fs::create_dir_all(&external_dir).unwrap();

    // Contained relative archive in standalone kb.yaml works
    let solo = tmp.path().join("solo-kb");
    let solo_arch = solo.join("local-archive");
    fs::create_dir_all(&solo_arch).unwrap();
    fs::write(solo_arch.join("solo.txt"), b"solo archive").unwrap();
    let solo_sha = sha256_bytes_hex(b"solo archive");
    fs::write(
        solo_arch.join(PROVISO_MANIFEST_FILENAME),
        format!("2026-12-16T00:00:00Z\tsolo.txt\t{solo_sha}\t12\thttp\thttps://example.org/solo\n"),
    )
    .unwrap();
    fs::write(
        solo.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: solo\n",
            "archives:\n",
            "  local:\n",
            "    path: \"local-archive\"\n",
            "    kind: proviso_manifest\n",
            "types:\n",
            "  note:\n",
            "    fields: {}\n",
        ),
    )
    .unwrap();
    let cache = tmp.path().join("cache");
    let solo_ctx = discover_library(&solo, Some(&cache)).unwrap();
    assert_eq!(
        verify_configured_archive_blob(solo_ctx.archive("local").unwrap(), &solo_sha)
            .unwrap()
            .status,
        BlobVerifyStatus::Verified
    );

    fs::write(
        solo.join("kb.yaml"),
        concat!(
            "version: 2\n",
            "name: solo\n",
            "archives:\n",
            "  escaped:\n",
            "    path: \"../external-proviso\"\n",
            "    kind: proviso_manifest\n",
            "types:\n",
            "  note:\n",
            "    fields: {}\n",
        ),
    )
    .unwrap();
    let esc_err = discover_library(&solo, Some(&cache)).unwrap_err();
    assert_eq!(esc_err.code, ErrorCode::LibraryTrustViolation);
}

#[cfg(unix)]
#[test]
fn verify_cas_blob_maps_symlinks_non_regular_and_missing_to_unified_status() {
    use fes2_engine::library_archives::ConfiguredArchiveRoot;
    use std::os::unix::fs::symlink;

    let tmp = TempDir::new().unwrap();
    let cas_dir = tmp.path().join("cas");
    fs::create_dir_all(&cas_dir).unwrap();
    let outside = tmp.path().join("outside-cas.bin");
    fs::write(&outside, b"outside secret cas blob").unwrap();
    let outside_sha = sha256_bytes_hex(b"outside secret cas blob");

    // 1. Flat symlink inside CAS root -> UnsafePath (matching ProvisoManifestArchive::verify_blob)
    symlink(&outside, cas_dir.join(&outside_sha)).unwrap();
    let cfg = ConfiguredArchiveRoot {
        name: "cas".to_owned(),
        root_dir: cas_dir.clone(),
        kind: ArchiveRootKind::CasSha256,
        read_only: true,
        unset_env_var: None,
        owner_kb: None,
    };
    let ver_sym = verify_configured_archive_blob(&cfg, &outside_sha).unwrap();
    assert!(
        matches!(ver_sym.status, BlobVerifyStatus::UnsafePath { .. }),
        "expected UnsafePath for symlinked CAS blob, got {:?}",
        ver_sym.status
    );
    assert_eq!(
        resolve_configured_archive_hash(&cfg, &outside_sha)
            .unwrap_err()
            .code,
        ErrorCode::OutsideKbRoot
    );

    // 2. Symlinked CAS shard directory -> UnsafePath
    let outside_shard = tmp.path().join("outside-shard");
    fs::create_dir_all(&outside_shard).unwrap();
    let sharded_sha = sha256_bytes_hex(b"sharded secret payload");
    fs::write(outside_shard.join(&sharded_sha), b"sharded secret payload").unwrap();
    symlink(&outside_shard, cas_dir.join(&sharded_sha[..2])).unwrap();
    let ver_shard = verify_configured_archive_blob(&cfg, &sharded_sha).unwrap();
    assert!(
        matches!(ver_shard.status, BlobVerifyStatus::UnsafePath { .. }),
        "expected UnsafePath for symlinked CAS shard dir, got {:?}",
        ver_shard.status
    );

    // 3. Non-regular entry (directory named as sha256) -> UnsafePath
    let dir_sha = sha256_bytes_hex(b"directory not file");
    fs::create_dir_all(cas_dir.join(&dir_sha)).unwrap();
    let ver_dir = verify_configured_archive_blob(&cfg, &dir_sha).unwrap();
    assert!(
        matches!(ver_dir.status, BlobVerifyStatus::UnsafePath { .. }),
        "expected UnsafePath for directory CAS entry, got {:?}",
        ver_dir.status
    );

    // 4. Missing CAS blob -> MissingFile
    let missing_sha = sha256_bytes_hex(b"never stored in cas");
    let ver_missing = verify_configured_archive_blob(&cfg, &missing_sha).unwrap();
    assert_eq!(ver_missing.status, BlobVerifyStatus::MissingFile);
}
