use std::sync::Arc;

use lemonfiber_fixtures::http::{Answer, Fake};
use lemonfiber_ports::http::Method;
use lemonfiber_ports::service::{AddsIndexers, Failure, IndexerAdded, TorznabIndexer};
use serde_json::{json, Value};

use super::super::tests::{held, indexer, prowlarr, told, written, NAMED, PROFILES, TAGS};
use super::UNFINISHED;

/// Prowlarr's objection to an indexer that answers with no release.
const EMPTY: &str = "Query successful, but no results were returned from your indexer. This may \
                     be an issue with the indexer, your indexer category settings, or other \
                     indexer settings such as search freeleech only etc. See the FAQ for details.";

/// Its objection to one that does not answer.
const UNREACHABLE: &str = "Unable to connect to indexer. This is typically caused by DNS/SSL \
                           issues.";

const FORCED: &str = "/indexer/7?forceSave=true";

/// Prowlarr objecting to an indexer with each of `messages`.
fn objecting(messages: &[&str]) -> Answer {
    let objections: Vec<Value> = messages
        .iter()
        .map(|message| {
            json!({
                "isWarning": false,
                "propertyName": "",
                "errorMessage": message,
                "severity": "error",
            })
        })
        .collect();
    Answer::reply(400, json!(objections).to_string())
}

/// Prowlarr's answer to one indexer it holds, enabled where `enabled`, and otherwise as it
/// was added to be finished.
fn one(enabled: bool) -> String {
    let path = if enabled { "/torznab/api" } else { UNFINISHED };
    one_at(path, enabled)
}

/// Prowlarr's answer to one indexer it holds at `path`, enabled where `enabled`.
fn one_at(path: &str, enabled: bool) -> String {
    let listed = held(NAMED, "Torznab", &[4], path);
    let mut one = serde_json::from_str::<Vec<Value>>(&listed)
        .unwrap_or_default()
        .pop()
        .unwrap_or_default();
    if let Some(enable) = one.get_mut("enable") {
        *enable = json!(enabled);
    }
    one.to_string()
}

/// A Prowlarr answering each `posts` in turn to an indexer added, `forced` to one enabled
/// over its objection and `deleted` to one removed, listing `listings` in turn.
fn adding(posts: Vec<Answer>, forced: Answer, deleted: Answer, listings: Vec<Answer>) -> Arc<Fake> {
    Fake::by_route_in_turn(vec![
        (Method::Post, "/indexer", posts),
        (Method::Put, FORCED, vec![forced]),
        (Method::Delete, "/indexer/7", vec![deleted]),
        (Method::Get, "/indexer", listings),
        (Method::Get, "/tag", vec![Answer::reply(200, TAGS)]),
        (
            Method::Get,
            "/appprofile",
            vec![Answer::reply(200, PROFILES)],
        ),
    ])
}

/// Prowlarr listing nothing, and then the indexer it was given.
fn nothing_then_the_added() -> Vec<Answer> {
    vec![
        Answer::reply(200, "[]"),
        Answer::reply(200, held(NAMED, "Torznab", &[4], "/torznab/api")),
    ]
}

/// A Prowlarr holding the indexer at another address, answering `plain` to a plain change
/// and `forced` to a forced one.
fn changing(plain: Answer, forced: Answer) -> Arc<Fake> {
    holding(&one_at("/api", true), plain, forced)
}

/// A Prowlarr holding `one`, answering `plain` to a plain change and `forced` to a forced
/// one.
fn holding(one: &str, plain: Answer, forced: Answer) -> Arc<Fake> {
    Fake::by_route_in_turn(vec![
        (Method::Put, FORCED, vec![forced]),
        (Method::Put, "/indexer/7", vec![plain]),
        (
            Method::Get,
            "/indexer",
            vec![Answer::reply(200, format!("[{one}]"))],
        ),
        (Method::Get, "/tag", vec![Answer::reply(200, TAGS)]),
    ])
}

/// Each write as its method, the end of its address and whether it enables the indexer.
fn writes(fake: &Fake) -> Vec<(Method, String, Option<bool>)> {
    written(fake)
        .into_iter()
        .map(|(method, url, body)| {
            let at = url
                .strip_prefix("http://prowlarr:9696/api/v1")
                .unwrap_or(&url)
                .to_owned();
            (method, at, body.get("enable").and_then(Value::as_bool))
        })
        .collect()
}

fn written_as(method: Method, at: &str, enable: Option<bool>) -> (Method, String, Option<bool>) {
    (method, at.to_owned(), enable)
}

fn refused_saying(added: &Result<IndexerAdded, Failure>, words: &[&str]) -> bool {
    matches!(added, Err(Failure::Refused { detail, .. })
        if words.iter().all(|word| detail.contains(word)))
}

#[tokio::test]
async fn an_indexer_prowlarr_takes_is_added_by_one_plain_write() {
    let fake = adding(
        vec![Answer::reply(201, one(true))],
        Answer::Silent,
        Answer::Silent,
        nothing_then_the_added(),
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Added));
    assert_eq!(
        writes(&fake),
        [written_as(Method::Post, "/indexer", Some(true))]
    );
}

#[tokio::test]
async fn an_indexer_holding_no_release_yet_is_added_disabled_and_then_enabled_by_force() {
    let fake = adding(
        vec![objecting(&[EMPTY]), Answer::reply(201, one(false))],
        Answer::reply(202, "{}"),
        Answer::Silent,
        nothing_then_the_added(),
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Added));
    assert_eq!(
        writes(&fake),
        [
            written_as(Method::Post, "/indexer", Some(true)),
            written_as(Method::Post, "/indexer", Some(false)),
            written_as(Method::Put, FORCED, Some(true)),
        ]
    );
    let bodies: Vec<Value> = written(&fake)
        .into_iter()
        .map(|(_, _, body)| body)
        .collect();
    for body in &bodies {
        assert_eq!(told(body, "apiKey"), Some("the-sources-key"), "{body}");
        assert_eq!(body.get("tags"), Some(&json!([4])), "{body}");
        assert_eq!(body.get("appProfileId"), Some(&json!(1)), "{body}");
    }
}

#[tokio::test]
async fn an_indexer_added_disabled_is_at_no_sources_path_until_it_is_enabled() {
    let fake = adding(
        vec![objecting(&[EMPTY]), Answer::reply(201, one(false))],
        Answer::reply(202, "{}"),
        Answer::Silent,
        nothing_then_the_added(),
    );

    prowlarr(&fake).add_indexer(&indexer(false)).await.ok();

    let paths: Vec<Option<String>> = written(&fake)
        .iter()
        .map(|(_, _, body)| told(body, "apiPath").map(str::to_owned))
        .collect();
    assert_eq!(
        paths,
        [
            Some("/torznab/api".to_owned()),
            Some(UNFINISHED.to_owned()),
            Some("/torznab/api".to_owned()),
        ]
    );
}

#[tokio::test]
async fn an_indexer_left_unfinished_is_finished_whether_or_not_it_is_rekeyed() {
    for rekey in [false, true] {
        for (plain, writing) in [(Answer::reply(202, "{}"), 1), (objecting(&[EMPTY]), 2)] {
            let fake = holding(&one(false), plain, Answer::reply(202, "{}"));
            let asked = TorznabIndexer {
                rekey,
                ..indexer(false)
            };

            let added = prowlarr(&fake).add_indexer(&asked).await;

            assert_eq!(added.ok(), Some(IndexerAdded::Changed), "{rekey}");
            let writes = written(&fake);
            assert_eq!(writes.len(), writing, "{rekey}: {writes:?}");
            for (method, _, body) in &writes {
                assert_eq!(*method, Method::Put);
                assert_eq!(body.get("enable"), Some(&json!(true)), "{body}");
                assert_eq!(told(body, "baseUrl"), Some("http://trackarr:7337"));
                assert_eq!(told(body, "apiPath"), Some("/torznab/api"));
                assert_eq!(told(body, "apiKey"), Some("the-sources-key"));
            }
        }
    }
}

#[tokio::test]
async fn a_rehearsal_leaves_an_unfinished_indexer_as_it_is_and_says_it_would_change_it() {
    let fake = holding(&one(false), Answer::Silent, Answer::Silent);

    let added = prowlarr(&fake).add_indexer(&indexer(true)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    assert!(written(&fake).is_empty());
}

#[tokio::test]
async fn an_indexer_the_operator_disabled_stays_disabled_as_its_key_or_address_changes() {
    for (path, rekey) in [("/torznab/api", true), ("/api", false), ("/api", true)] {
        let fake = holding(
            &one_at(path, false),
            Answer::reply(202, "{}"),
            Answer::Silent,
        );
        let asked = TorznabIndexer {
            rekey,
            ..indexer(false)
        };

        let added = prowlarr(&fake).add_indexer(&asked).await;

        assert_eq!(added.ok(), Some(IndexerAdded::Changed), "{path} {rekey}");
        assert_eq!(
            writes(&fake),
            [written_as(Method::Put, "/indexer/7", Some(false))]
        );
    }
}

#[tokio::test]
async fn an_indexer_holding_no_release_yet_is_brought_to_a_new_address_by_force() {
    let fake = changing(objecting(&[EMPTY]), Answer::reply(202, "{}"));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    assert_eq!(
        writes(&fake),
        [
            written_as(Method::Put, "/indexer/7", Some(true)),
            written_as(Method::Put, FORCED, Some(true)),
        ]
    );
    let forced = written(&fake)
        .pop()
        .map(|(_, _, body)| body)
        .unwrap_or_default();
    assert_eq!(told(&forced, "apiPath"), Some("/torznab/api"));
}

#[tokio::test]
async fn an_indexer_holding_no_release_yet_is_rekeyed_by_force() {
    let fake = changing(objecting(&[EMPTY]), Answer::reply(202, "{}"));
    let rekeyed = TorznabIndexer {
        rekey: true,
        url: "http://trackarr:7337/api".to_owned(),
        ..indexer(false)
    };

    let added = prowlarr(&fake).add_indexer(&rekeyed).await;

    assert_eq!(added.ok(), Some(IndexerAdded::Changed));
    let forced = written(&fake).pop();
    assert!(
        matches!(&forced, Some((Method::Put, url, body))
            if url.ends_with(FORCED) && told(body, "apiKey") == Some("the-sources-key")),
        "{forced:?}"
    );
}

#[tokio::test]
async fn a_change_prowlarr_refuses_by_force_too_is_its_failure() {
    let fake = changing(objecting(&[EMPTY]), objecting(&[UNREACHABLE]));

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(refused_saying(&added, &["Unable to connect"]), "{added:?}");
}

#[tokio::test]
async fn an_indexer_that_does_not_answer_is_refused_and_nothing_is_forced() {
    let new = adding(
        vec![objecting(&[UNREACHABLE])],
        Answer::Silent,
        Answer::Silent,
        nothing_then_the_added(),
    );
    let held = changing(objecting(&[UNREACHABLE]), Answer::Silent);

    let added = prowlarr(&new).add_indexer(&indexer(false)).await;
    let changed = prowlarr(&held).add_indexer(&indexer(false)).await;

    assert!(refused_saying(&added, &["Unable to connect"]), "{added:?}");
    assert!(
        refused_saying(&changed, &["Unable to connect"]),
        "{changed:?}"
    );
    assert_eq!(
        writes(&new),
        [written_as(Method::Post, "/indexer", Some(true))]
    );
    assert_eq!(
        writes(&held),
        [written_as(Method::Put, "/indexer/7", Some(true))]
    );
}

#[tokio::test]
async fn an_objection_beside_holding_no_release_is_refused_saying_both() {
    let another = "'Name' must be unique.";
    for messages in [[EMPTY, another], [another, EMPTY]] {
        let fake = adding(
            vec![objecting(&messages)],
            Answer::Silent,
            Answer::Silent,
            nothing_then_the_added(),
        );

        let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

        assert!(refused_saying(&added, &["must be"]), "{added:?}");
        assert_eq!(writes(&fake).len(), 1, "{messages:?}");
    }
}

#[tokio::test]
async fn an_objection_saying_nothing_beside_holding_no_release_is_refused() {
    let fake = adding(
        vec![Answer::reply(
            400,
            json!([{ "errorMessage": EMPTY }, { "propertyName": "Name" }]).to_string(),
        )],
        Answer::Silent,
        Answer::Silent,
        nothing_then_the_added(),
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(added.is_err(), "{added:?}");
    assert_eq!(writes(&fake).len(), 1);
}

#[tokio::test]
async fn the_words_of_holding_no_release_anywhere_but_in_its_one_objection_force_nothing() {
    for answer in [
        Answer::reply(400, json!({ "message": EMPTY }).to_string()),
        Answer::reply(400, EMPTY),
        Answer::reply(500, json!([{ "errorMessage": EMPTY }]).to_string()),
        objecting(&[&format!("Unable to connect to indexer: {EMPTY}")]),
    ] {
        let fake = adding(
            vec![answer.clone()],
            Answer::Silent,
            Answer::Silent,
            nothing_then_the_added(),
        );

        let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

        assert!(added.is_err(), "{answer:?}: {added:?}");
        assert_eq!(writes(&fake).len(), 1, "{answer:?}");
    }
}

#[tokio::test]
async fn a_prowlarr_that_does_not_answer_a_write_is_not_answering() {
    let fake = adding(
        vec![Answer::Silent],
        Answer::Silent,
        Answer::Silent,
        nothing_then_the_added(),
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(
        matches!(&added, Err(Failure::Unavailable { .. })),
        "{added:?}"
    );
}

#[tokio::test]
async fn an_indexer_prowlarr_refuses_disabled_too_is_its_failure() {
    let fake = adding(
        vec![objecting(&[EMPTY]), objecting(&["'Name' must be unique."])],
        Answer::Silent,
        Answer::Silent,
        nothing_then_the_added(),
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(refused_saying(&added, &["must be unique"]), "{added:?}");
    assert_eq!(writes(&fake).len(), 2);
}

#[tokio::test]
async fn an_indexer_added_disabled_and_not_enabled_is_taken_back_out() {
    for (answered, forced, words) in [
        (one(false), objecting(&[UNREACHABLE]), "Unable to connect"),
        ("{}".to_owned(), Answer::Silent, "could not be read"),
    ] {
        let fake = adding(
            vec![objecting(&[EMPTY]), Answer::reply(201, answered)],
            forced,
            Answer::reply(200, "{}"),
            nothing_then_the_added(),
        );

        let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

        assert!(refused_saying(&added, &[words]), "{added:?}");
        assert_eq!(
            writes(&fake).pop(),
            Some(written_as(Method::Delete, "/indexer/7", None))
        );
    }
}

#[tokio::test]
async fn an_indexer_already_gone_once_it_could_not_be_enabled_is_not_removed_again() {
    let fake = adding(
        vec![objecting(&[EMPTY]), Answer::reply(201, one(false))],
        objecting(&[UNREACHABLE]),
        Answer::Silent,
        vec![Answer::reply(200, "[]")],
    );

    let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

    assert!(refused_saying(&added, &["Unable to connect"]), "{added:?}");
    assert!(!writes(&fake)
        .iter()
        .any(|(method, _, _)| *method == Method::Delete));
}

#[tokio::test]
async fn an_indexer_neither_enabled_nor_taken_back_out_says_both() {
    let undeleted = (Answer::reply(500, "the database is locked"), "is locked");
    let unlisted = (Answer::Silent, "not answering");
    for ((deleted, left), listings) in [
        (undeleted, nothing_then_the_added()),
        (unlisted, vec![Answer::reply(200, "[]"), Answer::Silent]),
    ] {
        let fake = adding(
            vec![objecting(&[EMPTY]), Answer::reply(201, one(false))],
            objecting(&[UNREACHABLE]),
            deleted,
            listings,
        );

        let added = prowlarr(&fake).add_indexer(&indexer(false)).await;

        assert!(
            refused_saying(&added, &[NAMED, "Unable to connect", "still hold it", left]),
            "{added:?}"
        );
    }
}
