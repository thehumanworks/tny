//! Local edit to prepared ANSI rows. Run the release example with no terminal
//! attached. Report one-time document setup and cold totals separately.
//! tests/ui_bench.py measures the real helper and terminal I/O.
use serde_json::json;
use std::{
    env::{
        self,
        consts::{ARCH, OS},
    },
    hint::black_box,
    time::Instant,
};
use tny_ui::{
    document::parse,
    ui::{Event, Images, Session, Theme},
};

const COVER: &str = include_str!("documents/cover.tny.md");
const LAKE: &[u8] = include_bytes!("documents/lake.png");
const BUDGET_MS: f64 = 16.;

#[derive(Copy, Clone, Debug, PartialEq)]
enum Run {
    Cold,
    Warm,
    Resize,
}

fn open(source: &str, mode: Images, number: usize) -> Session {
    let mut session = Session::new(parse(source).unwrap(), &format!("bench/{number}"), 1);
    if mode != Images::Text {
        session.asset("lake", LAKE).unwrap();
    }
    session
}

fn measure(
    name: &str,
    source: &str,
    (width, height): (usize, usize),
    mode: Images,
    run: Run,
) -> bool {
    let theme = Theme::default();
    let mut session = open(source, mode, 0);
    let first = session.render(width, height, &theme, mode);
    assert_eq!(first.images[0].mode, mode);
    assert_eq!(session.focus(), Some("title"));
    session.handle(Event::End).unwrap();
    assert_eq!(first, session.render(width, height, &theme, mode));
    let samples = if run == Run::Cold { 31 } else { 101 };
    let mut wall = Vec::with_capacity(samples);
    let mut setup = Vec::new();
    let mut total = Vec::new();
    let mut bytes = 0;
    for i in 0..samples {
        let edit = if i % 2 == 0 || run == Run::Cold {
            Event::Text {
                text: "e\u{301}".into(),
            }
        } else {
            Event::Backspace
        };
        let cols = if run == Run::Resize && i % 2 == 0 {
            width / 2
        } else {
            width
        };
        let opening = Instant::now();
        if run == Run::Cold {
            session = open(source, mode, i + 1);
            setup.push(opening.elapsed().as_secs_f64() * 1000.);
        }
        // The host supplies a validated document and its assets before input.
        // Include first rasterization and resize misses in the local frame.
        let start = Instant::now();
        session.handle(edit).unwrap();
        let frame = session.render(cols, height, &theme, mode);
        let lines = black_box(frame.ansi());
        wall.push(start.elapsed().as_secs_f64() * 1000.);
        if run == Run::Cold {
            total.push(opening.elapsed().as_secs_f64() * 1000.);
        }
        bytes = bytes.max(lines.iter().map(String::len).sum::<usize>());
        assert_eq!(frame.images[0].mode, mode);
        assert!(lines.iter().any(|r| r.contains("Last light")));
    }
    let pair = |values: &mut [f64]| {
        values.sort_unstable_by(f64::total_cmp);
        let percentile = |p: usize| values[(samples * p).div_ceil(100) - 1];
        (percentile(50), percentile(95))
    };
    let (p50, p95) = pair(&mut wall);
    let cold = (run == Run::Cold).then(|| {
        let (load50, load95) = pair(&mut setup);
        let (total50, total95) = pair(&mut total);
        json!({
            "setup_p50_ms": load50, "setup_p95_ms": load95,
            "total_p50_ms": total50, "total_p95_ms": total95,
        })
    });
    println!(
        "{}",
        json!({
            "path":"rust","workload":name,"run":format!("{run:?}").to_lowercase(),
            "source_bytes":source.len(),"png_bytes":if mode==Images::Text{0}else{LAKE.len()},
            "width":width,"height":height,"images":mode,"max_ansi_bytes":bytes,"samples":samples,
            "p50_ms":p50,"p95_ms":p95,"cold":cold,"local_budget_ms":BUDGET_MS,
        })
    );
    p95 <= BUDGET_MS
}

fn main() {
    if cfg!(debug_assertions) {
        eprintln!("Use cargo run --release -p tny-ui --example ui_bench");
        std::process::exit(2);
    }
    let bytes = env::current_exe().unwrap().metadata().unwrap().len();
    println!(
        "{}",
        json!({"profile":"release","bench_bytes":bytes,"arch":ARCH,"os":OS,"version":env!("CARGO_PKG_VERSION")})
    );
    let long = COVER.replace(
        "## Guide cover",
        &format!(
            "{}\n## Guide cover",
            "A measured build, one more line of transcript.\n".repeat(340)
        ),
    );
    assert!((15_000..=16_384).contains(&long.len()));
    let mut ok = true;
    for (name, source, dims, mode) in [
        ("narrow", COVER, (24, 24), Images::Text),
        ("wide", COVER, (144, 40), Images::Text),
        ("transcript", &long, (72, 24), Images::Text),
        ("half_blocks", COVER, (72, 30), Images::Unicode),
        ("kitty", COVER, (96, 40), Images::Kitty),
    ] {
        ok &= measure(name, source, dims, mode, Run::Cold);
        ok &= measure(name, source, dims, mode, Run::Warm);
    }
    ok &= measure("resample", COVER, (96, 40), Images::Unicode, Run::Resize);
    if !ok {
        eprintln!(
            "Local p95 exceeded 16 ms. Inspect the local edit and image resampling measurements."
        );
        std::process::exit(1);
    }
}
