//! The program's mark: a rounded square with a little waveform of four bars.
//!
//! It is described here once. The top bar paints it with the painter of the
//! window ([`paint`]), and the icon of the window and of the program file is
//! the same mark in pixels ([`draw`]).

use eframe::egui::{self, Color32, Painter, Pos2, Rect, pos2, vec2};

use crate::theme;

/// The side of the mark in its own measure, which is that of the top bar.
pub const SIDE: f32 = 30.0;
const CORNER: f32 = 9.0;
/// How tall the bars are, how wide, and how far it is from one to the next.
const BARS: [f32; 4] = [8.0, 16.0, 11.0, 5.0];
const BAR_WIDTH: f32 = 2.6;
const PITCH: f32 = 4.7;
const INK: Color32 = Color32::from_rgb(0x24, 0x16, 0x06);

/// The largest size Windows shows the icon of a program in.
const LARGEST: u32 = 256;

/// Each side of a pixel is looked at in this many places to find out how
/// much of the pixel a shape covers.
const PLACES: u32 = 8;

/// Paints the mark with its left upper corner at `at`.
pub fn paint(painter: &Painter, at: Pos2) {
    let mark = Rect::from_min_size(at, vec2(SIDE, SIDE));
    painter.rect_filled(mark, CORNER, theme::ACCENT);
    let first = mark.center().x - 1.5 * PITCH;
    for (index, height) in BARS.into_iter().enumerate() {
        let center = pos2(first + PITCH * index as f32, mark.center().y);
        let bar = Rect::from_center_size(center, vec2(BAR_WIDTH, height));
        painter.rect_filled(bar, BAR_WIDTH / 2.0, INK);
    }
}

/// Up to this many pixels the waveform is drawn larger than its share of
/// the mark: true to scale its bars would be hairlines in a title bar.
const SMALL: u32 = 24;
const SMALL_WAVEFORM: f32 = 1.25;

/// The bars of a mark that is `size` pixels wide, on whole pixels: in a
/// small icon a bar that begins between two of them is a grey smear.
fn bars(size: u32) -> [Rect; 4] {
    let whole = size as f32;
    let boost = if size <= SMALL { SMALL_WAVEFORM } else { 1.0 };
    let scale = whole / SIDE * boost;
    let pitch = (PITCH * scale).round();
    let width = (BAR_WIDTH * scale).round();
    // In the middle, or half a pixel beside it, which nobody sees.
    let left = ((whole - 3.0 * pitch - width) / 2.0).floor();
    // From top to bottom it would be seen, because each bar shows it: one
    // stands in the middle if its height is even where that of the mark
    // is, and odd where that is.
    let odd = whole % 2.0;
    let mut corner = left;
    BARS.map(|height| {
        let height = 2.0 * ((height * scale - odd) / 2.0).round() + odd;
        let bar = Rect::from_min_size(pos2(corner, (whole - height) / 2.0), vec2(width, height));
        corner += pitch;
        bar
    })
}

/// Whether the point lies in `rect` with its corners rounded by `radius`.
fn inside(rect: Rect, radius: f32, point: Pos2) -> bool {
    let nearest = rect.shrink(radius).clamp(point);
    nearest.distance_sq(point) <= radius * radius
}

/// The share of the pixel at `x` and `y` that the rounded `rect` covers.
fn coverage(rect: Rect, radius: f32, x: u32, y: u32) -> f32 {
    let place = |pixel: u32, step: u32| pixel as f32 + (step as f32 + 0.5) / PLACES as f32;
    let hit = (0..PLACES * PLACES)
        .filter(|n| {
            inside(
                rect,
                radius,
                pos2(place(x, n % PLACES), place(y, n / PLACES)),
            )
        })
        .count();
    hit as f32 / (PLACES * PLACES) as f32
}

/// The mark in a square of `size` by `size` pixels: red, green, blue and
/// opacity of each, line by line from the top.
pub fn draw(size: u32) -> Vec<u8> {
    let square = Rect::from_min_size(Pos2::ZERO, vec2(size as f32, size as f32));
    let corner = CORNER * size as f32 / SIDE;
    let bars = bars(size);
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let ink = bars
                .iter()
                .map(|bar| coverage(*bar, bar.width() / 2.0, x, y))
                .fold(0.0, f32::max);
            let color = theme::mix(theme::ACCENT, INK, ink);
            let opacity = (coverage(square, corner, x, y) * 255.0).round() as u8;
            pixels.extend([color.r(), color.g(), color.b(), opacity]);
        }
    }
    pixels
}

/// The icon of the window, for systems that ask the window for it.
pub fn of_the_window() -> egui::IconData {
    egui::IconData {
        rgba: draw(LARGEST),
        width: LARGEST,
        height: LARGEST,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sizes in the icon of the program file: what Windows asks for in
    /// lists, title bars, the taskbar and the desktop, at the scalings from
    /// 100 to 200 %, and the size it makes all others from.
    const SIZES: [u32; 9] = [16, 20, 24, 32, 40, 48, 64, 96, LARGEST];

    /// The icon of the program file, which the build script puts there.
    const COMMITTED: &[u8] = include_bytes!("../assets/deinklang.ico");

    fn number(file: &[u8], at: usize) -> usize {
        u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize
    }

    /// A picture the way icons have always held them: a bitmap from the
    /// bottom up, in blue, green, red and opacity, and behind it a mask
    /// from the days before opacity, which hides nothing here.
    fn bitmap(size: u32) -> Vec<u8> {
        // The height counts the mask as well.
        let mut picture = [40, size, 2 * size, 1 | 32 << 16, 0, 0, 0, 0, 0, 0]
            .map(u32::to_le_bytes)
            .concat();
        for line in draw(size).chunks_exact(4 * size as usize).rev() {
            for pixel in line.as_chunks::<4>().0 {
                picture.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        // One bit for each pixel, each line filled up to four bytes.
        picture.resize(picture.len() + (size.div_ceil(32) * 4 * size) as usize, 0);
        picture
    }

    /// The pixels of a [`bitmap`] that is `size` pixels wide.
    fn pixels_of(picture: &[u8], size: u32) -> Vec<u8> {
        let line = 4 * size as usize;
        let lines = picture[40..].chunks_exact(line).take(size as usize).rev();
        lines
            .flat_map(|line| line.as_chunks::<4>().0)
            .flat_map(|pixel| [pixel[2], pixel[1], pixel[0], pixel[3]])
            .collect()
    }

    /// The mark as a PNG: the largest picture would take 256 KiB as a
    /// bitmap.
    fn packed(size: u32) -> Vec<u8> {
        let mut png = Vec::new();
        let mut encoder = png::Encoder::new(&mut png, size, size);
        encoder.set_color(png::ColorType::Rgba);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&draw(size)).unwrap();
        writer.finish().unwrap();
        png
    }

    fn unpacked(picture: &[u8]) -> Vec<u8> {
        let mut reader = png::Decoder::new(std::io::Cursor::new(picture))
            .read_info()
            .unwrap();
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        reader.next_frame(&mut pixels).unwrap();
        pixels
    }

    /// The icon file: a list of the pictures and where each begins, then
    /// the pictures, as Microsoft describes it.
    fn ico() -> Vec<u8> {
        let pictures = SIZES.map(|size| {
            if size == LARGEST {
                packed(size)
            } else {
                bitmap(size)
            }
        });
        let count = SIZES.len();
        let mut file = vec![0, 0, 1, 0, count as u8, 0];
        let mut offset = 6 + 16 * count;
        for (size, picture) in SIZES.iter().zip(&pictures) {
            // A side of 256 is written as 0.
            let side = *size as u8;
            file.extend([side, side, 0, 0, 1, 0, 32, 0]);
            file.extend((picture.len() as u32).to_le_bytes());
            file.extend((offset as u32).to_le_bytes());
            offset += picture.len();
        }
        file.extend(pictures.concat());
        file
    }

    /// The pictures in an icon file: the side of each, and its pixels.
    fn pictures(file: &[u8]) -> Vec<(u32, Vec<u8>)> {
        assert_eq!(file[..4], [0, 0, 1, 0]);
        (0..usize::from(file[4]))
            .map(|index| {
                let entry = 6 + 16 * index;
                let offset = number(file, entry + 12);
                let picture = &file[offset..offset + number(file, entry + 8)];
                match file[entry] {
                    0 => (LARGEST, unpacked(picture)),
                    side => (side.into(), pixels_of(picture, side.into())),
                }
            })
            .collect()
    }

    /// Leaves what is drawn in `target/icon`: the file, for taking over
    /// after the mark was changed, and its pictures for looking at.
    #[test]
    fn the_icon_of_the_program_file_is_the_mark_as_it_is_drawn() {
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/icon");
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("deinklang.ico"), ico()).unwrap();
        for size in SIZES {
            std::fs::write(directory.join(format!("{size}.png")), packed(size)).unwrap();
        }

        let drawn = SIZES.map(|size| (size, draw(size))).to_vec();
        // The pixels are compared and not the files: another version of the
        // library may pack them differently.
        assert_eq!(pictures(&ico()), drawn);
        assert!(
            pictures(COMMITTED) == drawn,
            "assets/deinklang.ico is not what is drawn; look at the pictures in \
             target/icon and copy the deinklang.ico from there"
        );
    }

    #[test]
    fn the_bars_stand_on_whole_pixels_in_the_middle_of_the_mark() {
        for size in 16..=LARGEST {
            let bars = bars(size);
            for bar in bars {
                for edge in [bar.min.x, bar.min.y, bar.max.x, bar.max.y] {
                    assert_eq!(edge, edge.round(), "{size}: {bar:?}");
                }
                assert_eq!(bar.min.y + bar.max.y, size as f32, "{size}: {bar:?}");
                assert!(bar.width() >= 1.0 && bar.height() >= bar.width(), "{size}");
            }
            let aside = size as f32 - bars[0].min.x - bars[3].max.x;
            assert!(aside == 0.0 || aside == 1.0, "{size}: {aside}");
            // There is room between any two.
            for pair in bars.windows(2) {
                assert!(pair[0].max.x < pair[1].min.x, "{size}: {pair:?}");
            }
        }
    }

    #[test]
    fn the_mark_fills_its_square_but_for_the_corners() {
        let size = 32;
        let pixels = draw(size);
        assert_eq!(pixels.len(), 32 * 32 * 4);
        let at = |x: u32, y: u32| {
            let from = ((y * size + x) * 4) as usize;
            &pixels[from..from + 4]
        };
        let [r, g, b, _] = theme::ACCENT.to_array();
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!(at(31, 31)[3], 0);
        assert_eq!(at(16, 0), [r, g, b, 255]);
        assert_eq!(at(0, 16), [r, g, b, 255]);
        let bar = bars(size)[1].center();
        let [r, g, b, _] = INK.to_array();
        assert_eq!(at(bar.x as u32, bar.y as u32), [r, g, b, 255]);
        let icon = of_the_window();
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }
}
