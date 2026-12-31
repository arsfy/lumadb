use super::*;
use anyhow::{Context as _, Result, bail, ensure};
use reqwest::{StatusCode, Url, blocking::Client, redirect::Policy};
use std::{io::Read, time::Duration};

mod agent;
pub(super) mod query;

pub(super) const PAGE: usize = 4;
pub(super) const ENDPOINT: usize = 0;
pub(super) const KEY: usize = 1;
pub(super) const MODEL: usize = 2;

#[derive(Clone, Default, PartialEq, Eq)]
pub(super) struct Config {
    pub enabled: bool,
    pub endpoint: String,
    pub key: String,
    pub model: String,
}

#[derive(Clone, Default)]
pub(super) struct Models {
    pending: Option<Arc<()>>,
    anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    pub names: Vec<String>,
}

impl Models {
    fn loading(&self) -> bool {
        self.pending.is_some()
    }
    fn entries(&self) -> menu::Entries {
        self.names
            .iter()
            .map(|id| (id.clone(), Panel(dialogs::Cmd::Set(MODEL, id.clone()))))
            .collect()
    }
}

fn models_url(endpoint: &str, key: &str) -> Result<Url> {
    api_url(endpoint, key, "models")
}

fn api_url(endpoint: &str, key: &str, resource: &str) -> Result<Url> {
    let mut url = Url::parse(endpoint).context("Enter a valid API endpoint.")?;
    ensure!(
        matches!(url.scheme(), "https" | "http") && url.has_host(),
        "Use an HTTP or HTTPS API endpoint."
    );
    ensure!(
        url.username().is_empty()
            && url.password().is_none()
            && url.query().is_none()
            && url.fragment().is_none(),
        "Use a base URL without credentials, query parameters or fragments."
    );
    ensure!(
        !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
        "Enter a valid API key."
    );
    let path = url.path().trim_end_matches('/');
    let base = path
        .strip_suffix("/models")
        .or_else(|| path.strip_suffix("/chat/completions"))
        .unwrap_or(if path.is_empty() { "/v1" } else { path });
    url.set_path(&format!("{base}/{resource}"));
    Ok(url)
}

#[derive(Deserialize)]
struct ModelList {
    data: Vec<Model>,
}
#[derive(Deserialize)]
struct Model {
    id: String,
}

fn fetch_models(url: Url, key: &str) -> Result<Vec<String>> {
    let client = Client::builder()
        .redirect(Policy::none())
        .timeout(Duration::from_secs(15))
        .build()
        .context("Could not initialize the HTTP client.")?;
    let response = client.get(url).bearer_auth(key).send().map_err(|e| {
        if e.is_timeout() {
            anyhow::anyhow!("Model request timed out.")
        } else {
            anyhow::anyhow!("Cannot reach the endpoint. Check the URL and TLS settings.")
        }
    })?;
    match response.status() {
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            bail!("Access denied. Check your API key and permissions.")
        }
        StatusCode::NOT_FOUND => {
            bail!("Model list not found. Check the endpoint or enter a model manually.")
        }
        status if !status.is_success() => {
            bail!("Could not fetch models (HTTP {}).", status.as_u16())
        }
        _ => {}
    }
    const MAX: u64 = 2 * 1024 * 1024;
    let mut body = Vec::new();
    response
        .take(MAX + 1)
        .read_to_end(&mut body)
        .context("Could not read the model list.")?;
    ensure!(body.len() <= MAX as usize, "Model list is too large.");
    let list: ModelList =
        serde_json::from_slice(&body).context("Expected an OpenAI-compatible model list.")?;
    let mut ids: Vec<_> = list
        .data
        .into_iter()
        .map(|m| m.id.trim().to_owned())
        .filter(|id| !id.is_empty() && !id.chars().any(char::is_control))
        .collect();
    ids.sort();
    ids.dedup();
    ensure!(
        !ids.is_empty(),
        "No models returned. Enter a model manually."
    );
    Ok(ids)
}

impl Workspace {
    pub(super) fn preferences_dialog(&self, cx: &mut App) -> Dialog {
        let ai = &self.settings.ai;
        let mut d = Dialog::new(Form::Prefs(Models::default()), "Preferences", "Done");
        d.option = ai.enabled;
        for (label, value, hint) in [
            ("Endpoint", &ai.endpoint, "https://api.example.com/v1"),
            ("API key", &ai.key, "Enter API key"),
            ("Model", &ai.model, "Enter a model ID or fetch models"),
        ] {
            d.fields
                .push((label.into(), Field::new(cx, value, hint, false)));
        }
        d.fields[KEY].1.update(cx, |f, _| f.masked = true);
        d
    }

    pub(super) fn save_ai(&mut self, d: &Dialog, cx: &App) -> Result<()> {
        let config = Config {
            enabled: d.option,
            endpoint: d.val(ENDPOINT, cx).trim().into(),
            key: d.val(KEY, cx).trim().into(),
            model: d.val(MODEL, cx).trim().into(),
        };
        if config == self.settings.ai {
            return Ok(());
        }
        if config.enabled {
            models_url(&config.endpoint, &config.key)?;
            ensure!(!config.model.is_empty(), "Choose or enter a model.");
        }
        let old = std::mem::replace(&mut self.settings.ai, config);
        if let Err(e) = self.store.save(&self.settings) {
            self.settings.ai = old;
            return Err(e);
        }
        for tab in &mut self.tabs {
            tab.assistant = None;
        }
        Ok(())
    }

    fn show_models(&mut self, entries: menu::Entries) {
        self.popup(entries);
        if let Some(menu) = &mut self.menu {
            menu.kind = MenuKind::Models;
        }
    }

    pub(super) fn refresh_models(&mut self, w: &mut Window, cx: &mut Cx) {
        let Some(d) = &self.dialog else { return };
        let Form::Prefs(models) = &d.kind else { return };
        if d.page == PAGE && d.option && !models.loading() {
            self.open_dropdown(
                Panel(dialogs::Cmd::AiModels(true)),
                models.anchor.get(),
                w,
                cx,
            );
        }
    }

    pub(super) fn ai_models(&mut self, reload: bool, cx: &mut Cx) {
        let Some(d) = &mut self.dialog else { return };
        let Form::Prefs(models) = &mut d.kind else {
            return;
        };
        if !d.option || d.page != PAGE || models.loading() {
            return;
        }
        d.error.clear();
        if !reload && !models.names.is_empty() {
            let entries = models.entries();
            self.show_models(entries);
            return;
        }
        let endpoint = d.fields[ENDPOINT].1.read(cx).value.trim();
        let key = d.fields[KEY].1.read(cx).value.trim();
        let url = match models_url(endpoint, key) {
            Ok(url) => url,
            Err(e) => {
                d.error = e.to_string();
                return;
            }
        };
        let key = key.to_owned();
        let request = Arc::new(());
        models.pending = Some(request.clone());
        // The normal dropdown positioning code anchors this placeholder to the button.
        self.show_models(vec![("Loading models…".into(), Noop)]);
        let task = cx
            .background_executor()
            .spawn(async move { fetch_models(url, &key) });
        cx.spawn(async move |view, cx| {
            let result = task.await;
            let _ = view.update(cx, |s, cx| {
                let Some(d) = &mut s.dialog else { return };
                let Form::Prefs(models) = &mut d.kind else {
                    return;
                };
                if !models
                    .pending
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &request))
                {
                    return;
                }
                models.pending = None;
                let open = s.menu.as_mut().filter(|m| m.kind == MenuKind::Models);
                match result {
                    Ok(names) => {
                        models.names = names;
                        if let Some(m) = open {
                            m.entries = models.entries();
                        }
                    }
                    Err(e) => {
                        if open.is_some() {
                            s.menu = None;
                        }
                        d.error = e.to_string();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl Workspace {
    pub(super) fn ai_settings(&self, d: &Dialog, cx: &Cx) -> Div {
        use dialogs::{Cmd::*, box_view, muted};
        let Form::Prefs(models) = &d.kind else {
            unreachable!()
        };
        let p = self.theme;
        let toggle = hit(
            row()
                .id("ai-enabled")
                .debug_selector(|| "ai-enabled".into())
                .hover(|s| s.opacity(0.85))
                .w(px(32.))
                .h(px(18.))
                .p(px(2.))
                .rounded_full()
                .bg(if d.option { rgb(0x197ef4) } else { p.dim })
                .when(d.option, |r| r.justify_end())
                .child(dot(rgb(0xffffff), 14.)),
            Panel(ToggleAi),
            cx,
        );
        let mut body = col().flex_1().p(px(18.)).gap(px(12.)).child(
            box_view(p).bg(p.bg).flex_none().child(
                row()
                    .h(px(50.))
                    .px(px(12.))
                    .child(
                        col()
                            .gap(px(3.))
                            .child(div().font_weight(FontWeight::MEDIUM).child("Enable AI"))
                            .child(muted(p, "Use an OpenAI-compatible API.")),
                    )
                    .child(gap())
                    .child(toggle),
            ),
        );
        if d.option {
            let loading = models.loading();
            let cached = !models.names.is_empty();
            let anchor = models.anchor.clone();
            let button = btn(
                p,
                "",
                if loading {
                    "Loading…"
                } else if cached {
                    "Choose model"
                } else {
                    "Fetch models"
                },
                if loading {
                    Noop
                } else {
                    Panel(AiModels(false))
                },
                cx,
            )
            .debug_selector(|| "ai-models".into())
            .child(
                canvas(move |b, _, _| anchor.set(b), |_, _, _, _| {})
                    .absolute()
                    .inset_0(),
            )
            .w(px(126.))
            .justify_center()
            .px(px(10.))
            .h(px(28.))
            .bg(p.input)
            .border_1()
            .border_color(p.line)
            .rounded(px(7.))
            .child(if loading {
                ui::spinner(p)
            } else {
                icon("chevron-down", 13., p.dim)
            });
            body = body
                .child(
                    d.input(ENDPOINT, p, cx)
                        .debug_selector(|| "ai-endpoint".into())
                        .flex_none(),
                )
                .child(
                    d.input(KEY, p, cx)
                        .debug_selector(|| "ai-key".into())
                        .flex_none(),
                )
                .child(
                    row()
                        .gap(px(8.))
                        .items_end()
                        .child(
                            d.input(MODEL, p, cx)
                                .debug_selector(|| "ai-model".into())
                                .flex_1(),
                        )
                        .when(cached, |r| {
                            r.child(
                                ui::icon_btn(
                                    p,
                                    "refresh-cw",
                                    "Refresh model list",
                                    if loading { Noop } else { Panel(AiModels(true)) },
                                    cx,
                                )
                                .debug_selector(|| "ai-reload".into())
                                .h(px(28.)),
                            )
                        })
                        .child(button),
                );
        }
        if !d.error.is_empty() {
            body.child(
                div()
                    .debug_selector(|| "ai-error".into())
                    .whitespace_normal()
                    .text_color(if p.dark { rgb(0xff9898) } else { rgb(0xb32a2a) })
                    .child(d.error.clone()),
            )
        } else if d.option
            && Url::parse(d.val(ENDPOINT, cx).trim()).is_ok_and(|url| url.scheme() == "http")
        {
            body.child(muted(
                p,
                "HTTP sends your API key unencrypted. Use HTTPS for remote servers.",
            ))
        } else if d.option {
            body.child(muted(
                p,
                "Your API key is stored in the encrypted workspace on this device.",
            ))
        } else {
            body.child(muted(
                p,
                "Enable AI to configure an endpoint, API key and model.",
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::models_url;

    #[test]
    fn ai_models_url_supports_api_prefixes_and_rejects_invalid_settings() {
        for (base, path) in [
            ("https://example.org", "/v1/models"),
            ("http://localhost:11434/v1/", "/v1/models"),
            ("https://example.org/proxy/api", "/proxy/api/models"),
            ("https://example.org/proxy/models/", "/proxy/models"),
        ] {
            assert_eq!(models_url(base, "token").unwrap().path(), path);
        }
        for endpoint in [
            "",
            "example.org",
            "file:///tmp",
            "https://user:pass@example.org",
            "https://example.org/v1?key=value",
            "https://example.org/v1#models",
        ] {
            assert!(models_url(endpoint, "token").is_err());
        }
        for key in ["", "a b", "key\r\n"] {
            assert!(models_url("https://example.org", key).is_err());
        }
    }
}
