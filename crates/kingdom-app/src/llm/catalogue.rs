//! Assembling one catalogue out of every provider.
//!
//! This file used to *be* the catalogue: it fetched Copilot's `/models`, parsed
//! it, and pinned a hard-coded mock entry at the head of the list. Both of those
//! now belong to the providers themselves, and what is left here is the only
//! part that was ever about the catalogue as a whole -- putting the lists
//! together, and deciding what the user lands on before he has chosen.

use super::providers;
use kingdom_core::{CredentialState, ModelCatalogue, ModelChoice, ModelEffort, Stage};

/// The last-resort default. Only reached if every provider offers nothing,
/// which today cannot happen -- the mock always does.
const FALLBACK_ID: &str = super::mock::MODEL_ID;

// Only the scoped test task sees these models; never query providers for it.
#[cfg(test)]
tokio::task_local! {
    pub(crate) static TEST_CATALOGUE: ModelCatalogue;
}

/// Every model the user can choose between, from every backend.
pub async fn catalogue() -> ModelCatalogue {
    #[cfg(test)]
    if let Ok(fixture) = TEST_CATALOGUE.try_with(Clone::clone) {
        return fixture;
    }

    let mut options = Vec::new();
    let mut credential = CredentialState::Ready;
    let mut details = Vec::new();

    for provider in providers() {
        let reported = provider.catalogue().await;
        options.extend(reported.options);
        credential = worse_of(credential, reported.credential);
        if !reported.detail.is_empty() {
            details.push(reported.detail);
        }
    }

    ModelCatalogue {
        default_id: default_id(&options, super::preferred_model_id().as_deref()),
        options,
        credential,
        detail: details.join(" "),
    }
}

/// What the picker opens on before the user has chosen.
///
/// `preferred` -- the King's `KINGDOM_MODEL` -- wins, but only if it names a
/// model somebody actually serves; otherwise it is a default pointing at
/// nothing. Failing that: the best on offer, which means the first recommended
/// model, then simply the first. With no working credential the only entry is
/// the mock, so a fresh clone still drafts offline with no setup -- not because
/// the mock is privileged, but because it is what is left.
///
/// The preference is a *parameter* rather than a read of the environment, and
/// that is load-bearing. This function used to call `preferred_model_id()`
/// itself, which made its answer depend on the process's environment -- so the
/// tests below passed on a bare machine and failed under Kingdom's own tooling,
/// which pins `KINGDOM_MODEL=mock` for a plan working in a Kingdom checkout
/// (see `tools::child_environment`). A plan reviewing this repository was shown
/// a red suite it had not caused. Injecting it keeps the decision pure and lets
/// the override be tested rather than only suffered.
pub(crate) fn default_id(options: &[kingdom_core::ModelOption], preferred: Option<&str>) -> String {
    if let Some(wanted) = preferred {
        if options.iter().any(|o| o.id == wanted) {
            return wanted.to_string();
        }
    }

    options
        .iter()
        .find(|o| o.recommended)
        .or_else(|| options.first())
        .map(|o| o.id.clone())
        .unwrap_or_else(|| FALLBACK_ID.to_string())
}

/// Model ids that are cheap enough to hand routine browser driving to, best
/// first. Matched as substrings of the catalogue id, so `haiku` finds
/// `copilot/claude-haiku-4.5` without this list chasing every version bump.
const CHEAP_FOR_BROWSING: &[&str] = &["haiku", "gpt-5-mini", "gpt-4.1-mini", "mini", "flash"];

/// Which model a browser test is handed to, or `None` for "the caller's own".
///
/// `preferred` -- the King's `browser_model` setting or `KINGDOM_BROWSER_MODEL`
/// -- wins if it is served. Otherwise the first cheap model on offer that can
/// take tools (a browser tester that cannot call `browser_click` is no tester).
/// Failing both, `None`: the work still gets done, just at the caller's price.
/// A parameter rather than a read of the world, for the reason given on
/// [`default_id`].
///
/// A caller on the mock stays on the mock, as [`stage_model_id`] keeps a
/// rehearsal's stages there: an offline rehearsal must never hand its browser
/// test to a real model (WO-118, where a mock review's test went to Claude).
pub fn browser_tester_id(
    options: &[kingdom_core::ModelOption],
    preferred: Option<&str>,
    caller: &str,
) -> Option<String> {
    if caller == super::mock::MODEL_ID {
        return None;
    }
    if let Some(wanted) = preferred.map(str::trim).filter(|w| !w.is_empty()) {
        if options.iter().any(|o| o.id == wanted) {
            return Some(wanted.to_string());
        }
    }
    // MAI Flash first, by the user's choice (WO-121): both words, so neither
    // another vendor's "flash" nor a larger MAI model is taken for it.
    let mai_flash = options.iter().find(|o| {
        let id = o.id.to_ascii_lowercase();
        o.can_act && id.contains("mai") && id.contains("flash")
    });
    if let Some(o) = mai_flash {
        return Some(o.id.clone());
    }
    CHEAP_FOR_BROWSING.iter().find_map(|needle| {
        options
            .iter()
            .find(|o| o.can_act && o.id.to_ascii_lowercase().contains(needle))
            .map(|o| o.id.clone())
    })
}

/// The strongest models, best first, for every stage that designs, writes
/// or reviews code. Substrings of the id, as with [`CHEAP_FOR_BROWSING`].
const TOP_TIER: &[&str] = &["opus", "gpt-5", "sonnet"];

/// The first model on offer that can take tools, matching `tiers` in order.
fn first_of(options: &[kingdom_core::ModelOption], tiers: &[&str]) -> Option<String> {
    tiers.iter().find_map(|needle| {
        options
            .iter()
            .find(|o| o.can_act && o.id.to_ascii_lowercase().contains(needle))
            .map(|o| o.id.clone())
    })
}

/// A saved model is usable by an agent only while it still takes tools.
fn available<'a>(catalogue: &ModelCatalogue, id: Option<&'a str>) -> Option<&'a str> {
    id.map(str::trim)
        .filter(|id| catalogue.option(id).is_some_and(|o| o.can_act))
}

/// A new run starts on the user's default, not a later stage's override.
/// An offline catalogue (including a pinned mock) stays offline.
pub(crate) fn run_choice(
    catalogue: &ModelCatalogue,
    prefs: &crate::profile::Settings,
) -> ModelChoice {
    if catalogue.default_id == FALLBACK_ID {
        return ModelChoice::new(FALLBACK_ID, None);
    }
    let model = available(catalogue, prefs.model.as_deref())
        .or_else(|| available(catalogue, Some(&catalogue.default_id)))
        .or_else(|| {
            catalogue
                .options
                .iter()
                .find(|o| o.can_act)
                .map(|o| o.id.as_str())
        })
        .unwrap_or(FALLBACK_ID);
    let effort = prefs.effort.as_deref().and_then(ModelEffort::from_wire);
    catalogue.resolve(Some(&ModelChoice::new(model, effort)))
}

/// Resolve overrides independently for model and effort. A stale model must
/// not hide a usable lower-priority preference. Intake alone has a source.
pub(crate) fn stage_choice(
    catalogue: &ModelCatalogue,
    prefs: &crate::profile::Settings,
    stage: &Stage,
    source: Option<&str>,
) -> ModelChoice {
    let run = run_choice(catalogue, prefs);
    let station = prefs.stage_model(stage.kind);
    let preferred = [
        source,
        stage.model.as_deref(),
        station,
        prefs.model.as_deref(),
    ]
    .into_iter()
    .find_map(|id| available(catalogue, id));
    let model =
        stage_model_id(&catalogue.options, stage.kind, &run.model, preferred).unwrap_or(run.model);
    let effort = stage
        .effort
        .or_else(|| prefs.stage_effort(stage.kind))
        .or_else(|| prefs.effort.as_deref().and_then(ModelEffort::from_wire));
    catalogue.resolve(Some(&ModelChoice::new(model, effort)))
}

/// Use the first valid preference, then the automatic tier: inexpensive for
/// Triage, strongest for coding and review. `None` keeps the run's model.
pub fn stage_model_id(
    options: &[kingdom_core::ModelOption],
    kind: kingdom_core::StageKind,
    run_model: &str,
    preferred: Option<&str>,
) -> Option<String> {
    use kingdom_core::StageKind;
    if run_model == super::mock::MODEL_ID {
        return None;
    }
    if matches!(kind, StageKind::Qc | StageKind::Ship | StageKind::Watch) {
        return None;
    }
    if let Some(p) = preferred.map(str::trim).filter(|p| !p.is_empty()) {
        if options.iter().any(|o| o.can_act && o.id == p) {
            return Some(p.to_string());
        }
    }
    let tiers = match kind {
        StageKind::Triage => CHEAP_FOR_BROWSING,
        StageKind::Spec
        | StageKind::Review
        | StageKind::Reproduce
        | StageKind::Build
        | StageKind::Integrate => TOP_TIER,
        StageKind::Qc | StageKind::Ship | StageKind::Watch => return None,
    };
    first_of(options, tiers)
}

/// Combines two providers' credential states into the one the picker shows.
///
/// Deliberately pessimistic. The mock is always `Ready`, so an optimistic rule
/// would report a healthy credential while Copilot's is broken -- and the user
/// would learn his token had expired only by wondering where the models went.
fn worse_of(a: CredentialState, b: CredentialState) -> CredentialState {
    fn rank(state: CredentialState) -> u8 {
        match state {
            CredentialState::Ready => 0,
            CredentialState::Missing => 1,
            CredentialState::Failed => 2,
        }
    }
    if rank(b) > rank(a) {
        b
    } else {
        a
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kingdom_core::ModelOption;

    #[test]
    fn mai_flash_is_the_automatic_browser_tester_ahead_of_haiku() {
        let options = vec![
            option("copilot/claude-haiku-4.5", false),
            option("copilot/gemini-2.5-flash", false),
            option("copilot/mai-ds-r1", false),
            option("copilot/mai-flash", false),
        ];
        assert_eq!(
            browser_tester_id(&options, None, "copilot/claude-opus-5").as_deref(),
            Some("copilot/mai-flash")
        );
        // An explicit choice still wins over the default.
        assert_eq!(
            browser_tester_id(
                &options,
                Some("copilot/claude-haiku-4.5"),
                "copilot/claude-opus-5"
            )
            .as_deref(),
            Some("copilot/claude-haiku-4.5")
        );
        // Without MAI Flash, Haiku is still the fallback.
        assert_eq!(
            browser_tester_id(&options[..3], None, "copilot/claude-opus-5").as_deref(),
            Some("copilot/claude-haiku-4.5")
        );
        assert_eq!(browser_tester_id(&options, None, "mock"), None);
    }

    #[test]
    fn the_browser_tester_is_the_setting_then_a_cheap_model_then_nobody() {
        let options = vec![
            option("copilot/claude-opus-5", true),
            option("copilot/gpt-4.1-mini", false),
            option("copilot/claude-haiku-4.5", false),
        ];
        assert_eq!(
            browser_tester_id(
                &options,
                Some("copilot/claude-opus-5"),
                "copilot/claude-opus-5"
            )
            .as_deref(),
            Some("copilot/claude-opus-5")
        );
        // An unserved preference falls through rather than pointing at nothing.
        assert_eq!(
            browser_tester_id(&options, Some("copilot/gone"), "copilot/claude-opus-5").as_deref(),
            Some("copilot/claude-haiku-4.5")
        );
        assert_eq!(
            browser_tester_id(
                &[option("copilot/claude-opus-5", true)],
                None,
                "copilot/claude-opus-5"
            ),
            None
        );
        // A cheap model that cannot take tools cannot drive a browser.
        let mut mute = option("copilot/claude-haiku-4.5", false);
        mute.can_act = false;
        assert_eq!(
            browser_tester_id(&[mute], None, "copilot/claude-opus-5"),
            None
        );
        // A rehearsal on the mock keeps its browser tests on the mock, even
        // with a cheap model and a preference both on offer.
        assert_eq!(
            browser_tester_id(&options, Some("copilot/claude-opus-5"), "mock"),
            None
        );
    }

    #[test]
    fn each_station_gets_its_tier_of_model() {
        use kingdom_core::StageKind;
        let options = vec![
            option("copilot/claude-sonnet-4.5", false),
            option("copilot/claude-haiku-4.5", false),
            option("copilot/claude-opus-5.5", true),
        ];
        let run = "copilot/claude-sonnet-4.5";
        let pick = |k| stage_model_id(&options, k, run, None);
        assert_eq!(
            pick(StageKind::Triage).as_deref(),
            Some("copilot/claude-haiku-4.5")
        );
        assert_eq!(
            pick(StageKind::Spec).as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        assert_eq!(
            pick(StageKind::Review).as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        // Every stage that writes code gets the strongest model too.
        for k in [StageKind::Reproduce, StageKind::Build, StageKind::Integrate] {
            assert_eq!(pick(k).as_deref(), Some("copilot/claude-opus-5.5"));
        }
        assert_eq!(pick(StageKind::Qc), None);
        // A rehearsal on the mock never reaches for a real model.
        assert_eq!(
            stage_model_id(&options, StageKind::Spec, crate::llm::mock::MODEL_ID, None),
            None
        );
    }

    #[test]
    fn the_users_stage_default_wins_when_it_is_on_offer() {
        use kingdom_core::StageKind;
        let options = vec![
            option("copilot/claude-sonnet-4.5", false),
            option("copilot/claude-opus-5.5", true),
        ];
        let run = "copilot/claude-opus-5.5";
        assert_eq!(
            stage_model_id(
                &options,
                StageKind::Build,
                run,
                Some("copilot/claude-sonnet-4.5")
            )
            .as_deref(),
            Some("copilot/claude-sonnet-4.5")
        );
        // A stale setting nobody serves falls back to the built-in tier.
        assert_eq!(
            stage_model_id(&options, StageKind::Build, run, Some("copilot/gone-1")).as_deref(),
            Some("copilot/claude-opus-5.5")
        );
        // Gates never get a model, whatever is saved.
        assert_eq!(
            stage_model_id(
                &options,
                StageKind::Qc,
                run,
                Some("copilot/claude-opus-5.5")
            ),
            None
        );
        // Nor does a rehearsal on the mock.
        assert_eq!(
            stage_model_id(
                &options,
                StageKind::Build,
                crate::llm::mock::MODEL_ID,
                Some("copilot/claude-sonnet-4.5")
            ),
            None
        );
    }

    #[test]
    fn model_and_effort_inherit_independently_and_skip_unusable_models() {
        use kingdom_core::{
            ModelEffort::{High, Low},
            StageKind,
        };
        let mut astra = option("astra", false);
        astra.efforts = vec![High, Low];
        let mut text = option("text", false);
        text.can_act = false;
        let mut catalogue = ModelCatalogue {
            options: vec![
                astra,
                option("opus", true),
                option("haiku", false),
                text,
                option("mock", false),
            ],
            default_id: "opus".into(),
            credential: CredentialState::Ready,
            detail: String::new(),
        };
        let mut settings = crate::profile::Settings {
            model: Some("astra".into()),
            effort: Some("high".into()),
            ..Default::default()
        };
        let mut stage = Stage::of(StageKind::Build);
        let pick =
            |s: &crate::profile::Settings, stage: &Stage| stage_choice(&catalogue, s, stage, None);
        assert_eq!(
            run_choice(&catalogue, &settings),
            ModelChoice::new("astra", Some(High))
        );
        for kind in crate::factory_api::MODEL_STAGE_KINDS {
            assert_eq!(
                pick(&settings, &Stage::of(kind)),
                ModelChoice::new("astra", Some(High))
            );
        }
        settings.stage_efforts.insert("build".into(), "low".into());
        assert_eq!(
            pick(&settings, &stage),
            ModelChoice::new("astra", Some(Low))
        );
        settings.stage_models.insert("build".into(), "opus".into());
        assert_eq!(pick(&settings, &stage), ModelChoice::new("opus", None));
        stage.model = Some("astra".into());
        stage.effort = Some(High);
        assert_eq!(
            pick(&settings, &stage),
            ModelChoice::new("astra", Some(High))
        );
        stage.model = Some("retired".into());
        assert_eq!(pick(&settings, &stage).model, "opus");
        settings.stage_models.insert("build".into(), "text".into());
        assert_eq!(pick(&settings, &stage).model, "astra");
        settings.model = Some("text".into());
        assert_eq!(pick(&settings, &stage).model, "opus");
        settings.model = None;
        assert_eq!(
            pick(&settings, &Stage::of(StageKind::Triage)).model,
            "haiku"
        );
        catalogue.default_id = "mock".into();
        stage.model = Some("opus".into());
        assert_eq!(
            stage_choice(&catalogue, &settings, &stage, None).model,
            "mock"
        );
    }

    pub(crate) fn option(id: &str, recommended: bool) -> ModelOption {
        ModelOption {
            id: id.to_string(),
            label: id.to_string(),
            vendor: "Test".to_string(),
            context_window: 0,
            recommended,
            efforts: Vec::new(),
            can_act: true,
            can_see: false,
            max_output_tokens: None,
        }
    }

    /// A fresh clone with no credential must still be able to draft, *and* must
    /// still be told its credential is broken. Those two used to be separate
    /// mechanisms -- a hard-coded mock entry, and a badge in the prompt bar.
    /// Both are gone, so this is the only thing standing between the user and a
    /// picker that either strands him with no models or lies about why it is
    /// short.
    #[test]
    fn with_no_credential_the_mock_is_left_and_the_failure_is_still_reported() {
        // What the provider list yields when Copilot cannot authenticate: it
        // contributes nothing but its failure, and the mock contributes itself.
        let options = vec![option("mock", false)];

        assert_eq!(
            default_id(&options, None),
            "mock",
            "the last model standing is the one the King lands on"
        );
        assert_eq!(
            worse_of(CredentialState::Ready, CredentialState::Failed),
            CredentialState::Failed,
            "the mock being fine must not mask Copilot being broken"
        );
    }

    /// With a working credential the user opens on a real model, not on the
    /// offline one -- the mock is a fallback, not a default.
    #[test]
    fn the_best_available_model_wins_over_the_mock() {
        let options = vec![
            option("copilot/some-old-thing", false),
            option("copilot/claude-opus-5", true),
            option("mock", false),
        ];
        assert_eq!(default_id(&options, None), "copilot/claude-opus-5");
    }

    /// The King's `KINGDOM_MODEL` overrides the recommendation.
    ///
    /// This is the path Kingdom's own tooling takes when a plan works on a
    /// Kingdom checkout -- `tools::child_environment` pins it to the mock so a
    /// rehearsal never spends a real token. Until the preference became a
    /// parameter, this behaviour had no test of its own: it was only ever
    /// observed by *breaking* the test above, on exactly the machines that
    /// mattered most.
    #[test]
    fn a_named_preference_beats_the_recommendation() {
        let options = vec![option("copilot/claude-opus-5", true), option("mock", false)];

        assert_eq!(
            default_id(&options, Some("mock")),
            "mock",
            "a model the King asked for by name must be the one he gets"
        );
    }

    /// A preference naming a model no provider serves is ignored rather than
    /// honoured, because honouring it would open the picker on nothing.
    #[test]
    fn a_preference_nobody_serves_falls_back_to_the_best_on_offer() {
        let options = vec![option("copilot/claude-opus-5", true), option("mock", false)];

        assert_eq!(
            default_id(&options, Some("copilot/a-model-that-retired")),
            "copilot/claude-opus-5"
        );
    }
}
