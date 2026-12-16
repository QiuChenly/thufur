//! A machine's console: its picture, which offers the guest the window's
//! size, the keyboard, pointer and wheel as the guest's, and its removable
//! drives.
mod drag_out;
mod files;
mod folders;
mod hold;
mod lock;
mod media;
mod sensors;
mod tools;
mod usb;
mod ves;

use crate::{actions, app::App, i18n::gettext, keys, screen::Screen, settings::Settings};
use adw::prelude::*;
use drag_out::DragOut;
use folders::Folders;
use gtk::{gdk, gio, glib};
use hold::Hold;
use media::Media;
use std::{
    cell::Cell,
    rc::{Rc, Weak},
    sync::Arc,
    time::Duration,
};
use thufur_manager::{MachineView, Manager, Request, display::Info, session::Status};
use tools::Tools;
use usb::Usb;
use uuid::Uuid;
use ves::Ves;

/// How long the window's size settles before the guest is offered it.
const SETTLE: Duration = Duration::from_millis(250);
/// The refresh offered where the monitor gives none, in millihertz.
const REFRESH: u32 = 60_000;

pub struct Console {
    app: Weak<App>,
    window: adw::ApplicationWindow,
    title: adw::WindowTitle,
    more: gtk::MenuButton,
    media: Rc<Media>,
    folders: Rc<Folders>,
    usb: Rc<Usb>,
    tools: Rc<Tools>,
    ves: Ves,
    hold: Rc<Hold>,
    screen: Screen,
    id: Uuid,
    shown: Cell<u64>,
}

/// How near the top edge the pointer brings back a full-screen console's
/// header bar, and how far below it the bar hides again, in points.
const REVEAL: f64 = 2.0;
const CONCEAL: f64 = 96.0;

/// What the pointer holds, as the manager numbers its buttons: left 1,
/// middle 2 and right 4, then the wheel's up 8, down 16, left 32 and right 64.
#[derive(Default)]
struct Pointing {
    buttons: Cell<u8>,
    position: Cell<(u16, u16)>,
}

impl Console {
    pub fn new(app: &Rc<App>, view: &MachineView) -> Self {
        let id = view.machine.config.id;
        let screen = Screen::new();
        let title = adw::WindowTitle::new(&view.machine.config.name, "");
        let header = adw::HeaderBar::builder().title_widget(&title).build();
        let more = gtk::MenuButton::builder()
            .icon_name("view-more-symbolic")
            .tooltip_text(gettext("More"))
            .build();
        header.pack_end(&more);
        let content = adw::ToolbarView::new();
        content.add_top_bar(&header);
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&screen));
        content.set_content(Some(&toasts));
        let window = adw::ApplicationWindow::builder()
            .application(&app.application)
            .title(&view.machine.config.name)
            .default_width(1024)
            .default_height(800)
            .content(&content)
            .build();
        let full_screen = gio::SimpleAction::new_stateful("fullscreen", None, &false.to_variant());
        full_screen.connect_change_state({
            let window = window.downgrade();
            move |_, state| {
                if let (Some(window), Some(on)) =
                    (window.upgrade(), state.and_then(bool::from_variant))
                {
                    window.set_fullscreened(on);
                }
            }
        });
        let view_actions = gio::SimpleActionGroup::new();
        view_actions.add_action(&full_screen);
        window.insert_action_group("console", Some(&view_actions));
        // Every key goes to the guest, so full screen keeps its header bar
        // within the pointer's reach: over the picture, which keeps its size.
        window.connect_fullscreened_notify({
            let content = content.downgrade();
            move |window| {
                let Some(content) = content.upgrade() else {
                    return;
                };
                let on = window.is_fullscreen();
                full_screen.set_state(&on.to_variant());
                if on {
                    content.add_css_class("over-picture");
                } else {
                    content.remove_css_class("over-picture");
                }
                content.set_extend_content_to_top_edge(on);
                content.set_reveal_top_bars(!on);
            }
        });
        let edge = gtk::EventControllerMotion::new();
        edge.connect_motion({
            let (window, content, more) =
                (window.downgrade(), content.downgrade(), more.downgrade());
            move |_, _, y| {
                let (Some(window), Some(content), Some(more)) =
                    (window.upgrade(), content.upgrade(), more.upgrade())
                else {
                    return;
                };
                if !window.is_fullscreen() {
                    return;
                }
                if y <= REVEAL {
                    content.set_reveal_top_bars(true);
                } else if y > CONCEAL && !more.is_active() {
                    content.set_reveal_top_bars(false);
                }
            }
        });
        content.add_controller(edge);
        files::accept(app, id, &screen);
        let media = Media::new(app, id, &window);
        window.insert_action_group("media", Some(&media.group));
        let folders = Folders::new(app, id, &window);
        window.insert_action_group("folders", Some(&folders.group));
        let usb = Usb::new(app, id, &window);
        window.insert_action_group("usb", Some(&usb.group));
        let ves = Ves::new(app, id, &window);
        window.insert_action_group("ves", Some(&ves.group));
        let tools = Tools::new(app, &window, &media);
        window.insert_action_group("tools", Some(&tools.group));
        media.shown_changed.replace(Some(Box::new({
            let (tools, app) = (Rc::downgrade(&tools), Rc::downgrade(app));
            move || {
                if let (Some(tools), Some(app)) = (tools.upgrade(), app.upgrade())
                    && let Some(view) = app.view(id)
                {
                    tools.follow(&app, &view);
                }
            }
        })));
        more.connect_active_notify({
            let media = Rc::downgrade(&media);
            move |more| {
                if more.is_active()
                    && let Some(media) = media.upgrade()
                {
                    media.refresh();
                }
            }
        });
        let manager = Arc::clone(&app.manager);
        let send = move |request: Request| {
            // Input only joins the session's queue, so it goes at once.
            let _ = manager.request(request);
        };
        let pointing = Rc::new(Pointing::default());
        let hold = Hold::new(
            &screen,
            &window,
            Rc::new(send.clone()),
            id,
            Rc::clone(&pointing),
        );
        hold.on_change({
            let (window, title, toasts) =
                (window.downgrade(), title.downgrade(), toasts.downgrade());
            let app = Rc::downgrade(app);
            move |holding| {
                let (Some(window), Some(title), Some(toasts), Some(app)) = (
                    window.upgrade(),
                    title.upgrade(),
                    toasts.upgrade(),
                    app.upgrade(),
                ) else {
                    return;
                };
                let hint = gettext("Press Ctrl+Alt+R to release the pointer");
                if holding {
                    title.set_subtitle(hint);
                    // Full screen shows no title bar.
                    if window.is_fullscreen() {
                        toasts.add_toast(adw::Toast::new(hint));
                    }
                } else if let Some(view) = app.view(id) {
                    title.set_subtitle(&subtitle(&app, &view));
                }
            }
        });
        let console = Self {
            app: Rc::downgrade(app),
            window,
            title,
            more,
            media,
            folders,
            usb,
            tools,
            ves,
            hold,
            screen,
            id,
            shown: Cell::new(0),
        };
        console.keyboard(send.clone());
        console.pointer(send.clone(), pointing);
        console.sizes(send.clone());
        console.follow_settings(&app.settings.borrow());
        console.window.connect_is_active_notify({
            let (send, hold) = (send.clone(), Rc::downgrade(&console.hold));
            move |window| {
                let focused = window.is_active();
                if !focused {
                    send(Request::Release { id });
                }
                send(Request::Focus { id, focused });
                if let Some(hold) = hold.upgrade() {
                    hold.update();
                }
            }
        });
        let app_weak: Weak<App> = Rc::downgrade(app);
        console.window.connect_close_request({
            let send = send.clone();
            move |_| {
                send(Request::HostPointer { id, on: false });
                if let Some(app) = app_weak.upgrade() {
                    app.console_closed(id);
                }
                glib::Propagation::Proceed
            }
        });
        send(Request::HostPointer { id, on: true });
        console
    }

    /// Scales the screen as the preferences say, and offers the guest a
    /// size again, which their resolution may change.
    pub fn follow_settings(&self, settings: &Settings) {
        self.screen.set_smooth(settings.smooth_scaling);
        self.screen.queue_resize();
    }

    pub fn present(&self) {
        self.window.present();
        self.screen.grab_focus();
    }

    /// Follows the machine's state, name and actions; a console whose
    /// machine stopped closes, and says so by returning false.
    pub fn update(&self, view: Option<&MachineView>) -> bool {
        let (Some(view), Some(app)) = (view, self.app.upgrade()) else {
            self.window.destroy();
            return false;
        };
        if !view.state.status.active() {
            self.window.destroy();
            return false;
        }
        let name = &view.machine.config.name;
        self.window.set_title(Some(name));
        self.title.set_title(name);
        self.hold.follow(&view.state);
        if !self.hold.holding() {
            self.title.set_subtitle(&subtitle(&app, view));
        }
        let group = actions::machine(&app, view);
        self.window.insert_action_group("machine", Some(&group));
        // As the macOS app's Virtual Machine menu: Simulate, Disks (the fixed
        // disks, the drives, then File Sharing), USB Devices and Power, then
        // View, whose check items indent only it; the Tools stand apart
        // below. A section nested in another shows no separator.
        self.tools.follow(&app, view);
        self.ves.follow(&app, view);
        self.media.follow(&app, view);
        self.folders.follow(&app, view);
        self.usb.follow(&app, view);
        let disks = gio::Menu::new();
        disks.append_section(None, &self.media.fixed);
        disks.append_section(None, &self.media.drives);
        disks.append_section(None, &self.folders.menu);
        let items = gio::Menu::new();
        items.append_section(None, &self.ves.menu);
        items.append_submenu(Some(gettext("_Disks")), &disks);
        items.append_submenu(Some(gettext("_USB Devices")), &self.usb.menu);
        items.append_submenu(Some(gettext("_Power")), &actions::power_menu(view));
        items.append_submenu(Some(gettext("_View")), &view_menu());
        let menu = gio::Menu::new();
        menu.append_section(None, &items);
        menu.append_section(None, &self.tools.menu);
        self.more.set_menu_model(Some(&menu));
        true
    }

    /// Shows the machine's newest picture, if it changed.
    pub fn refresh(&self, manager: &Manager) {
        if let Some(snapshot) = manager.frame(self.id, self.shown.get()) {
            self.shown.set(snapshot.sequence);
            self.screen.show(&snapshot);
        }
    }

    fn keyboard(&self, send: impl Fn(Request) + Clone + 'static) {
        let id = self.id;
        // Captured before the window's own shortcuts, which the guest's keys
        // must not trigger.
        let keys = gtk::EventControllerKey::builder()
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        // A dialog over the console takes the keys itself.
        let window = self.window.downgrade();
        let dialog_open = move || {
            window
                .upgrade()
                .is_some_and(|window| window.visible_dialog().is_some())
        };
        let release = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::ALT_MASK;
        keys.connect_key_pressed({
            let (send, dialog_open) = (send.clone(), dialog_open.clone());
            let hold = Rc::downgrade(&self.hold);
            move |_, _, keycode, modifiers| {
                if dialog_open() {
                    return glib::Propagation::Proceed;
                }
                if keys::usage(keycode) == Some(keys::R) && modifiers.contains(release) {
                    if let Some(hold) = hold.upgrade() {
                        hold.release();
                    }
                    return glib::Propagation::Stop;
                }
                if let Some(usage) = keys::usage(keycode) {
                    send(Request::Key {
                        id,
                        usage,
                        down: true,
                    });
                }
                glib::Propagation::Stop
            }
        });
        keys.connect_key_released(move |_, _, keycode, _| {
            if dialog_open() {
                return;
            }
            if let Some(usage) = keys::usage(keycode) {
                send(Request::Key {
                    id,
                    usage,
                    down: false,
                });
            }
        });
        self.window.add_controller(keys);
    }

    fn pointer(&self, send: impl Fn(Request) + Clone + 'static, pointing: Rc<Pointing>) {
        let id = self.id;
        let point = {
            let (pointing, send, hold) =
                (Rc::clone(&pointing), send.clone(), Rc::clone(&self.hold));
            move |buttons: u8| {
                let (x, y) = pointing.position.get();
                send(Request::Pointer {
                    id,
                    x,
                    y,
                    dx: 0,
                    dy: 0,
                    buttons,
                    relative: hold.holding(),
                });
                if buttons == 0 {
                    hold.update();
                }
            }
        };
        let out = self.app.upgrade().map(|app| {
            let (pointing, send, hold) = (
                Rc::clone(&pointing),
                send.clone(),
                Rc::downgrade(&self.hold),
            );
            DragOut::new(&app, id, &self.screen, move || {
                pointing.buttons.set(0);
                send(Request::Release { id });
                if let Some(hold) = hold.upgrade() {
                    hold.update();
                }
            })
        });
        let motion = gtk::EventControllerMotion::new();
        motion.connect_motion({
            let (screen, pointing, point) =
                (self.screen.clone(), Rc::clone(&pointing), point.clone());
            let hold = Rc::downgrade(&self.hold);
            move |motion, x, y| {
                let holding = hold.upgrade().is_some_and(|hold| hold.holding());
                let buttons = pointing.buttons.get();
                if out
                    .as_ref()
                    .is_some_and(|out| out.moved(motion, (x, y), buttons, holding))
                {
                    return;
                }
                // A held pointer's motion goes through the hold, relative.
                if holding {
                    return;
                }
                if let Some(viewport) = screen.viewport() {
                    pointing.position.set(viewport.normalized(x, y));
                    point(pointing.buttons.get());
                }
            }
        });
        motion.connect_enter({
            let hold = Rc::downgrade(&self.hold);
            move |_, _, _| {
                if let Some(hold) = hold.upgrade() {
                    hold.set_inside(true);
                }
            }
        });
        motion.connect_leave({
            let hold = Rc::downgrade(&self.hold);
            move |_| {
                if let Some(hold) = hold.upgrade() {
                    hold.set_inside(false);
                }
            }
        });
        self.screen.add_controller(motion);
        let click = gtk::GestureClick::builder().button(0).build();
        let button = |click: &gtk::GestureClick| match click.current_button() {
            gdk::BUTTON_PRIMARY => 1,
            gdk::BUTTON_MIDDLE => 2,
            gdk::BUTTON_SECONDARY => 4,
            _ => 0,
        };
        click.connect_pressed({
            let (screen, pointing, point) =
                (self.screen.clone(), Rc::clone(&pointing), point.clone());
            let hold = Rc::downgrade(&self.hold);
            move |click, _, _, _| {
                screen.grab_focus();
                if let Some(hold) = hold.upgrade() {
                    hold.clicked();
                }
                pointing.buttons.set(pointing.buttons.get() | button(click));
                point(pointing.buttons.get());
            }
        });
        click.connect_released({
            let (pointing, point) = (Rc::clone(&pointing), point.clone());
            move |click, _, _, _| {
                pointing
                    .buttons
                    .set(pointing.buttons.get() & !button(click));
                point(pointing.buttons.get());
            }
        });
        self.screen.add_controller(click);
        let scroll = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::DISCRETE,
        );
        scroll.connect_scroll(move |_, dx, dy| {
            let held = pointing.buttons.get();
            let notches = [(dy, 16, 8), (dx, 64, 32)];
            for (delta, forward, back) in notches {
                let wheel = if delta > 0.0 { forward } else { back };
                for _ in 0..delta.abs().round() as u32 {
                    point(held | wheel);
                    point(held);
                }
            }
            glib::Propagation::Stop
        });
        self.screen.add_controller(scroll);
    }

    /// Offers the guest's primary head the picture's size once it settles:
    /// in the monitor's pixels, or in points unless the preferences ask for
    /// the physical resolution.
    fn sizes(&self, send: impl Fn(Request) + Clone + 'static) {
        let id = self.id;
        let app = self.app.clone();
        let pending: Rc<Cell<Option<glib::SourceId>>> = Rc::default();
        let screen = self.screen.downgrade();
        self.screen.on_resize(move |_, _| {
            if let Some(source) = pending.take() {
                source.remove();
            }
            let (screen, pending_inner, send) = (screen.clone(), Rc::clone(&pending), send.clone());
            let app = app.clone();
            pending.set(Some(glib::timeout_add_local_once(SETTLE, move || {
                pending_inner.set(None);
                let Some(screen) = screen.upgrade() else {
                    return;
                };
                let Some(surface) = screen.native().and_then(|native| native.surface()) else {
                    return;
                };
                let physical = app
                    .upgrade()
                    .is_some_and(|app| app.settings.borrow().use_physical_resolution);
                let scale = if physical { surface.scale() } else { 1.0 };
                let refresh = surface
                    .display()
                    .monitor_at_surface(&surface)
                    .map_or(REFRESH, |monitor| monitor.refresh_rate() as u32);
                let pixels = |points: i32| (f64::from(points) * scale).round() as u32;
                send(Request::DisplayInfo {
                    id,
                    info: Info {
                        head: 0,
                        width: pixels(screen.width()),
                        height: pixels(screen.height()),
                        refresh: if refresh == 0 { REFRESH } else { refresh },
                    },
                });
            })));
        });
    }
}

/// The View submenu: the ways the window shows the machine.
fn view_menu() -> gio::Menu {
    let view = gio::Menu::new();
    view.append(Some(gettext("_Fullscreen")), Some("console.fullscreen"));
    view
}

/// What the console's title says under the machine's name, as on macOS:
/// that the Tools need an update, else the agent using the machine.
fn subtitle(app: &App, view: &MachineView) -> String {
    if view.state.status == Status::Running && crate::model::tools_need_update(view) {
        return gettext("Thufur Tools need to be updated").to_owned();
    }
    app.agent_usage(view.machine.config.id).unwrap_or_default()
}
