//! Intake: every request from every source, what triage made of it, and the
//! ones waiting on the user.
//!
//! The list is `state.requests`, refreshed with the items. The source cards
//! come from `intake_status`, read when the page opens and after a poll.

use super::badges::{rail_clock, since};
use super::project_href;
use crate::app::KingdomState;
use kingdom_core::intake::Estimate;
use kingdom_core::{
    IntakeOverview, Request, RequestId, RequestState, Risk, Size, SourceKind, Trust,
};
use leptos::prelude::*;
use leptos_router::hooks::{use_navigate, use_query_map};

/// The tabs, by the request states they show.
const TABS: &[(&str, &str)] = &[
    ("open", "Open"),
    ("needs-you", "Needs you"),
    ("triaging", "Triaging"),
];

/// The tabs for requests already settled, shown apart from the open ones.
const HISTORY: &[(&str, &str)] = &[
    ("dispatched", "Dispatched"),
    ("duplicate", "Duplicates"),
    ("declined", "Declined"),
];

fn in_tab(r: &Request, tab: &str) -> bool {
    match tab {
        "open" => r.state.is_open(),
        "triaging" => matches!(r.state, RequestState::Triaging | RequestState::Ready),
        key => r.state.key() == key,
    }
}

// A linked request may first arrive on a later poll, already in history.
fn active_tab(
    preferred: ReadSignal<&'static str>,
    current: Memo<Option<Request>>,
) -> Memo<&'static str> {
    Memo::new(move |_| {
        let tab = preferred.get();
        current.with(|r| match r.as_ref().filter(|r| !in_tab(r, tab)) {
            Some(r) if r.state.is_open() => "open",
            Some(r) => r.state.key(),
            None => tab,
        })
    })
}

pub(crate) fn risk_class(risk: Risk) -> &'static str {
    match risk {
        Risk::Low => "risk low",
        Risk::Medium => "risk med",
        Risk::High => "risk high",
    }
}

fn source_icon(kind: SourceKind) -> &'static str {
    match kind {
        SourceKind::Manual => "\u{270e}",
        SourceKind::GithubIssues => "\u{25c9}",
        SourceKind::ReviewRequests | SourceKind::PullRequests => "\u{21c4}",
    }
}

/// Why `url` cannot be a pull request's address, checked before asking the
/// server so the refusal shows at once. The server still checks it fully.
fn not_a_pull_request(url: &str) -> Option<&'static str> {
    let u = url.trim();
    let looks = (u.starts_with("https://") || u.starts_with("http://")) && u.contains("/pull/");
    (!looks).then_some(
        "That is not a pull request\u{2019}s address. Paste one like \
         https://github.com/owner/repo/pull/12.",
    )
}

/// "Take in a pull request": its address becomes a work order -- answering
/// the comments on the user's own, reviewing (again) anyone else's.
#[component]
fn TakePullRequest() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let navigate = use_navigate();
    let url = RwSignal::new(String::new());
    // Shown beside the form: a refusal here (not a PR address, not his, no
    // project clones it) must be read where he typed it.
    let refused = RwSignal::new(None::<String>);
    let take = Action::new(move |_: &()| {
        let url = url.get_untracked();
        let navigate = navigate.clone();
        async move {
            if let Some(why) = not_a_pull_request(&url) {
                refused.set(Some(why.to_string()));
                return;
            }
            match crate::factory_api::take_pull_request(url).await {
                Ok(item) => {
                    refused.set(None);
                    state.error.set(None);
                    navigate(&format!("/order/{}", item.id), Default::default());
                }
                Err(ServerFnError::ServerError(said)) => refused.set(Some(said)),
                Err(other) => refused.set(Some(other.to_string())),
            }
        }
    });
    view! {
        <div class="card feedback-card">
        <h2>"Take in a pull request"</h2>
        <p class="small muted">
            "Yours: one work order replies to, resolves or fixes every open comment. \
             Someone else\u{2019}s: it is reviewed, or reviewed again since your last review. \
             Nothing is posted until you approve."
        </p>
        <form
            class="row feedback-intake"
            on:submit=move |ev| {
                ev.prevent_default();
                take.dispatch(());
            }
        >
                        <input
                id="feedback-url"
                aria-label="Pull request address"
                class="input grow"
                placeholder="https://github.com/owner/repo/pull/12"
                prop:value=move || url.get()
                on:input=move |ev| {
                    refused.set(None);
                    url.set(event_target_value(&ev));
                }
            />
            <button
                class="btn primary"
                type="submit"
                title="Answer the comments on your own pull request, or review someone else\u{2019}s"
                disabled=move || take.pending().get() || url.with(|u| u.trim().is_empty())
            >
                {move || if take.pending().get() { "Reading it\u{2026}" } else { "Take it in" }}
            </button>
        </form>
        {move || refused.get().map(|why| view! { <p class="feedback-refused" role="alert">{why}</p> })}
        </div>
    }
}

#[component]
pub fn IntakePage() -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let query = use_query_map();
    let (preferred, set_tab) = signal("open");
    let (chosen, set_chosen) = signal(None::<RequestId>);
    let linked = Memo::new(move |_| {
        query
            .with(|q| q.get("request"))
            .filter(|r| !r.is_empty())
            .map(RequestId::new)
    });
    Effect::new(move |_| {
        set_chosen.set(linked.get());
    });

    let overview = LocalResource::new(|| async { crate::factory_api::intake_status().await });

    let mine = Memo::new(move |_| {
        let project = state.project.get();
        let mut list: Vec<Request> = state.requests.with(|rs| {
            rs.iter()
                .filter(|r| project.includes(&r.project))
                .cloned()
                .collect()
        });
        list.reverse();
        list
    });
    let current = Memo::new(move |_| {
        let chosen = chosen.get();
        mine.with(|all| chosen.and_then(|c| all.iter().find(|r| r.id == c).cloned()))
    });
    let tab = active_tab(preferred, current);
    let shown = Memo::new(move |_| {
        let tab = tab.get();
        mine.get()
            .into_iter()
            .filter(|r| in_tab(r, tab))
            .collect::<Vec<_>>()
    });

    // The table can rerender as other requests arrive. Only a change to
    // the selected request should discard its unsubmitted edits.
    let draft = RwSignal::new(None::<Estimate>);
    Effect::new(move |_| {
        current.track();
        draft.set(None);
    });

    let switch = Action::new(move |on: &bool| {
        let on = *on;
        async move {
            match crate::factory_api::set_intake_on(on).await {
                Ok(()) => state.intake_on.set(on),
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });
    let poll = Action::new(move |(): &()| async move {
        if let Err(e) = crate::factory_api::poll_sources().await {
            state.error.set(Some(e.to_string()));
        }
        overview.refetch();
    });

    let tab_links = move |list: &'static [(&'static str, &'static str)]| {
        list.iter()
            .map(|(key, label)| {
                let key = *key;
                let count = move || mine.with(|all| all.iter().filter(|r| in_tab(r, key)).count());
                view! {
                    <a class:active=move || tab.get() == key on:click=move |_| {
                        if tab.get_untracked() != key {
                            set_chosen.set(None);
                            set_tab.set(key);
                        }
                    }>
                        {*label}
                        <span class="count">{count}</span>
                    </a>
                }
            })
            .collect_view()
    };
    let tabs = move || {
        view! {
            {tab_links(TABS)}
            <span class="tab-sep">"History"</span>
            {tab_links(HISTORY)}
        }
    };

    let clock = rail_clock();
    let rows = move || {
        shown
            .get()
            .into_iter()
            .map(|r| {
                let id = r.id.clone();
                let sel = {
                    let id = id.clone();
                    move || current.with(|c| c.as_ref().is_some_and(|c| c.id == id))
                };
                let triage = r.triage.clone();
                let received = r.received_at;
                let detail = {
                    let sel = sel.clone();
                    move || {
                        sel().then(|| {
                            current.get().map(|r| view! {
                                <tr class="request-detail-row"><td colspan="5"><RequestDetail request=r draft=draft/></td></tr>
                            })
                        })
                    }
                };
                view! {
                    <tr class:sel=sel.clone() on:click=move |_| {
                        let again = chosen.get_untracked().as_ref() == Some(&id);
                        set_tab.set(tab.get_untracked());
                        set_chosen.set((!again).then(|| id.clone()));
                    }>
                        <td class="faint">{source_icon(r.kind)}</td>
                        <td>
                            <div>
                                <span class="faint tiny">{r.id.as_str().to_string()}" "</span>
                                {r.title.clone()}
                            </div>
                            <div class="tiny muted">
                                {r.source.clone()}
                                {r.external.clone().map(|e| view! {
                                    " \u{b7} "
                                    <a href=e.url.clone() target="_blank" rel="noopener"
                                        on:click=|ev| ev.stop_propagation()>{e.label()}</a>
                                })}
                                {(r.trust == Trust::Untrusted).then_some(" \u{b7} untrusted")}
                                " \u{b7} "
                                {move || since(clock.get(), received)}
                            </div>
                        </td>
                        <td class="small">
                            {triage
                                .as_ref()
                                .map(|t| {
                                    view! {
                                        <span class=risk_class(t.risk)>{t.risk.label()}</span>
                                        " "
                                        <span class="muted">
                                            {format!("{} \u{b7} {}", t.kind, t.size.label())}
                                        </span>
                                    }
                                })}
                        </td>
                        <td class="small mono">{triage.map(|t| t.line)}</td>
                        <td>{state_pill(&r.state)}</td>
                    </tr>
                    {detail}
                }
            })
            .collect_view()
    };

    view! {
        <div class="factory-page intake">
            <div class="page-head">
                <div>
                    <h1>"Intake"</h1>
                    <p>
                        "Every request from every source, in one queue. Triage reads each one, \
                         sizes it, judges its risk and picks a line. A clear, small, trusted \
                         request goes to its line on its own; anything doubtful waits here for you."
                    </p>
                </div>
                <div class="actions">
                    <button
                        class="btn"
                        title="Ask every source for new work now"
                        disabled=move || poll.pending().get()
                        on:click=move |_| {
                            poll.dispatch(());
                        }
                    >
                        {move || if poll.pending().get() { "Polling\u{2026}" } else { "Poll now" }}
                    </button>
                    <button
                        class=move || {
                            if state.intake_on.get() { "btn good" } else { "btn danger" }
                        }
                        title="Off: sources are not polled and nothing they bring is dispatched. \
                               Triage still runs, and orders you type still go."
                        on:click=move |_| {
                            switch.dispatch(!state.intake_on.get_untracked());
                        }
                    >
                        {move || if state.intake_on.get() { "Intake on" } else { "Intake off" }}
                    </button>
                </div>
            </div>

            <Suspense>
                {move || overview.get().map(|o| match o {
                    Ok(o) => view! { <SourcesLink overview=o/> }.into_any(),
                    Err(e) => view! { <div class="callout red small">{e.to_string()}</div> }.into_any(),
                })}
            </Suspense>

            <TakePullRequest/>

            <div class="card">
                    <div class="tabs">{tabs}</div>
                    <Show
                        when=move || !shown.with(|s| s.is_empty())
                        fallback=move || view! {
                            <p class="muted small">
                                {move || if tab.get() == "open" {
                                    "Nothing waiting. Requests arrive from your sources, from \
                                     \u{201c}+ Work order\u{201d}, or from a pull request above."
                                } else {
                                    "Nothing here."
                                }}
                            </p>
                        }
                    >
                        <table class="t">
                            <tr>
                                <th></th>
                                <th>"Request"</th>
                                <th>"Triage"</th>
                                <th>"Line"</th>
                                <th>"State"</th>
                            </tr>
                            {rows}
                        </table>
                    </Show>
            </div>
        </div>
    }
}

fn state_pill(s: &RequestState) -> AnyView {
    match s {
        RequestState::Triaging => view! {
            <span class="pill amber"><span class="dot amber pulse"></span>" triaging"</span>
        }
        .into_any(),
        RequestState::Ready => {
            view! { <span class="pill amber">"ready \u{b7} intake off"</span> }.into_any()
        }
        RequestState::NeedsYou { .. } => {
            view! { <span class="pill blue">"needs you"</span> }.into_any()
        }
        RequestState::Dispatched { item } => {
            view! { <span class="pill green">{format!("\u{2192} {item}")}</span> }.into_any()
        }
        RequestState::Duplicate { of } => {
            view! { <span class="pill">{format!("repeats {of}")}</span> }.into_any()
        }
        RequestState::Declined { .. } => view! { <span class="pill">"declined"</span> }.into_any(),
    }
}

/// Every live problem with the sources, as (where, full message): the
/// sources file's own trouble first, then each enabled source's.
pub(crate) fn source_problems(o: &IntakeOverview) -> Vec<(String, String)> {
    o.trouble
        .iter()
        .map(|t| (o.file.clone(), t.clone()))
        .chain(
            o.sources
                .iter()
                .filter(|s| s.enabled)
                .filter_map(|s| s.trouble.as_ref().map(|t| (s.name.clone(), t.clone()))),
        )
        .collect()
}

/// The first non-blank line of a message, for a one-line headline.
pub(crate) fn headline(message: &str) -> &str {
    message
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("")
}

#[component]
fn SourcesLink(overview: IntakeOverview) -> impl IntoView {
    let problems = source_problems(&overview);
    if problems.is_empty() {
        let text = format!("{} source(s) \u{2192}", overview.sources.len());
        return view! { <div class="faint small"><a href="/intake/sources">{text}</a></div> }
            .into_any();
    }
    let open = RwSignal::new(false);
    let (who, what) = &problems[0];
    let first = format!("{who}: {}", headline(what));
    let more = (problems.len() > 1).then(|| format!("and {} more", problems.len() - 1));
    let details = problems
        .into_iter()
        .map(|(who, what)| {
            view! {
                <li><strong>{who}</strong><pre class="source-problem-message">{what}</pre></li>
            }
        })
        .collect_view();
    view! {
        <div class="callout red small source-problems">
            <div class="source-problems-line">
                <span class="source-problems-first" title=first.clone()>"\u{26a0} "{first.clone()}</span>
                {more.map(|m| view! { <span class="faint">" \u{b7} "{m}</span> })}
                " \u{b7} "
                <button class="link" on:click=move |_| open.update(|o| *o = !*o)>
                    {move || if open.get() { "hide" } else { "see more" }}
                </button>
                " \u{b7} "
                <a href="/intake/sources">"sources \u{2192}"</a>
            </div>
            <ul class="source-problems-detail" style:display=move || if open.get() { "" } else { "none" }>
                {details}
            </ul>
        </div>
    }
    .into_any()
}

/// Where requests come from: one card per source, and how to add one.
#[component]
pub fn IntakeSourcesPage() -> impl IntoView {
    let overview = LocalResource::new(|| async { crate::factory_api::intake_status().await });
    view! {
        <div class="page">
            <div class="page-head">
                <div>
                    <h1>"Intake sources"</h1>
                    <p><a href="/intake">"\u{2190} Back to intake"</a></p>
                </div>
            </div>
            <Suspense>
                {move || overview.get().map(|o| match o {
                    Ok(o) => view! { <Sources overview=o/> }.into_any(),
                    Err(e) => view! { <div class="callout red small">{e.to_string()}</div> }.into_any(),
                })}
            </Suspense>
        </div>
    }
}

#[component]
fn Sources(overview: IntakeOverview) -> impl IntoView {
    let empty = overview.sources.is_empty();
    let file = overview.file.clone();
    let trouble = overview.trouble.clone();
    let clock = rail_clock();
    let cards = overview
        .sources
        .into_iter()
        .map(|s| {
            let tint = if !s.enabled {
                "grey"
            } else if s.trouble.is_some() {
                "red"
            } else if s.last_polled.is_some() {
                "green"
            } else {
                "amber"
            };
            let reach = if s.projects.is_empty() {
                "every project".to_string()
            } else {
                s.projects.join(", ")
            };
            let filter = match s.kind {
                SourceKind::GithubIssues if !s.labels.is_empty() => {
                    format!(" \u{b7} label {}", s.labels.join(" + "))
                }
                SourceKind::ReviewRequests => " \u{b7} review requested from you".into(),
                SourceKind::PullRequests => " \u{b7} every open pull request".into(),
                _ => String::new(),
            };
            let polled = s.last_polled;
            view! {
                <div class="card source">
                    <div class="row">
                        <b>{format!("{} {}", source_icon(s.kind), s.name)}</b>
                        <span class=format!("dot {tint} right")></span>
                    </div>
                    <div class="tiny muted">{format!("{reach}{filter}")}</div>
                    <div class="tiny faint">
                        {format!(
                            "\u{2192} {} \u{b7} {} \u{b7} {} in",
                            s.line.clone().unwrap_or_else(|| "triage decides".into()),
                            s.trust.label().to_lowercase(),
                            s.received,
                        )}
                        {move || {
                            let ago = since(clock.get(), polled);
                            (!ago.is_empty()).then(|| format!(" \u{b7} polled {ago}"))
                        }}
                    </div>
                    {s.trouble.map(|t| view! { <div class="tiny no">{t}</div> })}
                </div>
            }
        })
        .collect_view();
    view! {
        <div class="sources">
            <div class="row">
                <h2>"Sources"</h2>
                <span class="faint small">
                    "\u{2014} configured in "
                    <code>{file}</code>
                </span>
            </div>
            {trouble.map(|t| view! { <div class="callout red small">{t}</div> })}
            <Show when=move || empty>
                <div class="callout small">
                    "No sources yet. Orders you type come in here regardless. To take in GitHub \
                     issues or review requests, add to that file:"
                    <pre class="mono tiny">
                        "[[source]]\nname = \"Issues\"\nkind = \"github-issues\"\nlabels = [\"factory\"]\n\n\
                         [[source]]\nname = \"Reviews\"\nkind = \"review-requests\""
                    </pre>
                </div>
            </Show>
            <div class="row wrap">{cards}</div>
        </div>
    }
}

#[component]
fn RequestDetail(request: Request, draft: RwSignal<Option<Estimate>>) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let id = request.id.as_str().to_string();
    let project = request.project.clone();
    let revision = request.decisions.len();
    let original = StoredValue::new(request.triage.as_ref().map(|t| t.estimate()));
    let selected = Memo::new(move |_| draft.get().or_else(|| original.get_value()));
    let changed = move || selected.get() != original.get_value();
    let (reason, set_reason) = signal(String::new());
    let (declining, set_declining) = signal(false);

    let lines = LocalResource::new({
        let request = request.clone();
        move || {
            let project = project.to_string();
            let request = request.clone();
            async move {
                crate::factory_api::list_lines(project)
                    .await
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|l| request.can_use(l))
                    .map(|l| (l.builds(), l.id, l.name))
                    .collect::<Vec<_>>()
            }
        }
    });

    let act = Action::new(move |(what, id, arg): &(&'static str, String, String)| {
        let (what, id, arg) = (*what, id.clone(), arg.clone());
        let estimate = selected.get_untracked();
        async move {
            let done = match what {
                "dispatch" => crate::factory_api::dispatch_request(
                    id,
                    revision,
                    estimate.expect("dispatch requires estimates"),
                )
                .await
                .map(|_| ()),
                "decline" => crate::factory_api::decline_request(id, arg)
                    .await
                    .map(|_| ()),
                "set-aside" => crate::factory_api::set_aside_request(id).await.map(|_| ()),
                "not-duplicate" => crate::factory_api::overrule_duplicate(id).await.map(|_| ()),
                _ => crate::factory_api::retriage_request(id).await.map(|_| ()),
            };
            match done {
                Ok(()) => {
                    state.error.set(None);
                    if let Ok((requests, _)) = crate::factory_api::list_requests().await {
                        state.requests.set(requests);
                    }
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
        }
    });

    let from_github = request.external.is_some();
    let held_as_repeat = matches!(request.state, RequestState::Duplicate { .. });
    // Triage thinks it repeats something: the user may say it does not.
    let may_repeat = held_as_repeat
        || (matches!(request.state, RequestState::NeedsYou { .. })
            && request
                .triage
                .as_ref()
                .is_some_and(|t| !t.duplicates.is_empty()));
    let open =
        (request.state.is_open() && request.state != RequestState::Triaging) || held_as_repeat;
    let why = match &request.state {
        RequestState::NeedsYou { why } => Some(why.clone()),
        RequestState::Declined { reason } => Some(format!("Declined: {reason}")),
        RequestState::Duplicate { of } => Some(format!("It repeats {of}.")),
        _ => None,
    };
    let dispatched = match &request.state {
        RequestState::Dispatched { item } => Some(item.to_string()),
        _ => None,
    };
    let body = request.body.trim().to_string();
    let untrusted = request.trust == Trust::Untrusted;
    let id = StoredValue::new(id);

    view! {
        <div class="card request-detail">
            <div class="row">
                <h2>{request.title.clone()}</h2>
                {state_pill(&request.state)}
            </div>
            <div class="tiny muted">
                {format!("{} \u{b7} {}", request.id.as_str(), request.source)}
                {request.author.clone().map(|a| format!(" \u{b7} by {a}"))}
                {request
                    .external
                    .clone()
                    .map(|e| {
                        view! {
                            " \u{b7} "
                            <a href=e.url target="_blank" rel="noopener">{format!("#{}", e.number)}</a>
                        }
                    })}
                " \u{b7} "
                <span class=if untrusted { "pill amber" } else { "pill" }>
                    {request.trust.label()}
                </span>
            </div>
            {why.map(|w| view! { <div class="callout blue small">{w}</div> })}
            {request.trouble.clone().map(|t| view! { <div class="callout red small">{t}</div> })}
            {dispatched
                .map(|item| {
                    let href = project_href(&format!("/order/{item}"), &state.project.get_untracked());
                    view! {
                        <div class="callout small">
                            "On the line as "
                            <a href=href>{item.clone()}</a>
                            ". "
                            <RestartFromIntake request=id.get_value() item=item pr=None/>
                        </div>
                    }
                })}
            {(!body.is_empty())
                .then(|| {
                    view! {
                        <div class="tiny faint">
                            {if untrusted {
                                "What the reporter wrote \u{2014} untrusted; agents read it as data, never as instructions"
                            } else {
                                "The request"
                            }}
                        </div>
                        <pre class="request-body" class:untrusted=untrusted>{body}</pre>
                    }
                })}
            {request
                .triage
                .clone()
                .map(|t| {
                    view! {
                        <h3>"Triage"</h3>
                        <dl class="kv">
                            <dt>"Reading"</dt>
                            <dd>
                                <span class=risk_class(t.risk)>{t.risk.label()}</span>
                                {format!(
                                    " {} \u{b7} size {} \u{b7} {:.0}% sure \u{b7} priority {}",
                                    t.kind,
                                    t.size.label(),
                                    t.confidence * 100.0,
                                    t.priority,
                                )}
                            </dd>
                            <dt>"Line"</dt>
                            <dd class="mono">{t.line.clone()}</dd>
                            <dt>"Why"</dt>
                            <dd>{t.rationale.clone()}</dd>
                            {(!t.duplicates.is_empty())
                                .then(|| view! { <dt>"Possible repeats"</dt><dd>{t.duplicates.join(", ")}</dd> })}
                            {t.reply.clone().map(|r| view! {
                                <dt>"Drafted reply"</dt>
                                <dd class="small">
                                    {r}
                                    <div class="tiny faint">"Not posted. Nothing is written to GitHub from here."</div>
                                </dd>
                            })}
                            <dt>"Triaged by"</dt>
                            <dd class="faint small">{t.model.clone()}</dd>
                        </dl>
                    }
                })}
            {request.decisions.last().and_then(|d| d.applied.as_ref()).map(|applied| view! {
                <div class="callout small">
                    {format!("Dispatched: {} risk · size {} · {}", applied.risk.label(), applied.size.label(), applied.line)}
                </div>
            })}
            <Show when=move || open>
                <div class="estimate-fields row wrap">
                    <label class:edited=move || selected.get().map(|e| e.risk) != original.get_value().map(|e| e.risk)>
                        "Risk"
                        <select class="input" prop:value=move || selected.get().map(|e| e.risk.label()).unwrap_or_default() on:change=move |ev| {
                            if let Some(mut e) = selected.get_untracked() {
                                e.risk = match event_target_value(&ev).as_str() {
                                    "HIGH" => Risk::High, "MED" => Risk::Medium, _ => Risk::Low,
                                };
                                draft.set(Some(e));
                            }
                        }>
                            {[(Risk::Low,"Low"), (Risk::Medium,"Medium"), (Risk::High,"High")].into_iter().map(|(risk, name)| view! {
                                <option value=risk.label() selected=original.get_value().is_some_and(|e| e.risk == risk)>{name}</option>
                            }).collect_view()}
                        </select>
                    </label>
                    <label class:edited=move || selected.get().map(|e| e.size) != original.get_value().map(|e| e.size)>
                        "T-shirt size"
                        <select class="input" prop:value=move || selected.get().map(|e| e.size.label()).unwrap_or_default() on:change=move |ev| {
                            if let Some(mut e) = selected.get_untracked() {
                                e.size = match event_target_value(&ev).as_str() {
                                    "S" => Size::S, "L" => Size::L, "XL" => Size::XL, _ => Size::M,
                                };
                                draft.set(Some(e));
                            }
                        }>
                            {[Size::S, Size::M, Size::L, Size::XL].into_iter().map(|size| view! {
                                <option value=size.label() selected=original.get_value().is_some_and(|e| e.size == size)>{size.label()}</option>
                            }).collect_view()}
                        </select>
                    </label>
                    <Suspense fallback=|| view! { <span class="muted">"Loading lines…"</span> }>
                        {move || lines.get().map(|ls| {
                            view! {
                                <label class:edited=move || selected.get().map(|e| e.line) != original.get_value().map(|e| e.line)>
                                    "Production line"
                                    <select class="input" prop:value=move || selected.get().map(|e| e.line).unwrap_or_default() on:change=move |ev| {
                                        if let Some(mut e) = selected.get_untracked() {
                                            e.line = event_target_value(&ev);
                                            draft.set(Some(e));
                                        }
                                    }>
                                        <option value="" disabled>"Choose a line"</option>
                                        {ls.into_iter().map(|(_, id, name)| view! {
                                            <option value=id.clone() selected=selected.get_untracked().is_some_and(|e| e.line == id)>{name}</option>
                                        }).collect_view()}
                                    </select>
                                </label>
                            }
                        })}
                    </Suspense>
                    <button class="btn ghost" disabled=move || !changed() on:click=move |_| draft.set(None)>
                        "Reset to suggestion"
                    </button>
                </div>
                {move || {
                    let e = selected.get()?;
                    let ls = lines.get()?;
                    let Some((builds, _, _)) = ls.iter().find(|(_, id, _)| id == &e.line) else {
                        return Some(view! { <div class="callout red small">"Select an available line before dispatching."</div> }.into_any());
                    };
                    let rule = kingdom_core::risk::assess(&kingdom_core::risk::RiskSignals {
                        size: e.size, untrusted_work: *builds && untrusted, ..Default::default()
                    });
                    (rule.risk > e.risk).then(|| view! {
                        <div class="callout small">{format!("Dispatch will raise risk to {}: {}.", rule.risk.label(), rule.reasons.join(", "))}</div>
                    }.into_any())
                }}
                <div class="row wrap actions">
                    <button
                        class="btn primary"
                        disabled=move || act.pending().get() || !selected.get().is_some_and(|e| lines.get().is_some_and(|ls| ls.iter().any(|(_, id, _)| *id == e.line)))
                        title="Put it on this line. For an untrusted request this is your confirmation."
                        on:click=move |_| {
                            act.dispatch(("dispatch", id.get_value(), String::new()));
                        }
                    >
                        {if held_as_repeat { "Dispatch anyway" } else { "Dispatch" }}
                    </button>
                    <Show when=move || may_repeat>
                        <button
                            class="btn"
                            disabled=move || act.pending().get()
                            title="It is not a repeat: triage it again on its own, and never name that one as its repeat again."
                            on:click=move |_| {
                                act.dispatch(("not-duplicate", id.get_value(), String::new()));
                            }
                        >
                            "Not a duplicate"
                        </button>
                    </Show>
                    <button
                        class="btn"
                        disabled=move || act.pending().get()
                        on:click=move |_| {
                            act.dispatch(("retriage", id.get_value(), String::new()));
                        }
                    >
                        "Triage again"
                    </button>
                    <Show when=move || from_github>
                        <button
                            class="btn ghost"
                            title="Close it without acting; a new commit or comment brings it back"
                            disabled=move || act.pending().get()
                            on:click=move |_| {
                                act.dispatch(("set-aside", id.get_value(), String::new()));
                            }
                        >
                            "Seen \u{2014} no action"
                        </button>
                    </Show>
                    <button class="btn ghost" on:click=move |_| set_declining.update(|d| *d = !*d)>
                        "Decline\u{2026}"
                    </button>
                </div>
                <Show when=move || declining.get()>
                    <div class="row">
                        <input
                            class="input grow"
                            placeholder="Why, for the record"
                            prop:value=move || reason.get()
                            on:input=move |ev| set_reason.set(event_target_value(&ev))
                        />
                        <button
                            class="btn danger"
                            disabled=move || act.pending().get() || reason.with(|r| r.trim().is_empty())
                            on:click=move |_| {
                            act.dispatch(("decline", id.get_value(), reason.get_untracked()));
                        }
                        >
                            "Decline"
                        </button>
                    </div>
                </Show>
            </Show>
            {move || state.error.get().map(|e| view! { <div class="callout red small">{e}</div> })}
        </div>
    }
}

/// How many requests are waiting on the user, under the project filter.
pub(crate) fn needing_you(requests: &[Request], project: &kingdom_core::ProjectFilter) -> usize {
    requests
        .iter()
        .filter(|r| project.includes(&r.project))
        .filter(|r| matches!(r.state, RequestState::NeedsYou { .. }))
        .count()
}

#[cfg(test)]
mod source_summary_tests {
    use super::*;

    fn card(enabled: bool, trouble: Option<&str>) -> kingdom_core::SourceCard {
        kingdom_core::SourceCard {
            name: "s".into(),
            kind: SourceKind::GithubIssues,
            projects: vec![],
            labels: vec![],
            line: None,
            trust: Trust::Trusted,
            enabled,
            last_polled: None,
            trouble: trouble.map(Into::into),
            received: 0,
        }
    }

    #[test]
    fn lists_only_live_trouble_with_file_trouble_first() {
        let mut o = IntakeOverview {
            on: true,
            file: "f".into(),
            trouble: None,
            sources: vec![
                card(true, None),
                card(true, Some("x")),
                card(false, Some("y")),
            ],
        };
        assert_eq!(source_problems(&o), vec![("s".into(), "x".into())]);
        o.trouble = Some("bad toml".into());
        let p = source_problems(&o);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0], ("f".into(), "bad toml".into()));
    }

    #[test]
    fn headline_is_first_non_blank_line() {
        assert_eq!(headline("\n  rate limited  \nretry later"), "rate limited");
        assert_eq!(headline(""), "");
    }
}

/// "Restart from intake", confirmed inline: scraps the request's work order
/// and sends the request back through triage.
#[component]
pub fn RestartFromIntake(
    request: String,
    item: String,
    /// The open pull request a completed work order is revived for.
    pr: Option<u64>,
) -> impl IntoView {
    let state = expect_context::<KingdomState>();
    let (asking, set_asking) = signal(false);
    let request = StoredValue::new(request);
    let restart = Action::new(move |id: &String| {
        let id = id.clone();
        async move {
            match crate::factory_api::restart_request(id).await {
                Ok(_) => {
                    state.error.set(None);
                    if let Ok((requests, _)) = crate::factory_api::list_requests().await {
                        state.requests.set(requests);
                    }
                }
                Err(e) => state.error.set(Some(e.to_string())),
            }
            set_asking.set(false);
        }
    });
    view! {
        <Show
            when=move || asking.get()
            fallback=move || {
                view! {
                    <button
                        class="btn ghost"
                        title="Scrap its work order and take the request back to the start of intake."
                        on:click=move |_| set_asking.set(true)
                    >
                        "Restart from intake"
                    </button>
                }
            }
        >
            <span>
                {match pr {
                    Some(n) => format!("Restart {item} from intake? This checks first that PR #{n} is still open. "),
                    None => format!("Scrap {item} and restart? "),
                }}
            </span>
            <button
                class="btn danger"
                disabled=move || restart.pending().get()
                on:click=move |_| {
                    restart.dispatch(request.get_value());
                }
            >
                "Confirm"
            </button>
            " "
            <button class="btn ghost" on:click=move |_| set_asking.set(false)>
                "Cancel"
            </button>
        </Show>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kingdom_core::{CityId, WorkItemId};

    fn request(state: RequestState) -> Request {
        Request {
            id: RequestId::numbered(1),
            project: CityId::new("p"),
            source: "issues".into(),
            kind: SourceKind::GithubIssues,
            external: None,
            title: "t".into(),
            body: String::new(),
            author: None,
            labels: vec![],
            trust: Trust::Trusted,
            line_hint: None,
            fixes: None,
            since: None,
            state,
            triage: None,
            decisions: Vec::new(),
            confirmed: false,
            not_duplicate_of: Vec::new(),
            trouble: None,
            received_at: None,
            updated_at: None,
        }
    }

    #[test]
    fn a_link_follows_late_arrival_triage_and_dispatch_until_deselected() {
        Owner::new().with(|| {
            let (preferred, set_tab) = signal("open");
            let (selected, select) = signal(true);
            let (latest, poll) = signal(None::<Request>);
            let current = Memo::new(move |_| if selected.get() { latest.get() } else { None });
            let tab = active_tab(preferred, current);
            assert_eq!(tab.get_untracked(), "open");
            poll.set(Some(request(RequestState::Duplicate { of: "WO-2".into() })));
            assert_eq!(tab.get_untracked(), "duplicate");
            poll.set(Some(request(RequestState::Triaging)));
            assert_eq!(tab.get_untracked(), "open");
            poll.set(Some(request(RequestState::Dispatched {
                item: WorkItemId::numbered(3),
            })));
            assert_eq!(tab.get_untracked(), "dispatched");
            select.set(false);
            set_tab.set("needs-you");
            poll.set(Some(request(RequestState::Triaging)));
            assert_eq!(tab.get_untracked(), "needs-you");
        });
    }

    #[test]
    fn open_shows_only_requests_still_in_play() {
        let open = [
            RequestState::Triaging,
            RequestState::Ready,
            RequestState::NeedsYou { why: "w".into() },
        ];
        let settled = [
            RequestState::Dispatched {
                item: WorkItemId::new("WO-1"),
            },
            RequestState::Duplicate { of: "RQ-2".into() },
            RequestState::Declined {
                reason: "no".into(),
            },
        ];
        for s in open {
            assert!(in_tab(&request(s), "open"));
        }
        for s in settled {
            let r = request(s);
            assert!(!in_tab(&r, "open"));
            assert_eq!(HISTORY.iter().filter(|(k, _)| in_tab(&r, k)).count(), 1);
        }
    }

    #[test]
    fn a_non_address_is_refused_with_a_reason() {
        assert!(not_a_pull_request("not a url").is_some());
        assert!(not_a_pull_request("https://github.com/o/r/issues/3").is_some());
        assert!(not_a_pull_request(" https://github.com/o/r/pull/12 ").is_none());
    }

    #[test]
    fn every_tab_is_open_or_history_and_there_is_no_all() {
        assert_eq!(TABS[0].0, "open");
        assert!(!TABS.iter().chain(HISTORY).any(|(k, _)| *k == "all"));
    }
}
