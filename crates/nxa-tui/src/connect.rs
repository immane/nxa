//! Private input surface: credentials never pass through the composer or wire.
use super::Frontend;
use crate::theme::color;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use nxa_config::presets::{FREE, PRESETS, ProviderPreset, add_default_model};
use nxa_config::{AdapterKind, CredentialRef, ProviderProfile, ThemeSettings, UserConfig};
use ratatui::{
    Frame,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use tokio::sync::oneshot;

type Models = Result<Vec<String>, nxa_core::AgentError>;
pub type Catalog = fn(ProviderPreset, &str) -> Models;

#[derive(Default)]
enum Page {
    #[default]
    Providers,
    FreeNotice,
    FreeLoading(oneshot::Receiver<Models>),
    Key,
    Loading(oneshot::Receiver<Models>),
    Models(Vec<String>),
    Manual(String),
}

#[derive(Default)]
pub(super) struct Dialog {
    saved: Vec<String>,
    provider: usize,
    page: Page,
    selected: usize,
    token: String,
    env: Option<&'static str>,
    error: &'static str,
    overflow: bool,
}

fn detected(preset: ProviderPreset) -> Option<&'static str> {
    preset
        .env
        .filter(|name| std::env::var_os(name).is_some_and(|v| !v.is_empty()))
}

/// Styles `<Key>` tokens in one dialog line while preserving the surrounding
/// text. Hints and key-bearing errors use angle brackets so key names stay
/// distinct from the descriptions they control.
fn styled_line(text: &str, base: Style, theme: &ThemeSettings) -> Line<'static> {
    let key_style = Style::default()
        .fg(color(&theme.info))
        .add_modifier(Modifier::BOLD);
    let mut spans = Vec::new();
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        if start > 0 {
            spans.push(Span::styled(rest[..start].to_owned(), base));
        }
        let after = &rest[start + 1..];
        if let Some(end) = after.find('>') {
            spans.push(Span::styled(
                rest[start..start + end + 2].to_owned(),
                key_style,
            ));
            rest = &after[end + 1..];
        } else {
            spans.push(Span::styled(rest[start..].to_owned(), base));
            return Line::from(spans);
        }
    }
    if !rest.is_empty() {
        spans.push(Span::styled(rest.to_owned(), base));
    }
    Line::from(spans)
}

pub(super) fn open(front: &mut Frontend) {
    #[cfg(windows)]
    if nxa_config::resolve_path(None).is_some() {
        front.state.notice(
            "NXA_CONFIG is read-only on Windows. Unset it to use the managed provider store.",
        );
        return;
    }
    if front.catalog.is_none() {
        front
            .state
            .notice("Quick connect requires the integrated nxa terminal.");
    } else if front.live_approval.is_some()
        || front.merger.active_run().is_some() && !front.merger.is_finalized()
    {
        front
            .state
            .notice("Finish the current task before connecting a provider.");
    } else {
        let config = front.config_snapshot();
        let saved = config
            .providers()
            .iter()
            .filter(|provider| {
                provider.enabled && !config.models().iter().any(|m| m.provider == provider.id)
            })
            .map(|p| p.id.clone())
            .collect();
        front.connect = Some(Dialog {
            provider: usize::from(config.boot_model_id().is_some()),
            saved,
            ..Dialog::default()
        });
    }
}

impl Dialog {
    fn preset(&self) -> ProviderPreset {
        PRESETS[self.provider.saturating_sub(self.saved.len() + 1)]
    }

    pub(super) fn paste(&mut self, input: &str) {
        if !matches!(self.page, Page::Key) {
            return;
        }
        let input = input.trim();
        if input.len() + self.token.len() > nxa_config::MAX_CREDENTIAL_BYTES
            || input.chars().any(char::is_control)
        {
            self.error = "Invalid key. <Ctrl+U> to clear.";
            self.overflow = true;
        } else {
            self.token.push_str(input);
        }
    }

    pub(super) fn draw(&self, frame: &mut Frame<'_>, theme: &ThemeSettings) {
        let preset = self.preset();
        let area = frame.size();
        let mut lines = vec!["nxa  /  Connect a provider".to_owned(), String::new()];
        let mut highlight = None;
        let hint = match &self.page {
            Page::Providers => {
                let count = usize::from(area.height.saturating_sub(6)).clamp(1, 12);
                let start = self.provider.saturating_sub(count - 1);
                highlight = Some(2 + self.provider - start);
                let choices = self
                    .saved
                    .iter()
                    .map(|id| (id.as_str(), "use saved default"))
                    .chain([(FREE.name, "No API key · Kilo / Vireonix")])
                    .chain(PRESETS.iter().map(|p| {
                        (
                            p.name,
                            detected(*p).unwrap_or(if p.env.is_none() { "local" } else { "" }),
                        )
                    }));
                for (i, (name, suffix)) in choices.enumerate().skip(start).take(count) {
                    lines.push(format!(
                        "{} {name:16} {suffix}",
                        if self.provider == i { ">" } else { " " }
                    ));
                }
                "<↑/↓> Choose   <Enter> Select   <Esc> Skip"
            }
            Page::FreeNotice => {
                lines.push("Free sends history, code and tool results to Kilo or Vireonix.".into());
                lines.push(
                    "Free providers may log or use them for training. Avoid private data.".into(),
                );
                "<Enter> Allow and find a model   <Esc> Back"
            }
            Page::FreeLoading(_) => {
                lines.push("Checking Free models on Kilo and Vireonix…".into());
                "<Esc> Cancel"
            }
            Page::Key => {
                lines.push(format!("{}  ·  {}", preset.name, preset.endpoint));
                lines.push(format!("API key: {}", "•".repeat(self.token.len().min(36))));
                if self.token.is_empty()
                    && let Some(name) = detected(preset)
                {
                    lines.push(format!("<Enter> uses {name}; paste to override"));
                }
                "<Enter> Connect   <Ctrl+U> Clear   <Esc> Back"
            }
            Page::Loading(_) => {
                lines.push(format!("Loading {} models…", preset.name));
                "<Esc> Cancel"
            }
            Page::Models(models) => {
                let count = usize::from(area.height.saturating_sub(7)).clamp(1, 10);
                let start = self
                    .selected
                    .saturating_sub(count / 2)
                    .min(models.len().saturating_sub(count));
                highlight = Some(2 + self.selected - start);
                for (i, model) in models.iter().enumerate().skip(start).take(count) {
                    lines.push(format!(
                        "{} {model}",
                        if self.selected == i { ">" } else { " " }
                    ));
                }
                "<↑/↓> Choose model   <Enter> Use   <Esc> Back"
            }
            Page::Manual(name) => {
                lines.push(format!("{} model ID: {name}", preset.name));
                "<Enter> Save without verification   <Esc> Back"
            }
        };
        if !self.error.is_empty() {
            lines.push(String::new());
            lines.push(self.error.to_owned());
        }
        lines.push(String::new());
        lines.push(hint.to_owned());
        let y = area.height.saturating_sub(lines.len() as u16) / 2;
        let x = area.width.saturating_sub(72) / 2;
        for (i, text) in lines.iter().enumerate() {
            let row = y + i as u16;
            if row >= area.height {
                break;
            }
            let style = if highlight == Some(i) || i == 0 {
                Style::default().fg(color(&theme.accent))
            } else if !self.error.is_empty() && text == self.error {
                Style::default().fg(color(&theme.warning))
            } else {
                Style::default()
            };
            let line = styled_line(text, style, theme);
            frame.render_widget(
                Paragraph::new(line),
                ratatui::layout::Rect::new(x, row, area.width.saturating_sub(x), 1),
            );
        }
    }

    fn discover(&mut self, catalog: Catalog) {
        let preset = self.preset();
        self.env = if self.token.is_empty() {
            detected(preset)
        } else {
            None
        };
        let token = match (self.env, preset.env) {
            (_, None) => "ollama".to_owned(),
            (Some(var), _) => std::env::var(var).unwrap_or_default(),
            _ => self.token.trim().to_owned(),
        };
        if self.overflow
            || token.is_empty()
            || token.len() > nxa_config::MAX_CREDENTIAL_BYTES
            || token.chars().any(char::is_control)
        {
            self.error = "Invalid key. <Ctrl+U> to clear.";
            return;
        }
        self.error = "";
        let (tx, rx) = oneshot::channel();
        self.page = Page::Loading(rx);
        tokio::task::spawn_blocking(move || {
            let _ = tx.send(catalog(preset, &token));
        });
    }
}

pub(super) fn key(front: &mut Frontend, key: KeyEvent) -> bool {
    let dialog = front.connect.as_mut().expect("dialog open");
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('c') if ctrl => return true,
        KeyCode::Esc => {
            if matches!(dialog.page, Page::Providers) {
                front.connect = None;
                front.state.notice("Use :connect to add a provider.");
            } else {
                *dialog = Dialog {
                    provider: dialog.provider,
                    saved: std::mem::take(&mut dialog.saved),
                    ..Dialog::default()
                };
            }
        }
        KeyCode::Up | KeyCode::Down => {
            let (index, count) = match &dialog.page {
                Page::Providers => (&mut dialog.provider, PRESETS.len() + dialog.saved.len() + 1),
                Page::Models(models) => (&mut dialog.selected, models.len()),
                _ => return false,
            };
            *index = (*index
                + if key.code == KeyCode::Up {
                    count - 1
                } else {
                    1
                })
                % count;
            dialog.error = "";
        }
        KeyCode::Enter => match &dialog.page {
            Page::Providers if dialog.provider < dialog.saved.len() => finish(front, String::new()),
            Page::Providers if dialog.provider == dialog.saved.len() => {
                dialog.page = Page::FreeNotice;
                dialog.error = "";
            }
            Page::FreeNotice => {
                let catalog = front.catalog.expect("enabled");
                let (tx, rx) = oneshot::channel();
                dialog.page = Page::FreeLoading(rx);
                tokio::task::spawn_blocking(move || {
                    let _ = tx.send(catalog(FREE, ""));
                });
            }
            Page::Providers if dialog.preset().env.is_some() => {
                dialog.page = Page::Key;
                dialog.error = "";
            }
            Page::Providers | Page::Key => dialog.discover(front.catalog.expect("enabled")),
            Page::Models(models) => {
                let model = models[dialog.selected].clone();
                finish(front, model);
            }
            Page::Manual(name) if !dialog.overflow && !name.trim().is_empty() => {
                let model = name.trim().to_owned();
                finish(front, model);
            }
            _ => {}
        },
        KeyCode::Tab if matches!(dialog.error, DISCOVERY_FAILED | NO_MODELS) => {
            dialog.error = "";
            dialog.page = Page::Manual(String::new());
        }
        _ => {
            let field = match &mut dialog.page {
                Page::Key => &mut dialog.token,
                Page::Manual(name) => name,
                _ => return false,
            };
            match key.code {
                KeyCode::Char('u') if ctrl => {
                    field.clear();
                    dialog.overflow = false;
                    dialog.error = "";
                }
                KeyCode::Backspace => {
                    field.pop();
                }
                KeyCode::Char(c) if !ctrl && !c.is_control() => {
                    if field.len() + c.len_utf8() <= nxa_config::MAX_CREDENTIAL_BYTES {
                        field.push(c);
                    } else {
                        dialog.overflow = true;
                        dialog.error = "Input too long. <Ctrl+U> to clear.";
                    }
                }
                _ => {}
            }
        }
    }
    false
}

const DISCOVERY_FAILED: &str = "Cannot load models. <Enter> retries; <Tab> enters a model ID.";
const NO_MODELS: &str = "No models available. <Enter> retries; <Tab> enters a model ID.";

pub(super) fn poll(front: &mut Frontend) -> bool {
    let Some(dialog) = front.connect.as_mut() else {
        return false;
    };
    if let Page::FreeLoading(rx) = &mut dialog.page {
        let models = match rx.try_recv() {
            Err(oneshot::error::TryRecvError::Empty) => return false,
            Ok(Ok(models)) => models,
            _ => Vec::new(),
        };
        let mut available = models
            .into_iter()
            .filter(|id| nxa_config::presets::free_model(id).is_some());
        let Some(first) = available.next() else {
            dialog.page = Page::Providers;
            dialog.error = "Free unavailable. Retry later or connect a provider.";
            return true;
        };
        let mut id = first;
        front.free_alternatives = available.rev().collect();
        if front.active_model.as_ref() == Some(&id)
            && let Some(next) = front.free_alternatives.pop()
        {
            id = next;
        }
        front.connect = None;
        front.active_model = Some(id);
        front.sync_model_display();
        front.sync_live_binding();
        front.focus = super::Focus::Composer;
        front
            .state
            .notice("Free model selected. Use :connect to switch.");
        return true;
    }
    let Page::Loading(rx) = &mut dialog.page else {
        return false;
    };
    let result = rx.try_recv();
    if matches!(result, Err(oneshot::error::TryRecvError::Empty)) {
        return false;
    }
    let preset = dialog.preset();
    dialog.page = if preset.env.is_none() {
        Page::Providers
    } else {
        Page::Key
    };
    match result {
        Ok(Ok(models)) if !models.is_empty() => {
            if let Some(model) = preset.preferred(&models) {
                finish(front, model.to_owned());
            } else {
                dialog.selected = 0;
                dialog.page = Page::Models(models);
            }
        }
        Ok(Err(error)) if error.category() == nxa_core::ErrorCategory::Authentication => {
            dialog.token.clear();
            dialog.error = "Key rejected. Paste a new API key.";
        }
        Ok(Ok(_)) => dialog.error = NO_MODELS,
        _ => dialog.error = DISCOVERY_FAILED,
    }
    true
}

fn finish(front: &mut Frontend, model: String) {
    let dialog = front.connect.as_mut().expect("dialog open");
    let saved = save(
        dialog,
        &model,
        nxa_config::resolve_path(None),
        front.state.project_dir(),
    );
    let Ok((config, id)) = saved else {
        dialog.error = "Could not save provider. Check model ID and configuration permissions.";
        return;
    };
    front.connect = None;
    if let Some(client) = &front.stdio_config {
        let Ok(snapshot) = client.reload() else {
            front
                .state
                .notice("Provider saved; restart nxa to reload the backend.");
            return;
        };
        front.use_config_snapshot(snapshot, false);
    } else {
        front
            .user_config
            .lock()
            .expect("configuration lockable")
            .config = config;
    }
    if front.config_snapshot().model(&id).is_none() {
        front
            .state
            .notice("The saved model is unavailable. Check your provider settings.");
        return;
    }
    front.select_model(&id);
    front.focus = super::Focus::Composer;
    front.state.notice(&format!("{id} · ready"));
}

fn save(
    dialog: &Dialog,
    model: &str,
    path: Option<std::path::PathBuf>,
    _project: Option<&str>,
) -> Result<(UserConfig, String), ()> {
    #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
    let store =
        nxa_config::WindowsConfigStore::open_for_project(std::path::Path::new(_project.ok_or(())?))
            .map_err(|_| ())?;
    let mut config = match &path {
        Some(path) => nxa_config::load(path),
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        None => store.load(),
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
        None => return Err(()),
    }
    .map_err(|_| ())?
    .unwrap_or_else(UserConfig::default_config);
    let (provider, new_profile, token) = match dialog.saved.get(dialog.provider) {
        Some(id) => (id.clone(), None, None),
        None => {
            let preset = dialog.preset();
            let provider = preset.provider_id(&config);
            let credential = match dialog.env {
                Some(name) => CredentialRef::env_var(name),
                None => CredentialRef::stored(&provider),
            }
            .map_err(|_| ())?;
            let profile = ProviderProfile::new_with_protocol(
                &provider,
                preset.name,
                AdapterKind::Direct,
                preset.protocol,
                Some(preset.endpoint.to_owned()),
                credential,
                model,
            )
            .map_err(|_| ())?;
            let token = match (preset.env, dialog.env) {
                (None, _) => Some("ollama"),
                (_, Some(_)) => None,
                _ => Some(dialog.token.trim()),
            };
            (provider, Some((preset, profile)), token)
        }
    };
    let key = token.map(|token| (provider.as_str(), token));
    let edit = |fresh: &mut UserConfig| -> Result<String, ()> {
        if let Some((preset, profile)) = new_profile {
            // Recheck under the write lock before associating a key with this ID.
            if preset.provider_id(fresh) != provider {
                return Err(());
            }
            fresh.add_provider(profile).map_err(|_| ())?;
        } else if !fresh.provider(&provider).is_some_and(|p| p.enabled) {
            return Err(());
        }
        add_default_model(fresh, &provider).map_err(|_| ())
    };
    let id = match path {
        Some(path) => nxa_config::store::update_with_stored_key(&path, &mut config, key, edit)
            .map_err(|_| ())?,
        #[cfg(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"))]
        None => {
            let before = config.clone();
            let id = edit(&mut config)?;
            store.update(&before, &config, key).map_err(|_| ())?;
            id
        }
        #[cfg(not(all(target_os = "windows", target_arch = "x86_64", target_env = "msvc")))]
        None => return Err(()),
    };
    Ok((config, id))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use ratatui::{Terminal, backend::TestBackend};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn every_dialog_page_separates_hints_and_highlights_key_names() {
        let theme = ThemeSettings::default();
        let (free_tx, free_rx) = oneshot::channel();
        let (load_tx, load_rx) = oneshot::channel();
        let dialogs = [
            Dialog::default(),
            Dialog {
                page: Page::FreeNotice,
                ..Dialog::default()
            },
            Dialog {
                page: Page::FreeLoading(free_rx),
                ..Dialog::default()
            },
            Dialog {
                page: Page::Key,
                ..Dialog::default()
            },
            Dialog {
                page: Page::Loading(load_rx),
                ..Dialog::default()
            },
            Dialog {
                page: Page::Models(vec!["m1".into(), "m2".into()]),
                ..Dialog::default()
            },
            Dialog {
                page: Page::Manual("m1".into()),
                ..Dialog::default()
            },
        ];
        for dialog in &dialogs {
            let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
            terminal.draw(|frame| dialog.draw(frame, &theme)).unwrap();
            let buffer = terminal.backend().buffer();
            let rows: Vec<String> = (0..24)
                .map(|y| {
                    (0..80)
                        .map(|x| buffer.get(x, y).symbol().to_owned())
                        .collect()
                })
                .collect();
            let title = rows
                .iter()
                .position(|row| row.contains("Connect a provider"))
                .unwrap();
            assert!(rows[title + 1].trim().is_empty());
            let hint = rows
                .iter()
                .rposition(|row| {
                    row.contains('<')
                        && ["Back", "Skip", "Cancel", "Connect"]
                            .iter()
                            .any(|word| row.contains(word))
                })
                .unwrap();
            assert!(rows[hint - 1].trim().is_empty());
            let key = rows[hint].find('<').unwrap() as u16;
            let cell = buffer.get(key, hint as u16);
            assert_eq!(cell.fg, color(&theme.info));
            assert!(cell.modifier.contains(Modifier::BOLD));
        }
        drop((free_tx, load_tx));
    }

    #[tokio::test]
    async fn preset_discovery_saves_only_a_reference_and_preserves_the_first_key() {
        let root = std::env::temp_dir().join(format!(
            "nxa-connect-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = root.join("config.json");
        let mut dialog = Dialog {
            page: Page::Key,
            ..Dialog::default()
        };
        dialog.paste("synthetic-key\n");
        dialog.discover(|preset, token| {
            assert_eq!(preset.id, "deepseek");
            assert_eq!(token, "synthetic-key");
            Ok(vec!["other".into(), "deepseek-flash".into()])
        });
        let Page::Loading(rx) = &mut dialog.page else {
            panic!("expected discovery")
        };
        let models = rx.await.unwrap().unwrap();
        let model = PRESETS[0].preferred(&models).unwrap();
        let (_, first) = save(&dialog, model, Some(path.clone()), None).unwrap();
        dialog.token = "replacement-key".to_owned();
        let (config, second) = save(&dialog, model, Some(path.clone()), None).unwrap();
        assert_ne!(first, second);
        let credentials = root.join("credentials.json");
        assert_eq!(
            credentials.metadata().unwrap().permissions().mode() & 0o777,
            0o600
        );
        let text = std::fs::read_to_string(path).unwrap();
        for (id, key) in [(first, "synthetic-key"), (second, "replacement-key")] {
            assert!(!text.contains(key));
            let profile = config
                .provider(&config.model(&id).unwrap().provider)
                .unwrap();
            assert_eq!(
                nxa_config::resolve_credential_at(&profile.credential, Some(&credentials)).unwrap(),
                key
            );
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
