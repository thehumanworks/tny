use super::*;
use tny_ui::Canvas;

// The oracle is a flat transcript, independent of the card's page offsets.
// Find the visible rows by content, including overlapping final pages.
#[test]
fn every_page_scrolls_in_place_and_reverses_to_the_draft() {
    for width in [24, 39, 46, 90] {
        for height in [9, 14, 24, 36, 51] {
            for count in [1, 7, 28, 60, 130] {
                let mut history = History::default();
                let mut transcript = (0..60).map(|i| format!("prior {i}")).collect::<Vec<_>>();
                history.push(&transcript.join("\n"), vec![], None);
                let mut card = Canvas::default();
                let mut source = String::from(
                    "~~~tny-ui\n{\"id\":\"next\",\"choices\":[[\"Inspect\",\"See more\"]]}\n~~~\n",
                );
                for i in 0..count {
                    source.push_str(&format!("answer {i}\n"));
                }
                card.update(&source, true);
                let full = card.chat_copyable(width - 1, usize::MAX, 0);
                assert!(!full.copies.is_empty());
                transcript.extend(full.rows.iter().cloned());
                let room = height - 5;
                loop {
                    let page = card.chat_copyable(width - 1, room, 0);
                    let first = transcript
                        .iter()
                        .position(|line| line == &page.rows[0])
                        .unwrap();
                    let visible = room.saturating_sub(page.rows.len());
                    let origin = first - visible;
                    let (view, start) = card.transcript(width - 1, &page.hits);
                    let mut reader = history.reader(width, visible);
                    reader.include_card(view, start);
                    assert!(reader.navigate(&Key::WheelUp, height));
                    let rows = reader.rows(width, height);
                    let top = (origin - 3).min(transcript.len() - (height - 1));
                    assert_eq!(rows[..height - 1], transcript[top..top + height - 1]);
                    for button in &full.copies {
                        let at = 60 + button.row;
                        if (top..top + height - 1).contains(&at) {
                            assert_eq!(
                                reader.click(button.column, at - top, None),
                                Some(button.text.clone())
                            );
                        }
                    }
                    assert!(!reader.navigate(&Key::WheelDown, height));
                    let mut restored = String::new();
                    reader.restore(&mut restored);
                    assert!(!restored.contains("answer"));
                    if !card.page(&page.hits, true) {
                        break;
                    }
                }
            }
        }
    }
}

// Enumerate every length-three input sequence, including turns at both
// boundaries. A resize can change the number of rows above the live page.
#[test]
fn navigation_and_reflow_always_show_a_contiguous_full_window() {
    let mut history = History::default();
    for i in 0..15 {
        history.push(&format!("prior {i:02} abcdefghij {i:02}"), vec![], None);
    }
    let actions = [
        Key::Home,
        Key::Up,
        Key::Down,
        Key::WheelUp,
        Key::WheelDown,
        Key::PageUp,
        Key::PageDown,
    ];
    for start in [0, 4, 16, 27] {
        for mut sequence in 0..actions.len().pow(3) {
            let mut reader = history.reader(40, 0);
            let rows = (0..32).map(|i| format!("answer {i}")).collect::<Vec<_>>();
            reader.include_card(
                Layout {
                    rows: rows.clone(),
                    ..Layout::default()
                },
                start,
            );
            let mut anchor = 15 + start;
            for (width, height) in [(40, 13), (16, 7), (40, 24)] {
                let mut flat = Vec::new();
                for i in 0..15 {
                    let line = format!("prior {i:02} abcdefghij {i:02}");
                    flat.extend(
                        line.as_bytes()
                            .chunks(width)
                            .map(|s| String::from_utf8(s.to_vec()).unwrap()),
                    );
                }
                let live = flat.len() + start;
                flat.extend(rows.iter().cloned());
                let last = flat.len() - (height - 1);
                let wrap = if width == 16 { 2 } else { 1 };
                let top = (anchor + anchor.min(15) * (wrap - 1)).min(last);
                let before = reader.rows(width, height);
                assert_eq!(before[..height - 1], flat[top..top + height - 1]);
                let key = &actions[sequence % actions.len()];
                sequence /= actions.len();
                let target = match key {
                    Key::Home => 0,
                    Key::Up => top.saturating_sub(1),
                    Key::Down => top + 1,
                    Key::WheelUp => top.saturating_sub(3),
                    Key::WheelDown => top + 3,
                    Key::PageUp => top.saturating_sub(height - 3),
                    Key::PageDown => top + height - 3,
                    _ => unreachable!(),
                };
                let end = target.min(last);
                let crossed = *key != Key::Home
                    && (top < live && target > top && end >= live.min(last)
                        || top > live && end <= live
                        || top == live && end == top);
                assert_eq!(reader.navigate(key, height), !crossed);
                if crossed {
                    break;
                }
                let after = reader.rows(width, height);
                assert_eq!(after[..height - 1], flat[end..end + height - 1]);
                anchor = end.min(15 * wrap) / wrap + end.saturating_sub(15 * wrap);
            }
        }
    }
}
