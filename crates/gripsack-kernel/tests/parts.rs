//! Spec: docs/spec/select.md
//!
//! `parts::assemble` on the RFC's examples (docs/rfcs/2026-12-06-url-tool-parts.md).

use gripsack_kernel::parts::{Assembled, Part, assemble, clash};

fn path(text: &str) -> Vec<Vec<u8>> {
    text.split('/').map(|c| c.as_bytes().to_vec()).collect()
}

fn part(text: &str, entries: usize) -> Part {
    Part {
        path: path(text),
        entries,
    }
}

fn tree(parts: &[Part]) -> Option<Vec<(usize, usize)>> {
    match assemble(parts) {
        Assembled::Tree(out) => Some(out),
        Assembled::Clash(..) => None,
    }
}

fn clashed(parts: &[Part]) -> Option<(usize, usize)> {
    match assemble(parts) {
        Assembled::Tree(_) => None,
        Assembled::Clash(i, j) => Some((i, j)),
    }
}

#[test]
fn the_rfc_examples_assemble_part_by_part() {
    // Two bare fonts: one entry each, at the part's path.
    let fonts = [
        part("MartianMono-Regular.ttf", 1),
        part("MartianMono-Bold.ttf", 1),
    ];
    assert_eq!(tree(&fonts), Some(vec![(0, 0), (1, 0)]));
    // Two packages, each an archive of several entries, under directories
    // that share a parent but do not nest.
    let packages = [part("cetz/0.3.4", 3), part("tablex/0.0.9", 2)];
    assert_eq!(
        tree(&packages),
        Some(vec![(0, 0), (0, 1), (0, 2), (1, 0), (1, 1)])
    );
    let siblings = [part("preview/cetz", 1), part("preview/tablex", 1)];
    assert_eq!(tree(&siblings), Some(vec![(0, 0), (1, 0)]));
    // An archive that unpacked to nothing places nothing.
    assert_eq!(tree(&[part("empty", 0)]), Some(vec![]));
    assert_eq!(tree(&[]), Some(vec![]));
}

#[test]
fn equal_nested_and_case_equal_paths_clash() {
    let cases: [(&str, &str, bool); 8] = [
        ("a", "a", true),
        ("fonts", "fonts/extra", true),
        ("fonts/extra", "fonts", true),
        ("Fonts", "fonts", true),
        ("FONTS/x", "fonts", true),
        ("fonts", "fonts-extra", false),
        ("a/b", "a/c", false),
        ("ß", "SS", false),
    ];
    for (a, b, expected) in cases {
        assert_eq!(clash(&path(a), &path(b)), expected, "{a} {b}");
        assert_eq!(
            clashed(&[part("other", 1), part(a, 1), part(b, 1)]),
            expected.then_some((1, 2)),
            "{a} {b}"
        );
    }
    // The first pair in the order given, whatever comes after it.
    let parts = [part("x", 1), part("y", 1), part("X", 1), part("Y", 1)];
    assert_eq!(clashed(&parts), Some((0, 2)));
}
