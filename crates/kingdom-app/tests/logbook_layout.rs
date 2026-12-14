//! The work order's logbook must be held to the height of the screen, with
//! its messages scrolling inside it and the prompt box pinned at the bottom,
//! rather than growing the page without end.

fn logbook_rule() -> String {
    let scss = std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../style/factory/_floor.scss"
    ))
    .expect("read _floor.scss");
    let start = scss.find(".card.logbook").expect(".card.logbook rule");
    let rest = &scss[start..];
    let open = rest.find('{').unwrap();
    // Take the balanced block.
    let mut depth = 0;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return rest[..open + i + 1].to_string();
                }
            }
            _ => {}
        }
    }
    panic!("unbalanced .card.logbook rule");
}

#[test]
fn logbook_is_bounded_to_the_viewport_and_scrolls_inside() {
    let rule = logbook_rule();
    assert!(
        rule.contains("vh") || rule.contains("dvh"),
        "logbook needs a height tied to the viewport, got: {rule}"
    );
    assert!(
        rule.contains("display: flex") && rule.contains("flex-direction: column"),
        "logbook must lay out as a column so the prompt stays at the bottom, got: {rule}"
    );
    assert!(
        rule.contains("overflow"),
        "logbook must contain its overflow so messages scroll inside, got: {rule}"
    );
}
