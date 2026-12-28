// No console window next to the app on Windows
#![windows_subsystem = "windows"]

mod i18n;
mod links;
mod map;
mod mesh;
mod mqtt;
mod proto;
mod radio;
mod settings;

use eframe::egui::{self, Align, Color32, Layout, RichText};
use i18n::{tr, trf};
use links::Event;
use radio::Mismatch;
use mesh::{Mesh, Message, REGIONS, clean, convo_key, fit_bytes, hex_id, now_ms, region_name};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

const GREEN: Color32 = Color32::from_rgb(0x2E, 0x9E, 0x4F);
// your messages, under white text: the phone app's bubble colors
const FILL: [Color32; 2] = [Color32::from_rgb(0x1F, 0x8A, 0x43), Color32::from_rgb(0x1E, 0x6E, 0x3A)]; // light, dark
// others' messages and the message field: the iPhone's secondarySystemBackground
const GRAY: [Color32; 2] = [Color32::from_rgb(0xF2, 0xF2, 0xF7), Color32::from_rgb(0x1C, 0x1C, 0x1E)];
const MAX_TEXT: usize = 200; // bytes a Meshtastic text message can carry
const SUPPORT: &str = "support@borodutch.com";
const VERSION: &str = match option_env!("MESHPLUS_VERSION") { Some(v) => v, None => env!("CARGO_PKG_VERSION") };

fn main() -> eframe::Result {
    // for the map's tiles over HTTPS. ring, not aws-lc-rs: that one needs cmake and nasm for the Windows cross-build
    #[allow(deprecated)] // rustls marks ring as lacking post-quantum key exchange, which map tiles don't need
    let _ = rustls::crypto::ring::default_provider().install_default();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mesh+")
            .with_app_id("meshplus")
            .with_inner_size([960.0, 680.0])
            .with_min_inner_size([480.0, 400.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../icon.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native("Mesh+", options, Box::new(|cc| Ok(Box::new(App::new(&cc.egui_ctx)))))
}

#[derive(PartialEq, Clone)]
enum Open {
    Convo(String),
    Node(i64),
    Settings,
    NodeSettings,
    Map,
}

struct App {
    mesh: Mesh,
    events: mpsc::Receiver<Event>,
    sink: links::Sink,
    // connect screen
    ports: Vec<(String, String)>,
    ports_at: Option<Instant>,
    found: Vec<(String, String)>,
    scanning: Option<Arc<AtomicBool>>,
    scan_note: String,
    address: String,
    // main screen
    nodes_tab: bool,
    open: Option<Open>,
    draft: String,
    long: String,
    short: String,
    region: i64,
    room_dialog: Option<(String, String, String)>, // new room's name, invite link pasted, message
    note: Option<(String, Instant)>,
    tick: Instant,
    node_settings: settings::NodeSettings,
    block: Option<i64>,              // asking whether to block this node
    report: Option<(Message, bool)>, // asking whether to report this message; true: block its sender too
    invite: Option<i32>,             // the room whose invite shows
    map: map::MapView,
    pin: Option<(String, tokio::sync::oneshot::Sender<String>)>, // PIN typed so far, where it goes (Linux pairing)
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        // Inter, a regular weight close to the iPhone's: egui's own Ubuntu Light reads thin and blurry. Scripts it lacks
        // (CJK, Devanagari, Thai...) still come from the system's fonts.
        ctx.add_font(egui::epaint::text::FontInsert::new("Inter", egui::FontData::from_static(include_bytes!("../fonts/Inter-Regular.ttf")),
            vec![egui::epaint::text::InsertFontFamily { family: egui::FontFamily::Proportional, priority: egui::epaint::text::FontPriority::Highest }]));
        // The selected chat or tab, selected text, and (the stroke) a focused field's outline: white on a field would vanish,
        // so the light theme's is dark green on pale green. egui's text is gray on both themes: near black and near white
        // read better. Backgrounds are the iPhone app's: white or black, fields and others' messages a gray on them
        let light = (Color32::from_rgb(0xD5, 0xEC, 0xDC), Color32::from_rgb(0x15, 0x5E, 0x2E));
        for (t, (fill, on), text, (bg, field)) in [
            (egui::Theme::Light, light, 30, (Color32::WHITE, GRAY[0])),
            (egui::Theme::Dark, (FILL[1], Color32::WHITE), 230, (Color32::BLACK, GRAY[1])),
        ] {
            ctx.style_mut_of(t, |s| {
                s.visuals.selection.bg_fill = fill;
                s.visuals.selection.stroke.color = on;
                s.visuals.hyperlink_color = GREEN;
                s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(text);
                s.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(text);
                s.visuals.panel_fill = bg;
                s.visuals.window_fill = bg;
                s.visuals.extreme_bg_color = field;
                s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(10.5)); // 9 is hard to read
                // scroll bars that take their own room, as in other apps: egui's float over the content's right edge,
                // over your own messages in a chat
                s.spacing.scroll = egui::style::ScrollStyle::solid();
            });
        }
        let (tx, events) = mpsc::channel();
        let repaint = ctx.clone();
        let sink: links::Sink = Arc::new(move |e| {
            let _ = tx.send(e);
            repaint.request_repaint();
        });
        let mesh = Mesh::new(sink.clone());
        // light when the system states no light or dark preference (X11 without a desktop portal), as desktops default to
        ctx.options_mut(|o| o.fallback_theme = egui::Theme::Light);
        ctx.set_theme(theme(mesh.theme()));
        ctx.set_zoom_factor(mesh.zoom()); // Ctrl + and Ctrl - change it
        App {
            mesh, events, sink, ports: vec![], ports_at: None, found: vec![], scanning: None,
            scan_note: String::new(), address: String::new(), nodes_tab: false, open: None, draft: String::new(),
            long: String::new(), short: String::new(), region: 0, room_dialog: None, note: None, tick: Instant::now(),
            node_settings: Default::default(), block: None, report: None, invite: None, map: Default::default(), pin: None,
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.note = Some((text.into(), Instant::now()));
    }

    fn stop_scan(&mut self) {
        if let Some(stop) = self.scanning.take() { stop.store(true, Ordering::SeqCst); }
    }

    fn connect(&mut self, key: String, name: Option<String>) {
        self.stop_scan();
        self.open = None;
        // unsaved setting edits and the map's view belong to the node they were made on
        self.node_settings = Default::default();
        self.map = Default::default();
        self.mesh.connect_named(&key, name);
    }

    /// *Send feedback*: opens the email app; with none, copies the address and details and says so.
    fn send_feedback(&self) {
        let platform = if cfg!(windows) { "Windows" } else if cfg!(target_os = "macos") { "Mac" } else { "Linux" };
        let m = feedback_mail(platform, VERSION, &system(), &sys_locale::get_locale().unwrap_or_default());
        open_url(&m.url, self.sink.clone(), Event::Note(trf("No email app found. Copied the details for {}.", &[SUPPORT]), Some(m.text)));
    }

    /// The small *Send feedback* link under the connect and region screens, where people get stuck.
    fn feedback_link(&self, ui: &mut egui::Ui) {
        ui.add_space(12.0);
        if ui.add(egui::Button::new(RichText::new(tr("Send feedback")).weak()).frame(false)).clicked() { self.send_feedback(); }
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Found(id, name) => {
                    if !self.found.iter().any(|f| f.0 == id) { self.found.push((id, name)); }
                }
                Event::Scan(why) => {
                    self.scan_note = why;
                    self.scanning = None;
                }
                Event::Pin(reply) => self.pin = Some((String::new(), reply)),
                Event::Note(text, copy) => {
                    if let Some(c) = copy { ctx.copy_text(c); }
                    self.say(text);
                }
                e => self.mesh.event(e),
            }
        }
        if self.tick.elapsed().as_secs() >= 1 {
            self.tick = Instant::now();
            self.mesh.tick();
        }
    }

    // Connect screen

    fn connect_screen(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(24.0);
            ui.heading(RichText::new("Mesh+").size(32.0).color(GREEN));
            ui.label(tr("Connect your Meshtastic node to start chatting, no internet or cell service needed."));
            ui.add_space(12.0);
            if !self.mesh.status.is_empty() {
                // errors can carry a command to run: a readable column, selectable to copy it
                ui.scope(|ui| {
                    ui.set_max_width(ui.available_width().min(560.0));
                    ui.add(egui::Label::new(RichText::new(&self.mesh.status).strong()).selectable(true));
                });
            }
            if self.mesh.active {
                ui.add_space(8.0);
                ui.spinner();
                if self.mesh.transport() == "Bluetooth" {
                    ui.label(tr("The first time, your computer asks for the PIN shown on the node's screen."));
                }
                if ui.button(tr("Cancel")).clicked() { self.mesh.forget(); }
                self.feedback_link(ui);
            }
        });
        if self.mesh.active { return; }
        ui.add_space(12.0);
        let width = ui.available_width().min(560.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(width);
            ui.with_layout(Layout::top_down(Align::Min), |ui| self.connect_options(ui));
            self.feedback_link(ui);
        });
    }

    fn connect_options(&mut self, ui: &mut egui::Ui) {
        let saved = self.mesh.saved().to_vec();
        if !saved.is_empty() {
            section(ui, tr("Your devices"));
            for (key, name) in saved {
                ui.horizontal(|ui| {
                    let how = match key.split_once(':').map(|k| k.0) { Some("usb") => "USB", Some("tcp") => "Wi-Fi", _ => "Bluetooth" };
                    ui.label(format!("{} · {}", if name.is_empty() { tr("Node") } else { &name }, tr(how)));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button(tr("Remove")).clicked() { self.mesh.forget_saved(&key); }
                        if ui.button(tr("Connect")).clicked() { self.connect(key.clone(), Some(name.clone())); }
                    });
                });
            }
        }

        section(ui, tr("USB cable"));
        if self.ports_at.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.ports = links::serial_ports();
            self.ports_at = Some(Instant::now());
        }
        if self.ports.is_empty() {
            ui.label(tr("Plug your node into this computer with a USB cable."));
        }
        for (path, name) in self.ports.clone() {
            ui.horizontal(|ui| {
                ui.label(format!("{name} ({path})"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr("Connect")).clicked() { self.connect(format!("usb:{path}"), None); }
                });
            });
        }

        section(ui, tr("Bluetooth"));
        if self.scanning.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(tr("Looking… make sure the node is on and not connected to another phone."));
                if ui.small_button(tr("Stop")).clicked() { self.stop_scan(); }
            });
        } else if ui.button(tr("Find nodes nearby")).clicked() {
            let stop = Arc::new(AtomicBool::new(false));
            self.found.clear();
            self.scan_note.clear();
            links::scan(self.sink.clone(), stop.clone());
            self.scanning = Some(stop);
        }
        if !self.scan_note.is_empty() { ui.label(&self.scan_note); }
        for (id, name) in self.found.clone() {
            ui.horizontal(|ui| {
                ui.label(&name);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button(tr("Connect")).clicked() { self.connect(format!("ble:{id}"), Some(name.clone())); }
                });
            });
        }

        section(ui, tr("Wi-Fi"));
        ui.label(tr("A node with Wi-Fi on the same network: its address, as shown on its screen."));
        ui.horizontal(|ui| {
            let field = crate::edit(ui, egui::TextEdit::singleline(&mut self.address).hint_text("192.168.1.20"));
            let go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button(tr("Connect")).clicked() || go) && !self.address.trim().is_empty() {
                match links::tcp_endpoint(&self.address) {
                    Some(_) => self.connect(format!("tcp:{}", self.address.trim()), None),
                    None => self.mesh.status = tr("That doesn't look like a node address").into(),
                }
            }
        });
    }

    // Region: a fresh node stays silent until it knows which radio band is legal here

    fn region_screen(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(32.0);
            ui.heading(tr("Where are you?"));
            ui.label(tr("Your node stays silent until it knows which radio band is legal where you are. Pick the one for your country."));
            ui.add_space(12.0);
            region_picker(ui, &mut self.region);
            ui.add_space(12.0);
            if ui.add_enabled(self.region != 0, egui::Button::new(tr("Use this region"))).clicked() {
                self.mesh.save_region(self.region);
            }
            self.feedback_link(ui);
        });
    }

    // Main screen

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mesh+").strong().color(GREEN));
            ui.label(format!("{} · {}", self.mesh.my_long, tr(self.mesh.transport())));
            if self.mesh.status != tr("Connected") {
                if !self.mesh.connected { ui.spinner(); }
                ui.label(RichText::new(&self.mesh.status).weak());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(format!("⚙ {}", tr("Settings"))).clicked() {
                    self.long = self.mesh.my_long.clone();
                    self.short = self.mesh.my_short.clone();
                    self.region = self.mesh.region;
                    self.open = Some(Open::Settings);
                }
                if ui.selectable_label(self.open == Some(Open::Map), tr("Map")).clicked() { self.open = Some(Open::Map); }
                // the node's internet: green once this computer has it on the server, its state on hover, its settings on a click
                if let Some((note, up)) = self.mesh.mqtt_note() {
                    // no dot for the node's own connection: it doesn't say whether that's up
                    let dot = match up { Some(true) => RichText::new("●").color(GREEN), Some(false) => RichText::new("○").weak(), None => RichText::new("") };
                    let r = ui.add(egui::Button::new(RichText::new(tr("Internet (MQTT)")).weak()).right_text(dot).frame(false)).on_hover_text(&note);
                    ui.ctx().accesskit_node_builder(r.id, |n| n.set_description(note.clone()));
                    if r.clicked() { self.open = Some(Open::NodeSettings); }
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.nodes_tab, false, tr("Chats"));
            ui.selectable_value(&mut self.nodes_tab, true, format!("{} ({})", tr("Nodes"), self.mesh.nodes.len().saturating_sub(1)));
            if !self.nodes_tab {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(self.mesh.connected, egui::Button::new(format!("+ {}", tr("Room")))).clicked() { self.room_dialog = Some(Default::default()); }
                });
            }
        });
        ui.separator();
        // *Send feedback* at the sidebar's foot, as on the iPad and the Mac
        egui::Panel::bottom("sidebar-foot").show(ui, |ui| {
            ui.add_space(4.0);
            if ui.add(egui::Button::new(format!("✉ {}", tr("Send feedback"))).frame(false)).clicked() { self.send_feedback(); }
            ui.add_space(2.0);
        });
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| if self.nodes_tab { self.node_list(ui) } else { self.chat_list(ui) });
    }

    fn chat_list(&mut self, ui: &mut egui::Ui) {
        let rooms: Vec<(String, String, f64)> = self.mesh.rooms.values().map(|r| {
            let key = convo_key(r.index, 0);
            let last = self.mesh.messages().filter(|m| m.convo() == key).last().map_or(0.0, |m| m.time);
            (key, format!("# {}", r.title()), last)
        }).collect();
        let mut dms: Vec<(String, String, f64)> = vec![];
        for m in self.mesh.messages().filter(|m| m.peer != 0) {
            match dms.iter_mut().find(|d| d.0 == m.convo()) {
                Some(d) => d.2 = d.2.max(m.time),
                None => dms.push((m.convo(), self.mesh.name_of(m.peer), m.time)),
            }
        }
        dms.sort_by(|a, b| b.2.total_cmp(&a.2));
        // two sections, as on the phones
        let groups = [(tr("Rooms"), rooms), (tr("Direct messages"), dms)];
        for (i, (heading, rows)) in groups.into_iter().enumerate() {
            if i > 0 { ui.add_space(8.0); }
            ui.label(RichText::new(heading).strong());
            if i == 1 && rows.is_empty() { ui.label(RichText::new(tr("Open someone in Nodes to message them privately.")).weak().small()); }
            for (key, title, _) in rows {
                let unread = self.mesh.unread(&key);
                let preview = self.mesh.messages().filter(|m| m.convo() == key).last().map(|m| {
                    let text = if self.mesh.filter() { clean(&m.text) } else { m.text.clone() };
                    if m.mine { format!("{}: {text}", tr("You")) } else if m.peer == 0 { format!("{}: {text}", m.name) } else { text }
                });
                let selected = self.open == Some(Open::Convo(key.clone()));
                let label = if unread > 0 { RichText::new(format!("{title}  ({unread})")).strong() } else { RichText::new(&title) };
                let r = ui.selectable_label(selected, label);
                if let Some(p) = preview { ui.label(RichText::new(one_line(&p, 48)).weak().small()); }
                ui.add_space(4.0);
                if r.clicked() {
                    self.open = Some(Open::Convo(key));
                    self.draft.clear();
                }
            }
        }
    }

    fn node_list(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let mut nodes: Vec<_> = self.mesh.nodes.values().filter(|n| n.num != self.mesh.my_num).cloned().collect();
        nodes.sort_by(|a, b| b.favorite.cmp(&a.favorite).then(b.last_heard.total_cmp(&a.last_heard)));
        if nodes.is_empty() { ui.label(tr("Nodes show up here as your radio hears them.")); }
        for n in nodes {
            let dot = if n.online(now) { RichText::new("●").color(GREEN) } else { RichText::new("○").weak() };
            ui.horizontal(|ui| {
                ui.label(dot);
                let star = if n.favorite { "★ " } else { "" };
                if ui.selectable_label(self.open == Some(Open::Node(n.num)), format!("{star}{}", n.name())).clicked() {
                    self.open = Some(Open::Node(n.num));
                }
            });
            ui.label(RichText::new(format!("{} · {}", n.short, heard(n.last_heard))).weak().small());
            ui.add_space(4.0);
        }
    }

    fn conversation(&mut self, ui: &mut egui::Ui, key: &str) {
        let (channel, peer) = match key.split_once(':') {
            Some(("dm", p)) => (0, p.parse().unwrap_or(0)),
            Some((_, c)) => (c.parse().unwrap_or(0), 0),
            None => return,
        };
        let room = (peer == 0).then(|| self.mesh.rooms.get(&channel).cloned()).flatten();
        if peer == 0 && room.is_none() {
            ui.label(tr("You left this room."));
            return;
        }
        if self.mesh.unread(key) > 0 { self.mesh.mark_read(key); }
        egui::Panel::top("convo-head").show(ui, |ui| {
            // the subtitle on its own line, so long translations don't run under the buttons
            let subtitle = match &room {
                Some(r) if r.is_public() => tr("Public room, anyone nearby can read it"),
                Some(_) => tr("Private room"),
                None => tr("Messages here are end-to-end encrypted.").trim_end_matches(['.', '。', '।']), // a subtitle, like the rooms'
            };
            ui.horizontal(|ui| {
                ui.heading(match &room { Some(r) => format!("# {}", r.title()), None => self.mesh.name_of(peer) });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(r) = &room {
                        // the rest in a menu, as on the phones: the internet toggle (over the node's MQTT, once it's
                        // on in Node settings) and leaving
                        let online = self.mesh.mqtt_on().then(|| Mesh::online(r));
                        if online.is_some() || r.index != 0 {
                            let more = ui.menu_button(RichText::new("⋮").strong(), |ui| {
                                if let Some(on) = online {
                                    let label = if on { tr("Disconnect room from the internet") } else { tr("Connect room to the internet") };
                                    if ui.add_enabled(self.mesh.connected, egui::Button::new(label)).clicked() { self.mesh.set_online(r, !on); }
                                }
                                if r.index != 0 && ui.button(tr("Leave room")).clicked() {
                                    self.mesh.leave_room(r.index);
                                    self.open = None;
                                }
                            }).response.on_hover_text(tr("More options"));
                            ui.ctx().accesskit_node_builder(more.id, |n| n.set_label(tr("More options")));
                        }
                        if ui.button(tr("Invite")).clicked() { self.invite = Some(r.index); }
                    } else if ui.button(tr("Profile")).clicked() {
                        self.open = Some(Open::Node(peer));
                    }
                });
            });
            ui.label(RichText::new(subtitle).weak());
        });
        egui::Panel::bottom("composer").show(ui, |ui| {
            ui.add_space(6.0);
            // as on the phones: a rounded field, then a round send button on its right
            ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 32.0), Layout::right_to_left(Align::Center), |ui| {
                let send = ui.add_enabled(!self.draft.trim().is_empty(), egui::Button::new(RichText::new("↑").size(18.0).strong().color(Color32::WHITE))
                    .fill(GREEN).corner_radius(16.0).min_size(egui::vec2(32.0, 32.0))).on_hover_text(tr("Send"));
                ui.ctx().accesskit_node_builder(send.id, |n| n.set_label(tr("Send")));
                let field = egui::Frame::new().fill(GRAY[ui.visuals().dark_mode as usize]).corner_radius(16.0).inner_margin(egui::Margin::symmetric(12, 7))
                    .show(ui, |ui| crate::edit(ui, egui::TextEdit::singleline(&mut self.draft).hint_text(tr("Message")).char_limit(MAX_TEXT)
                        .frame(egui::Frame::NONE).desired_width(f32::INFINITY))).inner;
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                while self.draft.len() > MAX_TEXT { self.draft.pop(); }
                if (send.clicked() || enter) && !self.draft.trim().is_empty() {
                    let text = std::mem::take(&mut self.draft);
                    self.mesh.send_text(text.trim(), channel, peer);
                    field.request_focus();
                }
            });
            ui.add_space(6.0);
        });
        let messages: Vec<_> = self.mesh.messages().filter(|m| m.convo() == key).cloned().collect();
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().stick_to_bottom(true).auto_shrink(false).show(ui, |ui| {
                if messages.is_empty() { ui.label(RichText::new(tr("No messages yet")).weak()); }
                for m in messages {
                    let text = if self.mesh.filter() { clean(&m.text) } else { m.text.clone() };
                    let layout = if m.mine { Layout::top_down(Align::Max) } else { Layout::top_down(Align::Min) };
                    ui.with_layout(layout, |ui| {
                        // the sender's name above it, in the node's color, as on the phones
                        if !m.mine && m.peer == 0 { ui.label(RichText::new(&m.name).small().color(map::node_color(m.from))); }
                        let dark = ui.visuals().dark_mode as usize;
                        let ink = if m.mine { Color32::WHITE } else { ui.visuals().text_color() };
                        let failed = m.mine && m.status == "✗";
                        ui.scope(|ui| {
                            if m.mine { // white on green, selected text a darker green
                                ui.visuals_mut().override_text_color = Some(Color32::WHITE);
                                ui.visuals_mut().selection.bg_fill = Color32::from_black_alpha(90);
                                ui.visuals_mut().selection.stroke.color = Color32::WHITE;
                            }
                            egui::Frame::new()
                                .fill(if m.mine { FILL[dark] } else { GRAY[dark] })
                                .corner_radius(16.0)
                                .inner_margin(egui::Margin { left: 12, right: 12, top: 7, bottom: 5 })
                                .show(ui, |ui| {
                                    ui.set_max_width(ui.available_width() * 0.7);
                                    let r = ui.add(egui::Label::new(&text).selectable(true).wrap().halign(Align::Min));
                                    r.context_menu(|ui| {
                                        if ui.button(tr("Copy")).clicked() { ui.ctx().copy_text(text.clone()); }
                                        if !m.mine && ui.button(tr("Report")).clicked() { self.report = Some((m.clone(), true)); }
                                    });
                                    // time and status at the bubble's bottom right, faded
                                    let status = if m.mine && !failed { format!("  {}", m.status) } else { String::new() };
                                    let meta = RichText::new(format!("{}{status}", time(m.time))).small().color(ink.gamma_multiply(0.7));
                                    let w = ui.painter().layout_no_wrap(meta.text().into(), egui::TextStyle::Small.resolve(ui.style()), ink).size().x;
                                    ui.allocate_ui_with_layout(egui::vec2(r.rect.width().max(w), 0.0), Layout::right_to_left(Align::Center), |ui| {
                                        let r = ui.label(meta);
                                        match m.status.as_str() {
                                            "✓✓" => { r.on_hover_text(tr("Delivered")); }
                                            "✓" => { r.on_hover_text(tr("Relayed by the mesh")); }
                                            _ => {}
                                        }
                                    });
                                });
                        });
                        // as on the phones, below the bubble in red
                        if failed {
                            let what = if m.peer != 0 { tr("Not delivered") } else { tr("Not confirmed") };
                            if ui.add(egui::Button::new(RichText::new(format!("✗ {what} · {}", tr("Retry"))).small().color(ui.visuals().error_fg_color)).frame(false)).clicked() {
                                self.mesh.retry(&m);
                            }
                            if let Some(why) = m.fail_reason() { ui.label(RichText::new(why).small().weak()); }
                        }
                    });
                    ui.add_space(4.0);
                }
            });
        });
    }

    fn node_view(&mut self, ui: &mut egui::Ui, num: i64) {
        let Some(n) = self.mesh.nodes.get(&num).cloned() else {
            ui.label(tr("This node isn't in your node's list anymore."));
            return;
        };
        ui.heading(n.name());
        ui.label(RichText::new(format!("{} · {}", n.short, hex_id(n.num))).weak());
        ui.label(heard(n.last_heard));
        ui.add_space(8.0);
        let row = |ui: &mut egui::Ui, label: &str, value: String| { ui.horizontal(|ui| { ui.label(RichText::new(label).weak()); ui.label(value); }); };
        if let Some(h) = n.hops { row(ui, tr("Hops away"), if h == 0 { tr("Direct").into() } else { h.to_string() }); }
        if let Some(s) = n.snr { ui.label(trf("Signal {} dB SNR", &[&format!("{s:.1}")])); }
        if let Some(p) = n.power() { row(ui, tr("Power"), p); }
        if let Some((lat, lon)) = n.pos { row(ui, tr("Location"), format!("{lat:.5}, {lon:.5}")); }
        ui.add_space(12.0);
        let blocked = self.mesh.blocked().contains(&num);
        ui.horizontal(|ui| {
            if ui.add_enabled(!blocked, egui::Button::new(tr("Message"))).clicked() { self.open = Some(Open::Convo(convo_key(0, num))); }
            let fav = if n.favorite { tr("Remove from favorites") } else { tr("Add to favorites") };
            if ui.button(fav).clicked() { self.mesh.set_favorite(num, !n.favorite); }
            if let Some((lat, lon)) = n.pos {
                ui.hyperlink_to(tr("Map"), format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=15/{lat}/{lon}"));
            }
        });
        ui.add_space(8.0);
        if num != self.mesh.my_num { // you can't block yourself
            if blocked {
                if ui.button(tr("Unblock")).clicked() { self.mesh.set_blocked(num, false); }
            } else if ui.button(RichText::new(tr("Block")).color(ui.visuals().error_fg_color)).clicked() {
                self.block = Some(num);
            }
        }
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("Settings"));
        ui.add_space(8.0);
        section(ui, tr("Your name"));
        ui.horizontal(|ui| {
            crate::edit(ui, egui::TextEdit::singleline(&mut self.long).hint_text(tr("Name")));
            crate::edit(ui, egui::TextEdit::singleline(&mut self.short).hint_text(tr("Short")).desired_width(80.0));
            self.long = fit_bytes(&self.long, 39);
            self.short = fit_bytes(&self.short, 4);
            if ui.button(tr("Save")).clicked() && !self.long.trim().is_empty() {
                let short = if self.short.trim().is_empty() { initials(&self.long) } else { self.short.trim().to_string() };
                self.mesh.set_owner(self.long.trim(), &short);
            }
        });
        section(ui, tr("Region"));
        ui.horizontal(|ui| {
            region_picker(ui, &mut self.region);
            if ui.add_enabled(self.region != self.mesh.region && self.region != 0, egui::Button::new(tr("Save"))).clicked() {
                self.mesh.save_region(self.region);
            }
        });
        ui.label(RichText::new(tr("The node restarts when its name or region changes; Mesh+ reconnects by itself.")).weak().small());
        section(ui, tr("Messages"));
        let mut filter = self.mesh.filter();
        if ui.checkbox(&mut filter, tr("Filter objectionable words")).changed() { self.mesh.set_filter(filter); }
        section(ui, tr("Blocked"));
        if self.mesh.blocked().is_empty() { ui.label(RichText::new(tr("No one is blocked.")).weak()); }
        for num in self.mesh.blocked().to_vec() {
            ui.horizontal(|ui| {
                ui.label(self.mesh.name_of(num));
                if ui.small_button(tr("Unblock")).clicked() { self.mesh.set_blocked(num, false); }
            });
        }
        section(ui, tr("Theme"));
        ui.horizontal(|ui| {
            let mut t = self.mesh.theme();
            for (i, name) in [tr("System"), tr("Light"), tr("Dark")].into_iter().enumerate() { ui.selectable_value(&mut t, i as u8, name); }
            if t != self.mesh.theme() {
                self.mesh.set_theme(t);
                ui.ctx().set_theme(theme(t));
            }
        });
        section(ui, tr("Node"));
        ui.label(trf("{} over {}", &[&self.mesh.my_long, tr(self.mesh.transport())]));
        settings::board_card(ui, &self.mesh);
        ui.add_space(4.0);
        if ui.button(tr("Node settings")).clicked() { self.open = Some(Open::NodeSettings); }
        if ui.button(tr("Disconnect")).clicked() {
            self.mesh.forget();
            self.open = None;
            self.node_settings = Default::default();
        }
        ui.add_space(16.0);
        if ui.button(tr("Send feedback")).clicked() { self.send_feedback(); }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Mesh+ {VERSION}")).weak().small());
            ui.hyperlink_to("meshplus.app", "https://meshplus.app");
        });
    }

    /// Linux pairing's PIN prompt. Shown over every screen: it comes while the connect screen is up.
    fn pin_dialog(&mut self, ctx: &egui::Context) {
        // BlueZ gave up, or the user cancelled connecting
        if self.pin.as_ref().is_some_and(|p| p.1.is_closed() || !self.mesh.active) { self.pin = None; }
        let Some((typed, _)) = self.pin.as_mut() else { return };
        let (mut send, mut cancel) = (false, false);
        egui::Modal::new(egui::Id::unique("pin")).show(ctx, |ui| {
            ui.set_width(360.0);
            ui.heading(tr("Pairing"));
            ui.label(tr("Type the PIN shown on the node's screen.\nNo screen? It's usually 123456."));
            let edit = ui.text_edit_singleline(typed);
            typed.retain(|c| c.is_ascii_digit());
            typed.truncate(6);
            if typed.is_empty() && !edit.has_focus() { edit.request_focus(); }
            let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            ui.horizontal(|ui| {
                send = ui.add_enabled(!typed.is_empty(), egui::Button::new(tr("Connect"))).clicked() || (enter && !typed.is_empty());
                cancel = ui.button(tr("Cancel")).clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape));
            });
        }); // not closed by a click beside it: that would cancel pairing
        if send {
            let (typed, reply) = self.pin.take().unwrap();
            let _ = reply.send(typed);
        } else if cancel {
            self.pin = None; // dropping the sender tells BlueZ it was cancelled
        }
    }

    fn dialogs(&mut self, ui: &mut egui::Ui) {
        if self.mesh.ask_name {
            egui::Modal::new(egui::Id::unique("name")).show(ui.ctx(), |ui| {
                ui.set_width(360.0);
                ui.heading(tr("What should people call you?"));
                ui.label(tr("This is how you show up for everyone on the mesh."));
                ui.text_edit_singleline(&mut self.long);
                self.long = fit_bytes(&self.long, 39);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.long.trim().is_empty(), egui::Button::new(tr("Save"))).clicked() {
                        let long = self.long.trim().to_string();
                        self.mesh.set_owner(&long, &initials(&long));
                    }
                    if ui.button(tr("Skip for now")).clicked() { self.mesh.name_asked(); }
                });
            });
        }
        self.block_report_invite(ui.ctx());
        self.mismatch_dialog(ui.ctx());
        let Some((name, link, msg)) = self.room_dialog.as_mut() else { return };
        let mut close = false;
        let mut result: Option<(String, Option<i32>)> = None;
        let mut create: Option<String> = None;
        let modal = egui::Modal::new(egui::Id::unique("room")).show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.heading(tr("Create a room"));
            ui.label(tr("Private and encrypted. Only people you invite can read it."));
            ui.horizontal(|ui| {
                crate::edit(ui, egui::TextEdit::singleline(name).hint_text(tr("Room name")));
                *name = fit_bytes(&name.replace(' ', ""), 11);
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new(tr("Create"))).clicked() { create = Some(name.trim().to_string()); }
            });
            ui.add_space(12.0);
            ui.heading(tr("Join a room"));
            ui.label(tr("Paste an invite link (from Mesh+ or the official Meshtastic apps)."));
            ui.horizontal(|ui| {
                crate::edit(ui, egui::TextEdit::singleline(link).hint_text("https://meshtastic.org/e/#…"));
                if ui.add_enabled(!link.trim().is_empty(), egui::Button::new(tr("Join"))).clicked() { result = Some((String::new(), None)); }
            });
            if !msg.is_empty() { ui.label(RichText::new(msg.as_str()).color(Color32::LIGHT_RED)); }
            ui.add_space(8.0);
            if ui.button(tr("Cancel")).clicked() { close = true; }
        });
        if modal.should_close() { close = true; }
        if let Some(n) = create {
            match self.mesh.create_room(&n) {
                Some(i) => { self.open = Some(Open::Convo(convo_key(i, 0))); close = true; }
                None => self.room_dialog.as_mut().unwrap().2 = tr("Your node already has 8 rooms. Leave one first.").into(),
            }
        }
        if result.is_some() {
            let link = self.room_dialog.as_ref().unwrap().1.clone();
            let (text, first) = self.mesh.join(&link);
            match first {
                Some(i) => { self.open = Some(Open::Convo(convo_key(i, 0))); self.say(text); close = true; }
                None => self.room_dialog.as_mut().unwrap().2 = text,
            }
        }
        if close { self.room_dialog = None; }
    }
}

impl App {
    /// The rooms of an invite are joined, but the group's radio settings keep this node from hearing it. Never switched
    /// silently: that cuts the node off from the mesh it's on.
    fn mismatch_dialog(&mut self, ctx: &egui::Context) {
        let Some(mismatch) = self.mesh.mismatch.clone() else { return };
        let mut switch = None;
        let m = egui::Modal::new(egui::Id::unique("mismatch")).show(ctx, |ui| {
            ui.set_width(400.0);
            match &mismatch {
                Mismatch::Radio { mine, theirs, .. } => {
                    ui.heading(tr("Switch to the group's radio settings?"));
                    ui.label(trf("You've joined, but you can't hear each other yet: the group is on {}, and your node is on {}. Switching takes your node off the mesh it's on now. You can change it back in Node settings.",
                        &[&settings::radio_name(theirs), &settings::radio_name(mine)]));
                    if !theirs.in_band {
                        ui.add_space(6.0);
                        ui.label(tr("The group's frequency is outside your region's band. Switch only if you're allowed to use it."));
                    }
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add_enabled(self.mesh.connected, egui::Button::new(tr("Switch"))).clicked() { switch = Some(true); }
                        if ui.button(tr("Don't switch")).clicked() { switch = Some(false); }
                    });
                }
                Mismatch::Firmware(theirs) => {
                    ui.heading(tr("Your node needs newer firmware"));
                    ui.label(trf("You've joined, but you can't hear each other yet: the group is on {}, which your node's firmware doesn't support. Update the firmware, then open the invite again.",
                        &[&settings::radio_name(theirs)]));
                    ui.add_space(8.0);
                    if ui.button(tr("OK")).clicked() { switch = Some(false); }
                }
                Mismatch::Region(code) => {
                    let name = |code: i64| if REGIONS.iter().any(|r| r.0 == code) { region_name(code).to_string() } else { format!("{} {code}", tr("Region")) };
                    ui.heading(tr("The group is in another region"));
                    ui.label(trf("You've joined, but you may not hear each other: the group's region is {}, and your node's is {}. The region has to match your country's rules. If your node's is wrong, change it in Node settings, then open the invite again.",
                        &[&name(*code), &name(self.mesh.region)]));
                    ui.add_space(8.0);
                    if ui.button(tr("OK")).clicked() { switch = Some(false); }
                }
            }
        });
        if switch.is_some() || m.should_close() { self.mesh.mismatch = None; }
        if let (Some(true), Mismatch::Radio { change, .. }) = (switch, mismatch) { self.mesh.save_settings([(6, change)].into()); }
    }

    fn block_report_invite(&mut self, ctx: &egui::Context) {
        if let Some(num) = self.block {
            let mut done = None;
            let m = egui::Modal::new(egui::Id::unique("block")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.heading(trf("Block {}?", &[&self.mesh.name_of(num)]));
                ui.label(tr("You won't see their messages or get notifications from them. You can unblock them in Settings."));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Block")).clicked() { done = Some(true); }
                    if ui.button(tr("Cancel")).clicked() { done = Some(false); }
                });
            });
            if done == Some(true) {
                self.mesh.set_blocked(num, true);
                if self.open == Some(Open::Convo(convo_key(0, num))) { self.open = None; }
            }
            if done.is_some() || m.should_close() { self.block = None; }
        }
        if let Some((msg, also_block)) = self.report.as_mut() {
            let sender = self.mesh.name_of(msg.from);
            let mut done = None;
            let m = egui::Modal::new(egui::Id::unique("report")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading(tr("Report this message?"));
                ui.label(trf("Your email app opens with this message, who sent it and when, addressed to {}. The developer reads every report.", &[SUPPORT]));
                ui.add_space(6.0);
                ui.checkbox(also_block, trf("Also block {}", &[&sender]));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(tr("Report")).clicked() { done = Some(true); }
                    if ui.button(tr("Cancel")).clicked() { done = Some(false); }
                });
            });
            if done == Some(true) {
                let (msg, block) = (msg.clone(), *also_block);
                let place = if msg.peer != 0 { "Direct message".into() } else { self.mesh.rooms.get(&msg.channel).map_or(format!("Room {}", msg.channel), |r| r.title()) };
                let url = report_url(&msg, &format!("{sender} ({})", hex_id(msg.from)), &place);
                open_url(&url, self.sink.clone(), Event::Note(trf("No email app found. Email {} instead.", &[SUPPORT]), None));
                if block {
                    self.mesh.set_blocked(msg.from, true);
                    if self.open == Some(Open::Convo(convo_key(0, msg.from))) { self.open = None; }
                }
            }
            if done.is_some() || m.should_close() { self.report = None; }
        }
        if let Some(room) = self.invite.and_then(|i| self.mesh.rooms.get(&i).cloned()) {
            let link = self.mesh.invite(&room);
            let (mut close, mut copied) = (false, false);
            let m = egui::Modal::new(egui::Id::unique("invite")).show(ctx, |ui| {
                ui.set_width(380.0);
                ui.vertical_centered(|ui| {
                    ui.heading(trf("Invite to {}", &[&room.title()]));
                    ui.label(tr("Anyone who scans this can read and write in the room."));
                    ui.add_space(8.0);
                    qr(ui, &link, 260.0);
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(&link).small().weak()).selectable(true).wrap());
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.button(tr("Copy invite link")).clicked() {
                            ui.ctx().copy_text(link.clone());
                            (close, copied) = (true, true);
                        }
                        if ui.button(tr("Done")).clicked() { close = true; }
                    });
                });
            });
            if copied { self.say(tr("Invite link copied")); }
            if close || m.should_close() { self.invite = None; }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump(ui.ctx());
        self.pin_dialog(ui.ctx());
        self.toast(ui.ctx());
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
        let zoom = ui.ctx().zoom_factor();
        if zoom != self.mesh.zoom() { self.mesh.set_zoom(zoom); }
        if !self.mesh.ready || !self.mesh.active {
            if self.mesh.region <= 0 { self.region = suggested_region(); }
            egui::CentralPanel::default().show(ui, |ui| egui::ScrollArea::vertical().show(ui, |ui| self.connect_screen(ui)));
            return;
        }
        if self.mesh.region == 0 {
            egui::CentralPanel::default().show(ui, |ui| self.region_screen(ui));
            return;
        }
        egui::Panel::top("top").show(ui, |ui| { ui.add_space(4.0); self.top_bar(ui); ui.add_space(4.0); });
        egui::Panel::left("list").resizable(true).default_size(300.0).size_range(220.0..=480.0).show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default().show(ui, |ui| match self.open.clone() {
            Some(Open::Convo(key)) => self.conversation(ui, &key),
            Some(Open::Node(num)) => self.node_view(ui, num),
            Some(Open::Settings) => { egui::ScrollArea::vertical().show(ui, |ui| self.settings(ui)); }
            Some(Open::NodeSettings) => self.node_settings.show(ui, &mut self.mesh),
            Some(Open::Map) => if let Some(num) = self.map.show(ui, &self.mesh) { self.open = Some(Open::Node(num)) },
            None => {
                ui.centered_and_justified(|ui| ui.label(RichText::new(tr("Pick a chat or a node")).weak()));
            }
        });
        self.dialogs(ui);
    }
}

impl App {
    /// A short note at the bottom of the window, over every screen, that goes away by itself, as on the phones.
    fn toast(&self, ctx: &egui::Context) {
        let Some((text, at)) = &self.note else { return };
        if at.elapsed().as_secs() >= 5 { return; }
        egui::Area::new(egui::Id::unique("toast")).order(egui::Order::Tooltip).interactable(false)
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -24.0]).show(ctx, |ui| {
                egui::Frame::popup(ui.style()).corner_radius(16.0).inner_margin(egui::Margin::symmetric(16, 10)).show(ui, |ui| {
                    ui.set_max_width(480.0);
                    ui.label(text);
                });
            });
    }
}

fn theme(t: u8) -> egui::ThemePreference {
    match t { 1 => egui::ThemePreference::Light, 2 => egui::ThemePreference::Dark, _ => egui::ThemePreference::System }
}

/// A QR code, dark on white whatever the theme, so phones can scan it.
fn qr(ui: &mut egui::Ui, text: &str, size: f32) {
    let Ok(code) = qrcode::QrCode::new(text) else { return };
    let (w, colors) = (code.width(), code.to_colors());
    let (rect, _) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::hover());
    let p = ui.painter();
    p.rect_filled(rect, 12.0, Color32::WHITE);
    let cell = size / (w + 8) as f32; // the 4-module quiet zone scanners expect
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let at = rect.min + egui::vec2(4.0 + (i % w) as f32, 4.0 + (i / w) as f32) * cell;
            p.rect_filled(egui::Rect::from_min_size(at, egui::vec2(cell + 0.5, cell + 0.5)), 0.0, Color32::BLACK);
        }
    }
}

/// An email to us with the message, who sent it and when.
fn report_url(m: &Message, sender: &str, place: &str) -> String {
    let sent = chrono::DateTime::from_timestamp_millis(m.time as i64).map(|t| t.to_rfc3339()).unwrap_or_default();
    let body = format!("Reported message:\n{}\n\nFrom: {sender}\nSent: {sent}\nIn: {place}\n", m.text);
    format!("mailto:{SUPPORT}?subject={}&body={}", encode(&format!("Mesh+ report: {sender}")), encode(&body))
}

/// *Send feedback*'s email, the same as the phone apps' (Feedback.kt, Feedback.swift): its details say only which app,
/// system and language it came from, never a node, room, key, place or message.
#[cfg_attr(not(test), allow(dead_code))] // subject and body: pinned by the test
struct FeedbackMail { subject: String, body: String, url: String, text: String }

fn feedback_mail(platform: &str, version: &str, os: &str, language: &str) -> FeedbackMail {
    let subject = format!("Mesh+ feedback ({platform} {version})");
    let details: String = [("App", format!("Mesh+ {platform} {version}")), ("System", os.into()), ("Language", language.into())]
        .into_iter().filter(|d| !d.1.trim().is_empty()).map(|(k, v)| format!("{k}: {v}\n")).collect();
    let body = format!("\n\n--\n{details}");
    let url = format!("mailto:{SUPPORT}?subject={}&body={}", encode(&subject), encode(&body.replace('\n', "\r\n")));
    FeedbackMail { text: format!("To: {SUPPORT}\nSubject: {subject}\n\n{details}"), subject, body, url }
}

/// The system's name and version ("Ubuntu 24.04.1 LTS", "Windows 10.0.26100.2605"), never the computer's or user's name.
fn system() -> String {
    if cfg!(windows) {
        // "Microsoft Windows [Version 10.0.26100.2605]", "Version" in the system's language
        let mut c = std::process::Command::new("cmd");
        c.args(["/c", "ver"]);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000); // CREATE_NO_WINDOW: no console flashes up
        return windows_version(&c.output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default());
    }
    let release = std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    release.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches(['"', '\'']).to_string())
        .filter(|v| !v.is_empty()).unwrap_or_else(|| if cfg!(target_os = "macos") { "macOS".into() } else { "Linux".into() })
}

/// `ver`'s "Microsoft Windows [Version 10.0.26100.2605]" (Version in the system's language) -> "Windows 10.0.26100.2605".
fn windows_version(ver: &str) -> String {
    let v = ver.split_once('[').and_then(|v| v.1.split_once(']')).and_then(|v| v.0.split_whitespace().last());
    v.map_or("Windows".into(), |v| format!("Windows {v}"))
}

/// Percent-encodes everything but unreserved characters (RFC 3986).
fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Opens a link with the system's handler (mailto: too, which the browser opener doesn't promise). `failed` goes to the
/// window if none ran: xdg-open exits with an error when no app handles the link (Windows asks which app to use instead).
fn open_url(url: &str, sink: links::Sink, failed: Event) {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("rundll32");
        c.args(["url.dll,FileProtocolHandler", url]);
        c
    } else {
        let mut c = std::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        c.arg(url);
        c
    };
    // waited for in the background, so no zombie is left behind. Without a desktop, xdg-open waits for the app it ran:
    // an error long after says nothing about whether it opened
    let started = Instant::now();
    match c.spawn() {
        Ok(mut child) => { std::thread::spawn(move || if !child.wait().is_ok_and(|s| s.success()) && started.elapsed().as_secs() < 10 { sink(failed) }); }
        Err(_) => sink(failed),
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).strong());
    ui.separator();
}

fn region_picker(ui: &mut egui::Ui, region: &mut i64) {
    egui::ComboBox::from_id_salt("region").selected_text(region_name(*region)).width(280.0).show_ui(ui, |ui| {
        for (code, name) in REGIONS { ui.selectable_value(region, *code, tr(name)); }
    });
}

/// A text field with the right-click menu every other app has (egui's fields have none): cut, copy and paste,
/// through the system clipboard. Clicking the menu takes the focus, so it goes back to the field before the command.
fn edit(ui: &mut egui::Ui, field: egui::TextEdit) -> egui::Response {
    let r = ui.add(field);
    // egui moves the caret on any press, right-clicks too, and drops the selection when the menu takes the focus, so
    // the selection the menu cuts or copies is remembered while the field has the focus and the right button is up,
    // and put back while it's down and when an item is clicked
    let key = r.id.with("selection");
    let selection = |ui: &egui::Ui| ui.data(|d| d.get_temp::<egui::text::CCursorRange>(key));
    let restore = |ui: &egui::Ui, range| if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), r.id) {
        state.cursor.set_char_range(Some(range));
        state.store(ui.ctx(), r.id);
    };
    if ui.input(|i| i.pointer.secondary_down() || i.pointer.secondary_released()) {
        if let Some(range) = selection(ui) { restore(ui, range); }
    } else if r.has_focus() && let Some(range) = egui::TextEdit::load_state(ui.ctx(), r.id).and_then(|s| s.cursor.char_range()) {
        ui.data_mut(|d| d.insert_temp(key, range));
    }
    r.context_menu(|ui| {
        for (label, command) in [(tr("Cut"), egui::ViewportCommand::RequestCut), (tr("Copy"), egui::ViewportCommand::RequestCopy),
            (tr("Paste"), egui::ViewportCommand::RequestPaste)] {
            if ui.button(label).clicked() {
                if let Some(range) = selection(ui) { restore(ui, range); }
                r.request_focus();
                ui.ctx().send_viewport_cmd(command);
            }
        }
    });
    r
}

/// Initials for the short name: "Maya Lin" -> "ML", "Bob" -> "BOB".
fn initials(long: &str) -> String {
    let words: Vec<&str> = long.split_whitespace().collect();
    let s: String = if words.len() > 1 { words.iter().filter_map(|w| w.chars().next()).take(4).collect() } else { long.chars().take(3).collect() };
    s.to_uppercase()
}

fn one_line(s: &str, max: usize) -> String {
    let line = s.lines().next().unwrap_or("");
    if line.chars().count() > max { format!("{}…", line.chars().take(max).collect::<String>()) } else { line.into() }
}

fn time(ms: f64) -> String {
    use chrono::{Local, TimeZone};
    let Some(t) = Local.timestamp_millis_opt(ms as i64).single() else { return String::new() };
    // a numeric date where chrono's month names (English only) won't do
    if t.date_naive() == Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format(tr("%b %-d, %H:%M")).to_string() }
}

fn heard(ms: f64) -> String {
    if ms <= 0.0 { return tr("Never heard").into(); }
    let min = ((now_ms() - ms) / 60_000.0).max(0.0) as i64;
    // abbreviated units, so no plural forms are needed
    let ago = match min {
        0 => return tr("Heard just now").into(),
        1..60 => trf("{} min ago", &[&min.to_string()]),
        60..1440 => trf("{} h ago", &[&(min / 60).to_string()]),
        _ => trf("{} d ago", &[&(min / 1440).to_string()]),
    };
    trf("Heard {}", &[&ago])
}

/// From the system's locale (LANG on Linux): the user confirms it.
fn suggested_region() -> i64 {
    let lang = std::env::var("LANG").or_else(|_| std::env::var("LC_ALL")).unwrap_or_default();
    let country = lang.split(['_', '-']).nth(1).unwrap_or("").get(..2).unwrap_or("").to_uppercase();
    const EU: &[&str] = &["AT", "BE", "BG", "HR", "CY", "CZ", "DK", "EE", "FI", "FR", "DE", "GR", "HU", "IE", "IT", "LV", "LT", "LU",
        "MT", "NL", "PL", "PT", "RO", "SK", "SI", "ES", "SE", "GB", "NO", "CH", "IS", "RS", "ME", "MK", "AL", "BA", "MD", "GE", "AM", "TR"];
    if EU.contains(&country.as_str()) { return 3; }
    match country.as_str() {
        "US" | "CA" | "MX" => 1, "AU" | "NZ" => 6, "BR" => 26, "CN" => 4, "IN" => 10, "JP" => 5, "KZ" => 24, "KR" => 7, "MY" => 17,
        "NP" => 25, "PH" => 21, "RU" | "BY" => 9, "SG" => 18, "TW" => 8, "TH" => 12, "UA" => 15, _ => 0,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn report_link() {
        assert_eq!(super::encode("a b&c=ü"), "a%20b%26c%3D%C3%BC");
        let m = super::Message { text: "hi".into(), time: 0.0, ..serde_json::from_str(r#"{"id":1,"name":"","text":"","time":0,"mine":false}"#).unwrap() };
        assert!(super::report_url(&m, "Bob (!00000001)", "Room 1").starts_with("mailto:support@borodutch.com?subject=Mesh%2B%20report%3A%20Bob"));
    }

    #[test]
    fn same_feedback_email_as_the_phone_apps() {
        let m = super::feedback_mail("Linux", "0.8.16", "Ubuntu 24.04.1 LTS", "en-US");
        assert_eq!(m.subject, "Mesh+ feedback (Linux 0.8.16)");
        assert_eq!(m.body, "\n\n--\nApp: Mesh+ Linux 0.8.16\nSystem: Ubuntu 24.04.1 LTS\nLanguage: en-US\n");
        assert_eq!(m.url, "mailto:support@borodutch.com?subject=Mesh%2B%20feedback%20%28Linux%200.8.16%29\
            &body=%0D%0A%0D%0A--%0D%0AApp%3A%20Mesh%2B%20Linux%200.8.16%0D%0ASystem%3A%20Ubuntu%2024.04.1%20LTS%0D%0ALanguage%3A%20en-US%0D%0A");
        assert_eq!(m.text, "To: support@borodutch.com\nSubject: Mesh+ feedback (Linux 0.8.16)\n\nApp: Mesh+ Linux 0.8.16\nSystem: Ubuntu 24.04.1 LTS\nLanguage: en-US\n");
        // an empty value leaves its line out
        assert_eq!(super::feedback_mail("Windows", "0.8.16", "Windows 10.0.26100.2605", "").body, "\n\n--\nApp: Mesh+ Windows 0.8.16\nSystem: Windows 10.0.26100.2605\n");
        assert_eq!(super::windows_version("\r\nMicrosoft Windows [Versión 10.0.19045.5247]\r\n"), "Windows 10.0.19045.5247");
        assert_eq!(super::windows_version(""), "Windows");
        assert_eq!(super::encode("a-Z_0.~+ &=?#é"), "a-Z_0.~%2B%20%26%3D%3F%23%C3%A9");
    }

    #[test]
    fn initials() {
        assert_eq!(super::initials("Maya Lin"), "ML");
        assert_eq!(super::initials("bob"), "BOB");
    }
}
