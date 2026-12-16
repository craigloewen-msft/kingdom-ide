//! Drafting via GitHub Copilot's chat completions API, and the catalogue of
//! models it will serve.
//!
//! Both halves live here because they are the same backend's business: what
//! Copilot offers and how Copilot is called change together, and splitting them
//! was what made "which provider" a concept separate from "which model".
//!
//! Drafting is non-streaming, single turn. Streaming is deliberately out of
//! scope until the WebSocket layer exists -- without push, a streamed reply has
//! nowhere to go.

use super::{
    credential, Act, Acts, Answer, Brief, Budget, Draft, Model, ModelError, Provider,
    ProviderCatalogue, Reply, ToolSpec,
};
use kingdom_core::{CredentialState, ModelChoice, ModelEffort, ModelOption, Speaker, Turn};
use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const ENDPOINT: &str = "https://api.githubcopilot.com/chat/completions";
/// OpenAI's Responses API. Copilot serves its newer OpenAI, xAI and Microsoft
/// models (GPT-5.x/6.x, Grok, MAI) through this endpoint only.
const RESPONSES_URL: &str = "https://api.githubcopilot.com/responses";
const MODELS_ENDPOINT: &str = "https://api.githubcopilot.com/models";

/// The id namespace this provider owns. Every option it offers is `copilot/…`,
/// which is what routes a choice back here.
pub const NAMESPACE: &str = "copilot";

/// Copilot's gateway rejects requests that do not identify a known integration,
/// so these two headers are required, not decorative.
pub const INTEGRATION_ID: &str = "copilot-cli";
pub const EDITOR_VERSION: &str = "CopilotCLI/1.0.78";

/// How long a fetched catalogue is reused. Opening the picker must not cost an
/// HTTP round trip every time, and the model list moves far slower than this.
const TTL: Duration = Duration::from_secs(10 * 60);

/// Surfaced above the fold, and the pool the opening default is drawn from.
/// Everything else is still listed, behind the picker's "show all" toggle.
const RECOMMENDED: &[&str] = &[
    "claude-opus-5.5",
    "claude-sonnet-5.5",
    "gpt-6.1-sol",
    "gemini-3.6-flash",
];

/// Legacy models that add noise to the picker without adding capability, plus
/// one internal utility model that is not a chat model at all.
const SKIP: &[&str] = &[
    "gpt-3.5-turbo",
    "gpt-3.5-turbo-0613",
    "gpt-4",
    "gpt-4-0613",
    "gpt-4-o-preview",
    "gpt-4o-2024-05-13",
    "trajectory-compaction",
];

/// Copilot reports a raw model family; the user thinks in vendors.
const VENDOR_BY_PREFIX: &[(&str, &str)] = &[
    ("claude", "Anthropic"),
    ("gemini", "Google"),
    ("grok", "xAI"),
    ("mai-", "Microsoft"),
    ("gpt-", "OpenAI"),
    ("o1", "OpenAI"),
    ("o3", "OpenAI"),
];

/// The two wire formats we speak. A model offering neither is filtered out
/// rather than listed and broken; one offering both is sent chat completions.
const CHAT_ENDPOINT: &str = "/chat/completions";
const RESPONSES_ENDPOINT: &str = "/responses";

static CACHE: Mutex<Option<(Vec<ModelOption>, Instant)>> = Mutex::new(None);

/// Api names of models that must be called through `/responses`. Kept beside
/// the catalogue rather than on `ModelOption`, because which wire format a
/// model speaks is this provider's business, not the picker's.
static RESPONSES_ONLY: Mutex<Option<std::collections::HashSet<String>>> = Mutex::new(None);

/// Which endpoint a `/models` entry should be called through, if either.
/// Older models omit the endpoint list entirely; those are chat-only.
fn wire_of(model: &Value) -> Option<Wire> {
    let Some(endpoints) = model["supported_endpoints"].as_array() else {
        return Some(Wire::Chat);
    };
    let has = |name: &str| endpoints.iter().any(|e| e.as_str() == Some(name));
    if has(CHAT_ENDPOINT) {
        Some(Wire::Chat)
    } else if has(RESPONSES_ENDPOINT) {
        Some(Wire::Responses)
    } else {
        None
    }
}

/// The request format a model is spoken to in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wire {
    Chat,
    Responses,
}

fn responses_only(payload: &Value) -> std::collections::HashSet<String> {
    payload["data"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter(|m| wire_of(m) == Some(Wire::Responses))
        .filter_map(|m| m["id"].as_str().map(str::to_string))
        .collect()
}

// ---------------------------------------------------------------------------
// The provider: what Copilot will serve, and how to open one of its models
// ---------------------------------------------------------------------------

pub struct CopilotProvider;

#[async_trait::async_trait]
impl Provider for CopilotProvider {
    fn namespace(&self) -> &'static str {
        NAMESPACE
    }

    /// Read live from `/models` rather than hard-coded, because the catalogue
    /// changes on the order of weeks and a stale local list would offer models
    /// that 404 while hiding ones that work.
    ///
    /// A failure yields no models and says why, rather than erroring: the
    /// picker stays usable and the user is told what to fix, which is more
    /// useful than an empty list and a toast.
    async fn catalogue(&self) -> ProviderCatalogue {
        if let Some(options) = cached() {
            return ProviderCatalogue {
                options,
                credential: CredentialState::Ready,
                detail: "Catalogue from GitHub Copilot.".to_string(),
            };
        }

        let cred = match credential::resolve(Some(credential::DEFAULT_COPILOT_HELPER)).await {
            Ok(cred) => cred,
            Err(credential::CredentialError::NotConfigured) => {
                return ProviderCatalogue {
                    options: Vec::new(),
                    credential: CredentialState::Missing,
                    detail: "No Copilot models: set KINGDOM_API_KEY to a token, or \
                             KINGDOM_API_KEY_HELPER to a command that prints one."
                        .to_string(),
                };
            }
            Err(e) => {
                return ProviderCatalogue {
                    options: Vec::new(),
                    credential: CredentialState::Failed,
                    detail: format!("No Copilot models: {e}."),
                };
            }
        };

        match fetch(&cred.token).await {
            Ok(options) => {
                store(&options);
                let detail = format!(
                    "{} models from GitHub Copilot, via {}.",
                    options.len(),
                    cred.source.describe()
                );
                ProviderCatalogue {
                    options,
                    credential: CredentialState::Ready,
                    detail,
                }
            }
            Err(e) => ProviderCatalogue {
                options: Vec::new(),
                credential: CredentialState::Failed,
                detail: e,
            },
        }
    }

    async fn open(&self, choice: &ModelChoice) -> Result<Box<dyn Model>, ModelError> {
        let cred = credential::resolve(Some(credential::DEFAULT_COPILOT_HELPER)).await?;
        // Read from the catalogue rather than recorded on the plan: whether a
        // model takes tools is a fact about the model that can change under us,
        // and a plan opened last week must not keep sending tools to something
        // that has since stopped accepting them. The catalogue is cached, so
        // this is normally free.
        let entry = self
            .catalogue()
            .await
            .options
            .into_iter()
            .find(|o| o.id == choice.model);
        let can_act = entry.as_ref().is_some_and(|o| o.can_act);
        let can_see = entry.as_ref().is_some_and(|o| o.can_see);
        // Read from the same live entry, and for the same reason: a plan opened
        // last week must be measured against the window the model has today,
        // not the one it had when the plan was recorded.
        let context_window = entry.as_ref().map_or(0, |o| o.context_window);
        // Same road as `can_act`, and for the same reason: a fact about the
        // model, read from the model, rather than a constant that is wrong for
        // everything except whatever it was tuned against.
        let max_output_tokens = entry.as_ref().and_then(|o| o.max_output_tokens);
        // A model that declares reasoning levels thinks before it answers. See
        // `ToolSpec::for_model` for why that decides whether it sees `think`.
        let reasons = entry.as_ref().is_some_and(|o| !o.efforts.is_empty());
        let api_name = choice
            .model
            .split_once('/')
            .map_or(&*choice.model, |(_, n)| n);
        let wire = match RESPONSES_ONLY.lock() {
            Ok(set) if set.as_ref().is_some_and(|s| s.contains(api_name)) => Wire::Responses,
            _ => Wire::Chat,
        };

        Ok(Box::new(
            CopilotModel::new(
                cred.token,
                &choice.model,
                choice.effort,
                can_act,
                can_see,
                context_window,
                max_output_tokens,
            )
            .reasoning(reasons)
            .wire(wire),
        ))
    }
}

async fn fetch(token: &str) -> Result<Vec<ModelOption>, String> {
    let response = reqwest::Client::new()
        .get(MODELS_ENDPOINT)
        .bearer_auth(token)
        .header("Copilot-Integration-Id", INTEGRATION_ID)
        .header("Editor-Version", EDITOR_VERSION)
        .send()
        .await
        .map_err(|e| format!("Could not reach the model catalogue: {e}."))?;

    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|e| format!("Could not read the model catalogue: {e}."))?;

    if !status.is_success() {
        return Err(format!(
            "Copilot returned {} for the model catalogue.",
            status.as_u16()
        ));
    }

    let parsed: Value =
        serde_json::from_str(&body).map_err(|e| format!("Unreadable model catalogue: {e}."))?;

    if let Ok(mut set) = RESPONSES_ONLY.lock() {
        *set = Some(responses_only(&parsed));
    }
    Ok(parse(&parsed))
}

/// Turns Copilot's `/models` payload into picker entries.
///
/// Every filter here is a refusal to guess: a model whose shape we do not
/// recognise is dropped rather than listed with invented capabilities, because
/// a listed-but-broken model costs the user a prompt to discover.
fn parse(payload: &Value) -> Vec<ModelOption> {
    let mut options: Vec<ModelOption> = payload["data"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(parse_one)
        .collect();

    // Recommended first, then alphabetical: a stable order, so the picker does
    // not reshuffle itself between openings.
    options.sort_by(|a, b| {
        b.recommended
            .cmp(&a.recommended)
            .then_with(|| a.id.cmp(&b.id))
    });
    options
}

fn parse_one(model: &Value) -> Option<ModelOption> {
    let api_name = model["id"].as_str()?;
    if SKIP.contains(&api_name) {
        return None;
    }

    let capabilities = &model["capabilities"];
    if capabilities["type"].as_str() != Some("chat") {
        return None;
    }

    wire_of(model)?;

    // No declared window means we do not know how much this model can hold, and
    // a guess here would be a guess the user acts on.
    let context_window = capabilities["limits"]["max_context_window_tokens"].as_u64()? as usize;

    let efforts = capabilities["supports"]["reasoning_effort"]
        .as_array()
        .map(|levels| {
            let declared: Vec<ModelEffort> = levels
                .iter()
                .filter_map(|l| l.as_str())
                .filter_map(ModelEffort::from_wire)
                .collect();
            // Weakest first, whatever order the provider listed them in.
            ModelEffort::ALL
                .into_iter()
                .filter(|e| declared.contains(e))
                .collect()
        })
        .unwrap_or_default();

    Some(ModelOption {
        id: format!("{NAMESPACE}/{api_name}"),
        label: model["name"].as_str().unwrap_or(api_name).to_string(),
        vendor: vendor(api_name).to_string(),
        context_window,
        recommended: RECOMMENDED.contains(&api_name),
        efforts,
        // Absent is taken as "no", not as "probably": a model that cannot take
        // tools and is sent them anyway fails the whole turn with an opaque
        // gateway error, where one that can and is not merely answers in prose.
        // The costs of guessing wrong are not symmetric.
        can_act: capabilities["supports"]["tool_calls"]
            .as_bool()
            .unwrap_or(false),
        // Copilot spells this on the model itself rather than under `supports`,
        // so both are read: the catalogue is not ours and has moved this sort
        // of flag before. Absent from both is taken as "cannot see", for the
        // same asymmetry as `can_act` above.
        can_see: capabilities["supports"]["vision"]
            .as_bool()
            .or_else(|| capabilities["vision"].as_bool())
            .or_else(|| model["vision"].as_bool())
            .unwrap_or(false),
        // Several spellings, for the same reason `can_see` reads three: the
        // catalogue is not ours. Absent is a usable state here rather than
        // grounds to drop the model -- see the field's own doc.
        max_output_tokens: ["max_output_tokens", "max_completion_tokens"]
            .iter()
            .find_map(|key| capabilities["limits"][*key].as_u64())
            .map(|n| n as usize),
    })
}

fn vendor(api_name: &str) -> &'static str {
    VENDOR_BY_PREFIX
        .iter()
        .find(|(prefix, _)| api_name.starts_with(prefix))
        .map(|(_, vendor)| *vendor)
        .unwrap_or("Copilot")
}

fn cached() -> Option<Vec<ModelOption>> {
    let cache = CACHE.lock().ok()?;
    let (options, expires) = cache.as_ref()?;
    (Instant::now() < *expires).then(|| options.clone())
}

fn store(options: &[ModelOption]) {
    if let Ok(mut cache) = CACHE.lock() {
        *cache = Some((options.to_vec(), Instant::now() + TTL));
    }
}

// ---------------------------------------------------------------------------
// The model: one Copilot model, ready to draft
// ---------------------------------------------------------------------------

pub struct CopilotModel {
    token: String,
    /// The namespaced id, e.g. `copilot/claude-opus-5`. Stored namespaced and
    /// sliced for the wire name, so what the plan records and what is sent can
    /// never disagree.
    id: String,
    /// `None` means the model's own default, which is a *different request*
    /// from any explicit level -- see [`request_body`].
    effort: Option<ModelEffort>,
    /// Whether this model takes tools, as its catalogue entry declared.
    can_act: bool,
    /// Whether this model can be shown an image, as its catalogue declared.
    can_see: bool,
    /// Whether this model reasons natively, as its catalogue declared.
    reasons: bool,
    /// How much this model will hold, as its catalogue declared. `0` when it
    /// declared nothing, which yields no reading rather than a guess.
    context_window: usize,
    /// The model's declared output budget, or `None` to fall back. See
    /// [`kingdom_core::ModelOption::max_output_tokens`] and [`FALLBACK_OUTPUT_TOKENS`].
    max_output_tokens: Option<usize>,
    /// Which endpoint this model is spoken to through.
    wire: Wire,
    http: reqwest::Client,
}

/// The output budget for a model whose catalogue entry declares none.
///
/// Generous on purpose. The number this replaced was 4096, which a reasoning
/// model at high effort can spend entirely on thinking -- returning empty
/// content that surfaced as "Copilot returned an empty reply" and failed the
/// plan outright. The failure mode of too small is a dead plan; of too large,
/// nothing at all, since this caps a reply rather than reserving anything.
const FALLBACK_OUTPUT_TOKENS: usize = 32_768;

impl CopilotModel {
    pub fn new(
        token: String,
        id: impl Into<String>,
        effort: Option<ModelEffort>,
        can_act: bool,
        can_see: bool,
        context_window: usize,
        max_output_tokens: Option<usize>,
    ) -> Self {
        Self {
            token,
            id: id.into(),
            effort,
            can_act,
            can_see,
            reasons: false,
            context_window,
            max_output_tokens,
            wire: Wire::Chat,
            http: reqwest::Client::new(),
        }
    }

    /// Records whether this model reasons natively. See [`Model::reasons`].
    pub fn reasoning(mut self, reasons: bool) -> Self {
        self.reasons = reasons;
        self
    }

    fn wire(mut self, wire: Wire) -> Self {
        self.wire = wire;
        self
    }

    /// The name Copilot knows this model by, with the namespace stripped.
    fn api_name(&self) -> &str {
        match self.id.split_once('/') {
            Some((_, name)) => name,
            None => &self.id,
        }
    }
}

/// Builds the chat completions payload.
///
/// `reasoning_effort` is present only when the user explicitly chose a level.
/// Omitting it asks for the model's native default; sending `"none"` asks for a
/// specific level that only some models accept. Conflating the two either
/// silently changes how hard the model thinks or earns an opaque 400, so the
/// distinction is carried all the way down to the wire.
fn request_body(
    model: &str,
    effort: Option<ModelEffort>,
    messages: Vec<Value>,
    tools: &[ToolSpec],
    max_output_tokens: Option<usize>,
) -> Value {
    let mut body = json!({
        "model": model,
        "messages": messages,
        "max_tokens": max_output_tokens.unwrap_or(FALLBACK_OUTPUT_TOKENS),
    });
    if let Some(effort) = effort {
        body["reasoning_effort"] = json!(effort.wire_name());
    }
    // Absent rather than empty when there are none. Some gateways reject
    // `"tools": []` outright, and "this turn has no tools" and "this model has
    // no tools" are the same request as far as the wire is concerned.
    if !tools.is_empty() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| json!({
                "type": "function",
                "function": {
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.schema,
                }
            }))
            .collect::<Vec<_>>());

        // The model chooses whether to call anything. Sent explicitly rather
        // than left to the gateway's default so the wire shape is the same
        // whichever backend answers.
        body["tool_choice"] = json!("auto");

        // Lets one reply ask for several tools at once. Kingdom runs them
        // serially either way, so this buys no parallelism -- what it saves is
        // (N-1) round trips whenever the model recognises a batch as
        // independent ("read these four files"). That matters more here than it
        // might elsewhere: every round resends the entire transcript, so a
        // round avoided is the whole conversation not re-sent.
        //
        // Both halves are already handled downstream: `Acts::calls` is a list,
        // and `messages` regroups a batch back into the single assistant
        // message it arrived as -- see `ToolCall::batch`.
        body["parallel_tool_calls"] = json!(true);
    }
    body
}

/// Rebuilds the conversation as Copilot's message list.
///
/// A tool call becomes *two* messages: the assistant turn that requested it and
/// a `tool` message carrying its result. Both are required -- a result with no
/// preceding call is rejected by the gateway, and a call with no result leaves
/// the model believing it is still waiting.
///
/// **Calls from one reply are replayed as one reply.** A model that asked for
/// three files in a single message made one decision, and emitting three
/// separate assistant turns would replay it as three -- teaching the model that
/// it deliberated between reads it actually made together. Consecutive calls
/// sharing a [`kingdom_core::ToolCall::batch`] are grouped back into the one
/// assistant message they arrived as, followed by their results in order.
///
/// **The model's own thinking rides along.** Its reasoning and whatever it said
/// while asking are put back on the assistant message, so a reasoning model
/// sees why it did what it did rather than a bare list of results. Dropping
/// this is what made long investigations wander and repeat themselves.
///
/// A call that produced a *picture* adds one more, and it is a lie told
/// carefully. See [`shown`].
///
/// **What this does not carry.** A request is bounded by [`Budget`], and what
/// gets shed to meet it is decided by [`shedding`] before a byte is emitted. The
/// short version: a picture is replayed only while it is new, and old signed
/// thinking goes before old prose does. Every drop is marked.
fn messages(brief: &Brief, can_see: bool) -> Vec<Value> {
    let blocks = blocks(&brief.turns);
    let shed = shedding(&blocks, can_see, brief.budget);

    let mut out = vec![json!({
        "role": "system",
        "content": system_prompt(brief),
    })];

    // Which reply we are on, counted over acting blocks only -- `shed` speaks in
    // those terms because "two replies ago" is what an image's usefulness
    // actually decays with, and messages from the King do not deliberate.
    let mut reply = 0;

    for block in &blocks {
        match block {
            Block::Said(u) => out.push(json!({
                "role": match u.speaker {
                    Speaker::User => "user",
                    Speaker::Assistant => "assistant",
                },
                "content": u.body,
            })),
            Block::Acted(batch) => {
                let first = batch[0];

                let mut assistant = json!({
                    "role": "assistant",
                    // The narration the model wrote while asking, where it
                    // wrote any. Null rather than an empty string when it did
                    // not: an empty content beside tool calls is the shape the
                    // gateway expects, while "" reads as it having said nothing
                    // on purpose.
                    "content": match first.narration.as_deref() {
                        Some(said) => json!(said),
                        None => Value::Null,
                    },
                    "tool_calls": batch.iter().map(|tool_call| json!({
                        "id": tool_call.id,
                        "type": "function",
                        "function": {
                            "name": tool_call.tool,
                            "arguments": tool_call.input.to_string(),
                        }
                    })).collect::<Vec<_>>(),
                });

                // The reasoning is written back under the keys it was read
                // from, and the opaque half verbatim. Merged rather than
                // replacing the message, so a signed blob that arrived as
                // several fields goes back as several fields -- each under its
                // own name, because the name is part of what must survive.
                if let Some(reasoning) = &first.reasoning {
                    if let Some(text) = &reasoning.text {
                        assistant["reasoning_content"] = json!(text);
                    }
                    // The signed half is the one thing here that a gateway
                    // silently discards when it arrives wrong, so it is shed
                    // only from replies old enough that nothing is still
                    // reasoning from them -- see `shedding`.
                    if reply >= shed.opaque_from_reply {
                        for (key, value) in &reasoning.opaque {
                            assistant[key.as_str()] = value.clone();
                        }
                    }
                }

                out.push(assistant);

                // Results follow the whole batch, in the order the calls were
                // made. The gateway matches them by id, but a reader of this
                // request should see them in the order they happened.
                //
                // Every result comes before any picture. A picture rides as a
                // `user` message (see `shown`), and Anthropic -- which Copilot
                // passes Claude models through to -- requires *all* of a
                // reply's tool results immediately after it. A picture between
                // two results is a 400 naming the later call, and since the
                // request is rebuilt from the transcript, it is the same 400
                // on every retry. So pictures wait until the batch is answered.
                let mut pictures = Vec::new();
                for tool_call in batch {
                    // Belt as well as braces: `ToolSpec::for_model` already keeps
                    // `read_image` away from a model with no vision, so a tool call
                    // with pictures should be unreachable here. Checking anyway
                    // costs a branch and avoids failing a whole turn if that filter
                    // is ever bypassed.
                    let picture = can_see
                        .then(|| shown(tool_call))
                        .flatten()
                        .filter(|_| reply >= shed.images_from_reply);

                    // A picture that *was* here and is not any more is said so,
                    // for the reason `replayed` gives: a model that believes it
                    // can still see something will describe it from memory and
                    // be confidently wrong. One told the attachment is gone can
                    // simply take another screenshot.
                    let dropped = picture.is_none() && can_see && !tool_call.shown().is_empty();

                    out.push(json!({
                        "role": "tool",
                        "tool_call_id": tool_call.id,
                        // A call still in flight cannot happen here -- the loop
                        // settles every tool call before asking again -- but saying
                        // so beats sending an empty result, which the model would
                        // read as a command that printed nothing.
                        "content": if tool_call.in_flight() {
                            "(still running)".to_string()
                        } else {
                            let mut content = replayed(tool_call.report(), shed.cap_for(reply));
                            if dropped {
                                content.push_str(WITHOUT_ITS_PICTURE);
                            }
                            content
                        },
                    }));

                    pictures.extend(picture);
                }
                out.extend(pictures);

                reply += 1;
            }
        }
    }

    // Last, because it is about the turn being asked for rather than about
    // anything in the history above it.
    //
    // `system` rather than `user`: the King did not say this, and a synthetic
    // user message is the hazard `Turn`'s doc argues against -- the model would
    // answer it as though he had. `shown` reaches for `user` only because
    // chat-completions has no image part on any other role; there is no such
    // constraint on plain text, so the honest role is available and taken.
    if let Some(aside) = &brief.aside {
        out.push(json!({ "role": "system", "content": aside }));
    }

    out
}

/// What is appended to a result whose picture is no longer attached.
const WITHOUT_ITS_PICTURE: &str = "\n\n[... the image this call returned is not attached to this \
     request. It was sent when it was new; it is dropped from later requests because a \
     conversation cannot carry every picture it has ever looked at. Take it again if you need to \
     look at it now. ...]";

/// One assistant decision, with the calls it asked for.
///
/// The grouping [`messages`] used to do inline, lifted out because the shedding
/// below has to see the whole conversation before it can emit any of it: "is
/// this picture recent?" cannot be answered while walking forwards past it.
enum Block<'a> {
    Said(&'a kingdom_core::Message),
    /// Calls that arrived in one reply, never empty.
    Acted(Vec<&'a kingdom_core::ToolCall>),
}

/// The turns grouped into the replies they arrived as.
///
/// A call with no batch stands alone, which is what a record written before
/// batches existed gets.
fn blocks(turns: &[Turn]) -> Vec<Block<'_>> {
    let mut out = Vec::new();
    let mut turns = turns.iter().peekable();

    while let Some(turn) = turns.next() {
        match turn {
            Turn::Message(u) => out.push(Block::Said(u)),
            Turn::Tool(first) => {
                let mut batch = vec![first];
                while let Some(Turn::Tool(next)) = turns.peek() {
                    if !next.same_reply_as(first) {
                        break;
                    }
                    batch.push(next);
                    turns.next();
                }
                out.push(Block::Acted(batch));
            }
        }
    }

    out
}

/// What one request will leave behind to fit its [`Budget`].
struct Shedding {
    /// The first reply whose pictures are attached. Later replies keep theirs.
    images_from_reply: usize,
    /// The first reply whose signed thinking is echoed back.
    opaque_from_reply: usize,
    /// The most of any one tool result that is replayed.
    result_cap: usize,
    /// Replies before this one answered an earlier request -- a finished
    /// stage -- and replay at most [`SETTLED_REPLAYED`] of each result.
    settled_before_reply: usize,
}

impl Shedding {
    /// The cap on one result of reply number `reply`.
    fn cap_for(&self, reply: usize) -> usize {
        if reply < self.settled_before_reply {
            self.result_cap.min(SETTLED_REPLAYED)
        } else {
            self.result_cap
        }
    }
}

/// How much of one result is replayed once the request it served is settled.
///
/// A factory run puts every stage of a work order -- spec, build, review,
/// review, rework -- into one conversation, so each stage re-sent every earlier
/// stage's file reads and build logs on every one of its own rounds. WO-51 made
/// 86 requests averaging 63k tokens for a small change, most of it output the
/// model had already acted on in a stage that was over. What it concluded is in
/// its narration and its report; the raw output is still on disk, and the
/// marker `replayed` adds tells it to look again if it needs to.
const SETTLED_REPLAYED: usize = 1024;

/// The reply number at which the latest request from the user begins: every
/// reply before it served a request that has since been answered.
fn settled_before(blocks: &[Block<'_>]) -> usize {
    let mut replies = 0;
    let mut settled = 0;
    for block in blocks {
        match block {
            Block::Said(u) if u.speaker == Speaker::User => settled = replies,
            Block::Said(_) => {}
            Block::Acted(_) => replies += 1,
        }
    }
    settled
}

/// How many replies back a picture is still worth sending.
///
/// **This is the fix, and it is unconditional.** A picture is looked at once, in
/// the reply that asked for it, and from then on the model reasons from what it
/// said about it -- `ToolArtifact`'s own doc calls `images` "what the model was
/// shown, true for one turn". This module treated them as true forever: every
/// image ever read rode every subsequent request, so a plan that took six
/// screenshots sent 4 MB of base64 on every round until the gateway refused the
/// body outright. Nothing else in the request grows like that.
///
/// Two rather than one because a model routinely takes a screenshot in one reply
/// and reasons about it in the next, and cutting at one would blind it exactly
/// as it turned to look.
const RECENT_REPLIES: usize = 2;

/// How many replies of signed thinking a gateway is assumed to still want.
///
/// Wider than [`RECENT_REPLIES`] because this is the dangerous one:
/// `Reasoning::without_opaque` records that a gateway *silently discards*
/// thinking whose signature did not come back, so dropping one that is still
/// live costs the model its reasoning with no error to show for it. Old blobs
/// are a different matter -- nothing is still thinking with them, and 633 KB of
/// them was half the text of the request that died.
///
/// **A bound, not a response to pressure.** This used to be consulted only when
/// a body exceeded [`Budget::FULL`], which meant a conversation comfortably
/// under budget carried every signature it had ever produced, forever. An audit
/// of four real plans found that was the single largest thing in a request:
/// 638 KB of 1.15 MB on one, 651 KB of 1.45 MB on another, and in both cases
/// **100%** of it older than this window -- dead by this constant's own
/// definition, and re-sent on every one of 192 and 283 rounds. Cumulatively it
/// was 46-53% of everything those turns put on the wire.
///
/// So it is applied unconditionally now, exactly as [`RECENT_REPLIES`] is, and
/// for the same stated reason: a conversation that merely happens to fit today
/// would otherwise keep every blob until the day it does not, and the King
/// would meet that mid-investigation rather than never.
const LIVE_REPLIES: usize = 8;

/// What to leave out so the request fits, decided before anything is emitted.
///
/// Ordered by what it costs to lose. Pictures already answered go first and go
/// unconditionally; then old signed thinking, which nothing in the UI has ever
/// drawn; then the tails of old results, which `replayed` was already trimming
/// and which say so when they do. The King's words and the system prompt are
/// never shed -- a request that has dropped the question is not a smaller
/// request, it is a different one.
fn shedding(blocks: &[Block<'_>], can_see: bool, budget: Budget) -> Shedding {
    // Tallied once, then asked repeatedly. Each candidate below differs only in
    // *which* of these it counts, so re-walking the transcript per candidate
    // would re-serialise every tool call's arguments a dozen times over -- 110ms
    // on a real plan, against 3ms for the whole assembly.
    let tally = tally(blocks, can_see);
    let replies = tally.len();

    // Neither pictures nor signatures beyond their window ever ride, whatever
    // the budget says. A request that happens to fit today would otherwise keep
    // every one of them until the day it does not, which is precisely the
    // failure this exists to prevent -- and the King would meet it
    // mid-investigation rather than early.
    //
    // The two bounds landed a task apart and for the same measured reason. The
    // pictures came first, from a 413 that killed a plan three times; the
    // signatures came from auditing the plans that did *not* die, where they
    // were 39-56% of every request and essentially all of it stale.
    let mut shed = Shedding {
        images_from_reply: replies.saturating_sub(RECENT_REPLIES),
        opaque_from_reply: replies.saturating_sub(LIVE_REPLIES),
        result_cap: MOST_REPLAYED,
        settled_before_reply: settled_before(blocks),
    };

    let fits = |shed: &Shedding| weight(&tally, shed) <= budget.bytes;

    if fits(&shed) {
        return shed;
    }

    // Over budget even so. Shed the rest in order, stopping as soon as it fits:
    // each step is a real loss, so none of them is taken speculatively.

    // The remaining pictures, oldest first.
    for from in (0..=shed.images_from_reply).rev() {
        shed.images_from_reply = from;
        if fits(&shed) {
            return shed;
        }
    }
    // Nothing recent is worth keeping if the body is still too big without it.
    shed.images_from_reply = replies;
    if fits(&shed) {
        return shed;
    }

    // Signed thinking needs no step of its own any more. It used to be shed
    // here, oldest first, up to `replies - LIVE_REPLIES` and never past it --
    // which is exactly the bound the initial `Shedding` above now applies
    // unconditionally, so by this point there is nothing left for such a loop
    // to take. What it must never do is reach further: a signature inside
    // `LIVE_REPLIES` is thinking the model is still using, and dropping it is
    // silent (see `Reasoning::without_opaque`). Better to trim results, which
    // say when they have been trimmed.

    // Results, halved until they fit or stop being worth reading. The floor is
    // not zero: a result trimmed to nothing tells the model its command
    // produced no output, which is a different and worse lie than a marked cut.
    while shed.result_cap > 512 {
        shed.result_cap /= 2;
        if fits(&shed) {
            return shed;
        }
    }

    // Everything sheddable is shed and it still does not fit. The caller sends
    // it anyway and reports honestly if the gateway refuses -- guessing further
    // would mean dropping the conversation itself.
    shed
}

/// What one reply weighs on the wire, split by what a [`Shedding`] can drop.
struct Tally {
    /// Everything that always goes: ids, arguments, narration, prose reasoning,
    /// and any words said before this reply.
    fixed: usize,
    /// The signed thinking blobs.
    opaque: usize,
    /// The base64 of this reply's pictures, where the model can see at all.
    images: usize,
    /// Each result as `(raw, escaped)`, so a lowered `result_cap` can be applied
    /// without re-reading the transcript. The cap is measured against the raw
    /// text because that is what [`replayed`] cuts; the cost is the escaped size
    /// of whatever survives.
    results: Vec<(usize, usize)>,
}

/// How many bytes a string costs *inside the JSON body*.
///
/// The thing this exists to stop getting wrong. `weight` originally counted raw
/// `str` lengths, and on a real transcript that under-counted the assembled body
/// by 1.69x -- tool output is mostly newlines and quotes, and serde escapes
/// every one of them. A budget compared against a figure 1.69x too small has no
/// headroom at all: 3 MB of "estimate" is 5.1 MB on the wire, which is the size
/// that was refused in the first place.
///
/// Counted rather than approximated with a fudge factor, because the ratio
/// depends entirely on the content -- base64 escapes to nothing, a build log
/// nearly doubles. It is one pass over bytes already being walked, and it runs
/// once per assembly rather than once per shedding candidate.
fn escaped_len(text: &str) -> usize {
    text.len()
        + text
            .bytes()
            .map(|byte| match byte {
                // `\"` and `\\`, and the control bytes with two-character
                // forms: `\n`, `\r`, `\t`, `\b`, `\f`.
                b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 0x08 | 0x0c => 1,
                // Every other control byte goes as `\u00XX`.
                0x00..=0x1f => 5,
                _ => 0,
            })
            .sum::<usize>()
}

/// Every reply weighed once.
///
/// Words from the King are folded into the `fixed` of the reply that follows
/// them -- they are never shed, so which bucket holds them does not matter, and
/// this keeps the result indexable by reply number.
fn tally(blocks: &[Block<'_>], can_see: bool) -> Vec<Tally> {
    let mut out: Vec<Tally> = Vec::new();
    let mut pending_said = 0;

    for block in blocks {
        match block {
            Block::Said(u) => pending_said += escaped_len(&u.body),
            Block::Acted(batch) => {
                let mut fixed = std::mem::take(&mut pending_said);
                let mut opaque = 0;
                let mut images = 0;
                let mut results = Vec::with_capacity(batch.len());

                if let Some(reasoning) = &batch[0].reasoning {
                    fixed += reasoning.text.as_deref().map_or(0, escaped_len);
                    // The opaque half is written back as a JSON *value* rather
                    // than into a string, so `to_string` is already its wire
                    // form and must not be escaped a second time.
                    opaque += reasoning
                        .opaque
                        .iter()
                        .map(|(key, value)| key.len() + value.to_string().len())
                        .sum::<usize>();
                }
                fixed += batch[0].narration.as_deref().map_or(0, escaped_len);

                for tool_call in batch {
                    // `arguments` carries the JSON as a *string*, so the
                    // serialised form is escaped again on the way in.
                    fixed += tool_call.id.len()
                        + tool_call.tool.len()
                        + escaped_len(&tool_call.input.to_string());
                    let report = tool_call.report();
                    results.push((report.len(), escaped_len(report)));
                    if can_see {
                        // Base64 needs no escaping: its alphabet contains none
                        // of the characters above.
                        images += tool_call
                            .shown()
                            .iter()
                            .map(|image| image.data.len() + image.media_type.len())
                            .sum::<usize>();
                    }
                }

                out.push(Tally {
                    fixed,
                    opaque,
                    images,
                    results,
                });
            }
        }
    }

    // Anything said after the last reply still counts against the budget.
    if pending_said > 0 {
        if let Some(last) = out.last_mut() {
            last.fixed += pending_said;
        } else {
            out.push(Tally {
                fixed: pending_said,
                opaque: 0,
                images: 0,
                results: Vec::new(),
            });
        }
    }

    out
}

/// Roughly how many bytes of body a shedding leaves, for comparison with a
/// [`Budget`].
///
/// An estimate, but an estimate in *wire bytes* -- see [`escaped_len`] for why
/// that distinction is the whole point. What it leaves out is the per-message
/// JSON scaffolding: the role keys, the braces, the tool-call envelopes. That is
/// a few dozen bytes per message and does not grow with the content, which is
/// part of why `Budget::FULL` sits well below any real limit.
fn weight(tally: &[Tally], shed: &Shedding) -> usize {
    tally
        .iter()
        .enumerate()
        .map(|(reply, one)| {
            one.fixed
                + one
                    .results
                    .iter()
                    .map(|(raw, escaped)| {
                        let cap = shed.cap_for(reply);
                        // Under the cap the whole result goes, at its escaped
                        // size. Over it, `replayed` keeps `cap` bytes of the
                        // text, which escape at about the same rate as the whole
                        // -- exactness here would mean re-scanning the kept
                        // slice for every candidate cap.
                        if *raw <= cap {
                            *escaped
                        } else {
                            escaped.saturating_mul(cap) / (*raw).max(1)
                        }
                    })
                    .sum::<usize>()
                + if reply >= shed.opaque_from_reply {
                    one.opaque
                } else {
                    0
                }
                + if reply >= shed.images_from_reply {
                    one.images
                } else {
                    0
                }
        })
        .sum()
}

/// How much of one tool result is worth replaying.
///
/// The transcript on disk keeps every byte -- this bounds only what goes back
/// on the wire, and it goes back on *every* round. A 90 KB file read costs its
/// 90 KB once as an answer and then again on each of the rounds that follow, so
/// an unbounded result is a bill that grows with the square of the
/// conversation. `MOST_ROUNDS` is 500.
///
/// Head and tail rather than head alone because the two ends are where the
/// information is: a command's first lines say what it did and its last say how
/// it went, while the middle of a long build log is the part nobody reads.
///
/// This bounds *one* result. It is not a bound on the request, which is what
/// [`Budget`] is for: three hundred results each comfortably under this cap
/// still added up to a body a gateway refused. `shedding` may lower it further
/// for a conversation that needs it.
const MOST_REPLAYED: usize = 12 * 1024;

/// Head and tail of one, with an honest marker of what was dropped.
///
/// The marker matters more than the saving. A silently truncated result would
/// have the model draw conclusions from a file it believes it read in full;
/// being told the middle is missing, and how much, it can go back for the part
/// it needs with `offset` and `limit`.
fn replayed(report: &str, cap: usize) -> String {
    if report.len() <= cap {
        return report.to_string();
    }

    // Two thirds from the front: the head of a result is usually the answer,
    // and the tail is usually the verdict.
    let head_budget = cap / 3 * 2;
    let tail_budget = cap - head_budget;

    // Cut on character boundaries -- `report` is a `str`, and slicing mid-UTF-8
    // would panic on a file with any non-ASCII in it.
    let head_end = floor_boundary(report, head_budget);
    let tail_start = ceil_boundary(report, report.len() - tail_budget);

    // A cap small enough that the two ends meet leaves nothing to drop, and
    // `tail_start - head_end` would underflow. Sending the whole thing is the
    // right answer: it is already shorter than the marker explaining the cut.
    let Some(dropped) = tail_start.checked_sub(head_end) else {
        return report.to_string();
    };

    format!(
        "{}\n\n[... {dropped} bytes of this result were not replayed. The full text is in \
         the conversation; read the file directly with `offset`/`limit`, or narrow with \
         `search`, if you need the part that is missing. ...]\n\n{}",
        &report[..head_end],
        &report[tail_start..],
    )
}

/// The largest character boundary at or below `at`.
fn floor_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at > 0 && !text.is_char_boundary(at) {
        at -= 1;
    }
    at
}

/// The smallest character boundary at or above `at`.
fn ceil_boundary(text: &str, at: usize) -> usize {
    let mut at = at.min(text.len());
    while at < text.len() && !text.is_char_boundary(at) {
        at += 1;
    }
    at
}

/// The pictures from a tool result, as a message a model will actually look at.
///
/// **Why this is a `user` message.** Chat-completions has no image part for a
/// `role:"tool"` message -- its content is a string, full stop. The image
/// therefore has to arrive as the one role the format *does* accept
/// `image_url` parts on. Phoenix hits this same wall and gives up, dropping the
/// images outright (`phoenix-llm/src/openai.rs`); a shown picture is worth a
/// synthetic turn.
///
/// **Where it goes.** After *every* result of the batch it belongs to, never
/// between two of them: Anthropic rejects a reply whose tool results do not all
/// sit immediately after it. See the loop in [`messages`].
///
/// **Why this is safe.** The message is built here, from a [`ToolCall`], and
/// exists only inside this request body. It is never a `Turn::Message`, never
/// an `Message`, never in the transcript. That containment is the whole
/// defence: the doc on [`kingdom_core::Turn`] argues that Kingdom's plumbing
/// must not be replayed to a model in the user's voice, and a `user` message
/// the user never said is exactly that hazard -- so it is never allowed to
/// exist as a domain value where something could mistake it for one.
///
/// **What should replace it.** Copilot's Responses API carries images natively
/// on a `FunctionCallOutput`, with no invented turn. That is the correct wire
/// format and the eventual answer here; it is a rewrite of this module's
/// request and response shapes, which is why this shim exists in the meantime.
fn shown(tool_call: &kingdom_core::ToolCall) -> Option<Value> {
    let images = tool_call.shown();
    if images.is_empty() {
        return None;
    }

    // The leading text matters: a bare picture with no antecedent leaves the
    // model to guess why it is suddenly looking at something.
    let mut parts = vec![json!({
        "type": "text",
        "text": format!("The image from the {} call above:", tool_call.tool),
    })];
    parts.extend(images.iter().map(|image| {
        json!({
            "type": "image_url",
            "image_url": {
                "url": format!("data:{};base64,{}", image.media_type, image.data),
            }
        })
    }));

    Some(json!({ "role": "user", "content": parts }))
}

#[async_trait::async_trait]
impl Model for CopilotModel {
    async fn take_turn(&self, brief: &Brief) -> Result<Answer, ModelError> {
        let request = request_body(
            self.api_name(),
            self.effort,
            messages(brief, self.can_see),
            &brief.tools,
            self.max_output_tokens,
        );
        let (request, url) = match self.wire {
            Wire::Chat => (request, ENDPOINT),
            Wire::Responses => (responses_body(&request), RESPONSES_URL),
        };

        // Measured before it goes, so a 413 can say how big "too big" was. The
        // gateway's own message never does, and "Request Entity Too Large" with
        // no number attached is what made this failure feel unknowable.
        let sent = serde_json::to_vec(&request).map_or(0, |body| body.len());

        let response = self
            .http
            .post(url)
            .bearer_auth(&self.token)
            .header("Copilot-Integration-Id", INTEGRATION_ID)
            .header("Editor-Version", EDITOR_VERSION)
            .json(&request)
            .send()
            .await
            .map_err(|e| ModelError::Transport(e.to_string()))?;

        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|e| ModelError::Transport(e.to_string()))?;

        if !status.is_success() {
            let detail = format!(
                "Copilot returned {}: {}",
                status.as_u16(),
                provider_message(&body).unwrap_or_else(|| truncate(&body, 300))
            );

            // A gateway having a bad minute is not the model refusing the work,
            // and the difference decides whether the turn is retried. 5xx (and
            // 429, which is the gateway asking us to come back) are worth asking
            // again; a 400 or a 401 would fail identically however many times we
            // tried, and retrying one only spends the user's afternoon.
            if status.is_server_error() || status.as_u16() == 429 {
                return Err(ModelError::Transport(detail));
            }

            // 413 is neither of those. The gateway did not consider the request
            // and decline it -- it declined to *read* it, because it was too
            // big. Retrying unchanged is futile, but the request is ours to
            // shrink, so this gets a variant the turn loop can act on. Reported
            // as a `Refused`, it killed a real plan three times in ninety
            // seconds with nothing the King could do about it.
            if status.as_u16() == 413 {
                return Err(ModelError::TooLarge(format!(
                    "{detail} (the request body was {} bytes)",
                    sent
                )));
            }

            // Surface the provider's own words. An opaque "request failed" here
            // is the fastest way to waste the user's afternoon.
            return Err(ModelError::Refused(detail));
        }

        let parsed: Value = serde_json::from_str(&body)
            .map_err(|e| ModelError::Transport(format!("unreadable response: {e}")))?;
        let parsed = match self.wire {
            Wire::Chat => parsed,
            Wire::Responses => chat_from_responses(&parsed),
        };

        answer_from(&parsed)
            .map(|answer| answer.weighing(sent))
            .inspect_err(|e| {
                // The one place the raw reply is still in hand.
                //
                // This module logged nothing at all, and an empty reply cost a full
                // investigation that ended in "unknowable": `answer_from` parses the
                // body, returns an error naming a symptom, and the bytes that caused
                // it are dropped on the way out. The next one should cost a log line.
                //
                // Bounded, and on stderr beside the server's other diagnostics --
                // this crate has no `tracing`, and adding one for a single line is
                // not the trade. It carries conversation content, so it is bounded
                // hard and written only on the error path: a reply that parsed
                // needs no forensics.
                eprintln!(
                    "  A reply from {} could not be read ({e}). The body began: {}",
                    self.id,
                    truncate(&body, 600)
                );
            })
    }

    fn id(&self) -> &str {
        &self.id
    }

    fn can_act(&self) -> bool {
        self.can_act
    }

    fn can_see(&self) -> bool {
        self.can_see
    }

    fn reasons(&self) -> bool {
        self.reasons
    }

    fn context_window(&self) -> usize {
        self.context_window
    }
}

/// Translates a finished chat-completions request into the Responses API.
///
/// Done as a translation of the chat body rather than a second history walker,
/// so shedding, batching and picture placement are decided once, in
/// [`messages`], for both wire formats.
fn responses_body(chat: &Value) -> Value {
    let mut instructions = Vec::new();
    let mut input = Vec::new();

    for message in chat["messages"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        match message["role"].as_str().unwrap_or_default() {
            "system" => instructions.push(content_text(&message["content"])),
            "tool" => input.push(json!({
                "type": "function_call_output",
                "call_id": message["tool_call_id"],
                "output": content_text(&message["content"]),
            })),
            role => {
                let assistant = role == "assistant";
                let parts: Vec<Value> = match &message["content"] {
                    Value::String(text) if !text.is_empty() => vec![text_part(text, assistant)],
                    Value::Array(parts) => parts
                        .iter()
                        .filter_map(|part| match part["type"].as_str() {
                            Some("text") => part["text"].as_str().map(|t| text_part(t, assistant)),
                            Some("image_url") => Some(json!({
                                "type": "input_image",
                                "image_url": part["image_url"]["url"],
                            })),
                            _ => None,
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                if !parts.is_empty() {
                    input.push(json!({ "type": "message", "role": role, "content": parts }));
                }
                for call in message["tool_calls"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    input.push(json!({
                        "type": "function_call",
                        "call_id": call["id"],
                        "name": call["function"]["name"],
                        "arguments": call["function"]["arguments"],
                    }));
                }
            }
        }
    }

    let mut body = json!({
        "model": chat["model"],
        "instructions": instructions.join("\n\n"),
        "input": input,
        "max_output_tokens": chat["max_tokens"],
        "store": false,
    });
    if let Some(effort) = chat["reasoning_effort"].as_str() {
        body["reasoning"] = json!({ "effort": effort, "summary": "auto" });
    }
    if let Some(tools) = chat["tools"].as_array() {
        body["tools"] = json!(tools
            .iter()
            .map(|t| json!({
                "type": "function",
                "name": t["function"]["name"],
                "description": t["function"]["description"],
                "parameters": t["function"]["parameters"],
            }))
            .collect::<Vec<_>>());
        body["tool_choice"] = chat["tool_choice"].clone();
        body["parallel_tool_calls"] = chat["parallel_tool_calls"].clone();
    }
    body
}

/// Assistant history is `output_text`; everything the King said is `input_text`.
fn text_part(text: &str, assistant: bool) -> Value {
    json!({
        "type": if assistant { "output_text" } else { "input_text" },
        "text": text,
    })
}

/// Reshapes a Responses API reply as a chat-completions one, so [`answer_from`]
/// -- and every diagnosis it makes of an empty, truncated or filtered reply --
/// serves both wire formats.
fn chat_from_responses(response: &Value) -> Value {
    let mut text = Vec::new();
    let mut calls = Vec::new();
    let mut thinking = Vec::new();

    for item in response["output"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
    {
        match item["type"].as_str() {
            Some("message") => {
                for part in item["content"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    if let Some(t) = part["text"].as_str() {
                        text.push(t.to_string());
                    } else if let Some(r) = part["refusal"].as_str() {
                        text.push(r.to_string());
                    }
                }
            }
            Some("function_call") => calls.push(json!({
                "id": item["call_id"],
                "type": "function",
                "function": { "name": item["name"], "arguments": item["arguments"] },
            })),
            Some("reasoning") => {
                for part in item["summary"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or_default()
                {
                    if let Some(t) = part["text"].as_str() {
                        thinking.push(t.to_string());
                    }
                }
            }
            _ => {}
        }
    }

    let reason = response["incomplete_details"]["reason"].as_str();
    let finish = match (response["status"].as_str(), reason) {
        (Some("incomplete"), Some("max_output_tokens")) => "length",
        (Some("incomplete"), Some("content_filter")) => "content_filter",
        _ if !calls.is_empty() => "tool_calls",
        _ => "stop",
    };

    let mut message = json!({ "role": "assistant", "content": text.join("") });
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    if !thinking.is_empty() {
        message["reasoning_text"] = json!(thinking.join("\n\n"));
    }

    let usage = &response["usage"];
    let mut chat = json!({ "choices": [{ "message": message, "finish_reason": finish }] });
    if let Some(total) = usage["total_tokens"].as_u64() {
        chat["usage"] = json!({ "total_tokens": total });
    } else if let Some(input) = usage["input_tokens"].as_u64() {
        chat["usage"] = json!({ "prompt_tokens": input });
    }
    chat
}

/// Reads one chat-completions response into an [`Answer`].
///
/// Lifted out of `take_turn` so the shape can be tested without a gateway: the
/// bug this exists to prevent was invisible from the outside, because a reply
/// whose tool calls were never read is indistinguishable from a model that
/// chose to say something instead.
fn answer_from(parsed: &Value) -> Result<Answer, ModelError> {
    // Every choice, not just the first.
    //
    // Copilot splits a Claude reply that both narrates and acts across
    // *several* choices: `choices[0]` carries the prose with no `tool_calls` at
    // all, and each tool call arrives as its own further choice. Reading only
    // `choices[0]` therefore saw a model that had asked to run three commands
    // as a model that had merely said "I'll start by exploring the repository"
    // -- which is `Reply::Spoke`, which ends the turn. That is why real plans
    // died on their opening sentence, and it left no error behind: the calls
    // were not malformed, they were never looked at.
    //
    // OpenAI-shaped models put everything in `choices[0]` and are unchanged by
    // this: one choice in, one choice out.
    let choices = parsed["choices"].as_array().cloned().unwrap_or_default();

    // `"choices": []` is the gateway delivering nothing at all -- not a model
    // that chose silence. Named apart so the log points at the gateway, and
    // transient because the identical request usually succeeds next time.
    if choices.is_empty() {
        return Err(ModelError::Empty(
            "Copilot sent a reply with no choices in it: the gateway delivered no answer \
             from the model."
                .to_string(),
        ));
    }

    // Read once, before any ending: how full the window is is true of the turn,
    // not of the way it happened to end.
    let tokens = tokens_used(parsed);
    let usage = usage_of(parsed);
    // `length` beats whatever the first choice happened to say. A split reply
    // can finish `tool_calls` on `choices[0]` and `length` on a later one --
    // the model was cut off mid-thought, and taking the first non-null answer
    // would report a clean ending for a truncated turn. That is the exact
    // misdiagnosis the empty-reply branch below exists to avoid making.
    let finish = choices
        .iter()
        .filter_map(|c| c["finish_reason"].as_str())
        .max_by_key(|reason| u8::from(*reason == "length"))
        .unwrap_or_default();

    // Tool calls take precedence over any prose alongside them. A model often
    // narrates what it is about to do in the same message; treating that
    // narration as the finished answer would settle the plan while the model
    // still had work it wanted to do. It is no longer *discarded* either -- it
    // rides along as `narration`, because "here is what I am about to do and
    // why" is exactly the thread the next round needs.
    //
    // Gathered across choices in the order the gateway listed them, so a split
    // reply is put back together as the single decision it was.
    let mut calls = Vec::new();
    let mut unreadable: Vec<String> = Vec::new();
    let mut narrations: Vec<String> = Vec::new();
    let mut reasoning: Option<kingdom_core::Reasoning> = None;
    for choice in &choices {
        let message = &choice["message"];
        let asked = parse_acts(&message["tool_calls"]);
        calls.extend(asked.calls);
        unreadable.extend(asked.unreadable);
        let said = content_text(&message["content"]);
        let said = said.trim();
        if !said.is_empty() {
            narrations.push(said.to_string());
        }
        // Merged across every choice, not taken from the first that has any.
        //
        // This is the same split as the tool calls above, and it bites harder.
        // The signature or encrypted trace that authenticates a thinking block
        // may ride on a *later* choice than the prose -- or each choice may
        // carry its own. Keeping only the first meant `messages()` replayed an
        // assistant turn whose signature did not cover its tool calls, which
        // gateways either reject outright or silently discard the reasoning
        // from. See `parse_reasoning` on why the opaque half is echoed back
        // verbatim and under its own key.
        //
        // Earlier keys win on collision, matching the order the gateway listed
        // the choices in: a blob is echoed back under the key it arrived under,
        // and the first arrival is the one the rest of the reply was built on.
        if let Some(found) = parse_reasoning(message) {
            match &mut reasoning {
                None => reasoning = Some(found),
                Some(have) => {
                    if have.text.is_none() {
                        have.text = found.text;
                    }
                    for (key, value) in found.opaque {
                        have.opaque.entry(key).or_insert(value);
                    }
                }
            }
        }
    }
    let text = narrations.join("\n\n");

    if !calls.is_empty() {
        return Ok(Answer {
            reply: Reply::Acts(Acts {
                calls,
                reasoning,
                narration: (!text.is_empty()).then_some(text),
            }),
            tokens,
            usage,
            // `answer_from` reads the *response* and has never seen the request.
            // `take_turn` measured that on its way out and fills this in with
            // `Answer::weighing`.
            bytes: 0,
        });
    }

    if text.is_empty() {
        // Before anything is called empty: a reply whose tool calls we could
        // not read is not a silent model, it is a model we failed to hear.
        //
        // `parse_acts` drops a call with no id or no name, because neither can
        // be answered -- but dropping it *silently* turned "the court asked for
        // three things in a shape we do not parse" into "the court said
        // nothing", which sends the reader looking for a model problem when the
        // problem is ours. The module's promise that a malformed call is still
        // reported was kept for bad arguments and broken for a bad envelope.
        if !unreadable.is_empty() {
            return Err(ModelError::Refused(format!(
                "Copilot asked for {} tool {} in a shape Kingdom could not read ({}). \
                 This is a bug in Kingdom or a change in the gateway's wire format, \
                 not something the model did wrong.",
                unreadable.len(),
                if unreadable.len() == 1 {
                    "call"
                } else {
                    "calls"
                },
                unreadable.join(", "),
            )));
        }

        // A `content_filter` finish is a considered refusal by the provider's
        // safety classifier, not a reply that failed to arrive. Folding it into
        // `Empty` is what made a real plan unrecoverable: every automatic retry
        // and every manual "keep going" resent the identical transcript and
        // was filtered identically, burning the retry budget on a request that
        // was never going to answer differently.
        //
        // Deliberately *not* transient, for the same reason `TooLarge` is not:
        // the fix is a *different* request -- rephrasing the ask, or dropping
        // whatever in the transcript tripped the classifier -- not the same one
        // resent.
        if finish == "content_filter" {
            let filtered_choice = choices
                .iter()
                .find(|c| c["finish_reason"].as_str() == Some("content_filter"));
            let why = filtered_choice.and_then(|c| content_filter_reason(c, parsed));
            return Err(ModelError::Refused(match why {
                Some(why) => format!(
                    "The model's safety filter blocked this reply (finish_reason: \
                     content_filter) -- {why}. Retrying the same request will not help \
                     -- rephrase the request, or continue from a point before whatever \
                     in the conversation tripped the filter."
                ),
                None => "The model's safety filter blocked this reply (finish_reason: \
                     content_filter). The gateway gave no further detail. Retrying the \
                     same request will not help -- rephrase the request, or continue \
                     from a point before whatever in the conversation tripped the \
                     filter."
                    .to_string(),
            }));
        }

        // An empty reply after a `length` finish is not the model declining to
        // answer -- it is the model spending its entire output budget on
        // reasoning and having nothing left to say with. Those are different
        // problems with different fixes, and reporting both as "empty reply"
        // sends the reader looking in the wrong place. This is how the 4096
        // token budget hid for as long as it did.
        //
        // Deliberately *not* transient: the next attempt would spend the same
        // budget the same way. The fix is a larger cap or a lower effort, and
        // retrying would only bill the user twice more for the same silence.
        if finish == "length" {
            return Err(ModelError::Refused(
                "The model used its entire output budget before answering. This usually \
                 means a high reasoning effort on a long conversation."
                    .to_string(),
            ));
        }

        // A reply carrying thinking and nothing else. Named apart from silence
        // of unknown cause because it is a *known* thing a reasoning model
        // does -- it spent the round thinking and never got to the answer --
        // and because the reader who sees this message knows to look at the
        // effort setting rather than at the gateway.
        if reasoning.as_ref().is_some_and(|r| !r.is_empty()) {
            return Err(ModelError::Empty(
                "The model thought but did not answer: the reply carried its reasoning \
                 and nothing else."
                    .to_string(),
            ));
        }

        return Err(ModelError::Empty(
            "Copilot returned an empty reply.".to_string(),
        ));
    }

    Ok(Answer {
        reply: Reply::Spoke(Draft {
            summary: first_sentence(&text),
            body: text,
        }),
        tokens,
        usage,
        // See the note on the acting arm above: the request's weight is the
        // caller's to add.
        bytes: 0,
    })
}

/// How many tokens a reply says it cost, if it says.
///
/// `total_tokens` first, `prompt_tokens` second. The prompt alone is what was
/// *sent* and understates the window by a whole reply -- and the reply is
/// already part of the exchange the next turn will resend, so the total is the
/// honest reading of how full the window stands once this turn is over.
///
/// `None` rather than `0` when the block is absent. Zero would be drawn as an
/// empty window, which is a claim about the conversation; absence is the truth.
/// The (input, output) tokens a response was billed as, in either the chat
/// (`prompt_tokens`/`completion_tokens`) or responses (`input_tokens`/
/// `output_tokens`) spelling.
fn usage_of(response: &Value) -> Option<(u64, u64)> {
    let usage = &response["usage"];
    let input = usage["prompt_tokens"]
        .as_u64()
        .or_else(|| usage["input_tokens"].as_u64())?;
    let output = usage["completion_tokens"]
        .as_u64()
        .or_else(|| usage["output_tokens"].as_u64())
        .unwrap_or(0);
    Some((input, output))
}

fn tokens_used(response: &Value) -> Option<usize> {
    let usage = &response["usage"];
    usage["total_tokens"]
        .as_u64()
        .or_else(|| usage["prompt_tokens"].as_u64())
        .map(|t| t as usize)
}

/// Whatever the gateway said about *why* a `content_filter` finish happened,
/// if it said anything.
///
/// Spelled several ways because no one shape is authoritative here either:
/// some gateways put a refusal sentence on the message itself (`message.refusal`,
/// the same field OpenAI uses for a model-level refusal), others attach
/// per-category results to the choice (`content_filter_results`, Azure's
/// shape), and others attach them to the request as a whole
/// (`prompt_filter_results`, keyed by which choice's prompt they judged).
/// Reading all three costs a few branches; reporting none of them is the thing
/// this exists to fix -- "the safety filter blocked this" with no further word
/// is as unhelpful as "empty reply" was before it had a name.
///
/// `None` when the gateway truly said nothing beyond the bare finish reason,
/// which is the common case today: the reader is told that plainly rather than
/// being shown an empty parenthetical.
fn content_filter_reason(choice: &Value, response: &Value) -> Option<String> {
    if let Some(refusal) = choice["message"]["refusal"].as_str() {
        let refusal = refusal.trim();
        if !refusal.is_empty() {
            return Some(format!("the model said: \"{refusal}\""));
        }
    }

    let mut categories = flagged_categories(&choice["content_filter_results"]);
    if categories.is_empty() {
        categories = flagged_categories(&response["prompt_filter_results"]);
    }
    if categories.is_empty() {
        return None;
    }
    categories.sort();
    Some(format!("flagged: {}", categories.join(", ")))
}

/// The categories a `content_filter_results`-shaped object marked `filtered`.
///
/// Azure's own shape is `{"hate": {"filtered": true, "severity": "medium"}, ...}`,
/// and `prompt_filter_results` is the same shape nested one level under an
/// array of `{"prompt_index": N, "content_filter_results": {...}}`. Both are
/// tried here rather than assuming which one arrived, so a category is read
/// wherever the gateway put it.
fn flagged_categories(results: &Value) -> Vec<String> {
    let object = results
        .as_object()
        .or_else(|| results.as_array()?.first()?["content_filter_results"].as_object());
    let Some(object) = object else {
        return Vec::new();
    };
    object
        .iter()
        .filter(|(_, v)| v["filtered"].as_bool() == Some(true))
        .map(|(name, v)| match v["severity"].as_str() {
            Some(severity) => format!("{name} ({severity})"),
            None => name.clone(),
        })
        .collect()
}

/// Reads whatever thinking the gateway returned alongside a reply.
///
/// Spelled several ways because the catalogue is not ours and this is a young
/// part of the API: Copilot has used `reasoning_content` and `reasoning`, and
/// signed variants arrive under their own keys. Reading the plausible spellings
/// costs a few branches; guessing one and being wrong costs the model its train
/// of thought on every round, silently -- which is the failure this whole
/// change exists to fix, and it left no error behind while it was happening.
///
/// The opaque half is copied verbatim, never inspected, and -- critically --
/// keyed by the field it arrived in, so [`messages`] can put it back under that
/// same name. Reading `signature` and writing `reasoning_opaque` is not a round
/// trip; see [`kingdom_core::Reasoning::opaque`].
fn parse_reasoning(message: &Value) -> Option<kingdom_core::Reasoning> {
    let text = ["reasoning_content", "reasoning_text"]
        .iter()
        .find_map(|key| message[*key].as_str())
        .or_else(|| message["reasoning"].as_str())
        .or_else(|| message["reasoning"]["content"].as_str())
        .map(str::to_string);

    let mut opaque = std::collections::BTreeMap::new();
    // Every opaque field present, not the first one found: a provider that
    // sends both a signature and an encrypted trace needs both back, and
    // stopping at the first would silently drop the rest.
    for key in ["reasoning_opaque", "encrypted_content", "signature"] {
        let found = &message[key];
        if !found.is_null() {
            opaque.insert(key.to_string(), found.clone());
        }
    }
    // Where reasoning came as an object rather than a string, anything beyond
    // the prose we already read may need echoing back. Kept whole and under its
    // own key so it goes back as the object it was.
    if opaque.is_empty() && message["reasoning"].is_object() {
        opaque.insert("reasoning".to_string(), message["reasoning"].clone());
    }

    let reasoning = kingdom_core::Reasoning { text, opaque };
    (!reasoning.is_empty()).then_some(reasoning)
}

/// What one choice's `tool_calls` array yielded: the calls, and the ones we
/// could not make sense of.
///
/// The second half exists because dropping a call silently is how a reply that
/// asked for three things came to be reported as an empty one. See
/// [`parse_acts`].
struct ParsedActs {
    calls: Vec<Act>,
    /// One short description per call that could not be read, for the error.
    /// Never the arguments -- those are conversation content, and this string
    /// ends up in the user's face and in a log line.
    unreadable: Vec<String>,
}

/// Reads the `tool_calls` array into calls we can actually make.
///
/// `arguments` arrives as a *string* of JSON rather than JSON, and a model is
/// perfectly capable of producing one that does not parse. Rather than drop
/// such a call -- leaving the model waiting forever for a result to a call
/// nothing recorded -- the raw text is kept as a JSON string. The tool then
/// refuses it for the honest reason, and the model is told what it actually
/// sent.
///
/// A call with no `id` or no `name` is a different matter: neither can be
/// answered, because the result would have nothing to quote back and nothing to
/// run. Those are still dropped -- but they are now *counted*, and
/// [`answer_from`] reports them rather than going on to call the reply empty.
/// Inventing an id would be worse: it would have Kingdom answer a call the
/// gateway never made.
fn parse_acts(tool_calls: &Value) -> ParsedActs {
    let mut calls = Vec::new();
    let mut unreadable = Vec::new();

    for call in tool_calls
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
    {
        let name = call["function"]["name"].as_str();
        let id = call["id"].as_str();

        let (Some(name), Some(id)) = (name, id) else {
            // Named by whichever half we did get, so the report says something
            // more useful than "one call". Never the arguments.
            unreadable.push(match (name, id) {
                (Some(name), None) => format!("{name} with no id"),
                (None, Some(id)) => format!("{id} with no name"),
                _ => "one with neither id nor name".to_string(),
            });
            continue;
        };

        let raw = call["function"]["arguments"].as_str().unwrap_or("{}");
        calls.push(Act {
            id: id.to_string(),
            tool: name.to_string(),
            input: serde_json::from_str(raw).unwrap_or_else(|_| Value::String(raw.to_string())),
        });
    }

    ParsedActs { calls, unreadable }
}

/// A message's `content`, however this gateway chose to spell it.
///
/// A plain string is the common shape. An **array of parts** is the other one,
/// and reading only the first is why a reply with prose in it could be recorded
/// as silence: `as_str()` on an array yields `None`, which became `""`, which
/// became "Copilot returned an empty reply".
///
/// Two spellings for the same reason [`parse_reasoning`] reads several and
/// `can_see` reads three -- the catalogue is not ours, and the cost of guessing
/// one and being wrong is a turn that looks like it never happened. Parts of a
/// type we do not know are skipped rather than stringified: an image part
/// rendered as its own JSON would put a base64 blob in the transcript.
fn content_text(content: &Value) -> String {
    if let Some(said) = content.as_str() {
        return said.to_string();
    }

    let Some(parts) = content.as_array() else {
        return String::new();
    };

    parts
        .iter()
        .filter_map(|part| {
            // A bare string in the array, or the tagged `{"type":"text"}` part.
            part.as_str().or_else(|| part["text"].as_str())
        })
        .collect::<Vec<_>>()
        .join("")
}

/// The system prompt: whatever `system_prompt.rs` assembled.
///
/// Deliberately thin. This used to *build* the prompt, which quietly made it
/// Copilot's prompt rather than Kingdom's -- a second provider would have had
/// to reinvent it, and the two would have drifted the first time either was
/// touched. What a model is told is content, and content belongs in
/// [`crate::llm::system_prompt`]; a provider's job is transport.
///
/// The metaphor is still deliberately absent from it. It exists to give the
/// *user* a stance toward their agents; it is not information about the work,
/// and sending it only nudges the model into answering in costume instead of
/// answering the question.
fn system_prompt(brief: &Brief) -> String {
    brief.system_prompt.render()
}

/// Pulls `{"error":{"message":…}}` out of an error body, falling back to the
/// raw text when the shape is unfamiliar.
fn provider_message(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    v["error"]["message"]
        .as_str()
        .map(|s| s.to_string())
        .or_else(|| v["message"].as_str().map(|s| s.to_string()))
}

fn first_sentence(text: &str) -> String {
    let prose = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("");
    match prose.find(". ") {
        Some(i) => truncate(&prose[..=i], 200),
        None => truncate(prose, 200),
    }
}

fn truncate(text: &str, max: usize) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= max {
        return trimmed.to_string();
    }
    format!("{}…", trimmed.chars().take(max).collect::<String>())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A brief holding one settled tool call, optionally with a picture.
    fn brief_with_tool_call(images: Vec<kingdom_core::ToolImage>) -> Brief {
        let mut tool_call = kingdom_core::ToolCall::started(
            "call-1",
            "read_image",
            serde_json::json!({ "path": "shot.png" }),
        );
        tool_call.outcome = Some(kingdom_core::ToolOutcome::seen(
            "Looked at shot.png.",
            images,
        ));

        Brief {
            system_prompt: crate::llm::SystemPrompt {
                city: crate::llm::CityBrief {
                    name: "Testburg".into(),
                    path: "/dev/testburg".into(),
                    stack: "Rust".into(),
                    file_count: 1,
                    has_git: false,
                    dirty_files: 0,
                    notable_paths: Vec::new(),
                },
                ..Default::default()
            },
            turns: vec![Turn::Tool(tool_call)],
            aside: None,
            tools: Vec::new(),
            budget: Budget::FULL,
        }
    }

    fn a_picture() -> Vec<kingdom_core::ToolImage> {
        vec![kingdom_core::ToolImage {
            media_type: "image/png".into(),
            data: "QUJD".into(),
        }]
    }

    /// One reply that took a screenshot and looked at it, carrying real weight.
    ///
    /// The base64 is sized like the ones that killed the plan -- ~800 KB each --
    /// because a test with a four-byte picture would pass whatever the budget
    /// did, and it is the weight that is the bug.
    fn a_look(i: usize) -> kingdom_core::ToolCall {
        let mut tool_call = kingdom_core::ToolCall::started(
            format!("look-{i}"),
            "read_image",
            json!({ "path": format!("shot-{i}.png") }),
        );
        tool_call = tool_call.in_reply(format!("look-reply-{i}"), None, None);
        tool_call.outcome = Some(kingdom_core::ToolOutcome::seen(
            format!("Looked at shot-{i}.png."),
            vec![kingdom_core::ToolImage {
                media_type: "image/png".into(),
                data: "Q".repeat(800_000),
            }],
        ));
        tool_call
    }

    /// A signed thinking blob of `size` bytes, under the key a gateway sends.
    fn signature(size: usize) -> std::collections::BTreeMap<String, Value> {
        [("signature".to_string(), json!("s".repeat(size)))]
            .into_iter()
            .collect()
    }

    /// A settled call, optionally tied to a reply and carrying its thinking.
    fn call(id: &str, batch: Option<&str>, reasoning: Option<&str>) -> kingdom_core::ToolCall {
        let mut tool_call = kingdom_core::ToolCall::started(
            id,
            "read_file",
            serde_json::json!({ "path": format!("{id}.rs") }),
        );
        if let Some(batch) = batch {
            tool_call = tool_call.in_reply(
                batch,
                reasoning.map(|text| kingdom_core::Reasoning {
                    text: Some(text.to_string()),
                    opaque: Default::default(),
                }),
                None,
            );
        }
        tool_call.outcome = Some(kingdom_core::ToolOutcome::done(format!("contents of {id}")));
        tool_call
    }

    fn brief_with(turns: Vec<Turn>) -> Brief {
        Brief {
            system_prompt: crate::llm::SystemPrompt::default(),
            turns,
            aside: None,
            tools: Vec::new(),
            budget: Budget::FULL,
        }
    }

    /// Every assistant turn that asked for tools is followed *directly* by one
    /// result per call, ids in order, with nothing in between.
    ///
    /// The rule Anthropic enforces and OpenAI does not, which is why breaking it
    /// went unnoticed until a Claude model hit it: "`tool_use` ids were found
    /// without `tool_result` blocks immediately after".
    fn assert_results_follow_their_calls(messages: &[Value]) {
        for (at, message) in messages.iter().enumerate() {
            let Some(calls) = message["tool_calls"].as_array() else {
                continue;
            };
            for (offset, call) in calls.iter().enumerate() {
                let next = messages.get(at + 1 + offset);
                assert!(
                    next.is_some_and(|m| m["role"] == "tool" && m["tool_call_id"] == call["id"]),
                    "call {} must be answered at message {}, got {next:#?}",
                    call["id"],
                    at + 1 + offset,
                );
            }
        }
    }

    /// The 400 a Claude model kept dying on: a reply that read two images.
    ///
    /// Each picture used to follow its own result, so the first picture's
    /// synthetic `user` message landed between the two results and Anthropic
    /// refused the second call as unanswered -- on every retry, because the
    /// request is rebuilt from the same transcript.
    #[test]
    fn a_batchs_pictures_follow_all_of_its_results() {
        let looked = |id: &str| {
            let mut tool_call = call(id, Some("reply-1"), None);
            tool_call.outcome = Some(kingdom_core::ToolOutcome::seen(
                format!("Looked at {id}."),
                a_picture(),
            ));
            tool_call
        };
        let messages = messages(
            &brief_with(vec![Turn::Tool(looked("a")), Turn::Tool(looked("b"))]),
            true,
        );

        assert_results_follow_their_calls(&messages);
        let roles: Vec<_> = messages.iter().map(|m| m["role"].clone()).collect();
        assert_eq!(
            roles,
            ["system", "assistant", "tool", "tool", "user", "user"],
            "both results, then both pictures"
        );
    }

    /// The regression this whole change exists for.
    ///
    /// A reasoning model that is not handed back its own thinking loses the
    /// thread of its investigation between rounds: it sees N tool results and
    /// no record of why it asked for any of them, so it re-derives a strategy
    /// from raw output and re-reads what it has already read. That failure is
    /// invisible at the type level -- the request is well-formed and the
    /// gateway accepts it happily -- and shows up only as an agent that wanders
    /// for 24 rounds and proposes nothing. Nothing but an assertion catches it.
    #[test]
    fn a_models_own_reasoning_is_handed_back_to_it() {
        let messages = messages(
            &brief_with(vec![Turn::Tool(call(
                "call-1",
                Some("reply-1"),
                Some("The title is read in sidebar.rs, so that is where to look."),
            ))]),
            false,
        );

        let assistant = messages
            .iter()
            .find(|m| m["role"] == "assistant")
            .expect("the call must still be replayed");

        assert_eq!(
            assistant["reasoning_content"],
            "The title is read in sidebar.rs, so that is where to look.",
            "the model's thinking must survive the round trip: {assistant:#?}"
        );
    }

    /// The signed half of the thinking must go back under its own key.
    ///
    /// The sharper edge of the regression above, and the one that survived it.
    /// A gateway that signs a thinking block rejects -- or silently discards --
    /// one whose signature arrived under a name it does not know, so reading
    /// `signature` and writing `reasoning_opaque` loses the reasoning just as
    /// completely as dropping it, while looking entirely correct on the wire.
    /// Every opaque blob observed in a real plan was a bare string, so this is
    /// the path that actually runs, not an exotic one.
    #[test]
    fn a_signed_thinking_block_goes_back_under_the_key_it_arrived_under() {
        // What a gateway actually sends: prose beside a signature.
        let reasoning = parse_reasoning(&json!({
            "reasoning_content": "the title is read in sidebar.rs",
            "signature": "c2lnbmVkLWJsb2I=",
        }))
        .expect("a signed thinking block is reasoning worth keeping");

        let mut tool_call = kingdom_core::ToolCall::started("call-1", "read_file", json!({}));
        tool_call = tool_call.in_reply("reply-1", Some(reasoning), None);
        tool_call.outcome = Some(kingdom_core::ToolOutcome::done("contents"));

        let messages = messages(&brief_with(vec![Turn::Tool(tool_call)]), false);
        let assistant = messages
            .iter()
            .find(|m| m["role"] == "assistant")
            .expect("the call must still be replayed");

        assert_eq!(
            assistant["signature"], "c2lnbmVkLWJsb2I=",
            "the blob must go back under the key it came in on: {assistant:#?}"
        );
        assert!(
            assistant["reasoning_opaque"].is_null(),
            "re-keying the blob is what broke this: {assistant:#?}"
        );
    }

    /// Calls from one reply are one decision, and must be replayed as one.
    ///
    /// A model that asked for three files in a single message did not
    /// deliberate between them. Emitting three assistant turns would teach it
    /// that it had -- and, worse, would imply a reasoning step before each read
    /// that never happened.
    #[test]
    fn calls_from_one_reply_are_replayed_as_one_assistant_turn() {
        let messages = messages(
            &brief_with(vec![
                Turn::Tool(call("call-1", Some("reply-1"), Some("read both"))),
                Turn::Tool(call("call-2", Some("reply-1"), None)),
                // A separate reply: must not be folded in with the two above.
                Turn::Tool(call("call-3", Some("reply-2"), None)),
            ]),
            false,
        );

        let assistants: Vec<_> = messages
            .iter()
            .filter(|m| m["role"] == "assistant")
            .collect();
        assert_eq!(
            assistants.len(),
            2,
            "two replies asked for three calls, so there are two assistant turns: {assistants:#?}"
        );
        assert_eq!(
            assistants[0]["tool_calls"].as_array().map(Vec::len),
            Some(2),
            "the first reply's two calls belong to one turn"
        );
        assert_eq!(
            assistants[1]["tool_calls"].as_array().map(Vec::len),
            Some(1)
        );

        // Every call still gets its result, whatever the grouping did.
        assert_eq!(messages.iter().filter(|m| m["role"] == "tool").count(), 3);
        assert_results_follow_their_calls(&messages);
    }

    /// A record written before batches existed must still replay correctly.
    ///
    /// Those calls have no batch, and grouping them on the strength of two
    /// `None`s being equal would invent a joint decision that may never have
    /// happened. They stand alone, which is the behaviour they already had.
    #[test]
    fn calls_from_before_batches_existed_each_stand_alone() {
        let messages = messages(
            &brief_with(vec![
                Turn::Tool(call("call-1", None, None)),
                Turn::Tool(call("call-2", None, None)),
            ]),
            false,
        );

        assert_eq!(
            messages.iter().filter(|m| m["role"] == "assistant").count(),
            2,
            "unbatched calls must not be grouped on the strength of both being None"
        );
    }

    /// Tool settings ride with the tools, and are absent without them.
    ///
    /// The presence half is what stops the model taking one round per call: it
    /// may batch independent reads into a single reply, and every round it
    /// skips is one whole transcript not resent.
    ///
    /// The absence half is not tidiness. A gateway handed `tool_choice` with no
    /// `tools` to choose from rejects the request, which would take out exactly
    /// the models that cannot call tools -- the ones already getting a
    /// prose-only turn.
    #[test]
    fn tool_settings_are_sent_with_tools_and_never_without() {
        let spec = ToolSpec {
            name: "read_file".to_string(),
            description: "reads a file".to_string(),
            schema: json!({"type": "object"}),
        };

        let armed = request_body("m", None, Vec::new(), &[spec], None);
        assert_eq!(armed["tool_choice"], "auto");
        assert_eq!(armed["parallel_tool_calls"], true);

        let unarmed = request_body("m", None, Vec::new(), &[], None);
        assert!(unarmed.get("tools").is_none());
        assert!(
            unarmed.get("tool_choice").is_none(),
            "a gateway given tool_choice with no tools rejects the request"
        );
        assert!(unarmed.get("parallel_tool_calls").is_none());
    }

    /// The budget must come from the model, not from a constant.
    ///
    /// A fixed 4096 here is what let a high-effort model spend its whole output
    /// allowance on reasoning and return nothing, failing the plan. The wiring
    /// from catalogue to request is several hops long and every one of them is
    /// silent when it breaks.
    #[test]
    fn the_output_budget_comes_from_the_models_own_catalogue_entry() {
        let declared = request_body("m", None, Vec::new(), &[], Some(64_000));
        assert_eq!(declared["max_tokens"], 64_000);

        // A model that declares no limit is still usable, and gets a budget
        // well clear of what reasoning costs -- see `FALLBACK_OUTPUT_TOKENS`.
        let silent = request_body("m", None, Vec::new(), &[], None);
        assert_eq!(silent["max_tokens"], FALLBACK_OUTPUT_TOKENS);
        assert!(
            silent["max_tokens"].as_u64().unwrap() > 4096,
            "the fallback must not reinstate the budget that caused this bug"
        );
    }

    /// A long result is bounded on the wire but never silently.
    ///
    /// Every tool result is resent on every round, so an unbounded one is a
    /// bill that grows with the square of the conversation. The marker is the
    /// half that matters: a model told the middle is missing can go back for
    /// it, while one that is not will reason about a file it believes it read
    /// in full.
    #[test]
    fn a_long_tool_result_is_bounded_and_says_so() {
        let long = "x".repeat(MOST_REPLAYED * 2);
        let out = replayed(&long, MOST_REPLAYED);

        assert!(out.len() < long.len(), "a long result must be bounded");
        assert!(
            out.contains("were not replayed"),
            "truncation must be visible to the model, not silent: {out:.200}"
        );
        // Short results are untouched -- the common case must not grow a note.
        assert_eq!(replayed("a short result", MOST_REPLAYED), "a short result");
    }

    /// WO-51: a finished stage's results stop riding every later request.
    #[test]
    fn a_settled_stages_results_are_replayed_short() {
        let log = "line\n".repeat(2000);
        let call = |id: &str| {
            let mut c = kingdom_core::ToolCall::started(id, "bash", json!({ "cmd": "cargo test" }));
            c = c.in_reply(id, None, None);
            c.outcome = Some(kingdom_core::ToolOutcome::done(log.clone()));
            Turn::Tool(c)
        };
        let ask = |s: &str| Turn::Message(kingdom_core::Message::new(Speaker::User, s));
        let turns = vec![ask("build"), call("old"), ask("verify"), call("new")];
        let out = messages(&brief_with(turns), false);
        let result = |id: &str| {
            out.iter().find(|m| m["tool_call_id"] == id).unwrap()["content"]
                .as_str()
                .unwrap()
                .len()
        };
        assert!(
            result("old") < SETTLED_REPLAYED + 400,
            "old: {}",
            result("old")
        );
        assert!(
            result("new") > SETTLED_REPLAYED * 4,
            "the current stage keeps its results"
        );
    }

    /// Multi-byte text must not be cut mid-character.
    ///
    /// Slicing a `str` off a byte boundary panics, and a panic here would take
    /// down a turn over a source file that merely contained an em dash.
    #[test]
    fn bounding_a_result_does_not_split_a_character() {
        let out = replayed(&"€".repeat(MOST_REPLAYED), MOST_REPLAYED);
        assert!(out.contains("were not replayed"));
    }

    /// The shape chat-completions demands, which nothing but the live gateway
    /// would otherwise check.
    ///
    /// A `role:"tool"` message cannot carry an image part, so the picture has to
    /// follow as a `user` message -- and the tool message must stay a plain
    /// string, because that is the part the format is strict about. Getting
    /// either half wrong is an opaque 400 that costs the user a whole turn, so
    /// both are asserted rather than just "the image is in there somewhere".
    #[test]
    fn a_picture_follows_its_tool_result_as_a_user_message() {
        let messages = messages(&brief_with_tool_call(a_picture()), true);
        assert_results_follow_their_calls(&messages);

        let tool = messages
            .iter()
            .find(|m| m["role"] == "tool")
            .expect("the call still needs its result");
        assert!(
            tool["content"].is_string(),
            "a tool message's content must stay a plain string: {tool}"
        );

        let carrying = messages
            .last()
            .expect("the image message comes last, after the result it belongs to");
        assert_eq!(carrying["role"], "user");
        let parts = carrying["content"]
            .as_array()
            .expect("image content is an array of parts");
        assert_eq!(
            parts[0]["type"], "text",
            "a bare picture with no antecedent leaves the model guessing why"
        );
        assert_eq!(parts[1]["type"], "image_url");
        assert_eq!(
            parts[1]["image_url"]["url"], "data:image/png;base64,QUJD",
            "the data URL is what the format actually reads"
        );
    }

    /// The regression the 413 was: every picture ever taken, on every round.
    ///
    /// A real plan read six screenshots over an hour and then died, three times
    /// in ninety seconds, on `Request Entity Too Large`. 4.02 MB of its 5.3 MB
    /// body was base64 images, every one of which had been looked at and
    /// answered rounds earlier -- and because the request is rebuilt
    /// deterministically from the transcript, "keep going" resent exactly the
    /// same body and was refused exactly the same way.
    ///
    /// The bound is unconditional rather than a response to pressure. A
    /// conversation that happens to fit today would otherwise keep every
    /// picture until the day it does not, and meet this failure deep into an
    /// investigation rather than never.
    #[test]
    fn only_recent_pictures_ride_the_wire() {
        let turns: Vec<Turn> = (0..10).map(|i| Turn::Tool(a_look(i))).collect();
        let messages = messages(&brief_with(turns), true);

        let carried = messages.iter().filter(|m| m["role"] == "user").count();
        assert_eq!(
            carried, RECENT_REPLIES,
            "ten pictures were taken and only the recent ones may be resent: {carried}"
        );

        // Every call still gets its result -- shedding the picture must not
        // shed the call, which the model matches against its own tool_call id.
        assert_eq!(messages.iter().filter(|m| m["role"] == "tool").count(), 10);
        assert_results_follow_their_calls(&messages);
    }

    /// The signature half of the same bound, and the larger half in practice.
    ///
    /// The sibling of [`only_recent_pictures_ride_the_wire`], added a task later
    /// after auditing four real plans that never triggered the pressure path at
    /// all. They did not need to: comfortably under [`Budget::FULL`], each was
    /// carrying every signature it had ever produced -- 638 KB of a 1.15 MB
    /// request on one, and in that case **100%** of it older than
    /// [`LIVE_REPLIES`] and therefore dead by this module's own definition.
    ///
    /// This is the test that fails against the old code, where
    /// `opaque_from_reply` started at `0` and only moved once a body exceeded
    /// the budget. The budget here is deliberately the default: the whole point
    /// is that no pressure is required.
    #[test]
    fn only_recent_signatures_ride_the_wire() {
        let turns: Vec<Turn> = (0..10)
            .map(|i| {
                let mut tool_call = call(&format!("think-{i}"), Some(&format!("reply-{i}")), None);
                tool_call.reasoning = Some(kingdom_core::Reasoning {
                    text: Some(format!("thinking about {i}")),
                    opaque: signature(2_000),
                });
                Turn::Tool(tool_call)
            })
            .collect();

        let messages = messages(&brief_with(turns), false);

        let signed = messages
            .iter()
            .filter(|m| m["role"] == "assistant" && !m["signature"].is_null())
            .count();
        assert_eq!(
            signed, LIVE_REPLIES,
            "ten replies thought, and only the live ones may resend a signature \
             under an ordinary budget: {signed}"
        );

        // The prose half is not a signature and is not bounded by this. It is
        // what stops a model losing the thread of its own investigation -- see
        // `a_models_own_reasoning_is_handed_back_to_it` -- and it is small.
        let thinking = messages
            .iter()
            .filter(|m| m["role"] == "assistant" && !m["reasoning_content"].is_null())
            .count();
        assert_eq!(
            thinking, 10,
            "shedding a stale signature must not shed the prose beside it: {thinking}"
        );

        // And every call still gets its result, for the reason the picture test
        // gives: the model matches these against its own tool_call ids.
        assert_eq!(messages.iter().filter(|m| m["role"] == "tool").count(), 10);
    }

    /// A picture that is gone must say it is gone.
    ///
    /// The same judgement `replayed` makes about a truncated result, and for a
    /// sharper reason: a model that believes it can still see a screenshot will
    /// describe it from memory and be confidently wrong about a UI it is being
    /// asked to verify. Told the attachment is no longer there, it can simply
    /// take another one.
    #[test]
    fn a_dropped_picture_is_admitted_to_the_model() {
        let turns: Vec<Turn> = (0..5).map(|i| Turn::Tool(a_look(i))).collect();
        let messages = messages(&brief_with(turns), true);
        let results: Vec<_> = messages.iter().filter(|m| m["role"] == "tool").collect();

        let oldest = results[0]["content"].as_str().unwrap();
        assert!(
            oldest.contains("is not attached to this request"),
            "an old picture's absence must be stated, not silent: {oldest}"
        );

        let newest = results[results.len() - 1]["content"].as_str().unwrap();
        assert!(
            !newest.contains("is not attached"),
            "a picture that *is* attached must not be disclaimed: {newest}"
        );
    }

    /// A model with no vision hears nothing about pictures either way.
    ///
    /// It was never sent the image, so "the image is not attached" would be news
    /// about a thing that never happened -- and an invitation to take a
    /// screenshot it could not look at.
    #[test]
    fn a_blind_model_is_not_told_about_a_picture_it_never_had() {
        let messages = messages(&brief_with_tool_call(a_picture()), false);
        let tool = messages.iter().find(|m| m["role"] == "tool").unwrap();

        assert!(
            !tool["content"]
                .as_str()
                .unwrap()
                .contains("is not attached"),
            "a model that cannot see must hear nothing about images: {tool}"
        );
    }

    /// The specimen: a conversation of the shape that died, now fitting.
    ///
    /// Modelled on `plan-22` of the `dev` kingdom -- hundreds of entries, six
    /// large screenshots, several hundred KB of signed thinking -- because the
    /// bug was only ever visible in aggregate. Every individual part of that
    /// request was within its own limit; the sum was not, and nothing was
    /// measuring the sum.
    #[test]
    fn a_long_conversation_with_pictures_fits_the_budget() {
        let mut turns = vec![Turn::Message(kingdom_core::Message::new(
            Speaker::User,
            "Replace the kingdom map with Repo City's Bevy renderer",
        ))];

        for i in 0..150 {
            let mut tool_call =
                kingdom_core::ToolCall::started(format!("call-{i}"), "bash", json!({ "cmd": "b" }));
            tool_call = tool_call.in_reply(
                format!("reply-{i}"),
                Some(kingdom_core::Reasoning {
                    text: Some("x".repeat(1200)),
                    opaque: signature(4000),
                }),
                None,
            );
            tool_call.outcome = Some(kingdom_core::ToolOutcome::done("y".repeat(2000)));
            turns.push(Turn::Tool(tool_call));

            // A screenshot every twenty-five replies, as the real plan took.
            if i % 25 == 0 {
                turns.push(Turn::Tool(a_look(1000 + i)));
            }
        }

        let body = serde_json::to_vec(&json!(messages(&brief_with(turns), true)))
            .expect("the request must serialise");

        assert!(
            body.len() < Budget::FULL.bytes,
            "a conversation of the shape that died must now fit: {} bytes",
            body.len()
        );

        // The number that matters is not the budget, it is the one the gateway
        // refused. 5.3 MB went out and came back 413; the same conversation must
        // now be a fraction of that, and it is the images that make the
        // difference -- the last screenshot here is dozens of replies back, so
        // none of them rides at all.
        assert!(
            body.len() < 2 * 1024 * 1024,
            "the body that died was 5.3 MB, three quarters of it stale pictures; \
             this one is {} bytes",
            body.len()
        );
    }

    /// Signed thinking must not be shed while it is still live.
    ///
    /// The delicate half of the budget, and the one that fails silently.
    /// `Reasoning::without_opaque` records that a gateway *discards* thinking
    /// whose signature did not come back -- no error, no warning, just a model
    /// that has quietly lost its reasoning. So pressure on the request may take
    /// old blobs, which nothing is thinking with any more, and must never take
    /// recent ones.
    #[test]
    fn recent_signed_thinking_survives_even_a_squeezed_request() {
        let turns: Vec<Turn> = (0..40)
            .map(|i| {
                let mut tool_call = kingdom_core::ToolCall::started(
                    format!("call-{i}"),
                    "bash",
                    json!({ "cmd": "ls" }),
                );
                tool_call = tool_call.in_reply(
                    format!("reply-{i}"),
                    Some(kingdom_core::Reasoning {
                        text: None,
                        opaque: signature(20_000),
                    }),
                    None,
                );
                tool_call.outcome = Some(kingdom_core::ToolOutcome::done("ok"));
                Turn::Tool(tool_call)
            })
            .collect();

        // A budget far below what those blobs alone weigh, so shedding is
        // forced to reach them. This is the pressure the guarantee holds under.
        let mut brief = brief_with(turns);
        brief.budget = Budget { bytes: 64 * 1024 };

        let messages = messages(&brief, false);
        let signed = messages
            .iter()
            .filter(|m| m["role"] == "assistant" && !m["signature"].is_null())
            .count();

        assert_eq!(
            signed, LIVE_REPLIES,
            "the most recent replies keep the signature the gateway still wants: {signed}"
        );

        // And they must be the *last* ones. Keeping the oldest would satisfy the
        // count while losing exactly the thinking that is still in use.
        let newest = messages.iter().rfind(|m| m["role"] == "assistant").unwrap();
        assert!(
            !newest["signature"].is_null(),
            "the newest reply's signature is the one that must never go: {newest:#?}"
        );
    }

    /// The budget must be counted in wire bytes, not in raw string lengths.
    ///
    /// The bug this exists to prevent shipped once already, in this very change:
    /// `weight` counted `str::len` while the body is JSON, where every quote and
    /// newline costs an extra byte. On the real transcript that under-counted by
    /// 1.69x -- so a "3 MB" request was 5.1 MB on the wire, which is the size
    /// that was refused to begin with. A budget with no headroom is not a budget.
    ///
    /// Tool output is exactly the worst case: shell logs are mostly newlines and
    /// quoted paths, so the fixture leans on both.
    #[test]
    fn the_budget_is_measured_in_wire_bytes() {
        // A result of the shape a real command produces.
        let noisy = (0..200)
            .map(|i| format!("running \"test {i}\" in \"src/lib.rs\"\n"))
            .collect::<String>();

        let mut tool_call =
            kingdom_core::ToolCall::started("call-1", "bash", json!({ "cmd": "cargo test" }));
        tool_call = tool_call.in_reply("reply-1", None, None);
        tool_call.outcome = Some(kingdom_core::ToolOutcome::done(noisy.clone()));

        let turns = vec![Turn::Tool(tool_call)];
        let blocks = blocks(&turns);
        let estimate = weight(
            &tally(&blocks, false),
            &Shedding {
                images_from_reply: 0,
                opaque_from_reply: 0,
                result_cap: MOST_REPLAYED,
                settled_before_reply: 0,
            },
        );

        // The raw length is what the old code counted, and it is not the cost.
        assert!(
            estimate > noisy.len(),
            "escaping must be counted: raw {} vs estimate {estimate}",
            noisy.len()
        );

        // And the estimate must not be *under* the body it is standing in for.
        // A little under would be tolerable; 1.69x under is what broke it.
        let body = serde_json::to_vec(&json!(messages(
            &brief_with(vec![Turn::Tool({
                let mut c = kingdom_core::ToolCall::started(
                    "call-1",
                    "bash",
                    json!({ "cmd": "cargo test" }),
                );
                c = c.in_reply("reply-1", None, None);
                c.outcome = Some(kingdom_core::ToolOutcome::done(noisy.clone()));
                c
            })]),
            false
        )))
        .unwrap();

        // The body carries the system prompt and JSON scaffolding the estimate
        // deliberately omits, so it is larger -- but the *content* must not be
        // understated. Everything but the prompt is accounted for.
        let scaffolding = body.len() - estimate;
        assert!(
            scaffolding < body.len() / 2,
            "the estimate must account for most of the body, not a third of it: \
             estimate {estimate}, body {}",
            body.len()
        );
    }

    /// A 413 is not a refusal, and the difference is the whole recovery.
    ///
    /// `Refused` is fatal by design -- the model considered the question and
    /// declined, and asking again only spends the user's quota. A 413 is the
    /// gateway never having read the question. Classifying it as the former is
    /// what left a real plan with no way forward but a server restart.
    #[test]
    fn a_request_refused_for_size_is_shrinkable_rather_than_fatal() {
        let too_large = ModelError::TooLarge("Copilot returned 413".into());
        assert!(
            too_large.is_shrinkable(),
            "a 413 must be recoverable by sending less"
        );
        assert!(
            !too_large.is_transient(),
            "resending the identical body would be refused identically"
        );

        // A considered refusal stays fatal: a shorter version of the same
        // question would be declined just as firmly.
        let refused = ModelError::Refused("Copilot returned 400".into());
        assert!(!refused.is_shrinkable());
        assert!(!refused.is_transient());
    }

    /// Shrinking has a floor, and reaching it is a failure rather than a loop.
    ///
    /// Past a point the request is the system prompt, the tool schemas and the
    /// King's own words, none of which may be shed. Halving forever would either
    /// spin or send a request with the conversation filed off; the honest answer
    /// is to stop and say what was too big.
    #[test]
    fn a_budget_stops_shrinking_rather_than_emptying_the_request() {
        let mut budget = Budget::FULL;
        let mut steps = 0;
        while let Some(tighter) = budget.tighter() {
            assert!(tighter.bytes < budget.bytes, "each step must be smaller");
            budget = tighter;
            steps += 1;
            assert!(steps < 100, "shrinking must terminate");
        }
        assert!(
            budget.bytes > 0,
            "the floor must leave room for a real request, not nothing"
        );
    }

    /// Two independent guards, because each fails silently on its own.
    ///
    /// A model with no vision must never be sent an image -- that is a rejected
    /// request, not a degraded one. And a call that produced no picture must
    /// not grow a stray empty `user` turn, which would put words in the user's
    /// mouth for every ordinary `bash` call in the transcript.
    #[test]
    fn nothing_is_shown_to_a_model_that_cannot_see_or_for_a_call_with_no_picture() {
        let blind = messages(&brief_with_tool_call(a_picture()), false);
        assert!(
            !blind.iter().any(|m| m["role"] == "user"),
            "a model without vision must not be sent the image at all: {blind:?}"
        );

        let textual = messages(&brief_with_tool_call(Vec::new()), true);
        assert!(
            !textual.iter().any(|m| m["role"] == "user"),
            "an ordinary tool result must not invent a turn the King never took"
        );
    }

    /// Where a model's declared vision lives in the payload is not settled --
    /// the catalogue is not ours, and this sort of flag has moved between
    /// `capabilities.supports` and the model itself before. All three spellings
    /// are read, and absence means "cannot see".
    ///
    /// Worth pinning because both failure directions are silent: read the wrong
    /// key and every model looks blind, so `read_image` is quietly never
    /// offered and the feature simply does not exist. Guess the other way and
    /// the user's turn dies on a gateway rejection.
    #[test]
    fn vision_is_recognised_wherever_the_catalogue_declares_it() {
        let seeing = |model: serde_json::Value| parse_one(&model).expect("a usable model").can_see;

        let base = |supports: serde_json::Value, extra: serde_json::Value| {
            let mut capabilities = serde_json::json!({
                "type": "chat",
                "limits": {"max_context_window_tokens": 1000},
                "supports": supports,
            });
            if let Some(pairs) = extra.as_object() {
                for (k, v) in pairs {
                    capabilities[k] = v.clone();
                }
            }
            serde_json::json!({ "id": "m", "name": "M", "capabilities": capabilities })
        };

        assert!(seeing(base(
            serde_json::json!({"vision": true}),
            serde_json::json!({})
        )));
        assert!(seeing(base(
            serde_json::json!({}),
            serde_json::json!({"vision": true})
        )));
        assert!(
            !seeing(base(serde_json::json!({}), serde_json::json!({}))),
            "undeclared must mean blind: sending an image to a model that \
             cannot take one fails the whole turn"
        );
    }

    #[test]
    fn a_responses_request_carries_the_whole_conversation() {
        let chat = json!({
            "model": "gpt-6.1-sol",
            "max_tokens": 1000,
            "reasoning_effort": "high",
            "messages": [
                {"role": "system", "content": "Be good."},
                {"role": "user", "content": "Read two files."},
                {"role": "assistant", "content": null, "tool_calls": [
                    {"id": "a", "type": "function", "function": {"name": "read_file", "arguments": "{\"path\":\"x\"}"}},
                    {"id": "b", "type": "function", "function": {"name": "read_file", "arguments": "{}"}}
                ]},
                {"role": "tool", "tool_call_id": "a", "content": "X"},
                {"role": "tool", "tool_call_id": "b", "content": "Y"},
                {"role": "user", "content": [
                    {"type": "text", "text": "Picture:"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,AA"}}
                ]}
            ],
            "tools": [{"type": "function", "function": {"name": "read_file", "description": "d", "parameters": {}}}],
            "tool_choice": "auto",
            "parallel_tool_calls": true
        });
        let body = responses_body(&chat);
        assert_eq!(body["instructions"], "Be good.");
        assert_eq!(body["reasoning"]["effort"], "high");
        assert_eq!(body["max_output_tokens"], 1000);
        assert_eq!(body["tools"][0]["name"], "read_file");
        let kinds: Vec<&str> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["type"].as_str().unwrap())
            .collect();
        assert_eq!(
            kinds,
            [
                "message",
                "function_call",
                "function_call",
                "function_call_output",
                "function_call_output",
                "message"
            ]
        );
        assert_eq!(body["input"][1]["call_id"], "a");
        assert_eq!(body["input"][4]["call_id"], "b");
        assert_eq!(body["input"][5]["content"][1]["type"], "input_image");
    }

    #[test]
    fn a_responses_reply_is_read_like_a_chat_reply() {
        let acted = chat_from_responses(&json!({
            "status": "completed",
            "output": [
                {"type": "reasoning", "summary": [{"type": "summary_text", "text": "Hmm."}]},
                {"type": "message", "content": [{"type": "output_text", "text": "Looking."}]},
                {"type": "function_call", "call_id": "c1", "name": "read_file", "arguments": "{\"path\":\"a\"}"}
            ],
            "usage": {"input_tokens": 10, "output_tokens": 5, "total_tokens": 15}
        }));
        let answer = answer_from(&acted).unwrap();
        assert_eq!(answer.tokens, Some(15));
        match answer.reply {
            Reply::Acts(acts) => {
                assert_eq!(acts.calls[0].id, "c1");
                assert_eq!(acts.calls[0].input["path"], "a");
                assert_eq!(acts.narration.as_deref(), Some("Looking."));
                assert!(acts.reasoning.is_some());
            }
            _ => panic!("expected tool calls"),
        }

        let spoke = chat_from_responses(&json!({
            "status": "completed",
            "output": [{"type": "message", "content": [{"type": "output_text", "text": "Done."}]}]
        }));
        assert!(matches!(
            answer_from(&spoke).unwrap().reply,
            Reply::Spoke(_)
        ));

        let cut = chat_from_responses(&json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"},
            "output": []
        }));
        assert!(matches!(answer_from(&cut), Err(ModelError::Refused(_))));

        let empty = chat_from_responses(&json!({"status": "completed", "output": []}));
        assert!(matches!(answer_from(&empty), Err(ModelError::Empty(_))));
    }

    /// The `/models` shape is not ours and cannot fail at compile time, so the
    /// filters that keep unusable models out of the picker are pinned here.
    /// Each dropped case below costs the user a wasted prompt if it leaks
    /// through: a non-chat model, a Responses-only model, and one whose context
    /// window we would otherwise have to invent.
    #[test]
    fn the_catalogue_lists_only_models_it_can_actually_use() {
        let payload = serde_json::json!({"data": [
            {
                "id": "claude-opus-5.5",
                "name": "Claude Opus 5.5",
                "capabilities": {
                    "type": "chat",
                    "limits": {"max_context_window_tokens": 1000000},
                    "supports": {"reasoning_effort": ["high", "low", "max"]}
                },
                "supported_endpoints": ["/chat/completions"]
            },
            {
                "id": "claude-haiku-4.5",
                "name": "Claude Haiku 4.5",
                "capabilities": {
                    "type": "chat",
                    "limits": {"max_context_window_tokens": 200000},
                    "supports": {"tool_calls": true}
                }
            },
            {
                "id": "text-embedding-3-small",
                "capabilities": {"type": "embeddings", "limits": {"max_inputs": 16}}
            },
            {
                "id": "gpt-5.6-luna",
                "capabilities": {
                    "type": "chat",
                    "limits": {"max_context_window_tokens": 1050000}
                },
                "supported_endpoints": ["/responses"]
            },
            {
                "id": "mystery-model",
                "capabilities": {"type": "chat", "limits": {}}
            },
            {
                "id": "gpt-4",
                "capabilities": {
                    "type": "chat",
                    "limits": {"max_context_window_tokens": 8000}
                }
            }
        ]});

        let options = parse(&payload);
        let ids: Vec<&str> = options.iter().map(|o| o.id.as_str()).collect();
        assert_eq!(
            ids,
            vec![
                "copilot/claude-opus-5.5",
                "copilot/claude-haiku-4.5",
                "copilot/gpt-5.6-luna"
            ],
            "embeddings, window-less and skipped models must not be offered"
        );
        assert_eq!(
            responses_only(&payload),
            ["gpt-5.6-luna".to_string()].into_iter().collect(),
            "a Responses-only model must be remembered as one"
        );

        let opus = &options[0];
        assert_eq!(opus.vendor, "Anthropic");
        assert_eq!(opus.context_window, 1_000_000);
        assert_eq!(
            opus.efforts,
            vec![ModelEffort::Low, ModelEffort::High, ModelEffort::Max],
            "declared efforts are ordered weakest-first, not in the provider's order"
        );

        assert!(
            options[1].efforts.is_empty(),
            "a model that declares no reasoning_effort must offer no effort control"
        );

        // Sending tools to a model that does not take them fails the whole turn
        // with an opaque gateway error; not sending them to one that does
        // merely gets prose. The costs are not symmetric, so an undeclared
        // capability must read as "no".
        assert!(
            !opus.can_act,
            "a model that does not declare tool_calls must not be sent tools"
        );
        assert!(options[1].can_act, "a declared capability must be honoured");
    }

    /// "The model's own default" and "explicitly the lowest level" are two
    /// different requests, and the difference is invisible until a gateway
    /// either thinks harder than asked or refuses with an opaque 400. The wire
    /// body is where that distinction has to survive.
    #[test]
    fn effort_reaches_the_wire_only_when_the_king_chose_one() {
        let native = request_body("claude-opus-5", None, Vec::new(), &[], None);
        assert!(
            native.get("reasoning_effort").is_none(),
            "no chosen effort must send no field, not a fabricated default"
        );

        let chosen = request_body(
            "claude-opus-5",
            Some(ModelEffort::Xhigh),
            Vec::new(),
            &[],
            None,
        );
        assert_eq!(chosen["reasoning_effort"], "xhigh");

        let explicit_none = request_body("gpt-5.4", Some(ModelEffort::None), Vec::new(), &[], None);
        assert_eq!(
            explicit_none["reasoning_effort"], "none",
            "an explicit `none` is a level in its own right, not the absent case"
        );
    }

    /// A Claude reply arrives split across several choices, and all of it counts.
    ///
    /// This is the exact wire shape Copilot returns for `claude-opus-5`, taken
    /// from a live response: `choices[0]` is the narration and carries no
    /// `tool_calls` at all, and each call it asked for is its own further
    /// choice. Reading only the first choice saw "I'll start by exploring the
    /// repository" and nothing else -- a `Reply::Spoke`, which ends the turn and
    /// parks the plan in front of the King having done nothing.
    ///
    /// The failure was invisible: no error, no malformed payload, just a court
    /// that appeared to answer instead of working. Worth a test precisely
    /// because nothing else would catch it coming back.
    #[test]
    fn a_reply_split_across_choices_keeps_all_of_its_calls() {
        let response = serde_json::json!({
            "choices": [
                {
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "content": "I'll start by exploring the repository."
                    }
                },
                {
                    "finish_reason": "tool_calls",
                    "message": {"role": "assistant", "tool_calls": [{
                        "id": "toolu_1", "type": "function",
                        "function": {"name": "bash", "arguments": "{\"cmd\":\"ls\"}"}
                    }]}
                },
                {
                    "finish_reason": "tool_calls",
                    "message": {"role": "assistant", "tool_calls": [{
                        "id": "toolu_2", "type": "function",
                        "function": {"name": "search", "arguments": "{\"pattern\":\"delete\"}"}
                    }]}
                }
            ],
            "usage": {"total_tokens": 625}
        });

        let answer = answer_from(&response).expect("a reply asking for tools is not an error");

        match answer.reply {
            Reply::Acts(acts) => {
                assert_eq!(
                    acts.calls
                        .iter()
                        .map(|c| c.tool.as_str())
                        .collect::<Vec<_>>(),
                    vec!["bash", "search"],
                    "every choice's calls are gathered, in the order the gateway listed them"
                );
                assert_eq!(
                    acts.narration.as_deref(),
                    Some("I'll start by exploring the repository."),
                    "the prose from the first choice rides along rather than ending the turn"
                );
            }
            Reply::Spoke(draft) => panic!(
                "the court asked to run two commands; treating that as counsel ends the \
                 turn having done nothing: {draft:?}"
            ),
        }
    }

    /// A signed thinking block riding on a later choice than the prose must
    /// still come back.
    ///
    /// The same split that scattered the tool calls scatters the reasoning, and
    /// this half is worse: the signature authenticates the thinking block, so
    /// keeping only `choices[0]`'s meant `messages()` replayed an assistant
    /// turn whose signature did not cover its own tool calls. Gateways either
    /// reject that outright or silently drop the reasoning -- and a silently
    /// dropped trace is a model made to think the same thoughts again next
    /// round, at full price, which is exactly what the sibling test
    /// `a_signed_thinking_block_goes_back_under_the_key_it_arrived_under`
    /// exists to prevent on the single-choice path.
    #[test]
    fn a_signature_on_a_later_choice_is_not_lost() {
        let response = serde_json::json!({
            "choices": [
                {
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        "content": "Let me look.",
                        "reasoning_content": "The parser is the likely culprit."
                    }
                },
                {
                    "finish_reason": "tool_calls",
                    "message": {
                        "role": "assistant",
                        // The blob authenticating the block above, on the
                        // choice that carries the call rather than the prose.
                        "signature": "sig-abc",
                        "tool_calls": [{
                            "id": "toolu_1", "type": "function",
                            "function": {"name": "bash", "arguments": "{\"cmd\":\"ls\"}"}
                        }]
                    }
                }
            ]
        });

        let answer = answer_from(&response).expect("a reply asking for a tool is not an error");

        let Reply::Acts(acts) = answer.reply else {
            panic!("the court asked to run a command");
        };
        let reasoning = acts.reasoning.expect("the thinking block must survive");
        assert_eq!(
            reasoning.text.as_deref(),
            Some("The parser is the likely culprit."),
            "the prose half rides on the first choice"
        );
        assert_eq!(
            reasoning.opaque.get("signature"),
            Some(&serde_json::json!("sig-abc")),
            "the blob authenticating it rides on a later one and must be merged in"
        );
    }

    /// A reply whose tool calls could not be read is not an empty reply.
    ///
    /// The silent-drop path, and the reason this bug was undiagnosable. A call
    /// with no id cannot be answered, so it is dropped -- but dropping it
    /// quietly turned "the court asked for two things in a shape we do not
    /// parse" into "the court said nothing", which sends the reader hunting for
    /// a model problem when the problem is ours. The two have entirely
    /// different fixes and must never share a message.
    #[test]
    fn calls_that_could_not_be_read_are_reported_rather_than_called_empty() {
        let response = serde_json::json!({
            "choices": [{
                "finish_reason": "tool_calls",
                "message": {
                    "role": "assistant",
                    "content": "",
                    "tool_calls": [
                        // No id: unanswerable, and previously invisible.
                        {"type": "function", "function": {"name": "bash", "arguments": "{}"}},
                        // No name: nothing to run.
                        {"id": "toolu_2", "type": "function", "function": {"arguments": "{}"}}
                    ]
                }
            }]
        });

        let err = answer_from(&response).expect_err("unreadable calls are an error");
        let said = err.to_string();

        assert!(
            !said.contains("empty reply"),
            "a reply that asked for two tools must not be reported as silence: {said}"
        );
        assert!(
            said.contains("bash with no id") && said.contains("toolu_2 with no name"),
            "the report must name what could not be read, or it cannot be fixed: {said}"
        );
        assert!(
            !err.is_transient(),
            "an envelope Kingdom cannot parse will not parse on the second attempt either"
        );
    }

    /// `content` as an array of parts is prose, not silence.
    ///
    /// `as_str()` on an array yields `None`, which became `""`, which became
    /// "Copilot returned an empty reply" -- a reply with words in it recorded
    /// as a model that said nothing. The catalogue is not ours and has moved
    /// this sort of shape before, which is why `can_see` reads three spellings
    /// and `parse_reasoning` several.
    #[test]
    fn content_sent_as_parts_is_read_as_what_the_model_said() {
        let response = serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {
                    "role": "assistant",
                    "content": [
                        {"type": "text", "text": "The parser is the culprit. "},
                        {"type": "text", "text": "Here is what I would change."}
                    ]
                }
            }]
        });

        let answer = answer_from(&response).expect("a reply with prose in it is not an error");
        let Reply::Spoke(draft) = answer.reply else {
            panic!("the court spoke");
        };
        assert_eq!(
            draft.body, "The parser is the culprit. Here is what I would change.",
            "every part is the one thing the model said, joined in order"
        );
    }

    /// A genuinely empty reply is transient, and a considered refusal is not.
    ///
    /// The distinction the whole retry rests on. An empty reply is the absence
    /// of an answer and the same request usually produces one on the next
    /// attempt; a refusal *is* an answer, and asking again only spends the
    /// user's quota to be told the same thing.
    #[test]
    fn silence_is_worth_asking_again_and_a_refusal_is_not() {
        let empty = answer_from(&serde_json::json!({
            "choices": [{"finish_reason": "stop", "message": {"content": ""}}]
        }))
        .expect_err("an empty reply is an error");
        assert!(
            empty.is_transient(),
            "a plan must not die on the first empty reply: {empty}"
        );

        // The output budget is spent the same way on every attempt, so this one
        // is deliberately *not* worth retrying even though it is also empty.
        let truncated = answer_from(&serde_json::json!({
            "choices": [{"finish_reason": "length", "message": {"content": ""}}]
        }))
        .expect_err("a truncated reply is an error");
        assert!(
            !truncated.is_transient(),
            "retrying spends the same budget on the same silence: {truncated}"
        );
    }

    /// A reply the safety filter blocked is named as that, and is not retried.
    ///
    /// Folded into `Empty` this used to be indistinguishable from a reply that
    /// merely failed to arrive, so a plan retried the identical transcript
    /// against the same classifier three times, then again on every manual
    /// "keep going" -- always for the same result.
    #[test]
    fn a_filtered_reply_is_named_as_that_and_is_not_retried() {
        let err = answer_from(&serde_json::json!({
            "choices": [{"finish_reason": "content_filter", "message": {"role": "assistant"}}]
        }))
        .expect_err("a filtered reply is an error");

        let said = err.to_string();
        assert!(
            said.contains("content_filter"),
            "the reader needs to know this is the safety classifier, not silence: {said}"
        );
        assert!(
            !err.is_transient(),
            "resending the same transcript is filtered identically: {err}"
        );
        assert!(
            said.contains("gave no further detail"),
            "nothing in this reply said why, and that must be admitted rather \
             than shown as an empty parenthetical: {said}"
        );
    }

    /// When the gateway names the categories it flagged, the reader is told
    /// which ones -- not just that "the safety filter blocked this".
    #[test]
    fn a_filtered_reply_names_the_categories_the_gateway_flagged() {
        let err = answer_from(&serde_json::json!({
            "choices": [{
                "finish_reason": "content_filter",
                "message": {"role": "assistant"},
                "content_filter_results": {
                    "violence": {"filtered": true, "severity": "medium"},
                    "hate": {"filtered": false, "severity": "safe"}
                }
            }]
        }))
        .expect_err("a filtered reply is an error");

        let said = err.to_string();
        assert!(
            said.contains("violence (medium)"),
            "the flagged category and its severity are the whole point of asking why: {said}"
        );
        assert!(
            !said.contains("hate ("),
            "a category the gateway did not flag must not be reported as though it was: {said}"
        );
    }

    /// When the gateway hands back a refusal sentence, that is the most
    /// specific "why" available and is shown ahead of anything else.
    #[test]
    fn a_filtered_reply_prefers_the_models_own_refusal_text() {
        let err = answer_from(&serde_json::json!({
            "choices": [{
                "finish_reason": "content_filter",
                "message": {
                    "role": "assistant",
                    "refusal": "I can't help with detecting or evading automation."
                },
                "content_filter_results": {
                    "violence": {"filtered": true, "severity": "medium"}
                }
            }]
        }))
        .expect_err("a filtered reply is an error");

        let said = err.to_string();
        assert!(
            said.contains("I can't help with detecting or evading automation."),
            "the model's own words are more specific than a category name: {said}"
        );
    }

    /// A reply carrying only thinking says so, rather than reporting silence.
    ///
    /// A real thing a reasoning model does at high effort, and the reader who
    /// sees this message knows to look at the effort setting rather than at the
    /// gateway. It is still transient: the next sample usually gets past the
    /// thinking to an answer.
    #[test]
    fn a_reply_that_only_thought_is_named_as_that() {
        let err = answer_from(&serde_json::json!({
            "choices": [{
                "finish_reason": "stop",
                "message": {"content": "", "reasoning_content": "Let me weigh the options."}
            }]
        }))
        .expect_err("thinking with no answer cannot continue the turn");

        let said = err.to_string();
        assert!(
            said.contains("thought but did not answer"),
            "a model that spent the round thinking is a different diagnosis: {said}"
        );
        assert!(err.is_transient());
    }

    /// The aside goes on the wire and is never attributed to a participant.
    ///
    /// It is how the King's own retry differs from the request that came back
    /// empty. `system` rather than `user` is the load-bearing half: a synthetic
    /// user message is the hazard `Turn`'s doc argues against, and the model
    /// would answer it as though he had spoken.
    #[test]
    fn an_aside_is_sent_as_kingdom_speaking_not_as_the_king() {
        let mut brief = brief_with(vec![Turn::Message(kingdom_core::Message::new(
            Speaker::User,
            "Keep going",
        ))]);
        brief.aside = Some("Your previous reply arrived with no content.".to_string());

        let messages = messages(&brief, false);
        let last = messages.last().expect("the aside is sent last");

        assert_eq!(
            last["role"], "system",
            "the King did not say this: {last:#?}"
        );
        assert_eq!(
            last["content"],
            "Your previous reply arrived with no content."
        );
        assert_eq!(
            messages.iter().filter(|m| m["role"] == "user").count(),
            1,
            "the aside must not add a turn the user never took"
        );
    }

    /// A later choice reporting `length` must not be masked by an earlier one
    /// that finished cleanly.
    ///
    /// The model was cut off mid-thought. Reporting `tool_calls` because
    /// `choices[0]` said so hands the user a truncation dressed as a clean
    /// ending -- the same misdiagnosis the empty-reply branch exists to avoid.
    #[test]
    fn a_truncated_later_choice_is_not_masked_by_an_earlier_clean_one() {
        let response = serde_json::json!({
            "choices": [
                {
                    "finish_reason": "stop",
                    "message": {"role": "assistant", "content": ""}
                },
                {
                    "finish_reason": "length",
                    "message": {"role": "assistant", "content": ""}
                }
            ]
        });

        let err = answer_from(&response).expect_err("an empty reply is an error");
        let said = err.to_string();
        assert!(
            said.contains("output budget"),
            "a turn cut off by the output cap must be reported as that rather than as \
             an empty reply of unknown cause -- they have different fixes: {said}"
        );
    }

    /// A gateway reply with `"choices": []` is not a model that chose to say
    /// nothing: no choice was delivered at all (WO-62, haiku 4.5 subagents).
    /// It must be named for what it is, not folded into "empty reply".
    #[test]
    fn a_reply_with_no_choices_is_reported_as_such() {
        let response = serde_json::json!({
            "choices": [],
            "usage": {"completion_tokens": 2, "prompt_tokens": 9355, "total_tokens": 9357},
            "model": "claude-haiku-4.5"
        });
        let err = answer_from(&response).expect_err("no choices is an error");
        let said = err.to_string();
        assert!(
            said.contains("no choices") && !said.contains("empty reply"),
            "a reply carrying no choices must say so: {said}"
        );
        assert!(err.is_transient());
    }

    /// The `usage` block is the only honest source of how full the window is,
    /// and like the rest of the `/chat/completions` shape it is not ours and
    /// cannot fail at compile time.
    ///
    /// The absent case is the one that matters. `None` means "no bar"; a `0`
    /// would be drawn as an empty window, which is a *claim* about a
    /// conversation that may in fact be nearly full -- the exact misreading the
    /// bar exists to prevent.
    #[test]
    fn how_full_the_window_is_comes_from_the_reply_or_not_at_all() {
        let with_total = serde_json::json!({
            "usage": {"prompt_tokens": 900, "completion_tokens": 100, "total_tokens": 1000}
        });
        assert_eq!(
            tokens_used(&with_total),
            Some(1000),
            "the total is what the next turn will resend, so it is what fills the window"
        );

        let prompt_only = serde_json::json!({"usage": {"prompt_tokens": 900}});
        assert_eq!(tokens_used(&prompt_only), Some(900));
        assert_eq!(
            usage_of(&serde_json::json!({"usage": {"prompt_tokens": 9, "completion_tokens": 2}})),
            Some((9, 2))
        );
        assert_eq!(
            usage_of(&serde_json::json!({"usage": {"input_tokens": 10, "output_tokens": 5}})),
            Some((10, 5))
        );

        assert_eq!(
            tokens_used(&serde_json::json!({"choices": []})),
            None,
            "a reply that says nothing about usage must yield no reading, not zero"
        );
    }

    /// The plan records a namespaced id, but the gateway must receive a bare
    /// name. Storing one and deriving the other is what stops them drifting --
    /// sending `copilot/claude-opus-5` as the model name earns a 404.
    #[test]
    fn the_recorded_id_is_namespaced_and_the_wire_name_is_not() {
        let model = CopilotModel::new(
            "t".into(),
            "copilot/claude-opus-5",
            None,
            true,
            true,
            0,
            None,
        );
        assert_eq!(model.id(), "copilot/claude-opus-5");
        assert_eq!(model.api_name(), "claude-opus-5");
    }

    /// A model that reasons natively is not offered `think`: Claude 5.5 stops
    /// with a `reasoning_extraction` refusal when it is. One that does not
    /// still gets it.
    #[test]
    fn think_is_offered_only_to_a_model_that_does_not_reason_natively() {
        let offered = |reasons: bool| {
            let model = CopilotModel::new("t".into(), "copilot/m", None, true, true, 0, None)
                .reasoning(reasons);
            crate::llm::ToolSpec::for_model(&model, crate::tools::Permissions::Full)
                .into_iter()
                .map(|t| t.name)
                .collect::<Vec<_>>()
        };

        let reasoning = offered(true);
        assert!(
            !reasoning.iter().any(|t| t == "think"),
            "a model that reasons natively must not be offered think: {reasoning:?}"
        );
        assert!(
            reasoning.iter().any(|t| t == "bash"),
            "only think is withheld"
        );
        assert!(offered(false).iter().any(|t| t == "think"));
    }
}
