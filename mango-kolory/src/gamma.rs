use crate::{Mode, Result};
use rustix::event::{PollFd, PollFlags, poll};
use std::{
    collections::HashMap,
    io::{Seek, Write},
    os::fd::AsFd,
    path::PathBuf,
    process::Command,
};
use wayland_client::{
    Connection, Dispatch, QueueHandle,
    protocol::{wl_output, wl_registry},
};
use wayland_protocols_wlr::gamma_control::v1::client::{
    zwlr_gamma_control_manager_v1::ZwlrGammaControlManagerV1,
    zwlr_gamma_control_v1::{self, ZwlrGammaControlV1},
};

#[derive(Default)]
struct State {
    manager: Option<ZwlrGammaControlManagerV1>,
    outputs: HashMap<u32, Output>,
}

struct Output {
    proxy: wl_output::WlOutput,
    name: Option<String>,
    control: Option<ZwlrGammaControlV1>,
    size: Option<u32>,
    temperature: Option<u16>,
    failed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        queue: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                state.outputs.insert(
                    name,
                    Output {
                        proxy: registry.bind(name, version.min(4), queue, name),
                        name: None,
                        control: None,
                        size: None,
                        temperature: None,
                        failed: false,
                    },
                );
            }
            wl_registry::Event::Global {
                name, interface, ..
            } if interface == "zwlr_gamma_control_manager_v1" => {
                state.manager = Some(registry.bind(name, 1, queue, ()));
            }
            wl_registry::Event::GlobalRemove { name } => {
                if let Some(output) = state.outputs.remove(&name) {
                    if let Some(control) = output.control {
                        control.destroy();
                    }
                    if wayland_client::Proxy::version(&output.proxy) >= 3 {
                        output.proxy.release();
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_output::WlOutput, u32> for State {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            if let Some(output) = state.outputs.get_mut(id) {
                output.name = Some(name);
            }
        }
    }
}

impl Dispatch<ZwlrGammaControlV1, u32> for State {
    fn event(
        state: &mut Self,
        control: &ZwlrGammaControlV1,
        event: zwlr_gamma_control_v1::Event,
        id: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(output) = state.outputs.get_mut(id) else {
            return;
        };
        match event {
            zwlr_gamma_control_v1::Event::GammaSize { size } => output.size = Some(size),
            zwlr_gamma_control_v1::Event::Failed => {
                eprintln!(
                    "Gamma niedostępna na wyjściu {}",
                    output.name.as_deref().unwrap_or("?")
                );
                control.destroy();
                output.control = None;
                output.failed = true;
            }
            _ => {}
        }
    }
}

wayland_client::delegate_noop!(State: ignore ZwlrGammaControlManagerV1);

fn apply(control: &ZwlrGammaControlV1, size: u32, temperature: u16) -> Result<()> {
    // Scale each channel to the white points used by our existing three presets.
    let gains = if temperature < 4500 {
        interpolate(
            [65535, 50112, 32558],
            [65535, 57108, 45539],
            temperature - 3500,
            1000,
        )
    } else {
        interpolate([65535, 57108, 45539], [65535; 3], temperature - 4500, 2000)
    };
    if size < 2 {
        return Err(format!("nieprawidłowy rozmiar tablicy gamma: {size}").into());
    }
    let mut ramp = Vec::new();
    for gain in gains {
        for index in 0..size {
            let value = (u64::from(gain) * u64::from(index) / u64::from(size - 1)) as u16;
            ramp.extend(value.to_ne_bytes());
        }
    }
    let mut file = tempfile::tempfile()?;
    file.write_all(&ramp)?;
    file.rewind()?;
    control.set_gamma(file.as_fd());
    Ok(())
}

fn interpolate(low: [u32; 3], high: [u32; 3], offset: u16, span: u32) -> [u32; 3] {
    std::array::from_fn(|i| low[i] + (high[i] - low[i]) * u32::from(offset) / span)
}

pub fn run(
    mode: Mode,
    latitude: f64,
    longitude: f64,
    temperatures: [u16; 2],
    selected: Option<String>,
) -> Result<()> {
    let connection = Connection::connect_to_env()?;
    let mut queue = connection.new_event_queue();
    let handle = queue.handle();
    let _registry = connection.display().get_registry(&handle, ());
    let mut state = State::default();
    queue.roundtrip(&mut state)?;
    let manager = state
        .manager
        .clone()
        .ok_or("kompozytor nie udostępnia wlr-gamma-control")?;
    queue.roundtrip(&mut state)?;

    let runtime_dir = std::env::var_os("RUNTIME_DIRECTORY").map(PathBuf::from);
    let mut published_phase = None;
    let mut ready = false;
    loop {
        queue.dispatch_pending(&mut state)?;
        let mut requested = false;
        for (&id, output) in &mut state.outputs {
            if selected
                .as_ref()
                .is_some_and(|name| output.name.as_ref() != Some(name))
            {
                continue;
            }
            if output.control.is_none() && !output.failed {
                output.control = Some(manager.get_gamma_control(&output.proxy, &handle, id));
                requested = true;
            }
        }
        if requested {
            queue.roundtrip(&mut state)?;
        }

        let (temperature, is_day) = mode.colors(latitude, longitude, temperatures);
        let mut changed = false;
        for output in state.outputs.values_mut() {
            if let (Some(control), Some(size)) = (&output.control, output.size) {
                if output.temperature != Some(temperature) {
                    apply(control, size, temperature)?;
                    output.temperature = Some(temperature);
                    changed = true;
                }
            }
        }
        if changed {
            queue.roundtrip(&mut state)?;
        }
        let applied = state
            .outputs
            .values()
            .any(|o| o.control.is_some() && o.temperature.is_some());
        if changed && applied {
            println!("setting temperature to {temperature} K");
        }
        if applied && published_phase != Some(is_day) {
            if let Some(directory) = &runtime_dir {
                let mut file = tempfile::NamedTempFile::new_in(directory)?;
                writeln!(file, "{}", if is_day { "day" } else { "night" })?;
                file.persist(directory.join("phase"))?;
            }
            published_phase = Some(is_day);
        }
        if !ready {
            if !applied {
                return Err("brak wyjścia z dostępną korekcją gamma".into());
            }
            if std::env::var_os("NOTIFY_SOCKET").is_some()
                && !Command::new("systemd-notify")
                    .arg("--ready")
                    .status()?
                    .success()
            {
                return Err("nie udało się potwierdzić gotowości usługi".into());
            }
            ready = true;
        }

        queue.flush()?;
        if let Some(read) = queue.prepare_read() {
            let mut fds = [PollFd::new(&connection, PollFlags::IN)];
            let interval = rustix::event::Timespec {
                tv_sec: 5,
                tv_nsec: 0,
            };
            match poll(&mut fds, Some(&interval)) {
                Ok(0) | Err(rustix::io::Errno::INTR) => {}
                Ok(_) => {
                    read.read()?;
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}
