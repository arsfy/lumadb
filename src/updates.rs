//! Update checks never install anything. Download and restart require separate user actions.
use super::*;
use anyhow::{Result, ensure};
pub(super) use feed::UpdateChannel;
use feed::{CheckResult, PackageKind, Update};
use std::{sync::atomic::AtomicU64, time::Duration};
use tokio_util::sync::CancellationToken;

mod feed;
mod install;
mod view;

pub(super) const PAGE: usize = 5;
const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Options {
    pub automatic: bool,
    pub channel: UpdateChannel,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            automatic: true,
            channel: UpdateChannel::default(),
        }
    }
}

#[derive(Clone)]
pub(super) enum Cmd {
    Automatic,
    Channel(UpdateChannel),
    Show,
    Close,
    Primary,
    CancelDownload,
    Releases,
    CopyVersion,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Checking,
    Current,
    Unavailable(String),
    Available,
    Downloading(CancellationToken, Arc<AtomicU64>),
    Ready(tempfile::TempDir, PathBuf),
    Installing,
    Opened,
}

#[derive(Default)]
pub(super) struct Manager {
    phase: Phase,
    release: Option<Update>,
    error: Option<String>,
    pending: bool,
    parent: Option<Dialog>,
    dismissed: Option<String>,
}

impl Manager {
    pub(super) fn has_offer(&self) -> bool {
        self.release.is_some() || matches!(self.phase, Phase::Unavailable(_))
    }

    fn busy(&self) -> bool {
        matches!(
            self.phase,
            Phase::Checking | Phase::Downloading(..) | Phase::Installing
        )
    }

    fn version(&self) -> Option<&str> {
        match &self.phase {
            Phase::Unavailable(v) => Some(v),
            _ => self.release.as_ref().map(|r| r.version.as_str()),
        }
    }
}

pub(super) struct Handoff {
    ack: Option<PathBuf>,
    rollback: Option<PathBuf>,
}

impl Handoff {
    // Called once before the GUI and database runtimes start. Do not pass these to child processes.
    pub(super) fn take() -> Self {
        let take = |key| {
            let value = std::env::var_os(key)?;
            // SAFETY: main is still single-threaded here.
            unsafe { std::env::remove_var(key) };
            Some(PathBuf::from(value))
        };
        Self {
            ack: take("LUMADB_UPDATE_ACK"),
            rollback: take("LUMADB_UPDATE_ROLLBACK"),
        }
    }
}

impl Workspace {
    pub(super) fn start_updates(&mut self, handoff: Handoff, w: &mut Window, cx: &mut Cx) {
        if let Some(path) = handoff.ack
            && path.file_name().is_some_and(|n| n == "started")
            && path
                .parent()
                .and_then(|p| p.file_name())
                .is_some_and(|n| n.to_string_lossy().starts_with(".lumadb-update-"))
        {
            w.on_next_frame(move |_, _| {
                let _ = std::fs::File::create_new(path);
            });
        }
        if let Some(stage) = handoff.rollback {
            self.updates.error = Some(format!(
                "The update failed to start. Your previous version was restored. Logs in {}",
                stage.display()
            ));
            self.updates.pending = true;
        }
        // Let the initial workspace restore finish before making a network request.
        cx.spawn(async move |view, cx| {
            let mut delay = Duration::from_secs(5);
            loop {
                cx.background_executor().timer(delay).await;
                delay = Duration::from_secs(6 * 3600);
                if view
                    .update(cx, |s, cx| {
                        if s.settings.updates.automatic
                            && !s.update_dialog_open()
                            && !s.updates.pending
                            && s.store.error.is_none()
                        {
                            s.check_updates(false, cx);
                        }
                    })
                    .is_err()
                {
                    break;
                }
            }
        })
        .detach();
    }

    pub(super) fn update_dialog_open(&self) -> bool {
        matches!(
            self.dialog.as_ref().map(|d| &d.kind),
            Some(Form::SoftwareUpdate)
        )
    }

    pub(super) fn offer_update(&mut self, w: &Window) {
        if self.updates.pending
            && self.dialog.is_none()
            && self.menu.is_none()
            && self.edit.is_none()
            && self.drag.is_none()
            && self.completion.is_none()
            && self.busy.is_none()
            && self.queries.is_empty()
            && self.focus.is_focused(w)
        {
            self.updates.pending = false;
            self.closing_dialog = None;
            self.dialog = Some(Self::software_dialog());
        }
    }

    fn software_dialog() -> Dialog {
        Dialog::new(Form::SoftwareUpdate, "Software Update", "")
    }

    fn open_update(&mut self, w: &mut Window, cx: &mut Cx) {
        self.updates.pending = false;
        self.updates.parent = self.dialog.take();
        self.show_dialog(Self::software_dialog(), w, cx);
    }

    pub(super) fn update_action(&mut self, cmd: Cmd, w: &mut Window, cx: &mut Cx) {
        match cmd {
            Cmd::Automatic => {
                self.settings.updates.automatic = !self.settings.updates.automatic;
                self.updates.pending = false;
                self.persist(cx);
            }
            Cmd::Channel(channel)
                if !self.updates.busy() && channel != self.settings.updates.channel =>
            {
                self.settings.updates.channel = channel;
                self.updates = Manager::default();
                self.persist(cx);
            }
            Cmd::Show if !self.update_dialog_open() => {
                self.open_update(w, cx);
                if !self.updates.has_offer() {
                    self.check_updates(true, cx);
                }
            }
            Cmd::Close if !matches!(self.updates.phase, Phase::Installing) => {
                self.updates.dismissed = self.updates.version().map(str::to_owned);
                if let Some(parent) = self.updates.parent.take() {
                    self.dialog = Some(parent);
                } else {
                    self.dismiss_dialog(cx);
                }
                self.focus.focus(w, cx);
            }
            Cmd::Primary => match self.updates.phase {
                Phase::Available => self.download_update(cx),
                Phase::Ready(..) => self.install_update(cx),
                Phase::Idle => self.check_updates(true, cx),
                Phase::Unavailable(_) => self.update_action(Cmd::Releases, w, cx),
                Phase::Opened | Phase::Current => self.update_action(Cmd::Close, w, cx),
                _ => {}
            },
            Cmd::CancelDownload => {
                if let Phase::Downloading(token, _) = &self.updates.phase {
                    token.cancel();
                }
            }
            Cmd::Releases => {
                let url = self.updates.release.as_ref().map_or_else(
                    || format!("{}/releases", feed::REPOSITORY_URL),
                    |u| u.release_url.clone(),
                );
                cx.open_url(&url);
            }
            Cmd::CopyVersion => {
                cx.write_to_clipboard(ClipboardItem::new_string(view::build_info()));
                self.toast("Copied version information", cx);
            }
            _ => {}
        }
    }

    fn check_updates(&mut self, manual: bool, cx: &mut Cx) {
        if self.updates.busy() || matches!(self.updates.phase, Phase::Ready(..) | Phase::Opened) {
            return;
        }
        self.updates.phase = Phase::Checking;
        self.updates.error = None;
        let channel = self.settings.updates.channel;
        let task = IO.spawn(async move {
            feed::check(
                feed::DEFAULT_RELEASES_URL,
                channel,
                VERSION,
                &feed::platform_key(),
                PackageKind::current(),
                feed::PUBLIC_KEY,
            )
            .await
        });
        cx.spawn(async move |view, cx| {
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update(cx, |s, cx| {
                s.finish_check(result, manual);
                cx.notify();
            });
        })
        .detach();
    }

    fn finish_check(&mut self, result: Result<CheckResult>, manual: bool) {
        let dialog_open = self.update_dialog_open();
        let state = &mut self.updates;
        if result.is_ok() {
            state.release = None;
        }
        state.phase = match result {
            Ok(CheckResult::UpToDate) => Phase::Current,
            Ok(CheckResult::Available(u)) => {
                state.release = Some(u);
                Phase::Available
            }
            Ok(CheckResult::Unavailable(v)) => Phase::Unavailable(v),
            Err(e) => {
                state.error = Some(format!("Could not check for updates. {e}"));
                if state.release.is_some() {
                    Phase::Available
                } else {
                    Phase::Idle
                }
            }
        };
        state.pending = !manual
            && self.settings.updates.automatic
            && state.error.is_none()
            && state
                .version()
                .is_some_and(|v| Some(v) != state.dismissed.as_deref())
            && !dialog_open;
    }

    fn download_update(&mut self, cx: &mut Cx) {
        let Some(release) = self.updates.release.as_ref() else {
            return;
        };
        let asset = release.asset.clone();
        let cancel = CancellationToken::new();
        let received = Arc::new(AtomicU64::new(0));
        self.updates.error = None;
        self.updates.phase = Phase::Downloading(cancel.clone(), received.clone());
        let token = cancel.clone();
        let task = IO.spawn(async move {
            let dir = tempfile::Builder::new()
                .prefix("lumadb-download-")
                .tempdir()?;
            let path = feed::download(&asset, dir.path(), &token, |n, _| {
                received.store(n, Ordering::Relaxed)
            })
            .await?;
            anyhow::Ok((dir, path))
        });
        cx.spawn(async move |view, cx| {
            while !task.is_finished() {
                cx.background_executor()
                    .timer(Duration::from_millis(100))
                    .await;
                if view
                    .update(cx, |s, cx| {
                        if s.update_dialog_open() {
                            cx.notify();
                        }
                    })
                    .is_err()
                {
                    cancel.cancel();
                    return;
                }
            }
            let result = task.await.map_err(anyhow::Error::from).and_then(|r| r);
            let _ = view.update(cx, |s, cx| {
                s.updates.phase = match result {
                    _ if cancel.is_cancelled() => Phase::Available,
                    Ok((dir, path)) => Phase::Ready(dir, path),
                    Err(e) => {
                        s.updates.error = Some(format!("Download failed. {e}"));
                        Phase::Available
                    }
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn can_restart(&self, cx: &App) -> Result<()> {
        ensure!(
            self.busy.is_none() && self.queries.is_empty(),
            "Wait for database operations to finish before updating."
        );
        ensure!(
            !self.sessions.values().any(|s| s.transaction)
                && !self.tabs.iter().any(|t| t.private_transaction),
            "Commit or roll back open transactions before updating."
        );
        ensure!(
            self.edit.is_none()
                && !self.tabs.iter().any(|t| t.pending_rows()
                    || t.table.as_deref() == Some("")
                    || t.designer.as_ref().is_some_and(|d| d.dirty(cx))),
            "Apply or discard pending table changes before updating."
        );
        ensure!(
            !self.tabs.iter().any(|t| t.assistant.is_some()),
            "Close the SQL Assistant before updating."
        );
        if let Some(d) = &self.updates.parent {
            let ai = &self.settings.ai;
            ensure!(
                d.option == ai.enabled
                    && d.val(ai::ENDPOINT, cx) == ai.endpoint
                    && d.val(ai::KEY, cx) == ai.key
                    && d.val(ai::MODEL, cx) == ai.model,
                "Save or discard your AI settings before updating."
            );
        }
        Ok(())
    }

    fn install_update(&mut self, cx: &mut Cx) {
        if let Err(e) = self.can_restart(cx) {
            self.updates.error = Some(e.to_string());
            return;
        }
        let Some(update) = self.updates.release.clone() else {
            return;
        };
        let Phase::Ready(dir, path) = std::mem::replace(&mut self.updates.phase, Phase::Installing)
        else {
            unreachable!()
        };
        self.updates.error = None;
        let task = cx.background_executor().spawn(async move {
            let result = match update.asset.kind {
                PackageKind::Deb | PackageKind::WindowsInstaller => {
                    feed::verify_download(&path, &update.asset).map(|_| None)
                }
                _ => {
                    install::prepare(&update, &path, install::running_bundle().as_deref()).map(Some)
                }
            };
            (dir, path, result)
        });
        cx.spawn(async move |view, cx| {
            let (dir, path, result) = task.await;
            let _ = view.update(cx, |s, cx| {
                let outcome = result.and_then(|prepared| {
                    s.can_restart(cx)?;
                    s.save_before_update(cx)?;
                    if let Some(prepared) = prepared {
                        prepared.start()?;
                        cx.quit();
                    } else {
                        cx.open_with_system(&path);
                        let _ = dir.keep();
                        s.updates.phase = Phase::Opened;
                    }
                    Ok(())
                });
                if let Err(e) = outcome {
                    s.updates.error = Some(format!("Could not install the update. {e}"));
                    s.updates.phase = Phase::Available;
                }
                cx.notify();
            });
        })
        .detach();
    }
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::{CheckResult, PackageKind, Phase, Update, UpdateChannel, feed};
    use crate::tests::{click_control, perform};
    use crate::{Action::Preferences, Workspace};
    use gpui::{TestAppContext, VisualTestContext};
    use std::path::PathBuf;

    fn available(version: &str) -> CheckResult {
        CheckResult::Available(Update {
            version: version.into(),
            channel: UpdateChannel::Stable,
            notes: "New features\n".repeat(100),
            release_url: feed::REPOSITORY_URL.into(),
            asset: feed::Asset {
                name: "test.zip".into(),
                kind: PackageKind::MacApp,
                url: String::new(),
                sha256: String::new(),
                size: 12000000,
            },
        })
    }

    #[gpui::test]
    fn about_preserves_preferences_and_blocks_restart_with_a_draft(root: &mut TestAppContext) {
        let (view, cx) = root.add_window_view(Workspace::with_fixtures);
        cx.run_until_parked();
        perform(&view, cx, Preferences);
        click_control(cx, "pref-4");
        click_control(cx, "ai-enabled");
        click_control(cx, "pref-5");
        click_control(cx, "automatic-updates");
        click_control(cx, "channel-Preview");
        cx.update(|_, cx| {
            view.update(cx, |s, cx| {
                assert!(!s.settings.updates.automatic);
                assert_eq!(s.settings.updates.channel, UpdateChannel::Preview);
                s.finish_check(Ok(available("1.0.0")), false);
                assert!(!s.updates.pending);
                s.updates.phase = Phase::Ready(tempfile::tempdir().unwrap(), PathBuf::new());
                cx.notify();
            })
        });
        cx.run_until_parked();
        click_control(cx, "check-updates");
        click_control(cx, "update-primary");
        assert!(cx.debug_bounds("update-error").is_some());
        click_control(cx, "update-later");
        cx.update(|_, cx| {
            let d = view.read(cx).dialog.as_ref().unwrap();
            assert!(d.option);
            assert_eq!(d.page, super::PAGE);
        });
    }

    #[gpui::test]
    fn auto_update_waits_for_dialog_and_remembers_later(root: &mut TestAppContext) {
        let (view, cx) = root.add_window_view(Workspace::with_fixtures);
        cx.run_until_parked();
        perform(&view, cx, Preferences);
        let discover = |cx: &mut VisualTestContext, version| {
            cx.update(|_, cx| {
                view.update(cx, |s, cx| {
                    s.finish_check(Ok(available(version)), false);
                    cx.notify();
                })
            });
            cx.run_until_parked();
        };
        discover(cx, "1.0.0");
        assert!(cx.debug_bounds("prefs-close").is_some());
        click_control(cx, "prefs-close");
        assert!(cx.debug_bounds("update-dialog").is_some());
        click_control(cx, "update-later");
        discover(cx, "1.0.0");
        cx.update(|_, cx| assert!(view.read(cx).dialog.is_none()));
        click_control(cx, "software-update");
        click_control(cx, "update-later");
        discover(cx, "1.1.0");
        cx.update(|_, cx| assert!(view.read(cx).update_dialog_open()));
    }
}
