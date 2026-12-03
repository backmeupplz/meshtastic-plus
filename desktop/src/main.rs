// No console window next to the app on Windows
#![windows_subsystem = "windows"]

mod links;
mod mesh;
mod proto;

use eframe::egui::{self, Align, Color32, Layout, RichText};
use links::Event;
use mesh::{Mesh, REGIONS, clean, convo_key, fit_bytes, hex_id, now_ms, region_name};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Instant;

const GREEN: Color32 = Color32::from_rgb(0x2E, 0x9E, 0x4F);
const MAX_TEXT: usize = 200; // bytes a Meshtastic text message can carry

fn main() -> eframe::Result {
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
}

impl App {
    fn new(ctx: &egui::Context) -> App {
        ctx.all_styles_mut(|s| {
            s.visuals.selection.bg_fill = GREEN;
            s.visuals.hyperlink_color = GREEN;
        });
        let (tx, events) = mpsc::channel();
        let repaint = ctx.clone();
        let sink: links::Sink = Arc::new(move |e| {
            let _ = tx.send(e);
            repaint.request_repaint();
        });
        App {
            mesh: Mesh::new(sink.clone()), events, sink, ports: vec![], ports_at: None, found: vec![], scanning: None,
            scan_note: String::new(), address: String::new(), nodes_tab: false, open: None, draft: String::new(),
            long: String::new(), short: String::new(), region: 0, room_dialog: None, note: None, tick: Instant::now(),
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
        self.mesh.connect_named(&key, name);
    }

    fn pump(&mut self) {
        while let Ok(e) = self.events.try_recv() {
            match e {
                Event::Found(id, name) => {
                    if !self.found.iter().any(|f| f.0 == id) { self.found.push((id, name)); }
                }
                Event::Scan(why) => {
                    self.scan_note = why;
                    self.scanning = None;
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
            ui.label("Chat with people nearby over your Meshtastic radio, no internet needed.");
            ui.add_space(12.0);
            if !self.mesh.status.is_empty() { ui.label(RichText::new(&self.mesh.status).strong()); }
            if self.mesh.active {
                ui.add_space(8.0);
                ui.spinner();
                if self.mesh.transport() == "Bluetooth" {
                    ui.label("The first time, your computer asks for the PIN shown on the node's screen.");
                }
                if ui.button("Cancel").clicked() { self.mesh.forget(); }
            }
        });
        if self.mesh.active { return; }
        ui.add_space(12.0);
        let width = ui.available_width().min(560.0);
        ui.vertical_centered(|ui| {
            ui.set_max_width(width);
            ui.with_layout(Layout::top_down(Align::Min), |ui| self.connect_options(ui));
        });
    }

    fn connect_options(&mut self, ui: &mut egui::Ui) {
        let saved = self.mesh.saved().to_vec();
        if !saved.is_empty() {
            section(ui, "Your nodes");
            for (key, name) in saved {
                ui.horizontal(|ui| {
                    let how = match key.split_once(':').map(|k| k.0) { Some("usb") => "USB", Some("tcp") => "Wi-Fi", _ => "Bluetooth" };
                    ui.label(format!("{} · {how}", if name.is_empty() { "Node" } else { &name }));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.small_button("Forget").clicked() { self.mesh.forget_saved(&key); }
                        if ui.button("Connect").clicked() { self.connect(key.clone(), Some(name.clone())); }
                    });
                });
            }
        }

        section(ui, "USB cable");
        if self.ports_at.is_none_or(|t| t.elapsed().as_secs() >= 2) {
            self.ports = links::serial_ports();
            self.ports_at = Some(Instant::now());
        }
        if self.ports.is_empty() {
            ui.label("Plug your node into this computer with a USB cable.");
        }
        for (path, name) in self.ports.clone() {
            ui.horizontal(|ui| {
                ui.label(format!("{name} ({path})"));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Connect").clicked() { self.connect(format!("usb:{path}"), None); }
                });
            });
        }

        section(ui, "Bluetooth");
        if self.scanning.is_some() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Looking for nodes…");
                if ui.small_button("Stop").clicked() { self.stop_scan(); }
            });
        } else if ui.button("Find nodes nearby").clicked() {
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
                    if ui.button("Connect").clicked() { self.connect(format!("ble:{id}"), Some(name.clone())); }
                });
            });
        }

        section(ui, "Wi-Fi");
        ui.label("A node with Wi-Fi on the same network: its address, as shown on its screen.");
        ui.horizontal(|ui| {
            let field = ui.add(egui::TextEdit::singleline(&mut self.address).hint_text("192.168.1.20"));
            let go = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (ui.button("Connect").clicked() || go) && !self.address.trim().is_empty() {
                match links::tcp_endpoint(&self.address) {
                    Some(_) => self.connect(format!("tcp:{}", self.address.trim()), None),
                    None => self.mesh.status = "That doesn't look like a node address".into(),
                }
            }
        });
    }

    // Region: a fresh node stays silent until it knows which radio band is legal here

    fn region_screen(&mut self, ui: &mut egui::Ui) {
        ui.vertical_centered(|ui| {
            ui.add_space(32.0);
            ui.heading("Where are you?");
            ui.label("Your node stays silent until it knows which radio band is legal in your country.");
            ui.add_space(12.0);
            region_picker(ui, &mut self.region);
            ui.add_space(12.0);
            if ui.add_enabled(self.region != 0, egui::Button::new("Use this region")).clicked() {
                self.mesh.save_region(self.region);
            }
        });
    }

    // Main screen

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Mesh+").strong().color(GREEN));
            ui.label(format!("{} · {}", self.mesh.my_long, self.mesh.transport()));
            if self.mesh.status != "Connected" {
                if !self.mesh.connected { ui.spinner(); }
                ui.label(RichText::new(&self.mesh.status).weak());
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⚙ Settings").clicked() {
                    self.long = self.mesh.my_long.clone();
                    self.short = self.mesh.my_short.clone();
                    self.region = self.mesh.region;
                    self.open = Some(Open::Settings);
                }
                if let Some((text, at)) = &self.note {
                    if at.elapsed().as_secs() < 4 { ui.label(RichText::new(text).color(GREEN)); }
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.nodes_tab, false, "Chats");
            ui.selectable_value(&mut self.nodes_tab, true, format!("Nodes ({})", self.mesh.nodes.len().saturating_sub(1)));
            if !self.nodes_tab {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.add_enabled(self.mesh.connected, egui::Button::new("+ Room")).clicked() { self.room_dialog = Some(Default::default()); }
                });
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| if self.nodes_tab { self.node_list(ui) } else { self.chat_list(ui) });
    }

    fn chat_list(&mut self, ui: &mut egui::Ui) {
        let mut rows: Vec<(String, String, f64)> = self.mesh.rooms.values().map(|r| {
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
        rows.extend(dms);
        for (key, title, _) in rows {
            let unread = self.mesh.unread(&key);
            let preview = self.mesh.messages().filter(|m| m.convo() == key).last().map(|m| {
                let text = if self.mesh.filter() { clean(&m.text) } else { m.text.clone() };
                if m.mine { format!("You: {text}") } else if m.peer == 0 { format!("{}: {text}", m.name) } else { text }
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

    fn node_list(&mut self, ui: &mut egui::Ui) {
        let now = now_ms();
        let mut nodes: Vec<_> = self.mesh.nodes.values().filter(|n| n.num != self.mesh.my_num).cloned().collect();
        nodes.sort_by(|a, b| b.favorite.cmp(&a.favorite).then(b.last_heard.total_cmp(&a.last_heard)));
        if nodes.is_empty() { ui.label("No other nodes heard yet."); }
        for n in nodes {
            let dot = if n.online(now) { RichText::new("●").color(GREEN) } else { RichText::new("○").weak() };
            ui.horizontal(|ui| {
                ui.label(dot);
                let star = if n.favorite { "★ " } else { "" };
                if ui.selectable_label(self.open == Some(Open::Node(n.num)), format!("{star}{}", n.name())).clicked() {
                    self.open = Some(Open::Node(n.num));
                }
            });
            ui.label(RichText::new(format!("{} · heard {}", n.short, ago(n.last_heard))).weak().small());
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
            ui.label("You left this room.");
            return;
        }
        if self.mesh.unread(key) > 0 { self.mesh.mark_read(key); }
        egui::Panel::top("convo-head").show(ui, |ui| {
            ui.horizontal(|ui| {
                match &room {
                    Some(r) => {
                        ui.heading(format!("# {}", r.title()));
                        if r.is_public() { ui.label(RichText::new("Open to everyone nearby").weak()); }
                        else { ui.label(RichText::new("Private, encrypted").weak()); }
                    }
                    None => {
                        ui.heading(self.mesh.name_of(peer));
                        ui.label(RichText::new("Direct message, end-to-end encrypted").weak());
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(r) = &room {
                        if r.index != 0 && ui.button("Leave").clicked() {
                            self.mesh.leave_room(r.index);
                            self.open = None;
                        }
                        if ui.button("Copy invite link").clicked() {
                            ui.ctx().copy_text(self.mesh.invite(r));
                            self.say("Invite link copied");
                        }
                    } else if ui.button("Profile").clicked() {
                        self.open = Some(Open::Node(peer));
                    }
                });
            });
        });
        egui::Panel::bottom("composer").show(ui, |ui| {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let send = ui.button("Send");
                let field = ui.add_sized([ui.available_width(), 28.0],
                    egui::TextEdit::singleline(&mut self.draft).hint_text("Message").char_limit(MAX_TEXT));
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
                if messages.is_empty() { ui.label(RichText::new("No messages yet. Say hi!").weak()); }
                for m in messages {
                    let text = if self.mesh.filter() { clean(&m.text) } else { m.text.clone() };
                    let layout = if m.mine { Layout::top_down(Align::Max) } else { Layout::top_down(Align::Min) };
                    ui.with_layout(layout, |ui| {
                        egui::Frame::new()
                            .fill(if m.mine { GREEN.gamma_multiply(0.35) } else { ui.visuals().faint_bg_color })
                            .corner_radius(10.0)
                            .inner_margin(egui::Margin::symmetric(10, 6))
                            .show(ui, |ui| {
                                ui.set_max_width(ui.available_width() * 0.7);
                                if !m.mine && m.peer == 0 { ui.label(RichText::new(&m.name).strong().small()); }
                                ui.add(egui::Label::new(text).selectable(true).wrap());
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new(time(m.time)).weak().small());
                                    if m.mine {
                                        if m.status == "✗" {
                                            if ui.small_button("✗ Not sent, retry").clicked() { self.mesh.retry(&m); }
                                        } else {
                                            ui.label(RichText::new(&m.status).small().color(GREEN));
                                        }
                                    }
                                });
                            });
                    });
                    ui.add_space(4.0);
                }
            });
        });
    }

    fn node_view(&mut self, ui: &mut egui::Ui, num: i64) {
        let Some(n) = self.mesh.nodes.get(&num).cloned() else {
            ui.label("This node isn't in your node's list anymore.");
            return;
        };
        ui.heading(n.name());
        ui.label(RichText::new(format!("{} · {}", n.short, hex_id(n.num))).weak());
        ui.add_space(8.0);
        let mut row = |label: &str, value: String| { ui.horizontal(|ui| { ui.label(RichText::new(label).weak()); ui.label(value); }); };
        row("Last heard", ago(n.last_heard));
        if let Some(h) = n.hops { row("Hops away", if h == 0 { "Direct".into() } else { h.to_string() }); }
        if let Some(s) = n.snr { row("Signal (SNR)", format!("{s:.1} dB")); }
        if let Some(p) = n.power() { row("Power", p); }
        if let Some((lat, lon)) = n.pos { row("Position", format!("{lat:.5}, {lon:.5}")); }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            if ui.button("Message").clicked() { self.open = Some(Open::Convo(convo_key(0, num))); }
            let fav = if n.favorite { "Remove from favorites" } else { "Add to favorites" };
            if ui.button(fav).clicked() { self.mesh.set_favorite(num, !n.favorite); }
            if let Some((lat, lon)) = n.pos {
                ui.hyperlink_to("Open map", format!("https://www.openstreetmap.org/?mlat={lat}&mlon={lon}#map=15/{lat}/{lon}"));
            }
        });
    }

    fn settings(&mut self, ui: &mut egui::Ui) {
        ui.heading("Settings");
        ui.add_space(8.0);
        section(ui, "Your name on the mesh");
        ui.horizontal(|ui| {
            ui.add(egui::TextEdit::singleline(&mut self.long).hint_text("Name"));
            ui.add(egui::TextEdit::singleline(&mut self.short).hint_text("Short").desired_width(48.0));
            self.long = fit_bytes(&self.long, 39);
            self.short = fit_bytes(&self.short, 4);
            if ui.button("Save").clicked() && !self.long.trim().is_empty() {
                let short = if self.short.trim().is_empty() { initials(&self.long) } else { self.short.trim().to_string() };
                self.mesh.set_owner(self.long.trim(), &short);
            }
        });
        section(ui, "Region");
        ui.horizontal(|ui| {
            region_picker(ui, &mut self.region);
            if ui.add_enabled(self.region != self.mesh.region && self.region != 0, egui::Button::new("Save")).clicked() {
                self.mesh.save_region(self.region);
            }
        });
        ui.label(RichText::new("The node restarts when its name or region changes; Mesh+ reconnects by itself.").weak().small());
        section(ui, "Messages");
        let mut filter = self.mesh.filter();
        if ui.checkbox(&mut filter, "Filter objectionable words").changed() { self.mesh.set_filter(filter); }
        section(ui, "Node");
        ui.label(format!("{} over {}{}", self.mesh.my_long, self.mesh.transport(),
            if self.mesh.firmware.is_empty() { String::new() } else { format!(", firmware {}", self.mesh.firmware) }));
        if ui.button("Disconnect").clicked() {
            self.mesh.forget();
            self.open = None;
        }
        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Mesh+ {}", option_env!("MESHPLUS_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")))).weak().small());
            ui.hyperlink_to("meshplus.app", "https://meshplus.app");
        });
    }

    fn dialogs(&mut self, ui: &mut egui::Ui) {
        if self.mesh.ask_name {
            egui::Modal::new(egui::Id::unique("name")).show(ui.ctx(), |ui| {
                ui.set_width(360.0);
                ui.heading("Pick a name");
                ui.label("This is how you show up for people on the mesh.");
                ui.text_edit_singleline(&mut self.long);
                self.long = fit_bytes(&self.long, 39);
                ui.horizontal(|ui| {
                    if ui.add_enabled(!self.long.trim().is_empty(), egui::Button::new("Save")).clicked() {
                        let long = self.long.trim().to_string();
                        self.mesh.set_owner(&long, &initials(&long));
                    }
                    if ui.button("Later").clicked() { self.mesh.name_asked(); }
                });
            });
        }
        let Some((name, link, msg)) = self.room_dialog.as_mut() else { return };
        let mut close = false;
        let mut result: Option<(String, Option<i32>)> = None;
        let mut create: Option<String> = None;
        let modal = egui::Modal::new(egui::Id::unique("room")).show(ui.ctx(), |ui| {
            ui.set_width(400.0);
            ui.heading("New private room");
            ui.label("Only people you invite can read it.");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(name).hint_text("Room name"));
                *name = fit_bytes(&name.replace(' ', ""), 11);
                if ui.add_enabled(!name.trim().is_empty(), egui::Button::new("Create")).clicked() { create = Some(name.trim().to_string()); }
            });
            ui.add_space(12.0);
            ui.heading("Join a room");
            ui.label("Paste an invite link (from Mesh+ or the official Meshtastic apps).");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(link).hint_text("https://meshtastic.org/e/#…"));
                if ui.add_enabled(!link.trim().is_empty(), egui::Button::new("Join")).clicked() { result = Some((String::new(), None)); }
            });
            if !msg.is_empty() { ui.label(RichText::new(msg.as_str()).color(Color32::LIGHT_RED)); }
            ui.add_space(8.0);
            if ui.button("Cancel").clicked() { close = true; }
        });
        if modal.should_close() { close = true; }
        if let Some(n) = create {
            match self.mesh.create_room(&n) {
                Some(i) => { self.open = Some(Open::Convo(convo_key(i, 0))); close = true; }
                None => self.room_dialog.as_mut().unwrap().2 = "Your node already has 8 rooms. Leave one first.".into(),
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

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump();
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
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
            None => {
                ui.centered_and_justified(|ui| ui.label(RichText::new("Pick a chat or a node").weak()));
            }
        });
        self.dialogs(ui);
    }
}

fn section(ui: &mut egui::Ui, title: &str) {
    ui.add_space(12.0);
    ui.label(RichText::new(title).strong());
    ui.separator();
}

fn region_picker(ui: &mut egui::Ui, region: &mut i64) {
    egui::ComboBox::from_id_salt("region").selected_text(region_name(*region)).width(280.0).show_ui(ui, |ui| {
        for (code, name) in REGIONS { ui.selectable_value(region, *code, *name); }
    });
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
    if t.date_naive() == Local::now().date_naive() { t.format("%H:%M").to_string() } else { t.format("%b %-d, %H:%M").to_string() }
}

fn ago(ms: f64) -> String {
    if ms <= 0.0 { return "never".into(); }
    let min = ((now_ms() - ms) / 60_000.0).max(0.0) as i64;
    match min {
        0 => "just now".into(),
        1..60 => format!("{min} min ago"),
        60..1440 => format!("{} h ago", min / 60),
        _ => format!("{} days ago", min / 1440),
    }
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
    fn initials() {
        assert_eq!(super::initials("Maya Lin"), "ML");
        assert_eq!(super::initials("bob"), "BOB");
    }
}
