#![no_std]

#[unsafe(no_mangle)]
pub fn pick(a: u32, b: u32) -> u32 {
    loop {
        if a == 0 { break 42; }
        if b > a { break b; }
        break a.rotate_left(2)
    }
}

#[unsafe(no_mangle)]
pub fn exit_once(x: u32) -> u32 {
    let v = loop { break x.rotate_left(1) };
    v ^ x
}

#[unsafe(no_mangle)]
pub fn with_continue(mut x: u32) -> u32 {
    let mut i = 0u32;
    loop {
        if i == 4 { break; }
        i += 1;
        if i == 2 { continue; }
        x = x.wrapping_add(i);
    }
    x
}

#[unsafe(no_mangle)]
pub fn nested(x: u32) -> u32 {
    let a: u32 = loop {
        if x == 0 { break 3; }
        let b = loop {
            if x < 42 { break x; }
            break 5;
        };
        break b ^ x
    };
    a.wrapping_add(9)
}

#[unsafe(no_mangle)]
pub fn counted(mut x: u32) -> u32 {
    let mut n = 0u32;
    let result = loop {
        n += 1;
        x = x.rotate_left(n);
        if n == 3 { break x; }
    };
    result ^ n
}

#[unsafe(no_mangle)]
pub fn condition(x: u32, y: u32) -> u32 {
    let a = if x < y {
        loop {
            if x == 0 { break 1; }
            break y / x;
        }
    } else { x };
    a.rotate_right(2)
}

#[unsafe(no_mangle)]
pub fn iter_break(x: u32) -> u32 {
    loop {
        let mut y = x;
        for i in 0..3u32 {
            if y == 0 { break; }
            y ^= i;
        }
        break y
    }
}

#[unsafe(no_mangle)]
pub fn scoped_while(x:u32) -> u32 {
    let y = {
        let mut y = x;
        let mut i = 0u32;
        while i < 3 {
            i += 1;
            y = y.rotate_left(i) ^ i;
        }
        y
    };
    y ^ x
}

#[unsafe(no_mangle)]
pub fn scoped_for(x:u32) -> u32 {
    let f = |v:u32| {
        let mut a = v;
        for n in 0..4u32 {
            if n == 1 { continue; }
            a = a.rotate_left(n);
        }
        a
    };
    f(x) ^ f(x ^ 5)
}

#[unsafe(no_mangle)]
pub fn early_operand(x:u32, y:u32) -> u32 {
    let a = x ^ {
        if y == 0 { return x; }
        x / y
    };
    a.rotate_right(1)
}

#[unsafe(no_mangle)]
pub fn skipped_return(x:u32, test:bool) -> u32 {
    let ok = test && {
        if x == 0 { return 100; }
        x < 42
    };
    if ok { x ^ 3 } else { x }
}

#[unsafe(no_mangle)]
pub fn transfer(mut x:u32) -> u32 {
    for i in 0..4u32 {
        let next = {
            if x == 1 { break; }
            if i == 2 { continue; }
            x ^ i
        };
        x = next;
    }
    x
}

#[unsafe(no_mangle)]
pub fn leave_match(x:u32) -> u32 {
    let a = match x {
        0 => return 100,
        1 | 2 => 7,
        _ => 3,
    };
    a ^ x
}

#[unsafe(no_mangle)]
pub fn leave_if(x:u32, y:u32) -> u32 {
    let v = if y == 0 { return 5; } else { x / y };
    v ^ 11
}

#[unsafe(no_mangle)]
pub fn leave_option(x:Option<u32>) -> u32 {
    let v = match x {
        Some(v) => v,
        None => return 7,
    };
    v.rotate_left(3)
}

#[unsafe(no_mangle)]
pub fn leave_sum(x:u32) -> u32 {
    let mut sum = 0u32;
    for n in 0..4u32 {
        let v = match (x >> n) & 3 {
            0 => break,
            1 => continue,
            k => k,
        };
        sum += v;
    }
    sum
}

#[unsafe(no_mangle)]
pub fn closure_branch(x:u32) -> u32 {
    let callback = |n:u32| if n > 1 { n ^ 5 } else { return 42 };
    callback(x).wrapping_add(3)
}

#[unsafe(no_mangle)]
pub fn leave_result(x:u32) -> Result<u32,u32> {
    let v:Result<u32,u32> = if x == 0 { return Err(2) } else { Ok(x) };
    Ok(v? ^ 1)
}

#[unsafe(no_mangle)]
pub fn label_for(mut x:u32) -> u32 {
    'outer: for i in 0..3u32 {
        for j in 0..2u32 {
            if x == j { break 'outer; }
            if x & 3 == i { continue 'outer; }
            x ^= i + j;
        }
        x = x.rotate_left(1);
    }
    x
}

#[unsafe(no_mangle)]
pub fn label_while(mut x:u32) -> u32 {
    let mut n = 3u32;
    'top: while n > 0 {
        n -= 1;
        loop {
            if (x & 7) == 2 { continue 'top; }
            if (x & 1) == 0 { break 'top; }
            break;
        }
        x = x.rotate_left(2);
    }
    x ^ n
}

#[unsafe(no_mangle)]
pub fn label_loop(x:u32, y:u32) -> u32 {
    let answer = 'a: loop {
        if x == 0 { break 1; }
        for i in 0..3u32 {
            if y == i { break 'a x ^ i; }
        }
        break 'a 2;
    };
    answer.wrapping_add(y)
}

#[unsafe(no_mangle)]
pub fn label_block(x:u32, y:u32) -> u32 {
    let answer = 'found: {
        if x == 0 { break 'found 7; }
        for i in 0..3u32 {
            if y == i { break 'found i + x; }
        }
        x.rotate_left(2)
    };
    answer ^ y
}

#[unsafe(no_mangle)]
pub fn label_shadow(x:u32) -> u32 {
    'a: {
        let v = 'a: {
            if x == 0 { break 'a 9; }
            x
        };
        if v == 1 { break 'a 3; }
        v ^ 7
    }
}

#[unsafe(no_mangle)]
pub fn labelled_char(x:u32) -> char {
    'outer: loop {
        if x == 0 { break 'outer 'b' }
        break 'a'
    }
}

#[unsafe(no_mangle)]
pub fn unit_branch(mut x:u32) -> u32 {
    let u: () = if x & 1 == 1 { x ^= 5; };
    let () = u;
    x
}

#[unsafe(no_mangle)]
pub fn unit_closure(mut x:u32) -> u32 {
    let f = |u: ()| -> () { if x == 1 { return u; } () };
    let () = f(());
    let () = loop { x ^= 3; break (); };
    x
}

#[unsafe(no_mangle)]
pub fn unit_arg(mut x:u32) -> u32 {
    let f = |u: ()| -> u32 { let () = u; 3 };
    let y = f({ x ^= 9; });
    x.wrapping_add(y)
}

#[unsafe(no_mangle)]
pub fn unit_exit(x:&mut u32) -> () {
    if *x == 1 { return { *x = 7; () }; }
    *x = 13;
    ()
}
