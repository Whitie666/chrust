//! CEF callbacks. Each one turns a CEF notification into an [`EngineEvent`].

use std::sync::Arc;

use cef::*;
use chrust_engine::EngineEvent;

use crate::Shared;

/// Chromium's "the load was cancelled" error, such as when a download starts
/// or the user navigates away. Not worth showing.
const ERR_ABORTED: i32 = -3;

wrap_app! {
    pub(crate) struct ChrustApp {
        shared: Arc<Shared>,
        switches: Arc<Vec<(String, Option<String>)>>,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            // Only the browser process: Chromium passes the switches that
            // matter on to the processes it starts.
            let is_browser = process_type.is_none_or(|t| t.to_string().is_empty());
            let Some(command_line) = command_line.filter(|_| is_browser) else {
                return;
            };
            for (name, value) in self.switches.iter() {
                let name = CefString::from(name.as_str());
                if command_line.has_switch(Some(&name)) != 0 {
                    continue; // a switch given by hand wins
                }
                match value {
                    Some(value) => command_line
                        .append_switch_with_value(Some(&name), Some(&CefString::from(value.as_str()))),
                    None => command_line.append_switch(Some(&name)),
                }
            }
        }

        fn browser_process_handler(&self) -> Option<BrowserProcessHandler> {
            Some(ChrustBrowserProcessHandler::new(self.shared.clone()))
        }
    }
}

wrap_browser_process_handler! {
    struct ChrustBrowserProcessHandler {
        shared: Arc<Shared>,
    }

    impl BrowserProcessHandler {
        fn on_schedule_message_pump_work(&self, delay_ms: i64) {
            let delay = std::time::Duration::from_millis(delay_ms.max(0).unsigned_abs());
            let at = std::time::Instant::now() + delay;
            {
                let mut inner = self.shared.lock();
                inner.pump_at = Some(inner.pump_at.map_or(at, |old| old.min(at)));
            }
            self.shared.wake();
        }
    }
}

wrap_client! {
    pub(crate) struct ChrustClient {
        shared: Arc<Shared>,
    }

    impl Client {
        fn display_handler(&self) -> Option<DisplayHandler> {
            Some(ChrustDisplayHandler::new(self.shared.clone()))
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(ChrustLifeSpanHandler::new(self.shared.clone()))
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(ChrustLoadHandler::new(self.shared.clone()))
        }

        fn keyboard_handler(&self) -> Option<KeyboardHandler> {
            Some(ChrustKeyboardHandler::new(self.shared.clone()))
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(ChrustRequestHandler::new(self.shared.clone()))
        }
    }
}

wrap_request_handler! {
    struct ChrustRequestHandler {
        shared: Arc<Shared>,
    }

    impl RequestHandler {
        fn on_render_process_terminated(
            &self,
            browser: Option<&mut Browser>,
            _status: TerminationStatus,
            error_code: ::std::os::raw::c_int,
            _error_string: Option<&CefString>,
        ) {
            if let Some(view) = self.shared.view_for(browser) {
                tracing::warn!(?view, error_code, "page process stopped");
                self.shared.push(EngineEvent::Crashed { view });
            }
        }
    }
}

fn is_main(frame: Option<&mut Frame>) -> bool {
    frame.is_some_and(|f| f.is_main() == 1)
}

fn text(s: Option<&CefString>) -> String {
    s.map(CefString::to_string).unwrap_or_default()
}

wrap_display_handler! {
    struct ChrustDisplayHandler {
        shared: Arc<Shared>,
    }

    impl DisplayHandler {
        fn on_address_change(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            url: Option<&CefString>,
        ) {
            if !is_main(frame) {
                return;
            }
            if let Some(view) = self.shared.view_for(browser) {
                self.shared.push(EngineEvent::AddressChanged { view, url: text(url) });
            }
        }

        fn on_title_change(&self, browser: Option<&mut Browser>, title: Option<&CefString>) {
            if let Some(view) = self.shared.view_for(browser) {
                self.shared.push(EngineEvent::TitleChanged { view, title: text(title) });
            }
        }
    }
}

wrap_load_handler! {
    struct ChrustLoadHandler {
        shared: Arc<Shared>,
    }

    impl LoadHandler {
        fn on_loading_state_change(
            &self,
            browser: Option<&mut Browser>,
            is_loading: ::std::os::raw::c_int,
            can_go_back: ::std::os::raw::c_int,
            can_go_forward: ::std::os::raw::c_int,
        ) {
            if let Some(view) = self.shared.view_for(browser) {
                self.shared.push(EngineEvent::LoadingStateChanged {
                    view,
                    is_loading: is_loading != 0,
                    can_go_back: can_go_back != 0,
                    can_go_forward: can_go_forward != 0,
                });
            }
        }

        fn on_load_error(
            &self,
            browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            error_text: Option<&CefString>,
            failed_url: Option<&CefString>,
        ) {
            let code = sys::cef_errorcode_t::from(error_code) as i32;
            if code == ERR_ABORTED || !is_main(frame) {
                return;
            }
            if let Some(view) = self.shared.view_for(browser) {
                self.shared.push(EngineEvent::LoadFailed {
                    view,
                    url: text(failed_url),
                    code,
                    message: text(error_text),
                });
            }
        }
    }
}

wrap_life_span_handler! {
    struct ChrustLifeSpanHandler {
        shared: Arc<Shared>,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: ::std::os::raw::c_int,
            target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            target_disposition: WindowOpenDisposition,
            _user_gesture: ::std::os::raw::c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut ::std::os::raw::c_int>,
        ) -> ::std::os::raw::c_int {
            let foreground = match target_disposition {
                WindowOpenDisposition::NEW_FOREGROUND_TAB
                | WindowOpenDisposition::NEW_WINDOW
                | WindowOpenDisposition::SINGLETON_TAB => true,
                WindowOpenDisposition::NEW_BACKGROUND_TAB => false,
                // Real popups (window.open with a size, sign-in dialogs) keep
                // their own window so `window.opener` keeps working.
                _ => return 0,
            };
            let Some(opener) = self.shared.view_for(browser) else {
                return 0;
            };
            self.shared.push(EngineEvent::OpenInNewTab {
                opener,
                url: text(target_url),
                foreground,
            });
            // Cancel CEF's own popup; Chrust opens a tab instead.
            1
        }

        fn do_close(&self, browser: Option<&mut Browser>) -> ::std::os::raw::c_int {
            let Some(browser) = browser else {
                return 0;
            };
            let id = browser.identifier();
            if !self.shared.lock().views.contains_key(&id) {
                // A popup window: let CEF close it normally.
                return 0;
            }
            // A tab: returning 0 would make CEF close Chrust's main window.
            // Destroy the tab's child window ourselves instead.
            if let Some(host) = browser.host() {
                crate::native::destroy(host.window_handle());
            }
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            // Popups get their own top-level windows; only tabs are views.
            if let Some(browser) = browser.filter(|b| b.is_popup() == 0) {
                self.shared.on_browser_created(browser);
            }
        }

        fn on_before_close(&self, browser: Option<&mut Browser>) {
            let Some(browser) = browser else {
                return;
            };
            self.shared.on_browser_closed(browser);
        }
    }
}

/// The native event type CEF passes to keyboard callbacks differs by
/// platform, so the handler is declared once per platform.
macro_rules! keyboard_handler {
    ($os_event:ty) => {
        wrap_keyboard_handler! {
            struct ChrustKeyboardHandler {
                shared: Arc<Shared>,
            }

            impl KeyboardHandler {
                fn on_pre_key_event(
                    &self,
                    browser: Option<&mut Browser>,
                    event: Option<&KeyEvent>,
                    _os_event: $os_event,
                    _is_keyboard_shortcut: Option<&mut ::std::os::raw::c_int>,
                ) -> ::std::os::raw::c_int {
                    pre_key_event(&self.shared, browser, event)
                }
            }
        }
    };
}

#[cfg(target_os = "windows")]
keyboard_handler!(Option<&mut sys::MSG>);
#[cfg(target_os = "linux")]
keyboard_handler!(Option<&mut sys::XEvent>);
#[cfg(target_os = "macos")]
keyboard_handler!(*mut u8);

/// Takes key chords the shell handles (Ctrl+T, Ctrl+L, ...) away from the
/// page. Returns 1 when the page must not see the key.
fn pre_key_event(
    shared: &Shared,
    browser: Option<&mut Browser>,
    event: Option<&KeyEvent>,
) -> ::std::os::raw::c_int {
    let Some(chord) = event.and_then(crate::keys::chord_from_event) else {
        return 0;
    };
    if !shared.lock().shortcuts.contains(&chord) {
        return 0;
    }
    let Some(view) = shared.view_for(browser) else {
        return 0;
    };
    shared.push(EngineEvent::Shortcut { view, chord });
    1
}
