use gtk::{gio, glib, prelude::*};
use std::{
    cell::{Cell, RefCell},
    f32::consts::TAU,
    ffi::OsStr,
    rc::Rc,
    time::{Duration, SystemTime},
};

pub fn build() -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .label("Timer")
        .tooltip_text("Minutnik")
        .build();
    button.add_css_class("white-widget");
    let popover = gtk::Popover::new();
    let controls = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let minutes = gtk::SpinButton::with_range(1.0, 180.0, 1.0);
    minutes.set_value(10.0);
    controls.append(&gtk::Label::new(Some("Minuty")));
    controls.append(&minutes);
    let start = gtk::Button::with_label("Start");
    let clear = gtk::Button::with_label("Anuluj / wycisz");
    clear.set_sensitive(false);
    controls.append(&start);
    controls.append(&clear);
    popover.set_child(Some(&controls));
    button.set_popover(Some(&popover));

    let deadline = Rc::new(Cell::new(None::<SystemTime>));
    let alarm = Rc::new(Cell::new(None::<gio::Subprocess>));
    let tick = Rc::new(RefCell::new(None::<glib::SourceId>));
    start.connect_clicked({
        let (deadline, alarm, tick, clear) =
            (deadline.clone(), alarm.clone(), tick.clone(), clear.clone());
        let button = button.downgrade();
        move |_| {
            let Some(button) = button.upgrade() else {
                return;
            };
            stop_alarm(&alarm);
            let seconds = minutes.value_as_int() as u64 * 60;
            deadline.set(Some(SystemTime::now() + Duration::from_secs(seconds)));
            button.remove_css_class("timer-expired");
            show_remaining(&button, seconds);
            clear.set_sensitive(true);
            button.popdown();
            start_ticking(&tick, &deadline, &alarm, &button);
        }
    });
    clear.connect_clicked({
        let (deadline, alarm, tick) = (deadline.clone(), alarm.clone(), tick.clone());
        let button = button.downgrade();
        move |clear| {
            let Some(button) = button.upgrade() else {
                return;
            };
            stop_alarm(&alarm);
            deadline.set(None);
            stop_ticking(&tick);
            button.remove_css_class("timer-expired");
            button.set_label("Timer");
            clear.set_sensitive(false);
            button.popdown();
        }
    });
    button
}

/// Runs the 250 ms update loop only while a countdown is armed.
fn start_ticking(
    tick: &Rc<RefCell<Option<glib::SourceId>>>,
    deadline: &Rc<Cell<Option<SystemTime>>>,
    alarm: &Rc<Cell<Option<gio::Subprocess>>>,
    button: &gtk::MenuButton,
) {
    stop_ticking(tick);
    let ticked = tick.clone();
    let (deadline, alarm, button) = (deadline.clone(), alarm.clone(), button.downgrade());
    let source = glib::timeout_add_local(Duration::from_millis(250), move || {
        let Some(button) = button.upgrade() else {
            *ticked.borrow_mut() = None;
            stop_alarm(&alarm);
            return glib::ControlFlow::Break;
        };
        let Some(end) = deadline.get() else {
            *ticked.borrow_mut() = None;
            return glib::ControlFlow::Break;
        };
        match end.duration_since(SystemTime::now()) {
            Ok(remaining) => show_remaining(&button, remaining.as_secs_f64().ceil() as u64),
            Err(_) => {
                deadline.set(None);
                button.set_label("CZAS!");
                button.add_css_class("timer-expired");
                alarm.set(play_alarm());
                notify_expired();
                *ticked.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
        }
        glib::ControlFlow::Continue
    });
    *tick.borrow_mut() = Some(source);
}

fn stop_ticking(tick: &RefCell<Option<glib::SourceId>>) {
    if let Some(source) = tick.borrow_mut().take() {
        source.remove();
    }
}

fn show_remaining(button: &gtk::MenuButton, seconds: u64) {
    let text = format!("{:02}:{:02}", seconds / 60, seconds % 60);
    if button.label().as_deref() != Some(text.as_str()) {
        button.set_label(&text);
    }
}

fn stop_alarm(alarm: &Cell<Option<gio::Subprocess>>) {
    if let Some(process) = alarm.take() {
        process.force_exit();
    }
}

fn notify_expired() {
    let args = [
        "/usr/bin/notify-send",
        "-a",
        "MangoBar",
        "-i",
        "alarm-symbolic",
        "Minutnik",
        "Czas minął.",
    ];
    if let Err(error) = gio::Subprocess::newv(&args.map(OsStr::new), gio::SubprocessFlags::NONE) {
        eprintln!("mangobar-rs: timer notification: {error}");
    }
}

fn play_alarm() -> Option<gio::Subprocess> {
    const RATE: usize = 16000;
    let args = [
        "/usr/bin/pw-play",
        "--raw",
        "--rate=16000",
        "--channels=1",
        "--format=s16",
        "--media-role=Notification",
        "-",
    ];
    let process =
        match gio::Subprocess::newv(&args.map(OsStr::new), gio::SubprocessFlags::STDIN_PIPE) {
            Ok(process) => process,
            Err(error) => {
                eprintln!("mangobar-rs: timer audio: {error}");
                return None;
            }
        };
    let samples: Vec<u8> = (0..RATE * 6)
        .flat_map(|sample| {
            let beat = sample % (RATE / 2);
            let envelope = (beat as f32 / 160.0)
                .min(((RATE / 4) as f32 - beat as f32) / 160.0)
                .clamp(0.0, 1.0);
            let phase = TAU * 880.0 * sample as f32 / RATE as f32;
            ((phase.sin() * envelope * 8000.0) as i16).to_ne_bytes()
        })
        .collect();
    process.communicate_async(
        Some(&glib::Bytes::from_owned(samples)),
        gio::Cancellable::NONE,
        |result| {
            if let Err(error) = result {
                eprintln!("mangobar-rs: timer audio: {error}");
            }
        },
    );
    Some(process)
}
