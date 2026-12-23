//! Prototype. What an order sees where Windows describes nothing: a chat, a game, a
//! drawing app. The window is drawn once more, in memory, and two things are found in it,
//! on this PC: its texts, by the recognizer that comes with Windows, and its drawings, by
//! their edges.
//!
//! The picture is never kept, and never leaves whole. What a model may get, once the user
//! allowed it, is a list of these texts and a `board` of these drawings: it picks a number
//! far better than it aims at a pixel.

use std::ffi::c_void;

use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Foundation::{COLORREF, HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateCompatibleDC, CreateDIBSection,
    CreateFontW, DEFAULT_CHARSET, DIB_RGB_COLORS, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, DeleteDC, DeleteObject,
    DrawTextW, FW_BOLD, GdiFlush, HALFTONE, HBITMAP, HDC, HGDIOBJ, OUT_DEFAULT_PRECIS, SRCCOPY, SelectObject,
    SetBkMode, SetBrushOrgEx, SetStretchBltMode, SetTextColor, StretchBlt, TRANSPARENT,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
use windows::core::w;

/// Apps that draw with the graphics card would give an empty picture without it. The name
/// is missing from the `windows` crate.
const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// Beyond, it is no longer a window to act on, but a wall of them.
const TEXTS: usize = 200;
const DRAWINGS: usize = 48;
/// The strokes of one drawing are closer to each other than this, in pixels.
const CELL: usize = 4;
/// Two neighbours that differ by more, over their three colours, are an edge.
const EDGE: i32 = 48;
/// The side of a drawing, before the scale of the screen: not a dot, not a photo.
const SIDES: std::ops::RangeInclusive<f32> = 12.0..=100.0;
/// Two colours this close, out of 255, are the same one, a little lighter under the mouse.
const CLOSE: i64 = 24;

/// Something found in a picture. Without a text, it is a drawing.
pub struct Mark {
    pub text: String,
    /// In the picture.
    pub place: RECT,
}

/// A picture that Windows can draw into.
struct Canvas {
    dc: HDC,
    bitmap: HBITMAP,
    before: HGDIOBJ,
    bits: *const u8,
    width: i32,
    height: i32,
}

impl Canvas {
    fn new(width: i32, height: i32) -> Option<Self> {
        if width <= 0 || height <= 0 {
            return None;
        }
        let header = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // Negative: the first line is the top one.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let info = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut c_void = std::ptr::null_mut();
        // SAFETY: `info` and `bits` outlive the calls; what is made is given back in `Drop`.
        unsafe {
            let dc = CreateCompatibleDC(None);
            let Ok(bitmap) = CreateDIBSection(Some(dc), &info, DIB_RGB_COLORS, &mut bits, None, 0) else {
                let _ = DeleteDC(dc);
                return None;
            };
            let before = SelectObject(dc, bitmap.into());
            Some(Self { dc, bitmap, before, bits: bits.cast(), width, height })
        }
    }

    fn whole(&self) -> RECT {
        RECT { left: 0, top: 0, right: self.width, bottom: self.height }
    }

    /// Blue, green, red and nothing, for each pixel.
    fn pixels(&self) -> &[u8] {
        // SAFETY: Windows gave that many bytes, freed with `self`, and has finished drawing.
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts(self.bits, self.width as usize * self.height as usize * 4)
        }
    }

    /// Copies a part of `from` there, at another size.
    fn draw(&self, from: &Canvas, part: RECT, there: RECT) {
        // SAFETY: both pictures are alive.
        unsafe {
            SetStretchBltMode(self.dc, HALFTONE);
            let _ = SetBrushOrgEx(self.dc, 0, 0, None);
            let (wide, high) = size(&there);
            let (its_wide, its_high) = size(&part);
            let _ = StretchBlt(
                self.dc,
                there.left,
                there.top,
                wide,
                high,
                Some(from.dc),
                part.left,
                part.top,
                its_wide,
                its_high,
                SRCCOPY,
            );
        }
    }
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: made in `new`, and nobody else has them.
        unsafe {
            SelectObject(self.dc, self.before);
            let _ = DeleteObject(self.bitmap.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

fn size(place: &RECT) -> (i32, i32) {
    (place.right - place.left, place.bottom - place.top)
}

pub fn middle(place: &RECT) -> POINT {
    POINT { x: (place.left + place.right) / 2, y: (place.top + place.bottom) / 2 }
}

pub fn holds(place: &RECT, at: POINT) -> bool {
    (place.left..place.right).contains(&at.x) && (place.top..place.bottom).contains(&at.y)
}

/// A window, as it was drawn at one moment.
pub struct Picture {
    /// See `Canvas::pixels`.
    pixels: Vec<u8>,
    width: i32,
    height: i32,
    /// Where its corner is on the screen.
    corner: POINT,
    /// 1 on a screen at 100 %.
    pub scale: f32,
}

impl Picture {
    /// That window alone: neither what covers it, nor what is beside it.
    pub fn of(window: HWND) -> Option<Self> {
        let mut place = RECT::default();
        // SAFETY: `place` and the picture outlive the calls; a closed window gives an error.
        unsafe {
            GetWindowRect(window, &mut place).ok()?;
            let (width, height) = size(&place);
            let canvas = Canvas::new(width, height)?;
            let corner = POINT { x: place.left, y: place.top };
            let scale = (GetDpiForWindow(window) as f32 / 96.0).max(1.0);
            let drawn = PrintWindow(window, canvas.dc, PW_RENDERFULLCONTENT).as_bool();
            drawn.then(|| Self { pixels: canvas.pixels().to_vec(), width, height, corner, scale })
        }
    }

    /// Itself, to be drawn elsewhere.
    fn canvas(&self) -> Option<Canvas> {
        let canvas = Canvas::new(self.width, self.height)?;
        // SAFETY: both hold that many bytes, and nobody else has the new one.
        unsafe { std::ptr::copy_nonoverlapping(self.pixels.as_ptr(), canvas.bits.cast_mut(), self.pixels.len()) };
        Some(canvas)
    }

    pub fn on_screen(&self, place: &RECT) -> RECT {
        let POINT { x, y } = self.corner;
        RECT { left: place.left + x, top: place.top + y, right: place.right + x, bottom: place.bottom + y }
    }

    pub fn in_picture(&self, place: &RECT) -> RECT {
        let POINT { x, y } = self.corner;
        RECT { left: place.left - x, top: place.top - y, right: place.right - x, bottom: place.bottom - y }
    }

    /// Its texts and its drawings, in the order they are read. `known` is what Windows
    /// already describes, with its name: it is not found twice.
    pub fn marks(&self, known: &[(RECT, String)]) -> Vec<Mark> {
        let known: Vec<_> = known.iter().map(|(place, name)| (self.in_picture(place), name.to_lowercase())).collect();
        // Without a language Windows can read, the drawings are still there.
        let mut texts = self.texts().unwrap_or_default();
        let hidden: Vec<RECT> = texts.iter().map(|text| text.place).collect();
        let is_small = |place: &RECT| {
            let (width, height) = size(place);
            width as f32 <= 240.0 * self.scale && height as f32 <= 60.0 * self.scale
        };
        texts.retain(|mark| {
            let (at, text) = (middle(&mark.place), mark.text.to_lowercase());
            !known.iter().any(|(place, name)| holds(place, at) && (is_small(place) || name.contains(&text)))
        });
        texts.truncate(TEXTS);
        let mut drawings = drawings(&self.pixels, self.width as usize, &hidden, self.scale);
        drawings.retain(|place| !known.iter().any(|(its, _)| is_small(its) && holds(its, middle(place))));
        drawings.truncate(DRAWINGS);
        texts.extend(drawings.into_iter().map(|place| Mark { text: String::new(), place }));
        let line = (24.0 * self.scale) as i32;
        texts.sort_by_key(|mark| (middle(&mark.place).y / line, mark.place.left));
        texts
    }

    fn texts(&self) -> windows::core::Result<Vec<Mark>> {
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        // Small letters are missed: it reads better at the size of a screen at 200 %.
        let largest = OcrEngine::MaxImageDimension()? as f32 / self.width.max(self.height) as f32;
        let zoom = (2.0 / self.scale).clamp(1.0, 2.0).min(largest);
        let there = |side: i32| (side as f32 * zoom) as i32;
        let (width, height) = (there(self.width), there(self.height));
        let Some((own, larger)) = self.canvas().zip(Canvas::new(width, height)) else { return Ok(Vec::new()) };
        larger.draw(&own, own.whole(), larger.whole());
        let writer = DataWriter::new()?;
        writer.WriteBytes(larger.pixels())?;
        let bitmap = SoftwareBitmap::CreateCopyWithAlphaFromBuffer(
            &writer.DetachBuffer()?,
            BitmapPixelFormat::Bgra8,
            width,
            height,
            BitmapAlphaMode::Ignore,
        )?;
        let mut marks = Vec::new();
        for line in engine.RecognizeAsync(&bitmap)?.join()?.Lines()? {
            let mut words = Vec::new();
            for word in line.Words()? {
                let its = word.BoundingRect()?;
                let side = |at: f32| (at / zoom) as i32;
                let place = RECT {
                    left: side(its.X),
                    top: side(its.Y),
                    right: side(its.X + its.Width) + 1,
                    bottom: side(its.Y + its.Height) + 1,
                };
                words.push((String::from_utf16_lossy(&word.Text()?), place));
            }
            marks.extend(phrases(words));
        }
        Ok(marks)
    }

    /// The drawings among these, enlarged, each on the right of its number: a PNG.
    pub fn board(&self, drawings: &[(usize, RECT)]) -> Option<Vec<u8>> {
        const ACROSS: i32 = 6;
        const TILE: (i32, i32) = (128, 72);
        const SIDE: i32 = 64;
        let lines = (drawings.len() as i32 + ACROSS - 1) / ACROSS;
        let (own, board) = (self.canvas()?, Canvas::new(ACROSS * TILE.0, lines * TILE.1)?);
        // SAFETY: the picture was just made, and is not read meanwhile.
        unsafe { std::ptr::write_bytes(board.bits.cast_mut(), 0xff, board.width as usize * board.height as usize * 4) };
        // SAFETY: the font is freed below, once it is no longer the one in use.
        let font = unsafe {
            CreateFontW(
                30,
                0,
                0,
                0,
                FW_BOLD.0 as i32,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                w!("Arial"),
            )
        };
        // SAFETY: as above.
        let before = unsafe {
            SetBkMode(board.dc, TRANSPARENT);
            SetTextColor(board.dc, COLORREF(0));
            SelectObject(board.dc, font.into())
        };
        for (at, (number, place)) in drawings.iter().enumerate() {
            let (left, top) = (at as i32 % ACROSS * TILE.0, at as i32 / ACROSS * TILE.1);
            let mut text: Vec<u16> = number.to_string().encode_utf16().collect();
            let mut there = RECT { left, top, right: left + 54, bottom: top + TILE.1 };
            // SAFETY: the text and its place outlive the call.
            unsafe { DrawTextW(board.dc, &mut text, &mut there, DT_RIGHT | DT_VCENTER | DT_SINGLELINE) };
            let (width, height) = size(place);
            let zoom = (SIDE as f32 / width.max(height).max(1) as f32).min(2.0);
            let (width, height) = ((width as f32 * zoom) as i32, (height as f32 * zoom) as i32);
            let (left, top) = (left + 60 + (SIDE - width) / 2, top + (TILE.1 - height) / 2);
            board.draw(&own, *place, RECT { left, top, right: left + width, bottom: top + height });
        }
        // SAFETY: as above.
        unsafe {
            SelectObject(board.dc, before);
            let _ = DeleteObject(font.into());
        }
        let colours: Vec<u8> = board.pixels().chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
        let mut file = Vec::new();
        let mut encoder = png::Encoder::new(&mut file, board.width as u32, board.height as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_compression(png::Compression::Fast);
        encoder.write_header().ok()?.write_image_data(&colours).ok()?;
        Some(file)
    }

    /// Does that place still look the same in a later picture? A click there would
    /// otherwise land on something else.
    pub fn still_shows(&self, later: &Picture, place: &RECT) -> bool {
        if (self.width, self.height) != (later.width, later.height) {
            return false;
        }
        let (mut apart, mut count) = (0i64, 0i64);
        for y in place.top.max(0)..place.bottom.min(self.height) {
            let at = |x: i32| (y as usize * self.width as usize + x.clamp(0, self.width) as usize) * 4;
            let line = at(place.left)..at(place.right);
            for (one, other) in self.pixels[line.clone()].iter().zip(&later.pixels[line]) {
                apart += i64::from(one.abs_diff(*other));
                count += 1;
            }
        }
        // One byte out of four is no colour.
        count > 0 && apart * 4 / 3 / count < CLOSE
    }
}

/// Words on the same line but far from each other are two texts.
fn phrases(words: Vec<(String, RECT)>) -> Vec<Mark> {
    let mut found: Vec<Mark> = Vec::new();
    for (text, place) in words {
        match found.last_mut() {
            Some(mark) if place.left - mark.place.right < (place.bottom - place.top) * 3 / 2 => {
                mark.text = format!("{} {text}", mark.text);
                mark.place.right = mark.place.right.max(place.right);
                mark.place.top = mark.place.top.min(place.top);
                mark.place.bottom = mark.place.bottom.max(place.bottom);
            }
            _ => found.push(Mark { text, place }),
        }
    }
    // A stroke or a dot taken for a letter.
    found.retain(|mark| mark.text.chars().filter(|c| c.is_alphanumeric()).count() > 1);
    found
}

/// What stands out from its surroundings, is neither tiny nor large, and is not in
/// `hidden`: an icon, a colour to pick, a face.
fn drawings(pixels: &[u8], width: usize, hidden: &[RECT], scale: f32) -> Vec<RECT> {
    let height = pixels.len() / 4 / width.max(1);
    let (across, down) = (width / CELL, height / CELL);
    let mut covered = vec![false; width * height];
    for place in hidden {
        let clip = |at: i32, most: usize| (at.max(0) as usize).min(most);
        for y in clip(place.top - 2, height)..clip(place.bottom + 2, height) {
            covered[y * width + clip(place.left - 2, width)..y * width + clip(place.right + 2, width)].fill(true);
        }
    }
    let apart = |a: usize, b: usize| -> i32 {
        (0..3).map(|colour| i32::from(pixels[a * 4 + colour].abs_diff(pixels[b * 4 + colour]))).sum()
    };
    let mut edges = vec![false; across * down];
    for y in 1..down * CELL {
        for x in 1..across * CELL {
            let at = y * width + x;
            if !covered[at] && (apart(at, at - 1) > EDGE || apart(at, at - width) > EDGE) {
                edges[y / CELL * across + x / CELL] = true;
            }
        }
    }
    let sides = SIDES.start() * scale..=SIDES.end() * scale;
    let (mut found, mut next) = (Vec::new(), Vec::new());
    for first in 0..edges.len() {
        if !std::mem::take(&mut edges[first]) {
            continue;
        }
        next.push(first);
        let (mut left, mut right, mut top, mut bottom) = (across, 0, down, 0);
        while let Some(cell) = next.pop() {
            let (x, y) = (cell % across, cell / across);
            (left, right, top, bottom) = (left.min(x), right.max(x), top.min(y), bottom.max(y));
            for y in y.saturating_sub(1)..(y + 2).min(down) {
                for x in x.saturating_sub(1)..(x + 2).min(across) {
                    if std::mem::take(&mut edges[y * across + x]) {
                        next.push(y * across + x);
                    }
                }
            }
        }
        let place = RECT {
            left: (left * CELL) as i32,
            top: (top * CELL) as i32,
            right: ((right + 1) * CELL) as i32,
            bottom: ((bottom + 1) * CELL) as i32,
        };
        let (width, height) = size(&place);
        if sides.contains(&(width as f32)) && sides.contains(&(height as f32)) {
            found.push(place);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREY: [u8; 4] = [40, 40, 40, 0];

    fn place(left: i32, top: i32, width: i32, height: i32) -> RECT {
        RECT { left, top, right: left + width, bottom: top + height }
    }

    fn painted(width: i32, height: i32, parts: &[(RECT, [u8; 4])]) -> Picture {
        let mut pixels = Vec::new();
        for y in 0..height {
            for x in 0..width {
                let part = parts.iter().rev().find(|(place, _)| holds(place, POINT { x, y }));
                pixels.extend(part.map_or(GREY, |(_, colour)| *colour));
            }
        }
        Picture { pixels, width, height, corner: POINT { x: 100, y: 50 }, scale: 1.0 }
    }

    fn found(picture: &Picture, hidden: &[RECT]) -> Vec<RECT> {
        drawings(&picture.pixels, picture.width as usize, hidden, 1.0)
    }

    #[test]
    fn icons_are_found_and_the_rest_is_not() {
        let (icon, other) = (place(40, 40, 32, 32), place(120, 40, 24, 24));
        let picture = painted(
            400,
            300,
            &[
                (icon, [200, 200, 200, 0]),
                (other, [0, 200, 0, 0]),
                // A dot, a line, and a photo.
                (place(200, 40, 4, 4), [255; 4]),
                (place(0, 100, 400, 1), [255; 4]),
                (place(40, 120, 200, 150), [90, 10, 200, 0]),
            ],
        );
        let all = found(&picture, &[]);
        assert_eq!(all.len(), 2, "{all:?}");
        for (its, wanted) in all.iter().zip([icon, other]) {
            assert!(holds(its, middle(&wanted)));
            assert!((middle(its).x - middle(&wanted).x).abs() <= 4 && (middle(its).y - middle(&wanted).y).abs() <= 4);
        }
        // A text was read there.
        assert_eq!(found(&picture, &[icon]).len(), 1);
    }

    #[test]
    fn far_words_are_two_texts() {
        let words = |list: &[(&str, i32, i32)]| {
            phrases(list.iter().map(|(text, left, width)| (text.to_string(), place(*left, 10, *width, 16))).collect())
        };
        let texts = |marks: Vec<Mark>| marks.into_iter().map(|mark| mark.text).collect::<Vec<_>>();
        let line = words(&[("Salon", 0, 40), ("vocal", 46, 40), ("Rejoindre", 300, 70)]);
        assert_eq!(texts(line), ["Salon vocal", "Rejoindre"]);
        assert!(texts(words(&[("|", 0, 4), ("#", 100, 8)])).is_empty());
        assert_eq!(words(&[("Page", 10, 40), ("suivante", 56, 60)])[0].place, place(10, 10, 106, 16));
    }

    #[test]
    fn the_board_shows_each_drawing_with_its_number() {
        let picture = painted(200, 100, &[(place(20, 20, 40, 40), [0, 0, 255, 0])]);
        let file = picture.board(&[(7, place(20, 20, 40, 40)), (12, place(100, 20, 20, 20))]).unwrap();
        let mut reader = png::Decoder::new(std::io::Cursor::new(file)).read_info().unwrap();
        let mut colours = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut colours).unwrap();
        assert_eq!((frame.width, frame.height), (768, 72));
        let at = |x: usize, y: usize| &colours[(y * 768 + x) * 3..][..3];
        // Red on the right of the first number, which is black on white.
        assert_eq!(at(92, 36), [255, 0, 0]);
        assert_eq!(at(1, 1), [255, 255, 255]);
        assert!((0..54).any(|x| (20..52).any(|y| at(x, y)[0] < 80)));
        assert!(picture.board(&[]).is_none());
    }

    #[test]
    fn a_place_that_changed_is_not_clicked() {
        let button = place(40, 40, 40, 20);
        let before = painted(200, 100, &[(button, [200, 60, 60, 0])]);
        assert!(before.still_shows(&painted(200, 100, &[(button, [215, 75, 75, 0])]), &button), "under the mouse");
        assert!(!before.still_shows(&painted(200, 100, &[]), &button), "gone");
        assert!(!before.still_shows(&painted(300, 100, &[(button, [200, 60, 60, 0])]), &button), "another size");
        assert!(!before.still_shows(&before, &place(500, 500, 10, 10)), "out of the window");
    }

    #[test]
    fn places_go_from_the_picture_to_the_screen_and_back() {
        let picture = painted(10, 10, &[]);
        let there = picture.on_screen(&place(1, 2, 3, 4));
        assert_eq!(there, place(101, 52, 3, 4));
        assert_eq!(picture.in_picture(&there), place(1, 2, 3, 4));
    }
}
