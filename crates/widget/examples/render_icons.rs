//! Writes the bulb icons as PNGs for eyeballing, a preview sheet showing
//! them on light and dark menu-bar backgrounds, and an `.iconset` for the
//! app icon.
//!
//! `cargo run -p widget --example render_icons`, then look in `target/icons/`.
//! To regenerate the app icon:
//! `iconutil -c icns target/icons/AppIcon.iconset -o crates/widget/assets/icon.icns`

use std::fs::{self, File};
use std::io::BufWriter;
use std::path::Path;

use lifx_status::Config;
use lifx_status::color::display_rgb;
use widget::icon::{BulbStyle, Dot, render_bulb, render_dot, render_tray};

/// Menu-bar icon size: 18pt at @2x.
const MENU_PX: u32 = 36;
/// Preview sheet scale (nearest-neighbour) so pixels are inspectable.
const ZOOM: u32 = 3;
const LIGHT_BG: [u8; 3] = [236, 236, 236];
const DARK_BG: [u8; 3] = [40, 40, 42];

fn write_png(path: &Path, height: u32, rgba: &[u8]) {
    let width = rgba.len() as u32 / 4 / height;
    let file = BufWriter::new(File::create(path).expect("create png"));
    let mut enc = png::Encoder::new(file, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(rgba))
        .expect("write png");
}

fn main() {
    let out = Path::new("target/icons");
    fs::create_dir_all(out).expect("create target/icons");

    let config = Config::default();
    let mut styles: Vec<(String, BulbStyle)> = config
        .statuses
        .iter()
        .map(|s| (s.name.clone(), BulbStyle::Filled(display_rgb(&s.hsbk()))))
        .collect();
    styles.push((
        "Custom (pale blue)".into(),
        BulbStyle::Filled((150, 200, 230)),
    ));
    styles.push(("Off".into(), BulbStyle::Outline));
    styles.push(("Unreachable".into(), BulbStyle::Unreachable));

    // (width, pixels); the timed ones are wider.
    let mut icons: Vec<(u32, Vec<u8>)> = styles
        .iter()
        .map(|(name, style)| {
            let rgba = render_bulb(MENU_PX, *style);
            let file = name.to_lowercase().replace([' ', '(', ')'], "_");
            write_png(&out.join(format!("{file}.png")), MENU_PX, &rgba);
            (MENU_PX, rgba)
        })
        .collect();
    for i in [1, 4, 6] {
        let (name, style) = &styles[i];
        let (width, rgba) = render_tray(MENU_PX, *style, true);
        let file = name.to_lowercase().replace(' ', "_");
        write_png(&out.join(format!("{file}_timed.png")), MENU_PX, &rgba);
        icons.push((width, rgba));
    }

    // Preview sheet: one row on a light background, one on dark.
    let cell = MENU_PX + 8;
    let (w, h) = (icons.iter().map(|(iw, _)| iw + 8).sum::<u32>(), cell * 2);
    let mut sheet = vec![0u8; (w * h * 4) as usize];
    for (row, bg) in [LIGHT_BG, DARK_BG].into_iter().enumerate() {
        for y in 0..cell {
            for x in 0..w {
                let i = (((row as u32 * cell + y) * w + x) * 4) as usize;
                sheet[i..i + 4].copy_from_slice(&[bg[0], bg[1], bg[2], 255]);
            }
        }
        let mut left = 4;
        for (width, rgba) in &icons {
            for y in 0..MENU_PX {
                for x in 0..*width {
                    let s = ((y * width + x) * 4) as usize;
                    let a = f32::from(rgba[s + 3]) / 255.0;
                    let dx = left + x;
                    let dy = row as u32 * cell + 4 + y;
                    let d = ((dy * w + dx) * 4) as usize;
                    for c in 0..3 {
                        let blended =
                            f32::from(rgba[s + c]) * a + f32::from(sheet[d + c]) * (1.0 - a);
                        sheet[d + c] = blended.round() as u8;
                    }
                }
            }
            left += width + 8;
        }
    }
    let mut zoomed = vec![0u8; (w * ZOOM * h * ZOOM * 4) as usize];
    for y in 0..h * ZOOM {
        for x in 0..w * ZOOM {
            let s = (((y / ZOOM) * w + x / ZOOM) * 4) as usize;
            let d = ((y * w * ZOOM + x) * 4) as usize;
            zoomed[d..d + 4].copy_from_slice(&sheet[s..s + 4]);
        }
    }
    let file = BufWriter::new(File::create(out.join("preview.png")).expect("create preview"));
    let mut enc = png::Encoder::new(file, w * ZOOM, h * ZOOM);
    enc.set_color(png::ColorType::Rgba);
    enc.write_header()
        .and_then(|mut wr| wr.write_image_data(&zoomed))
        .expect("write preview");

    for (name, dot, checked) in [
        ("dot_cyan", Dot::Colour((0, 217, 217)), false),
        ("dot_cyan_checked", Dot::Colour((0, 217, 217)), true),
        ("dot_red_checked", Dot::Colour((217, 0, 0)), true),
        ("dot_off_checked", Dot::Hollow, true),
    ] {
        write_png(
            &out.join(format!("{name}.png")),
            36,
            &render_dot(36, dot, checked),
        );
    }

    // App icon: the Meeting-orange bulb at every size iconutil wants.
    let iconset = out.join("AppIcon.iconset");
    fs::create_dir_all(&iconset).expect("create iconset");
    let app_style = BulbStyle::Filled(display_rgb(&config.statuses[1].hsbk()));
    for base in [16, 32, 128, 256, 512] {
        for scale in [1, 2] {
            let px = base * scale;
            let name = if scale == 1 {
                format!("icon_{base}x{base}.png")
            } else {
                format!("icon_{base}x{base}@2x.png")
            };
            write_png(&iconset.join(name), px, &render_bulb(px, app_style));
        }
    }
    println!(
        "wrote icons, preview.png and AppIcon.iconset to {}",
        out.display()
    );
}
