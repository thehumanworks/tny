//! Generate TLC's transition relation from the real message lanes. Messages
//! are numbered in the order they were sent, and each waits in one lane.
use std::iter::from_fn;
use tny_kernel::waiting::Waiting;

const SENT: u8 = 3;

fn tuple(items: &[u8]) -> String {
    let items = items.iter().map(u8::to_string).collect::<Vec<_>>();
    format!("<<{}>>", items.join(","))
}

fn load(steering: &[u8], queued: &[u8]) -> Waiting<u8> {
    let mut waiting = Waiting::default();
    steering.iter().for_each(|&m| waiting.steer(m));
    queued.iter().for_each(|&m| waiting.queue(m));
    waiting
}

fn main() {
    println!("------------------ MODULE RustWaiting ------------------");
    println!("Step(s, e, m) == CASE");
    let mut sep = "  ";
    for code in 0..3_u32.pow(SENT.into()) {
        let lane = |n| {
            (1..=SENT)
                .filter(|&m| code / 3_u32.pow(u32::from(m) - 1) % 3 == n)
                .collect::<Vec<_>>()
        };
        let (steering, queued) = (lane(1), lane(2));
        let newest = steering.iter().chain(&queued).max().map_or(0, |&m| m);
        let sends = (newest + 1..=SENT).flat_map(|m| [("Steer", m), ("Queue", m)]);
        for (event, m) in sends.chain([("Join", 0), ("Start", 0), ("Clear", 0)]) {
            let mut waiting = load(&steering, &queued);
            let out = match event {
                "Steer" => {
                    waiting.steer(m);
                    None
                }
                "Queue" => {
                    waiting.queue(m);
                    None
                }
                "Join" => waiting.join(),
                "Start" => waiting.start(),
                _ => {
                    waiting.clear();
                    None
                }
            };
            let counts = waiting.counts();
            let left = from_fn(|| waiting.join()).collect::<Vec<_>>();
            let later = from_fn(|| waiting.start()).collect::<Vec<_>>();
            assert_eq!(counts, (left.len(), later.len()));
            println!(
                "{sep} s = <<{},{}>> /\\ e = \"{event}\" /\\ m = {m} -> <<<<{},{}>>,{}>>",
                tuple(&steering),
                tuple(&queued),
                tuple(&left),
                tuple(&later),
                out.unwrap_or(0)
            );
            sep = "[]";
        }
    }
    println!("========================================================");
}
