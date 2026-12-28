//! The Tacet logo: a long rest on a staff, in a rounded square of mint. One drawing for the title
//! bar, the tray, the exe's .ico, the Mac's .icns and the README, in whole pixels at every size.

/// The signature mint. The accent colour picked in Settings doesn't change it.
const MINT: [f32; 3] = [126.0, 220.0, 176.0];
const INK: [f32; 3] = [12.0, 20.0, 16.0];
const DARK: [f32; 3] = [31.0, 44.0, 40.0];
const AMBER: [f32; 3] = [255.0, 200.0, 90.0];

/// What the logo says in the tray. Everywhere else it is Live.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Look {
    /// Others can hear you.
    Live,
    /// Mint on dark: nothing is going out right now.
    Quiet,
    /// Struck through, on amber: muted.
    Muted,
}

const SUPER: i32 = 4;

/// RGBA pixels, n x n. Sizes are on a grid of 32, rounded to whole pixels, so that the staff is
/// still five clear lines at 16 px. Only the corners and the strike are smoothed.
pub fn rgba(look: Look, n: u32) -> Vec<u8> {
    let (tile, sign, faint) = match look {
        Look::Live => (MINT, INK, 0.42),
        Look::Quiet => (DARK, MINT, 0.5),
        Look::Muted => (AMBER, INK, 0.42),
    };
    let staff: [f32; 3] = std::array::from_fn(|c| tile[c] + (sign[c] - tile[c]) * faint);
    let size = n as f32;
    let n = n as i32;
    let px = |units: f32, least: i32| ((size * units / 32.0).round() as i32).max(least);
    let (pitch, line) = (px(4.5, 2), px(0.75, 1));
    let top = (n - 4 * pitch - line + 1) / 2;
    // The rest lies on the middle line, its posts reach from the second to the fourth.
    let mut bar = px(4.0, line + 2);
    bar += (bar - line) % 2;
    let bar_top = top + 2 * pitch - (bar - line) / 2;
    let (left, post, margin) = (px(8.0, 1), px(2.0, 1), px(3.5, 2));
    let radius = size / 4.0;
    let strike = (size * 2.4 / 32.0).max(1.3);
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    for y in 0..n {
        for x in 0..n {
            // From the nearer side.
            let side = x.min(n - 1 - x);
            let on_bar = side >= left && (bar_top..bar_top + bar).contains(&y);
            let on_post = (left..left + post).contains(&side) && (top + pitch..top + 3 * pitch + line).contains(&y);
            let on_line = side >= margin && (0..5).any(|i| (0..line).contains(&(y - top - i * pitch)));
            let here = if on_bar || on_post { sign } else if on_line { staff } else { tile };
            let (mut sum, mut inside) = ([0.0; 3], 0);
            for sub in 0..SUPER * SUPER {
                let at = |p: i32, s: i32| p as f32 + (s as f32 + 0.5) / SUPER as f32;
                let (u, v) = (at(x, sub % SUPER), at(y, sub / SUPER));
                let past = |p: f32| (radius - p.min(size - p)).max(0.0);
                if past(u).hypot(past(v)) > radius {
                    continue;
                }
                inside += 1;
                // How far off the strike's middle, and along it.
                let (off, along) = ((u + v - size).abs() * 0.707, (u - v).abs() * 0.707);
                let c = if look != Look::Muted || along > size * 0.467 || off > strike * 1.3 {
                    here
                } else if off > strike / 2.0 {
                    tile
                } else {
                    sign
                };
                sum = std::array::from_fn(|k| sum[k] + c[k]);
            }
            out.extend(sum.map(|s| (s / inside.max(1) as f32).round() as u8));
            out.push((inside * 255 / (SUPER * SUPER)) as u8);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exact sizes for the title bar, the taskbar, the tray and Explorer at 100 to 200%.
    const ICO_SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 128, 256];

    fn png(n: u32, rgba: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut e = png::Encoder::new(&mut out, n, n);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(rgba).unwrap();
        out
    }

    /// A .ico with one PNG per size.
    fn ico() -> Vec<u8> {
        let mut head = vec![0, 0, 1, 0];
        head.extend((ICO_SIZES.len() as u16).to_le_bytes());
        let mut offset = 6 + 16 * ICO_SIZES.len() as u32;
        let mut images = Vec::new();
        for n in ICO_SIZES {
            let img = png(n, &rgba(Look::Live, n));
            head.extend([n as u8, n as u8, 0, 0]); // 256 is written as 0
            head.extend(1u16.to_le_bytes());
            head.extend(32u16.to_le_bytes());
            head.extend((img.len() as u32).to_le_bytes());
            head.extend(offset.to_le_bytes());
            offset += img.len() as u32;
            images.extend(img);
        }
        head.extend(images);
        head
    }

    /// The Mac app icon: an .icns of PNGs, (type, size) per entry, 16 to 512 pt at 1x and 2x,
    /// with the empty border Mac icons have.
    fn icns() -> Vec<u8> {
        let sizes = [(b"icp4", 16), (b"ic11", 32), (b"icp5", 32), (b"ic12", 64), (b"ic07", 128), (b"ic13", 256), (b"ic08", 256), (b"ic14", 512), (b"ic09", 512), (b"ic10", 1024)];
        let mut body = Vec::new();
        for (kind, n) in sizes {
            let edge = (n as f32 * 0.1).round() as usize;
            let tile = n as usize - 2 * edge;
            let mut all = vec![0; (n * n * 4) as usize];
            for (y, row) in rgba(Look::Live, tile as u32).chunks(tile * 4).enumerate() {
                all[((y + edge) * n as usize + edge) * 4..][..tile * 4].copy_from_slice(row);
            }
            let data = png(n, &all);
            body.extend(kind);
            body.extend((data.len() as u32 + 8).to_be_bytes());
            body.extend(data);
        }
        let mut out = b"icns".to_vec();
        out.extend((body.len() as u32 + 8).to_be_bytes());
        out.extend(body);
        out
    }

    /// Every PNG in a file, decoded: the encoder's bytes change with the features other crates turn
    /// on in its compressor, the picture doesn't.
    fn pictures(file: &[u8]) -> Vec<(u32, Vec<u8>)> {
        let starts = file.windows(8).enumerate().filter(|(_, w)| w == b"\x89PNG\r\n\x1a\n");
        starts
            .map(|(i, _)| {
                let mut reader = png::Decoder::new(std::io::Cursor::new(&file[i..])).read_info().unwrap();
                let mut px = vec![0; reader.output_buffer_size().unwrap()];
                let n = reader.next_frame(&mut px).unwrap().width;
                (n, px)
            })
            .collect()
    }

    #[test]
    fn the_logo_has_its_staff_at_every_size() {
        for n in [16, 20, 24, 32, 36, 40, 48, 64, 128, 256] {
            let px = rgba(Look::Live, n);
            let at = |x: u32, y: u32| &px[((y * n + x) * 4) as usize..][..4];
            assert_eq!(at(0, 0)[3], 0, "{n}: the corner is see-through");
            assert_eq!(at(n / 2, 1), [126, 220, 176, 255], "{n}: mint");
            assert_eq!(at(n / 2, n / 2)[..3], [12, 20, 16], "{n}: the rest");
            // Beside the rest: five lines with mint between them.
            let x = n * 3 / 16;
            let lines = (1..n).filter(|&y| at(x, y)[1] < 200 && at(x, y)[3] == 255 && at(x, y - 1)[1] > 200).count();
            assert_eq!(lines, 5, "{n}");
        }
    }

    /// build.rs, build-mac.sh and the README use these. WRITE_ICONS=1 cargo test the_icon_files
    /// draws them again.
    #[test]
    fn the_icon_files_are_current() {
        let logo = png(256, &rgba(Look::Live, 256));
        for (name, want) in [("micclean.ico", ico()), ("micclean.icns", icns()), ("logo.png", logo)] {
            let path = format!("{}/assets/{name}", env!("CARGO_MANIFEST_DIR"));
            if std::env::var_os("WRITE_ICONS").is_some() {
                std::fs::write(&path, &want).unwrap();
            }
            assert!(std::fs::read(&path).is_ok_and(|have| pictures(&have) == pictures(&want)), "run with WRITE_ICONS=1 to draw {path} again");
        }
    }
}
