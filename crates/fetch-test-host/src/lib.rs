//! The checks of `runtime_testkit::fetch_cases` as functions for JavaScript, with the browser's client.
#![cfg(target_family = "wasm")]

use core_contracts::LocalFuture;
use fetch_web::WebRegistry;
use js_sys::{Function, Promise, Reflect};
use orchestrator::registry::Registry;
use runtime_testkit::fetch_cases::{self, Checked, LIMITS, NAMES, Site};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;

struct Browser {
    registry: String,
    refused: String,
    /// Asks the page for a text: `log`, or `again BEHAVIOUR WEIGHT`, which is empty or a reason.
    ask: Function,
}

impl Browser {
    async fn asks(&self, question: String) -> Checked<String> {
        let words = |error: JsValue| {
            let message = Reflect::get(&error, &"message".into()).ok();
            message
                .and_then(|message| message.as_string())
                .unwrap_or_else(|| "the page failed".to_owned())
        };
        let answer = self.ask.call1(&JsValue::UNDEFINED, &question.into());
        let answer: Promise = answer.map_err(words)?.unchecked_into();
        let answer = JsFuture::from(answer).await.map_err(words)?;
        answer.as_string().ok_or("the page gave no text".to_owned())
    }
}

impl Site for Browser {
    fn registry(&self, behaviour: &str) -> Box<dyn Registry> {
        // A page cannot tell a refused certificate from a refused connection, and the mock has none for browsers.
        let base = match behaviour {
            "untrusted" => self.refused.replacen("http:", "https:", 1),
            "refused" => self.refused.clone(),
            behaviour => format!("{}/{behaviour}", self.registry),
        };
        Box::new(WebRegistry {
            base,
            limits: LIMITS,
        })
    }

    fn asked(&self) -> LocalFuture<'_, Checked<Vec<String>>> {
        Box::pin(async move {
            let log = self.asks("log".to_owned()).await?;
            let lines = log.lines().filter(|line| !line.is_empty());
            Ok(lines.map(str::to_owned).collect())
        })
    }

    fn kept_nothing<'a>(&'a self, behaviour: &'a str, weight: &'a str) -> LocalFuture<'a, Checked> {
        Box::pin(async move {
            // Nothing of a connection that never stood can be in a cache.
            if matches!(behaviour, "refused" | "untrusted") {
                return Ok(());
            }
            let kept = self.asks(format!("again {behaviour} {weight}")).await?;
            if kept.is_empty() { Ok(()) } else { Err(kept) }
        })
    }

    fn has_origins(&self) -> bool {
        true
    }
}

/// The names of the checks, one in each line.
#[wasm_bindgen]
#[must_use]
pub fn names() -> String {
    NAMES.join("\n")
}

/// Runs one check. Throws the reason if it fails.
#[wasm_bindgen]
pub async fn check(
    name: String,
    registry: String,
    refused: String,
    ask: Function,
) -> Result<(), JsValue> {
    let site = Browser {
        registry,
        refused,
        ask,
    };
    let ended = fetch_cases::run(&name, &site).await;
    ended.map_err(|reason| wasm_bindgen::JsError::new(&reason).into())
}
