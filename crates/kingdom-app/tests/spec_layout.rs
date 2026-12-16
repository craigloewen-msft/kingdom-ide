//! The spec on a work order page is the longest text there, so it must span
//! the full width of the fact list rather than being squeezed into the narrow
//! value column, and it must be set at a readable size, not `small`.

fn read(rel: &str) -> String {
    std::fs::read_to_string(format!("{}/{rel}", env!("CARGO_MANIFEST_DIR"))).expect(rel)
}

fn spec_markup() -> String {
    let src = read("src/components/factory/order.rs");
    let at = src.find("\"What the spec promised\"").expect("spec entry");
    let start = src[..at].rfind("<dt").expect("spec <dt>");
    let end = at + src[at..].find("</dd>").expect("spec </dd>");
    src[start..end].to_string()
}

#[test]
fn spec_spans_the_full_width_of_the_fact_list() {
    let markup = spec_markup();
    assert!(
        markup.contains("kv-wide"),
        "the spec entry is not marked to span the fact list: {markup}"
    );
    let css = read("../../style/factory/_primitives.scss");
    let rule = css
        .find(".kv-wide")
        .map(|i| &css[i..])
        .expect("no .kv-wide rule");
    let rule = &rule[..rule.find('}').unwrap()];
    assert!(rule.contains("grid-column: 1 / -1"), "{rule}");
}

#[test]
fn spec_text_is_not_shrunk_to_small() {
    let markup = spec_markup();
    let prose = &markup[markup.find("Prose").expect("spec prose")..];
    let prose = &prose[..prose.find("/>").unwrap()];
    assert!(!prose.contains("small"), "spec prose is set small: {prose}");
}
