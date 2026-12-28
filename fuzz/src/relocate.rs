//! Spec: docs/spec/store.md
//!
//! Conda prefix relocation parsers and binary/text rewriter over arbitrary
//! bytes (#825). Asserts length preservation and exact non-match offset
//! invariance for `Mode::Binary`.

use gripsack_engine::fetch::conda::relocate::{self, Mode, Placeholder, RelocateError};

pub fn exercise(input: &[u8]) {
    let _ = relocate::from_paths_json(input);
    if let Ok(text) = std::str::from_utf8(input) {
        let _ = relocate::from_has_prefix(text);
    }

    if input.len() < 3 {
        return;
    }
    let mode = if input[0] & 1 == 0 {
        Mode::Binary
    } else {
        Mode::Text
    };
    let placeholder_len = (input[1] as usize) % 64;
    let prefix_len = (input[2] as usize) % 64;
    let rest = &input[3..];
    if rest.len() < placeholder_len + prefix_len {
        return;
    }
    let placeholder = rest[..placeholder_len].to_vec();
    let prefix = &rest[placeholder_len..placeholder_len + prefix_len];
    let payload = &rest[placeholder_len + prefix_len..];
    let rule = Placeholder {
        placeholder: placeholder.clone(),
        mode,
    };
    let result = relocate::rewrite(payload, &rule, prefix);
    if mode == Mode::Binary {
        let has_match =
            !placeholder.is_empty() && payload.windows(placeholder.len()).any(|w| w == placeholder);
        if has_match && prefix.len() > placeholder.len() {
            assert!(matches!(result, Err(RelocateError::TooLong { .. })));
            return;
        }
        let out = result.expect("valid binary rewrite must succeed");
        assert_eq!(out.len(), payload.len());
        let mut touched = vec![false; payload.len()];
        if !placeholder.is_empty() {
            let mut at = 0;
            while let Some(rel) = payload[at..]
                .windows(placeholder.len())
                .position(|w| w == placeholder)
            {
                let start = at + rel;
                let end = payload[start..]
                    .iter()
                    .position(|&b| b == 0)
                    .map_or(payload.len(), |n| start + n);
                for flag in &mut touched[start..end] {
                    *flag = true;
                }
                at = end;
            }
        }
        for (index, (&before, &after)) in payload.iter().zip(out.iter()).enumerate() {
            if !touched[index] {
                assert_eq!(
                    before, after,
                    "binary rewrite modified byte at offset {index} outside C-string match window"
                );
            }
        }
    }
}
