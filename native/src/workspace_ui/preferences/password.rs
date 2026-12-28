//! The secret and the master prompt live outside the editable / exportable draft.
use super::*;
use auraterm_native::ssh::{PasswordError, PasswordSource};
use zeroize::Zeroizing;

#[derive(Debug, PartialEq, Eq)]
enum Reveal {
    Wait,
    Show,
    Discard,
}

const FOCUS_GRACE: Duration = Duration::from_secs(2);
const INACTIVE: &str = "Window inactive. Verify again to view the password.";

fn reveal_step(active: bool, device: bool, elapsed: Duration) -> Reveal {
    if elapsed >= FOCUS_GRACE {
        Reveal::Discard
    } else if active {
        Reveal::Show
    } else if device {
        Reveal::Wait
    } else {
        Reveal::Discard
    }
}

pub(super) struct VerifiedPassword {
    value: Zeroizing<String>,
    message: Option<&'static str>,
    verified: Instant,
}

#[derive(Default)]
pub(super) enum Password {
    #[default]
    Hidden,
    Checking {
        _task: gpui::Task<()>,
    },
    WaitingForFocus {
        pending: VerifiedPassword,
        _activation: Subscription,
        _timeout: gpui::Task<()>,
    },
    Master(PasswordSource, Entity<Field>),
    Visible {
        value: Zeroizing<String>,
        _timeout: gpui::Task<()>,
        _blur: Subscription,
    },
}

impl Password {
    fn take_pending(&mut self) -> Option<VerifiedPassword> {
        if !matches!(self, Self::WaitingForFocus { .. }) {
            return None;
        }
        match std::mem::take(self) {
            Self::WaitingForFocus { pending, .. } => Some(pending),
            _ => unreachable!(),
        }
    }
}

fn saved_route(draft: &Value, saved: &Value) -> Option<Route> {
    if draft["id"] != saved["id"]
        || draft["protocol"].as_str().unwrap_or("ssh") != "ssh"
        || [
            "host",
            "port",
            "user",
            "hostFingerprint",
            "authType",
            "jumpHosts",
            "sshConfig",
        ]
        .iter()
        .any(|k| draft[*k] != saved[*k])
    {
        return None;
    }
    Route::from_config(manager::session(saved)).ok()
}

impl Dialog {
    pub(super) fn view_password(
        &mut self,
        ui: &Ui,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) -> Result<(), &'static str> {
        let unavailable = "Save this SSH bookmark before viewing its password";
        let draft = self.books().get(self.selected).ok_or(unavailable)?;
        let id = draft["id"].as_str().ok_or(unavailable)?;
        let login = ui.bookmark_login(id, false).ok_or(unavailable)?;
        let saved = ui
            .profile
            .bookmarks
            .iter()
            .find(|b| b["id"] == id)
            .ok_or(unavailable)?;
        let route = saved_route(draft, saved).ok_or(unavailable)?;
        let master = match &self.password {
            Password::Master(source, f) => {
                Some((*source, Zeroizing::new(f.update(cx, |f, _| f.take_text()))))
            }
            _ => None,
        };
        let attempt = master.as_ref().map(|(source, _)| *source);
        let lang = Language::from_settings(&ui.profile.settings);
        let reason = lang.tr("View the saved SSH password").to_owned();
        self.focus.focus(w);
        let task = cx.spawn_in(w, async move |view, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let supplied = master.as_ref().map(|(source, p)| (*source, p.as_str()));
                    login
                        .view_password(&route, supplied, &reason)
                        .map(|(value, message)| VerifiedPassword {
                            value,
                            message,
                            verified: Instant::now(),
                        })
                })
                .await;
            let _ = view.update_in(cx, |desktop, w, cx| {
                if let Some(dialog) = desktop.ui.preferences.as_mut()
                    && matches!(dialog.password, Password::Checking { .. })
                {
                    dialog.finish_password(result, attempt, w, cx);
                    cx.notify();
                }
            });
        });
        self.password = Password::Checking { _task: task };
        Ok(())
    }
    fn finish_password(
        &mut self,
        result: Result<VerifiedPassword, PasswordError>,
        attempt: Option<PasswordSource>,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        self.password = Password::Hidden;
        match result {
            Ok(verified) => self.reveal_password(verified, attempt.is_none(), w, cx),
            Err(PasswordError::MasterRequired(source)) => {
                if !w.is_window_active() {
                    self.message = INACTIVE.into();
                    return;
                }
                let input = field(String::new(), true, cx);
                input.read(cx).focus.focus(w);
                self.password = Password::Master(source, input);
                if attempt == Some(source) {
                    self.message = "Could not unlock credentials".into();
                }
            }
            Err(e) => {
                self.message = match e {
                    PasswordError::Missing => "No saved SSH password for this target",
                    PasswordError::DeviceDenied => "Device authentication cancelled or failed",
                    PasswordError::DeviceUnsupported => "Viewing a device-only password requires macOS or master password protection",
                    _ => "Check the saved SSH host and fingerprint",
                }.into();
            }
        }
    }

    fn reveal_password(
        &mut self,
        pending: VerifiedPassword,
        device: bool,
        w: &mut Window,
        cx: &mut Context<Desktop>,
    ) {
        match reveal_step(w.is_window_active(), device, pending.verified.elapsed()) {
            Reveal::Wait => {
                // LocalAuthentication can reply before macOS restores the key window.
                // Leaving this state drops the secret, observer and timer together.
                let activation = cx.observe_window_activation(w, |desktop, w, cx| {
                    if w.is_window_active()
                        && let Some(d) = desktop.ui.preferences.as_mut()
                        && let Some(pending) = d.password.take_pending()
                    {
                        d.reveal_password(pending, true, w, cx);
                        cx.notify();
                    }
                });
                let timeout = cx.spawn(async move |view, cx| {
                    Timer::after(FOCUS_GRACE).await;
                    let _ = view.update(cx, |desktop, cx| {
                        if let Some(d) = desktop.ui.preferences.as_mut()
                            && matches!(d.password, Password::WaitingForFocus { .. })
                        {
                            d.password = Password::Hidden;
                            d.message = INACTIVE.into();
                            cx.notify();
                        }
                    });
                });
                self.password = Password::WaitingForFocus {
                    pending,
                    _activation: activation,
                    _timeout: timeout,
                };
            }
            Reveal::Discard => self.message = INACTIVE.into(),
            Reveal::Show => {
                self.message = pending.message.unwrap_or_default().into();
                let timeout = cx.spawn(async move |view, cx| {
                    Timer::after(Duration::from_secs(15)).await;
                    let _ = view.update(cx, |desktop, cx| desktop.hide_password(cx));
                });
                let blur = cx.observe_window_activation(w, |desktop, w, cx| {
                    if !w.is_window_active() {
                        desktop.hide_password(cx);
                    }
                });
                self.password = Password::Visible {
                    value: pending.value,
                    _timeout: timeout,
                    _blur: blur,
                };
            }
        }
    }
}

impl Desktop {
    pub(super) fn hide_password(&mut self, cx: &mut Context<Self>) {
        if let Some(dialog) = self.ui.preferences.as_mut() {
            dialog.password = Password::Hidden;
            cx.notify();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_success_can_precede_window_activation() {
        assert_eq!(reveal_step(true, true, Duration::ZERO), Reveal::Show);
        assert_eq!(reveal_step(false, true, Duration::ZERO), Reveal::Wait);
        assert_eq!(
            reveal_step(true, true, Duration::from_millis(250)),
            Reveal::Show
        );
        assert_eq!(reveal_step(false, false, Duration::ZERO), Reveal::Discard);
        assert_eq!(
            reveal_step(true, true, Duration::from_secs(3)),
            Reveal::Discard
        );
    }

    #[test]
    fn pending_password_is_single_use_and_does_not_survive_cancellation() {
        let waiting = || Password::WaitingForFocus {
            pending: VerifiedPassword {
                value: Zeroizing::new("fixture".to_owned()),
                message: None,
                verified: Instant::now(),
            },
            _activation: Subscription::new(|| {}),
            _timeout: gpui::Task::ready(()),
        };
        let mut state = waiting();
        assert!(state.take_pending().is_some());
        assert!(state.take_pending().is_none());
        let mut state = waiting();
        drop(std::mem::take(&mut state));
        assert!(state.take_pending().is_none());
        state = Password::Checking {
            _task: gpui::Task::ready(()),
        };
        assert!(state.take_pending().is_none());
        assert!(matches!(state, Password::Checking { .. }));
    }

    #[test]
    fn reveal_rejects_unsaved_destinations_and_copies() {
        let saved =
            json!({"id":"one","protocol":"ssh","host":"example.test","user":"dev","port":22});
        assert!(saved_route(&saved, &saved).is_some());
        for key in [
            "id",
            "protocol",
            "host",
            "user",
            "port",
            "hostFingerprint",
            "authType",
            "jumpHosts",
            "sshConfig",
        ] {
            let mut draft = saved.clone();
            draft[key] = json!("changed");
            assert!(saved_route(&draft, &saved).is_none());
        }
    }
}
