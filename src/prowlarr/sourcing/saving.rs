//! Saving an indexer in Prowlarr, which searches each one it is given before it holds it
//! and objects to one that answers with no release, as a source holding none yet does.
//!
//! Each is saved plainly first. Where that is Prowlarr's one objection, it is held all the
//! same: a change is saved with `forceSave`, and a new one, which Prowlarr adds over no
//! objection, is added disabled, which it does not search, and then enabled with
//! `forceSave`. One it added and could not enable is taken back out. Any other objection,
//! alone or beside that one, stands.
//!
//! The disabled one is added at [`UNFINISHED`], a path no source is given, and told its own
//! as it is enabled, so one left between the two is known from one the operator disabled.

use adapter_kit_servarr::client::API_KEY_HEADER;
use lemonfiber_ports::http::{Method, Request, Response, JSON};
use lemonfiber_ports::service::{Failure, TorznabIndexer};
use serde::Deserialize;
use serde_json::{json, Value};

use super::{Held, API_KEY, API_PATH, INDEXERS};
use crate::prowlarr::{Prowlarr, API_VERSION};

const CONTENT_TYPE: &str = "Content-Type";

/// The path of the API of an indexer added disabled and not enabled yet.
pub(super) const UNFINISHED: &str = "/lemonfiber-unfinished";

const FORCED: &str = "?forceSave=true";

/// The status Prowlarr lists its objections to an indexer with.
const OBJECTED: u16 = 400;

/// What Prowlarr's objection to an indexer that answers with no release starts with.
const NO_RELEASE: &str = "Query successful, but no results were returned from your indexer";

const SAID_BETWEEN: &str = "; ";

const THE_ADDED: &str = "the indexer it added could not be read";

/// One of Prowlarr's objections to an indexer.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Objection {
    error_message: Option<String>,
}

/// An indexer Prowlarr did not save.
struct Unsaved {
    why: Failure,
    /// Whether its one objection is that the indexer answers with no release.
    no_release: bool,
}

impl Prowlarr {
    /// Add `indexer`, whose API is at `path`, as `given` describes it at a path and enabled
    /// or not.
    pub(super) async fn added(
        &self,
        indexer: &TorznabIndexer,
        path: &str,
        given: impl Fn(&str, bool) -> Value + Send + Sync,
    ) -> Result<(), Failure> {
        match self.saved(Method::Post, INDEXERS, &given(path, true)).await {
            Ok(_) => return Ok(()),
            Err(unsaved) if !unsaved.no_release => return Err(unsaved.why),
            Err(_) => {}
        }
        let added = self
            .saved(Method::Post, INDEXERS, &given(UNFINISHED, false))
            .await
            .map_err(|unsaved| unsaved.why)?;
        match self.enabled(&added, path, &indexer.api_key).await {
            Ok(()) => Ok(()),
            Err(why) => Err(self.withdrawn(&indexer.name, why).await),
        }
    }

    /// Bring the indexer Prowlarr holds as `one` to what `one` now says.
    pub(super) async fn changed(&self, one: &Held) -> Result<(), Failure> {
        let given = json!(one);
        let at = one.at();
        let saved = match self.saved(Method::Put, &at, &given).await {
            Err(unsaved) if unsaved.no_release => {
                self.saved(Method::Put, &format!("{at}{FORCED}"), &given)
                    .await
            }
            saved => saved,
        };
        saved.map(drop).map_err(|unsaved| unsaved.why)
    }

    /// Enable the disabled indexer Prowlarr answered in `added`, its API at `path`, over
    /// Prowlarr's objection.
    async fn enabled(&self, added: &Response, path: &str, api_key: &str) -> Result<(), Failure> {
        let mut one: Held = self.servarr.endpoint().decode(added, THE_ADDED)?;
        one.enable = true;
        one.tell(API_PATH, path);
        one.tell(API_KEY, api_key);
        self.saved(Method::Put, &format!("{}{FORCED}", one.at()), &json!(one))
            .await
            .map(drop)
            .map_err(|unsaved| unsaved.why)
    }

    /// `why` the indexer just added as `name` could not be enabled, once it is taken back
    /// out, with why that could not be done either where it could not.
    async fn withdrawn(&self, name: &str, why: Failure) -> Failure {
        let removed = match self.named(name).await {
            Ok(Some(one)) => self.servarr.removed(&one.at()).await,
            Ok(None) => Ok(()),
            Err(unread) => Err(unread),
        };
        match removed {
            Ok(()) => why,
            Err(left) => self.servarr.endpoint().refused(&format!(
                "{name} was added disabled and could not be enabled: {why}; nor could it be \
                 taken back out, so Prowlarr may still hold it disabled: {left}"
            )),
        }
    }

    /// Prowlarr's answer to `given` sent to `path`, where it saved it.
    async fn saved(&self, method: Method, path: &str, given: &Value) -> Result<Response, Unsaved> {
        let answered = self.asked_to_save(method, path, given).await;
        let mut response = answered.map_err(|why| Unsaved {
            why,
            no_release: false,
        })?;
        if response.is_success() {
            return Ok(response);
        }
        let objections: Vec<Objection> = serde_json::from_str(&response.body).unwrap_or_default();
        let no_release = response.status == OBJECTED && only_no_release(&objections);
        if !objections.is_empty() {
            response.body = json!({ "message": said(&objections) }).to_string();
        }
        Err(Unsaved {
            why: self.servarr.endpoint().refusal(&response),
            no_release,
        })
    }

    async fn asked_to_save(
        &self,
        method: Method,
        path: &str,
        given: &Value,
    ) -> Result<Response, Failure> {
        let endpoint = self.servarr.endpoint();
        let request = Request {
            method,
            url: endpoint.url(&format!("/api/v{API_VERSION}{path}")),
            headers: vec![
                (API_KEY_HEADER.to_owned(), self.servarr.key()?),
                (CONTENT_TYPE.to_owned(), JSON.to_owned()),
            ],
            body: Some(given.to_string()),
            pinned: None,
            deadline: None,
        };
        endpoint.send(&request).await
    }
}

/// Whether `objections` is the one that an indexer answers with no release, and no other.
fn only_no_release(objections: &[Objection]) -> bool {
    matches!(objections, [one] if one
        .error_message
        .as_deref()
        .is_some_and(|said| said.starts_with(NO_RELEASE)))
}

/// What `objections` say, joined.
fn said(objections: &[Objection]) -> String {
    objections
        .iter()
        .filter_map(|one| one.error_message.as_deref())
        .collect::<Vec<_>>()
        .join(SAID_BETWEEN)
}

#[cfg(test)]
mod tests;
