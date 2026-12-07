use gtk::{gio, glib, prelude::*};
use std::{ffi::OsStr, fs};

pub fn build() -> gtk::MenuButton {
    let menu = gtk::MenuButton::builder()
        .icon_name("weather-clear-symbolic")
        .tooltip_text("Temperatura barwowa ekranu")
        .build();
    update_icon(&menu);
    let weak_menu = menu.downgrade();
    glib::timeout_add_seconds_local(1, move || {
        let Some(menu) = weak_menu.upgrade() else {
            return glib::ControlFlow::Break;
        };
        update_icon(&menu);
        glib::ControlFlow::Continue
    });

    let popover = gtk::Popover::new();
    let controls = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let error = gtk::Label::new(None);
    error.set_visible(false);

    for (mode, title) in [
        ("auto", "Automatycznie"),
        ("dzien", "Dzień"),
        ("noc", "Noc"),
    ] {
        let choice = gtk::Button::with_label(title);
        controls.append(&choice);
        let (controls, error, popover) =
            (controls.downgrade(), error.downgrade(), popover.downgrade());
        choice.connect_clicked(move |_| {
            let (Some(controls), Some(error), Some(popover)) =
                (controls.upgrade(), error.upgrade(), popover.upgrade())
            else {
                return;
            };
            let command = glib::home_dir().join(".local/bin/mango-kolory");
            error.set_visible(false);
            match gio::Subprocess::newv(
                &[command.as_os_str(), OsStr::new(mode)],
                gio::SubprocessFlags::NONE,
            ) {
                Ok(process) => {
                    controls.set_sensitive(false);
                    process.wait_check_async(gio::Cancellable::NONE, move |result| {
                        controls.set_sensitive(true);
                        match result {
                            Ok(()) => popover.popdown(),
                            Err(details) => {
                                eprintln!("mango-kolory {mode}: {details}");
                                error.set_visible(true);
                            }
                        }
                    });
                }
                Err(details) => {
                    eprintln!("mango-kolory {mode}: {details}");
                    error.set_visible(true);
                }
            }
        });
    }

    error.set_label("Nie udało się zmienić kolorów");
    controls.append(&error);
    popover.set_child(Some(&controls));
    menu.set_popover(Some(&popover));
    menu
}

fn update_icon(menu: &gtk::MenuButton) {
    let path = glib::user_runtime_dir().join("mango-kolory/phase");
    let phase = fs::read_to_string(path).unwrap_or_default();
    let icon = if phase.trim() == "night" {
        "weather-clear-night-symbolic"
    } else {
        "weather-clear-symbolic"
    };
    if menu.icon_name().as_deref() != Some(icon) {
        menu.set_icon_name(icon);
    }
}
