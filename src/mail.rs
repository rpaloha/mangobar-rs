use crate::{run_command, update_label};
use gtk::{gio, glib, prelude::*};
use serde::Deserialize;
use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    ffi::OsStr,
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    rc::Rc,
    time::Duration,
};

const DEFAULT_REFRESH_SECONDS: u64 = 180;

#[derive(Deserialize, Clone)]
struct AccountConfig {
    id: String,
    #[serde(default)]
    label: Option<String>,
}

#[derive(Deserialize, Clone)]
struct MailConfig {
    command: Vec<String>,
    accounts: Vec<AccountConfig>,
    #[serde(default)]
    click: Vec<String>,
    #[serde(default = "default_true")]
    reset_on_click: bool,
    #[serde(default = "default_refresh_seconds")]
    refresh_seconds: u64,
}

fn default_true() -> bool {
    true
}

fn default_refresh_seconds() -> u64 {
    DEFAULT_REFRESH_SECONDS
}

impl MailConfig {
    fn load() -> Result<Self, String> {
        let path = config_path();
        let data = fs::read(&path).map_err(|error| error.to_string())?;
        let config: Self = serde_json::from_slice(&data).map_err(|error| error.to_string())?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), String> {
        if self.command.is_empty() || self.command[0].is_empty() {
            return Err("command must not be empty".to_owned());
        }
        if self.accounts.is_empty() {
            return Err("accounts must not be empty".to_owned());
        }
        let mut ids = HashSet::new();
        for account in &self.accounts {
            if account.id.is_empty() || !ids.insert(account.id.as_str()) {
                return Err(format!(
                    "account id must be non-empty and unique: {:?}",
                    account.id
                ));
            }
        }
        if self.refresh_seconds == 0 {
            return Err("refresh_seconds must be positive".to_owned());
        }
        Ok(())
    }

    fn label(&self, index: usize) -> &str {
        let account = &self.accounts[index];
        account.label.as_deref().unwrap_or(&account.id)
    }
}

fn config_path() -> PathBuf {
    glib::user_config_dir().join("mangobar-rs/mail.json")
}

fn ack_path() -> PathBuf {
    glib::home_dir().join(".local/state/mangobar-rs/mail-seen.json")
}

struct MailState {
    current: Vec<Option<u64>>,
    ack: Vec<Option<u64>>,
    pending: Vec<bool>,
    errors: Vec<String>,
}

impl MailState {
    fn load(accounts: &[AccountConfig]) -> Self {
        let saved = fs::read(ack_path())
            .ok()
            .and_then(|data| serde_json::from_slice::<HashMap<String, u64>>(&data).ok())
            .unwrap_or_default();
        let count = accounts.len();
        let ack = accounts
            .iter()
            .map(|account| saved.get(&account.id).copied())
            .collect();
        MailState {
            current: vec![None; count],
            ack,
            pending: vec![false; count],
            errors: Vec::new(),
        }
    }

    /// Counts displayed on the bar: unread mails beyond the acknowledged baseline.
    fn new_counts(&self) -> Vec<Option<u64>> {
        self.current
            .iter()
            .zip(&self.ack)
            .map(|(current, ack)| current.map(|count| count.saturating_sub(ack.unwrap_or(0))))
            .collect()
    }

    /// Acknowledge everything currently unread; the widget drops to zero until
    /// new unread mail arrives.
    fn reset(&mut self) {
        for index in 0..self.current.len() {
            if let Some(count) = self.current[index] {
                self.ack[index] = Some(count);
                self.pending[index] = false;
            } else {
                self.pending[index] = true;
            }
        }
    }

    fn apply(&mut self, counts: Vec<Option<u64>>, errors: Vec<String>) -> bool {
        let mut changed = false;
        self.errors = errors;
        for index in 0..self.current.len() {
            let Some(value) = counts.get(index).copied().flatten() else {
                self.current[index] = None;
                continue;
            };
            self.current[index] = Some(value);
            if self.pending[index] {
                self.ack[index] = Some(value);
                self.pending[index] = false;
                changed = true;
            } else if let Some(ack) = self.ack[index]
                && value < ack
            {
                self.ack[index] = Some(value);
                changed = true;
            }
        }
        changed
    }
}

fn save_state(state: &MailState, accounts: &[AccountConfig]) {
    let path = ack_path();
    if let Some(dir) = path.parent() {
        if fs::create_dir_all(dir).is_err() {
            return;
        }
        let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    }
    let saved: HashMap<&str, u64> = accounts
        .iter()
        .zip(&state.ack)
        .filter_map(|(account, ack)| ack.map(|value| (account.id.as_str(), value)))
        .collect();
    let Ok(data) = serde_json::to_string(&saved) else {
        return;
    };
    if fs::write(&path, data).is_ok() {
        let _ = fs::set_permissions(&path, fs::Permissions::from_mode(0o600));
    }
}

fn toggle_class(widget: &gtk::Widget, class: &str, enabled: bool) {
    if enabled == widget.has_css_class(class) {
        return;
    }
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn count_text(value: Option<u64>) -> String {
    match value {
        Some(value) => value.to_string(),
        None => "błąd".to_owned(),
    }
}

fn render(button: &gtk::Button, label: &gtk::Label, config: &MailConfig, state: &MailState) {
    let widget: &gtk::Widget = button.upcast_ref();
    if state.current.iter().all(Option::is_none) {
        update_label(label, "󰇮 ?");
        toggle_class(widget, "mail-unread", false);
        toggle_class(widget, "mail-error", true);
        button.set_tooltip_text(Some("Nie udało się sprawdzić poczty."));
        return;
    }
    let new = state.new_counts();
    let total: u64 = new.iter().flatten().sum();
    update_label(label, &format!("󰇮 {total}"));
    toggle_class(widget, "mail-unread", total > 0);
    toggle_class(widget, "mail-error", false);

    let new_line = (0..config.accounts.len())
        .map(|index| format!("{} {}", config.label(index), count_text(new[index])))
        .collect::<Vec<_>>()
        .join(" · ");
    let total_line = (0..config.accounts.len())
        .map(|index| {
            format!(
                "{} {}",
                config.label(index),
                count_text(state.current[index])
            )
        })
        .collect::<Vec<_>>()
        .join(" · ");
    let mut tooltip = format!("Nowe: {new_line}\nNieprzeczytane łącznie: {total_line}");
    if config.reset_on_click {
        if config.click.is_empty() {
            tooltip.push_str("\nKliknij, aby wyzerować licznik.");
        } else {
            tooltip.push_str("\nKliknij, aby uruchomić polecenie i wyzerować licznik.");
        }
    } else if !config.click.is_empty() {
        tooltip.push_str("\nKliknij, aby uruchomić polecenie.");
    }
    if !state.errors.is_empty() {
        tooltip.push_str(&format!("\nBłąd konta: {}.", state.errors.join(", ")));
    }
    button.set_tooltip_text(Some(&tooltip));
}

fn parse_unread(
    stdout: &str,
    accounts: &[AccountConfig],
) -> Result<(Vec<Option<u64>>, Vec<String>), String> {
    let value: serde_json::Value =
        serde_json::from_str(stdout.trim()).map_err(|error| error.to_string())?;
    let object = value
        .as_object()
        .ok_or_else(|| "mail command must print a JSON object".to_owned())?;
    let counts: Vec<Option<u64>> = accounts
        .iter()
        .map(|account| object.get(&account.id).and_then(serde_json::Value::as_u64))
        .collect();
    if counts.iter().all(Option::is_none) {
        let ids = accounts
            .iter()
            .map(|account| account.id.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!(
            "mail command returned no count for configured accounts: {ids}"
        ));
    }
    let errors = object
        .get("errors")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    Ok((counts, errors))
}

async fn fetch(config: &MailConfig) -> Result<(Vec<Option<u64>>, Vec<String>), String> {
    let args = config
        .command
        .iter()
        .map(|argument| OsStr::new(argument))
        .collect::<Vec<_>>();
    let process = gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .map_err(|error| error.to_string())?;
    let (stdout, _) = process
        .communicate_utf8_future(None)
        .await
        .map_err(|error| error.to_string())?;
    let stdout = stdout.ok_or_else(|| "mail command printed nothing".to_owned())?;
    parse_unread(&stdout, &config.accounts)
}

pub fn build() -> Option<gtk::Button> {
    let config = match MailConfig::load() {
        Ok(config) => config,
        Err(error) => {
            if config_path().exists() {
                eprintln!("mangobar-rs: mail config: {error}");
            }
            return None;
        }
    };

    let label = gtk::Label::new(Some("󰇮 —"));
    let button = gtk::Button::new();
    button.add_css_class("chip");
    button.add_css_class("white-widget");
    button.add_css_class("mail-widget");
    button.set_tooltip_text(Some("Nieprzeczytane maile."));
    button.set_child(Some(&label));

    let state = Rc::new(RefCell::new(MailState::load(&config.accounts)));
    button.connect_clicked({
        let state = state.clone();
        let label = label.clone();
        let config = config.clone();
        move |button| {
            if config.reset_on_click {
                {
                    let mut current = state.borrow_mut();
                    current.reset();
                    save_state(&current, &config.accounts);
                }
                update_label(&label, "󰇮 0");
                let widget: &gtk::Widget = button.upcast_ref();
                toggle_class(widget, "mail-unread", false);
                toggle_class(widget, "mail-error", false);
                button.set_tooltip_text(Some("Licznik wyzerowany."));
            }
            if !config.click.is_empty() {
                let args = config
                    .click
                    .iter()
                    .map(|argument| OsStr::new(argument))
                    .collect::<Vec<_>>();
                run_command(&args);
            }
        }
    });

    let weak = button.downgrade();
    let poll_state = state;
    let poll_config = config.clone();
    let refresh = Duration::from_secs(config.refresh_seconds);
    glib::MainContext::default().spawn_local(async move {
        let mut last_error: Option<String> = None;
        loop {
            let Some(button) = weak.upgrade() else {
                break;
            };
            match fetch(&poll_config).await {
                Ok((counts, errors)) => {
                    last_error = None;
                    let changed = {
                        let mut current = poll_state.borrow_mut();
                        current.apply(counts, errors)
                    };
                    if changed {
                        save_state(&poll_state.borrow(), &poll_config.accounts);
                    }
                    render(&button, &label, &poll_config, &poll_state.borrow());
                }
                Err(error) => {
                    if last_error.as_deref() != Some(error.as_str()) {
                        eprintln!("mangobar-rs: poczta: {error}");
                        last_error = Some(error.clone());
                    }
                    let mut current = poll_state.borrow_mut();
                    current.current.fill(None);
                    current.errors.clear();
                    render(&button, &label, &poll_config, &current);
                }
            }
            glib::timeout_future(refresh).await;
        }
    });
    Some(button)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accounts() -> Vec<AccountConfig> {
        vec![
            AccountConfig {
                id: "work".to_owned(),
                label: Some("Work".to_owned()),
            },
            AccountConfig {
                id: "personal".to_owned(),
                label: None,
            },
        ]
    }

    fn state() -> MailState {
        MailState {
            current: vec![None; 2],
            ack: vec![None; 2],
            pending: vec![false; 2],
            errors: Vec::new(),
        }
    }

    #[test]
    fn reset_tracks_only_new_unread() {
        let mut state = state();
        assert!(!state.apply(vec![Some(1), Some(32)], Vec::new()));
        assert_eq!(state.new_counts(), vec![Some(1), Some(32)]);

        state.reset();
        assert_eq!(state.new_counts(), vec![Some(0), Some(0)]);

        state.apply(vec![Some(1), Some(32)], Vec::new());
        assert_eq!(state.new_counts(), vec![Some(0), Some(0)]);

        state.apply(vec![Some(2), Some(32)], Vec::new());
        assert_eq!(state.new_counts(), vec![Some(1), Some(0)]);

        // Reading old mail lowers the baseline so the next arrival counts again.
        state.apply(vec![Some(1), Some(32)], Vec::new());
        assert_eq!(state.new_counts(), vec![Some(0), Some(0)]);
        state.apply(vec![Some(2), Some(32)], Vec::new());
        assert_eq!(state.new_counts(), vec![Some(1), Some(0)]);
    }

    #[test]
    fn parse_unread_reads_configured_accounts_and_errors() {
        let (counts, errors) = parse_unread(
            r#"{"work": 3, "personal": 7, "other": 9, "errors": ["work"]}"#,
            &accounts(),
        )
        .unwrap();
        assert_eq!(counts, vec![Some(3), Some(7)]);
        assert_eq!(errors, vec!["work".to_owned()]);
    }

    #[test]
    fn parse_unread_rejects_missing_accounts() {
        let error = parse_unread(r#"{"other": 2}"#, &accounts()).unwrap_err();
        assert!(error.contains("work, personal"));
        assert!(parse_unread("not json", &accounts()).is_err());
        assert!(parse_unread("[1, 2]", &accounts()).is_err());
    }

    #[test]
    fn config_validation_rejects_bad_values() {
        let valid = MailConfig {
            command: vec!["mail-count".to_owned()],
            accounts: accounts(),
            click: Vec::new(),
            reset_on_click: true,
            refresh_seconds: 60,
        };
        assert!(valid.validate().is_ok());

        let mut duplicate = valid.clone();
        duplicate.accounts[1].id = "work".to_owned();
        assert!(duplicate.validate().is_err());

        let mut empty_command = valid.clone();
        empty_command.command.clear();
        assert!(empty_command.validate().is_err());

        let mut zero_refresh = valid;
        zero_refresh.refresh_seconds = 0;
        assert!(zero_refresh.validate().is_err());
    }
}
