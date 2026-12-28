// Checked by make verify-verus. Both sides share the same row heights and origin.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(
    start =>
    requires visible > 0, anchor < total,
    ensures
        start <= anchor < start + visible,
        total <= visible ==> start == 0,
        visible < total ==> start + visible <= total,
))]
pub fn origin(anchor: usize, visible: usize, total: usize) -> usize {
    let above = visible / 3;
    if total <= visible || anchor < above {
        0
    } else if anchor - above > total - visible {
        total - visible
    } else {
        anchor - above
    }
}

// Eye positions and pointer hit testing must use the same partition.
#[cfg_attr(verus_keep_ghost, verus_spec(
    start =>
    requires i <= 5, total <= 16386,
    ensures
        start <= total,
        i * total <= 5 * start < i * total + 5,
        i == 0 ==> start == 0,
        i == 5 ==> start == total,
))]
#[allow(clippy::manual_div_ceil)] // Verus checks the arithmetic directly.
pub fn boundary(i: usize, total: usize) -> usize {
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(0 <= i * total <= 5 * total) by(nonlinear_arith)
            requires i <= 5;
    }
    (i * total + 4) / 5
}
