use tny_kernel::goals::{Action::*, Phase::*};

fn main() {
    println!("---------------- MODULE RustGoal ----------------");
    println!("Step(p, a) == CASE");
    let mut sep = "  ";
    for phase in [
        Queued, Planning, Ready, Working, Checking, Verifying, Blocked, Done, Sleeping, Cancelled,
    ] {
        for action in [
            Plan, Planned, Work, More, Last, Verify, Pass, Repeat, Repair, Fail, Resume, Cancel,
        ] {
            if let Ok(next) = phase.next(action) {
                println!("{sep} p = \"{phase:?}\" /\\ a = \"{action:?}\" -> \"{next:?}\"");
                sep = "[]";
            }
        }
    }
    println!("[] OTHER -> \"Reject\"");
    println!("==================================================");
}
