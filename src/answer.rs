//! An answer, as it is shown: paragraphs, commands kept in one piece, blocks of code,
//! and drawings. The same in the bar and in the window.
//!
//! A drawing is an SVG the assistant wrote. It may have read web pages before, so a
//! drawing that asks for anything outside itself, a file of this PC included, is shown
//! as code instead.

use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::island::{CODE_FONT, color};
use crate::{journal, t};

#[derive(Debug, PartialEq)]
enum Block {
    Text(String),
    Code(String),
    Drawing(Drawing),
}

#[derive(Clone, Debug, PartialEq)]
struct Drawing {
    svg: String,
    /// Its own size, which tells its shape.
    size: (f32, f32),
}

/// `id` tells one answer from another, `width` is the room there is.
pub fn view(id: &str, text: &str, width: f32) -> Div {
    let blocks = blocks(text).into_iter().enumerate().map(|(at, block)| {
        let id = format!("{id}-{at}");
        match block {
            Block::Text(text) => paragraphs(&text).into_any_element(),
            Block::Code(code) => code_block(id, code).into_any_element(),
            Block::Drawing(drawing) => drawn(id, drawing, width).into_any_element(),
        }
    });
    div().flex().flex_col().gap(px(14.)).children(blocks)
}

/// Cuts the text at its ``` lines. One that is never closed goes on to the end.
fn blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut lines: Vec<&str> = Vec::new();
    let mut inside = false;
    let mut close = |lines: &mut Vec<&str>, inside: bool| {
        let part = std::mem::take(lines).join("\n");
        let part = part.trim_matches('\n');
        if !part.trim().is_empty() {
            blocks.push(match (inside, drawing(part)) {
                (_, Some(drawing)) => Block::Drawing(drawing),
                (true, None) => Block::Code(part.to_string()),
                (false, None) => Block::Text(part.trim().to_string()),
            });
        }
    };
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            close(&mut lines, inside);
            inside = !inside;
        } else {
            lines.push(line);
        }
    }
    close(&mut lines, inside);
    blocks
}

/// `None` for anything but an SVG that needs nothing else than itself.
fn drawing(text: &str) -> Option<Drawing> {
    let text = text.trim();
    let start = if text.starts_with("<?xml") { text.find("<svg")? } else { 0 };
    let svg = &text[start..];
    let lower = svg.to_lowercase();
    let whole = lower.starts_with("<svg") && lower.ends_with("</svg>");
    let reaches_out = ["<image", "<script", "<foreignobject", "<!doctype", "<!entity", "<style", "url(http", "file:"];
    // « #arrow » is in the drawing itself.
    let links = lower.match_indices("href").any(|(at, _)| {
        let value = lower[at + 4..].trim_start().trim_start_matches('=').trim_start();
        !value.trim_start_matches(['"', '\'']).starts_with('#')
    });
    if !whole || links || reaches_out.iter().any(|part| lower.contains(part)) {
        return None;
    }
    let root = &svg[..svg.find('>')?];
    let attribute = |name: &str| {
        let at = root.find(&format!(" {name}="))? + name.len() + 2;
        let quote = root[at..].chars().next()?;
        root[at + 1..].split(quote).next()
    };
    let number = |text: &str| text.trim_end_matches("px").parse::<f32>().ok().filter(|n| *n > 0.0);
    let view: Vec<f32> = attribute("viewBox")
        .map(|view| view.split([' ', ',']).filter_map(|n| n.parse().ok()).collect())
        .unwrap_or_default();
    let size = match view[..] {
        [_, _, w, h] if w > 0.0 && h > 0.0 => (w, h),
        _ => (attribute("width").and_then(number)?, attribute("height").and_then(number)?),
    };
    // What a browser would forgive, and what it would choose by itself.
    let mut more = String::new();
    if attribute("xmlns").is_none() {
        more += r#" xmlns="http://www.w3.org/2000/svg""#;
    }
    if attribute("font-family").is_none() {
        more += r#" font-family="Segoe UI""#;
    }
    Some(Drawing { svg: format!("<svg{more}{}", &svg[4..]), size })
}

fn paragraphs(text: &str) -> Div {
    let parts = text.split("\n\n").map(str::trim).filter(|part| !part.is_empty());
    let paragraph = |text: &str| div().flex().flex_col().children(text.lines().map(line));
    div().flex().flex_col().gap(px(10.)).children(parts.map(paragraph))
}

/// Word by word when there is code in it, so that a command stays in one piece.
fn line(line: &str) -> Div {
    let Some(words) = words(line) else { return div().child(line.to_string()) };
    let words = words.into_iter().map(|word| {
        let parts = word.into_iter().map(|(text, code)| {
            if !code {
                return div().child(text);
            }
            div()
                .max_w_full()
                .px(px(6.))
                .rounded(px(5.))
                .bg(rgba(color::SECONDARY))
                .font_family(CODE_FONT)
                .text_size(px(12.5))
                .line_height(px(20.))
                .text_color(rgb(color::FOREGROUND))
                .child(text)
        });
        div().max_w_full().flex().items_center().children(parts)
    });
    div().flex().flex_wrap().items_center().gap_x(px(4.)).children(words)
}

/// What goes between two spaces, in pieces: text, or code between backticks. `None`
/// for a line without code.
fn words(line: &str) -> Option<Vec<Vec<(String, bool)>>> {
    let parts: Vec<&str> = line.split('`').collect();
    if parts.len() < 3 || parts.len().is_multiple_of(2) {
        return None;
    }
    let mut words: Vec<Vec<(String, bool)>> = vec![vec![]];
    for (at, part) in parts.into_iter().enumerate() {
        if at % 2 == 1 {
            words.last_mut()?.push((part.to_string(), true));
            continue;
        }
        for (n, piece) in part.split(' ').enumerate() {
            if n > 0 {
                words.push(vec![]);
            }
            if !piece.is_empty() {
                words.last_mut()?.push((piece.to_string(), false));
            }
        }
    }
    words.retain(|word| !word.is_empty());
    Some(words)
}

fn surface() -> Div {
    div().w_full().rounded(px(12.)).bg(rgba(color::WELL)).border_1().border_color(rgba(color::BORDER))
}

/// What can be done with a block, in its corner, under the mouse.
fn corner(id: String, icon: &'static str, act: impl Fn(&mut App) + 'static) -> impl IntoElement {
    div()
        .id(ElementId::Name(id.into()))
        .absolute()
        .top(px(8.))
        .right(px(8.))
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(rgb(0x33323c))
        .cursor_pointer()
        .invisible()
        .group_hover("block", |s| s.visible())
        .hover(|s| s.bg(rgb(0x43414e)))
        .child(svg().path(icon).size(px(14.)).text_color(rgb(color::FOREGROUND)))
        .on_click(move |_, _, cx| act(cx))
}

fn code_block(id: String, code: String) -> impl IntoElement {
    // Lines drawn with characters only meet when they are close.
    let drawn = code.contains(['│', '─', '┌', '├', '|']) && code.contains(['─', '└', '+']);
    let lines = code.lines().map(|line| {
        let line = if line.is_empty() { " ".to_string() } else { line.replace('\t', "    ") };
        div().whitespace_nowrap().child(line)
    });
    let text = div()
        .id(ElementId::Name(format!("{id}-text").into()))
        .overflow_x_scroll()
        .px(px(14.))
        .py(px(12.))
        .font_family(CODE_FONT)
        .text_size(px(12.5))
        .line_height(px(if drawn { 16. } else { 19. }))
        .text_color(rgb(color::FOREGROUND))
        .children(lines);
    let copied = code.clone();
    let copy = corner(format!("{id}-copy"), "icons/copy.svg", move |cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
    });
    surface().group("block").relative().child(text).child(copy)
}

fn drawn(id: String, drawing: Drawing, room: f32) -> impl IntoElement {
    let (w, h) = drawing.size;
    let inner = room - 34.;
    let width = w.min(inner);
    let image = Arc::new(Image::from_bytes(ImageFormat::Svg, drawing.svg.clone().into_bytes()));
    let picture = img(image).w(px(width)).h(px(width * h / w)).with_fallback(|| {
        let says = div().text_size(px(12.)).text_color(rgb(color::MUTED_FG)).child(t!("drawing.unreadable"));
        says.into_any_element()
    });
    let larger = corner(format!("{id}-larger"), "icons/maximize-2.svg", move |cx| match page(&drawing.svg) {
        Ok(file) => cx.open_with_system(&file),
        Err(err) => journal::note(t!("drawing.not_opened", error = err)),
    });
    surface()
        .group("block")
        .relative()
        .p(px(16.))
        .flex()
        .justify_center()
        .when(inner > 0., |s| s.child(picture))
        .child(larger)
}

/// The drawing on a page of its own, as dark as ours, for the browser.
fn page(svg: &str) -> std::io::Result<PathBuf> {
    let file = std::env::temp_dir().join("murmure-schema.html");
    let style = "html{background:#1c1b22}body{margin:0;min-height:100vh;display:grid;place-items:center}svg{width:min(92vw,1400px);height:auto;max-height:94vh}";
    // Nothing runs in it and nothing is fetched, whatever the drawing says.
    let policy =
        r#"<meta http-equiv="Content-Security-Policy" content="default-src 'none'; style-src 'unsafe-inline'">"#;
    std::fs::write(
        &file,
        format!("<!doctype html><meta charset=\"utf-8\">{policy}<title>Murmure</title><style>{style}</style>{svg}"),
    )?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::{Block, blocks, drawing, words};

    #[test]
    fn a_command_stays_whole_with_its_full_stop() {
        let piece = |text: &str, code| (text.to_string(), code);
        let cut = words("Lance `git fetch`, puis `ls`.").unwrap();
        assert_eq!(cut[0], [piece("Lance", false)]);
        assert_eq!(cut[1], [piece("git fetch", true), piece(",", false)]);
        assert_eq!(cut[3], [piece("ls", true), piece(".", false)]);
        assert!(words("Aucun code ici.").is_none() && words("Un ` tout seul").is_none());
    }

    #[test]
    fn code_and_drawings_leave_the_text() {
        let text = "Voici :\n\n```rust\nfn main() {}\n\n  // fin\n```\nEt :\n```svg\n<svg viewBox=\"0 0 200 100\"><rect/></svg>\n```\nVoilà.";
        let found = blocks(text);
        assert_eq!(found[0], Block::Text("Voici :".into()));
        assert_eq!(found[1], Block::Code("fn main() {}\n\n  // fin".into()));
        assert!(matches!(&found[3], Block::Drawing(d) if d.size == (200., 100.) && d.svg.contains("xmlns=")));
        assert_eq!(found[4], Block::Text("Voilà.".into()));
        // Cut short: what is there is still shown as code.
        assert_eq!(blocks("```\nls"), [Block::Code("ls".into())]);
        // Without the marks around it.
        assert!(matches!(blocks("<svg width=\"10\" height='20px'></svg>")[0], Block::Drawing(_)));
    }

    #[test]
    fn a_drawing_cannot_reach_outside_itself() {
        let svg = |inside: &str| format!("<svg viewBox=\"0 0 10 10\">{inside}</svg>");
        assert!(drawing(&svg("<path marker-end=\"url(#a)\"/><use href=\"#a\"/>")).is_some());
        for inside in [
            "<image href=\"C:/photo.png\"/>",
            "<use xlink:href = 'https://example.com/a.svg#b'/>",
            "<script>x</script>",
            "<rect fill=\"url(https://example.com/x)\"/>",
            "<foreignObject/>",
        ] {
            assert!(drawing(&svg(inside)).is_none(), "{inside}");
        }
        assert!(drawing("<svg viewBox=\"0 0 0 0\"></svg>").is_none() && drawing("<svg><rect/>").is_none());
    }
}
