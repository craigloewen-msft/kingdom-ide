//! Lines changed from a pipeline of nodes to a track of steps, and added a
//! reasoning picker. Styling only the old markup leaves those elements bare.

const PAGE: &str = include_str!("../src/components/factory/lines.rs");
const STYLES: &str = include_str!("../../../style/factory/_measure.scss");

#[test]
fn station_track_styles_target_the_rendered_steps() {
    assert!(PAGE.contains("class=\"line-track small\""));
    assert!(PAGE.contains("class=\"line-step\""));
    assert!(
        STYLES.contains(".line-track") && STYLES.contains(".line-step"),
        "Lines renders .line-track and .line-step, but the pipeline rules leave them as inline text"
    );
}

#[test]
fn default_rows_style_both_pickers() {
    assert!(PAGE.contains("class=\"stage-effort\""));
    let panel = STYLES
        .split_once(".default-models")
        .expect("Lines defaults panel")
        .1;
    let defaults = panel.split("\n}").next().unwrap();
    assert!(
        defaults.contains(".stage-effort") || defaults.contains("select"),
        "The defaults panel styles .stage-model but leaves the reasoning picker as a browser default"
    );
}
