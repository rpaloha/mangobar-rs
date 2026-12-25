use crate::{run_command, update_label};
use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fs,
    rc::Rc,
    time::Duration,
};

async fn output(args: &[&OsStr]) -> Option<String> {
    let process = gio::Subprocess::newv(
        args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    )
    .ok()?;
    let (stdout, _) = process.communicate_utf8_future(None).await.ok()?;
    process
        .is_successful()
        .then_some(stdout?.trim().to_string())
}

#[derive(Clone, Copy)]
struct CpuSample {
    idle: u64,
    total: u64,
}

fn cpu_sample() -> Option<CpuSample> {
    cpu_sample_from(&fs::read_to_string("/proc/stat").ok()?)
}

fn cpu_sample_from(contents: &str) -> Option<CpuSample> {
    let mut fields = contents.lines().next()?.split_whitespace();
    if fields.next()? != "cpu" {
        return None;
    }
    let mut times = [0u64; 8];
    for slot in &mut times {
        *slot = fields.next()?.parse().ok()?;
    }
    Some(CpuSample {
        idle: times[3] + times[4],
        total: times.iter().sum(),
    })
}

fn memory_percent() -> Option<u64> {
    let contents = fs::read_to_string("/proc/meminfo").ok()?;
    let field = |name| -> Option<u64> {
        contents.lines().find_map(|line| {
            line.strip_prefix(name)?
                .split_whitespace()
                .next()?
                .parse()
                .ok()
        })
    };
    let total = field("MemTotal:")?;
    let available = field("MemAvailable:")?;
    (available * 100)
        .checked_div(total)
        .map(|free| 100u64.saturating_sub(free))
}

pub fn system_usage(cpu: gtk::Label, memory: gtk::Label) {
    let previous = Cell::new(None::<CpuSample>);
    glib::timeout_add_seconds_local(2, move || {
        if let Some(sample) = cpu_sample()
            && let Some(old) = previous.replace(Some(sample))
        {
            let total = sample.total.saturating_sub(old.total);
            let idle = sample.idle.saturating_sub(old.idle);
            if total > 0 {
                let percent = 100.0 * (total - idle) as f64 / total as f64;
                update_label(&cpu, &format!("󰋛 {percent:.2}%"));
            }
        }
        if let Some(percent) = memory_percent() {
            update_label(&memory, &format!(" {percent}%"));
        }
        glib::ControlFlow::Continue
    });
}

pub fn audio(label: gtk::Label) -> gtk::Button {
    const SINK: &str = "@DEFAULT_AUDIO_SINK@";
    let button = gtk::Button::new();
    button.add_css_class("chip");
    button.add_css_class("white-widget");
    button.set_child(Some(&label));
    button.connect_clicked(|_| {
        run_command(&["wpctl", "set-mute", SINK, "toggle"].map(OsStr::new));
    });
    let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
    let pending = Rc::new(Cell::new(0i32));
    let debounce = Rc::new(RefCell::new(None::<glib::SourceId>));
    scroll.connect_scroll({
        let pending = pending.clone();
        let debounce = debounce.clone();
        move |_, _, dy| {
            if dy != 0.0 {
                pending.set(pending.get() + if dy < 0.0 { 2 } else { -2 });
                if let Some(source) = debounce.borrow_mut().take() {
                    source.remove();
                }
                let pending = pending.clone();
                let debounce_inner = debounce.clone();
                let source = glib::timeout_add_local_once(Duration::from_millis(150), move || {
                    *debounce_inner.borrow_mut() = None;
                    let change = pending.replace(0);
                    if change == 0 {
                        return;
                    }
                    let argument = if change > 0 {
                        format!("{change}%+")
                    } else {
                        format!("{}%-", -change)
                    };
                    run_command(&["wpctl", "set-volume", SINK, argument.as_str()].map(OsStr::new));
                });
                *debounce.borrow_mut() = Some(source);
            }
            glib::Propagation::Stop
        }
    });
    button.add_controller(scroll);
    glib::MainContext::default().spawn_local(watch_audio(label));
    button
}

async fn update_audio(label: &gtk::Label) {
    let line = output(&["wpctl", "get-volume", "@DEFAULT_AUDIO_SINK@"].map(OsStr::new)).await;
    if let Some(line) = line
        && let Some(volume) = line
            .split_whitespace()
            .nth(1)
            .and_then(|s| s.parse::<f64>().ok())
    {
        let icon = if line.contains("[MUTED]") || volume == 0.0 {
            "󰝟"
        } else if volume < 0.5 {
            "󰕿"
        } else {
            "󰕾"
        };
        // Map the workstation's configured maximum to the bar's 0–100 scale.
        const DISPLAY_MAX_VOLUME: f64 = 1.82;
        let percent = (volume / DISPLAY_MAX_VOLUME).clamp(0.0, 1.0) * 100.0;
        update_label(label, &format!("{icon} {percent:.0}%"));
    } else {
        update_label(label, "󰝟 —");
    }
}

async fn watch_audio(label: gtk::Label) {
    let launcher = gio::SubprocessLauncher::new(
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE,
    );
    launcher.setenv("LC_ALL", "C", true);
    let mut backoff = Duration::from_secs(2);
    let mut failing: Option<String> = None;
    loop {
        let failure = match launcher.spawn(&["pactl", "subscribe"].map(OsStr::new)) {
            Ok(process) => {
                update_audio(&label).await;
                let failure = if let Some(stdout) = process.stdout_pipe() {
                    if failing.take().is_some() {
                        eprintln!("mangobar-rs: pactl subscribe: reconnected");
                    }
                    backoff = Duration::from_secs(2);
                    let reader = gio::DataInputStream::new(&stdout);
                    while let Ok(Some(line)) =
                        reader.read_line_utf8_future(glib::Priority::DEFAULT).await
                    {
                        if line.contains(" on sink #") || line.contains(" on server #") {
                            update_audio(&label).await;
                        }
                    }
                    Some("stream ended".to_owned())
                } else {
                    Some("no stdout pipe".to_owned())
                };
                process.force_exit();
                failure
            }
            Err(error) => Some(error.to_string()),
        };
        if let Some(reason) = failure {
            if failing.as_deref() != Some(reason.as_str()) {
                eprintln!("mangobar-rs: pactl subscribe: {reason}; retrying with backoff");
                failing = Some(reason);
            }
            glib::timeout_future(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }
}

fn bytes(device: &str, counter: &str) -> Option<u64> {
    fs::read_to_string(format!("/sys/class/net/{device}/statistics/{counter}"))
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn rate(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1}M", bytes as f64 / (1024.0 * 1024.0))
    } else {
        format!("{}K", bytes / 1024)
    }
}

const NM_NAME: &str = "org.freedesktop.NetworkManager";
const NM_PATH: &str = "/org/freedesktop/NetworkManager";
const NM_DEVICE: &str = "org.freedesktop.NetworkManager.Device";
const NM_WIRELESS: &str = "org.freedesktop.NetworkManager.Device.Wireless";
const NM_ACCESS_POINT: &str = "org.freedesktop.NetworkManager.AccessPoint";
const NM_REFRESH: Duration = Duration::from_secs(3);
const DEVICE_TYPE_ETHERNET: u32 = 1;
const DEVICE_TYPE_WIFI: u32 = 2;
const DEVICE_STATE_ACTIVATED: u32 = 100;

pub(crate) async fn system_proxy(path: &str, interface: &str) -> Option<gio::DBusProxy> {
    gio::DBusProxy::for_bus_future(
        gio::BusType::System,
        gio::DBusProxyFlags::DO_NOT_AUTO_START,
        None,
        NM_NAME,
        path,
        interface,
    )
    .await
    .ok()
}

pub(crate) fn cached<T: glib::variant::FromVariant>(
    proxy: &gio::DBusProxy,
    name: &str,
) -> Option<T> {
    proxy.cached_property(name)?.get()
}

struct ConnectedDevice {
    path: String,
    interface: String,
    wifi: bool,
    wireless: Option<gio::DBusProxy>,
}

async fn connected_device(path: &str, wifi: bool) -> Option<ConnectedDevice> {
    let proxy = system_proxy(path, NM_DEVICE).await?;
    let interface = cached::<String>(&proxy, "Interface")?;
    let wireless = if wifi {
        system_proxy(path, NM_WIRELESS).await
    } else {
        None
    };
    Some(ConnectedDevice {
        path: path.to_owned(),
        interface,
        wifi,
        wireless,
    })
}

/// Reads NetworkManager state from cached D-Bus properties instead of spawning nmcli.
pub fn network(label: gtk::Label) -> gtk::Widget {
    const ICONS: [&str; 5] = ["󰤯", "󰤟", "󰤢", "󰤥", "󰤨"];
    const WIFI: &str = "󰖩";
    const ETHERNET: &str = "󰈀";
    const DISCONNECTED: &str = "󰖪";
    let alternate = Rc::new(Cell::new(false));
    let mut wifi_menu = crate::wifi_band::WifiMenu::load();
    let button: gtk::Widget = if let Some(wifi_menu) = &wifi_menu {
        let button = gtk::MenuButton::new();
        button.add_css_class("network-menu");
        button.add_css_class("white-widget");
        button.set_popover(Some(&wifi_menu.popover));
        button.set_tooltip_text(Some("Sieci Wi-Fi. Prawy klik zmienia widok transferu."));
        label.bind_property("label", &button, "label").sync_create().build();
        let right = gtk::GestureClick::new();
        right.set_button(3);
        right.connect_released({
            let alternate = alternate.clone();
            move |_, _, _, _| alternate.set(!alternate.get())
        });
        button.add_controller(right);
        button.upcast()
    } else {
        let button = gtk::Button::new();
        button.add_css_class("chip");
        button.add_css_class("white-widget");
        button.set_child(Some(&label));
        button.connect_clicked({
            let alternate = alternate.clone();
            move |_| alternate.set(!alternate.get())
        });
        button.upcast()
    };
    glib::MainContext::default().spawn_local({
        let button = button.clone();
        async move {
            let mut manager: Option<gio::DBusProxy> = None;
            let mut devices: Vec<(String, gio::DBusProxy)> = Vec::new();
            let mut connected: Option<ConnectedDevice> = None;
            let mut access_point: Option<(String, gio::DBusProxy)> = None;
            let mut previous: Option<(String, u64, u64, std::time::Instant)> = None;
            let mut backoff = Duration::from_secs(2);
            let mut failing: Option<String> = None;
            loop {
                if manager
                    .as_ref()
                    .is_some_and(|manager| manager.name_owner().is_none())
                {
                    manager = None;
                }
                if manager.is_none() {
                    manager = system_proxy(NM_PATH, NM_NAME).await;
                    devices.clear();
                    connected = None;
                    access_point = None;
                    previous = None;
                }
                let failure = match &manager {
                    Some(manager) => {
                        if failing.take().is_some() {
                            eprintln!("mangobar-rs: NetworkManager: reconnected");
                        }
                        backoff = Duration::from_secs(2);
                        let paths = cached::<Vec<String>>(manager, "Devices").unwrap_or_default();
                        devices.retain(|(path, _)| paths.contains(path));
                        for path in &paths {
                            if !devices.iter().any(|(known, _)| known == path)
                                && let Some(proxy) = system_proxy(path, NM_DEVICE).await
                            {
                                devices.push((path.clone(), proxy));
                            }
                        }
                        if let Some(wifi_menu) = &mut wifi_menu {
                            let device = devices.iter().map(|(_, proxy)| proxy).find(|proxy| {
                                cached::<String>(proxy, "Interface").as_deref()
                                    == Some(wifi_menu.interface())
                            });
                            wifi_menu.refresh(device).await;
                        }
                        let active = devices.iter().find_map(|(path, proxy)| {
                            let state = cached::<u32>(proxy, "State").unwrap_or_default();
                            let kind = cached::<u32>(proxy, "DeviceType").unwrap_or_default();
                            (state == DEVICE_STATE_ACTIVATED
                                && matches!(kind, DEVICE_TYPE_ETHERNET | DEVICE_TYPE_WIFI))
                            .then(|| (path.clone(), kind == DEVICE_TYPE_WIFI))
                        });
                        let active_path = active.as_ref().map(|(path, _)| path.clone());
                        if connected.as_ref().map(|device| device.path.clone()) != active_path {
                            connected = match &active {
                                Some((path, wifi)) => connected_device(path, *wifi).await,
                                None => None,
                            };
                            access_point = None;
                            previous = None;
                        }
                        match &connected {
                            None => {
                                button.add_css_class("disconnected");
                                update_label(&label, DISCONNECTED);
                                previous = None;
                            }
                            Some(device) => {
                                button.remove_css_class("disconnected");
                                let counters = bytes(&device.interface, "rx_bytes")
                                    .zip(bytes(&device.interface, "tx_bytes"));
                                let now = std::time::Instant::now();
                                if alternate.get() {
                                    if let Some((rx, tx)) = counters {
                                        let (down, up) = previous
                                            .as_ref()
                                            .filter(|(known, ..)| known == &device.interface)
                                            .map_or((0, 0), |(_, old_rx, old_tx, instant)| {
                                                let elapsed = now
                                                    .duration_since(*instant)
                                                    .as_secs_f64()
                                                    .max(1.0);
                                                (
                                                    (rx.saturating_sub(*old_rx) as f64 / elapsed)
                                                        as u64,
                                                    (tx.saturating_sub(*old_tx) as f64 / elapsed)
                                                        as u64,
                                                )
                                            });
                                        update_label(
                                            &label,
                                            &format!("\u{2193}{} \u{2191}{}", rate(down), rate(up)),
                                        );
                                    }
                                } else if device.wifi {
                                    let path = device
                                        .wireless
                                        .as_ref()
                                        .and_then(|wireless| {
                                            cached::<String>(wireless, "ActiveAccessPoint")
                                        })
                                        .filter(|path| path != "/");
                                    if access_point.as_ref().map(|(known, _)| known)
                                        != path.as_ref()
                                    {
                                        access_point = match &path {
                                            Some(path) => system_proxy(path, NM_ACCESS_POINT)
                                                .await
                                                .map(|proxy| (path.clone(), proxy)),
                                            None => None,
                                        };
                                    }
                                    if let Some((_, access_point)) = &access_point {
                                        let ssid = cached::<Vec<u8>>(access_point, "Ssid")
                                            .map(|bytes| {
                                                String::from_utf8_lossy(&bytes).into_owned()
                                            })
                                            .unwrap_or_default();
                                        if ssid.is_empty() {
                                            update_label(
                                                &label,
                                                &format!("{WIFI} {}", device.interface),
                                            );
                                        } else {
                                            let strength = cached::<u8>(access_point, "Strength")
                                                .unwrap_or_default();
                                            let icon = ICONS[strength.min(100) as usize * 4 / 100];
                                            update_label(&label, &format!("{icon} {ssid}"));
                                        }
                                    } else {
                                        update_label(
                                            &label,
                                            &format!("{WIFI} {}", device.interface),
                                        );
                                    }
                                } else {
                                    update_label(
                                        &label,
                                        &format!("{ETHERNET} {}", device.interface),
                                    );
                                }
                                previous = counters
                                    .map(|(rx, tx)| (device.interface.clone(), rx, tx, now));
                            }
                        }
                        None
                    }
                    None => Some("brak połączenia z D-Bus systemowym".to_owned()),
                };
                if let Some(reason) = failure {
                    if let Some(wifi_menu) = &mut wifi_menu {
                        wifi_menu.refresh(None).await;
                    }
                    if failing.as_deref() != Some(reason.as_str()) {
                        eprintln!("mangobar-rs: NetworkManager: {reason}; retrying with backoff");
                        failing = Some(reason);
                    }
                    glib::timeout_future(backoff).await;
                    backoff = (backoff * 2).min(Duration::from_secs(60));
                } else {
                    glib::timeout_future(NM_REFRESH).await;
                }
            }
        }
    });
    button
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_sample_counts_idle_and_iowait_as_idle() {
        let sample = cpu_sample_from("cpu  100 0 50 800 50 0 0 0 0 0\ncpu0 1 2 3 4\n").unwrap();
        assert_eq!(sample.idle, 850);
        assert_eq!(sample.total, 1000);
    }

    #[test]
    fn cpu_sample_requires_the_aggregate_cpu_line() {
        assert!(cpu_sample_from("intr 1 2 3\n").is_none());
        assert!(cpu_sample_from("").is_none());
        assert!(cpu_sample_from("cpu  1 2 3\n").is_none());
    }
}
