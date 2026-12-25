use super::*;
use dialogs::{box_view, footer, heading, muted, secondary};

fn build() -> String {
    let commit = option_env!("LUMADB_BUILD_COMMIT").unwrap_or("local");
    format!(
        "Version {VERSION} · {} · {:.8}",
        feed::platform_key(),
        commit
    )
}

pub(super) fn build_info() -> String {
    format!("LumaDB {}", build())
}

impl Workspace {
    fn update_status(&self) -> String {
        match &self.updates.phase {
            Phase::Checking => "Checking for updates…".into(),
            Phase::Current => "LumaDB is up to date.".into(),
            Phase::Unavailable(v) => format!("LumaDB {v} is available on GitHub."),
            Phase::Downloading(_, n) => {
                let total = self.updates.release.as_ref().unwrap().asset.size;
                format!(
                    "Downloading · {:.0}%",
                    n.load(Ordering::Relaxed) as f64 * 100. / total as f64
                )
            }
            Phase::Ready(..) => "Download verified and ready to install.".into(),
            Phase::Installing => "Preparing the update…".into(),
            Phase::Opened => "Finish installing, then restart LumaDB.".into(),
            Phase::Available => format!("LumaDB {} is available.", self.updates.version().unwrap()),
            Phase::Idle if self.updates.error.is_some() => "Update check failed.".into(),
            Phase::Idle => "Check GitHub for new versions.".into(),
        }
    }

    pub(crate) fn about(&self, cx: &Cx) -> Div {
        let p = self.theme;
        let opts = &self.settings.updates;
        let mut channels = row().bg(p.head).rounded(px(7.)).p(px(3.)).gap(px(2.));
        for channel in UpdateChannel::ALL {
            let active = channel == opts.channel;
            let locked = self.updates.busy();
            channels = channels.child(hit(
                row()
                    .id(channel.label())
                    .debug_selector(move || format!("channel-{}", channel.label()))
                    .w(px(78.))
                    .h(px(24.))
                    .justify_center()
                    .rounded(px(5.))
                    .when(active, |r| r.bg(p.bg).text_color(p.blue))
                    .when(!active && !locked, |r| r.hover(|h| h.bg(p.hover)))
                    .when(locked && !active, |r| r.opacity(0.45))
                    .child(channel.label()),
                if locked {
                    Noop
                } else {
                    Software(Cmd::Channel(channel))
                },
                cx,
            ));
        }
        let auto = hit(
            row()
                .id("automatic-updates")
                .debug_selector(|| "automatic-updates".into())
                .w(px(32.))
                .h(px(18.))
                .p(px(2.))
                .rounded_full()
                .bg(if opts.automatic { rgb(0x197ef4) } else { p.dim })
                .when(opts.automatic, |r| r.justify_end())
                .hover(|h| h.opacity(0.85))
                .child(dot(rgb(0xffffff), 14.)),
            Software(Cmd::Automatic),
            cx,
        );
        let checking = matches!(self.updates.phase, Phase::Checking);
        col()
            .flex_1()
            .p(px(18.))
            .gap(px(16.))
            .child(
                row()
                    .gap(px(10.))
                    .child(img(self.logos.app.clone()).size(px(56.)))
                    .child(
                        col()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(19.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("LumaDB"),
                            )
                            .child(muted(p, build())),
                    )
                    .child(gap())
                    .child(btn(p, "copy", "Copy Info", Software(Cmd::CopyVersion), cx)),
            )
            .child(
                box_view(p)
                    .bg(p.bg)
                    .child(
                        row()
                            .h(px(46.))
                            .px(px(14.))
                            .child("Update channel")
                            .child(gap())
                            .child(channels),
                    )
                    .child(
                        row()
                            .h(px(54.))
                            .px(px(14.))
                            .border_t_1()
                            .border_color(p.grid)
                            .child(
                                col()
                                    .gap(px(2.))
                                    .child("Automatically check for updates")
                                    .child(muted(p, "At startup and every six hours.")),
                            )
                            .child(gap())
                            .child(auto),
                    ),
            )
            .child(
                row()
                    .gap(px(8.))
                    .when(checking, |r| r.child(ui::spinner(p)))
                    .child(muted(p, self.update_status()))
                    .child(gap())
                    .child(
                        primary(
                            if self.updates.has_offer() {
                                "View Update"
                            } else {
                                "Check for Updates"
                            },
                            Software(Cmd::Show),
                            cx,
                        )
                        .debug_selector(|| "check-updates".into()),
                    ),
            )
            .child(gap())
            .child(row().child(btn(
                p,
                "arrow-up-from-line",
                "GitHub Releases",
                Software(Cmd::Releases),
                cx,
            )))
    }

    pub(crate) fn update_dialog(&self, d: &Dialog, cx: &Cx) -> Div {
        let p = self.theme;
        let state = &self.updates;
        let mut body = col().gap(px(12.)).px(px(23.)).py(px(16.));
        let mut actions = footer(p);
        let title = if let Some(version) = state.version() {
            format!("LumaDB {version}")
        } else if state.error.is_some() {
            "Update unavailable".into()
        } else {
            format!("LumaDB {VERSION}")
        };
        let subtitle = match &state.phase {
            Phase::Available => {
                let asset = &state.release.as_ref().unwrap().asset;
                format!("Installed {VERSION}   ·   {:.1} MB", asset.size as f64 / 1_000_000.)
            }
            Phase::Unavailable(_) if feed::PUBLIC_KEY.is_empty() =>
                "This build has no update verification key. Download the release manually from GitHub.".into(),
            Phase::Unavailable(_) => "There is no automatic update for this installation. See GitHub for downloads.".into(),
            _ => self.update_status(),
        };
        body = body.child(
            row()
                .gap(px(12.))
                .child(img(self.logos.app.clone()).size(px(50.)).flex_none())
                .child(
                    col()
                        .flex_1()
                        .gap(px(4.))
                        .child(
                            div()
                                .text_size(px(16.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title),
                        )
                        .child(muted(p, subtitle)),
                )
                .when(
                    matches!(state.phase, Phase::Checking | Phase::Installing),
                    |r| r.child(ui::spinner(p)),
                ),
        );
        if let Some(release) = &state.release {
            actions = actions.child(btn(p, "", "Release Notes", Software(Cmd::Releases), cx));
            let notes = release.notes.trim();
            if !notes.is_empty() {
                body = body.child(
                    box_view(p).p(px(12.)).child(
                        div()
                            .id("update-notes")
                            .max_h(px(136.))
                            .overflow_y_scroll()
                            .whitespace_normal()
                            .child(notes.chars().take(8192).collect::<String>()),
                    ),
                );
            }
            if let Phase::Downloading(_, received) = &state.phase {
                let fraction = received.load(Ordering::Relaxed) as f32 / release.asset.size as f32;
                body = body.child(
                    div().w_full().h(px(5.)).bg(p.line).rounded_full().child(
                        div()
                            .w(relative(fraction))
                            .h_full()
                            .bg(p.blue)
                            .rounded_full(),
                    ),
                );
            }
        }
        if let Some(error) = &state.error {
            body = body.child(
                div()
                    .id("update-error")
                    .debug_selector(|| "update-error".into())
                    .max_h(px(78.))
                    .overflow_y_scroll()
                    .whitespace_normal()
                    .text_color(rgb(0xe34853))
                    .child(error.clone()),
            );
        }
        actions = actions.child(gap());
        if matches!(
            state.phase,
            Phase::Available | Phase::Ready(..) | Phase::Unavailable(_) | Phase::Idle
        ) {
            actions = actions
                .child(secondary(p, "Later", Cancel, cx).debug_selector(|| "update-later".into()));
        }
        let label = match &state.phase {
            Phase::Checking => {
                actions = actions.child(secondary(p, "Close", Cancel, cx));
                None
            }
            Phase::Available => Some("Download"),
            Phase::Ready(..) => {
                let external = state.release.as_ref().is_some_and(|u| {
                    matches!(
                        u.asset.kind,
                        PackageKind::Deb | PackageKind::WindowsInstaller
                    )
                });
                Some(if external {
                    "Open Installer"
                } else {
                    "Install and Restart"
                })
            }
            Phase::Downloading(..) => {
                actions = actions
                    .child(secondary(p, "Hide", Cancel, cx))
                    .child(secondary(
                        p,
                        "Cancel Download",
                        Software(Cmd::CancelDownload),
                        cx,
                    ));
                None
            }
            Phase::Unavailable(_) => Some("View Releases"),
            Phase::Installing => None,
            Phase::Idle => Some("Retry"),
            Phase::Current | Phase::Opened => Some("Done"),
        };
        if let Some(label) = label {
            actions = actions
                .child(primary(label, Submit, cx).debug_selector(|| "update-primary".into()));
        }
        col()
            .w(px(478.))
            .debug_selector(|| "update-dialog".into())
            .child(heading(p, d, cx))
            .child(body)
            .child(actions)
    }
}
