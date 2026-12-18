//! On a small or short screen the work item page must scroll as one page:
//! the header (title, stepper, actions) must not stay pinned over it, and the
//! rail must not be a second scroller with a guessed height. Pinning is only
//! allowed inside a media query that guarantees both width and height.

fn floor() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../style/factory/_floor.scss"
    ))
    .expect("read _floor.scss")
}

/// Every rule written at column 0 (so not inside a media query) that opens
/// with `selector`, as its balanced block.
fn unconditional_blocks(scss: &str, selector: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut offset = 0;
    for line in scss.split_inclusive('\n') {
        if line.starts_with(selector) {
            let rest = &scss[offset..];
            let mut depth = 0;
            for (i, c) in rest.char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            out.push(rest[..=i].to_string());
                            break;
                        }
                    }
                    _ => {}
                }
            }
        }
        offset += line.len();
    }
    out
}

#[test]
fn item_header_is_not_pinned_on_every_screen() {
    let scss = floor();
    let blocks = unconditional_blocks(&scss, ".item-top {");
    assert!(!blocks.is_empty(), "expected an .item-top rule");
    for b in blocks {
        assert!(!b.contains("sticky"),
            "the work item header must scroll away on small/short screens; it is pinned unconditionally: {b}");
    }
}

#[test]
fn item_rail_is_not_a_fixed_height_sticky_scroller_on_every_screen() {
    let scss = floor();
    let blocks = unconditional_blocks(&scss, ".item-rail {");
    assert!(!blocks.is_empty(), "expected an .item-rail rule");
    for b in blocks {
        assert!(
            !b.split(".rail-tabs").next().unwrap().contains("sticky"),
            "the rail must not be pinned unconditionally: {b}"
        );
        assert!(
            !b.split(".rail-tabs")
                .next()
                .unwrap()
                .contains("100vh - 300px"),
            "the rail must not use a guessed viewport height outside a sized media query: {b}"
        );
    }
}
