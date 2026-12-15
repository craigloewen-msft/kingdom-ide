//! Testing a page through a cheaper model.
//!
//! Driving a browser is many small, mechanical rounds: navigate, wait, click,
//! screenshot, read the console. Spending the planning model's price on each of
//! them is waste, so the planning model does not drive a browser at all. It
//! says what to test, and a subagent on a cheaper model does the driving and
//! reports back.
//!
//! The subagent is an ordinary one from [`crate::turn::spawn_subagents`], so it
//! has its own Chrome, its own conversation the King can open, and
//! [`kingdom_core::Permissions::Browse`]. The only differences from
//! `spawn_agents` are the model it is sent to, chosen by
//! [`crate::llm::catalogue::browser_tester_id`], and a brief written for
//! testing.

use super::spawn_agents::Errand;
use super::{Refusal, Sandbox, Tool};
use kingdom_core::{ModelChoice, ToolOutcome};
use serde_json::{json, Value};

/// The most tests one call may run at once. Each is a Chrome, so fewer than
/// `spawn_agents` allows.
const MOST_TESTS: usize = 4;

/// Rounds every tester gets. Fixed, not chosen by the caller: a browser pass is
/// many small steps (logging in alone is half a dozen), and callers that picked
/// their own figure picked 10 or 12 and got testers stopped before reporting.
pub const BROWSER_TEST_ROUNDS: usize = 500;

/// How long the caller waits for its testers: long enough for
/// [`BROWSER_TEST_ROUNDS`] to be reachable rather than a number on paper.
const PATIENCE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

/// What every tester is told on top of its task, so the caller need not repeat
/// it and the report comes back in a shape it can act on.
const BRIEF: &str = "You are testing a running web app in a browser. Do exactly what the task \
asks and nothing more. Take a screenshot at each meaningful step and whenever something looks \
wrong. Check the console for errors. Do not guess: if a page does not load or an element is \
missing, say so. Finish with a short report: PASS or FAIL for each thing asked, what you saw, \
any console errors, and the paths of the screenshots that show it.";

pub struct BrowserTest;

#[async_trait::async_trait]
impl Tool for BrowserTest {
    fn name(&self) -> &'static str {
        "browser_test"
    }

    fn description(&self) -> String {
        format!(
            "Test a running web page in a real browser by handing the work to a cheaper \
             agent. Describe what to check and where it is (the full URL). It navigates, \
             clicks, types, takes screenshots, reads the console, and reports PASS or FAIL \
             for each check with screenshot paths you can open with read_image. The app must \
             already be running: start it yourself first. Up to {MOST_TESTS} tests run in \
             parallel, each in its own browser, and each is listed in the conversation so the \
             user can open it."
        )
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "required": ["tasks"],
            "properties": {
                "tasks": {
                    "type": "array",
                    "minItems": 1,
                    "maxItems": MOST_TESTS,
                    "items": {
                        "type": "object",
                        "required": ["task"],
                        "properties": {
                            "task": {
                                "type": "string",
                                "description": "What to test, in full: the URL, the steps, and \
                                                what should happen. The tester sees only this, \
                                                not your conversation."
                            }
                        }
                    }
                }
            }
        })
    }

    async fn run(&self, input: Value, shop: &Sandbox) -> ToolOutcome {
        let catalogue = crate::llm::catalogue::catalogue().await;
        let tester = crate::llm::catalogue::browser_tester_id(
            &catalogue.options,
            crate::profile::browser_model().as_deref(),
            &caller_model(shop),
        );

        let tasks = match tests(&input, tester.as_deref()) {
            Ok(t) => t,
            Err(detail) => {
                return Refusal::BadArguments {
                    tool: self.name().to_string(),
                    detail,
                }
                .into()
            }
        };

        let Some(tool_call) = shop.tool_call() else {
            return Refusal::Refused(
                "Browser tests can only be run during a turn, and this call is not part of one."
                    .to_string(),
            )
            .into();
        };

        match crate::turn::spawn_subagents(shop.plan(), tool_call, tasks, PATIENCE).await {
            Ok(reports) => ToolOutcome::done(reports),
            Err(why) => Refusal::Refused(why).into(),
        }
    }
}

/// The model the calling plan runs on, or empty if it cannot be read.
fn caller_model(shop: &Sandbox) -> String {
    crate::api::lock()
        .ok()
        .and_then(|k| k.plan(shop.plan()).map(|p| p.model.clone()))
        .unwrap_or_default()
}

/// Reads the call into errands for `tester`, or says what was wrong.
///
/// `tester` is passed in so this can be tested without a catalogue; `None`
/// sends each test to the caller's own model.
fn tests(input: &Value, tester: Option<&str>) -> Result<Vec<Errand>, String> {
    let given = input
        .get("tasks")
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();

    let errands: Vec<Errand> = given
        .iter()
        .take(MOST_TESTS)
        .filter_map(|t| {
            let task = t.get("task").and_then(Value::as_str)?.trim();
            (!task.is_empty()).then(|| Errand {
                task: format!("{BRIEF}\n\nTask: {task}"),
                // Any `max_turns` the caller sends is ignored; see the const.
                max_turns: BROWSER_TEST_ROUNDS,
                choice: tester.map(|id| ModelChoice::new(id, None)),
            })
        })
        .collect();

    if errands.is_empty() {
        return Err("no `tasks` were given, so there was nothing to test".to_string());
    }
    Ok(errands)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_test_goes_to_the_tester_with_the_brief() {
        let sent = tests(
            &json!({ "tasks": [
                { "task": "Open http://127.0.0.1:3000 and click Save" },
                { "task": "  " },
                { "task": "Check the footer", "max_turns": 5 }
            ]}),
            Some("copilot/claude-haiku-4.5"),
        )
        .unwrap();

        assert_eq!(sent.len(), 2, "a blank task is dropped");
        assert!(sent[0].task.starts_with(BRIEF));
        assert!(sent[0].task.ends_with("click Save"));
        assert_eq!(
            sent[1].max_turns, BROWSER_TEST_ROUNDS,
            "a caller cannot starve it"
        );
        for e in &sent {
            assert_eq!(
                e.choice.as_ref().map(|c| c.model.as_str()),
                Some("copilot/claude-haiku-4.5")
            );
        }
    }

    #[test]
    fn with_no_cheap_model_a_test_uses_the_callers_own() {
        let sent = tests(&json!({ "tasks": [{ "task": "Look" }] }), None).unwrap();
        assert!(sent[0].choice.is_none());
    }

    /// The Reproduce station can prove a bug in the browser, and the clicking
    /// goes to a cheap model rather than the expensive one planning the work:
    /// its agent holds `browser_test`, not the raw browser tools, and the tester
    /// picked from a catalogue offering both is the cheap one.
    #[test]
    fn reproducing_in_the_browser_goes_to_a_cheaper_model() {
        use kingdom_core::pipeline::StageKind;
        use kingdom_core::ModelOption;

        let at_reproduce = StageKind::Reproduce.default_permissions();
        let names: Vec<&str> = super::super::all(at_reproduce)
            .iter()
            .map(|t| t.name())
            .collect();
        assert!(names.contains(&"browser_test"), "Reproduce can test a page");
        assert!(
            !names.contains(&"browser_click"),
            "and does not click at its own model's price"
        );

        let model = |id: &str| ModelOption {
            id: id.to_string(),
            label: id.to_string(),
            vendor: "Test".to_string(),
            context_window: 0,
            recommended: false,
            efforts: Vec::new(),
            can_act: true,
            can_see: false,
            max_output_tokens: None,
        };
        let offered = [
            model("copilot/claude-opus-4.5"),
            model("copilot/claude-haiku-4.5"),
        ];
        let tester =
            crate::llm::catalogue::browser_tester_id(&offered, None, "copilot/claude-opus-4.5");
        assert_eq!(tester.as_deref(), Some("copilot/claude-haiku-4.5"));

        let sent = tests(
            &json!({ "tasks": [{ "task": "Open http://127.0.0.1:3000, click Save, report the console error" }] }),
            tester.as_deref(),
        )
        .unwrap();
        assert_eq!(
            sent[0].choice.as_ref().map(|c| c.model.as_str()),
            Some("copilot/claude-haiku-4.5")
        );
    }

    #[test]
    fn nothing_to_test_is_refused() {
        assert!(tests(&json!({ "tasks": [] }), Some("mock")).is_err());
    }
}
