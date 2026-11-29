use super::*;

#[test]
fn historical_prior_wire_admits_only_hashes_and_permission_bits() {
    let valid = format!(
        r#"{{"kind":"file","hash":"{}","mode":4095}}"#,
        "A0".repeat(32)
    );
    let prior: Prior = serde_json::from_str(&valid).unwrap();
    let Prior::File { hash, mode } = prior else {
        panic!("expected saved file")
    };
    assert_eq!(hash.as_str(), "A0".repeat(32));
    assert_eq!(mode.bits(), 0o7777);
    for invalid in [
        r#"{"kind":"file","hash":"../outside","mode":420}"#.to_string(),
        format!(
            r#"{{"kind":"file","hash":"{}","mode":4096}}"#,
            "ab".repeat(32)
        ),
        format!(
            r#"{{"kind":"file","hash":"{}","mode":-1}}"#,
            "ab".repeat(32)
        ),
        format!(
            r#"{{"kind":"file","hash":"{}","mode":420}}"#,
            "z0".repeat(32)
        ),
    ] {
        assert!(
            serde_json::from_str::<Prior>(&invalid).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn captured_blob_is_private_and_corrupt_bytes_cannot_restore() {
    let temporary = tempfile::tempdir().unwrap();
    let home = crate::fs::open(temporary.path()).unwrap();
    let identity = store_blob(&home, b"abc").unwrap();
    assert_eq!(
        identity.as_str(),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_eq!(read_blob(&home, &identity).unwrap(), b"abc");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(identity.path_in(temporary.path()))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
        assert_eq!(
            std::fs::metadata(temporary.path().join("prior"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o700
        );
    }
    std::fs::write(identity.path_in(temporary.path()), b"corrupt").unwrap();
    assert_eq!(
        read_blob(&home, &identity).unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    // Capturing the genuine original again quarantines the corrupt object and
    // re-establishes the admitted prior without changing its wire identity.
    assert_eq!(store_blob(&home, b"abc").unwrap(), identity);
    assert_eq!(read_blob(&home, &identity).unwrap(), b"abc");
}

#[test]
fn pre_2026_09_27_prior_wire_still_decodes_and_rewrites_current() {
    let hash = "a6d063e6cb44ce074acdc772d43f4a6e6b921aa1490679852be274d961985f1a";
    let file: Prior = serde_json::from_str(&format!(
        r#"{{"kind":"file","content":"{hash}","mode":420}}"#
    ))
    .unwrap();
    let Prior::File { hash: id, mode } = &file else {
        panic!("expected saved file")
    };
    assert_eq!((id.as_str(), mode.bits()), (hash, 0o644));
    // Only the current shape is ever written back.
    assert_eq!(
        serde_json::to_string(&file).unwrap(),
        format!(r#"{{"kind":"file","hash":"{hash}","mode":420}}"#)
    );
    let link: Prior =
        serde_json::from_str(r#"{"kind":"symlink","content":"../dotfiles/x"}"#).unwrap();
    assert_eq!(
        link,
        Prior::Symlink {
            target: "../dotfiles/x".into()
        }
    );
    for invalid in [
        // no invented permission bits
        format!(r#"{{"kind":"file","content":"{hash}"}}"#),
        // the same identity rules as the current shape
        r#"{"kind":"file","content":"../outside","mode":420}"#.to_string(),
        format!(r#"{{"kind":"file","content":"{hash}","mode":4096}}"#),
        format!(r#"{{"kind":"file","content":"{hash}","mode":420,"extra":1}}"#),
        format!(r#"{{"kind":"file","content":"{hash}","hash":"{hash}","mode":420}}"#),
        r#"{"kind":"socket","content":"x"}"#.to_string(),
    ] {
        assert!(
            serde_json::from_str::<Prior>(&invalid).is_err(),
            "{invalid}"
        );
    }
}

/// The shape of a real 2026-08-31 generation that broke `gc` on 0.60/0.61.
#[test]
fn a_pre_2026_09_27_generation_manifest_decodes() {
    let manifest = r#"{
      "number": 1,
      "modules": {
        "helix": {
          "store_path": "/home/u/.local/share/gripsack/store/2928c47a1f13b15a0d811f1abd7a9adf-helix",
          "entries": [{"from": "configs/helix/config.toml", "to": "~/.config/helix/config.toml",
            "mode": "owned",
            "hash": "07b7141180ab658900c4b0eb2c47f37e6b76eb4d45f5d9e1411378e8e6eb6a25",
            "prior": {"kind": "file",
              "content": "a6d063e6cb44ce074acdc772d43f4a6e6b921aa1490679852be274d961985f1a",
              "mode": 420}}],
          "env": [],
          "tree256": "2928c47a1f13b15a0d811f1abd7a9adf3e6358929409d89ae7423fe057201b39"
        }
      }
    }"#;
    let generation: crate::store::generations::Generation = serde_json::from_str(manifest).unwrap();
    let entry = &generation.deployments["helix"].entries[0];
    assert!(matches!(entry.prior, Some(Prior::File { .. })));
}
