mod holidays;
mod mail;
mod metrics;
mod screen_colors;
mod timer;
mod tray;
mod visualizer;
mod wifi_band;
mod headphones;

use gtk::{gio, glib, prelude::*};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde::Deserialize;
use std::{cell::Cell, ffi::OsStr, rc::Rc, time::Duration};

#[derive(Deserialize)]
struct MonitorList {
    monitors: Vec<Monitor>,
}

#[derive(Deserialize)]
struct Monitor {
    active: bool,
    layout_symbol: String,
    tags: Vec<Tag>,
    active_client: Option<Client>,
    #[serde(default)]
    hide_clients: u32,
}

#[derive(Deserialize, PartialEq)]
struct Tag {
    index: u32,
    is_active: bool,
    is_urgent: bool,
    #[serde(default)]
    name: Option<String>,
    client_count: u32,
}

#[derive(Deserialize)]
struct Client {
    title: String,
}

fn run_command(args: &[&OsStr]) {
    let result = gio::Subprocess::newv(args, gio::SubprocessFlags::STDOUT_SILENCE);
    match result {
        Ok(process) => process.wait_check_async(gio::Cancellable::NONE, |result| {
            if let Err(error) = result {
                eprintln!("mangobar-rs: {error}");
            }
        }),
        Err(error) => eprintln!("mangobar-rs: {error}"),
    }
}

fn update_label(label: &gtk::Label, text: &str) {
    if label.label() != text {
        label.set_label(text);
    }
}

fn clear(box_: &gtk::Box) {
    while let Some(child) = box_.first_child() {
        box_.remove(&child);
    }
}

struct TagButton {
    index: u32,
    button: gtk::Button,
}

fn set_class(widget: &gtk::Widget, class: &str, enabled: bool) {
    if enabled == widget.has_css_class(class) {
        return;
    }
    if enabled {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn apply_tag(button: &gtk::Button, tag: &Tag) {
    let text = tag.name.clone().unwrap_or_else(|| match tag.index {
        4 => "编".to_owned(),
        5 => "网".to_owned(),
        index => index.to_string(),
    });
    if button.label().as_deref() != Some(text.as_str()) {
        button.set_label(&text);
    }
    set_class(button.upcast_ref(), "occupied", tag.client_count > 0);
    set_class(button.upcast_ref(), "active", tag.is_active);
    set_class(button.upcast_ref(), "urgent", tag.is_urgent);
}

fn tag_button(tag: &Tag) -> gtk::Button {
    let button = gtk::Button::new();
    button.add_css_class("tag");
    let command = format!("view,{}", tag.index);
    button.connect_clicked(move |_| {
        run_command(&["mmsg", "dispatch", &command].map(OsStr::new));
    });
    let right = gtk::GestureClick::new();
    right.set_button(3);
    let command = format!("toggleview,{}", tag.index);
    right.connect_released(move |_, _, _, _| {
        run_command(&["mmsg", "dispatch", &command].map(OsStr::new));
    });
    button.add_controller(right);
    button
}

fn children(container: &gtk::Box) -> Vec<gtk::Widget> {
    let mut children = Vec::new();
    let mut child = container.first_child();
    while let Some(widget) = child {
        child = widget.next_sibling();
        children.push(widget);
    }
    children
}

/// Reuses existing tag buttons so changing workspace does not rebuild the row.
fn update_tags(container: &gtk::Box, cache: &mut Vec<TagButton>, tags: &[Tag]) {
    let visible: Vec<&Tag> = tags
        .iter()
        .filter(|tag| tag.is_active || tag.is_urgent || tag.client_count > 0)
        .collect();
    cache.retain(|entry| {
        let keep = visible.iter().any(|tag| tag.index == entry.index);
        if !keep {
            container.remove(&entry.button);
        }
        keep
    });
    for tag in &visible {
        if !cache.iter().any(|entry| entry.index == tag.index) {
            let button = tag_button(tag);
            container.append(&button);
            cache.push(TagButton {
                index: tag.index,
                button,
            });
        }
    }
    for tag in &visible {
        if let Some(entry) = cache.iter().find(|entry| entry.index == tag.index) {
            apply_tag(&entry.button, tag);
        }
    }
    let desired: Vec<gtk::Widget> = visible
        .iter()
        .filter_map(|tag| {
            cache
                .iter()
                .find(|entry| entry.index == tag.index)
                .map(|entry| entry.button.clone().upcast())
        })
        .collect();
    if children(container) != desired {
        let mut previous = None;
        for widget in &desired {
            container.reorder_child_after(widget, previous.as_ref());
            previous = Some(widget.clone());
        }
    }
}

async fn follow_mango(tags: gtk::Box, layout: gtk::Label, title: gtk::Label, hidden: gtk::Label) {
    let mut backoff = Duration::from_secs(2);
    let mut failing: Option<String> = None;
    let mut cache: Vec<TagButton> = Vec::new();
    loop {
        let disconnected = if glib::find_program_in_path("mmsg").is_none() {
            "Brak programu mmsg w PATH"
        } else {
            "Brak połączenia z MangoWC"
        };
        let failure = match gio::Subprocess::newv(
            &["mmsg".as_ref(), "watch".as_ref(), "all-monitors".as_ref()],
            gio::SubprocessFlags::STDOUT_PIPE,
        ) {
            Ok(process) => {
                let failure = if let Some(stdout) = process.stdout_pipe() {
                    if failing.take().is_some() {
                        eprintln!("mangobar-rs: mmsg watch: reconnected");
                    }
                    backoff = Duration::from_secs(2);
                    let reader = gio::DataInputStream::new(&stdout);
                    let mut previous = Vec::new();
                    while let Ok(Some(line)) =
                        reader.read_line_utf8_future(glib::Priority::DEFAULT).await
                    {
                        let Ok(status) = serde_json::from_str::<MonitorList>(&line) else {
                            continue;
                        };
                        let Some(monitor) =
                            status.monitors.into_iter().find(|monitor| monitor.active)
                        else {
                            continue;
                        };
                        if previous != monitor.tags {
                            update_tags(&tags, &mut cache, &monitor.tags);
                            previous = monitor.tags;
                        }
                        update_label(&layout, &monitor.layout_symbol);
                        hidden.set_visible(monitor.hide_clients > 0);
                        update_label(&hidden, &format!(" {}", monitor.hide_clients));
                        let window_title = monitor
                            .active_client
                            .as_ref()
                            .map_or("", |client| client.title.as_str());
                        if title.label() != window_title {
                            title.set_label(window_title);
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
        clear(&tags);
        cache.clear();
        layout.set_label("");
        hidden.set_visible(false);
        update_label(&title, disconnected);
        if let Some(reason) = failure {
            if failing.as_deref() != Some(reason.as_str()) {
                eprintln!("mangobar-rs: mmsg watch: {reason}; retrying with backoff");
                failing = Some(reason);
            }
            glib::timeout_future(backoff).await;
            backoff = (backoff * 2).min(Duration::from_secs(60));
        }
    }
}

fn update_clocks(date: &gtk::MenuButton, clock: &gtk::Label) {
    if let Ok(now) = glib::DateTime::now_local() {
        if let Ok(text) = now.format(" %b%d·%A")
            && date.label().as_deref() != Some(text.as_str())
        {
            date.set_label(&text);
        }
        if let Ok(text) = now.format(" %H:%M") {
            update_label(clock, &text);
        }
    }
}

fn label(text: &str, class: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class(class);
    label
}

fn calendar_grid() -> gtk::Calendar {
    let calendar = gtk::Calendar::new();
    calendar.set_show_heading(false);
    calendar.set_can_target(false);
    calendar.set_focusable(false);
    calendar
}

fn year_grid(year: i32, now: &glib::DateTime) -> gtk::Grid {
    let grid = gtk::Grid::builder()
        .column_spacing(12)
        .row_spacing(10)
        .column_homogeneous(true)
        .build();
    for month in 1..=12 {
        let Ok(first_day) = glib::DateTime::from_local(year, month, 1, 12, 0, 0.0) else {
            continue;
        };
        let card = gtk::Box::new(gtk::Orientation::Vertical, 2);
        card.add_css_class("year-month");
        if let Ok(name) = first_day.format("%B") {
            card.append(&label(&name, "month-heading"));
        }
        let calendar = calendar_grid();
        if year == now.year() && month == now.month() {
            card.add_css_class("current-month");
            calendar.select_day(now);
        } else {
            calendar.select_day(&first_day);
        }
        holidays::mark_irish_holidays(&calendar, &first_day);
        card.append(&calendar);
        let index = month - 1;
        grid.attach(&card, index % 4, index / 4, 1, 1);
    }
    grid
}

fn month_picker() -> gtk::MenuButton {
    let calendar = calendar_grid();
    let heading = label("", "month-heading");
    let toggle = gtk::ToggleButton::with_label("Cały rok");
    toggle.add_css_class("calendar-view-toggle");

    let previous = gtk::Button::with_label("‹");
    previous.set_tooltip_text(Some("Poprzedni rok"));
    previous.add_css_class("calendar-view-toggle");
    let next = gtk::Button::with_label("›");
    next.set_tooltip_text(Some("Następny rok"));
    next.add_css_class("calendar-view-toggle");
    let navigation = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    navigation.append(&previous);
    navigation.append(&next);
    navigation.set_visible(false);

    let header = gtk::CenterBox::new();
    header.set_start_widget(Some(&navigation));
    header.set_center_widget(Some(&heading));
    header.set_end_widget(Some(&toggle));

    let year = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Automatic)
        .min_content_width(460)
        .propagate_natural_width(true)
        .propagate_natural_height(true)
        .build();
    let views = gtk::Stack::new();
    views.set_hhomogeneous(false);
    views.set_vhomogeneous(false);
    views.add_named(&calendar, Some("month"));
    views.add_named(&year, Some("year"));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 6);
    content.append(&header);
    content.append(&views);
    content.append(&label("Święto publiczne w Irlandii", "holiday-legend"));

    let show_month = {
        let (calendar, heading, views) = (calendar.clone(), heading.clone(), views.clone());
        move || {
            if let Ok(now) = glib::DateTime::now_local() {
                calendar.select_day(&now);
                holidays::mark_irish_holidays(&calendar, &now);
                if let Ok(month) = now.format("%B %Y") {
                    heading.set_label(&month);
                }
            }
            views.set_visible_child(&calendar);
        }
    };
    let displayed_year = Rc::new(Cell::new(0));
    let show_year = {
        let (heading, year, displayed_year) =
            (heading.clone(), year.clone(), displayed_year.clone());
        move |requested, now: &glib::DateTime| {
            let requested = i32::clamp(requested, 1, 9999);
            displayed_year.set(requested);
            heading.set_label(&requested.to_string());
            year.set_child(Some(&year_grid(requested, now)));
        }
    };
    for (control, offset) in [(previous, -1), (next, 1)] {
        let displayed_year = displayed_year.clone();
        let show_year = show_year.clone();
        control.connect_clicked(move |_| {
            if let Ok(now) = glib::DateTime::now_local() {
                show_year(displayed_year.get() + offset, &now);
            }
        });
    }
    toggle.connect_toggled({
        let show_month = show_month.clone();
        move |toggle| {
            if toggle.is_active() {
                if let Ok(now) = glib::DateTime::now_local() {
                    show_year(now.year() + 1, &now);
                    navigation.set_visible(true);
                    views.set_visible_child(&year);
                    toggle.set_label("Miesiąc");
                }
            } else {
                navigation.set_visible(false);
                show_month();
                toggle.set_label("Cały rok");
            }
        }
    });

    let popover = gtk::Popover::new();
    popover.add_css_class("month-popover");
    popover.set_position(gtk::PositionType::Top);
    popover.set_child(Some(&content));
    popover.connect_show(move |_| {
        if toggle.is_active() {
            toggle.set_active(false);
        } else {
            show_month();
        }
    });

    let button = gtk::MenuButton::new();
    button.add_css_class("date-trigger");
    button.set_tooltip_text(Some("Pokaż bieżący miesiąc"));
    button.set_popover(Some(&popover));
    button
}

fn build(app: &gtk::Application) {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("MangoBar Rust")
        .build();
    window.init_layer_shell();
    window.set_namespace(Some("mangobar-rs"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_exclusive_zone(0);
    for edge in [Edge::Left, Edge::Right, Edge::Bottom] {
        window.set_anchor(edge, true);
    }

    window.add_css_class("bar-window");
    window.set_default_size(-1, 24);
    let bar = gtk::CenterBox::new();
    bar.add_css_class("bar");

    let left = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let apps = gtk::Button::with_label("\u{f303}");
    apps.set_tooltip_text(Some("Otwórz aplikacje"));
    apps.add_css_class("apps");
    apps.connect_clicked(|_| {
        let launcher = glib::home_dir().join(".local/bin/fzf-ultra");
        run_command(&[launcher.as_os_str(), OsStr::new("toggle")]);
    });
    let tags = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let layout = label("", "chip");
    let title = label("", "title");
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title.set_xalign(0.0);
    left.append(&apps);
    left.append(&tags);
    left.append(&layout);
    left.append(&title);
    bar.set_start_widget(Some(&left));

    let date = month_picker();
    let clock = label("", "chip");
    update_clocks(&date, &clock);
    glib::timeout_add_seconds_local(1, {
        let date = date.clone();
        let clock = clock.clone();
        move || {
            update_clocks(&date, &clock);
            glib::ControlFlow::Continue
        }
    });
    let center = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let mut visualizer_balance = 0;
    if let Some(visualizer) = visualizer::build() {
        let (_, width, _, _) = visualizer.measure(gtk::Orientation::Horizontal, -1);
        visualizer_balance = width + 4;
        center.append(&visualizer);
    }
    center.append(&date);
    if visualizer_balance > 0 {
        let spacer = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        spacer.set_size_request(visualizer_balance, -1);
        center.append(&spacer);
    }
    bar.set_center_widget(Some(&center));

    let right = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    let hidden = label("", "chip");
    hidden.set_visible(false);
    let tray = tray::build();
    let network = metrics::network(label("󰖪", "value"));
    let cpu = label(" —", "chip");
    cpu.add_css_class("white-widget");
    let memory = label(" —", "chip");
    memory.add_css_class("white-widget");
    metrics::system_usage(cpu.clone(), memory.clone());
    let audio = metrics::audio(label("󰝟 —", "value"));
    right.append(&hidden);
    right.append(&tray);
    right.append(&network);
    if let Some(mail) = mail::build() {
        right.append(&mail);
    }
    right.append(&cpu);
    right.append(&clock);
    right.append(&timer::build());
    if glib::home_dir().join(".local/bin/mango-kolory").is_file() {
        right.append(&screen_colors::build());
    }
    right.append(&memory);
    right.append(&headphones::build());
    right.append(&audio);
    bar.set_end_widget(Some(&right));
    window.set_child(Some(&bar));
    let style = gtk::CssProvider::new();
    let mut css = include_str!("../style.css").to_owned();
    let config_dir = glib::user_config_dir().join("mangobar-rs");
    if let Ok(theme_css) = std::fs::read_to_string(config_dir.join("style.css")) {
        css.clear();
        css.push_str(&theme_css);
    }
    if let Ok(cal_css) = std::fs::read_to_string(config_dir.join("calendar.css")) {
        css.push('\n');
        css.push_str(&cal_css);
    }
    style.load_from_data(&css);
    gtk::style_context_add_provider_for_display(
        &gtk::prelude::WidgetExt::display(&window),
        &style,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    glib::MainContext::default().spawn_local(follow_mango(tags, layout, title, hidden));
    window.present();
}

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("io.github.rpaloha.MangoBarRust")
        .build();
    app.connect_activate(|app| {
        if let Some(window) = app.active_window() {
            window.present();
        } else {
            build(app);
        }
    });
    app.run()
}
