// This file is also checked directly with Verus. The contracts erase in cargo builds.
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

#[cfg_attr(verus_keep_ghost, verus_spec(
    next =>
    requires count > 0, current < count,
    ensures
        next < count,
        forward ==> next == if current + 1 == count { 0int } else { current + 1 },
        !forward ==> next + 1 == if current == 0 { count } else { current },
))]
pub fn advance(current: usize, count: usize, forward: bool) -> usize {
    if forward {
        if current == count - 1 { 0 } else { current + 1 }
    } else if current == 0 {
        count - 1
    } else {
        current - 1
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    next =>
    requires lo <= value <= hi,
    ensures
        lo <= next <= hi,
        right ==> next == if value == hi { hi as int } else { value + 1 },
        !right ==> next == if value == lo { lo as int } else { value - 1 },
))]
pub fn step(value: i32, lo: i32, hi: i32, right: bool) -> i32 {
    if right && value < hi {
        value + 1
    } else if !right && value > lo {
        value - 1
    } else {
        value
    }
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    start =>
    requires visible > 0, visible <= total, row < total,
    ensures start <= total - visible, start <= row < start + visible,
))]
pub fn reveal(row: usize, visible: usize, total: usize) -> usize {
    let half = visible / 2;
    if row < half {
        0
    } else if row - half > total - visible {
        total - visible
    } else {
        row - half
    }
}

// Round to the nearest step, breaking ties toward the higher value. Even a
// full i32 interval times the largest terminal column fits in i64.
#[cfg_attr(verus_keep_ghost, verus_spec(
    v =>
    requires lo < hi, span > 0, offset <= span,
    ensures lo <= v <= hi,
        offset == 0 ==> v == lo,
        offset == span ==> v == hi,
))]
pub fn interpolate(lo: i32, hi: i32, offset: u16, span: u16) -> i32 {
    let range = i64::from(hi) - i64::from(lo);
    let den = i64::from(span);
    let x = i64::from(offset);
    #[cfg(verus_keep_ghost)]
    proof! {
        assert(0 <= range * x <= range * den <= 281474976710656int) by(nonlinear_arith)
            requires 0 <= x <= den <= 65535, 0 <= range <= 4294967295int;
    }
    let scaled = range * x + den / 2;
    #[cfg(verus_keep_ghost)]
    proof! {
        assert((range + 1) * den == range * den + den) by(nonlinear_arith);
        assert(0 <= den / 2 < den);
        assert(0 <= scaled / den <= range) by(nonlinear_arith)
            requires 0 < den, 0 <= scaled < (range + 1) * den;
        if x == 0 {
            assert(range * x == 0) by(nonlinear_arith) requires x == 0;
            assert(scaled / den == 0) by(nonlinear_arith) requires 0 <= scaled < den;
        }
        if x == den {
            assert(scaled / den == range) by(nonlinear_arith)
                requires 0 < den, range * den <= scaled < (range + 1) * den;
        }
    }
    (i64::from(lo) + scaled / den) as i32
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    adjusted =>
    requires lo <= hi,
    ensures
        lo <= adjusted <= hi,
        lo <= value <= hi ==> adjusted == value,
        value < lo ==> adjusted == lo,
        value > hi ==> adjusted == hi,
))]
pub fn constrain(value: i32, lo: i32, hi: i32) -> i32 {
    if value < lo {
        lo
    } else if value > hi {
        hi
    } else {
        value
    }
}

// The first bit distinguishes a stable ID from a compact label. Searches
// are card-local and bounded by validation (16 checks, 9 choices, 1 slider).

type Name<'a> = (bool, &'a str);
#[cfg_attr(verus_keep_ghost, verus_spec(
    found =>
    requires n <= keys.len(),
    ensures
        found.is_some() ==> found.unwrap() < n
            && keys@[found.unwrap() as int].0 == target.0
            && keys@[found.unwrap() as int].1@ == target.1@,
        found.is_none() ==> forall |i:int| 0 <= i < n ==>
            (#[trigger] keys@[i].0 != target.0 || keys@[i].1@ != target.1@),
    decreases n
))]
pub fn lookup(keys: &[Name], target: Name, n: usize) -> Option<usize> {
    if n == 0 {
        return None;
    }
    let key = keys[n - 1];
    if key.0 == target.0 && key.1 == target.1 {
        return Some(n - 1);
    }
    lookup(keys, target, n - 1)
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    ok =>
    requires n <= ids.len(),
    ensures ok == (forall |i:int, j:int| 0 <= i < j < n ==>
        (#[trigger] ids@[i].0 != #[trigger] ids@[j].0 || ids@[i].1@ != ids@[j].1@)),
    decreases n
))]
pub fn unique(ids: &[Name], n: usize) -> bool {
    n == 0 || (lookup(ids, ids[n - 1], n - 1).is_none() && unique(ids, n - 1))
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    value =>
    ensures
        edit.is_some() ==> value == edit.unwrap(),
        edit.is_none() ==> value == initial,
))]
pub fn checked(edit: Option<bool>, initial: bool) -> bool {
    edit.unwrap_or(initial)
}

#[cfg_attr(verus_keep_ghost, verus_spec(
    keep =>
    ensures keep == (prior.is_some() && current.is_some() && prior.unwrap()@ == current.unwrap()@),
))]
pub fn same_reply(prior: Option<&str>, current: Option<&str>) -> bool {
    match (prior, current) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}
