use tny_kernel::effect::{Action::*, Phase::*};

fn main() {
    println!("------------------ MODULE RustEffect ------------------");
    println!("Step(p, a) == CASE");
    let mut sep = "  ";
    for p in [Ready, Sent, Done, Skipped, Unknown] {
        for a in [Dispatch, Receive, Interrupt] {
            let to = p
                .next(a)
                .map_or_else(|_| "Reject".into(), |next| format!("{next:?}"));
            println!("{sep} p = \"{p:?}\" /\\ a = \"{a:?}\" -> \"{to}\"");
            sep = "[]";
        }
    }
    println!("=======================================================");
}
