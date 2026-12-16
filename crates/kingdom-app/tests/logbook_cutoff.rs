//! WO-180: the logbook was cut off. A `<details>` element wraps its content in
//! an internal box, so a flex column (and fixed height) set on the `<details>`
//! never reaches the conversation: it grows past the card and is clipped.
//! The bounded column must live on a plain element inside the `<details>`.

fn read(rel: &str) -> String {
    std::fs::read_to_string(format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))).expect(rel)
}

fn block(src: &str, selector: &str) -> Option<String> {
    let start = src.find(selector)?;
    let rest = &src[start..];
    let open = rest.find('{')?;
    let mut depth = 0;
    for (i, c) in rest[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(rest[..open + i + 1].to_string());
                }
            }
            _ => {}
        }
    }
    None
}

#[test]
fn logbook_content_scrolls_inside_a_bounded_body_not_the_details() {
    let order = read("src/components/factory/order.rs");
    assert!(
        order.contains("class=\"logbook-body\""),
        "the logbook's content must sit in a plain <div class=\"logbook-body\"> inside the <details>"
    );
    let scss = read("../../style/factory/_floor.scss");
    if let Some(card) = block(&scss, ".card.logbook") {
        assert!(
            !card.contains("display: flex") && !card.contains("overflow: hidden"),
            "the <details> itself must not be the clipped flex column: {card}"
        );
    }
    let body = block(&scss, ".logbook-body").expect(".logbook-body rule");
    assert!(body.contains("vh"), "body needs a viewport height: {body}");
    assert!(
        body.contains("display: flex") && body.contains("flex-direction: column"),
        "body must be a column: {body}"
    );
    assert!(
        body.contains("min-height: 0"),
        "chamber must be allowed to shrink: {body}"
    );
}
