//! Pausing and resuming pages through the DevTools protocol, which CEF
//! exposes in-process without opening a debugging port.
//!
//! Pausing is the web's "frozen" lifecycle state (what Chrome does to
//! background tabs): scripts, timers and fetches stop, the page stays in
//! memory and shows again at once. Before pausing, a small script checks
//! whether the page is playing sound or video; such pages are left alone.

use std::sync::Arc;

use cef::*;
use chrust_engine::{EngineEvent, ViewId};
use serde_json::{Value, json};

use crate::Shared;

/// What a DevTools call was for, so its answer can be acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Purpose {
    MediaCheck,
    Freeze,
    Unfreeze,
}

/// True when the page, or a same-origin frame in it, is playing audible
/// media, is in picture-in-picture, or is capturing camera or microphone.
/// Cross-origin frames can't be inspected; their media is missed.
const MEDIA_CHECK: &str = r#"(() => {
  const audible = (doc) => {
    if (doc.pictureInPictureElement) return true;
    for (const m of doc.querySelectorAll('video, audio')) {
      if (!m.paused && !m.ended && (!m.muted && m.volume > 0 || m.srcObject)) return true;
    }
    for (const f of doc.querySelectorAll('iframe')) {
      try { if (f.contentDocument && audible(f.contentDocument)) return true; } catch (e) {}
    }
    return false;
  };
  try { return audible(document); } catch (e) { return true; }
})()"#;

/// Starts pausing a view: checks for media first, then freezes.
pub(crate) fn freeze(shared: &Arc<Shared>, view: ViewId) {
    send(
        shared,
        view,
        "Runtime.evaluate",
        json!({ "expression": MEDIA_CHECK, "returnByValue": true }),
        Purpose::MediaCheck,
    );
}

pub(crate) fn unfreeze(shared: &Arc<Shared>, view: ViewId) {
    send(
        shared,
        view,
        "Page.setWebLifecycleState",
        json!({ "state": "active" }),
        Purpose::Unfreeze,
    );
}

/// Queues a DevTools call. CEF only takes them on its UI thread, so the
/// call is posted there.
fn send(shared: &Arc<Shared>, view: ViewId, method: &str, params: Value, purpose: Purpose) {
    let id = {
        let mut inner = shared.lock();
        inner.next_devtools_id += 1;
        let id = inner.next_devtools_id;
        inner.devtools_pending.insert(id, (view, purpose));
        id
    };
    let message = json!({ "id": id, "method": method, "params": params }).to_string();
    let mut task = SendTask::new(shared.clone(), view, id, message);
    if post_task(ThreadId::UI, Some(&mut task)) == 0 {
        failed(shared, id);
    }
}

wrap_task! {
    struct SendTask {
        shared: Arc<Shared>,
        view: ViewId,
        id: i32,
        message: String,
    }

    impl Task {
        fn execute(&self) {
            let host = {
                let inner = self.shared.lock();
                inner.browsers.get(&self.view).and_then(|b| b.0.host())
            };
            let Some(host) = host else {
                failed(&self.shared, self.id);
                return;
            };
            let registered = self.shared.lock().devtools_observers.contains_key(&self.view);
            if !registered {
                let mut observer = DevToolsObserver::new(self.shared.clone());
                if let Some(registration) = host.add_dev_tools_message_observer(Some(&mut observer)) {
                    self.shared
                        .lock()
                        .devtools_observers
                        .insert(self.view, crate::SendRegistration(registration));
                }
            }
            if host.send_dev_tools_message(Some(self.message.as_bytes())) == 0 {
                failed(&self.shared, self.id);
            }
        }
    }
}

wrap_dev_tools_message_observer! {
    struct DevToolsObserver {
        shared: Arc<Shared>,
    }

    impl DevToolsMessageObserver {
        fn on_dev_tools_method_result(
            &self,
            _browser: Option<&mut Browser>,
            message_id: ::std::os::raw::c_int,
            success: ::std::os::raw::c_int,
            result: Option<&[u8]>,
        ) {
            on_result(&self.shared, message_id, success != 0, result);
        }
    }
}

fn on_result(shared: &Arc<Shared>, id: i32, success: bool, result: Option<&[u8]>) {
    let Some((view, purpose)) = shared.lock().devtools_pending.remove(&id) else {
        return; // another observer's message, or one we already gave up on
    };
    match purpose {
        Purpose::MediaCheck => {
            if success && !is_true(result) {
                send(
                    shared,
                    view,
                    "Page.setWebLifecycleState",
                    json!({ "state": "frozen" }),
                    Purpose::Freeze,
                );
            } else {
                shared.push(EngineEvent::FreezeResult {
                    view,
                    frozen: false,
                });
            }
        }
        Purpose::Freeze => shared.push(EngineEvent::FreezeResult {
            view,
            frozen: success,
        }),
        Purpose::Unfreeze => {
            if !success {
                tracing::warn!(?view, "could not resume a paused page");
            }
        }
    }
}

/// A call that never reached the page.
fn failed(shared: &Arc<Shared>, id: i32) {
    let Some((view, purpose)) = shared.lock().devtools_pending.remove(&id) else {
        return;
    };
    if purpose != Purpose::Unfreeze {
        shared.push(EngineEvent::FreezeResult {
            view,
            frozen: false,
        });
    }
}

/// Whether a `Runtime.evaluate` result is the boolean `true`. Anything
/// unexpected counts as true, so a page is never paused by mistake.
fn is_true(result: Option<&[u8]>) -> bool {
    let Some(value) = result.and_then(|r| serde_json::from_slice::<Value>(r).ok()) else {
        return true;
    };
    value.pointer("/result/value") != Some(&Value::Bool(false))
}

#[cfg(test)]
mod tests {
    use super::is_true;

    #[test]
    fn only_a_clear_false_allows_pausing() {
        let r = |s: &str| is_true(Some(s.as_bytes()));
        assert!(!r(r#"{"result":{"type":"boolean","value":false}}"#));
        assert!(r(r#"{"result":{"type":"boolean","value":true}}"#));
        assert!(r(r#"{"exceptionDetails":{}}"#));
        assert!(r("not json"));
        assert!(is_true(None));
    }
}
