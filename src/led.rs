//! Draws quotes as a one-row LED dot matrix. One LED is PITCH x PITCH screen pixels.

use std::ffi::c_void;
use std::ptr::null_mut;

use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, SIZE};
use windows::Win32::Graphics::Gdi::*;

use crate::quotes::Entry;

pub const PITCH: usize = 2;
/// One row of the 12-dot bitmap font: 24px of text, the size of a taskbar icon.
const ROWS: usize = 12;
/// Band height in screen pixels at 100% scale, the same as the search box.
pub const HEIGHT: usize = 32;
const GAP: usize = 20;
/// Wider space between headlines, so one does not run into the next.
const HEADLINE_GAP: usize = 48;
/// Width in pixels of each gradient end.
const FADE: usize = 96;

/// Appearance switches; they can be combined.
#[derive(Clone, Copy, Default)]
pub struct Style {
    pub fade: bool,
    pub transparent: bool,
}

// 0x00RRGGBB
const ORANGE: u32 = 0x00FF8C1A;
const PINK: u32 = 0x00FF3D9A;
const GREEN: u32 = 0x0033E05A;
const WHITE: u32 = 0x00E8E8E8;

/// The whole marquee in LED coordinates; 0 means an unlit LED.
pub struct Strip {
    pub width: usize,
    dots: Vec<u32>,
    /// Where each clickable entry starts and ends, in LED columns.
    links: Vec<(usize, usize, String)>,
}

fn number(value: f64) -> String {
    let decimals = if (value - value.round()).abs() < 1e-6 {
        0
    } else if value.abs() < 1000.0 || (value * 10.0 - (value * 10.0).round()).abs() > 1e-6 {
        2
    } else {
        1
    };
    let text = format!("{:.*}", decimals, value.abs());
    let (int, frac) = text.split_once('.').unwrap_or((&text, ""));
    let mut out = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if !frac.is_empty() {
        out.push('.');
        out.push_str(frac);
    }
    out
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

fn colorref(rgb: u32) -> COLORREF {
    COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | (rgb >> 16))
}

fn bitmap_info(width: i32, height: i32) -> BITMAPINFO {
    BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            biHeight: -height, // top-down
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

impl Strip {
    /// The page of the entry shown at LED column `column` of the marquee.
    pub fn link_at(&self, column: usize) -> Option<&str> {
        let column = column % self.width;
        self.links
            .iter()
            .find(|(start, end, _)| (*start..*end).contains(&column))
            .map(|(_, _, url)| url.as_str())
    }

    pub fn new(entries: &[Entry]) -> Result<Strip> {
        unsafe {
            let dc = CreateCompatibleDC(None);
            let font = CreateFontW(
                -(ROWS as i32), 0, 0, 0, FW_NORMAL.0 as i32, 0, 0, 0,
                SHIFTJIS_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS,
                NONANTIALIASED_QUALITY, 0, w!("ＭＳ ゴシック"),
            );
            let old_font = SelectObject(dc, font.into());
            let measure = |s: &str| {
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(dc, &wide(s), &mut size);
                size.cx
            };

            // (x, y, text, color)
            let mut runs: Vec<(i32, i32, String, u32)> = Vec::new();
            let mut links = Vec::new();
            let mut x = 0i32;
            for entry in entries {
                // Messages without a page are white; quotes and headlines are orange.
                let notice = entry.value.is_none() && entry.url.is_none();
                runs.push((x, 0, entry.name.clone(), if notice { WHITE } else { ORANGE }));
                let mut end = x + measure(&entry.name);
                if let Some((price, change)) = entry.value {
                    let price = number(price);
                    let (sign, color) = if change > 0.0 {
                        ("+", PINK)
                    } else if change < 0.0 {
                        ("-", GREEN)
                    } else {
                        ("±", WHITE)
                    };
                    let change = format!("{sign}{}", number((change * 100.0).round() / 100.0));
                    let price_x = end + measure(" ");
                    let change_x = price_x + measure(&price) + measure(" ");
                    end = change_x + measure(&change);
                    runs.push((price_x, 0, price, ORANGE));
                    runs.push((change_x, 0, change, color));
                }
                if let Some(url) = &entry.url {
                    links.push((x as usize, end as usize, url.clone()));
                }
                let headline = entry.value.is_none() && entry.url.is_some();
                x = end + if headline { HEADLINE_GAP } else { GAP } as i32;
            }

            let width = (x.max(1)) as usize;
            let mut bits: *mut c_void = null_mut();
            let info = bitmap_info(width as i32, ROWS as i32);
            let bitmap = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)?;
            let old_bitmap = SelectObject(dc, bitmap.into());
            SetBkMode(dc, TRANSPARENT);
            for (x, y, text, color) in &runs {
                SetTextColor(dc, colorref(*color));
                let _ = TextOutW(dc, *x, *y, &wide(text));
            }
            let _ = GdiFlush();
            let dots = std::slice::from_raw_parts(bits as *const u32, width * ROWS)
                .iter()
                .map(|p| p & 0x00FF_FFFF)
                .collect();

            SelectObject(dc, old_bitmap);
            SelectObject(dc, old_font);
            let _ = DeleteObject(bitmap.into());
            let _ = DeleteObject(font.into());
            let _ = DeleteDC(dc);
            Ok(Strip { width, dots, links })
        }
    }

    /// Fills one frame of premultiplied ARGB pixels, scrolled by `offset` LEDs.
    pub fn compose(&self, frame: &mut [u32], width: usize, height: usize, offset: usize, style: Style) {
        // Alpha 1 is invisible but still receives mouse clicks.
        let background = if style.transparent { 0x0100_0000 } else { 0xFF08_0808 };
        frame.fill(background);
        let top = height.saturating_sub(ROWS * PITCH) / 2;
        for row in 0..ROWS {
            for col in 0..width / PITCH {
                let lit = self.dots[row * self.width + (col + offset) % self.width];
                if lit == 0 && style.transparent {
                    continue;
                }
                let base = if lit == 0 { 0x0016_1412 } else { lit };
                // Dimmer right and bottom pixels give each LED its grain. Over the
                // taskbar the grain is made with opacity instead of darkness.
                let shade = |num: u32| {
                    let color = scale(base, num * 255 / 100);
                    let alpha = if style.transparent { num * 255 / 100 } else { 255 };
                    (alpha << 24) | color
                };
                let (x, y) = (col * PITCH, top + row * PITCH);
                if y + 1 < height {
                    frame[y * width + x] = shade(100);
                    frame[y * width + x + 1] = shade(72);
                    frame[(y + 1) * width + x] = shade(72);
                    frame[(y + 1) * width + x + 1] = shade(34);
                }
            }
        }
        if style.fade {
            fade_edges(frame, width);
        }
    }
}

/// Multiplies the three low channels by `factor` / 255.
fn scale(rgb: u32, factor: u32) -> u32 {
    let channel = |shift: u32| (((rgb >> shift) & 0xFF) * factor / 255) << shift;
    channel(16) | channel(8) | channel(0)
}

/// Ramps both ends of the band from clear to solid so it melts into the taskbar.
fn fade_edges(frame: &mut [u32], width: usize) {
    let ramp = FADE.min(width / 4);
    for x in 0..ramp {
        let t = x as f32 / ramp as f32;
        let factor = (t * t * (3.0 - 2.0 * t) * 255.0) as u32;
        for line in frame.chunks_exact_mut(width) {
            for i in [x, width - 1 - x] {
                let pixel = line[i];
                let alpha = ((pixel >> 24) * factor / 255).max(1);
                line[i] = (alpha << 24) | scale(pixel, factor);
            }
        }
    }
}
