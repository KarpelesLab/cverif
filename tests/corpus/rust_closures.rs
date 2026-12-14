#![no_std]

#[unsafe(no_mangle)]
pub fn captured(x:u32, y:u32) -> u32 {
    let compute = |a| a ^ y;
    let y = x.rotate_right(3);
    compute(x).wrapping_add(y)
}

#[unsafe(no_mangle)]
pub fn snapshot(mut x:u32, y:u32) -> u32 {
    let f = move || x;
    x ^= y;
    f().wrapping_add(x)
}

#[unsafe(no_mangle)]
pub fn pair_args(x:u32, y:u32) -> u32 {
    let f = |a:u32, b:u32| -> u32 { a.rotate_left(6) ^ b };
    f(x,y).wrapping_sub(f(y,x))
}

#[unsafe(no_mangle)]
pub fn transform(x:u32, mask:u32) -> u32 {
    x.checked_add(1).map(|v| v ^ mask).unwrap_or(8)
}

#[unsafe(no_mangle)]
pub fn fallback(x:u32, y:u32) -> u32 {
    x.checked_sub(y).unwrap_or_else(|| y.wrapping_sub(x))
}

#[unsafe(no_mangle)]
pub fn chain(x:u32, y:u32) -> u32 {
    x.checked_add(y).and_then(|n| n.checked_mul(2)).unwrap_or(0)
}

#[unsafe(no_mangle)]
pub extern "C" fn predicate(x:u32) -> bool {
    x.checked_mul(3).is_some_and(|v| v > 7)
}

#[unsafe(no_mangle)]
pub fn update_capture(mut x: u32, y: u32) -> u32 {
    let mut step = |v| {
        let old = x;
        x = x.rotate_left(1) ^ v;
        old
    };
    let a = step(y);
    let b = step(a);
    x.wrapping_sub(b)
}

#[unsafe(no_mangle)]
pub fn private_capture(mut x: u32, y: u32) -> u32 {
    let mut step = move |v| {
        x ^= v;
        x
    };
    let first = step(y);
    x = x.rotate_right(8);
    step(first.wrapping_add(1)) ^ x
}

#[unsafe(no_mangle)]
pub fn discard_result(mut x: u32) -> u32 {
    let mut change = || { x = x.rotate_left(5); };
    change();
    change();
    x
}

#[unsafe(no_mangle)]
pub fn callback_mutation(mut x: u32, y: u32) -> u32 {
    let v = x.checked_sub(y).map(|n| {
        x ^= n;
        x.wrapping_add(7)
    });
    x ^ v.unwrap_or(3)
}

#[unsafe(no_mangle)]
pub fn scoped(x: u32, y: u32) -> u32 {
    let z = if x < y {
        let x = x.rotate_left(4);
        x ^ y
    } else if x == y {
        let n = 5;
        n
    } else {
        let y = x.wrapping_sub(y);
        y ^ 7
    };
    z ^ x
}

#[unsafe(no_mangle)]
pub fn argument_blocks(mut x: u32) -> u32 {
    let pair = |a:u32, b:u32| a.rotate_right(8) ^ b;
    pair({x ^= 1; x}, {x ^= 2; x})
}

#[unsafe(no_mangle)]
pub fn pattern(x:&u32, b:u32) -> u32 {
    let f = |a, &v: &u32| v.rotate_right(3) ^ a;
    f(b, x)
}

#[unsafe(no_mangle)]
pub fn selected(x:&[u32], b:u32) -> u32 {
    x.get(1).map(|&v| v ^ b).unwrap_or(b)
}

#[unsafe(no_mangle)]
pub fn early(x:u32, y:u32) -> u32 {
    let f = |n:u32| {
        if n == 0 { return 13; }
        x / n
    };
    f(y) ^ f(x)
}

#[unsafe(no_mangle)]
pub fn inner_exit(x:u32) -> u32 {
    let outer = |a:u32| {
        let inner = |b:u32| {
            if b == 0 { return a; }
            b ^ 3
        };
        if a == 4 { return 1; }
        inner(a) ^ 8
    };
    outer(x).wrapping_add(9)
}

#[unsafe(no_mangle)]
pub fn option_exit(x:u32) -> u32 {
    let f = |v:u32| -> Option<u32> {
        let n = v.checked_add(2)?;
        if n > 120 { return None; }
        Some(n.rotate_left(3))
    };
    f(x).unwrap_or(7)
}

#[unsafe(no_mangle)]
pub fn result_exit(x:Result<u32,i32>) -> u32 {
    let f = || -> Result<u32,i32> { Ok(x? ^ 17) };
    match f() { Ok(v) => v, Err(e) => e as u32 ^ 1 }
}

#[unsafe(no_mangle)]
pub fn from_loop(x:u32) -> u32 {
    let f = |a:u32| {
        for i in 0..4u32 {
            if (a & (1 << i)) != 0 { return i; }
        }
        4
    };
    x ^ f(x)
}

#[unsafe(no_mangle)]
pub fn unit_exit(mut x:u32) -> u32 {
    let mut f = || {
        if x == 3 { return; }
        x ^= 11;
    };
    f();
    x
}

#[unsafe(no_mangle)]
pub fn infer_short(x:Option<u32>) -> u8 {
    let f = || Some(x? as u8);
    f().unwrap_or(42)
}

#[unsafe(no_mangle)]
pub fn infer_failure(x:Result<u32,i32>) -> Result<u32,i32> {
    let f = || Ok(x? ^ 3);
    f()
}

#[unsafe(no_mangle)]
pub fn infer_chain(x:u32, y:u32) -> u32 {
    let f = |v:u32| {
        if v == 0 { return None; }
        let z = v.checked_mul(3)?;
        let n = z.checked_add(y)?;
        Some(n.rotate_right(2))
    };
    f(x).unwrap_or(1)
}

#[unsafe(no_mangle)]
pub fn copied_callback(mut x:u32, y:Option<u32>) -> u32 {
    let mut f = move |v:u32| { x ^= v; x };
    let a = f(3);
    let b = y.map(f).unwrap_or(a);
    b ^ f(0)
}

#[unsafe(no_mangle)]
pub fn shared_callback(mut x:u32, y:Option<u32>) -> u32 {
    let f = |v:u32| { x ^= v; x };
    let _ = y.map(f);
    x
}

#[unsafe(no_mangle)]
pub fn tuple_operand(x: u32, y: u32) -> u32 {
    let combine = |(mut a, b): (u32, u32), n: u32| {
        a = a.rotate_left(n);
        a ^ b
    };
    combine((x, y), 7)
}

#[unsafe(no_mangle)]
pub fn tuple_refs(x: u32, y: u32) -> u32 {
    let read = |(&a, &b): (&u32, &u32)| a.rotate_left(3) ^ b;
    read((&x, &y))
}

#[unsafe(no_mangle)]
pub fn tuple_order(mut x: u32) -> u32 {
    let f = |(a, _), c| a ^ c;
    f((x, { x += 1; x }), x)
}
