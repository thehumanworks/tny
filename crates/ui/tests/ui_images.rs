#![cfg(feature = "terminal")]

use base64::{Engine, engine::general_purpose::STANDARD};
use image::{ImageFormat, RgbaImage};
use std::io::Cursor;
use tny_ui::{
    document::{parse, safe_text, snippet},
    kitty,
    ui::{self, Event, Images, Role, Session, Theme},
};

const LAKE: &[u8] = include_bytes!("../examples/documents/lake.png");
const COVER: &str = include_str!("../examples/documents/cover.tny.md");

fn open() -> Session {
    Session::new(parse(COVER).unwrap(), "h/m/1", 1)
}
fn png(w: u32, h: u32) -> Vec<u8> {
    let pixels = RgbaImage::from_fn(w, h, |_, y| {
        image::Rgba(if y % 2 == 0 {
            [255, 0, 0, 255]
        } else {
            [0, 0, 255, 255]
        })
    });
    let mut out = Cursor::new(Vec::new());
    pixels.write_to(&mut out, ImageFormat::Png).unwrap();
    out.into_inner()
}

#[test]
fn only_named_assets_can_draw_and_tiny_or_plain_targets_stay_readable() {
    let mut s = open();
    let theme = Theme::default();
    for mode in [Images::Kitty, Images::Unicode, Images::Text] {
        let frame = s.render(64, 24, &theme, mode);
        assert_eq!(frame.images[0].mode, Images::Text);
        assert!(frame.plain().join("").contains("Sunset over a lake"));
        assert!(!frame.ansi().join("").contains("\x1b_G"));
    }
    for invalid in [
        "../lake",
        "/lake",
        "http://host/lake",
        "a\x1b[2J",
        "_bad",
        "",
    ] {
        assert!(s.asset(invalid, LAKE).is_err());
    }
    s.asset("lake", LAKE).unwrap();
    for (w, h, mode) in [
        (64, 24, Images::Text),
        (8, 24, Images::Kitty),
        (36, 6, Images::Unicode),
    ] {
        let f = s.render(w, h, &theme, mode);
        assert!(f.images.iter().all(|p| p.mode == Images::Text));
        assert!(f.plain().iter().all(|s| safe_text(s)));
        assert!(!f.ansi().join("").contains("\x1b_G"));
    }
}

#[test]
fn kitty_payload_is_a_bounded_png_with_no_extra_terminal_commands() {
    let mut s = open();
    s.asset("lake", LAKE).unwrap();
    let f = s.render(48, 24, &Theme::default(), Images::Kitty);
    let p = &f.images[0];
    assert_eq!(p.mode, Images::Kitty);
    assert_eq!((p.x, p.width, p.height), (0, 48, 6));
    let mut encoded = String::new();
    let mut done = false;
    for (i, part) in f.ansi()[p.y].split("\x1b_G").skip(1).enumerate() {
        let packet = part.split_once("\x1b\\").unwrap().0;
        let (head, body) = packet.split_once(';').unwrap();
        assert!(!done);
        done = head.ends_with("m=0");
        let more = if done { 0 } else { 1 };
        if i == 0 {
            assert_eq!(head, format!("a=T,t=d,f=100,q=2,c=48,r=6,C=1,m={more}"));
        } else {
            assert_eq!(head, format!("m={more}"));
        }
        assert!(body.len() <= 4096);
        encoded.push_str(body);
    }
    assert!(done && encoded.len() <= 512 * 1024);
    let bytes = STANDARD.decode(encoded).unwrap();
    assert_eq!(image::guess_format(&bytes).unwrap(), ImageFormat::Png);
    let decoded = image::load_from_memory(&bytes).unwrap();
    assert_eq!(decoded.width(), decoded.height() * 4);
    let expected = image::load_from_memory(LAKE).unwrap().thumbnail(384, 192);
    assert_eq!(decoded.as_bytes(), expected.as_bytes());
    let semantic = serde_json::to_string(&f).unwrap();
    assert!(!semantic.contains("\\u001b") && !semantic.contains("iVBORw0"));
    assert!(f.plain().join("").contains("Sunset over a lake"));
}

#[test]
fn unicode_carries_both_pixels_and_does_not_move_the_form() {
    let mut s = open();
    s.asset("lake", &png(12, 6)).unwrap();
    let theme = Theme::default();
    let f = s.render(12, 24, &theme, Images::Unicode);
    let p = &f.images[0];
    assert_eq!((p.mode, p.width, p.height), (Images::Unicode, 12, 3));
    let first = f.rows[p.y].iter().find(|s| s.role == Role::Image).unwrap();
    assert!(first.text.starts_with('▀'));
    assert_eq!(first.fg, Some([255, 0, 0]));
    assert_eq!(first.bg, Some([0, 0, 255]));
    assert!(f.ansi()[p.y].contains("38;2;255;0;0;48;2;0;0;255m▀"));
    assert_eq!(f, s.render(12, 24, &theme, Images::Unicode));
    let check = f.hits.iter().find(|h| h.id == "credit").unwrap();
    let kitty = s.render(12, 24, &theme, Images::Kitty);
    assert_eq!(f.hits, kitty.hits);
    assert_eq!(f.cursor, kitty.cursor);
    s.handle(Event::Pointer {
        x: check.x,
        y: check.y,
        phase: "down".into(),
    })
    .unwrap();
    assert_eq!(s.values()["credit"], true);
    let text = s.render(48, 24, &theme, Images::Text);
    assert!(text.plain().join("").contains("[x] Add photo credit"));
}

#[test]
fn invalid_or_oversize_assets_cannot_displace_a_successful_binding() {
    let mut s = open();
    s.asset("lake", LAKE).unwrap();
    let original = s.render(72, 36, &Theme::default(), Images::Unicode);
    for raw in [&b"not an image"[..], &vec![0; (2 << 20) + 1], &png(4097, 1)] {
        assert!(s.asset("lake", raw).is_err());
        assert_eq!(
            original,
            s.render(72, 36, &Theme::default(), Images::Unicode)
        );
    }
    let tiny = png(4, 4);
    for n in 1..8 {
        s.asset(&format!("a{n}"), &tiny).unwrap();
    }
    assert!(s.asset("ninth", &tiny).is_err());
    s.asset("lake", &tiny).unwrap();
    assert_ne!(
        original,
        s.render(72, 36, &Theme::default(), Images::Unicode)
    );
}

#[test]
fn repeated_art_is_capped_and_controls_after_it_stay_reachable() {
    let src = format!(
        "{}<button action=\"submit\">Finish</button>",
        r#"<image ref="lake" alt="Descriptive caption" />"#.repeat(128)
    );
    let mut s = Session::new(snippet(&src).unwrap(), "test", 1);
    s.asset("lake", LAKE).unwrap();
    for mode in [Images::Unicode, Images::Kitty] {
        let f = s.render(96, usize::MAX, &Theme::default(), mode);
        assert!(f.images.iter().any(|p| p.mode == mode));
        assert!(f.images.iter().any(|p| p.mode == Images::Text));
        assert!(f.ansi().join("").len() < 600 * 1024);
        assert_eq!(
            f.plain().join("").matches("Descriptive caption").count(),
            128
        );
        assert_eq!(f.hits.last().unwrap().id, "submit");
    }
}

#[test]
fn legacy_preview_shares_the_same_modes_and_cache_limits() {
    let image = kitty::thumbnail(LAKE).unwrap();
    let theme = Theme::default();
    assert!(
        ui::preview(&image, 64, 8, Images::Text, &theme)
            .rows
            .is_empty()
    );
    for mode in [Images::Kitty, Images::Unicode] {
        let art = ui::preview(&image, 64, 8, mode, &theme);
        assert_eq!(art.rows.len(), 8);
        assert_eq!(art, ui::preview(&image, 64, 8, mode, &theme));
        assert!(art.plain().iter().all(|r| r.trim().is_empty()));
        assert_eq!(
            art.ansi().join("").contains("\x1b_G"),
            mode == Images::Kitty
        );
        assert_eq!(art.ansi().join("").contains('▀'), mode == Images::Unicode);
    }
}

#[test]
fn paging_shows_complete_kitty_art_in_both_directions() {
    // With nine visible rows the three-row image straddles both of the
    // ordinary text pages, 0..9 and 8..17. Neither page can emit its packet.
    let source = format!(
        "{}<image ref=\"lake\" alt=\"Lake\" />\n{}",
        "Before\n".repeat(6),
        "After\n".repeat(5)
    );
    let mut s = Session::new(snippet(&source).unwrap(), "pages", 1);
    s.asset("lake", LAKE).unwrap();
    let theme = Theme::default();
    let mut frame = s.render(24, 9, &theme, Images::Kitty);
    assert_eq!((frame.top, frame.total), (0, 17));
    assert!(frame.images.is_empty());
    let mut visible = [false; 2];
    for (i, event) in [Event::PageDown, Event::PageUp].into_iter().enumerate() {
        let destination = if i == 0 { 8 } else { 0 };
        while frame.top != destination {
            let previous = frame.top;
            s.handle(event.clone()).unwrap();
            frame = s.render(24, 9, &theme, Images::Kitty);
            assert!(frame.top.abs_diff(destination) < previous.abs_diff(destination));
            if let Some(image) = frame.images.first() {
                assert_eq!(frame.top, if i == 0 { 7 } else { 1 });
                assert_eq!((frame.top + image.y, image.height), (7, 3));
                assert!(frame.ansi()[image.y].contains("\x1b_Ga=T"));
                visible[i] = true;
            }
        }
    }
    assert_eq!(visible, [true, true]);
}

#[test]
fn paging_retains_one_text_row_unless_art_crosses_the_edge() {
    let source = format!(
        "{}<image ref=\"lake\" alt=\"Lake\" />\n{}",
        "Before\n".repeat(20),
        "After\n".repeat(16)
    );
    let mut s = Session::new(snippet(&source).unwrap(), "aligned", 1);
    s.asset("lake", LAKE).unwrap();
    let theme = Theme::default();
    for mode in [Images::Text, Images::Unicode, Images::Kitty] {
        assert_eq!(s.render(24, 9, &theme, mode).top, 0);
        for (i, target) in [8, 16, 24, 16, 8, 0].into_iter().enumerate() {
            s.handle(if i < 3 {
                Event::PageDown
            } else {
                Event::PageUp
            })
            .unwrap();
            assert_eq!(s.render(24, 9, &theme, mode).top, target);
        }
    }
}
