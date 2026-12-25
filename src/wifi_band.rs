use crate::{
    metrics::{cached, system_proxy},
    run_command,
};
use gtk::{gio, glib, prelude::*};
use serde::Deserialize;
use std::{ffi::OsStr, fs};

const NM_ACTIVE: &str = "org.freedesktop.NetworkManager.Connection.Active";
const ACTIVE_CONNECTION_ACTIVATED: u32 = 2;

#[derive(Deserialize)]
struct Config {
    interface: String,
    standard_uuid: String,
    six_ghz_uuid: String,
}

struct Choice {
    uuid: String,
    button: gtk::Button,
    check: gtk::Image,
}

pub struct WifiMenu {
    pub popover: gtk::Popover,
    interface: String,
    choices: [Choice; 2],
    active_connection: Option<gio::DBusProxy>,
}

impl WifiMenu {
    pub fn load() -> Option<Self> {
        let path = glib::user_config_dir().join("mangobar-rs/wifi.json");
        let config: Config = match fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
            Err(error) => Err(error.to_string()),
        }
        .inspect_err(|error| eprintln!("mangobar-rs: {}: {error}", path.display()))
        .ok()?;

        let popover = gtk::Popover::new();
        popover.set_position(gtk::PositionType::Top);
        let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
        popover.set_child(Some(&list));

        let choices = [
            (config.standard_uuid, "Zwykłe Wi-Fi"),
            (config.six_ghz_uuid, "Wi-Fi 6E (6 GHz)"),
        ]
        .map(|(uuid, title)| {
            let label = gtk::Label::new(Some(title));
            label.set_xalign(0.0);
            label.set_hexpand(true);
            let check = gtk::Image::from_icon_name("object-select-symbolic");
            check.set_opacity(0.0);
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            row.append(&label);
            row.append(&check);
            let button = gtk::Button::new();
            button.set_child(Some(&row));
            button.set_sensitive(false);
            list.append(&button);

            popover.connect_show({
                let uuid = uuid.clone();
                move |_| {
                    let (uuid, label) = (uuid.clone(), label.clone());
                    glib::MainContext::default().spawn_local(async move {
                        if let Ok(name) = nmcli(&[
                            "--escape",
                            "no",
                            "--get-values",
                            "connection.id",
                            "connection",
                            "show",
                            "uuid",
                            &uuid,
                        ])
                        .await
                        {
                            label.set_text(&name);
                        }
                    });
                }
            });
            let interface = config.interface.clone();
            let target = uuid.clone();
            let popover = popover.downgrade();
            let list = list.downgrade();
            button.connect_clicked(move |_| {
                let (Some(popover), Some(list)) = (popover.upgrade(), list.upgrade()) else {
                    return;
                };
                list.set_sensitive(false);
                popover.popdown();
                let (interface, target) = (interface.clone(), target.clone());
                glib::MainContext::default().spawn_local(async move {
                    if let Err(error) = switch_profile(&interface, &target).await {
                        eprintln!("mangobar-rs: przełączanie Wi-Fi: {error}");
                        run_command(
                            &["notify-send", "MangoBar", "Nie udało się przełączyć Wi-Fi."]
                                .map(OsStr::new),
                        );
                    }
                    list.set_sensitive(true);
                });
            });
            Choice {
                uuid,
                button,
                check,
            }
        });
        Some(Self {
            popover,
            interface: config.interface,
            choices,
            active_connection: None,
        })
    }

    pub fn interface(&self) -> &str {
        &self.interface
    }

    pub async fn refresh(&mut self, device: Option<&gio::DBusProxy>) {
        let active_path = device
            .and_then(|device| cached::<String>(device, "ActiveConnection"))
            .filter(|path| path != "/");
        let known_path = self
            .active_connection
            .as_ref()
            .map(|proxy| proxy.object_path());
        if known_path.as_deref() != active_path.as_deref() {
            self.active_connection = match active_path {
                Some(path) => system_proxy(&path, NM_ACTIVE).await,
                None => None,
            };
        }
        let active_uuid = self
            .active_connection
            .as_ref()
            .filter(|proxy| cached::<u32>(proxy, "State") == Some(ACTIVE_CONNECTION_ACTIVATED))
            .and_then(|proxy| cached::<String>(proxy, "Uuid"));
        for choice in &self.choices {
            let active = active_uuid.as_deref() == Some(&choice.uuid);
            choice.check.set_opacity(if active { 1.0 } else { 0.0 });
            choice.button.set_sensitive(device.is_some() && !active);
        }
    }
}

async fn nmcli(args: &[&str]) -> Result<String, String> {
    let argv: Vec<_> = std::iter::once("nmcli")
        .chain(args.iter().copied())
        .map(OsStr::new)
        .collect();
    let process = gio::Subprocess::newv(
        &argv,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    )
    .map_err(|error| error.to_string())?;
    let (stdout, stderr) = process
        .communicate_utf8_future(None)
        .await
        .map_err(|error| error.to_string())?;
    if process.is_successful() {
        Ok(stdout.unwrap_or_default().trim().to_owned())
    } else {
        Err(stderr
            .filter(|error| !error.is_empty())
            .map_or_else(|| "Błąd nmcli".to_owned(), |error| error.trim().to_owned()))
    }
}

async fn active_uuid(interface: &str) -> Result<Option<String>, String> {
    let output = nmcli(&[
        "--get-values",
        "GENERAL.CON-UUID",
        "device",
        "show",
        interface,
    ])
    .await?;
    Ok(glib::uuid_string_is_valid(&output).then_some(output))
}

async fn activate(interface: &str, uuid: &str) -> Result<String, String> {
    nmcli(&[
        "--wait",
        "20",
        "connection",
        "up",
        "uuid",
        uuid,
        "ifname",
        interface,
    ])
    .await
}

async fn switch_profile(interface: &str, target: &str) -> Result<(), String> {
    let previous = active_uuid(interface).await?;
    if previous.as_deref() == Some(target) {
        return Ok(());
    }
    if let Err(error) = activate(interface, target).await {
        if let Some(previous) = previous.as_deref()
            && let Ok(current) = active_uuid(interface).await
            && (current.is_none() || current.as_deref() == Some(target))
            && let Err(restore_error) = activate(interface, previous).await
        {
            return Err(format!("{error}. Przywracanie połączenia: {restore_error}"));
        }
        return Err(error);
    }
    Ok(())
}
