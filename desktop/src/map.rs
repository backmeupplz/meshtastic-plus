//! Every node that has shared its position, on OpenStreetMap. Clicking one opens it.
use crate::i18n::tr;
use crate::mesh::{Mesh, Node, now_ms};
use eframe::egui::{self, Color32, RichText};
use walkers::{HttpOptions, HttpTiles, Map, MapMemory, lat_lon, sources::OpenStreetMap};

#[derive(Default)]
pub struct MapView {
    tiles: Option<HttpTiles>,
    memory: MapMemory,
    fitted: bool, // zoomed to show every node once; after that the user's pan and zoom stay
}

impl MapView {
    /// The node clicked, if any.
    pub fn show(&mut self, ui: &mut egui::Ui, mesh: &Mesh) -> Option<i64> {
        let placed: Vec<&Node> = mesh.nodes.values().filter(|n| n.pos.is_some() && !mesh.blocked().contains(&n.num)).collect();
        if placed.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(48.0);
                ui.heading(tr("No locations yet"));
                ui.label(RichText::new(tr("Nodes show up here once they share their location.")).weak());
            });
            return None;
        }
        let tiles = self.tiles.get_or_insert_with(|| {
            tiles(ui.ctx(), directories::ProjectDirs::from("app", "meshplus", "Mesh+").map(|d| d.cache_dir().join("tiles")))
        });
        let (lats, lons): (Vec<f64>, Vec<f64>) = placed.iter().filter_map(|n| n.pos).unzip();
        let (south, north) = (lats.iter().copied().fold(90.0, f64::min), lats.iter().copied().fold(-90.0, f64::max));
        let (west, east) = (lons.iter().copied().fold(180.0, f64::min), lons.iter().copied().fold(-180.0, f64::max));
        if !self.fitted {
            self.fitted = true;
            let _ = self.memory.set_zoom(fit_zoom(south, north, west, east, ui.available_size()));
        }
        let center = lat_lon((south + north) / 2.0, (west + east) / 2.0);
        let (now, me) = (now_ms(), mesh.my_num);
        let mut clicked = None;
        // the wheel zooms, as on other maps (walkers' default wants Ctrl), and so does a double-click
        let map = Map::new(Some(tiles), &mut self.memory, center).zoom_with_ctrl(false).double_click_to_zoom(true);
        let shown = map.show(ui, |ui, response, projector, _| {
            let pointer = response.interact_pointer_pos().filter(|_| response.clicked());
            for n in &placed {
                let Some((lat, lon)) = n.pos else { continue };
                let at = projector.project(lat_lon(lat, lon)).to_pos2();
                let faded = n.num != me && !n.online(now); // like the phones: offline nodes at half strength
                let fill = node_color(n.num).gamma_multiply(if faded { 0.5 } else { 1.0 });
                let p = ui.painter();
                p.circle_filled(at, 18.0, Color32::WHITE.gamma_multiply(if faded { 0.5 } else { 1.0 }));
                p.circle_filled(at, 15.5, fill);
                let label = if n.short.is_empty() { n.name().chars().take(2).collect() } else { n.short.clone() };
                p.text(at, egui::Align2::CENTER_CENTER, label, egui::FontId::proportional(11.0), Color32::WHITE);
                if pointer.is_some_and(|c| c.distance(at) <= 18.0) { clicked = Some(n.num); }
                if response.hover_pos().is_some_and(|h| h.distance(at) <= 18.0) {
                    response.clone().on_hover_text(n.name());
                }
            }
            // required by the tile license
            let corner = response.rect.left_bottom() + egui::vec2(6.0, -22.0);
            ui.put(egui::Rect::from_min_size(corner, egui::vec2(220.0, 18.0)),
                egui::Hyperlink::from_label_and_url(RichText::new("© OpenStreetMap contributors").small().color(Color32::from_gray(60)), "https://www.openstreetmap.org/copyright"));
        });
        // + and - in the top right corner, for a mouse without a wheel or a touchpad
        let corner = shown.response.rect.right_top() + egui::vec2(-42.0, 10.0);
        for (i, (sign, label)) in [("+", tr("Zoom in")), ("−", tr("Zoom out"))].into_iter().enumerate() {
            let at = egui::Rect::from_min_size(corner + egui::vec2(0.0, i as f32 * 38.0), egui::vec2(32.0, 32.0));
            let b = ui.put(at, egui::Button::new(RichText::new(sign).size(18.0)).corner_radius(16.0)).on_hover_text(label);
            ui.ctx().accesskit_node_builder(b.id, |n| n.set_label(label));
            if b.clicked() { let _ = if i == 0 { self.memory.zoom_in() } else { self.memory.zoom_out() }; }
        }
        clicked
    }
}

/// OpenStreetMap's tiles, as its tile policy asks: a real user agent, and its caching headers kept (in `cache`).
fn tiles(ctx: &egui::Context, cache: Option<std::path::PathBuf>) -> HttpTiles {
    let user_agent = Some(walkers::HeaderValue::from_static(concat!("MeshPlus-desktop/", env!("CARGO_PKG_VERSION"), " (https://meshplus.app)")));
    HttpTiles::with_options(OpenStreetMap, HttpOptions { cache, user_agent, ..Default::default() }, ctx.clone())
}

/// The zoom level that fits the box in `size` points with a margin, between a continent and a street.
fn fit_zoom(south: f64, north: f64, west: f64, east: f64, size: egui::Vec2) -> f64 {
    let y = |lat: f64| (std::f64::consts::FRAC_PI_4 + lat.to_radians() / 2.0).tan().ln() / std::f64::consts::TAU; // Mercator, world = 1
    let (dx, dy) = ((east - west) / 360.0, y(north) - y(south));
    let fit = |px: f32, d: f64| if d <= 0.0 { f64::MAX } else { ((px as f64 - 96.0).max(64.0) / 256.0 / d).log2() };
    fit(size.x, dx).min(fit(size.y, dy)).clamp(2.0, 15.0)
}

/// Each node's own color, as on the phones: hsl(num mod 360, 55%, 48%).
pub fn node_color(num: i64) -> Color32 {
    egui::ecolor::Hsva::new((num.rem_euclid(360)) as f32 / 360.0, 0.71, 0.744, 1.0).into()
}

#[cfg(test)]
mod tests {
    /// Fetches one real tile over HTTPS, as the app does (ring as rustls' provider): cargo test -- --ignored live_tile
    #[test]
    #[ignore]
    fn live_tile() {
        use walkers::Tiles;
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
        let mut tiles = super::tiles(&eframe::egui::Context::default(), None);
        let start = std::time::Instant::now();
        while tiles.at(walkers::TileId { x: 0, y: 0, zoom: 0 }).is_none() {
            assert!(start.elapsed().as_secs() < 30, "no tile in 30 s");
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    #[test]
    fn zoom() {
        let size = eframe::egui::vec2(800.0, 600.0);
        assert_eq!(super::fit_zoom(52.0, 52.0, 13.0, 13.0, size), 15.0); // one node: street level at most
        let z = super::fit_zoom(47.0, 55.0, 6.0, 15.0, size); // Germany
        assert!((5.0..7.0).contains(&z), "{z}");
    }
}
