//! Thinking out loud.
//!
//! The one tool that does nothing. It exists because a model given only
//! *acting* tools will act in order to think -- running a command it does not
//! need so it has somewhere to reason -- and because a plan whose transcript
//! shows the model's reasoning is a plan the user can actually review.
//!
//! It also earns its place as the first tool: it exercises the whole loop
//! (schema out, call in, tool call recorded, result back) without touching the
//! filesystem, so a failure here is a failure in the machinery rather than in
//! anything it drives.
//!
//! **Withheld from a model that reasons natively.** Such a model already has
//! somewhere to think, and Claude 5.5 refuses a request that offers this tool
//! as an attempt to extract its reasoning. See `ToolSpec::for_model`.

use super::{Sandbox, Tool};
use kingdom_core::ToolOutcome;
use serde_json::{json, Value};

pub struct Think;

#[async_trait::async_trait]
impl Tool for Think {
    fn name(&self) -> &'static str {
        "think"
    }

    fn description(&self) -> String {
        "Reason through a problem before acting: plan multi-step approaches, debug unexpected \
         results, or evaluate trade-offs. Write freely — no side effects, not shown to the \
         user. Use before complex commands, before editing files that need careful planning, \
         or when reconciling conflicting information."
            .to_string()
    }

    fn input_schema(&self) -> Value {
        json!({
            "type": "object",
            "properties": {
                "thoughts": {
                    "type": "string",
                    "description": "The reasoning, notes, or plan."
                }
            },
            "required": ["thoughts"]
        })
    }

    /// Echoes the thought back as the result.
    ///
    /// Not a no-op return: the model's own reasoning has to reappear in the
    /// next request or the turn after this one is built from a conversation in
    /// which it never thought anything. The echo *is* the mechanism.
    async fn run(&self, input: Value, _shop: &Sandbox) -> ToolOutcome {
        let thoughts = input
            .get("thoughts")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();

        if thoughts.is_empty() {
            return super::Refusal::BadArguments {
                tool: "think".to_string(),
                detail: "no `thoughts` were given".to_string(),
            }
            .into();
        }

        ToolOutcome::done(thoughts)
    }
}
