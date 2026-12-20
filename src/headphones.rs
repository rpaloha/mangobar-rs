use gtk::{gio, glib, prelude::*};
use std::ffi::OsStr;

struct Choice<'a> {
    label: &'a str,
    sink: &'a str,
}

const CHOICES: &[Choice<'static>] = &[
    Choice {
        label: "AKG K271 MKII",
        sink: "akg_eq_input",
    },
    Choice {
        label: "Sennheiser HD 599",
        sink: "hd599_eq_input",
    },
];

pub fn build() -> gtk::MenuButton {
    let button = gtk::MenuButton::builder()
        .label("󰋋")
        .tooltip_text("Wybierz profil słuchawek")
        .build();
    let popover = gtk::Popover::new();
    let list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    popover.set_child(Some(&list));

    let status = gtk::Label::new(Some("Wybór przez wpctl/pactl"));
    status.add_css_class("dim-label");
    status.set_xalign(0.0);

    for choice in CHOICES {
        let row = gtk::Button::with_label(choice.label);
        let sink = choice.sink.to_string();
        let (popover_ref, button_ref) = (popover.downgrade(), button.downgrade());
        row.connect_clicked(move |_| {
            let Some(popover) = popover_ref.upgrade() else {
                return;
            };
            let Some(button) = button_ref.upgrade() else {
                return;
            };
            let args = ["pactl", "set-default-sink", &sink].map(OsStr::new);
            match gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
                Ok(_) => {
                    button.set_label(choice_label(&sink));
                    popover.popdown();
                }
                Err(error) => {
                    eprintln!("mangobar-rs: headphones switch: {error}");
                    run_notify("Nie udało się przełączyć słuchawek.");
                }
            }
        });
        list.append(&row);
    }

    list.append(&status);
    button.set_popover(Some(&popover));

    // Refresh label from current default sink.
    refresh_label(&button);
    glib::timeout_add_seconds_local(5, {
        let button = button.downgrade();
        move || {
            let Some(button) = button.upgrade() else {
                return glib::ControlFlow::Break;
            };
            refresh_label(&button);
            glib::ControlFlow::Continue
        }
    });

    button
}

fn choice_label(sink: &str) -> &'static str {
    match sink {
        "akg_eq_input" => "󰋋 AKG",
        "hd599_eq_input" => "󰋋 HD 599",
        _ => "󰋋",
    }
}

fn refresh_label(button: &gtk::MenuButton) {
    let args = ["pactl", "get-default-sink"].map(OsStr::new);
    let process = match gio::Subprocess::newv(
        &args,
        gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE,
    ) {
        Ok(process) => process,
        Err(_) => return,
    };
    let button = button.downgrade();
    process.communicate_utf8_async(None::<String>, gio::Cancellable::NONE, move |result| {
        let Some(button) = button.upgrade() else {
            return;
        };
        let Ok((stdout, _stderr)) = result else {
            return;
        };
        let sink = stdout.unwrap_or_default().trim().to_owned();
        let label = choice_label(&sink);
        if button.label().as_deref() != Some(label) {
            button.set_label(label);
        }
    });
}

fn run_notify(message: &str) {
    let args = ["notify-send", "MangoBar", message].map(OsStr::new);
    if let Err(error) = gio::Subprocess::newv(&args, gio::SubprocessFlags::NONE) {
        eprintln!("mangobar-rs: notify: {error}");
    }
}
