use std::cell::RefCell;
use tny_ui::{
    document,
    ui::{Images, Session, Theme},
};

const MAX: usize = 65_536;
thread_local! {
    static INPUT: RefCell<Vec<u8>> = RefCell::new(vec![0; MAX]);
    static OUTPUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

#[unsafe(no_mangle)]
pub extern "C" fn input() -> *mut u8 {
    INPUT.with_borrow_mut(|v| v.as_mut_ptr())
}

#[unsafe(no_mangle)]
pub extern "C" fn length() -> usize {
    OUTPUT.with_borrow(Vec::len)
}

#[unsafe(no_mangle)]
pub extern "C" fn render(size: usize, width: usize) -> *const u8 {
    INPUT.with_borrow(|input| {
        OUTPUT.with_borrow_mut(|out| {
            out.clear();
            let Ok(text) = std::str::from_utf8(&input[..size.min(MAX)]) else {
                return out.as_ptr();
            };
            let mut blocks = Vec::new();
            for fence in document::fences(text).into_iter().take(8) {
                let Ok(doc) = document::parse(&fence.source) else {
                    continue;
                };
                let mut session = Session::new(doc, "inline", 1);
                if session.interactive() {
                    continue;
                }
                let frame =
                    session.render(width.clamp(12, 160), 96, &Theme::default(), Images::Text);
                if frame.top != 0 || frame.total > frame.rows.len() {
                    continue;
                }
                blocks.push((fence.range.start, fence.range.end, frame.plain()));
            }
            serde_json::to_writer(&mut *out, &blocks).expect("row serialization");
            out.as_ptr()
        })
    })
}
